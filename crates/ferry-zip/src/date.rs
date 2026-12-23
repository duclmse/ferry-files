//! Zip files' dates, which are MS-DOS's: two numbers, to two seconds, from 1980 to 2107. They
//! have no time zone; here they're taken as UTC.

/// `secs` since 1970 as a zip's (time, date): 1980's first day when it can't say it.
pub fn dos_time(secs: i64) -> (u16, u16) {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a date in the Gregorian calendar (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if !(1980..=2107).contains(&year) {
        return (0, 1 << 5 | 1);
    }
    let time = (rem / 3600) << 11 | (rem % 3600 / 60) << 5 | (rem % 60 / 2);
    let date = (year - 1980) << 9 | month << 5 | day;
    (time as u16, date as u16)
}

/// A zip's `time` and `date` in seconds since 1970, or None when they aren't a time of day and a
/// date of the calendar.
pub fn unix_time(time: u16, date: u16) -> Option<i64> {
    let (time, date) = (time as i64, date as i64);
    let (hour, minute, second) = (time >> 11, time >> 5 & 63, (time & 31) * 2);
    let (year, month, day) = (1980 + (date >> 9), date >> 5 & 15, date & 31);
    if hour > 23 || minute > 59 || second > 59 || !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    // Hinnant's days_from_civil; every year here is in one era of 400 years or the next.
    let y = year - i64::from(month <= 2);
    let (era, yoe) = (y / 400, y % 400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    // A day its month doesn't have (30 February) is another day by now.
    (dos_time(secs) == (time as u16, date as u16)).then_some(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        // 2024-02-29 23:59:58 and 2024-03-05 06:07:08, as `date -u` gives them.
        for secs in [1_709_251_198, 1_709_618_828, 315_532_800, 4_354_819_198] {
            let (t, d) = dos_time(secs);
            assert_eq!(unix_time(t, d), Some(secs));
        }
        assert_eq!(dos_time(1_709_251_198), (0xbf7d, 0x585d));
        assert_eq!(dos_time(1_709_251_199), (0xbf7d, 0x585d), "to two seconds");
        // Before 1980 and after 2107.
        assert_eq!(dos_time(0), (0, 0x21));
        assert_eq!(dos_time(4_354_819_200), (0, 0x21));
        assert_eq!(dos_time(-1), (0, 0x21));
        // 30 February, month 0, hour 24.
        assert_eq!(unix_time(0, 44 << 9 | 2 << 5 | 30), None);
        assert_eq!(unix_time(0, 0), None);
        assert_eq!(unix_time(24 << 11, 0x21), None);
    }
}
