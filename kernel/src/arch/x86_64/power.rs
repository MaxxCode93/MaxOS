//! Power control and application-processor start (counterpart of PSCI).
//!
//! Shutdown and reset use the well-known emulator/chipset ports for now (QEMU q35/i440fx,
//! Bochs, VirtualBox, Intel reset-control register, 8042). Reading the real PM1a/SLP_TYP
//! values from ACPI (through the synthetic device tree) is a Fase 3/4 refinement.

use super::{apic, cpu, timer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerError {
    NotSupported,
    NoApic,
    InvalidAddress,
}

/// Nothing to read from the device tree yet; kept so the call site (`main`) stays the same.
pub fn init(_fdt: &crate::dtb::Fdt) -> bool {
    true
}

pub fn conduit_name() -> &'static str {
    "ports"
}

/// Starts the CPU with APIC ID `apic_id` in real mode at the physical page `entry`
/// (4 KiB aligned, below 1 MiB), using the INIT-SIPI-SIPI sequence.
pub fn cpu_on(apic_id: u32, entry: u64) -> Result<(), PowerError> {
    if !apic::ready() {
        return Err(PowerError::NoApic);
    }
    if entry & 0xfff != 0 || entry >= 0x10_0000 {
        return Err(PowerError::InvalidAddress);
    }
    apic::send_init(apic_id);
    timer::udelay(10_000);
    let page = (entry >> 12) as u8;
    apic::send_startup(apic_id, page);
    timer::udelay(200);
    apic::send_startup(apic_id, page);
    timer::udelay(200);
    Ok(())
}

/// Powers the machine off. Falls back to halting this CPU.
pub fn system_off() -> ! {
    // Queued console output must not be lost.
    crate::console::flush();
    cpu::outw(0x604, 0x2000); // QEMU q35 / i440fx ACPI PM1a_CNT
    cpu::outw(0xb004, 0x2000); // Bochs, old QEMU
    cpu::outw(0x4004, 0x3400); // VirtualBox
    cpu::halt()
}

pub fn system_reset() -> ! {
    crate::console::flush();
    cpu::outb(0xcf9, 0x02);
    cpu::outb(0xcf9, 0x06); // reset control register: hard reset
    cpu::outb(0x64, 0xfe); // 8042 pulse reset line
    cpu::halt()
}
