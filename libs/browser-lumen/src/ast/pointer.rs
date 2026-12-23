//! Thin owning AST pointer (`Box`-backed in `#![no_std]` without TLS chunk pooling).

use alloc::boxed::Box;
use core::fmt;
use core::ops::{Deref, DerefMut};

/// Scope guard kept for API compatibility with the upstream TLS chunk pool.
pub(crate) struct AllocationScope;

impl AllocationScope {
    pub(crate) fn for_source(_bytes: usize) -> Self {
        Self
    }
}

#[repr(transparent)]
#[derive(Clone)]
pub struct AstBox<T>(Box<T>);

impl<T> AstBox<T> {
    pub fn new(value: T) -> Self {
        Self(Box::new(value))
    }

    pub fn into_inner(this: Self) -> T {
        *this.0
    }
}

impl<T> Deref for AstBox<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for AstBox<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> AsRef<T> for AstBox<T> {
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T> AsMut<T> for AstBox<T> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: fmt::Debug> fmt::Debug for AstBox<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ast_box_roundtrip() {
        let _scope = AllocationScope::for_source(8192);
        let mut b = AstBox::new(42u64);
        assert_eq!(*b, 42);
        *b = 99;
        assert_eq!(AstBox::into_inner(b), 99);
    }
}
