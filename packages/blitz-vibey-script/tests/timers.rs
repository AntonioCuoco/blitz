//! Tests for timers as the HTML standard runs them (Iris B4, step 3): in
//! order of deadline and then of creation, one task each, nested timers
//! clamped to 4 ms from the sixth level, `setTimeout("code")`, and the
//! timeout converted as a WebIDL `long`. The clock is virtual, so the times
//! the pages see are exact.

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

const PAGE: &str = "<html><body><div id=\"box\"></div></body></html>";

/// The most polls one test runs: a page whose timers never end stops here.
const MAX_POLLS: usize = 10_000;

fn virtual_doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(PAGE, DocumentConfig::default()).with_virtual_time();
    doc.execute_scripts();
    doc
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

/// Move the virtual clock from timer to timer, as the WPT runner does, up to
/// `budget` from now
fn run_timers_for(doc: &mut ScriptDocument, budget: Duration) {
    let end = doc.clock_now() + budget;
    for _ in 0..MAX_POLLS {
        match doc.next_timer_deadline() {
            Some(deadline) if deadline <= end => {
                doc.advance_clock_to(deadline);
                doc.poll(None);
            }
            _ => return,
        }
    }
    panic!("the timers were still due after {MAX_POLLS} polls");
}

#[test]
fn timers_with_the_same_deadline_run_in_the_order_they_were_set() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => log.push('timeout'), 0);
         const id = setInterval(() => { log.push('interval'); clearInterval(id); }, 0);
         for (let i = 0; i < 10; i++) setTimeout(() => log.push(i), 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(50));
    assert_eq!(eval(&mut doc, "log.join(',')"), "timeout,interval,0,1,2,3,4,5,6,7,8,9");
}

#[test]
fn a_timer_cleared_by_an_earlier_timer_of_the_same_round_does_not_run() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => { log.push('first'); clearTimeout(second); }, 0);
         const second = setTimeout(() => log.push('second'), 0);
         setTimeout(() => log.push('third'), 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(50));
    assert_eq!(eval(&mut doc, "log.join(',')"), "first,third");
}

#[test]
fn nested_timers_wait_at_least_four_ms_from_the_sixth_level() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.waits = [];
         let previous = performance.now();
         let level = 0;
         const step = () => {
             const now = performance.now();
             waits.push(Math.round(now - previous));
             previous = now;
             if (++level < 9) setTimeout(step, 0);
         };
         setTimeout(step, 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(100));
    // The first timer was set by a script (level 0): the timers set by the
    // tasks at levels 1 to 5 are not clamped, the next ones are
    assert_eq!(eval(&mut doc, "waits.join(',')"), "0,0,0,0,0,0,4,4,4");
}

#[test]
fn a_timer_set_in_a_microtask_does_not_inherit_the_nesting_level() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.waits = [];
         let level = 0;
         const step = () => {
             if (++level < 8) { setTimeout(step, 0); return; }
             queueMicrotask(() => {
                 const set_at = performance.now();
                 setTimeout(() => waits.push(Math.round(performance.now() - set_at)), 1);
             });
         };
         setTimeout(step, 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(100));
    assert_eq!(eval(&mut doc, "waits.join(',')"), "1");
}

#[test]
fn an_interval_is_clamped_once_nested_deep_enough_and_keeps_its_id() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.waits = [];
         globalThis.same_id = true;
         let previous = performance.now();
         const id = setInterval(() => {
             const now = performance.now();
             waits.push(Math.round(now - previous));
             previous = now;
             if (waits.length === 8) clearInterval(id);
         }, 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(100));
    assert_eq!(eval(&mut doc, "waits.join(',')"), "0,0,0,0,0,0,4,4");
    // Cleared by its own callback: no more runs
    run_timers_for(&mut doc, Duration::from_millis(100));
    assert_eq!(eval(&mut doc, "waits.length"), "8");
}

#[test]
fn a_string_handler_runs_as_a_classic_script() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(\"log.push('from code'); var declared_by_timer = 1;\", 0);
         setTimeout({ toString() { return \"log.push('from toString')\"; } }, 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(50));
    assert_eq!(eval(&mut doc, "log.join(',')"), "from code,from toString");
    // Global code: its declarations are globals
    assert_eq!(eval(&mut doc, "typeof declared_by_timer"), "number");
}

#[test]
fn the_handler_is_turned_into_code_when_the_timer_is_set() {
    // The "evil spec example" of WPT: `toString` runs inside `setTimeout`,
    // so the timer it sets comes first
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = '';
         globalThis.logger = (s) => { log += s + ' '; };
         setTimeout({ toString() {
             setTimeout(\"logger('ONE')\", 100);
             return \"logger('TWO')\";
         } }, 100);",
    );
    run_timers_for(&mut doc, Duration::from_millis(200));
    assert_eq!(eval(&mut doc, "log"), "ONE TWO ");
}

#[test]
fn errors_of_a_string_handler_reach_the_error_listeners() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         addEventListener('error', (event) => {
             log.push('error: ' + (event instanceof ErrorEvent) + ' ' + (event.error && event.error.message));
             event.preventDefault();
         });
         setTimeout(\"throw new Error('from code')\", 0);
         setTimeout('this is not javascript', 0);
         setTimeout(() => log.push('next timer'), 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(50));
    // Both events were cancelled: the console gets neither
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let log = eval(&mut doc, "log.join('|')");
    assert!(log.starts_with("error: true from code|error: true "), "{log}");
    assert!(log.ends_with("|next timer"), "{log}");
}

#[test]
fn the_timeout_is_converted_as_a_webidl_long() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => log.push('2^32 + 1 is 1'), 4294967297);
         setTimeout(() => log.push('2^32 is 0'), 4294967296);
         setTimeout(() => log.push('ten'), 10);
         setTimeout(() => log.push('-1 is 0'), -1);
         setTimeout(() => log.push('NaN is 0'), NaN);
         setTimeout(() => log.push('2^31 is negative, so 0'), 2147483648);
         setTimeout(() => log.push('text 5'), '5');",
    );
    run_timers_for(&mut doc, Duration::from_millis(50));
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "2^32 is 0,-1 is 0,NaN is 0,2^31 is negative, so 0,2^32 + 1 is 1,text 5,ten"
    );
}

#[test]
fn set_timeout_without_a_handler_throws_a_type_error() {
    let mut doc = virtual_doc();
    assert_eq!(
        eval(
            &mut doc,
            "try { setTimeout(); 'no error' } catch (error) { error.constructor.name }"
        ),
        "TypeError"
    );
    // An undefined handler is code too: `undefined`, which does nothing
    assert_eq!(eval(&mut doc, "setTimeout(undefined) > 0"), "true");
    run_timers_for(&mut doc, Duration::from_millis(10));
}

#[test]
fn clear_timeout_takes_a_webidl_long_and_ignores_unknown_ids() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         const id = setTimeout(() => log.push('cleared timer ran'), 0);
         clearTimeout(String(id));
         clearTimeout(-1); clearTimeout(0); clearTimeout(NaN); clearTimeout(99999); clearTimeout();
         setTimeout(() => log.push('other timer ran'), 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(10));
    assert_eq!(eval(&mut doc, "log.join(',')"), "other timer ran");
}

#[test]
fn thousands_of_timers_run_over_several_rounds_in_order() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         for (let i = 0; i < 2000; i++) setTimeout(() => log.push(i), 0);",
    );
    doc.poll(None);
    let after_one_round: usize = eval(&mut doc, "log.length").parse().unwrap();
    assert!(after_one_round > 0 && after_one_round < 2000, "{after_one_round}");
    run_timers_for(&mut doc, Duration::from_millis(10));
    assert_eq!(eval(&mut doc, "log.length"), "2000");
    assert_eq!(eval(&mut doc, "log.every((value, index) => value === index)"), "true");
}

#[test]
fn each_timer_is_a_task_with_its_own_microtasks() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => { log.push('t1'); Promise.resolve().then(() => log.push('p1')); }, 0);
         setTimeout(\"log.push('t2'); Promise.resolve().then(() => log.push('p2'));\", 0);
         setTimeout(() => log.push('t3'), 0);",
    );
    run_timers_for(&mut doc, Duration::from_millis(10));
    assert_eq!(eval(&mut doc, "log.join(',')"), "t1,p1,t2,p2,t3");
}
