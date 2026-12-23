//! `no_std` replacement for `lumen/src/fasthash.rs`.
#![allow(dead_code)]

pub type FastMap<K, V> = crate::nostd::collections::HashMap<K, V>;
pub type FastSet<K> = crate::nostd::collections::HashSet<K>;
