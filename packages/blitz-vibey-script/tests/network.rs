//! Tests for asynchronous networking: `fetch()`, `Request`/`Response`,
//! `XMLHttpRequest` and CORS, over a [`ScriptNetwork`] which answers from
//! another thread.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{
    ConsoleLevel, HttpRequest, HttpResponse, NetworkReply, ScriptDocument, ScriptNetwork,
};
use url::Url;

type Responder = dyn Fn(&HttpRequest) -> Option<Result<HttpResponse, String>> + Send + Sync;

/// A network which records requests and answers them from a thread with
/// `respond` (`None` holds the request until [`TestNetwork::release`])
#[derive(Clone)]
struct TestNetwork {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    held: Arc<Mutex<Vec<(HttpRequest, NetworkReply)>>>,
    respond: Arc<Responder>,
}

impl TestNetwork {
    fn new(
        respond: impl Fn(&HttpRequest) -> Option<Result<HttpResponse, String>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            requests: Arc::default(),
            held: Arc::default(),
            respond: Arc::new(respond),
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// Answer the held requests with `result`
    fn release(&self, result: Result<HttpResponse, String>) {
        for (_, reply) in self.held.lock().unwrap().drain(..) {
            reply.send(result.clone());
        }
    }
}

impl ScriptNetwork for TestNetwork {
    fn start(&self, request: HttpRequest, reply: NetworkReply) {
        self.requests.lock().unwrap().push(request.clone());
        let respond = Arc::clone(&self.respond);
        let held = Arc::clone(&self.held);
        std::thread::spawn(move || match respond(&request) {
            Some(result) => reply.send(result),
            None => held.lock().unwrap().push((request, reply)),
        });
    }
}

fn response(url: &Url, status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    HttpResponse {
        url: url.clone(),
        status,
        status_text: if status == 200 { "OK" } else { "Other" }.to_string(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

fn doc_with(network: &TestNetwork) -> ScriptDocument {
    let config = DocumentConfig {
        base_url: Some("https://example.com/app/page.html".to_string()),
        ..Default::default()
    };
    let mut doc =
        ScriptDocument::from_html("<html><body></body></html>", config).with_network(network.clone());
    doc.execute_scripts();
    doc
}

/// Evaluate `code` (which reports with `send(value)`), poll until the network
/// is idle, and return what was sent. Fails on uncaught JavaScript errors.
fn run(doc: &mut ScriptDocument, code: &str) -> Vec<String> {
    doc.eval(&format!(
        "(() => {{ const send = (v) => __blitz_send_message(String(v)); {code} }})()"
    ));
    settle(doc);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

/// Poll until no request is in flight and no timer is due within 100ms
fn settle(doc: &mut ScriptDocument) {
    let start = Instant::now();
    loop {
        doc.poll(None);
        let busy = doc.network_requests_in_flight() > 0
            || doc
                .next_timer_deadline()
                .is_some_and(|deadline| deadline < doc.clock_now() + Duration::from_millis(100));
        if !busy {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the network never settled");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn fetch_posts_json_and_reads_the_response() {
    let network = TestNetwork::new(|request| {
        Some(Ok(response(
            &request.url,
            201,
            &[("content-type", "application/json"), ("x-total", "3")],
            r#"{"saved":true}"#,
        )))
    });
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        fetch("/api/items", {
            method: "post",
            headers: { "Content-Type": "application/json", "X-Token": "abc", "Cookie": "no" },
            body: JSON.stringify({ name: "Iris" }),
        }).then(async (r) => {
            send([r.status, r.ok, r.statusText, r.type, r.url, r.redirected].join(" "));
            send(r.headers.get("x-total"));
            send(JSON.stringify(await r.json()));
            send(r.bodyUsed);
            await r.text().catch((e) => send(e.name));
        });
        "#,
    );
    assert_eq!(
        sent,
        [
            "201 true Other basic https://example.com/api/items false",
            "3",
            r#"{"saved":true}"#,
            "true",
            "TypeError",
        ]
    );
    let requests = network.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.url.as_str(), "https://example.com/api/items");
    assert_eq!(header(request, "content-type"), Some("application/json"));
    assert_eq!(header(request, "x-token"), Some("abc"));
    assert_eq!(header(request, "cookie"), None, "forbidden headers are dropped");
    assert_eq!(header(request, "origin"), None, "same-origin requests send no Origin");
    assert_eq!(request.body.as_deref(), Some(&br#"{"name":"Iris"}"#[..]));
}

#[test]
fn request_bodies_are_encoded() {
    let network = TestNetwork::new(|request| Some(Ok(response(&request.url, 200, &[], ""))));
    let mut doc = doc_with(&network);
    run(
        &mut doc,
        r#"
        fetch("/form", { method: "POST", body: new URLSearchParams({ q: "a b", n: "1" }) });
        const form = new FormData();
        form.append("name", "Iris");
        form.append("file", new Blob(["hello"], { type: "text/plain" }), "a.txt");
        fetch("/upload", { method: "PUT", body: form });
        fetch("/bytes", { method: "POST", body: new Uint8Array([1, 2, 255]) });
        "#,
    );
    let requests = network.requests();
    assert_eq!(requests.len(), 3);

    assert_eq!(
        header(&requests[0], "content-type"),
        Some("application/x-www-form-urlencoded;charset=UTF-8")
    );
    assert_eq!(requests[0].body.as_deref(), Some(&b"q=a+b&n=1"[..]));

    let content_type = header(&requests[1], "content-type").unwrap();
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap();
    let body = String::from_utf8(requests[1].body.clone().unwrap()).unwrap();
    assert_eq!(
        body,
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nIris\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n\
             --{boundary}--\r\n"
        )
    );

    assert_eq!(header(&requests[2], "content-type"), None);
    assert_eq!(requests[2].body.as_deref(), Some(&[1u8, 2, 255][..]));
}

#[test]
fn network_errors_and_binary_responses() {
    let network = TestNetwork::new(|request| match request.url.path() {
        "/down" => Some(Err("connection refused".to_string())),
        _ => Some(Ok(HttpResponse {
            body: vec![0, 1, 2, 250],
            ..response(&request.url, 404, &[("content-type", "image/x-test")], "")
        })),
    });
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        fetch("/down").catch((e) => send(e.name + ": " + e.message));
        fetch("/missing").then(async (r) => {
            send(r.status + " " + r.ok);
            const blob = await r.clone().blob();
            send(blob.type + " " + blob.size);
            send(Array.from(new Uint8Array(await r.arrayBuffer())).join(","));
        });
        "#,
    );
    assert_eq!(
        sent,
        [
            "TypeError: Failed to fetch https://example.com/down: connection refused",
            "404 false",
            "image/x-test 4",
            "0,1,2,250",
        ]
    );
}

#[test]
fn cors_guards_cross_origin_responses() {
    let network = TestNetwork::new(|request| {
        let headers: &[(&str, &str)] = match request.url.path() {
            "/open" => &[
                ("access-control-allow-origin", "*"),
                ("content-type", "text/plain"),
                ("x-secret", "1"),
                ("x-public", "2"),
                ("access-control-expose-headers", "X-Public"),
            ],
            "/mine" => &[
                ("access-control-allow-origin", "https://example.com"),
                ("access-control-allow-credentials", "true"),
            ],
            _ => &[("content-type", "text/plain")],
        };
        Some(Ok(response(&request.url, 200, headers, "data")))
    });
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        (async () => {
            const open = await fetch("https://api.other.org/open");
            send([open.type, open.headers.get("content-type"), String(open.headers.get("x-secret")), open.headers.get("x-public"), await open.text()].join(" "));
            await fetch("https://api.other.org/closed").catch((e) => send("closed: " + e.name));
            const mine = await fetch("https://api.other.org/mine", { credentials: "include" });
            send("mine: " + mine.status);
            await fetch("https://api.other.org/open", { credentials: "include" }).catch((e) => send("wildcard with credentials: " + e.name));
            const opaque = await fetch("https://api.other.org/closed", { mode: "no-cors" });
            send([opaque.type, opaque.status, (await opaque.text()).length].join(" "));
            await fetch("https://api.other.org/open", { mode: "same-origin" }).catch((e) => send("same-origin: " + e.name));
        })();
        "#,
    );
    assert_eq!(
        sent,
        [
            "cors text/plain null 2 data",
            "closed: TypeError",
            "mine: 200",
            "wildcard with credentials: TypeError",
            "opaque 0 0",
            "same-origin: TypeError",
        ]
    );
    let requests = network.requests();
    assert_eq!(requests.len(), 5, "the same-origin mode request is never sent");
    assert_eq!(header(&requests[0], "origin"), Some("https://example.com"));
    assert_eq!(header(&requests[4], "origin"), None, "no-cors GETs send no Origin");

    let console = doc.take_console_messages();
    assert!(
        console
            .iter()
            .any(|m| m.level == ConsoleLevel::Error && m.text.contains("blocked by CORS policy")),
        "{console:?}"
    );
}

#[test]
fn cors_preflights_non_simple_requests() {
    let network = TestNetwork::new(|request| {
        let allow: &[(&str, &str)] = &[
            ("access-control-allow-origin", "https://example.com"),
            ("access-control-allow-methods", "PUT"),
            ("access-control-allow-headers", "x-token"),
        ];
        let headers = match (request.method.as_str(), request.url.path()) {
            ("OPTIONS", "/strict") => &[("access-control-allow-origin", "https://example.com")][..],
            ("OPTIONS", _) => allow,
            _ => &[("access-control-allow-origin", "*")][..],
        };
        Some(Ok(response(&request.url, 204, headers, "")))
    });
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        (async () => {
            const ok = await fetch("https://api.other.org/items", { method: "PUT", headers: { "X-Token": "t" }, body: "x" });
            send("put: " + ok.status);
            await fetch("https://api.other.org/strict", { method: "DELETE" }).catch((e) => send("delete: " + e.name));
            const simple = await fetch("https://api.other.org/simple", { method: "POST", body: "x" });
            send("post: " + simple.status);
        })();
        "#,
    );
    assert_eq!(sent, ["put: 204", "delete: TypeError", "post: 204"]);

    let summary: Vec<String> = network
        .requests()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert_eq!(
        summary,
        ["OPTIONS /items", "PUT /items", "OPTIONS /strict", "POST /simple"]
    );
    let preflight = &network.requests()[0];
    assert_eq!(header(preflight, "access-control-request-method"), Some("PUT"));
    assert_eq!(header(preflight, "access-control-request-headers"), Some("x-token"));
}

#[test]
fn aborted_fetches_reject_and_ignore_late_responses() {
    let network = TestNetwork::new(|_| None);
    let mut doc = doc_with(&network);
    doc.eval(
        r#"
        const send = (v) => __blitz_send_message(String(v));
        globalThis.controller = new AbortController();
        fetch("/slow", { signal: controller.signal })
            .then(() => send("resolved"), (e) => send("rejected " + e.name));
        "#,
    );
    // Wait for the request to reach the network
    let start = Instant::now();
    while network.held.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(doc.network_requests_in_flight(), 1);
    let sent = run(&mut doc, "controller.abort();");
    assert_eq!(sent, ["rejected AbortError"]);
    assert_eq!(doc.network_requests_in_flight(), 0);

    network.release(Ok(response(&Url::parse("https://example.com/slow").unwrap(), 200, &[], "")));
    settle(&mut doc);
    assert_eq!(doc.take_messages(), Vec::<String>::new());
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

#[test]
fn xml_http_request_round_trip() {
    let network = TestNetwork::new(|request| match request.url.path() {
        "/down" => Some(Err("offline".to_string())),
        "/slow" => None,
        _ => Some(Ok(response(
            &request.url,
            200,
            &[("content-type", "application/json"), ("x-a", "1")],
            r#"{"n":5}"#,
        ))),
    });
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        const xhr = new XMLHttpRequest();
        const states = [];
        xhr.onreadystatechange = () => states.push(xhr.readyState);
        xhr.open("POST", "/data");
        xhr.setRequestHeader("X-Requested-With", "XMLHttpRequest");
        xhr.responseType = "json";
        xhr.addEventListener("load", (e) => {
            send(states.join(""));
            send(xhr.status + " " + xhr.statusText + " " + xhr.responseURL);
            send(xhr.response.n + " " + e.loaded);
            send(JSON.stringify(xhr.getAllResponseHeaders()));
            send(xhr.getResponseHeader("X-A"));
        });
        xhr.onloadend = () => send("loadend");
        xhr.send("payload");

        const failing = new XMLHttpRequest();
        failing.open("GET", "/down");
        failing.onerror = () => send("error " + failing.status + " " + failing.readyState);
        failing.send();

        const slow = new XMLHttpRequest();
        slow.open("GET", "/slow");
        slow.timeout = 10;
        slow.ontimeout = () => send("timeout");
        slow.send();

        const aborted = new XMLHttpRequest();
        aborted.open("GET", "/slow");
        aborted.onabort = () => send("abort " + aborted.readyState);
        aborted.send();
        aborted.abort();
        send("after abort " + aborted.readyState);
        "#,
    );
    assert_eq!(
        sent,
        [
            "abort 4",
            "after abort 0",
            "1234",
            "200 OK https://example.com/data",
            "5 7",
            r#""content-type: application/json\r\nx-a: 1\r\n""#,
            "1",
            "loadend",
            "error 0 4",
            "timeout",
        ]
    );
    let requests = network.requests();
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].body.as_deref(), Some(&b"payload"[..]));
    assert_eq!(header(&requests[0], "x-requested-with"), Some("XMLHttpRequest"));
    assert_eq!(header(&requests[0], "content-type"), Some("text/plain;charset=UTF-8"));
}

#[test]
fn request_and_response_objects() {
    let network = TestNetwork::new(|request| Some(Ok(response(&request.url, 200, &[], ""))));
    let mut doc = doc_with(&network);
    let sent = run(
        &mut doc,
        r#"
        (async () => {
            const r = new Response("hi", { status: 201, headers: { "X-A": "1" } });
            send([r.status, r.ok, r.headers.get("content-type"), await r.text()].join(" "));
            const json = Response.json({ a: 1 });
            send(json.headers.get("content-type") + " " + (await json.json()).a);
            send(Response.error().type + " " + Response.error().status);
            send(Response.redirect("/next", 301).headers.get("location"));
            try { new Response("x", { status: 99 }); } catch (e) { send(e.name); }

            const req = new Request("/a", { method: "post", body: "body" });
            const copy = req.clone();
            send([req.method, req.url, await req.text(), await copy.text(), req.bodyUsed].join(" "));
            try { new Request("/a", { body: "x" }); } catch (e) { send(e.name); }
            const res = await fetch(new Request("/b", { method: "PATCH", body: "p" }));
            send(res.url);
            const form = await new Response("a=1&b=2", { headers: { "content-type": "application/x-www-form-urlencoded" } }).formData();
            send(form.get("b"));
        })();
        "#,
    );
    assert_eq!(
        sent,
        [
            "201 true text/plain;charset=UTF-8 hi",
            "application/json 1",
            "error 0",
            "https://example.com/next",
            "RangeError",
            "POST https://example.com/a body body true",
            "TypeError",
            "https://example.com/b",
            "2",
        ]
    );
    let requests = network.requests();
    assert_eq!(requests[0].method, "PATCH");
    assert_eq!(requests[0].body.as_deref(), Some(&b"p"[..]));
}

#[test]
fn without_a_network_get_requests_use_the_fetcher() {
    let mut doc = ScriptDocument::from_html("<html></html>", DocumentConfig::default());
    doc.execute_scripts();
    let sent = run(
        &mut doc,
        r#"
        fetch("data:text/plain,hello").then((r) => r.text()).then((t) => send("fetch " + t));
        fetch("data:text/plain,x", { method: "POST", body: "y" }).catch((e) => send("post " + e.name));
        const xhr = new XMLHttpRequest();
        xhr.open("GET", "data:text/plain,async");
        xhr.onload = () => send("xhr " + xhr.responseText);
        xhr.send();
        const sync = new XMLHttpRequest();
        sync.open("GET", "data:text/plain,sync", false);
        sync.send();
        send("sync " + sync.status + " " + sync.responseText);
        "#,
    );
    assert_eq!(
        sent,
        ["sync 200 sync", "xhr async", "post TypeError", "fetch hello"]
    );
}

/// A network that can also answer synchronously (synchronous XHR).
struct BlockingNetwork(TestNetwork);

impl ScriptNetwork for BlockingNetwork {
    fn start(&self, request: HttpRequest, reply: NetworkReply) {
        self.0.start(request, reply);
    }
    fn request_blocking(&self, request: HttpRequest) -> Option<Result<HttpResponse, String>> {
        self.0.requests.lock().unwrap().push(request.clone());
        (self.0.respond)(&request)
    }
}

#[test]
fn synchronous_xhr_supports_every_method_with_cors() {
    let network = TestNetwork::new(|request| {
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).to_uppercase();
        let cors: &[(&str, &str)] = if request.url.host_str() == Some("api.other.com") {
            &[("access-control-allow-origin", "https://example.com"), ("access-control-allow-methods", "PUT"), ("access-control-allow-headers", "content-type")]
        } else {
            &[]
        };
        let status = if request.url.path() == "/denied" { 200 } else { 201 };
        Some(Ok(response(&request.url, status, cors, &format!("{} {body}", request.method))))
    });
    let config = DocumentConfig { base_url: Some("https://example.com/app/page.html".to_string()), ..Default::default() };
    let mut doc = ScriptDocument::from_html("<html><body></body></html>", config).with_network(BlockingNetwork(network.clone()));
    doc.execute_scripts();
    let out = run(
        &mut doc,
        "const x = new XMLHttpRequest(); x.open('POST', '/verify', false); x.send('ciao'); send(x.status + ' ' + x.responseText); \
         const y = new XMLHttpRequest(); y.open('PUT', 'https://api.other.com/x', false); y.setRequestHeader('content-type', 'application/json'); y.send('{}'); send(y.status + ' ' + y.responseText); \
         const z = new XMLHttpRequest(); z.open('POST', 'https://denied.example.org/denied', false); \
         try { z.send('x'); send('letto') } catch (e) { send(e.name) }",
    );
    assert_eq!(out, vec!["201 POST CIAO", "201 PUT {}", "NetworkError"]);
    // The cross-origin PUT was preflighted; the denied POST went out (as in browsers) but was not readable.
    let methods: Vec<String> = network.requests().iter().map(|r| format!("{} {}", r.method, r.url)).collect();
    assert!(methods.contains(&"OPTIONS https://api.other.com/x".to_string()), "{methods:?}");
    assert_eq!(doc.take_console_messages().iter().filter(|m| m.text.contains("CORS policy")).count(), 1);
}

#[test]
fn the_microtasks_of_one_response_run_before_the_next_response() {
    // Iris B4, step 1: each response is a task of its own
    let network = TestNetwork::new(|_| None);
    let mut doc = doc_with(&network);
    doc.eval(
        "const send = (v) => __blitz_send_message(String(v));
         for (const name of ['a', 'b']) {
             fetch('/' + name).then(() => {
                 send(name);
                 Promise.resolve().then(() => send(name + ' microtask'));
             });
         }",
    );
    let start = Instant::now();
    while network.held.lock().unwrap().len() < 2 {
        assert!(start.elapsed() < Duration::from_secs(5), "the requests never arrived");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Both responses arrive before the next poll, which delivers them together
    let url = Url::parse("https://example.com/").unwrap();
    network.release(Ok(response(&url, 200, &[], "")));
    settle(&mut doc);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let messages = doc.take_messages();
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert_eq!(messages[1], format!("{} microtask", messages[0]), "{messages:?}");
    assert_eq!(messages[3], format!("{} microtask", messages[2]), "{messages:?}");
}
