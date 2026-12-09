//! Tests for navigation and console APIs used by an embedding browser: the
//! `submit` event, navigation requested by script (`location`, `window.open`,
//! `form.submit()`), and console capture / evaluation.

use std::sync::{Arc, Mutex};

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::events::{BlitzKeyEvent, DomEvent, DomEventData, EventDispatchSource, KeyState};
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_vibey_script::{ConsoleLevel, ConsoleMessage, ScriptDocument};
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};

/// Records the navigations a document requests
#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);

impl NavigationProvider for Recorder {
    fn navigate_to(&self, options: NavigationOptions) {
        self.0
            .lock()
            .unwrap()
            .push((options.method.to_string(), options.url.to_string()));
    }
}

fn doc_with_navigation(html: &str) -> (ScriptDocument, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let config = DocumentConfig {
        base_url: Some("https://example.com/app/page.html".to_string()),
        navigation_provider: Some(recorder.clone()),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(html, config);
    doc.execute_scripts();
    (doc, recorder)
}

fn navigations(recorder: &Recorder) -> Vec<(String, String)> {
    std::mem::take(&mut recorder.0.lock().unwrap())
}

/// Evaluate `code`, which reports results with `send(value)`, and return them.
/// Fails on uncaught JavaScript errors.
fn run(doc: &mut ScriptDocument, code: &str) -> Vec<String> {
    doc.eval(&format!(
        "(() => {{ const send = (v) => __blitz_send_message(String(v)); {code} }})()"
    ));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

fn click(doc: &mut ScriptDocument, selector: &str) {
    let event = {
        let inner = doc.inner();
        let id = inner.query_selector(selector).unwrap().unwrap();
        DomEvent::new(
            id,
            inner
                .get_node(id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            inner.frame_time(),
        )
    };
    doc.dispatch_dom_event(event);
    // The click's default action queues the `submit` event: dispatch it
    doc.poll(None);
}

const LOGIN_FORM: &str = r#"
    <html><body>
        <form id="f" action="/login">
            <input id="email" name="email" value="a@b.c">
            <input id="pw" type="password" name="pw" value="x">
            <button id="go">Entra</button>
        </form>
    </body></html>
"#;

#[test]
fn clicking_a_submit_button_fires_submit_then_navigates() {
    let (mut doc, recorder) = doc_with_navigation(LOGIN_FORM);
    run(
        &mut doc,
        r#"document.getElementById("f").addEventListener("submit", (e) => {
            __blitz_send_message(`submit ${e.cancelable} ${e.bubbles} ${e.submitter && e.submitter.id}`);
        });"#,
    );
    click(&mut doc, "#go");
    assert_eq!(doc.take_messages(), vec!["submit true true go"]);
    assert_eq!(
        navigations(&recorder),
        vec![(
            "GET".to_string(),
            "https://example.com/login?email=a%40b.c&pw=x".to_string()
        )]
    );
}

#[test]
fn prevented_submit_does_not_navigate() {
    // What Vue's `@submit.prevent` and React's `onSubmit` handlers do
    let (mut doc, recorder) = doc_with_navigation(LOGIN_FORM);
    run(
        &mut doc,
        r#"document.body.addEventListener("submit", (e) => {
            e.preventDefault();
            __blitz_send_message("handled by script");
        });"#,
    );
    click(&mut doc, "#go");
    assert_eq!(doc.take_messages(), vec!["handled by script"]);
    assert_eq!(navigations(&recorder), Vec::new());
}

#[test]
fn enter_in_a_field_submits_through_the_default_button() {
    // Two text fields: without the default button Enter would not submit
    let (mut doc, recorder) = doc_with_navigation(LOGIN_FORM);
    run(
        &mut doc,
        r#"document.getElementById("f").addEventListener("submit", (e) => {
            e.preventDefault();
            __blitz_send_message(`submit by ${e.submitter && e.submitter.id}`);
        });
        document.getElementById("pw").focus();"#,
    );
    doc.poll(None);
    // Text fields get their editor when the document is resolved
    doc.inner_mut().resolve_at_time_origin();
    let pw = doc.inner().query_selector("#pw").unwrap().unwrap();
    let enter = BlitzKeyEvent {
        key: Key::Named(NamedKey::Enter),
        code: Code::Enter,
        modifiers: Modifiers::empty(),
        location: Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
        text: Some("\r".into()),
    };
    let now = doc.inner().frame_time();
    doc.dispatch_dom_event(DomEvent::new(
        pw,
        DomEventData::KeyDown(enter),
        EventDispatchSource::Input,
        now,
    ));
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), vec!["submit by go"]);
    assert_eq!(navigations(&recorder), Vec::new());
}

#[test]
fn form_submit_skips_the_event_and_request_submit_fires_it() {
    let (mut doc, recorder) = doc_with_navigation(LOGIN_FORM);
    let out = run(
        &mut doc,
        r#"const form = document.getElementById("f");
        let events = 0;
        form.addEventListener("submit", (e) => { events += 1; e.preventDefault(); });
        form.submit();
        send(`after submit(): ${events}`);
        form.requestSubmit();
        send(`after requestSubmit(): ${events}`);
        send(`div has submit: ${typeof document.createElement("div").submit}`);"#,
    );
    assert_eq!(
        out,
        vec![
            "after submit(): 0",
            "after requestSubmit(): 1",
            "div has submit: undefined"
        ]
    );
    // Only `submit()` navigated: `requestSubmit()`'s event was cancelled
    assert_eq!(
        navigations(&recorder),
        vec![(
            "GET".to_string(),
            "https://example.com/login?email=a%40b.c&pw=x".to_string()
        )]
    );
}

#[test]
fn location_assignments_navigate() {
    let (mut doc, recorder) = doc_with_navigation("<html><body></body></html>");
    run(
        &mut doc,
        r#"location.href = "other.html";
        location.assign("/root?x=1");
        location.replace("https://elsewhere.org/");
        location.pathname = "/p";
        location.reload();
        window.open("popup.html", "_blank");"#,
    );
    let urls: Vec<String> = navigations(&recorder)
        .into_iter()
        .map(|(_, url)| url)
        .collect();
    assert_eq!(
        urls,
        vec![
            "https://example.com/app/other.html",
            "https://example.com/root?x=1",
            "https://elsewhere.org/",
            "https://example.com/p",
            "https://example.com/app/page.html",
            "https://example.com/app/popup.html",
        ]
    );
    // The page keeps its location until the embedder replaces the document
    assert_eq!(
        run(&mut doc, "send(location.href)"),
        vec!["https://example.com/app/page.html"]
    );
}

#[test]
fn fragment_changes_and_history_stay_in_the_document() {
    let (mut doc, recorder) = doc_with_navigation(
        r#"<html><body><div id="top"></div><h2 id="sezione">x</h2></body></html>"#,
    );
    let out = run(
        &mut doc,
        r#"addEventListener("hashchange", (e) => __blitz_send_message(`hashchange ${e.newURL}`));
        location.hash = "sezione";
        history.pushState({}, "", "/spa/route?q=2");
        send(`${location.href} ${location.pathname} ${location.search} ${location.hash}`);"#,
    );
    // The `hashchange` event is fired from a task
    doc.advance_clock_to(doc.clock_now() + std::time::Duration::from_millis(5));
    std::thread::sleep(std::time::Duration::from_millis(5));
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    // `pushState` replaced the fragment URL before the `hashchange` task ran
    assert_eq!(
        out,
        vec!["https://example.com/spa/route?q=2 /spa/route ?q=2 "]
    );
    assert_eq!(
        doc.take_messages(),
        vec!["hashchange https://example.com/app/page.html#sezione"]
    );
    assert_eq!(navigations(&recorder), Vec::new());
}

#[test]
fn console_messages_are_captured_with_their_level() {
    let (mut doc, _) = doc_with_navigation("<html><body></body></html>");
    doc.eval(r#"console.log("a", 1); console.info("i"); console.warn("w"); console.error("e"); console.debug("d");"#);
    let messages = doc.take_console_messages();
    let message = |level, text: &str| ConsoleMessage {
        level,
        text: text.to_string(),
    };
    assert_eq!(
        messages,
        vec![
            message(ConsoleLevel::Log, "a 1"),
            message(ConsoleLevel::Info, "i"),
            message(ConsoleLevel::Warn, "w"),
            message(ConsoleLevel::Error, "e"),
            message(ConsoleLevel::Log, "d"),
        ]
    );
    assert!(doc.take_console_messages().is_empty());
}

#[test]
fn eval_value_returns_results_and_errors() {
    let (mut doc, _) = doc_with_navigation("<html><body><p id=x>ciao</p></body></html>");
    assert_eq!(doc.eval_value("1 + 2"), Ok("3".to_string()));
    assert_eq!(
        doc.eval_value("document.getElementById('x').textContent"),
        Ok("\"ciao\"".to_string())
    );
    assert_eq!(doc.eval_value("var kept = 5"), Ok("undefined".to_string()));
    assert_eq!(doc.eval_value("kept * 2"), Ok("10".to_string()));
    let error = doc.eval_value("throw new TypeError('nope')").unwrap_err();
    assert!(
        error.contains("TypeError") && error.contains("nope"),
        "{error}"
    );
    let error = doc.eval_value("1 +").unwrap_err();
    assert!(error.contains("SyntaxError"), "{error}");
    // Errors from the console are the user's, not the page's
    assert!(doc.take_js_errors().is_empty());
}
