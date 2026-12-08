//! Architecture support. MaxOS targets x86_64 only (the aarch64 port was dropped on the
//! `x86_64-port` branch); the indirection keeps arch code in one place.

pub mod x86_64;
pub use x86_64::*;
