//! Limits that keep hostile or broken pages from taking the process down.
//!
//! Boa's parser, `JSON.parse` and `JSON.stringify` recurse natively: input
//! nested deeply enough (`((((…` a hundred thousand times) overflows the stack
//! and aborts the whole process, which no `try`/`catch` can stop. Browsers throw
//! a `RangeError`/`SyntaxError` instead; so does this module, before handing the
//! input to Boa. The depth is estimated by a cheap scan of brackets that skips
//! strings, template literals and comments (regular expression literals are not
//! recognised; the limit is far above anything real code needs).

use std::cell::RefCell;
use std::rc::Rc;

use boa_engine::builtins::promise::{OperationType, Promise};
use boa_engine::context::HostHooks;
use boa_engine::object::JsObject;
use boa_engine::realm::Realm;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString};

use crate::promise_rejections::PromiseRejections;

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

/// The page's host hooks:
/// - they apply [`check_source`] to code compiled at runtime from strings:
///   `eval(…)`, `new Function(…)` and `setTimeout("…")`. Without them a page
///   could hand Boa's recursive parser deeply nested code through `eval`;
/// - they track the promises rejected without a handler, for
///   `unhandledrejection` and `rejectionhandled` (see
///   [`crate::promise_rejections`]).
#[derive(Default)]
pub(crate) struct PageHooks {
    pub(crate) promise_rejections: Rc<RefCell<PromiseRejections>>,
}

impl HostHooks for PageHooks {
    fn promise_rejection_tracker(
        &self,
        promise: &JsObject<Promise>,
        operation: OperationType,
        _context: &mut Context,
    ) {
        // Nothing holds the list while script runs; never panic if it did
        let Ok(mut rejections) = self.promise_rejections.try_borrow_mut() else {
            return;
        };
        match operation {
            OperationType::Reject => rejections.rejected(promise),
            OperationType::Handle => rejections.handled(promise),
        }
    }

    fn ensure_can_compile_strings(
        &self,
        _realm: Realm,
        parameters: &[JsString],
        body: &JsString,
        _direct: bool,
        _context: &mut Context,
    ) -> JsResult<()> {
        check_source(&body.to_std_string_lossy())?;
        for parameter in parameters {
            check_source(&parameter.to_std_string_lossy())?;
        }
        Ok(())
    }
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
    fn eval_and_function_are_checked_too() {
        let mut context = boa_engine::Context::builder()
            .host_hooks(std::rc::Rc::new(PageHooks::default()))
            .build()
            .unwrap();
        let deep = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
        for code in [format!("eval({deep:?})"), format!("new Function({deep:?})"), format!("(0, eval)({deep:?})")] {
            let err = context.eval(boa_engine::Source::from_bytes(&code)).unwrap_err();
            assert!(err.to_string().contains("nested"), "{err}");
        }
        assert_eq!(context.eval(boa_engine::Source::from_bytes("eval('((2))')")).unwrap().as_number(), Some(2.0));
    }

    #[test]
    fn deep_source_is_a_syntax_error() {
        assert!(check_source("let a = [[[1]]]").is_ok());
        assert!(check_source(&"(".repeat(MAX_NESTING + 1)).is_err());
    }
}
