//! Cron expressions with the usual five fields, in UTC.
use anyhow::{Context, Result, ensure};

pub struct Schedule {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// With both a day and a weekday given, either one is enough.
    either: bool,
}

fn field(s: &str, min: u32, max: u32) -> Result<u64> {
    let mut bits = 0u64;
    for part in s.split(',') {
        let (range, step) = part.split_once('/').map_or((part, None), |(r, s)| (r, Some(s)));
        let step: u32 = step.map_or(Ok(1), str::parse).ok().filter(|s| (1..=max).contains(s)).with_context(|| format!("\"{part}\" is not valid"))?;
        let number = |n: &str| n.parse::<u32>().ok().filter(|n| (min..=max).contains(n)).with_context(|| format!("\"{n}\" must be between {min} and {max}"));
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a)?, number(b)?)
        } else {
            let n = number(range)?;
            // "5/15" means from 5 on, every 15.
            (n, if part.contains('/') { max } else { n })
        };
        ensure!(from <= to, "\"{part}\" goes backwards");
        for n in (from..=to).step_by(step as usize) {
            bits |= 1 << n;
        }
    }
    Ok(bits)
}

/// (year, month, day) of a day counted from 1970-01-01.
pub fn date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = ((doy - (153 * mp + 2) / 5 + 1) as u32, if mp < 10 { mp + 3 } else { mp - 9 } as u32);
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
/// 20261222T031500Z
pub fn stamp(unix: i64) -> String {
    let (y, m, d) = date(unix.div_euclid(86400));
    let s = unix.rem_euclid(86400);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

impl Schedule {
    pub fn parse(s: &str) -> Result<Self> {
        let f: Vec<_> = s.split_whitespace().collect();
        ensure!(f.len() == 5, "a schedule has five parts: minute, hour, day, month, weekday");
        let mut weekdays = field(f[4], 0, 7).context("weekday")?;
        // 7 is Sunday too.
        weekdays |= weekdays >> 7;
        let out = Self {
            minutes: field(f[0], 0, 59).context("minute")?,
            hours: field(f[1], 0, 23).context("hour")?,
            days: field(f[2], 1, 31).context("day")?,
            months: field(f[3], 1, 12).context("month")?,
            weekdays,
            either: !f[2].starts_with('*') && !f[4].starts_with('*'),
        };
        ensure!(out.next(0).is_some(), "this schedule never happens");
        Ok(out)
    }
    fn on_day(&self, day: i64) -> bool {
        let (_, m, d) = date(day);
        let week = (day + 4).rem_euclid(7);
        let (by_day, by_week) = (self.days >> d & 1 == 1, self.weekdays >> week & 1 == 1);
        self.months >> m & 1 == 1 && if self.either { by_day || by_week } else { by_day && by_week }
    }
    /// The first moment strictly after `t`.
    pub fn next(&self, t: i64) -> Option<i64> {
        let start = t.div_euclid(60) + 1;
        let first = start.div_euclid(1440);
        // Eight years cover the 29th of February around the year 2100.
        for day in first..first + 366 * 8 {
            if !self.on_day(day) {
                continue;
            }
            let from = if day == first { start.rem_euclid(1440) } else { 0 };
            if let Some(m) = (from..1440).find(|m| self.hours >> (m / 60) & 1 == 1 && self.minutes >> (m % 60) & 1 == 1) {
                return Some((day * 1440 + m) * 60);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedules() {
        // 2026-12-22 00:00 UTC is a Tuesday.
        let t = 1_797_897_600;
        assert_eq!(stamp(t), "20261222T000000Z");
        let next = |s: &str| stamp(Schedule::parse(s).unwrap().next(t).unwrap());
        assert_eq!(next("* * * * *"), "20261222T000100Z");
        assert_eq!(next("0 3 * * *"), "20261222T030000Z");
        assert_eq!(next("0 0 * * *"), "20261223T000000Z");
        assert_eq!(next("*/15 9-17 * * 1-5"), "20261222T090000Z");
        assert_eq!(next("0 0 * * 7"), "20261227T000000Z");
        assert_eq!(next("0 0 * * 0"), "20261227T000000Z");
        assert_eq!(next("30 4 1,15 * *"), "20270101T043000Z");
        assert_eq!(next("0 0 13 * 5"), "20261225T000000Z");
        assert_eq!(next("0 0 29 2 *"), "20280229T000000Z");
        for bad in ["", "* * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "*/0 * * * *", "5-1 * * * *", "0 0 31 2 *", "a * * * *"] {
            assert!(Schedule::parse(bad).is_err(), "{bad}");
        }
    }
}
