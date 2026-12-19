//! Embedded controller (EC) battery readout, read-only.
//!
//! The kernel has no ACPI/AML, so instead of evaluating `_BST`/`_BIF` this
//! reads the EC registers those methods read, at the offsets the author's
//! laptop DSDT declares in its `EmbeddedControl` field (H_EC device,
//! Dec. 198): `ECPS` status, `B1DC`/`B1FC` design/full-charge capacity,
//! `B1ST` state, `B1PR` rate, `B1RC` remaining capacity, `B1PV` voltage,
//! `B1RP` relative percent. Ports 0x62 (data) / 0x66 (command/status) come
//! from the same DSDT (`_CRS`). Machines without an EC (QEMU) or without a
//! battery simply report absent; nothing is ever written to the EC.

/// Raw battery fields, for the `ectest` log and the info syscall.
pub struct Battery {
    pub present: bool,
    pub ac: bool,
    pub percent: u32,
    pub charging: bool,
    pub state: u8,
    pub rate: u16,
    pub remaining: u16,
    pub full: u16,
    pub design: u16,
    pub voltage: u16,
    pub rel_percent: u8,
}

#[cfg(target_arch = "x86_64")]
mod imp {
    use super::Battery;
    use crate::arch::cpu::{inb, outb};
    use crate::sync::SpinLock;
    use crate::{bootargs, info, warn};

    const DATA: u16 = 0x62;
    const CMD: u16 = 0x66;
    const EC_READ: u8 = 0x80;
    const STATUS_OBF: u8 = 1 << 0;
    const STATUS_IBF: u8 = 1 << 1;

    // EC field offsets from the author's DSDT (see module docs).
    const ECPS: u8 = 0x80; // bit 0: AC connected, bit 1: battery present
    const B1DC: u8 = 0x84; // design capacity, u16
    const B1DV: u8 = 0x86; // design voltage, u16
    const B1FC: u8 = 0x88; // last full-charge capacity, u16
    const B1ST: u8 = 0x8c; // state: 1 discharging, 2 charging, 4 critical
    const B1PR: u8 = 0x8d; // present rate, u16
    const B1RC: u8 = 0x8f; // remaining capacity, u16
    const B1PV: u8 = 0x91; // present voltage, u16
    const B1RP: u8 = 0x93; // relative state of charge, percent

    /// Serializes EC transactions (the compositor polls every 2 s).
    static LOCK: SpinLock<()> = SpinLock::new(());

    fn wait_ibf_clear(cmd: u16) -> bool {
        for _ in 0..100_000 {
            if inb(cmd) & STATUS_IBF == 0 {
                return true;
            }
        }
        false
    }

    fn wait_obf_set(cmd: u16) -> bool {
        for _ in 0..100_000 {
            if inb(cmd) & STATUS_OBF != 0 {
                return true;
            }
        }
        false
    }

    /// Read one EC byte at explicit `(data, cmd)` ports. Caller holds `LOCK`.
    pub(crate) fn read_byte_at(data: u16, cmd: u16, off: u8) -> Option<u8> {
        if inb(cmd) == 0xff {
            return None; // no EC on this machine
        }
        // Drain any stale output byte (e.g. an EC query event).
        if inb(cmd) & STATUS_OBF != 0 {
            let _ = inb(data);
        }
        if !wait_ibf_clear(cmd) {
            return None;
        }
        outb(cmd, EC_READ);
        if !wait_ibf_clear(cmd) {
            return None;
        }
        outb(data, off);
        if !wait_obf_set(cmd) {
            return None;
        }
        Some(inb(data))
    }

    /// Read one EC byte. Caller holds `LOCK`.
    fn read_byte(off: u8) -> Option<u8> {
        read_byte_at(DATA, CMD, off)
    }

    fn read_u16(off: u8) -> Option<u16> {
        let lo = read_byte(off)? as u16;
        let hi = read_byte(off.wrapping_add(1))? as u16;
        Some(lo | (hi << 8))
    }

    pub fn ec_read_raw(data: u16, cmd: u16, off: u8) -> Option<u8> {
        let _g = LOCK.lock();
        read_byte_at(data, cmd, off)
    }

    pub fn battery() -> Option<Battery> {
        if let Some(b) = crate::drivers::acpi_bat::battery() {
            return Some(b);
        }
        let _g = LOCK.lock();
        let ecps = read_byte(ECPS)?;
        if ecps & 0x02 == 0 {
            return None; // no battery (or no EC answering like one)
        }
        let state = read_byte(B1ST)? & 0x07;
        let full = read_u16(B1FC)?;
        let remaining = read_u16(B1RC)?;
        let percent = if full > 0 {
            (remaining as u32 * 100 / full as u32).min(100)
        } else {
            0
        };
        Some(Battery {
            present: true,
            ac: ecps & 0x01 != 0,
            percent,
            charging: state & 0x02 != 0,
            state,
            rate: read_u16(B1PR).unwrap_or(0),
            remaining,
            full,
            design: read_u16(B1DC).unwrap_or(0),
            voltage: read_u16(B1PV).unwrap_or(0),
            rel_percent: read_byte(B1RP).unwrap_or(0),
        })
    }

    pub fn init() {
        crate::drivers::acpi_bat::init();
        if !bootargs::has("ectest") {
            return;
        }
        match battery() {
            Some(b) => info!(
                "ec: battery {}% (rel {}%) state {} charging {} ac {} remaining {} full {} design {} rate {} voltage {} -- EC PASS",
                b.percent,
                b.rel_percent,
                b.state,
                b.charging,
                b.ac,
                b.remaining,
                b.full,
                b.design,
                b.rate,
                b.voltage
            ),
            None => warn!("ec: no battery/EC answered (ectest)"),
        }
        let _ = B1DV;
    }
}

#[cfg(target_arch = "x86_64")]
pub use imp::{battery, ec_read_raw, init};

#[cfg(not(target_arch = "x86_64"))]
pub fn init() {}

#[cfg(not(target_arch = "x86_64"))]
pub fn battery() -> Option<Battery> {
    None
}
