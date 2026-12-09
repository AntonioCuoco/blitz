//! Limits that keep hostile or broken pages from taking the process down.
//!
//! Boa's parser, `JSON.parse` and `JSON.stringify` recurse natively: input
//! nested deeply enough (`((((…` a hundred thousand times) overflows the stack
//! and aborts the whole process, which no `try`/`catch` can stop. Browsers throw
//! a `RangeError`/`SyntaxError` instead; so does this module, before handing the
//! input to Boa. The depth is estimated by a cheap scan of brackets that skips
//! strings, template literals and comments (regular expression literals are not
//! recognised; the limit is far above anything real code needs).

use boa_engine::{JsError, JsNativeError};

/// The deepest bracket nesting accepted in scripts and JSON.
pub(crate) const MAX_NESTING: usize = 1000;

/// Refuse source code nested deeper than [`MAX_NESTING`] with a `SyntaxError`.
pub(crate) fn check_source(code: &str) -> Result<(), JsError> {
    if nesting_depth(code, true) > MAX_NESTING {
        return Err(JsNativeError::syntax()
            .with_message(format!("code nested more than {MAX_NESTING} levels deep"))
            .into());
    }
    Ok(())
}

/// The deepest nesting of `(`, `[` and `{` in `text`. With `js`, also skips
/// `'…'` strings, `` `…` `` template literals (but not their `${…}`
/// expressions) and comments; otherwise only `"…"` strings (JSON).
pub(crate) fn nesting_depth(text: &str, js: bool) -> usize {
    #[derive(PartialEq)]
    enum Frame {
        Bracket,
        /// `${` inside a template literal: its `}` returns to the template.
        TemplateExpr,
    }
    let b = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    let mut deepest = 0;
    let mut in_template = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_template {
            match c {
                b'\\' => i += 1,
                b'`' => in_template = false,
                b'$' if b.get(i + 1) == Some(&b'{') => {
                    in_template = false;
                    stack.push(Frame::TemplateExpr);
                    deepest = deepest.max(stack.len());
                    i += 1;
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' if c == b'"' || js => {
                i += 1;
                while i < b.len() && b[i] != c && b[i] != b'\n' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'`' if js => in_template = true,
            b'/' if js && b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if js && b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 1;
            }
            b'(' | b'[' | b'{' => {
                stack.push(Frame::Bracket);
                deepest = deepest.max(stack.len());
            }
            b')' | b']' => {
                stack.pop();
            }
            b'}' if stack.pop() == Some(Frame::TemplateExpr) => in_template = true,
            _ => {}
        }
        i += 1;
    }
    deepest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_skips_strings_comments_and_templates() {
        assert_eq!(nesting_depth("f(a[1], {b: (2)})", true), 3);
        assert_eq!(
            nesting_depth("'((((' + \"[[[[\" // ((((\n /* {{{{ */ x", true),
            0
        );
        assert_eq!(nesting_depth("`(((( ${ f((1)) } ))))` + (2)", true), 3);
        assert_eq!(nesting_depth(&"(".repeat(5000), true), 5000);
        // JSON: only double quotes are strings.
        assert_eq!(nesting_depth(r#"{"a": ["((", {"b": 1}]}"#, false), 3);
        assert_eq!(nesting_depth("['((((']", false), 5);
    }

    #[test]
    fn deep_source_is_a_syntax_error() {
        assert!(check_source("let a = [[[1]]]").is_ok());
        assert!(check_source(&"(".repeat(MAX_NESTING + 1)).is_err());
    }
}
