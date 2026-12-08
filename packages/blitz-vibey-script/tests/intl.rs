//! `Intl`: Boa's implementation (with bundled ICU4X data) and the gaps filled
//! by `bootstrap/intl.js`

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

/// Evaluate each line on its own document and return what it sent
fn each(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mut doc = ScriptDocument::from_html("<html></html>", DocumentConfig::default());
            doc.execute_scripts();
            doc.eval(&format!(
                "(() => {{ const send = (v) => __blitz_send_message(String(v)); {line} }})()"
            ));
            let errors = doc.take_js_errors();
            assert_eq!(errors, Vec::<String>::new(), "{line}");
            doc.take_messages().join("|")
        })
        .collect()
}

#[test]
fn numbers() {
    let sent = each(&[
        r#"send(new Intl.NumberFormat("en-US").format(1234567.891));"#,
        r#"send((1234.5).toLocaleString("de-DE"));"#,
        r#"send(new Intl.NumberFormat("it-IT", { style: "currency", currency: "EUR" }).format(1234.5));"#,
        r#"send(new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(-5));"#,
        r#"send((3).toLocaleString("en", { style: "currency", currency: "JPY" }));"#,
        r#"send(new Intl.NumberFormat("en", { style: "currency", currency: "EUR", currencyDisplay: "code" }).format(2));"#,
        r#"send(new Intl.NumberFormat("en", { style: "percent" }).format(0.256));"#,
        r#"send(new Intl.NumberFormat("de", { style: "percent", maximumFractionDigits: 1 }).format(0.256));"#,
        r#"send(new Intl.NumberFormat("en", { style: "unit", unit: "kilometer" }).format(5));"#,
        r#"send(new Intl.NumberFormat("en", { style: "unit", unit: "celsius" }).format(21));"#,
        r#"send(new Intl.NumberFormat("en", { style: "unit", unit: "megabyte", unitDisplay: "long" }).format(2));"#,
        r#"send(new Intl.NumberFormat("en", { notation: "compact" }).format(12345));"#,
        r#"send([1, 2].map(new Intl.NumberFormat("en", { minimumFractionDigits: 1 }).format).join(" "));"#,
        r#"send(new Intl.NumberFormat("en", { style: "currency", currency: "USD" }).formatToParts(-1234.5).map((p) => p.type + ":" + p.value).join(" "));"#,
        r#"const o = new Intl.NumberFormat("en", { style: "currency", currency: "usd" }).resolvedOptions(); send(o.style + " " + o.currency + " " + o.minimumFractionDigits);"#,
        r#"send(Intl.NumberFormat("en") instanceof Intl.NumberFormat);"#,
        r#"try { new Intl.NumberFormat("en", { style: "currency" }); } catch (e) { send(e.name); }"#,
    ]);
    assert_eq!(
        sent,
        [
            "1,234,567.891",
            "1.234,5",
            "1234,50\u{a0}€",
            "-$5.00",
            "¥3",
            "EUR\u{a0}2.00",
            "26%",
            "25,6\u{a0}%",
            "5 km",
            "21°C",
            "2 megabytes",
            "12K",
            "1.0 2.0",
            "minusSign:- currency:$ integer:1 group:, integer:234 decimal:. fraction:50",
            "currency USD 2",
            "true",
            "TypeError",
        ]
    );
}

#[test]
fn dates_use_the_local_time_zone() {
    let sent = each(&[
        // The hour the formatter shows is the local hour
        r#"const d = new Date(2026, 6, 1, 15, 4); send(new Intl.DateTimeFormat("en", { hour: "numeric", hour12: false }).format(d) == d.getHours());"#,
        r#"const d = new Date(2026, 0, 15, 9, 5, 7); send(d.toLocaleString("en-US"));"#,
        r#"send(new Date(2026, 0, 15).toLocaleDateString("en-US", { year: "numeric", month: "long", day: "numeric" }));"#,
        r#"send(new Intl.DateTimeFormat("en", { timeZone: "UTC", dateStyle: "medium" }).format(0));"#,
        r#"send(new Intl.DateTimeFormat("en", { timeZone: "utc" }).resolvedOptions().timeZone);"#,
        r#"send(new Intl.DateTimeFormat().resolvedOptions().timeZone.toLowerCase() !== "utc" || new Date(0).getTimezoneOffset() === 0);"#,
        r#"send(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", year: "numeric", month: "short", day: "2-digit", hour: "2-digit", minute: "2-digit" }).formatToParts(Date.UTC(2026, 2, 5, 18, 7)).map((p) => p.type + ":" + p.value).join("|"));"#,
        r#"send(new Intl.DateTimeFormat("en", { timeZone: "UTC", timeZoneName: "short", hour: "numeric" }).format(0));"#,
        r#"send(new Date(NaN).toLocaleString());"#,
        r#"send(new Intl.DateTimeFormat("en", { timeZone: "UTC", hour: "numeric", minute: "2-digit", hour12: false }).format(Date.UTC(2026, 0, 1, 15, 4)) + "|" + new Date(Date.UTC(2026, 0, 1, 0, 30)).toLocaleTimeString("en", { timeZone: "UTC", hourCycle: "h23" }));"#,
    ]);
    assert_eq!(
        sent,
        [
            "true",
            "1/15/2026, 9:05:07\u{202f}AM",
            "January 15, 2026",
            "Jan 1, 1970",
            "UTC",
            "true",
            // Boa ignores `2-digit` for the day and the hour
            "month:Mar|literal: |day:5|literal:, |year:2026|literal:, |hour:6|literal::|minute:07|literal:\u{202f}|dayPeriod:PM",
            "12\u{202f}AM UTC",
            "Invalid Date",
            "15:04|00:30:00",
        ]
    );
}

#[test]
fn relative_time_display_names_and_segmenter() {
    let sent = each(&[
        r#"const f = new Intl.RelativeTimeFormat("en"); send(f.format(3, "day") + "|" + f.format(-1, "hours"));"#,
        r#"const f = new Intl.RelativeTimeFormat("it", { numeric: "auto" }); send(f.format(-1, "day") + "|" + f.format(2, "week"));"#,
        r#"send(new Intl.RelativeTimeFormat("en", { style: "short" }).formatToParts(5, "minute").map((p) => p.type + ":" + p.value).join("|"));"#,
        r#"send(new Intl.DisplayNames(["en"], { type: "region" }).of("IT"));"#,
        r#"send([...new Intl.Segmenter("en", { granularity: "word" }).segment("Hi, it's me")].map((s) => s.segment + (s.isWordLike ? "*" : "")).join("|"));"#,
        r#"send([...new Intl.Segmenter("en").segment("héllo")].length);"#,
        r#"send(new Intl.PluralRules("en-US").select(1) + " " + new Intl.ListFormat("en").format(["a", "b", "c"]));"#,
    ]);
    assert_eq!(
        sent,
        [
            "in 3 days|1 hour ago",
            "ieri|tra 2 settimane",
            "literal:in |integer:5|literal: min.",
            "IT",
            "Hi*|,| |it's*| |me*",
            "5",
            "one a, b, and c",
        ]
    );
}
