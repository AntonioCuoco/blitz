//! Uncaught errors and rejected promises, as the HTML standard reports them
//! to the page (Iris B4, step 6; see `Event loop.md` in Iris).
//!
//! "Report an exception": an error nobody caught fires an `ErrorEvent` at the
//! window, with the message, the file, the line and the column it comes from,
//! and the error itself; `window.onerror` gets them as arguments, and
//! returning `true` from it cancels the event. Only an event nobody cancelled
//! reaches the console (here: the errors the embedder collects). The error of
//! a classic script of another origin is "muted": the page gets
//! `"Script error."` and nothing else, so that it cannot read another site's
//! data through the errors of a resource it loads as a script (the console,
//! which is the user's, still gets the details).
//!
//! The promises rejected without a handler (see
//! [`crate::promise_rejections`]) fire `unhandledrejection`, cancellable,
//! and `rejectionhandled` when a handler comes later, from tasks of their own.
//! An `unhandledrejection` nobody cancelled reaches the console as
//! "Uncaught (in promise)", as in Chrome.

use std::rc::Rc;

use boa_engine::builtins::promise::Promise;
use boa_engine::error::JsErrorSourcePosition;
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsString, JsValue, js_string};
use url::Url;

use super::ScriptRuntime;
use super::event_loop::call_from_engine;
use super::events::call_window_listeners;
use crate::dom::event::{EventRef, create_event};
use crate::dom::{define_value, js_str};
use crate::promise_rejections::RejectionTask;
use crate::state::{DomCtx, Listener};

/// The most classic scripts of another origin remembered as muted. Past it,
/// every script of another origin is muted: never fewer than should be.
pub(crate) const MAX_MUTED_SCRIPT_URLS: usize = 4096;

/// The paths of the engine's own scripts (`<blitz-bootstrap>`,
/// `<blitz-geometry>`): their frames are skipped when looking for where an
/// error comes from, as browsers skip their built-in functions.
pub(crate) const ENGINE_SCRIPT_PREFIX: &str = "<blitz-";

/// Where an error comes from, as `ErrorEvent` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ErrorLocation {
    pub filename: String,
    /// Counted from 1; 0 when unknown.
    pub line: u32,
    /// Counted from 1; 0 when unknown.
    pub column: u32,
}

/// Where an error comes from: the innermost frame of the page's own code in
/// `positions` (innermost first, see [`JsError::source_positions`]). Code
/// without a URL (a `setTimeout("…")` string, an event handler attribute) is
/// named after the document, as in browsers. Without such a frame, as for a
/// syntax error found before the script ran: the script being run
/// (`running_script`, its URL or description) and the position written in
/// the message of a syntax error.
pub(crate) fn choose_error_location(
    positions: &[JsErrorSourcePosition],
    document_url: Option<&str>,
    running_script: Option<&str>,
    syntax_error_message: Option<&str>,
) -> ErrorLocation {
    let name_of = |path: &str| -> String {
        if path.starts_with('<') {
            document_url.unwrap_or("").to_string()
        } else {
            path.to_string()
        }
    };
    if let Some(position) = positions
        .iter()
        .find(|position| !position.path.starts_with(ENGINE_SCRIPT_PREFIX))
    {
        return ErrorLocation {
            filename: name_of(&position.path),
            line: position.line,
            column: position.column,
        };
    }
    let (line, column) = syntax_error_message
        .and_then(syntax_error_position)
        .unwrap_or((0, 0));
    ErrorLocation {
        filename: running_script.map(name_of).unwrap_or_else(|| name_of("<>")),
        line,
        column,
    }
}

/// The position at the end of the message of a syntax error found by Boa's
/// parser: `"… at line 3, col 7"`. `None` for any other message.
pub(crate) fn syntax_error_position(message: &str) -> Option<(u32, u32)> {
    let (_, position) = message.rsplit_once(" at line ")?;
    let (line, column) = position.split_once(", col ")?;
    let is_number = |text: &str| !text.is_empty() && text.len() <= 10 && text.bytes().all(|b| b.is_ascii_digit());
    if !is_number(line) || !is_number(column) {
        return None;
    }
    Some((line.parse().ok()?, column.parse().ok()?))
}

/// Whether a script at `script_url` run by a document at `document_url` is
/// "of another origin" for its errors: fetched over the network from an
/// origin other than the document's. `data:` and `blob:` scripts are the
/// document's own. Script fetches do not check CORS yet, so a `crossorigin`
/// attribute does not unmute a script: never more details than allowed.
pub(crate) fn is_script_of_another_origin(script_url: &Url, document_url: Option<&Url>) -> bool {
    if !matches!(script_url.scheme(), "http" | "https") {
        return false;
    }
    document_url.is_none_or(|document_url| document_url.origin() != script_url.origin())
}

/// The most lines an inline script is moved down by
/// [`inline_script_at_its_line`]: further down, its positions count from its
/// own first line instead, so that a page cannot make every script cost
/// memory in proportion to the size of the document.
pub(crate) const MAX_INLINE_SCRIPT_LINE_OFFSET: u32 = 50_000;

/// The source of an inline script of the parser, moved down to the line of
/// the document its text starts on, so that the lines of its errors count
/// from the start of the document as in browsers.
pub(crate) fn inline_script_at_its_line(text: String, start_line: Option<u32>) -> String {
    let offset = start_line.map_or(0, |line| line.saturating_sub(1));
    if offset == 0 || offset > MAX_INLINE_SCRIPT_LINE_OFFSET {
        return text;
    }
    let mut moved = "\n".repeat(offset as usize);
    moved.push_str(&text);
    moved
}

/// The name of the inline scripts of the document in error reports: its URL,
/// as in browsers.
pub(crate) fn inline_script_name(ctx: &DomCtx) -> String {
    ctx.state
        .borrow()
        .document_url
        .as_ref()
        .map_or_else(|| "<inline script>".to_string(), Url::to_string)
}

/// Remember that the classic script named `script_name` (its URL, for an
/// external one) has its errors muted, if it is of another origin.
pub(crate) fn remember_if_muted(ctx: &DomCtx, script_name: &str) {
    let Ok(script_url) = Url::parse(script_name) else { return };
    let mut state = ctx.state.borrow_mut();
    if !is_script_of_another_origin(&script_url, state.document_url.as_ref()) {
        return;
    }
    if state.muted_script_urls.len() < MAX_MUTED_SCRIPT_URLS {
        state.muted_script_urls.insert(script_name.to_string());
    } else {
        state.muted_script_urls_overflowed = true;
    }
}

/// Whether the errors of code from `filename` are muted (see
/// [`remember_if_muted`]).
fn errors_are_muted(ctx: &DomCtx, filename: &str) -> bool {
    let state = ctx.state.borrow();
    if state.muted_script_urls.contains(filename) {
        return true;
    }
    state.muted_script_urls_overflowed
        && Url::parse(filename)
            .is_ok_and(|url| is_script_of_another_origin(&url, state.document_url.as_ref()))
}

/// Report an uncaught error (the HTML standard's "report an exception"): fire
/// an `ErrorEvent` at the window and, unless a handler cancels it, record it
/// for the embedder to collect via
/// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
/// `what` says what was running (for the record).
pub(crate) fn report_js_error(ctx: &DomCtx, context: &mut Context, what: &str, error: &JsError) {
    report_exception(ctx, context, what, error, None);
}

/// [`report_js_error`] for the error of a script being run: `running_script`
/// (its URL or description) names the file when the error has no position
/// of its own, as a syntax error found before the script ran.
pub(crate) fn report_exception(
    ctx: &DomCtx,
    context: &mut Context,
    what: &str,
    error: &JsError,
    running_script: Option<&str>,
) {
    // Not an error of the page: the page is not told, and the run that was
    // interrupted records it (see [`super::event_loop::run_script`])
    if crate::interruption::is_interruption(error) {
        return;
    }
    #[cfg(feature = "tracing")]
    tracing::error!("Uncaught JS error in {what}: {error}");
    let record = format!("Uncaught JS error in {what}: {error}");
    // An error of an `error` handler is only recorded, never dispatched again
    if std::mem::replace(&mut ctx.state.borrow_mut().dispatching_error_event, true) {
        ctx.state.borrow_mut().record_error(record);
        return;
    }
    let cancelled = dispatch_error_event(ctx, context, error, running_script);
    let mut state = ctx.state.borrow_mut();
    state.dispatching_error_event = false;
    if !cancelled {
        state.record_error(record);
    }
}

/// What an `ErrorEvent` says about an error.
struct ErrorReport {
    message: JsValue,
    location: ErrorLocation,
    error: JsValue,
}

/// The fields of the `ErrorEvent` for `error`, muted if it comes from a
/// classic script of another origin.
fn error_report(ctx: &DomCtx, context: &mut Context, error: &JsError, running_script: Option<&str>) -> ErrorReport {
    let document_url = ctx.state.borrow().document_url.as_ref().map(Url::to_string);
    let syntax_message = error
        .as_native()
        .filter(|native| matches!(native.kind(), boa_engine::JsNativeErrorKind::Syntax))
        .map(|native| native.message().to_string());
    let location = choose_error_location(
        &error.source_positions(),
        document_url.as_deref(),
        running_script,
        syntax_message.as_deref(),
    );
    if errors_are_muted(ctx, &location.filename) {
        return ErrorReport {
            message: js_string!("Script error.").into(),
            location: ErrorLocation { filename: String::new(), line: 0, column: 0 },
            error: JsValue::null(),
        };
    }
    let error_value = error
        .clone()
        .into_opaque(context)
        .unwrap_or_else(|_| js_str(&error.to_string()));
    ErrorReport {
        message: js_str(&uncaught_message(&error_value, context)),
        location,
        error: error_value,
    }
}

/// The message of an uncaught error, as Chrome writes it: `"Uncaught
/// TypeError: …"` for an `Error` (its `name` and `message`, read as Chrome
/// reads them), `"Uncaught "` and the value for a primitive.
fn uncaught_message(value: &JsValue, context: &mut Context) -> String {
    let Some(object) = value.as_object() else {
        let text = value
            .as_string()
            .map(|text| text.to_std_string_lossy())
            .unwrap_or_else(|| value.display().to_string());
        return format!("Uncaught {text}");
    };
    if !object.is::<boa_engine::builtins::error::Error>() {
        return "Uncaught [object Object]".to_string();
    }
    let mut read = |name: JsString| -> Option<String> {
        let value = object.get(name, context).ok()?;
        value.as_string().map(|text| text.to_std_string_lossy())
    };
    let name = read(js_string!("name")).unwrap_or_else(|| "Error".to_string());
    match read(js_string!("message")).filter(|message| !message.is_empty()) {
        Some(message) => format!("Uncaught {name}: {message}"),
        None => format!("Uncaught {name}"),
    }
}

/// Fire the `ErrorEvent` for an uncaught exception at the window: its
/// listeners, then `window.onerror(message, source, lineno, colno, error)`.
/// Returns `true` if it was cancelled (by `preventDefault`, or by `onerror`
/// returning `true`).
fn dispatch_error_event(ctx: &DomCtx, context: &mut Context, error: &JsError, running_script: Option<&str>) -> bool {
    let listeners: Vec<Listener> = {
        let mut state = ctx.state.borrow_mut();
        match state.window_listeners.get_mut("error") {
            Some(listeners) => {
                let cloned = listeners.clone();
                listeners.retain(|l| !l.once);
                cloned
            }
            None => Vec::new(),
        }
    };
    let onerror = context
        .global_object()
        .get(js_string!("onerror"), context)
        .ok()
        .and_then(|handler| handler.as_object().filter(|h| h.is_callable()));
    if listeners.is_empty() && onerror.is_none() {
        return false;
    }

    let report = error_report(ctx, context, error, running_script);
    let filename = js_str(&report.location.filename);
    let line = JsValue::from(report.location.line);
    let column = JsValue::from(report.location.column);
    let event = create_window_event(
        ctx,
        context,
        "ErrorEvent",
        "error",
        true,
        &[
            ("message", report.message.clone()),
            ("filename", filename.clone()),
            ("lineno", line.clone()),
            ("colno", column.clone()),
            ("error", report.error.clone()),
        ],
    );
    let global: JsValue = context.global_object().into();
    define_value(&event, "currentTarget", global.clone(), context);
    define_value(&event, "eventPhase", JsValue::from(2), context);

    for listener in listeners {
        call_from_engine(ctx, context, &listener.callback, &global, &[event.clone().into()], "error event listener");
        if event_flag(&event, |event| event.stopped_immediate.get()) {
            break;
        }
    }
    if let Some(handler) = onerror
        && !event_flag(&event, |event| event.stopped_immediate.get())
    {
        let args = [report.message, filename, line, column, report.error];
        let returned = call_from_engine(ctx, context, &handler, &global, &args, "error event listener");
        // The special error event handling: `true` cancels
        if returned.is_some_and(|value| value.as_boolean() == Some(true)) {
            event_flag(&event, |event| event.prevented.set(true));
        }
    }
    define_value(&event, "currentTarget", JsValue::null(), context);
    define_value(&event, "eventPhase", JsValue::from(0), context);
    event_flag(&event, |event| event.prevented.get())
}

/// Read or set the flags of an event made by Blitz.
fn event_flag<T: Default>(event: &JsObject, f: impl FnOnce(&EventRef) -> T) -> T {
    event.downcast_ref::<EventRef>().map(|event| f(&event)).unwrap_or_default()
}

/// A trusted event targeting the window, made by Blitz, with the prototype of
/// the interface `interface` (`ErrorEvent`, `PromiseRejectionEvent`) and the
/// given fields.
fn create_window_event(
    ctx: &DomCtx,
    context: &mut Context,
    interface: &str,
    name: &str,
    cancelable: bool,
    fields: &[(&str, JsValue)],
) -> JsObject {
    let global: JsValue = context.global_object().into();
    let event = create_event(ctx, name, false, cancelable, &global, context);
    let prototype = context
        .global_object()
        .get(JsString::from(interface), context)
        .ok()
        .and_then(|class| class.as_object())
        .and_then(|class| class.get(js_string!("prototype"), context).ok())
        .and_then(|prototype| prototype.as_object());
    if let Some(prototype) = prototype {
        // Always succeeds: the event is an ordinary extensible object
        let _ = event.set_prototype(Some(prototype));
    }
    for (field, value) in fields {
        define_value(&event, field, value.clone(), context);
    }
    event
}

/// Fire `unhandledrejection` or `rejectionhandled` for `promise` at the
/// window. Returns `(listeners_ran, cancelled)`.
fn fire_promise_rejection_event(
    ctx: &DomCtx,
    context: &mut Context,
    name: &str,
    promise: &JsObject<Promise>,
    cancelable: bool,
) -> (bool, bool) {
    let reason = rejection_reason(promise);
    let event = create_window_event(
        ctx,
        context,
        "PromiseRejectionEvent",
        name,
        cancelable,
        &[("promise", promise.clone().upcast().into()), ("reason", reason)],
    );
    define_value(&event, "eventPhase", JsValue::from(2), context);
    let ran = call_window_listeners(ctx, context, name, &event, true);
    define_value(&event, "currentTarget", JsValue::null(), context);
    define_value(&event, "eventPhase", JsValue::from(0), context);
    (ran, event_flag(&event, |event| event.prevented.get()))
}

/// The reason of a rejected promise (undefined if it is not rejected).
fn rejection_reason(promise: &JsObject<Promise>) -> JsValue {
    promise.borrow().data().rejection_reason().cloned().unwrap_or_default()
}

fn is_handled(promise: &JsObject<Promise>) -> bool {
    promise.borrow().data().is_handled()
}

/// The end of a microtask checkpoint: queue the task that fires
/// `unhandledrejection` for the promises rejected meanwhile (see
/// [`crate::promise_rejections`]).
pub(crate) fn notify_about_rejected_promises(ctx: &DomCtx) {
    let rejections = Rc::clone(&ctx.state.borrow().promise_rejections);
    let untracked = rejections.borrow_mut().queue_notification();
    if untracked > 0 {
        ctx.state.borrow_mut().record_error(format!(
            "{untracked} promises were rejected without a handler past the limit: no unhandledrejection event for them"
        ));
    }
}

impl ScriptRuntime {
    /// Run the tasks that fire the events of rejected promises queued so far,
    /// in order; those they queue wait for the next call. Returns `true` if
    /// any listener ran.
    pub fn run_promise_rejection_tasks(&mut self) -> bool {
        let rejections = Rc::clone(&self.ctx.state.borrow().promise_rejections);
        let waiting = rejections.borrow().waiting_tasks();
        let mut ran = false;
        for _ in 0..waiting {
            let Some(task) = rejections.borrow_mut().take_task() else { break };
            match task {
                RejectionTask::NotifyUnhandled(promises) => {
                    for promise in promises {
                        ran |= self.notify_unhandled_rejection(&promise);
                    }
                }
                RejectionTask::Handled(promise) => {
                    let (listeners_ran, _) =
                        fire_promise_rejection_event(&self.ctx, &mut self.context, "rejectionhandled", &promise, false);
                    ran |= listeners_ran;
                }
            }
        }
        ran
    }

    /// One promise of the "notify about rejected promises" task: fire
    /// `unhandledrejection` if it still has no handler, then report it to the
    /// console unless cancelled, and remember it for `rejectionhandled`.
    fn notify_unhandled_rejection(&mut self, promise: &JsObject<Promise>) -> bool {
        if is_handled(promise) {
            return false;
        }
        let (ran, cancelled) =
            fire_promise_rejection_event(&self.ctx, &mut self.context, "unhandledrejection", promise, true);
        if !cancelled {
            // A string as Chrome writes it, without quotes
            let reason = rejection_reason(promise);
            let reason = match reason.as_string() {
                Some(text) => text.to_std_string_lossy(),
                None => JsError::from_opaque(reason).to_string(),
            };
            self.ctx.state.borrow_mut().record_error(format!("Uncaught (in promise) {reason}"));
        }
        if !is_handled(promise) {
            let rejections = Rc::clone(&self.ctx.state.borrow().promise_rejections);
            rejections.borrow_mut().remember_outstanding(promise);
        }
        ran
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(path: &str, line: u32, column: u32) -> JsErrorSourcePosition {
        JsErrorSourcePosition { path: path.to_string(), line, column }
    }

    #[test]
    fn the_innermost_frame_of_the_page_names_the_error() {
        let positions = [
            position("<blitz-bootstrap>", 900, 3),
            position("https://a.test/lib.js", 12, 5),
            position("https://a.test/page", 40, 1),
        ];
        let location = choose_error_location(&positions, Some("https://a.test/page"), None, None);
        assert_eq!(location, ErrorLocation { filename: "https://a.test/lib.js".into(), line: 12, column: 5 });
    }

    #[test]
    fn code_without_a_url_is_named_after_the_document() {
        let positions = [position("<setTimeout code>", 1, 1)];
        let location = choose_error_location(&positions, Some("https://a.test/page"), None, None);
        assert_eq!(location.filename, "https://a.test/page");
        assert_eq!(location.line, 1);
    }

    #[test]
    fn a_syntax_error_is_placed_by_its_message_in_the_running_script() {
        let location = choose_error_location(
            &[],
            Some("https://a.test/page"),
            Some("https://cdn.test/x.js"),
            Some("expected token ';', got ')' in for statement at line 3, col 9"),
        );
        assert_eq!(location, ErrorLocation { filename: "https://cdn.test/x.js".into(), line: 3, column: 9 });
        let only_engine_frames = [position("<blitz-bootstrap>", 1, 1)];
        let location = choose_error_location(&only_engine_frames, None, None, None);
        assert_eq!(location, ErrorLocation { filename: String::new(), line: 0, column: 0 });
    }

    #[test]
    fn syntax_error_positions_refuse_other_messages() {
        assert_eq!(syntax_error_position("unexpected token ')' at line 2, col 14"), Some((2, 14)));
        assert_eq!(syntax_error_position("x is not defined"), None);
        assert_eq!(syntax_error_position("at line , col 3"), None);
        assert_eq!(syntax_error_position(" at line 2, col 3 and more"), None);
        assert_eq!(syntax_error_position(" at line -2, col 3"), None);
        assert_eq!(syntax_error_position(" at line 99999999999, col 3"), None);
        assert_eq!(syntax_error_position(" at line 2, col 3x"), None);
    }

    #[test]
    fn inline_scripts_move_down_to_their_line_within_the_limit() {
        assert_eq!(inline_script_at_its_line("f()".into(), Some(3)), "\n\nf()");
        assert_eq!(inline_script_at_its_line("f()".into(), Some(1)), "f()");
        assert_eq!(inline_script_at_its_line("f()".into(), Some(0)), "f()");
        assert_eq!(inline_script_at_its_line("f()".into(), None), "f()");
        let far = inline_script_at_its_line("f()".into(), Some(MAX_INLINE_SCRIPT_LINE_OFFSET + 2));
        assert_eq!(far, "f()");
    }

    #[test]
    fn only_network_scripts_of_another_origin_are_muted() {
        let page = Url::parse("https://a.test/page").ok();
        let other = |url: &str| is_script_of_another_origin(&Url::parse(url).expect("a URL"), page.as_ref());
        assert!(other("https://b.test/x.js"));
        assert!(other("http://a.test/x.js"), "another scheme is another origin");
        assert!(other("https://a.test:8443/x.js"), "another port is another origin");
        assert!(!other("https://a.test/x.js"));
        assert!(!other("data:text/javascript,1"));
        assert!(!other("blob:https://a.test/0b9e"));
        assert!(is_script_of_another_origin(&Url::parse("https://b.test/x.js").expect("a URL"), None));
    }
}
