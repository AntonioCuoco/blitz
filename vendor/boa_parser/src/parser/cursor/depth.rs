//! Iris patch: how deep the code may be nested.
//!
//! Two things recurse along the code. The parser itself, which looks at how
//! much of the stack it used: the levels of an expression between brackets cost
//! ten times those of a block. And whatever walks the tree afterwards (scope
//! analysis, compiler, destructors), for which the height of the tree has a
//! limit. The parser reads `a.b.c.d` or `1 + 2 + 3` with a loop, and yet each
//! operator makes the tree higher.
//!
//! Beyond a limit the error is [`Error::TooDeep`], which V8 reports as a stack
//! overflow.

use super::Cursor;
use crate::{Error, parser::ParseResult, source::ReadChar};

/// The highest tree, in operators of a chain. In Iris the compiler uses 1 KB of
/// stack at most for each one, and has at least 32 MB.
const MAX_HEIGHT: usize = 20_000;

/// The height of what recurses in the parser too (a statement in a statement,
/// a function, an operand): the compiler uses up to 5 KB for each.
const NESTED_LEVEL_HEIGHT: usize = 4;

/// What the cursor knows about the depth of the code.
#[derive(Debug, Default)]
pub(super) struct Depth {
    /// The lowest address the stack may reach; 0 for no limit.
    lowest_stack_address: usize,

    /// At least the height of the tallest tree read so far in this level.
    height: usize,
}

impl<R: ReadChar> Cursor<R> {
    /// Sets the lowest address the stack may reach.
    pub(in crate::parser) fn set_lowest_stack_address(&mut self, address: usize) {
        self.depth.lowest_stack_address = address;
    }

    /// Reads with `parse` what is nested one level deeper.
    pub(in crate::parser) fn nested<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> ParseResult<T>,
    ) -> ParseResult<T> {
        self.check_stack()?;
        let height_of_siblings = std::mem::take(&mut self.depth.height);
        let parsed = parse(self)?;
        let height = self.depth.height + NESTED_LEVEL_HEIGHT;
        self.depth.height = height_of_siblings.max(height);
        self.check_height()?;
        Ok(parsed)
    }

    /// To be called for each operator of a chain, whose tree holds what comes
    /// before it.
    pub(in crate::parser) fn add_link(&mut self) -> ParseResult<()> {
        self.depth.height += 1;
        self.check_stack()?;
        self.check_height()
    }

    fn check_stack(&self) -> ParseResult<()> {
        // The stack grows downwards on every system Rust has threads on
        let local = 0u8;
        if std::ptr::from_ref(&local).addr() < self.depth.lowest_stack_address {
            return Err(Error::TooDeep);
        }
        Ok(())
    }

    fn check_height(&self) -> ParseResult<()> {
        if self.depth.height > MAX_HEIGHT {
            return Err(Error::TooDeep);
        }
        Ok(())
    }
}
