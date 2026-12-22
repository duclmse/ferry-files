//! Cron schedules, as crontab writes them: `minute hour day month weekday`, each `*`, a number, a
//! range (`1-5`), a list (`1,15`) or a step (`*/15`, `9-17/2`), months and weekdays also by name
//! (`jan`, `mon`), and `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`. As in crontab, a
//! day and a weekday both given mean either (`0 9 1 * mon`: the 1st, and every Monday); 7 is
//! Sunday too.

/// A parsed schedule. It matches times given as the clock shows them; which clock is the
/// caller's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// One field's allowed values as bits, and whether it was `*`.
fn field(text: &str, what: &str, lo: u32, hi: u32, names: &[&str]) -> Result<(u64, bool), String> {
    let value = |s: &str| -> Result<u32, String> {
        let l = s.to_ascii_lowercase();
        if let Some(i) = names.iter().position(|n| *n == l) {
            // Months are named from 1, weekdays from 0.
            return Ok(i as u32 + lo);
        }
        let n: u32 = s.parse().map_err(|_| format!("“{s}” isn't a {what}"))?;
        // Sunday is 0 and 7.
        let n = if what == "weekday" && n == 7 { 0 } else { n };
        if n < lo || n > hi {
            return Err(format!("{what} {s} isn't between {lo} and {hi}"));
        }
        Ok(n)
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let s: u32 = s
                    .parse()
                    .ok()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| format!("“{part}”: a step is a whole number, as */15"))?;
                (r, s)
            }
            None => (part, 1),
        };
        let (from, to) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let v = value(range)?;
            // "5/10" runs from 5 to the end, as crontab does.
            (v, if step > 1 { hi } else { v })
        };
        let to = if what == "weekday" && range.ends_with("-7") {
            7
        } else {
            to
        };
        if from > to {
            return Err(format!(
                "“{part}”: a range goes from the smaller to the bigger"
            ));
        }
        let mut v = from;
        while v <= to {
            bits |= 1 << (v % if what == "weekday" { 7 } else { 64 });
            v += step;
        }
    }
    Ok((bits, text == "*"))
}

impl Cron {
    /// The schedule `text` says, or why it isn't one, in words.
    pub fn parse(text: &str) -> Result<Cron, String> {
        let text = text.trim();
        let alias = match text.to_ascii_lowercase().as_str() {
            "@hourly" => Some("0 * * * *"),
            "@daily" | "@midnight" => Some("0 0 * * *"),
            "@weekly" => Some("0 0 * * 0"),
            "@monthly" => Some("0 0 1 * *"),
            "@yearly" | "@annually" => Some("0 0 1 1 *"),
            _ => None,
        };
        let text = alias.unwrap_or(text);
        let f: Vec<&str> = text.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!(
                "“{text}” has {} parts; a schedule has five: minute hour day month weekday",
                f.len()
            ));
        }
        let (minutes, _) = field(f[0], "minute", 0, 59, &[])?;
        let (hours, _) = field(f[1], "hour", 0, 23, &[])?;
        let (days, any_day) = field(f[2], "day", 1, 31, &[])?;
        let (months, _) = field(f[3], "month", 1, 12, &MONTHS)?;
        let (weekdays, any_weekday) = field(f[4], "weekday", 0, 7, &WEEKDAYS)?;
        Ok(Cron {
            minutes,
            hours: hours as u32,
            days: days as u32,
            months: months as u16,
            weekdays: weekdays as u8,
            any_day,
            any_weekday,
        })
    }

    /// Whether it runs at this minute: `month` and `day` from 1, `weekday` 0 for Sunday.
    pub fn matches(&self, minute: u32, hour: u32, day: u32, month: u32, weekday: u32) -> bool {
        let has = |bits: u64, v: u32| v < 64 && bits & (1 << v) != 0;
        let day_ok = has(self.days as u64, day);
        let weekday_ok = has(self.weekdays as u64, weekday % 7);
        let date = match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (false, true) => day_ok,
            (true, false) => weekday_ok,
            (false, false) => day_ok || weekday_ok,
        };
        has(self.minutes, minute)
            && has(self.hours as u64, hour)
            && has(self.months as u64, month)
            && date
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_match_as_crontab_says() {
        let c = Cron::parse("*/15 9-17 * * mon-fri").unwrap();
        // 2026-12-21 is a Monday.
        assert!(c.matches(0, 9, 21, 12, 1));
        assert!(c.matches(45, 17, 25, 12, 5));
        assert!(!c.matches(10, 9, 21, 12, 1));
        assert!(!c.matches(0, 18, 21, 12, 1));
        assert!(!c.matches(0, 9, 26, 12, 6));

        // A day and a weekday: either.
        let c = Cron::parse("0 9 1 * mon").unwrap();
        assert!(c.matches(0, 9, 1, 3, 3));
        assert!(c.matches(0, 9, 8, 3, 1));
        assert!(!c.matches(0, 9, 9, 3, 2));

        // Sunday is 0 and 7; names and lists.
        let c = Cron::parse("30 6 * jan,JUL 7").unwrap();
        assert!(c.matches(30, 6, 4, 1, 0));
        assert!(c.matches(30, 6, 5, 7, 0));
        assert!(!c.matches(30, 6, 5, 8, 0));
        assert!(Cron::parse("0 0 * * 5-7").unwrap().matches(0, 0, 3, 1, 0));

        assert_eq!(Cron::parse("@daily"), Cron::parse("0 0 * * *"));
        assert!(Cron::parse("5/20 * * * *").unwrap().matches(45, 3, 1, 1, 0));
        assert!(!Cron::parse("5/20 * * * *").unwrap().matches(40, 3, 1, 1, 0));
    }

    #[test]
    fn bad_schedules_say_why() {
        for (text, says) in [
            ("* * * *", "has 4 parts"),
            ("60 * * * *", "minute 60 isn't between 0 and 59"),
            ("* * 0 * *", "day 0 isn't between 1 and 31"),
            ("* * * foo *", "“foo” isn't a month"),
            ("*/0 * * * *", "a step is a whole number"),
            ("5-1 * * * *", "from the smaller to the bigger"),
        ] {
            let e = Cron::parse(text).unwrap_err();
            assert!(e.contains(says), "{text}: {e}");
        }
    }
}
