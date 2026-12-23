//! Function body storage (`#![no_std]` without snapshot deferral).

use super::Stmt;
use alloc::{rc::Rc, vec::Vec};
use core::cell::OnceCell;
use core::fmt;
use core::ops::{Deref, DerefMut};

#[derive(Clone, Default)]
pub struct FunctionBody {
    pub(crate) guarded: OnceCell<Option<Rc<crate::bytecode::Chunk>>>,
    parsed: OnceCell<Vec<Stmt>>,
}

impl FunctionBody {
    fn materialize(&self) -> &Vec<Stmt> {
        self.parsed.get_or_init(Vec::new)
    }
}

impl From<Vec<Stmt>> for FunctionBody {
    fn from(body: Vec<Stmt>) -> Self {
        Self {
            guarded: OnceCell::new(),
            parsed: OnceCell::from(body),
        }
    }
}

impl FromIterator<Stmt> for FunctionBody {
    fn from_iter<T: IntoIterator<Item = Stmt>>(iter: T) -> Self {
        Vec::from_iter(iter).into()
    }
}

impl Deref for FunctionBody {
    type Target = Vec<Stmt>;
    fn deref(&self) -> &Self::Target {
        self.materialize()
    }
}

impl DerefMut for FunctionBody {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guarded.take();
        self.materialize();
        self.parsed.get_mut().expect("body materialized")
    }
}

impl<'a> IntoIterator for &'a FunctionBody {
    type Item = &'a Stmt;
    type IntoIter = core::slice::Iter<'a, Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        self.materialize().iter()
    }
}

impl IntoIterator for FunctionBody {
    type Item = Stmt;
    type IntoIter = alloc::vec::IntoIter<Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        self.parsed.into_inner().unwrap_or_default().into_iter()
    }
}

impl fmt::Debug for FunctionBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.materialize().fmt(f)
    }
}
