//! Time source and tick: the TSC is the counter, the LAPIC timer fires the deadline.
//!
//! * `counter()` = `rdtsc` (the kernel assumes an invariant TSC; all CPUs tick at one rate).
//! * `frequency()` is measured once against the PIT (channel 2, ~50 ms) and cached.
//! * With TSC-deadline mode (CPUID.1:ECX[24]) `set_deadline` writes the absolute TSC value;
//!   otherwise the LAPIC timer runs one-shot and the remaining TSC ticks are converted with the
//!   LAPIC rate, also measured against the PIT.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::apic::{self, LAPIC_LVT_TIMER, LAPIC_TIMER_CUR, LAPIC_TIMER_DIV, LAPIC_TIMER_INIT};
use super::cpu;

const MSR_TSC_DEADLINE: u32 = 0x6e0;
const LVT_TSC_DEADLINE: u32 = 2 << 17;
const PIT_HZ: u64 = 1_193_182;
/// PIT counts in the calibration window (~50.0 ms).
const PIT_WINDOW: u16 = 59_659;
const WINDOW_PER_SEC: u64 = 20;

static TSC_HZ: AtomicU64 = AtomicU64::new(0);
static LAPIC_HZ: AtomicU64 = AtomicU64::new(0);
static DEADLINE_MODE: AtomicBool = AtomicBool::new(false);

/// Current counter value (TSC).
#[inline(always)]
pub fn counter() -> u64 {
    cpu::rdtsc()
}

/// Counter frequency in Hz (calibrated on first use).
pub fn frequency() -> u64 {
    let f = TSC_HZ.load(Ordering::Relaxed);
    if f != 0 {
        return f;
    }
    calibrate();
    TSC_HZ.load(Ordering::Relaxed)
}

/// Busy-waits `us` microseconds (boot-time use only: AP start-up delays).
pub fn udelay(us: u64) {
    let end = counter() + frequency() * us / 1_000_000;
    while counter() < end {
        core::hint::spin_loop();
    }
}

/// Programs PIT channel 2 for a one-shot of [`PIT_WINDOW`] counts and waits for it.
fn pit_window<F: FnMut()>(mut start: F) {
    let gate = cpu::inb(0x61);
    cpu::outb(0x61, (gate & 0xfc) | 1); // gate high, speaker off
    cpu::outb(0x43, 0xb0); // channel 2, lobyte/hibyte, mode 0
    cpu::outb(0x42, PIT_WINDOW as u8);
    cpu::outb(0x42, (PIT_WINDOW >> 8) as u8);
    // Re-arm the gate so the count starts now.
    cpu::outb(0x61, cpu::inb(0x61) & 0xfe);
    cpu::outb(0x61, cpu::inb(0x61) | 1);
    start();
    // Bounded: many laptops gate the PIT clock and OUT2 never rises.
    let began = cpu::rdtsc();
    while cpu::inb(0x61) & 0x20 == 0 && cpu::rdtsc() - began < 2_000_000_000 {
        core::hint::spin_loop();
    }
}

/// TSC frequency from CPUID (leaf 0x15, else 0x16), if the CPU reports it.
fn cpuid_tsc_hz() -> Option<u64> {
    use core::arch::x86_64::__cpuid;
    // SAFETY: CPUID is always available in long mode and has no side effects.
    #[allow(unused_unsafe)]
    let (max, l15, l16) = unsafe { (__cpuid(0).eax, __cpuid(0x15), __cpuid(0x16)) };
    if max >= 0x15 && l15.eax != 0 && l15.ebx != 0 && l15.ecx != 0 {
        return Some(l15.ecx as u64 * l15.ebx as u64 / l15.eax as u64);
    }
    if max >= 0x16 && l16.eax & 0xffff != 0 {
        return Some((l16.eax & 0xffff) as u64 * 1_000_000);
    }
    None
}

fn calibrate() {
    if let Some(hz) = cpuid_tsc_hz() {
        TSC_HZ.store(hz, Ordering::Relaxed);
        return;
    }
    let t0 = cpu::rdtsc();
    pit_window(|| {});
    let t1 = cpu::rdtsc();
    let hz = (t1 - t0) * WINDOW_PER_SEC;
    let _ = PIT_HZ;
    TSC_HZ.store(hz.max(1), Ordering::Relaxed);
}

fn calibrate_lapic() {
    lapic_setup_oneshot();
    apic::lapic_reg_write(LAPIC_TIMER_INIT, u32::MAX);
    pit_window(|| {});
    let left = apic::lapic_reg_read(LAPIC_TIMER_CUR);
    apic::lapic_reg_write(LAPIC_TIMER_INIT, 0);
    let hz = (u32::MAX - left) as u64 * WINDOW_PER_SEC;
    LAPIC_HZ.store(hz.max(1), Ordering::Relaxed);
}

fn lapic_setup_oneshot() {
    apic::lapic_reg_write(LAPIC_TIMER_DIV, 0xb); // divide by 1
    apic::lapic_reg_write(LAPIC_LVT_TIMER, 1 << 16 | apic::TIMER_VECTOR as u32);
}

/// Per-CPU timer setup (the boot CPU also measures the clocks): unmasked LVT entry in the
/// right mode, timer disarmed. Requires the LAPIC to be enabled (`apic::init_cpu_lapic`).
pub fn init_cpu() {
    let _ = frequency();
    if cpu::has_feature_ecx1(24) {
        DEADLINE_MODE.store(true, Ordering::Relaxed);
        apic::lapic_reg_write(LAPIC_LVT_TIMER, LVT_TSC_DEADLINE | apic::TIMER_VECTOR as u32);
    } else {
        if LAPIC_HZ.load(Ordering::Relaxed) == 0 {
            calibrate_lapic();
        }
        lapic_setup_oneshot();
        apic::lapic_reg_write(LAPIC_LVT_TIMER, apic::TIMER_VECTOR as u32);
    }
    disarm();
}

/// Kept for the shared caller that used to deny EL0 timer access: on x86 user code reading the
/// TSC is harmless, so this only brings the timer up on this CPU.
pub fn deny_el0_access() {
    init_cpu();
}

/// Arms the timer to fire when the counter reaches `ticks` (absolute).
#[inline]
pub fn set_deadline(ticks: u64) {
    if DEADLINE_MODE.load(Ordering::Relaxed) {
        // SAFETY: writes this CPU's TSC-deadline MSR (mode selected in `init_cpu`).
        unsafe { cpu::wrmsr(MSR_TSC_DEADLINE, ticks) };
    } else {
        let now = counter();
        let delta = ticks.saturating_sub(now);
        let lapic = LAPIC_HZ.load(Ordering::Relaxed) as u128;
        let tsc = TSC_HZ.load(Ordering::Relaxed).max(1) as u128;
        let count = (delta as u128 * lapic / tsc).clamp(1, u32::MAX as u128) as u32;
        apic::lapic_reg_write(LAPIC_TIMER_INIT, count);
    }
}

/// Disables the timer (deasserts its interrupt).
#[inline]
pub fn disarm() {
    if DEADLINE_MODE.load(Ordering::Relaxed) {
        // SAFETY: as in `set_deadline`; a zero deadline disarms.
        unsafe { cpu::wrmsr(MSR_TSC_DEADLINE, 0) };
    } else {
        apic::lapic_reg_write(LAPIC_TIMER_INIT, 0);
    }
}
