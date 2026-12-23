//! `maxos-browser-lumen`: `#![no_std]` foundation for porting `lucid-softworks/lumen` (MIT).
//!
//! Etapa 2A: provides the `no_std` compatibility layer (`nostd`, `fmath64`) and will host the
//! core ECMAScript interpreter/lexer/parser/AST modules without JIT or CLDR/Intl tables.

#![no_std]
#![allow(unexpected_cfgs)]

extern crate alloc;

pub mod bigint;
pub mod fasthash;
pub mod fmath64;
pub mod lstr;
pub mod nostd;
pub mod unicode_props;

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
