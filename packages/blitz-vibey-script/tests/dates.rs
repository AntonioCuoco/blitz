//! `Date.parse` and `new Date(string)` with the formats browsers read beyond
//! the specification (`vendor/boa_engine/src/builtins/date/legacy_parse.rs`).
//! Expected values are built in JavaScript, so the tests hold in any time zone.

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

/// Each case is `[string, expected]`, the expected time value as JavaScript
/// (`NaN` for an invalid date). Returns the cases that differ.
fn wrong(cases: &[(&str, &str)]) -> Vec<String> {
    let mut doc = ScriptDocument::from_html("<p>dates</p>", DocumentConfig::default());
    let list: Vec<String> = cases
        .iter()
        .map(|(text, expected)| format!("[{text:?}, {expected}]"))
        .collect();
    doc.eval(&format!(
        "const wrong = []; \
         for (const [text, expected] of [{}]) {{ \
           const got = Date.parse(text); \
           if (!Object.is(got, expected) || !Object.is(new Date(text).getTime(), expected)) \
             wrong.push(text + ' -> ' + got + ', expected ' + expected); \
         }} \
         __blitz_send_message(JSON.stringify(wrong))",
        list.join(", ")
    ));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let message = doc.take_messages().pop().expect("a message");
    serde_json::from_str(&message).expect("a JSON list")
}

#[test]
fn month_day_year_with_slashes_is_local_time() {
    assert_eq!(
        wrong(&[
            ("3/01/2026 00:00:00", "new Date(2026, 2, 1).getTime()"),
            ("3/1/2026", "new Date(2026, 2, 1).getTime()"),
            ("12/31/2026 23:59:59", "new Date(2026, 11, 31, 23, 59, 59).getTime()"),
            ("2026/03/01", "new Date(2026, 2, 1).getTime()"),
            ("2026/3/1 10:30", "new Date(2026, 2, 1, 10, 30).getTime()"),
            ("12/31/99", "new Date(1999, 11, 31).getTime()"),
            ("1/2/30", "new Date(2030, 0, 2).getTime()"),
            ("1.2.2026", "new Date(2026, 0, 2).getTime()"),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn month_names_and_week_days() {
    assert_eq!(
        wrong(&[
            ("March 1, 2026", "new Date(2026, 2, 1).getTime()"),
            ("Mar 1 2026 10:30", "new Date(2026, 2, 1, 10, 30).getTime()"),
            ("1 March 2026", "new Date(2026, 2, 1).getTime()"),
            ("Sunday, March 1, 2026", "new Date(2026, 2, 1).getTime()"),
            ("01-Mar-2026", "new Date(2026, 2, 1).getTime()"),
            ("Sept 9 2026", "new Date(2026, 8, 9).getTime()"),
            ("Jan 2026", "new Date(2026, 0, 1).getTime()"),
            ("Thu Jan 01 1970", "new Date(1970, 0, 1).getTime()"),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn a_space_instead_of_the_t_is_local_time() {
    assert_eq!(
        wrong(&[
            ("2026-03-01 10:00:00", "new Date(2026, 2, 1, 10).getTime()"),
            ("2026-03-01 10:00:00.5", "new Date(2026, 2, 1, 10, 0, 0, 500).getTime()"),
            ("2026-3-1", "new Date(2026, 2, 1).getTime()"),
            // The specification's own formats are unchanged: date-only is UTC.
            ("2026-03-01", "Date.UTC(2026, 2, 1)"),
            ("2026-03-01T10:00:00", "new Date(2026, 2, 1, 10).getTime()"),
            ("2026-03-01T10:00:00Z", "Date.UTC(2026, 2, 1, 10)"),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn twelve_hour_times_and_time_zones() {
    assert_eq!(
        wrong(&[
            ("Mar 1 2026 10:00:00 PM", "new Date(2026, 2, 1, 22).getTime()"),
            ("Mar 1 2026 12:00 AM", "new Date(2026, 2, 1, 0).getTime()"),
            ("Mar 1 2026 12:30 pm", "new Date(2026, 2, 1, 12, 30).getTime()"),
            ("Mar 1 2026 10:00 UTC", "Date.UTC(2026, 2, 1, 10)"),
            ("Mar 1 2026 10:00 EST", "Date.UTC(2026, 2, 1, 15)"),
            ("Mar 1 2026 10:00 GMT-0800", "Date.UTC(2026, 2, 1, 18)"),
            ("3/1/2026 10:00 +01:30", "Date.UTC(2026, 2, 1, 8, 30)"),
            ("Sun, 01 Mar 2026 10:00:00 +0000", "Date.UTC(2026, 2, 1, 10)"),
            // What Chrome's `toString` writes, with the zone name in Italian.
            (
                "Sun Mar 01 2026 10:00:00 GMT+0100 (Ora standard dell’Europa centrale)",
                "Date.UTC(2026, 2, 1, 9)",
            ),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn what_browsers_refuse_stays_invalid() {
    assert_eq!(
        wrong(&[
            ("hello", "NaN"),
            ("", "NaN"),
            ("13/45/2026", "NaN"),
            ("Mar 1 2026 hello", "NaN"),
            ("1/2/3/4", "NaN"),
            ("Mar 1 2026 25:00", "NaN"),
            ("Mar 1 2026 13:00 PM", "NaN"),
            ("-000000-01-01T00:00:00Z", "NaN"),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn foxnews_finds_the_start_of_daylight_saving_time() {
    // foxnews.com's geo.js, as it is: it steps from March 1st looking for the
    // second Sunday. With an invalid date `getMonth()` is NaN, the exit test is
    // never true and the loop never ended. With the date read, it stops at once.
    let mut doc = ScriptDocument::from_html("<p>dates</p>", DocumentConfig::default());
    doc.runtime_limits_mut().set_loop_iteration_limit(10_000);
    doc.eval(
        "const yr = 2026; const dt = new Date('3/01/' + yr + ' 00:00:00'); let found = 0; \
         while (found < 2) { \
           if (dt.getDay() === 0) { found++; } \
           if (found < 2) { dt.setDate(dt.getDate() + 1); } \
           if (dt.getMonth() >= 2) { found = 2; dt.setHours(2); } \
         } \
         __blitz_send_message(dt.getMonth() + '/' + dt.getDate() + ' ' + dt.getHours())",
    );
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), vec!["2/2 2".to_string()]);
}
