//! Thin wrappers around CPU registers and instructions.
//!
//! Interrupt state: [`irq_save`] returns the RFLAGS value (only IF matters) and
//! [`irq_restore`] re-enables interrupts only if they were enabled before.

use core::arch::asm;

pub const RFLAGS_IF: u64 = 1 << 9;

pub const MSR_EFER: u32 = 0xc000_0080;
pub const MSR_STAR: u32 = 0xc000_0081;
pub const MSR_LSTAR: u32 = 0xc000_0082;
pub const MSR_SFMASK: u32 = 0xc000_0084;
pub const MSR_FS_BASE: u32 = 0xc000_0100;
pub const MSR_GS_BASE: u32 = 0xc000_0101;
pub const MSR_KERNEL_GS_BASE: u32 = 0xc000_0102;
pub const MSR_APIC_BASE: u32 = 0x1b;

pub const CR0_MP: u64 = 1 << 1;
pub const CR0_EM: u64 = 1 << 2;
pub const CR0_TS: u64 = 1 << 3;
pub const CR0_WP: u64 = 1 << 16;
pub const CR4_PGE: u64 = 1 << 7;
pub const CR4_OSFXSR: u64 = 1 << 9;
pub const CR4_OSXMMEXCPT: u64 = 1 << 10;
pub const CR4_PCIDE: u64 = 1 << 17;
pub const CR4_OSXSAVE: u64 = 1 << 18;
pub const CR4_SMEP: u64 = 1 << 20;
pub const CR4_SMAP: u64 = 1 << 21;

/// Result of `cpuid`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuId {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

pub fn cpuid(leaf: u32, sub: u32) -> CpuId {
    let r = core::arch::x86_64::__cpuid_count(leaf, sub);
    CpuId {
        eax: r.eax,
        ebx: r.ebx,
        ecx: r.ecx,
        edx: r.edx,
    }
}

#[inline]
pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: reading an MSR the caller knows to exist (a #GP would be a kernel bug).
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    (hi as u64) << 32 | lo as u64
}

/// # Safety
/// Writing an MSR can change any CPU behaviour; the caller owns the consequences.
#[inline]
pub unsafe fn wrmsr(msr: u32, val: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") val as u32, in("edx") (val >> 32) as u32,
             options(nomem, nostack, preserves_flags))
    };
}

#[inline]
pub fn read_cr0() -> u64 {
    let v: u64;
    // SAFETY: reading a control register.
    unsafe { asm!("mov {0}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// # Safety
/// Control register writes change translation/protection for the whole CPU.
#[inline]
pub unsafe fn write_cr0(v: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe { asm!("mov cr0, {0}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr2() -> u64 {
    let v: u64;
    // SAFETY: reading the fault address register.
    unsafe { asm!("mov {0}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub fn read_cr3() -> u64 {
    let v: u64;
    // SAFETY: reading CR3.
    unsafe { asm!("mov {0}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// # Safety
/// `v` must be the root of a page table tree that maps the running code, stack and per-CPU
/// data at the addresses in use.
#[inline]
pub unsafe fn write_cr3(v: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe { asm!("mov cr3, {0}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr4() -> u64 {
    let v: u64;
    // SAFETY: reading CR4.
    unsafe { asm!("mov {0}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// # Safety
/// See [`write_cr0`].
#[inline]
pub unsafe fn write_cr4(v: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe { asm!("mov cr4, {0}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: RDTSC has no side effects (CR4.TSD is clear). The LFENCE keeps the read from
    // being hoisted above earlier instructions.
    unsafe {
        asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    (hi as u64) << 32 | lo as u64
}

#[inline]
pub fn outb(port: u16, v: u8) {
    // SAFETY: port I/O to a device the caller knows about.
    unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: port I/O to a device the caller knows about.
    unsafe { asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub fn outw(port: u16, v: u16) {
    // SAFETY: as in `outb`.
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn inw(port: u16) -> u16 {
    let v: u16;
    // SAFETY: as in `outb`.
    unsafe { asm!("in ax, dx", in("dx") port, out("ax") v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub fn outl(port: u16, v: u32) {
    // SAFETY: as in `outb`.
    unsafe { asm!("out dx, eax", in("dx") port, in("eax") v, options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn inl(port: u16) -> u32 {
    let v: u32;
    // SAFETY: as in `outb`.
    unsafe { asm!("in eax, dx", in("dx") port, out("eax") v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Masks IRQs and returns the previous RFLAGS.
#[inline(always)]
pub fn irq_save() -> u64 {
    let f: u64;
    // SAFETY: reading RFLAGS and clearing IF has no memory effects; the compiler barrier (no
    // `nomem`) keeps memory accesses inside the critical section. The push/pop pair touches
    // the stack below RSP, which is why `nostack` is absent.
    unsafe { asm!("pushfq", "pop {0}", "cli", out(reg) f, options(preserves_flags)) };
    f
}

/// Restores the interrupt state returned by [`irq_save`] (IF only).
#[inline(always)]
pub fn irq_restore(flags: u64) {
    if flags & RFLAGS_IF != 0 {
        irq_enable();
    }
}

#[inline(always)]
pub fn irqs_masked(flags: u64) -> bool {
    flags & RFLAGS_IF == 0
}

#[inline(always)]
pub fn irqs_enabled() -> bool {
    let f: u64;
    // SAFETY: reading RFLAGS has no side effects.
    unsafe { asm!("pushfq", "pop {0}", out(reg) f, options(preserves_flags)) };
    f & RFLAGS_IF != 0
}

#[inline(always)]
pub fn irq_enable() {
    // SAFETY: unmasking IRQs; callers only do this where interrupts may be taken.
    unsafe { asm!("sti", options(nomem, nostack)) };
}

#[inline(always)]
pub fn irq_disable() {
    // SAFETY: masking IRQs is always safe.
    unsafe { asm!("cli", options(nomem, nostack)) };
}

/// Sleeps until an interrupt arrives, then returns with IRQs masked again.
///
/// `sti; hlt` is atomic with respect to interrupts (the STI shadow covers one instruction),
/// so a wake-up cannot slip in between and be lost. The pending interrupt is delivered
/// right after `hlt` wakes; the handler runs, then `cli` restores the caller's masked state.
#[inline(always)]
pub fn wfi() {
    // SAFETY: HLT only suspends execution until an interrupt.
    unsafe { asm!("sti", "hlt", "cli", options(nomem, nostack)) };
}

pub fn halt() -> ! {
    irq_disable();
    loop {
        // SAFETY: HLT with interrupts masked parks the CPU (NMI/SMI may still wake it).
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    }
}

#[inline(always)]
pub fn pause() {
    core::hint::spin_loop();
}

/// Initial APIC ID of this CPU (CPUID.1:EBX[31:24]); x2APIC IDs come from `apic::id()`.
pub fn initial_apic_id() -> u32 {
    cpuid(1, 0).ebx >> 24
}

/// Hardware identity of this CPU (APIC ID): what `mpidr` was on arm64.
pub fn hw_id() -> u64 {
    super::apic::id() as u64
}

/// Maximum value of CPUID leaf `leaf` family (0 = basic, 0x8000_0000 = extended).
pub fn cpuid_max(base: u32) -> u32 {
    cpuid(base, 0).eax
}

pub fn has_feature_edx1(bit: u32) -> bool {
    cpuid(1, 0).edx & (1 << bit) != 0
}

pub fn has_feature_ecx1(bit: u32) -> bool {
    cpuid(1, 0).ecx & (1 << bit) != 0
}

/// Family/model/stepping signature (CPUID.1:EAX); what `midr` was on arm64.
pub fn signature() -> u64 {
    cpuid(1, 0).eax as u64
}

/// SMAP (supervisor-mode access prevention) implemented? CPUID.7.0:EBX[20].
pub fn has_smap() -> bool {
    cpuid_max(0) >= 7 && cpuid(7, 0).ebx & (1 << 20) != 0
}

pub fn has_smep() -> bool {
    cpuid_max(0) >= 7 && cpuid(7, 0).ebx & (1 << 7) != 0
}

/// Opens a window in which the kernel may touch user memory (`stac`). No-op without SMAP.
#[inline(always)]
pub fn user_access_begin() {
    if SMAP_ON.load(core::sync::atomic::Ordering::Relaxed) {
        // SAFETY: STAC sets EFLAGS.AC; it is paired with `user_access_end`.
        unsafe { asm!("stac", options(nomem, nostack)) };
    }
}

#[inline(always)]
pub fn user_access_end() {
    if SMAP_ON.load(core::sync::atomic::Ordering::Relaxed) {
        // SAFETY: CLAC clears EFLAGS.AC.
        unsafe { asm!("clac", options(nomem, nostack)) };
    }
}

pub static SMAP_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Full memory barrier (what `dsb ish` was).
#[inline(always)]
pub fn dsb_ish() {
    // SAFETY: barrier only.
    unsafe { asm!("mfence", options(nostack, preserves_flags)) };
}

#[inline(always)]
pub fn isb() {
    // SAFETY: LFENCE serialises instruction execution.
    unsafe { asm!("lfence", options(nostack, preserves_flags)) };
}

/// x86 data and instruction caches are coherent: nothing to do (kept for the shared callers).
pub fn dcache_clean_pou(_addr: usize, _len: usize) {}
pub fn dcache_clean_poc(_addr: usize, _len: usize) {}
pub fn icache_invalidate_all() {}

/// DIT does not exist on x86; kept so `smp`/`proc` compile until they stop mentioning it.
pub fn has_dit() -> bool {
    false
}
pub fn enable_dit(_off: bool) -> bool {
    false
}
pub fn dit_on() -> bool {
    false
}
pub fn dit() -> bool {
    false
}

/// The `PerCpu` block of this CPU: GS:[24] of the per-CPU `ArchCpu` (see `exceptions`).
#[inline(always)]
pub fn percpu_ptr() -> usize {
    let v: usize;
    // SAFETY: GS base always points at this CPU's `ArchCpu` once `exceptions::init_cpu` ran
    // (before any Rust code that calls this); field 3 holds the PerCpu pointer.
    unsafe { asm!("mov {0}, gs:[24]", out(reg) v, options(nostack, preserves_flags, readonly)) };
    v
}

/// Sets the FS base (user TLS pointer) of the running thread.
///
/// # Safety
/// `v` must be a canonical address.
pub unsafe fn set_fs_base(v: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe { wrmsr(MSR_FS_BASE, v) };
}
