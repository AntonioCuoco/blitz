use std::fmt::{self, Display, Write};

use crate::JsValue;

mod arguments;
mod array;
mod map;
mod object;
mod primitives;
mod set;
mod typed_array;
mod value;

/// Iris patch: the longest text, in bytes, a value is displayed as. Past it the
/// text is cut and ends with `…`.
///
/// Displaying an object prints every object it reaches, again for every path
/// that reaches it (only cycles are cut). A graph with shared children grows
/// exponentially: an uncaught error thrown with a large object on dropbox.com
/// became a 38 GiB string and aborted the process. Without a limit, displaying
/// a value is not safe on page data.
pub(crate) const DISPLAY_LIMIT: usize = 64 * 1024;

/// This object is used for displaying a `Value`.
#[derive(Debug, Clone, Copy)]
pub struct ValueDisplay<'value> {
    pub(super) value: &'value JsValue,
    pub(super) internals: bool,
}

impl ValueDisplay<'_> {
    /// Display internal information about value.
    ///
    /// By default this is `false`.
    #[inline]
    #[must_use]
    pub const fn internals(mut self, yes: bool) -> Self {
        self.internals = yes;
        self
    }
}

impl Display for ValueDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        limited(f, |f| value::log_value_to(f, self.value, self.internals, true))
    }
}

/// Iris patch: runs `body` on a formatter that stops after [`DISPLAY_LIMIT`]
/// bytes. The writer then fails, so `?` unwinds `body` at once: the walk of the
/// object graph stops along with the text. The cut text ends with `…` and the
/// result is `Ok`, as `to_string()` expects.
pub(super) fn limited(
    f: &mut fmt::Formatter<'_>,
    body: impl Fn(&mut fmt::Formatter<'_>) -> fmt::Result,
) -> fmt::Result {
    struct Body<F>(F);
    impl<F: Fn(&mut fmt::Formatter<'_>) -> fmt::Result> Display for Body<F> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            (self.0)(f)
        }
    }

    struct Limited<'a, 'b> {
        out: &'a mut fmt::Formatter<'b>,
        left: usize,
        cut: bool,
    }
    impl Write for Limited<'_, '_> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            if s.len() <= self.left {
                self.left -= s.len();
                return self.out.write_str(s);
            }
            let mut end = self.left;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            self.out.write_str(&s[..end])?;
            self.left = 0;
            self.cut = true;
            Err(fmt::Error)
        }
    }

    let mut limited = Limited {
        out: f,
        left: DISPLAY_LIMIT,
        cut: false,
    };
    match fmt::write(&mut limited, format_args!("{}", Body(body))) {
        Err(_) if limited.cut => limited.out.write_str("…"),
        result => result,
    }
}
