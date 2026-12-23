//! `maxos-browser-lumen`: `#![no_std]` foundation for porting `lucid-softworks/lumen` (MIT).
//!
//! Etapa 2A: provides the `no_std` compatibility layer (`nostd`, `fmath64`) and will host the
//! core ECMAScript interpreter/lexer/parser/AST modules without JIT or CLDR/Intl tables.

#![no_std]
#![allow(unexpected_cfgs)]

extern crate alloc;

pub mod ast;
pub mod bigint;
pub mod builtins;
pub mod bytecode;
mod coroutine;
pub mod eval;
pub mod execution;
pub mod fasthash;
pub mod fmath64;
mod host;
pub mod interpreter;
pub mod jstr;
mod jit_stub;
pub(crate) use jit_stub::{jit, jit_ir};
pub mod lexer;
pub mod lstr;
mod modules;
pub mod nostd;
pub mod parser;
pub mod regex;
pub mod regex_emoji;
pub mod regex_fold;
pub mod token;
pub mod unicode_norm;
pub mod unicode_norm_impl;
pub mod unicode_props;
pub mod value;

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use interpreter::Interp;
use value::Value;

static HOST_CLOCK: nostd::sync::OnceLock<fn() -> f64> = nostd::sync::OnceLock::new();

pub fn set_host_clock(f: fn() -> f64) {
    let _ = HOST_CLOCK.set(f);
}

pub(crate) fn host_now_ms() -> Option<f64> {
    HOST_CLOCK.get().map(|f| f())
}

#[derive(Debug)]
pub struct ParseError {
    pub message: String,
    pub line: u32,
    pub at_eof: bool,
}

pub enum Completion {
    Value(String),
    Throw { name: String, message: String },
}

pub struct Engine {
    interp: Box<Interp>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.interp.dispose_for_host();
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Engine {
        interpreter::sym_for_reset();
        value::Props::reserve_builtin_shapes();
        Engine {
            interp: Box::new(Interp::new()),
        }
    }

    pub fn set_can_block(&mut self, b: bool) {
        self.interp.can_block = b;
    }

    pub fn eval(&mut self, src: &str, strict: bool) -> Result<Completion, ParseError> {
        let body = parser::parse_script(src, strict).map_err(|e| ParseError {
            message: e.message,
            line: e.line,
            at_eof: e.at_eof,
        })?;
        let directive_strict = matches!(
            body.first(),
            Some(ast::Stmt::Expr(ast::Expr::Str(s))) if &**s == "use strict"
        );
        self.interp.strict = strict || directive_strict;
        let result = self.interp.run_program(&body);
        if !self.interp.is_interrupted() {
            self.interp.finish_agent_turn();
        }
        match result {
            Ok(v) => Ok(Completion::Value(self.render(&v))),
            Err(thrown) => Ok(self.describe_throw(thrown)),
        }
    }

    pub fn set_module_loader(
        &mut self,
        loader: impl Fn(&str, &str) -> Option<(String, String)> + 'static,
    ) {
        self.interp.module_loader = Some(Rc::new(
            move |s: &str, r: &str, _a: Option<&str>| loader(s, r),
        ));
    }

    pub fn set_import_base(&mut self, base: &str) {
        self.interp.set_import_base_for_host(base);
    }

    pub fn eval_module(
        &mut self,
        src: &str,
        key: &str,
        loader: impl Fn(&str, &str) -> Option<(String, String)> + 'static,
    ) -> Result<Completion, ParseError> {
        self.interp.module_loader = Some(Rc::new(move |s: &str, r: &str, _a: Option<&str>| {
            loader(s, r)
        }));
        let result = self.interp.load_module(key, src);
        if !self.interp.is_interrupted() {
            self.interp.finish_agent_turn();
        }
        Ok(match result {
            Ok(_) => Completion::Value(String::new()),
            Err(a) => self.describe_throw(interpreter::abrupt_value(a)),
        })
    }

    pub fn set_tier(&mut self, tier: bytecode::Tier) {
        self.interp.tier = tier;
    }

    pub fn set_tier_threshold(&mut self, threshold: u32) {
        self.interp.tier_threshold = threshold;
    }

    pub fn take_console(&mut self) -> Vec<String> {
        core::mem::take(&mut self.interp.console)
    }

    fn render(&mut self, v: &Value) -> String {
        self.interp
            .to_string(v)
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    fn describe_throw(&mut self, thrown: Value) -> Completion {
        let name = match self.interp.get_member(&thrown, "name") {
            Ok(Value::Undefined) | Err(_) => match self.interp.get_member(&thrown, "constructor") {
                Ok(ctor @ Value::Obj(_)) => match self.interp.get_member(&ctor, "name") {
                    Ok(Value::Undefined) | Err(_) => String::new(),
                    Ok(v) => self.render(&v),
                },
                _ => String::new(),
            },
            Ok(v) => self.render(&v),
        };
        let message = match &thrown {
            Value::Obj(_) => match self.interp.get_member(&thrown, "message") {
                Ok(Value::Undefined) | Err(_) => String::new(),
                Ok(v) => self.render(&v),
            },
            other => self.render(other),
        };
        Completion::Throw { name, message }
    }
}

#[allow(dead_code)]
pub(crate) mod compile_cache {
    use crate::ast::Stmt;
    use crate::nostd::{io, path::Path};
    use crate::parser::{parse_module, parse_script, ParseError};
    use alloc::vec::Vec;

    pub(crate) struct CompileCache;
    impl CompileCache {
        pub(crate) fn new(_dir: &Path) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "compile cache unsupported in no_std",
            ))
        }
        pub(crate) fn directory(&self) -> &Path {
            Path::new("")
        }
        pub(crate) fn parse(&self, source: &str, module: bool) -> Result<Vec<Stmt>, ParseError> {
            parse(source, module)
        }
    }
    pub(crate) fn parse(source: &str, module: bool) -> Result<Vec<Stmt>, ParseError> {
        if module {
            parse_module(source)
        } else {
            parse_script(source, false)
        }
    }
}

#[allow(dead_code)]
pub(crate) mod snapshot {
    pub(crate) mod aot {
        #[derive(Clone, Copy)]
        pub(crate) struct Body;
        pub(crate) struct LinkedProgram;
    }
}

#[allow(dead_code)]
pub(crate) mod fastalloc {
    pub(crate) fn trim() {}
}

#[allow(dead_code)]
pub(crate) mod temporal {
    pub(crate) struct Temporal;
    pub(crate) fn install(_it: &mut crate::interpreter::Interp) {}
    pub(crate) fn instant_from_epoch_ms(
        it: &mut crate::interpreter::Interp,
        _ms: f64,
    ) -> crate::interpreter::ExecResult {
        Err(it.type_error("Temporal is not supported in no_std"))
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::fmath64::F64Ext;
    use super::nostd::collections::{HashMap, HashSet};
    use super::nostd::sync::OnceLock;
    use alloc::string::String;

    #[test]
    fn nostd_hashmap_and_set_work() {
        let mut map = HashMap::new();
        assert_eq!(map.insert(String::from("a"), 1), None);
        assert_eq!(map.insert(String::from("a"), 2), Some(1));
        assert_eq!(map.get("a"), Some(&2));
        assert_eq!(map.remove("a"), Some(2));
        assert!(map.is_empty());

        let mut set = HashSet::new();
        assert!(set.insert("x"));
        assert!(!set.insert("x"));
        assert!(set.contains("x"));
    }

    #[test]
    fn nostd_once_lock_works() {
        static CELL: OnceLock<u32> = OnceLock::new();
        assert_eq!(*CELL.get_or_init(|| 42), 42);
        assert!(CELL.set(99).is_err());
    }

    #[test]
    fn f64_math_basics() {
        assert!((9.0f64.sqrt() - 3.0).abs() < 1e-9);
        assert!((2.0f64.powi(10) - 1024.0).abs() < 1e-9);
        assert!((0.0f64.cos() - 1.0).abs() < 1e-9);
    }
}
