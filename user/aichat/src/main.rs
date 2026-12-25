//! aichat: MaxOS native offline AI chat application.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
extern crate alloc;

#[cfg(target_os = "none")]
mod app;

/// Host builds (`cargo test -p aichat`) only exercise the library.
#[cfg(not(target_os = "none"))]
fn main() {}
