//! `no_std` replacement for `lumen/src/fasthash.rs`.
#![allow(dead_code)]

pub type FastMap<K, V> = crate::nostd::collections::HashMap<K, V>;
pub type FastSet<K> = crate::nostd::collections::HashSet<K>;

#[derive(Default, Clone, Copy)]
pub struct FxHasher(u64);

impl core::hash::Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517cc1b727220a95);
        }
    }
}
