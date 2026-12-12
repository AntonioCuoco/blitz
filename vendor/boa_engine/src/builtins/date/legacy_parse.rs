//! Iris patch: the date strings browsers read beyond the three formats of the
//! specification.
//!
//! `Date.parse` may read "implementation-specific" formats, and every browser
//! does: `"3/01/2026 00:00:00"`, `"March 1, 2026"`, `"2026-03-01 10:00:00"`,
//! `"Sun Mar 01 2026 10:00:00 GMT+0100 (CET)"`. Pages rely on them: foxnews.com
//! steps a `new Date("3/01/" + year + " 00:00:00")` a day at a time until the
//! second Sunday of March; with an invalid date the loop never ended.
//!
//! The rules are V8's legacy parser (`src/date/dateparser-inl.h`), the one most
//! pages are tested against:
//! - numbers followed by `:` are the time, `.` after the seconds starts the
//!   milliseconds, `am`/`pm` after a time makes it a 12-hour time;
//! - up to three other numbers and a month name make the day. Without a month
//!   name the order is year-month-day if the first number cannot be a day,
//!   otherwise month-day-year; with one, day-year or year-day the same way.
//!   Missing parts are 1, a missing year is 2001, and years 0-49 and 50-99 are
//!   2000-2049 and 1950-1999;
//! - `UTC`, `GMT`, `UT`, `Z` and the US zone names after a number set the zone,
//!   and a sign after the time or after `GMT` starts an offset (`+1`, `+0100`,
//!   `+01:00`). Without a zone the time is local;
//! - words before the first number (week days) and text in parentheses are
//!   ignored; any other word, or a sign or `)` in the wrong place, makes the
//!   string invalid.

use super::utils::{make_date, make_day, make_time, time_clip, utc_t};
use crate::context::HostHooks;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token<'a> {
    /// Digits, with their value (capped) and their text.
    Number(u64, &'a str),
    /// A word, as the keyword it stands for (see [`keyword`]).
    Word(&'static str),
    Symbol(char),
    Space,
    /// Something ignored: text in parentheses.
    Skipped,
    End,
}

#[derive(Clone, Copy)]
struct Tokens<'a> {
    rest: &'a str,
}

impl<'a> Tokens<'a> {
    fn next(&mut self) -> Token<'a> {
        let Some(c) = self.rest.chars().next() else {
            return Token::End;
        };
        if c.is_ascii_digit() {
            let end = self
                .rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(self.rest.len());
            let (digits, rest) = self.rest.split_at(end);
            self.rest = rest;
            let value = digits.bytes().fold(0u64, |n, d| {
                n.saturating_mul(10).saturating_add(u64::from(d - b'0'))
            });
            return Token::Number(value, digits);
        }
        if c.is_alphabetic() {
            let end = self
                .rest
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(self.rest.len());
            let (word, rest) = self.rest.split_at(end);
            self.rest = rest;
            return Token::Word(keyword(&word.to_lowercase()));
        }
        if c.is_whitespace() {
            self.rest = self.rest.trim_start();
            return Token::Space;
        }
        self.rest = &self.rest[c.len_utf8()..];
        if c == '(' {
            let mut depth = 1;
            while depth > 0 {
                let Some(c) = self.rest.chars().next() else {
                    break;
                };
                self.rest = &self.rest[c.len_utf8()..];
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            return Token::Skipped;
        }
        Token::Symbol(c)
    }

    fn peek(&self) -> Token<'a> {
        let mut copy = *self;
        copy.next()
    }

    fn skip_symbol(&mut self, symbol: char) -> bool {
        if self.peek() == Token::Symbol(symbol) {
            self.next();
            true
        } else {
            false
        }
    }
}

/// The keyword a word stands for, as V8 matches them: by the first three
/// letters, and longer words only for month names (`"sept"`, `"march"`).
/// Anything else is `""`, a word to ignore or reject.
fn keyword(word: &str) -> &'static str {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    const OTHERS: [&str; 14] = [
        "am", "pm", "ut", "utc", "z", "gmt", "cdt", "cst", "edt", "est", "mdt", "mst", "pdt",
        "pst",
    ];
    let prefix = word.get(..3).unwrap_or(word);
    if let Some(month) = MONTHS.iter().find(|m| **m == prefix) {
        return month;
    }
    OTHERS.iter().find(|k| **k == word).copied().unwrap_or("")
}

fn month_number(word: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    MONTHS.iter().position(|m| *m == word).map(|i| i as u64 + 1)
}

/// The offset in hours of a zone name, for the names V8 knows.
fn zone_hours(word: &str) -> Option<i64> {
    Some(match word {
        "ut" | "utc" | "z" | "gmt" => 0,
        "cdt" => -5,
        "cst" => -6,
        "edt" => -4,
        "est" => -5,
        "mdt" => -6,
        "mst" => -7,
        "pdt" => -7,
        "pst" => -8,
        _ => return None,
    })
}

const fn is_day(n: u64) -> bool {
    1 <= n && n <= 31
}

const fn is_month(n: u64) -> bool {
    1 <= n && n <= 12
}

/// Hours, minutes, seconds, milliseconds, filled in order.
#[derive(Default)]
struct Time {
    parts: [u64; 4],
    count: usize,
    /// 0 for `am`, 12 for `pm`.
    half: Option<u64>,
}

impl Time {
    fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn add(&mut self, n: u64) -> bool {
        if self.count == 4 {
            return false;
        }
        self.parts[self.count] = n;
        self.count += 1;
        true
    }

    /// The last part given: no more parts after it.
    fn add_final(&mut self, n: u64) -> bool {
        let added = self.add(n);
        self.count = 4;
        added
    }

    /// Whether `n` can be the next part of a time started with `:`.
    fn is_expecting(&self, n: u64) -> bool {
        match self.count {
            1 => n < 60,
            2 => n < 60,
            3 => n < 1000,
            _ => false,
        }
    }

    fn write(&self) -> Option<[u64; 4]> {
        let [mut hour, minute, second, ms] = self.parts;
        if let Some(half) = self.half {
            if hour > 12 {
                return None;
            }
            hour = hour % 12 + half;
        }
        let valid = hour < 24 && minute < 60 && second < 60 && ms < 1000;
        let midnight = hour == 24 && minute == 0 && second == 0 && ms == 0;
        (valid || midnight).then_some([hour, minute, second, ms])
    }
}

/// The zone offset, in minutes, once a sign or a name has been read.
#[derive(Default)]
struct Zone {
    sign: Option<i64>,
    hour: Option<u64>,
    minute: Option<u64>,
}

impl Zone {
    fn set_hours(&mut self, hours: i64) {
        self.sign = Some(if hours < 0 { -1 } else { 1 });
        self.hour = Some(hours.unsigned_abs());
        self.minute = Some(0);
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    /// After `+01:` the minutes are still to come.
    fn is_expecting(&self, n: u64) -> bool {
        self.hour.is_some() && self.minute.is_none() && n < 60
    }

    fn offset_minutes(&self) -> Option<i64> {
        let sign = self.sign?;
        let hour = i64::try_from(self.hour.unwrap_or(0)).ok()?;
        let minute = i64::try_from(self.minute.unwrap_or(0)).ok()?;
        Some(sign * (hour.checked_mul(60)?.checked_add(minute)?))
    }
}

/// The milliseconds of a fraction: `5` is 500, `05` is 50, only the first
/// three digits count.
fn milliseconds(digits: &str) -> u64 {
    let mut ms = 0;
    for i in 0..3 {
        let digit = digits.as_bytes().get(i).map_or(0, |d| u64::from(d - b'0'));
        ms = ms * 10 + digit;
    }
    ms
}

/// Parses `text` with the legacy rules, as a time value in milliseconds.
pub(super) fn parse(text: &str, hooks: &dyn HostHooks) -> Option<i64> {
    let mut tokens = Tokens { rest: text };
    let mut day: Vec<u64> = Vec::with_capacity(3);
    let mut named_month = None;
    let mut time = Time::default();
    let mut zone = Zone::default();
    let mut has_read_number = false;

    loop {
        let token = tokens.next();
        match token {
            Token::End => break,
            Token::Number(n, _) => {
                has_read_number = true;
                if tokens.skip_symbol(':') {
                    if tokens.skip_symbol(':') {
                        // `10::` is 10:00.
                        if !time.is_empty() {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        if !time.add(n) {
                            return None;
                        }
                        tokens.skip_symbol('.');
                    }
                } else if tokens.peek() == Token::Symbol('.') && time.is_expecting(n) {
                    tokens.next();
                    time.add(n);
                    let Token::Number(_, fraction) = tokens.next() else {
                        return None;
                    };
                    time.add_final(milliseconds(fraction));
                } else if zone.is_expecting(n) {
                    zone.minute = Some(n);
                } else if time.is_expecting(n) {
                    time.add_final(n);
                    // The time must end at a space, the end, `Z` or a sign.
                    match tokens.peek() {
                        Token::End | Token::Space | Token::Symbol('+' | '-') => {}
                        Token::Word("z") => {}
                        _ => return None,
                    }
                } else {
                    if day.len() == 3 {
                        return None;
                    }
                    day.push(n);
                    tokens.skip_symbol('-');
                }
            }
            Token::Word(word) => {
                if let ("am" | "pm", false) = (word, time.is_empty()) {
                    time.half = Some(if word == "pm" { 12 } else { 0 });
                } else if let Some(month) = month_number(word) {
                    named_month = Some(month);
                    tokens.skip_symbol('-');
                } else if let (Some(hours), true) = (zone_hours(word), has_read_number) {
                    zone.set_hours(hours);
                } else {
                    // Unknown words are only allowed before the first number,
                    // and apart from it.
                    if has_read_number || matches!(tokens.peek(), Token::Number(..)) {
                        return None;
                    }
                }
            }
            Token::Symbol(sign @ ('+' | '-')) if zone.is_utc() || !time.is_empty() => {
                zone.sign = Some(if sign == '-' { -1 } else { 1 });
                let (n, length) = match tokens.peek() {
                    Token::Number(n, digits) => {
                        tokens.next();
                        (n, digits.len())
                    }
                    _ => (0, 0),
                };
                has_read_number = true;
                if tokens.peek() == Token::Symbol(':') {
                    zone.hour = Some(n);
                    zone.minute = None;
                } else if length <= 2 {
                    zone.hour = Some(n);
                    zone.minute = Some(0);
                } else if length <= 4 {
                    zone.hour = Some(n / 100);
                    zone.minute = Some(n % 100);
                } else {
                    return None;
                }
            }
            Token::Symbol('+' | '-' | ')') if has_read_number => return None,
            Token::Symbol(_) | Token::Space | Token::Skipped => {}
        }
    }

    // The day: missing parts are 1.
    if day.is_empty() {
        return None;
    }
    day.resize(3, 1);
    let (year, month, date) = match named_month {
        None if !is_day(day[0]) => (day[0], day[1], day[2]),
        None => (day[2], day[0], day[1]),
        Some(month) if !is_day(day[0]) => (day[0], month, day[1]),
        Some(month) => (day[1], month, day[0]),
    };
    let year = match year {
        0..=49 => year + 2000,
        50..=99 => year + 1900,
        _ => year,
    };
    if !is_month(month) || !is_day(date) {
        return None;
    }

    let [hour, minute, second, ms] = time.write()?;
    #[allow(clippy::cast_precision_loss)]
    let local = make_date(
        make_day(year as f64, (month - 1) as f64, date as f64),
        make_time(hour as f64, minute as f64, second as f64, ms as f64),
    );
    #[allow(clippy::cast_precision_loss)]
    let t = match zone.offset_minutes() {
        Some(offset) => local - offset as f64 * 60_000.0,
        None => utc_t(local, hooks),
    };
    let t = time_clip(t);
    #[allow(clippy::cast_possible_truncation)]
    t.is_finite().then_some(t as i64)
}
