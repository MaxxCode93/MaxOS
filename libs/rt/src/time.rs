//! Monotonic time and sleeping.

use core::ops::{Add, Sub};
pub use core::time::Duration;

use crate::sys;

/// A point on the monotonic clock (nanoseconds since boot).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Default)]
pub struct Instant(u64);

impl Instant {
    pub fn now() -> Self {
        Instant(sys::clock_get())
    }

    pub const fn from_nanos(ns: u64) -> Self {
        Instant(ns)
    }

    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    pub fn elapsed(self) -> Duration {
        Instant::now() - self
    }

    /// `now + d` (saturating), handy for deadlines.
    pub fn after(d: Duration) -> Self {
        Instant::now() + d
    }
}

/// Latest finite deadline (`DEADLINE_INFINITE` is reserved for "never").
const LAST_DEADLINE: u64 = maxos_abi::DEADLINE_INFINITE - 1;

impl Add<Duration> for Instant {
    type Output = Instant;
    fn add(self, d: Duration) -> Instant {
        // Saturate below DEADLINE_INFINITE so a huge timeout is "infinite", not an overflow.
        Instant(
            self.0
                .saturating_add(d.as_nanos().min(u64::MAX as u128) as u64)
                .min(LAST_DEADLINE),
        )
    }
}

impl Sub for Instant {
    type Output = Duration;
    fn sub(self, earlier: Instant) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }
}

/// Sleeps for at least `d`.
pub fn sleep(d: Duration) {
    sleep_until(Instant::now() + d);
}

/// Sleeps until `deadline` (interruptible only by process termination).
pub fn sleep_until(deadline: Instant) {
    while Instant::now() < deadline {
        let _ = sys::object_wait_many(core::ptr::null_mut(), 0, deadline.as_nanos());
    }
}

/// Wall-clock time: nanoseconds since the Unix epoch, UTC (`Error::UNSUPPORTED` when the
/// machine has no real-time clock). Unlike [`Instant`] it is not monotonic across RTC
/// corrections; use it for display, not for deadlines.
pub fn wall_clock_ns() -> crate::Result<u64> {
    sys::clock_wall()
}

/// Sets the system's wall-clock time (UTC nanoseconds since the Unix epoch).
pub fn set_wall_clock_ns(unix_ns: u64) -> crate::Result<()> {
    sys::clock_set_wall(unix_ns).map(|_| ())
}

/// A broken-down UTC date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DateTime {
    pub year: u32,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub nanosecond: u32,
    /// 0 = Monday .. 6 = Sunday.
    pub weekday: u32,
}

impl DateTime {
    /// Converts nanoseconds since the Unix epoch (proleptic Gregorian calendar).
    pub fn from_unix_ns(ns: u64) -> DateTime {
        let secs = ns / 1_000_000_000;
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        DateTime {
            year: year as u32,
            month: month as u32,
            day: day as u32,
            hour: (rem / 3600) as u32,
            minute: (rem / 60 % 60) as u32,
            second: (rem % 60) as u32,
            nanosecond: (ns % 1_000_000_000) as u32,
            // 1970-01-01 was a Thursday.
            weekday: ((days + 3).rem_euclid(7)) as u32,
        }
    }

    /// The current UTC time.
    pub fn now_utc() -> crate::Result<DateTime> {
        wall_clock_ns().map(DateTime::from_unix_ns)
    }

    /// "Mon".."Sun".
    pub fn weekday_name(&self) -> &'static str {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][self.weekday as usize % 7]
    }

    /// "Jan".."Dec".
    pub fn month_name(&self) -> &'static str {
        [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][(self.month as usize + 11) % 12]
    }

    /// Converts a valid broken-down UTC date/time to nanoseconds since the Unix epoch.
    /// Returns `None` if any field is out of range (including invalid day for the month).
    pub fn to_unix_ns(&self) -> Option<u64> {
        if self.year < 1970
            || !(1..=12).contains(&self.month)
            || !(1..=31).contains(&self.day)
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.nanosecond >= 1_000_000_000
        {
            return None;
        }
        let max_d = days_in_month(self.year, self.month);
        if self.day > max_d {
            return None;
        }
        // Howard Hinnant's days_from_civil.
        let y = self.year as i64 - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = self.month as i64;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        if days < 0 {
            return None;
        }
        let secs = days as u64 * 86_400
            + self.hour as u64 * 3600
            + self.minute as u64 * 60
            + self.second as u64;
        secs.checked_mul(1_000_000_000)?
            .checked_add(self.nanosecond as u64)
    }
}

/// Days in `month` (`1..=12`) of `year` (proleptic Gregorian).
pub fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}
