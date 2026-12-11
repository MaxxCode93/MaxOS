//! Kernel entry.
//!
//! The image is a flat binary (`objcopy -O binary`) linked at `KERNEL_VBASE`:
//!
//! ```text
//! 0x00  jmp _start_real          (the loader jumps to the image's first byte)
//! 0x10  "MAXOSKRN"               magic
//! 0x18  u64 __kernel_size        size in memory, .bss and boot stack included
//! 0x20  u64 1                    header version
//! 0x40  code
//! ```
//!
//! The UEFI loader (`boot/efi`) already is in 64-bit mode with interrupts off, boot services
//! exited, and has built the boot page tables (identity map + direct map + the kernel at its
//! link address). `_start` therefore only parks the loader's arguments, clears `.bss`, fixes
//! the stack and calls `kmain(dtb_pa, kernel_pa, entry_tsc, 0)` (System V: rdi, rsi, rdx, rcx).
//!
//! `kmain` then calls [`init_boot_cpu`] before touching per-CPU data: the GDT/IDT UEFI left
//! behind live in memory the kernel does not own.
//!
//! Secondary CPUs: the real-mode → long-mode trampoline (INIT/SIPI target, Fase 2) ends in
//! `secondary_entry`, entered in 64-bit mode with `rdi` = virtual address of a
//! [`SecondaryBoot`].

use core::arch::global_asm;
use core::cell::UnsafeCell;

use super::{exceptions, mmu};

pub const BOOT_STACK_SIZE: usize = 64 * 1024;

/// Boot stack of CPU 0 (becomes CPU 0's idle thread stack). In `.bss`, which `_start` clears
/// *before* it points RSP here.
#[repr(C, align(4096))]
pub struct BootStack(UnsafeCell<[u8; BOOT_STACK_SIZE]>);

// SAFETY: only CPU 0 uses the boot stack, as its stack; it is never accessed as data.
unsafe impl Sync for BootStack {}

pub static BOOT_STACK: BootStack = BootStack(UnsafeCell::new([0; BOOT_STACK_SIZE]));

impl BootStack {
    pub fn top(&self) -> usize {
        self.0.get() as usize + BOOT_STACK_SIZE
    }
}

/// Handed to a secondary CPU in `rdi` (virtual address, reachable through the direct map).
#[repr(C)]
pub struct SecondaryBoot {
    /// CR3 of the final kernel page tables.
    pub cr3: u64,
    pub stack_top: u64,
    pub percpu: u64,
    pub cpu_index: u64,
}

/// First thing `kmain` does on the boot CPU: own GDT/TSS/IDT, GS base, syscall MSRs, NX/WP,
/// FPU, paging features. Needs no per-CPU data; sets up the access to it.
pub fn init_boot_cpu() {
    mmu::init_boot();
    exceptions::init_cpu(0, &raw const crate::percpu::CPUS[0] as usize);
    mmu::init_cpu();
}

/// Rust side of `secondary_entry` (new CPU, final kernel tables, its own stack).
#[unsafe(no_mangle)]
extern "C" fn secondary_rust(index: usize, percpu: usize) -> ! {
    exceptions::init_cpu(index, percpu);
    mmu::init_cpu();
    // SAFETY: provided by `smp.rs`; runs the rest of the bring-up on this CPU.
    unsafe { secondary_main(index) }
}

unsafe extern "C" {
    fn secondary_main(index: usize) -> !;
}

unsafe extern "C" {
    fn secondary_entry();
}

/// Virtual address (kernel image) of `secondary_entry`: where the AP trampoline jumps in long mode.
pub fn secondary_entry_va() -> u64 {
    secondary_entry as *const () as usize as u64
}

global_asm!(
    r#"
.section .text.head,"ax"
.global _start
_start:
    jmp     2f
    .balign 16
    .ascii  "MAXOSKRN"
    .quad   __kernel_size
    .quad   1
    .balign 64
2:
    mov     r12, rdi                // dtb_pa
    mov     r13, rsi                // kernel_pa
    mov     r14, rdx                // entry TSC
    mov     r15, rcx                // 0
    cld
    lea     rdi, [rip + __bss_start]
    lea     rcx, [rip + __bss_end]
    sub     rcx, rdi
    xor     eax, eax
    rep     stosb
    lea     rsp, [rip + {stack} + {size}]
    mov     rdi, r12
    mov     rsi, r13
    mov     rdx, r14
    mov     rcx, r15
    xor     ebp, ebp
    call    kmain
3:
    cli
    hlt
    jmp     3b

.section .text
.global secondary_entry
secondary_entry:
    mov     rax, [rdi + 0]          // cr3
    mov     rsp, [rdi + 8]          // stack_top
    mov     rdx, [rdi + 16]         // percpu
    mov     rsi, [rdi + 24]         // cpu_index
    mov     cr3, rax
    mov     rdi, rsi
    mov     rsi, rdx
    xor     ebp, ebp
    call    secondary_rust
    ud2
"#,
    stack = sym BOOT_STACK,
    size = const BOOT_STACK_SIZE,
);
