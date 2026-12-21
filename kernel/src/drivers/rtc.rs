//! PL031 real-time clock (QEMU `virt` has one): wall-clock time for `CLOCK_WALL`.
//!
//! The PL031 counts whole seconds since the Unix epoch (QEMU seeds it with the host's UTC
//! time). Sub-second resolution comes from the monotonic clock: wall = monotonic + `offset`.
//! Every read also samples the RTC and nudges `offset` so the estimate stays inside the second
//! the RTC reports; starting from the beginning of the first observed second, corrections only
//! move it forward, so after a few reads it converges to the true second boundary.
//!
//! Optional: with no PL031 in the device tree [`wall_ns`] returns `None`.

use crate::mm::mmio::MmioRegion;
use crate::sync::{Once, SpinLock};
use crate::{dtb, info, mm, time, warn};

const RTCDR: usize = 0x000;
const RTCCR: usize = 0x00c;
const PERIPH_ID0: usize = 0xfe0;

const NS: i64 = 1_000_000_000;

struct Rtc {
    /// `None` for the x86 CMOS clock (read once at boot).
    regs: Option<MmioRegion>,
    /// Wall-clock ns minus monotonic ns.
    offset: SpinLock<i64>,
}

static RTC: Once<Rtc> = Once::new();

/// `LATE_INIT` stage: finds and maps the PL031.
pub fn init() {
    let fdt = dtb::get();
    let Some(node) = fdt.find_compatible("arm,pl031").next() else {
        #[cfg(target_arch = "x86_64")]
        init_cmos();
        #[cfg(not(target_arch = "x86_64"))]
        info!("rtc: no PL031, wall clock unavailable");
        return;
    };
    let Some((pa, len)) = node.reg().next() else {
        warn!("rtc: PL031 node without reg");
        return;
    };
    let regs = match mm::ioremap(pa as usize, (len as usize).max(0x1000)) {
        Ok(r) => r,
        Err(_) => {
            warn!("rtc: cannot map PL031 at {:#x}", pa);
            return;
        }
    };
    if regs.read32(PERIPH_ID0) & 0xff != 0x31 {
        warn!("rtc: device at {:#x} is not a PL031", pa);
        return;
    }
    if regs.read32(RTCCR) & 1 == 0 {
        regs.write32(RTCCR, 1);
    }
    let secs = regs.read32(RTCDR) as i64;
    let mono = time::now_ns() as i64;
    let _ = RTC.set(Rtc {
        regs: Some(regs),
        offset: SpinLock::new(secs * NS - mono),
    });
    let (y, mo, d, h, mi, s) = civil(secs as u64);
    info!(
        "rtc: PL031 at {:#x}, {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        pa, y, mo, d, h, mi, s
    );
}

/// Nanoseconds since the Unix epoch (UTC), or `None` without an RTC.
pub fn wall_ns() -> Option<u64> {
    let r = RTC.get()?;
    let mut off = r.offset.lock();
    let mono = time::now_ns() as i64;
    if let Some(regs) = &r.regs {
        let lo = regs.read32(RTCDR) as i64 * NS;
        let hi = lo + NS - 1;
        let est = mono + *off;
        if est < lo {
            *off = lo - mono;
        } else if est > hi {
            *off = hi - mono;
        }
    }
    Some((mono + *off) as u64)
}

/// Sets the kernel's wall-clock time (UTC nanoseconds since the Unix epoch).
pub fn set_wall_ns(ns: u64) -> crate::object::KResult<()> {
    let Ok(ns_i64) = i64::try_from(ns) else {
        return Err(crate::object::Error::INVALID);
    };
    let Some(r) = RTC.get() else {
        return Err(crate::object::Error::UNSUPPORTED);
    };
    let mut off = r.offset.lock();
    let mono = time::now_ns() as i64;
    if let Some(regs) = &r.regs {
        let secs = (ns / 1_000_000_000) as u32;
        regs.write32(RTCDR, secs);
    } else {
        #[cfg(target_arch = "x86_64")]
        write_cmos(ns / 1_000_000_000);
    }
    *off = ns_i64 - mono;
    Ok(())
}

pub fn available() -> bool {
    RTC.get().is_some()
}

/// `(year, month, day, hour, minute, second)` of a Unix time (proleptic Gregorian, UTC).
pub fn civil(secs: u64) -> (u32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's days_from_civil inverse.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y as u32,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        (rem / 60 % 60) as u32,
        (rem % 60) as u32,
    )
}

crate::ktest!(
    fn rtc_civil_and_wall_clock() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil(1_700_000_000), (2023, 11, 14, 22, 13, 20));
        assert_eq!(civil(4_102_444_799), (2099, 12, 31, 23, 59, 59));
        let Some(a) = wall_ns() else {
            crate::kprint!("  no RTC, skipped\n");
            return;
        };
        // After 2020-01-01 and before 2100.
        assert!(a > 1_577_836_800 * NS as u64 && a < 4_102_444_800 * NS as u64);
        crate::sched::sleep(core::time::Duration::from_millis(5));
        let b = wall_ns().unwrap();
        let d = b.saturating_sub(a);
        assert!(
            (4_000_000..1_100_000_000).contains(&d),
            "wall clock advanced {} ns in 5 ms",
            d
        );
    }
);

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's `days_from_civil`).
#[cfg(target_arch = "x86_64")]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// PC CMOS real-time clock (ports 0x70/0x71), read once at boot and then advanced with the
/// monotonic clock. The CMOS is assumed to hold UTC (QEMU's and VirtualBox's default).
#[cfg(target_arch = "x86_64")]
fn init_cmos() {
    use crate::arch::cpu::{inb, outb};

    fn rd(reg: u8) -> u8 {
        outb(0x70, reg);
        inb(0x71)
    }
    let read = || {
        for _ in 0..1_000_000 {
            if rd(0x0a) & 0x80 == 0 {
                break; // no update in progress
            }
        }
        [rd(0x00), rd(0x02), rd(0x04), rd(0x07), rd(0x08), rd(0x09), rd(0x32)]
    };
    let mut raw = read();
    for _ in 0..5 {
        let again = read();
        if again == raw {
            break;
        }
        raw = again;
    }
    let sb = rd(0x0b);
    let bcd = sb & 4 == 0;
    let conv = |v: u8| -> i64 {
        if bcd {
            ((v & 0x0f) + (v >> 4) * 10) as i64
        } else {
            v as i64
        }
    };
    let pm = raw[2] & 0x80 != 0;
    let mut hour = conv(raw[2] & 0x7f);
    if sb & 2 == 0 {
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    let century = match conv(raw[6]) {
        c @ 19..=21 => c,
        _ => 20,
    };
    let (sec, min) = (conv(raw[0]), conv(raw[1]));
    let (day, mon, year) = (conv(raw[3]), conv(raw[4]), century * 100 + conv(raw[5]));
    if !(1..=12).contains(&mon) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        warn!("rtc: CMOS holds an invalid date, wall clock unavailable");
        return;
    }
    let secs = days_from_civil(year, mon, day) * 86_400 + hour * 3600 + min * 60 + sec;
    let mono = time::now_ns() as i64;
    let _ = RTC.set(Rtc {
        regs: None,
        offset: SpinLock::new(secs * NS - mono),
    });
    info!(
        "rtc: CMOS, {:04}-{:02}-{:02} {:02}:{:02}:{:02} (taken as UTC)",
        year, mon, day, hour, min, sec
    );
}

/// Writes `secs` (UTC Unix seconds) back to the PC CMOS RTC (ports 0x70/0x71) so manual
/// date/time changes persist across QEMU reboots with `-rtc base=...` / CMOS backing.
#[cfg(target_arch = "x86_64")]
fn write_cmos(secs: u64) {
    use crate::arch::cpu::{inb, outb};

    fn rd(reg: u8) -> u8 {
        outb(0x70, reg);
        inb(0x71)
    }
    fn wr(reg: u8, val: u8) {
        outb(0x70, reg);
        outb(0x71, val);
    }

    let (year, mon, day, hour, min, sec) = civil(secs);
    for _ in 0..1_000_000 {
        if rd(0x0a) & 0x80 == 0 {
            break;
        }
    }
    let sb = rd(0x0b);
    let bcd = sb & 4 == 0;
    let mode_24h = sb & 2 != 0;
    let enc = |v: u32| -> u8 {
        let v = v as u8;
        if bcd { ((v / 10) << 4) | (v % 10) } else { v }
    };
    let hr_byte = if mode_24h {
        enc(hour)
    } else {
        let pm = hour >= 12;
        let h12 = match hour % 12 {
            0 => 12,
            h => h,
        };
        enc(h12) | if pm { 0x80 } else { 0 }
    };

    wr(0x0b, sb | 0x80); // inhibit updates while writing
    wr(0x00, enc(sec));
    wr(0x02, enc(min));
    wr(0x04, hr_byte);
    wr(0x07, enc(day));
    wr(0x08, enc(mon));
    wr(0x09, enc(year % 100));
    wr(0x32, enc(year / 100));
    wr(0x0b, sb & !0x80);
}
