//! Tests for scripts inserted by script (Iris B4, step 5): prepared inside
//! the insertion (removing them does not stop them), fetched without blocking
//! the page, run as tasks of their own with their `load` or `error` event,
//! in insertion order unless async, and delaying the window's `load` event.
//! The fetcher here holds every download until the test answers it.

use std::cell::RefCell;
use std::rc::Rc;

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{DefaultScriptFetcher, FetchError, ScriptDocument, ScriptFetcher, ScriptReply};
use url::Url;

const BASE_URL: &str = "https://example.test/";

/// The downloads started by the page, waiting for the test to answer them
#[derive(Clone, Default)]
struct HeldDownloads(Rc<RefCell<Vec<(Url, ScriptReply)>>>);

impl HeldDownloads {
    fn urls(&self) -> Vec<String> {
        self.0.borrow().iter().map(|(url, _)| url.path().to_string()).collect()
    }

    /// Answer the download of `path` (and give it to the page)
    fn answer(&self, path: &str, result: Result<&str, &str>) {
        let index = self.0.borrow().iter().position(|(url, _)| url.path() == path);
        let index = index.unwrap_or_else(|| panic!("no download of {path}: {:?}", self.urls()));
        let (_, reply) = self.0.borrow_mut().remove(index);
        reply.send(result.map(str::to_owned).map_err(|message| FetchError::InvalidData(message.to_owned())));
    }

    /// Drop the download of `path` without answering
    fn drop_download(&self, path: &str) {
        self.0.borrow_mut().retain(|(url, _)| url.path() != path);
    }
}

/// A fetcher that holds the downloads of inserted scripts. Blocking fetches
/// (module imports) only work for `data:` URLs, and fail otherwise so that a
/// test notices one.
struct HoldingFetcher(HeldDownloads);

impl ScriptFetcher for HoldingFetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        match url.scheme() {
            "data" => DefaultScriptFetcher.fetch(url),
            _ => Err(FetchError::InvalidData(format!("blocking fetch of {url}"))),
        }
    }

    fn start_fetch(&self, url: &Url, reply: ScriptReply) {
        self.0.0.borrow_mut().push((url.clone(), reply));
    }
}

fn config() -> DocumentConfig {
    DocumentConfig {
        base_url: Some(BASE_URL.to_string()),
        ..Default::default()
    }
}

fn page_with(html: &str) -> (ScriptDocument, HeldDownloads) {
    let held = HeldDownloads::default();
    let mut doc = ScriptDocument::from_html(html, config()).with_fetcher(HoldingFetcher(held.clone()));
    doc.execute_scripts();
    (doc, held)
}

fn page() -> (ScriptDocument, HeldDownloads) {
    page_with("<html><body><div id=\"box\"></div><script>globalThis.log = []</script></body></html>")
}

/// Run `code`, check it threw nothing, and give back its result as text
/// (strings without their quotes)
fn eval(doc: &mut ScriptDocument, code: &str) -> String {
    let result = doc.eval_value(code);
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "unexpected JS errors: {errors:?}");
    let shown = result.unwrap_or_else(|error| panic!("{code} threw {error}"));
    shown.trim_matches('"').to_string()
}

/// What the page logged (whatever errors it recorded meanwhile)
fn log(doc: &mut ScriptDocument) -> String {
    let shown = doc.eval_value("log.join(',')").unwrap_or_else(|error| panic!("reading the log threw {error}"));
    shown.trim_matches('"').to_string()
}

/// Code that makes an external script logging `name`, with `load` and
/// `error` listeners that log too
const MAKE_SCRIPT: &str = "globalThis.script = (name) => {
    const s = document.createElement('script');
    s.src = name + '.js';
    s.onload = () => log.push(name + ' load');
    s.onerror = () => log.push(name + ' error');
    return s;
};";

#[test]
fn an_inserted_external_script_runs_as_a_task_of_its_own() {
    let (mut doc, held) = page();
    eval(&mut doc, MAKE_SCRIPT);
    eval(
        &mut doc,
        "document.body.append(script('a'));
         Promise.resolve().then(() => log.push('promise'));
         log.push('after append');",
    );
    assert_eq!(held.urls(), ["/a.js"], "the download starts inside the insertion");
    assert_eq!(log(&mut doc), "after append,promise");
    doc.poll(None);
    assert_eq!(log(&mut doc), "after append,promise", "no source yet: nothing runs");
    held.answer(
        "/a.js",
        Ok("log.push('a ran, current ' + document.currentScript.src); Promise.resolve().then(() => log.push('a microtask'))"),
    );
    assert!(doc.next_timer_deadline().is_some_and(|deadline| deadline <= doc.clock_now()));
    doc.poll(None);
    assert_eq!(
        log(&mut doc),
        "after append,promise,a ran, current https://example.test/a.js,a microtask,a load"
    );
    assert_eq!(eval(&mut doc, "String(document.currentScript)"), "null");
}

#[test]
fn a_script_removed_right_after_insertion_still_runs() {
    let (mut doc, held) = page();
    eval(&mut doc, MAKE_SCRIPT);
    eval(&mut doc, "const s = script('removed'); document.body.append(s); s.remove();");
    held.answer("/removed.js", Ok("log.push('removed ran')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "removed ran,removed load");
}

#[test]
fn scripts_set_not_async_run_in_insertion_order() {
    let (mut doc, held) = page();
    eval(&mut doc, MAKE_SCRIPT);
    eval(
        &mut doc,
        "const first = script('first'), second = script('second');
         log.push(first.async, first.hasAttribute('async'));
         first.async = false; second.async = false;
         log.push(first.async);
         document.body.append(first, second);",
    );
    held.answer("/second.js", Ok("log.push('second ran')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "true,false,false", "the second waits for the first");
    held.answer("/first.js", Ok("log.push('first ran')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "true,false,false,first ran,first load,second ran,second load");
}

#[test]
fn async_scripts_run_as_soon_as_their_source_arrives() {
    let (mut doc, held) = page();
    eval(&mut doc, MAKE_SCRIPT);
    eval(&mut doc, "document.body.append(script('first'), script('second'));");
    held.answer("/second.js", Ok("log.push('second ran')"));
    doc.poll(None);
    held.answer("/first.js", Ok("log.push('first ran')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "second ran,second load,first ran,first load");
}

#[test]
fn a_failed_download_fires_error_and_keeps_its_place() {
    let (mut doc, held) = page();
    eval(&mut doc, MAKE_SCRIPT);
    eval(
        &mut doc,
        "const scripts = ['missing', 'dropped', 'fine'].map(script);
         for (const s of scripts) s.async = false;
         document.body.append(...scripts);",
    );
    held.answer("/fine.js", Ok("log.push('fine ran')"));
    held.answer("/missing.js", Err("404"));
    held.drop_download("/dropped.js");
    doc.poll(None);
    assert_eq!(log(&mut doc), "missing error,dropped error,fine ran,fine load");
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_eq!(
        errors,
        [
            "failed to fetch script https://example.test/missing.js: invalid script data: 404",
            "failed to fetch script https://example.test/dropped.js: the script download was dropped",
        ]
    );
}

#[test]
fn a_script_that_cannot_be_fetched_gets_its_error_as_a_task() {
    let (mut doc, held) = page();
    eval(
        &mut doc,
        "const s = document.createElement('script');
         s.setAttribute('src', '');
         s.onerror = () => log.push('error');
         document.body.append(s);
         const local = document.createElement('script');
         local.src = 'file:///etc/passwd';
         local.onerror = () => log.push('local error');
         document.body.append(local);
         log.push('after append');",
    );
    assert!(held.urls().is_empty());
    assert_eq!(log(&mut doc), "after append");
    doc.poll(None);
    assert_eq!(log(&mut doc), "after append,error,local error");
    assert_eq!(doc.take_js_errors().len(), 2);
}

#[test]
fn the_load_event_waits_for_the_scripts_inserted_while_loading() {
    let (mut doc, held) = page_with(
        "<html><body><script>
           globalThis.log = [];
           addEventListener('DOMContentLoaded', () => log.push('DOMContentLoaded ' + document.readyState));
           addEventListener('load', () => log.push('load ' + document.readyState));
           const s = document.createElement('script');
           s.src = 'analytics.js';
           document.head.append(s);
         </script></body></html>",
    );
    assert_eq!(log(&mut doc), "DOMContentLoaded interactive");
    doc.poll(None);
    assert_eq!(eval(&mut doc, "document.readyState"), "interactive");
    held.answer("/analytics.js", Ok("log.push('analytics ran')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "DOMContentLoaded interactive,analytics ran,load complete");
}

#[test]
fn inserted_modules_and_import_maps_run_as_tasks() {
    let (mut doc, _held) = page();
    eval(
        &mut doc,
        "const map = document.createElement('script');
         map.type = 'importmap';
         map.textContent = JSON.stringify({ imports: { lib: 'data:text/javascript,export const name = \"lib\"' } });
         document.head.append(map);
         const module = document.createElement('script');
         module.type = 'module';
         module.textContent = \"import { name } from 'lib'; log.push('module ran ' + name + ' ' + document.currentScript)\";
         document.body.append(module);
         log.push('after append');",
    );
    assert_eq!(log(&mut doc), "after append");
    doc.poll(None);
    assert_eq!(log(&mut doc), "after append,module ran lib null");
}

#[test]
fn nomodule_empty_and_data_block_scripts_do_not_run() {
    let (mut doc, held) = page();
    eval(
        &mut doc,
        "const nomodule = document.createElement('script');
         nomodule.noModule = true;
         nomodule.src = 'legacy.js';
         nomodule.onerror = nomodule.onload = () => log.push('legacy event');
         document.body.append(nomodule);
         const empty = document.createElement('script');
         document.body.append(empty);
         const data = document.createElement('script');
         data.type = 'text/plain';
         data.textContent = \"log.push('data ran')\";
         document.body.append(data);
         empty.textContent = \"log.push('empty ran')\";
         document.body.append(empty);",
    );
    doc.poll(None);
    assert!(held.urls().is_empty(), "nomodule scripts are not fetched");
    assert_eq!(log(&mut doc), "empty ran", "an empty script is not started: moving it with text runs it");
}

#[test]
fn contextual_fragment_scripts_run_in_order() {
    let (mut doc, held) = page();
    eval(
        &mut doc,
        "const range = document.createRange();
         range.selectNodeContents(document.body);
         const fragment = range.createContextualFragment('<script src=\"one.js\"></script><script src=\"two.js\"></script>');
         log.push([...fragment.querySelectorAll('script')].map(s => s.async).join());
         document.body.append(fragment);",
    );
    held.answer("/two.js", Ok("log.push('two')"));
    held.answer("/one.js", Ok("log.push('one')"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "false,false,one,two");
}

#[test]
fn the_default_fetcher_still_runs_inserted_scripts_as_tasks() {
    let mut doc = ScriptDocument::from_html(
        "<html><body><script>globalThis.log = []</script></body></html>",
        DocumentConfig::default(),
    );
    doc.execute_scripts();
    eval(
        &mut doc,
        "const s = document.createElement('script');
         s.src = 'data:text/javascript,log.push(\"data ran\")';
         s.onload = () => log.push('load');
         document.body.append(s);
         log.push('after append');",
    );
    assert_eq!(log(&mut doc), "after append");
    assert!(doc.next_timer_deadline().is_some_and(|deadline| deadline <= doc.clock_now()));
    doc.poll(None);
    assert_eq!(log(&mut doc), "after append,data ran,load");
}

#[test]
fn the_waiting_scripts_have_a_cap() {
    let (mut doc, held) = page();
    eval(
        &mut doc,
        "for (let i = 0; i < 4097; i++) {
             const s = document.createElement('script');
             s.src = 'many/' + i + '.js';
             if (i === 4096) s.onerror = () => log.push('extra error');
             document.body.append(s);
         }",
    );
    assert_eq!(held.urls().len(), 4096);
    assert_eq!(doc.network_requests_in_flight(), 4096);
    doc.poll(None);
    assert_eq!(log(&mut doc), "extra error");
    assert!(doc.take_js_errors().iter().any(|error| error.contains("too many inserted scripts")));
}

#[test]
fn scripts_written_by_document_write_run_before_the_next_parser_script() {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body>
           <script>
             globalThis.log = [1];
             document.write('<script src="data:text/javascript,log.push(3)"><\/script>');
             log.push(2);
           </script>
           <script>log.push(4)</script>
         </body></html>"#,
        DocumentConfig::default(),
    );
    doc.execute_scripts();
    assert_eq!(log(&mut doc), "1,2,3,4");
    // A script inserted by script is not the parser's: its writes are ignored, as in Chrome
    eval(
        &mut doc,
        "const s = document.createElement('script');
         s.src = 'data:text/javascript,document.write(\"<p id=late>late</p>\")';
         document.body.append(s);",
    );
    doc.poll(None);
    assert_eq!(eval(&mut doc, "String(document.getElementById('late'))"), "null");
}

#[test]
fn an_async_script_written_by_document_write_does_not_block_the_parser() {
    let (mut doc, held) = page_with(
        r#"<html><body>
           <script>
             globalThis.log = [1];
             document.write('<script async src="slow.js"><\/script>');
           </script>
           <script>log.push(2)</script>
         </body></html>"#,
    );
    assert_eq!(log(&mut doc), "1,2", "the next parser script does not wait");
    assert_eq!(held.urls(), ["/slow.js"]);
    held.answer("/slow.js", Ok("log.push(3)"));
    doc.poll(None);
    assert_eq!(log(&mut doc), "1,2,3");
}
