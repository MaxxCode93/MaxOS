//! x86_64 support: boot, GDT/IDT/TSS and exceptions, paging, local APIC + IOAPIC, TSC/LAPIC
//! timer, ACPI-less power control.
//!
//! The module names mirror the old aarch64 tree where a counterpart exists (`boot context cpu
//! exceptions fpu mmu timer`); `gic` became `apic` and `psci` became `power`. ARM-only concepts
//! (DIT, PAN, cache maintenance, MPIDR, MIDR, TTBR/ASID) are either gone or have a neutral
//! name here; see `MaxOS_PROYECTO.md` (Fase 1.5) for the list of call sites that moved.

pub mod apic;
pub mod boot;
pub mod context;
pub mod cpu;
pub mod exceptions;
pub mod fpu;
pub mod mmu;
pub mod power;
pub mod timer;
pub mod trampoline;

pub use exceptions::TrapFrame;
