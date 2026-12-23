//! Iris patch: scripts may use half of the native stack, and then get the
//! error V8 throws, `RangeError: Maximum call stack size exceeded`.
//!
//! The recursion limit counts the calls that enter the VM. What recurses in
//! Rust escapes it: a proxy of a proxy, `flat` or `JSON.stringify` of nested
//! arrays, helpers of helpers of an iterator. The stack ran out, which ends the
//! process. Like V8, this looks at how much stack is left instead, which holds
//! for any mix of calls.
//!
//! The other half is for what runs between two checks: the parser, a layout
//! asked by a script, the conversion of the error itself.

use boa_parser::{Parser, Source, source::ReadChar};

use crate::{JsNativeError, JsResult};

/// The size assumed for the stack where the system is not asked: the one of
/// the threads made by Rust, the smallest around.
const ASSUMED_STACK_BYTES: usize = 2 << 20;

/// The error for a recursion too deep, with the message of V8.
#[cold]
pub(crate) fn stack_overflow_error() -> JsNativeError {
    JsNativeError::range().with_message("Maximum call stack size exceeded")
}

/// The lowest address of the stack a script may reach.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeStackLimit(usize);

impl NativeStackLimit {
    /// Half of the stack still free in the current thread.
    pub(crate) fn of_current_thread() -> Self {
        let here = current_stack_address();
        let lowest =
            lowest_stack_address().unwrap_or_else(|| here.saturating_sub(ASSUMED_STACK_BYTES));
        Self(here - here.saturating_sub(lowest) / 2)
    }

    /// Throws if the script went beyond its part of the stack.
    #[inline(always)]
    pub(crate) fn check(self) -> JsResult<()> {
        if current_stack_address() < self.0 {
            return Err(stack_overflow_error().into());
        }
        Ok(())
    }
}

/// A parser of `source` which may use half of the stack still free, and leaves
/// the rest to what walks the code afterwards.
pub(crate) fn parser_of<R: ReadChar>(source: Source<'_, R>) -> Parser<'_, R> {
    let mut parser = Parser::new(source);
    parser.set_lowest_stack_address(NativeStackLimit::of_current_thread().0);
    parser
}

/// An address in the frame of the caller: the stack grows downwards on every
/// system Rust has threads on.
#[inline(always)]
fn current_stack_address() -> usize {
    let local = 0u8;
    std::ptr::from_ref(&local).addr()
}

/// The lowest address the stack of the current thread can grow to.
#[cfg(windows)]
#[allow(unsafe_code)]
fn lowest_stack_address() -> Option<usize> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadStackLimits(low_limit: *mut usize, high_limit: *mut usize);
    }
    let mut low = 0;
    let mut high = 0;
    // SAFETY: the function only writes the two integers it gets, which live
    // until it returns, and exists since Windows 8.
    unsafe { GetCurrentThreadStackLimits(&raw mut low, &raw mut high) };
    (low != 0).then_some(low)
}

#[cfg(not(windows))]
fn lowest_stack_address() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many bytes a new thread with `stack_bytes` of stack lets a script use.
    fn usable_bytes(stack_bytes: usize) -> usize {
        std::thread::Builder::new()
            .stack_size(stack_bytes)
            .spawn(|| current_stack_address() - NativeStackLimit::of_current_thread().0)
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    #[cfg(windows)]
    fn a_script_gets_about_half_of_the_stack() {
        for megabytes in [1, 8, 64] {
            let stack = megabytes << 20;
            let usable = usable_bytes(stack);
            assert!(
                (stack / 3..=stack / 2).contains(&usable),
                "{usable} of {stack}"
            );
        }
    }

    #[test]
    fn the_check_fails_only_beyond_the_limit() {
        let here = current_stack_address();
        assert!(NativeStackLimit(here - 4096).check().is_ok());
        let error = NativeStackLimit(here + 4096).check().unwrap_err();
        let shown = error.to_string();
        assert!(
            shown.starts_with("RangeError: Maximum call stack size exceeded"),
            "{shown}"
        );
    }
}
