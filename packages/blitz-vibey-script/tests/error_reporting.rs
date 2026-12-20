//! Tests for how uncaught errors and rejected promises reach the page (Iris
//! B4, step 6): the `ErrorEvent` with the file, line and column of the
//! page's code, `window.onerror` and its `true` that cancels, the muted
//! errors of scripts of another origin, and `unhandledrejection` /
//! `rejectionhandled` fired from tasks of their own.

use std::collections::HashMap;

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{FetchError, ScriptDocument, ScriptFetcher};
use url::Url;

const BASE_URL: &str = "https://example.test/page.html";

/// A fetcher serving fixed sources by URL.
struct FixedSources(HashMap<String, String>);

impl ScriptFetcher for FixedSources {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        self.0
            .get(url.as_str())
            .cloned()
            .ok_or_else(|| FetchError::InvalidData(format!("no source for {url}")))
    }
}

fn page_with_sources(html: &str, sources: &[(&str, &str)]) -> ScriptDocument {
    let config = DocumentConfig {
        base_url: Some(BASE_URL.to_string()),
        ..Default::default()
    };
    let sources = sources.iter().map(|(url, code)| (url.to_string(), code.to_string())).collect();
    let mut doc = ScriptDocument::from_html(html, config).with_fetcher(FixedSources(sources));
    doc.execute_scripts();
    doc
}

fn page(html: &str) -> ScriptDocument {
    page_with_sources(html, &[])
}

/// Poll until the timers set to 0 and the tasks they queue have run
fn settle(doc: &mut ScriptDocument) {
    for _ in 0..10 {
        doc.poll(None);
    }
}

/// What the page logged in `globalThis.log`
fn log(doc: &mut ScriptDocument) -> String {
    let shown = doc.eval_value("log.join(' | ')").unwrap_or_else(|error| panic!("reading the log threw {error}"));
    shown.trim_matches('"').to_string()
}

#[test]
fn the_error_event_names_the_file_line_and_column_of_the_page() {
    // Lines of the document: the throw is on line 7
    let html = "<!doctype html>
<html><body>
<script>
  globalThis.log = [];
  addEventListener('error', (e) => log.push([e instanceof ErrorEvent, e.isTrusted, e.message, e.filename, e.lineno, e.colno > 0, e.error instanceof Error].join(', ')));
  setTimeout(() => {
    throw new Error('boom');
  }, 0);
</script>
</body></html>";
    let mut doc = page(html);
    settle(&mut doc);
    assert_eq!(log(&mut doc), format!("true, true, Uncaught Error: boom, {BASE_URL}, 7, true, true"));
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 1, "not cancelled: the console gets it too: {errors:?}");
}

#[test]
fn onerror_gets_five_arguments_and_returning_true_cancels() {
    let html = "<script>
  globalThis.log = [];
  onerror = (message, source, line, column, error) => {
    log.push([message, source, line, column > 0, error instanceof TypeError].join(', '));
    return true;
  };
  setTimeout(() => { null.x; }, 0);
</script>";
    let mut doc = page(html);
    settle(&mut doc);
    let logged = log(&mut doc);
    assert!(logged.starts_with("Uncaught TypeError: "), "{logged}");
    assert!(logged.ends_with(&format!(", {BASE_URL}, 7, true, true")), "{logged}");
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "cancelled: not for the console");
}

#[test]
fn errors_of_the_engine_s_own_code_point_to_the_page() {
    // `new PromiseRejectionEvent('x')` throws inside the engine's bootstrap
    let html = "<script>
  globalThis.log = [];
  onerror = (message, source, line) => { log.push(source + ':' + line); return true; };
  setTimeout(() => {
    new PromiseRejectionEvent('x');
  }, 0);
</script>";
    let mut doc = page(html);
    settle(&mut doc);
    assert_eq!(log(&mut doc), format!("{BASE_URL}:5"));
}

#[test]
fn scripts_of_another_origin_report_script_error_without_details() {
    let html = "<script>
  globalThis.log = [];
  onerror = (...args) => { log.push(args.map(String).join(', ')); };
</script>
<script src=\"https://other.test/lib.js\"></script>
<script src=\"https://example.test/own.js\"></script>";
    let mut doc = page_with_sources(
        html,
        &[
            ("https://other.test/lib.js", "var secret = 1;\nnull.x;"),
            ("https://example.test/own.js", "\n\nundefined_variable;"),
        ],
    );
    settle(&mut doc);
    let logged = log(&mut doc);
    let lines: Vec<&str> = logged.split(" | ").collect();
    assert_eq!(lines[0], "Script error., , 0, 0, null");
    assert!(lines[1].starts_with("Uncaught ReferenceError: "), "{logged}");
    assert!(lines[1].contains(", https://example.test/own.js, 3, "), "{logged}");
    let errors = doc.take_js_errors();
    assert!(errors[0].contains("TypeError"), "the console keeps the details: {errors:?}");
}

#[test]
fn a_syntax_error_names_its_script_and_line() {
    let html = "<script>
  globalThis.log = [];
  onerror = (message, source, line, column) => { log.push([source, line, column > 0].join(', ')); };
</script>
<script src=\"https://example.test/broken.js\"></script>
<script>
  for (;) {}
</script>";
    let mut doc = page_with_sources(html, &[("https://example.test/broken.js", "\nvar a = ;")]);
    settle(&mut doc);
    assert_eq!(log(&mut doc), format!("https://example.test/broken.js, 2, true | {BASE_URL}, 7, true"));
}

#[test]
fn an_unhandled_rejection_fires_from_a_task_and_reaches_the_console_unless_cancelled() {
    let html = "<script>
  globalThis.log = [];
  const promise = Promise.reject('first');
  addEventListener('unhandledrejection', (e) => {
    log.push([e.type, e instanceof PromiseRejectionEvent, e.isTrusted, e.cancelable, e.promise === promise, e.reason].join(', '));
  }, { once: true });
  Promise.resolve().then(() => log.push('microtask'));
  setTimeout(() => {
    onunhandledrejection = (e) => { log.push('handler ' + e.reason); e.preventDefault(); };
    Promise.reject('second');
  }, 0);
  log.push('script end');
</script>";
    let mut doc = page(html);
    // A task of its own, before the page's `load`: after the microtasks
    assert_eq!(
        log(&mut doc),
        "script end | microtask | unhandledrejection, true, true, true, true, first"
    );
    settle(&mut doc);
    assert_eq!(
        log(&mut doc),
        "script end | microtask | unhandledrejection, true, true, true, true, first | handler second"
    );
    assert_eq!(doc.take_js_errors(), ["Uncaught (in promise) first"]);
}

#[test]
fn rejections_of_the_parser_s_scripts_come_before_domcontentloaded_and_load() {
    let html = "<script>
  globalThis.log = [];
  addEventListener('unhandledrejection', (e) => { e.preventDefault(); log.push('unhandledrejection ' + e.reason); });
  document.addEventListener('DOMContentLoaded', () => { log.push('DOMContentLoaded'); Promise.reject('from DOMContentLoaded'); });
  addEventListener('load', () => log.push('load ' + document.readyState));
  Promise.reject('from the script');
</script>";
    let mut doc = page(html);
    assert_eq!(
        log(&mut doc),
        "unhandledrejection from the script | DOMContentLoaded | unhandledrejection from DOMContentLoaded | load complete"
    );
}

#[test]
fn a_rejection_handled_in_the_same_task_fires_nothing() {
    let html = "<script>
  globalThis.log = [];
  addEventListener('unhandledrejection', () => log.push('unhandledrejection'));
  const promise = Promise.reject('reason');
  Promise.resolve().then(() => promise.catch(() => log.push('catch')));
</script>";
    let mut doc = page(html);
    settle(&mut doc);
    assert_eq!(log(&mut doc), "catch");
    assert!(doc.take_js_errors().is_empty());
}

#[test]
fn a_late_handler_fires_rejectionhandled_with_the_same_promise() {
    let html = "<script>
  globalThis.log = [];
  addEventListener('unhandledrejection', (e) => { e.preventDefault(); log.push('unhandledrejection'); });
  addEventListener('rejectionhandled', (e) => log.push(['rejectionhandled', e.promise === promise, e.reason, e.cancelable].join(', ')));
  const promise = Promise.reject('late');
  setTimeout(() => {
    setTimeout(() => promise.catch(() => log.push('catch')), 0);
  }, 0);
</script>";
    let mut doc = page(html);
    settle(&mut doc);
    assert_eq!(log(&mut doc), "unhandledrejection | catch | rejectionhandled, true, late, false");
}

#[test]
fn a_failing_module_fires_error_not_unhandledrejection() {
    let html = "<script>
  globalThis.log = [];
  addEventListener('unhandledrejection', () => log.push('unhandledrejection'));
  addEventListener('error', (e) => { e.preventDefault(); log.push('error ' + e.error.message); });
</script>
<script type=\"module\">throw new Error('in module');</script>";
    let mut doc = page(html);
    settle(&mut doc);
    assert_eq!(log(&mut doc), "error in module");
}

#[test]
fn the_promise_rejection_event_constructor_requires_a_promise() {
    let mut doc = page("<script></script>");
    let shown = doc.eval_value(
        "const p = Promise.resolve();
         const e = new PromiseRejectionEvent('x', { promise: p, reason: 1, cancelable: true });
         let missing = 'no error';
         try { new PromiseRejectionEvent('x', {}); } catch (error) { missing = error.name; }
         let no_new = 'no error';
         try { PromiseRejectionEvent('x', { promise: p }); } catch (error) { no_new = error.name; }
         [e.promise === p, e.reason, e.cancelable, e.bubbles, e instanceof Event, missing, no_new].join(', ')",
    );
    assert_eq!(shown.as_deref(), Ok("\"true, 1, true, false, true, TypeError, TypeError\""));
}

#[test]
fn a_document_parsed_by_the_embedder_keeps_the_lines_of_its_scripts() {
    let html = "<!doctype html>
<script>globalThis.log = [];
  onerror = (message, source, line) => { log.push(line); return true; };
</script>
<script>
  undefined_variable;
</script>";
    let config = DocumentConfig {
        base_url: Some(BASE_URL.to_string()),
        ..Default::default()
    };
    let (parsed, lines) = blitz_html::HtmlDocument::from_html_with_script_lines(html, config);
    assert_eq!(lines.len(), 2);
    let mut doc = ScriptDocument::from_base_document(parsed.into()).with_script_start_lines(lines);
    doc.execute_scripts();
    assert_eq!(log(&mut doc), "6");
}

/// Where `onerror` says the error of `code` happened, as `line:column`, with
/// `code` starting on line 6 of the document
fn error_position_of(code: &str) -> String {
    let html = format!(
        "<script>
globalThis.log = [];
onerror = (message, source, line, column) => {{ log.push(line + ':' + column); return true; }};
</script>
<script>
{code}
</script>"
    );
    let mut doc = page(&html);
    log(&mut doc)
}

#[test]
fn a_name_that_is_not_defined_is_found_where_chrome_finds_it() {
    // Each line and column is the one Chrome gives for the same page
    let cases = [
        ("undefined_name;", "6:1"),
        ("1 + undefined_name;", "6:5"),
        ("let a = undefined_name;", "6:9"),
        ("var b = undefined_name;", "6:9"),
        ("const c = undefined_name;", "6:11"),
        ("if (undefined_name) {}", "6:5"),
        ("for (const k of undefined_name) {}", "6:17"),
        ("f(undefined_name);\nfunction f() {}", "6:3"),
        ("function f() {\n  let q = 1;\n  return undefined_name;\n}\nf();", "8:10"),
        ("function g() {\n  let q = 1;\n  let r = undefined_name;\n}\ng();", "8:11"),
        ("const h = () =>\n  undefined_name;\nh();", "7:3"),
        ("{ early; let early = 1; }", "6:3"),
        // A `let` captured by a closure lives in an environment, not in a register
        ("function outer() {\n  const read = () => 1 + later;\n  read();\n  let later = 1;\n}\nouter();", "7:26"),
        ("with ({}) {\n  undefined_name;\n}", "7:3"),
    ];
    for (code, expected) in cases {
        assert_eq!(error_position_of(code), expected, "for {code:?}");
    }
}

#[test]
fn an_error_with_no_position_of_its_own_has_the_line_of_its_statement() {
    // Boa gives no position to these operations: the line is the one of the
    // statement, the column the start of its main expression
    let cases = [
        ("for (const k of 5) {}", "6:17"),
        ("let { a } = null;", "6:5"),
        ("function f() {\n  let q = 1;\n  q = 1n + 1;\n}\nf();", "8:3"),
        ("while ('x' in 5) {}", "6:8"),
    ];
    for (code, expected) in cases {
        assert_eq!(error_position_of(code), expected, "for {code:?}");
    }
}
