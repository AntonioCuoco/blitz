//! Iris patch: the length no JavaScript string may exceed, and the ways to
//! build a string that respect it.
//!
//! `boa_string` cannot report an error: its constructors allocate whatever
//! they are asked for, and a failed allocation ends the process. So every
//! built-in whose result can be longer than its inputs goes through here, and
//! throws a `RangeError` *before* allocating, as V8 does.

use std::fmt;

use crate::{JsError, JsNativeError, JsResult, JsStr, JsString, string::JsStrVariant};

/// V8's maximum on 64-bit computers. Pages are tested on Chrome: one that goes
/// too far must see the same error, at the same length.
pub(crate) const MAX_STRING_LENGTH: usize = (1 << 29) - 24;

/// The error of a string that would be too long, with V8's message.
#[cold]
pub(crate) fn invalid_string_length() -> JsError {
    JsNativeError::range()
        .with_message("Invalid string length")
        .into()
}

/// Throws if a string of `length` code units would be too long.
#[inline]
pub(crate) fn check_string_length(length: usize) -> JsResult<()> {
    if length > MAX_STRING_LENGTH {
        return Err(invalid_string_length());
    }
    Ok(())
}

/// The string-concatenation of `parts`, or a `RangeError` if it is too long.
#[inline]
pub(crate) fn concat_strings(parts: &[JsStr<'_>]) -> JsResult<JsString> {
    let length = parts
        .iter()
        .fold(0usize, |length, part| length.saturating_add(part.len()));
    check_string_length(length)?;
    Ok(JsString::concat_array(parts))
}

/// The code units collected so far: one byte each until one does not fit.
enum CodeUnits {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

/// Collects a string piece by piece, and refuses the piece that would make it
/// too long.
pub(crate) struct StringAccumulator {
    units: CodeUnits,
}

/// Makes room for `additional` elements, doubling the capacity as `Vec` does,
/// but never beyond what the longest string needs.
fn reserve_within_limit<T>(units: &mut Vec<T>, additional: usize) {
    let needed = units.len() + additional;
    if needed > units.capacity() {
        let capacity = needed.max(units.capacity().saturating_mul(2).min(MAX_STRING_LENGTH));
        units.reserve_exact(capacity - units.len());
    }
}

/// Appends `piece` over and over, `additional` elements in all: a multiple of
/// its length, not zero. Each copy is as long as all those made so far.
fn extend_repeated<T: Copy>(units: &mut Vec<T>, piece: impl Iterator<Item = T>, additional: usize) {
    let start = units.len();
    units.extend(piece);
    loop {
        let copied = units.len() - start;
        let missing = additional - copied;
        if missing == 0 {
            return;
        }
        units.extend_from_within(start..start + copied.min(missing));
    }
}

impl StringAccumulator {
    pub(crate) const fn new() -> Self {
        Self {
            units: CodeUnits::Latin1(Vec::new()),
        }
    }

    pub(crate) fn len(&self) -> usize {
        match &self.units {
            CodeUnits::Latin1(units) => units.len(),
            CodeUnits::Utf16(units) => units.len(),
        }
    }

    fn check_additional(&self, additional: usize) -> JsResult<()> {
        check_string_length(self.len().saturating_add(additional))
    }

    /// The collected code units as UTF-16, with room for `additional` more.
    fn utf16_with_room_for(&mut self, additional: usize) -> &mut Vec<u16> {
        if let CodeUnits::Latin1(latin1) = &self.units {
            let mut utf16 = Vec::new();
            reserve_within_limit(&mut utf16, latin1.len() + additional);
            utf16.extend(latin1.iter().copied().map(u16::from));
            self.units = CodeUnits::Utf16(utf16);
        }
        let CodeUnits::Utf16(units) = &mut self.units else {
            unreachable!("just converted to UTF-16")
        };
        reserve_within_limit(units, additional);
        units
    }

    /// Appends a string.
    pub(crate) fn push_str(&mut self, string: JsStr<'_>) -> JsResult<()> {
        self.check_additional(string.len())?;
        match (string.variant(), &mut self.units) {
            (JsStrVariant::Latin1(string), CodeUnits::Latin1(units)) => {
                reserve_within_limit(units, string.len());
                units.extend_from_slice(string);
            }
            (JsStrVariant::Latin1(string), CodeUnits::Utf16(units)) => {
                reserve_within_limit(units, string.len());
                units.extend(string.iter().copied().map(u16::from));
            }
            (JsStrVariant::Utf16(string), _) => {
                self.utf16_with_room_for(string.len())
                    .extend_from_slice(string);
            }
        }
        Ok(())
    }

    /// Appends `count` copies of a string.
    pub(crate) fn push_repeated(&mut self, string: JsStr<'_>, count: usize) -> JsResult<()> {
        let additional = string.len().saturating_mul(count);
        self.check_additional(additional)?;
        if additional == 0 {
            return Ok(());
        }
        match (string.variant(), &mut self.units) {
            (JsStrVariant::Latin1(string), CodeUnits::Latin1(units)) => {
                reserve_within_limit(units, additional);
                extend_repeated(units, string.iter().copied(), additional);
            }
            (JsStrVariant::Latin1(string), CodeUnits::Utf16(units)) => {
                reserve_within_limit(units, additional);
                extend_repeated(units, string.iter().copied().map(u16::from), additional);
            }
            (JsStrVariant::Utf16(string), _) => {
                let units = self.utf16_with_room_for(additional);
                extend_repeated(units, string.iter().copied(), additional);
            }
        }
        Ok(())
    }

    /// Appends code units.
    pub(crate) fn push_utf16(&mut self, units: &[u16]) -> JsResult<()> {
        for unit in units {
            self.push_unit(*unit)?;
        }
        Ok(())
    }

    /// Appends one code unit.
    pub(crate) fn push_unit(&mut self, unit: u16) -> JsResult<()> {
        self.check_additional(1)?;
        match (u8::try_from(unit), &mut self.units) {
            (Ok(unit), CodeUnits::Latin1(units)) => {
                reserve_within_limit(units, 1);
                units.push(unit);
            }
            _ => self.utf16_with_room_for(1).push(unit),
        }
        Ok(())
    }

    /// Appends a character.
    pub(crate) fn push_char(&mut self, character: char) -> JsResult<()> {
        self.push_utf16(character.encode_utf16(&mut [0; 2]))
    }

    /// The collected string.
    pub(crate) fn into_string(self) -> JsString {
        match &self.units {
            CodeUnits::Latin1(units) => JsStr::latin1(units).into(),
            CodeUnits::Utf16(units) => JsStr::utf16(units).into(),
        }
    }
}

/// For text formatted in Rust. Fails only when the string gets too long.
impl fmt::Write for StringAccumulator {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        text.chars()
            .try_for_each(|character| self.push_char(character))
            .map_err(|_| fmt::Error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{js_str, js_string};

    #[test]
    fn a_string_may_have_the_maximum_length_and_no_more() {
        assert!(check_string_length(MAX_STRING_LENGTH).is_ok());
        assert!(check_string_length(MAX_STRING_LENGTH + 1).is_err());
        assert!(check_string_length(usize::MAX).is_err());
    }

    #[test]
    fn pieces_of_both_encodings_are_collected_in_order() {
        let mut collected = StringAccumulator::new();
        collected.push_str(js_str!("caf")).unwrap();
        collected.push_char('é').unwrap();
        assert!(matches!(collected.units, CodeUnits::Latin1(_)));
        collected.push_unit(0xD800).unwrap();
        collected.push_str(js_str!("x")).unwrap();
        collected.push_str(js_str!("字")).unwrap();
        collected.push_char('😀').unwrap();
        assert_eq!(collected.len(), 9);
        let expected = [0x63, 0x61, 0x66, 0xE9, 0xD800, 0x78, 0x5B57, 0xD83D, 0xDE00];
        assert_eq!(collected.into_string(), js_string!(&expected[..]));
    }

    #[test]
    fn a_string_is_repeated_exactly_as_many_times_as_asked() {
        for (piece, count) in [("ab", 0), ("ab", 1), ("abc", 5), ("字x", 3), ("é", 7)] {
            let string = js_string!(piece);
            for before in ["", "<", "語"] {
                let mut collected = StringAccumulator::new();
                collected.push_str(js_string!(before).as_str()).unwrap();
                collected.push_repeated(string.as_str(), count).unwrap();
                let expected = format!("{before}{}", piece.repeat(count));
                assert_eq!(collected.into_string(), js_string!(expected));
            }
        }
        let mut collected = StringAccumulator::new();
        assert!(collected.push_repeated(js_str!("ab"), usize::MAX).is_err());
        assert_eq!(collected.len(), 0);
    }

    #[test]
    fn a_piece_too_many_is_refused_before_making_room_for_it() {
        // 2^20 code units, 511 times: under the limit by less than 2^20
        let piece = "x".repeat(1 << 20);
        let piece = JsStr::latin1(piece.as_bytes());
        let mut collected = StringAccumulator::new();
        for _ in 0..511 {
            collected.push_str(piece).unwrap();
        }
        assert!(collected.push_str(piece).is_err());
        assert_eq!(collected.len(), 511 << 20);
        let CodeUnits::Latin1(units) = &collected.units else {
            panic!("only Latin-1 was added")
        };
        assert!(units.capacity() <= MAX_STRING_LENGTH);
    }
}
