//! Kernel virtual address space layout (x86_64, 48-bit canonical, one CR3 per address space).
//!
//! ```text
//! 0x0000_0000_0000_0000 .. 0x0000_7fff_ffff_ffff   user (PML4[0..256], per process, PCID-tagged)
//! 0xffff_8000_0000_0000 .. +64 TiB                  direct map of all RAM (PA + base), RW, NX
//! 0xffff_c000_0000_0000 .. +1 TiB                   ioremap window (device MMIO)
//! 0xffff_c100_0000_0000 .. +1 TiB                   kernel stacks (64 KiB slots, 32 KiB guard)
//! 0xffff_c200_0000_0000 .. +1 TiB                   vmap window (general kernel mappings)
//! 0xffff_ffff_8000_0000 .. +1 GiB                   kernel image (W^X per section)
//! ```
//!
//! The arm64 layout started the direct map at `0xffff_0000_0000_0000`, which is not a
//! canonical address on x86_64 (bits 63:47 must all equal bit 47), so everything above the
//! user half moved up by `0x8000_0000_0000`. The kernel image keeps `0xffff_ffff_8000_0000`
//! (the top 2 GiB, required by the `kernel` code model).

pub const DIRECT_MAP_BASE: usize = 0xffff_8000_0000_0000;
pub const DIRECT_MAP_SIZE: usize = 0x0000_4000_0000_0000;

pub const IOREMAP_BASE: usize = 0xffff_c000_0000_0000;
pub const IOREMAP_SIZE: usize = 1 << 40;

pub const KSTACK_BASE: usize = 0xffff_c100_0000_0000;
pub const KSTACK_AREA_SIZE: usize = 1 << 40;
/// Each kernel stack slot: lower half unmapped guard, upper half stack. A push into the guard
/// page faults; with the exception frame also unwritable that becomes a double fault on its
/// own IST stack (see `arch::exceptions`). The 64 KiB alignment is kept from arm64.
pub const KSTACK_SLOT: usize = 64 * 1024;
pub const KSTACK_SIZE: usize = 32 * 1024;

pub const VMAP_BASE: usize = 0xffff_c200_0000_0000;
pub const VMAP_SIZE: usize = 1 << 40;

pub const KERNEL_VBASE: usize = 0xffff_ffff_8000_0000;

/// Top of the user half (exclusive): the last canonical lower-half address plus one.
pub const USER_END: usize = 0x0000_8000_0000_0000;
