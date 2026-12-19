//! Tests for the rendering update (Iris B4, step 4): `requestAnimationFrame`
//! with a list and ids of its own, one rendering update per frame with the
//! standard's steps in the standard's order, the `ResizeObserver` depth
//! loop, and hidden pages. The clock is virtual, so frame times are exact.

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

const PAGE: &str = "<html><body style=\"margin: 0\">\
    <div id=\"outer\" style=\"width: 100px\"><div id=\"inner\" style=\"width: 50px; height: 10px\"></div></div>\
    </body></html>";

/// The most polls one test runs: a page whose frames never end stops here.
const MAX_POLLS: usize = 10_000;

fn virtual_doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(PAGE, DocumentConfig::default()).with_virtual_time();
    doc.inner_mut().set_viewport(Viewport::new(800, 600, 1.0, ColorScheme::Light));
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

/// Move the virtual clock from one thing to do to the next, as the WPT
/// runner does, up to `budget` from now
fn run_for(doc: &mut ScriptDocument, budget: Duration) {
    let end = doc.clock_now() + budget;
    for _ in 0..MAX_POLLS {
        match doc.next_timer_deadline() {
            Some(deadline) if deadline <= end => {
                doc.advance_clock_to(deadline);
                doc.poll(None);
            }
            _ => {
                doc.advance_clock_to(end);
                return;
            }
        }
    }
    panic!("still busy after {MAX_POLLS} polls");
}

#[test]
fn animation_frame_ids_are_their_own() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => {}, 0); setTimeout(() => {}, 0);
         const frame = requestAnimationFrame(() => log.push('frame ran'));
         log.push('first frame id ' + frame);
         clearTimeout(frame); clearInterval(frame);
         const timer = setTimeout(() => log.push('timer ran'), 0);
         cancelAnimationFrame(timer);",
    );
    run_for(&mut doc, Duration::from_millis(50));
    assert_eq!(eval(&mut doc, "log.join(',')"), "first frame id 1,timer ran,frame ran");
}

#[test]
fn the_callbacks_of_one_frame_share_its_time_with_microtasks_between_them() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         let first_time;
         requestAnimationFrame((time) => {
             first_time = time;
             log.push('a');
             Promise.resolve().then(() => log.push('microtask after a'));
         });
         requestAnimationFrame((time) => {
             log.push(time === first_time ? 'b, same time' : 'b, other time');
             log.push(time <= performance.now() ? 'not in the future' : 'in the future');
         });",
    );
    run_for(&mut doc, Duration::from_millis(50));
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "a,microtask after a,b, same time,not in the future"
    );
}

#[test]
fn a_callback_registered_during_a_frame_runs_at_the_next_one() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         requestAnimationFrame((time) => {
             log.push('outer');
             requestAnimationFrame((later) => log.push('nested, ' + Math.round(later - time) + ' ms later'));
         });
         requestAnimationFrame(() => log.push('sibling'));",
    );
    run_for(&mut doc, Duration::from_millis(100));
    assert_eq!(eval(&mut doc, "log.join(',')"), "outer,sibling,nested, 17 ms later");
}

#[test]
fn a_callback_cancelled_by_an_earlier_one_of_the_same_frame_does_not_run() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         let second;
         requestAnimationFrame(() => { log.push('1'); cancelAnimationFrame(second); });
         second = requestAnimationFrame(() => log.push('2'));
         requestAnimationFrame(() => log.push('3'));",
    );
    run_for(&mut doc, Duration::from_millis(50));
    assert_eq!(eval(&mut doc, "log.join(',')"), "1,3");
}

#[test]
fn frames_come_at_most_every_16_ms_and_only_when_wanted() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.frames = 0;
         const step = () => { if (++frames < 1000) requestAnimationFrame(step); };
         requestAnimationFrame(step);",
    );
    run_for(&mut doc, Duration::from_millis(1000));
    // 60 frames a second, the first one right away
    let frames: u32 = eval(&mut doc, "frames").parse().unwrap();
    assert!((60..=61).contains(&frames), "{frames} frames");
    // Nothing waits for a frame any more: none is asked for
    eval(&mut doc, "frames = 1000;");
    run_for(&mut doc, Duration::from_millis(100));
    assert_eq!(doc.next_timer_deadline(), None);
}

#[test]
fn request_animation_frame_needs_a_function() {
    let mut doc = virtual_doc();
    assert_eq!(
        eval(
            &mut doc,
            "try { requestAnimationFrame('code'); 'no error' } catch (error) { error.constructor.name }"
        ),
        "TypeError"
    );
}

#[test]
fn the_steps_of_a_frame_run_in_the_standard_order() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         addEventListener('resize', () => {
             log.push('resize');
             Promise.resolve().then(() => log.push('microtask after resize'));
         });
         matchMedia('(min-width: 700px)').addEventListener('change', (e) => log.push('media ' + e.matches));
         const inner = document.getElementById('inner');
         new ResizeObserver(() => {
             log.push('resize observer');
             Promise.resolve().then(() => log.push('microtask after resize observer'));
         }).observe(inner);
         new IntersectionObserver(() => log.push('intersection observer')).observe(inner);",
    );
    // The observers' first look
    run_for(&mut doc, Duration::from_millis(50));
    eval(&mut doc, "log = [];");
    doc.inner_mut().set_viewport(Viewport::new(400, 600, 1.0, ColorScheme::Light));
    eval(
        &mut doc,
        "requestAnimationFrame(() => {
             log.push('animation frame');
             document.getElementById('inner').style.width = '20px';
         });",
    );
    run_for(&mut doc, Duration::from_millis(50));
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "resize,microtask after resize,media false,animation frame,resize observer,microtask after resize observer"
    );
}

#[test]
fn resize_observers_go_deeper_in_the_same_frame_and_report_what_is_left() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         globalThis.errors = [];
         addEventListener('error', (e) => { errors.push(e.message); e.preventDefault(); });
         const outer = document.getElementById('outer');
         const inner = document.getElementById('inner');
         let round = 0;
         new ResizeObserver((entries) => {
             round++;
             log.push('round ' + round + ': ' + entries.map((e) => e.target.id).join('+'));
             // Growing the deeper target: delivered in this frame
             if (round === 1) inner.style.width = '60px';
         }).observe(outer);
         new ResizeObserver((entries) => {
             const width = entries[0].contentRect.width;
             log.push('inner observer: ' + width);
             // Growing the shallower target from the deeper round: left
             // for the next frame
             if (width === 60) outer.style.width = '300px';
         }).observe(inner);",
    );
    doc.advance_clock_to(doc.clock_now() + Duration::from_millis(20));
    doc.update_the_rendering();
    // The page cancelled the error event: the console does not get it
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        eval(&mut doc, "log.join(' | ')"),
        "round 1: outer | inner observer: 50 | inner observer: 60"
    );
    assert!(eval(&mut doc, "errors.join()").contains("undelivered notifications"));
    // The next frame delivers the shallower change
    doc.advance_clock_to(doc.clock_now() + Duration::from_millis(20));
    doc.update_the_rendering();
    assert_eq!(eval(&mut doc, "log.slice(3).join(' | ')"), "round 2: outer");
}

#[test]
fn a_hidden_page_has_no_frames_and_slow_timers() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         globalThis.ticks = 0;
         document.addEventListener('visibilitychange', () => log.push('visibilitychange ' + document.visibilityState + ' ' + document.hidden));
         setInterval(() => ticks++, 10);",
    );
    doc.set_page_visible(false);
    assert!(!doc.page_visible());
    eval(&mut doc, "requestAnimationFrame(() => log.push('frame'));");
    run_for(&mut doc, Duration::from_millis(3000));
    // A frame never came; the interval ran about once a second
    let ticks: u32 = eval(&mut doc, "ticks").parse().unwrap();
    assert!((2..=4).contains(&ticks), "{ticks} ticks");
    assert_eq!(eval(&mut doc, "log.join(',')"), "visibilitychange hidden true");
    // Shown again: the frame comes, the interval speeds up again
    doc.set_page_visible(true);
    eval(&mut doc, "ticks = 0;");
    run_for(&mut doc, Duration::from_millis(100));
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "visibilitychange hidden true,visibilitychange visible false,frame"
    );
    let ticks: u32 = eval(&mut doc, "ticks").parse().unwrap();
    assert!(ticks >= 9, "{ticks} ticks");
    // Showing a shown page fires nothing
    doc.set_page_visible(true);
    assert_eq!(eval(&mut doc, "log.length"), "3");
}

#[test]
fn an_animation_frame_callback_that_throws_does_not_stop_the_others() {
    let mut doc = virtual_doc();
    eval(
        &mut doc,
        "globalThis.log = [];
         requestAnimationFrame(() => { throw new Error('first failed'); });
         requestAnimationFrame(() => log.push('second ran'));",
    );
    run_for(&mut doc, Duration::from_millis(50));
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(eval(&mut doc, "log.join(',')"), "second ran");
}
