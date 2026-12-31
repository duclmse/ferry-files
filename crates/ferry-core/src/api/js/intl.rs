//! A script's `Intl` (`web.js` makes the objects): ICU4X, with the locale data built in. Each
//! call is one question, its options as `web.js` resolved them; formatters are made for it, and
//! collators kept, as a sort asks one many times.

use std::collections::HashMap;
use std::fmt;

use fixed_decimal::{
    Decimal, FloatPrecision, SignDisplay, SignedRoundingMode, UnsignedRoundingMode,
};
use icu_locale::{Locale, LocaleExpander};
use serde_json::{Value, json};
use writeable::{Part, PartsWrite, Writeable};

/// What a script asks of Intl: its answer, or why not, as a RangeError says it.
pub fn ask(op: &str, a: &Value, collators: &mut Collators) -> Result<Value, String> {
    match op {
        "locales" => locales(a),
        "maximize" | "minimize" => expand(op, a),
        "number" => number(a),
        "plural" => plural(a),
        "compare" => compare(a, collators),
        "list" => list(a),
        "date" => date(a),
        "relative" => relative(a),
        "display" => display(a),
        "segment" => segment(a),
        "zone" => zone(a),
        _ => Err(format!("Intl has no {op}.")),
    }
}

/// Collators made, by their locale and options.
pub type Collators = HashMap<String, icu_collator::CollatorBorrowed<'static>>;

fn text<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn int(a: &Value, k: &str) -> Option<i16> {
    a.get(k)
        .and_then(Value::as_i64)
        .map(|n| n.clamp(-1000, 1000) as i16)
}

/// The locale a question is for: `locale`, with the Unicode extensions its options add.
fn locale(a: &Value) -> Result<Locale, String> {
    let tag = text(a, "locale").unwrap_or("en-US");
    let mut tag = tag.to_string();
    if let Some(ext) = text(a, "u").filter(|e| !e.is_empty()) {
        tag = format!("{tag}-u-{ext}");
    }
    Locale::try_from_str(&tag).map_err(|_| format!("Incorrect locale information provided: {tag}"))
}

/// `list`'s tags, canonical, each once.
fn locales(a: &Value) -> Result<Value, String> {
    let mut out: Vec<String> = vec![];
    for tag in a
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let tag = tag.as_str().ok_or("A locale is a string.")?;
        let l = Locale::try_from_str(tag)
            .map_err(|_| format!("Incorrect locale information provided: {tag}"))?;
        let s = l.to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(json!(out))
}

fn expand(op: &str, a: &Value) -> Result<Value, String> {
    let mut l = locale(a)?;
    let x = LocaleExpander::new_extended();
    if op == "maximize" {
        x.maximize(&mut l.id);
    } else {
        x.minimize(&mut l.id);
    }
    Ok(json!(l.to_string()))
}

/// What a formatter wrote, in the parts it marked: [type, text] pairs, the rest "literal".
struct Parts {
    out: String,
    spans: Vec<(usize, usize, Part)>,
}

impl fmt::Write for Parts {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.out.push_str(s);
        Ok(())
    }
}

impl PartsWrite for Parts {
    type SubPartsWrite = Parts;
    fn with_part(
        &mut self,
        part: Part,
        mut f: impl FnMut(&mut Self::SubPartsWrite) -> fmt::Result,
    ) -> fmt::Result {
        let start = self.out.len();
        f(self)?;
        self.spans.push((start, self.out.len(), part));
        Ok(())
    }
}

/// `w`'s text and its parts, as Intl's formatToParts names them.
fn parts(w: &impl Writeable) -> Value {
    let mut p = Parts {
        out: String::new(),
        spans: vec![],
    };
    let _ = w.write_to_parts(&mut p);
    // Each character's part is the narrowest that holds it.
    let kind = |at: usize| -> &'static str {
        p.spans
            .iter()
            .filter(|(s, e, _)| *s <= at && at < *e)
            .min_by_key(|(s, e, _)| e - s)
            .map_or("literal", |(_, _, part)| named(part))
    };
    let mut list: Vec<(&str, String)> = vec![];
    for (at, c) in p.out.char_indices() {
        let k = kind(at);
        match list.last_mut() {
            Some((last, s)) if *last == k => s.push(c),
            _ => list.push((k, c.to_string())),
        }
    }
    json!({
        "text": p.out,
        "parts": list.into_iter().map(|(k, s)| json!([k, s])).collect::<Vec<_>>(),
    })
}

fn named(p: &Part) -> &'static str {
    match p.value {
        "era" | "year" | "month" | "day" | "weekday" | "hour" | "minute" | "second" => p.value,
        "relatedYear" | "yearName" => p.value,
        "dayPeriod" | "dayperiod" => "dayPeriod",
        "timeZoneName" | "zone" => "timeZoneName",
        "integer" | "fraction" | "group" | "decimal" | "minusSign" | "plusSign" => p.value,
        "percentSign" | "currency" | "unit" | "compact" | "exponent" | "element" => p.value,
        "literal" => "literal",
        _ if p.category == "datetime" => "literal",
        _ => "literal",
    }
}

/// A number's digits as Intl's options round them: `v` is a JSON number, or a string for a
/// BigInt.
fn decimal(a: &Value) -> Result<Decimal, String> {
    let v = a.get("v").ok_or("No number.")?;
    let mut d = match v {
        Value::String(s) => Decimal::try_from_str(s).map_err(|e| format!("{s}: {e:?}"))?,
        _ => {
            let f = v.as_f64().ok_or("Not a number.")?;
            Decimal::try_from_f64(f, FloatPrecision::RoundTrip).map_err(|e| format!("{e:?}"))?
        }
    };
    // A percent's number is the fraction; it's shown a hundred times bigger.
    if text(a, "style") == Some("percent") {
        d.multiply_pow10(2);
    }
    let mode = match text(a, "roundingMode").unwrap_or("halfExpand") {
        "ceil" => SignedRoundingMode::Ceil,
        "floor" => SignedRoundingMode::Floor,
        "expand" => SignedRoundingMode::Unsigned(UnsignedRoundingMode::Expand),
        "trunc" => SignedRoundingMode::Unsigned(UnsignedRoundingMode::Trunc),
        "halfCeil" => SignedRoundingMode::HalfCeil,
        "halfFloor" => SignedRoundingMode::HalfFloor,
        "halfTrunc" => SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfTrunc),
        "halfEven" => SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfEven),
        _ => SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
    };
    if let Some(max) = int(a, "maximumSignificantDigits") {
        let min = int(a, "minimumSignificantDigits").unwrap_or(1);
        let top = magnitude(&d);
        d.round_with_mode(top - max + 1, mode);
        d.absolute.trim_end();
        let top = magnitude(&d);
        d.absolute.pad_end(top - min + 1);
    } else {
        let max = int(a, "maximumFractionDigits").unwrap_or(3);
        let min = int(a, "minimumFractionDigits").unwrap_or(0);
        d.round_with_mode(-max, mode);
        d.absolute.trim_end();
        d.absolute.pad_end(-min);
    }
    d.absolute.trim_start();
    if let Some(n) = int(a, "minimumIntegerDigits") {
        d.absolute.pad_start(n);
    }
    let sign = match text(a, "signDisplay").unwrap_or("auto") {
        "never" => SignDisplay::Never,
        "always" => SignDisplay::Always,
        "exceptZero" => SignDisplay::ExceptZero,
        "negative" => SignDisplay::Negative,
        _ => SignDisplay::Auto,
    };
    d.apply_sign_display(sign);
    Ok(d)
}

/// The place of a number's first digit: 0 for units, 2 for hundreds, -1 for tenths.
fn magnitude(d: &Decimal) -> i16 {
    if d.absolute.is_zero() {
        0
    } else {
        d.absolute.nonzero_magnitude_start()
    }
}

fn grouping(a: &Value) -> icu_decimal::options::GroupingStrategy {
    use icu_decimal::options::GroupingStrategy as G;
    match a.get("useGrouping") {
        Some(Value::Bool(false)) => G::Never,
        Some(Value::String(s)) if s == "min2" => G::Min2,
        Some(Value::String(s)) if s == "always" => G::Always,
        _ => G::Auto,
    }
}

fn number(a: &Value) -> Result<Value, String> {
    use icu_decimal::DecimalFormatter;
    let l = locale(a)?;
    let wrong = |e: icu_provider::DataError| e.to_string();
    let decimals = || DecimalFormatter::try_new((&l).into(), grouping(a).into()).map_err(wrong);
    let mut d = decimal(a)?;
    match text(a, "style").unwrap_or("decimal") {
        "percent" => {
            use icu_experimental::dimension::percent::formatter::PercentFormatter;
            let f = PercentFormatter::try_new_with_decimal_formatter(
                (&l).into(),
                decimals()?,
                Default::default(),
            )
            .map_err(wrong)?;
            Ok(parts(&f.format(&d)))
        }
        "currency" => {
            use icu_experimental::dimension::currency::CurrencyType;
            use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
            let code = text(a, "currency").unwrap_or("USD").to_ascii_lowercase();
            let cur = CurrencyType::try_from_str(&code)
                .map_err(|_| format!("Invalid currency code: {code}"))?;
            let prefs = (&l).into();
            let o = Default::default();
            let f = match text(a, "currencyDisplay").unwrap_or("symbol") {
                "code" => CurrencyFormatter::try_new_code(prefs, cur, o),
                "name" => CurrencyFormatter::try_new_name(prefs, cur),
                "narrowSymbol" => CurrencyFormatter::try_new_symbol_narrow(prefs, cur, o),
                _ => CurrencyFormatter::try_new_symbol(prefs, cur, o),
            }
            .map_err(wrong)?;
            Ok(parts(&f.format_fixed_decimal(&d)))
        }
        _ => match text(a, "notation").unwrap_or("standard") {
            "compact" => {
                use icu_decimal::CompactDecimalFormatter;
                let prefs = (&l).into();
                let o = Default::default();
                let f = if text(a, "compactDisplay") == Some("long") {
                    CompactDecimalFormatter::try_new_long(prefs, o)
                } else {
                    CompactDecimalFormatter::try_new_short(prefs, o)
                }
                .map_err(wrong)?;
                // As Intl does: two digits under 100 of a unit, whole ones above.
                let shown = magnitude(&d) % 3;
                let mut c = decimal(&json!({"v": a["v"], "maximumFractionDigits": 20}))?;
                let unit = magnitude(&c) - shown;
                c.round(unit - if shown == 0 { 1 } else { 0 });
                c.absolute.trim_end();
                d = c;
                Ok(parts(&f.format(&d)))
            }
            "scientific" | "engineering" => {
                let f = decimals()?;
                let raw = decimal(&json!({"v": a["v"], "maximumFractionDigits": 30}))?;
                let mut e = magnitude(&raw);
                if text(a, "notation") == Some("engineering") {
                    e -= e.rem_euclid(3);
                }
                let mut m = raw;
                m.multiply_pow10(-e);
                let mut o = a.clone();
                o["v"] = json!(m.to_string());
                let m = decimal(&o)?;
                let mut out = parts(&f.format(&m));
                let exp = format!("E{e}");
                if let Some(list) = out["parts"].as_array_mut() {
                    list.push(json!(["exponentSeparator", "E"]));
                    list.push(json!(["exponentInteger", e.to_string()]));
                }
                let t = out["text"].as_str().unwrap_or_default().to_string() + &exp;
                out["text"] = json!(t);
                Ok(out)
            }
            _ => Ok(parts(&decimals()?.format(&d))),
        },
    }
}

fn plural(a: &Value) -> Result<Value, String> {
    use icu_plurals::{PluralCategory as C, PluralRules};
    let l = locale(a)?;
    let rules = if text(a, "type") == Some("ordinal") {
        PluralRules::try_new_ordinal((&l).into())
    } else {
        PluralRules::try_new_cardinal((&l).into())
    }
    .map_err(|e| e.to_string())?;
    let d = decimal(a)?;
    Ok(json!(match rules.category_for(&d) {
        C::Zero => "zero",
        C::One => "one",
        C::Two => "two",
        C::Few => "few",
        C::Many => "many",
        _ => "other",
    }))
}

fn compare(a: &Value, collators: &mut Collators) -> Result<Value, String> {
    use icu_collator::options::{AlternateHandling, CaseLevel, CollatorOptions, Strength};
    let key = format!("{}|{}", a["locale"], a["o"]);
    if !collators.contains_key(&key) {
        let o = &a["o"];
        let mut opts = CollatorOptions::default();
        let (strength, case) = match text(o, "sensitivity").unwrap_or("variant") {
            "base" => (Strength::Primary, false),
            "accent" => (Strength::Secondary, false),
            "case" => (Strength::Primary, true),
            _ => (Strength::Tertiary, false),
        };
        opts.strength = Some(strength);
        if case {
            opts.case_level = Some(CaseLevel::On);
        }
        if o.get("ignorePunctuation").and_then(Value::as_bool) == Some(true) {
            opts.alternate_handling = Some(AlternateHandling::Shifted);
        }
        let l = locale(a)?;
        let c = icu_collator::Collator::try_new((&l).into(), opts).map_err(|e| e.to_string())?;
        if collators.len() > 64 {
            collators.clear();
        }
        collators.insert(key.clone(), c);
    }
    let c = &collators[&key];
    let (x, y) = (text(a, "x").unwrap_or(""), text(a, "y").unwrap_or(""));
    Ok(json!(c.compare(x, y) as i8))
}

fn list(a: &Value) -> Result<Value, String> {
    use icu_list::ListFormatter;
    use icu_list::options::{ListFormatterOptions, ListLength};
    let l = locale(a)?;
    let length = match text(a, "style").unwrap_or("long") {
        "short" => ListLength::Short,
        "narrow" => ListLength::Narrow,
        _ => ListLength::Wide,
    };
    let o = ListFormatterOptions::default().with_length(length);
    let f = match text(a, "type").unwrap_or("conjunction") {
        "disjunction" => ListFormatter::try_new_or((&l).into(), o),
        "unit" => ListFormatter::try_new_unit((&l).into(), o),
        _ => ListFormatter::try_new_and((&l).into(), o),
    }
    .map_err(|e| e.to_string())?;
    let items: Vec<&str> = a["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Ok(parts(&f.format(items.iter())))
}

/// The time zone a question names, or the computer's.
fn time_zone(a: &Value) -> Result<jiff::tz::TimeZone, String> {
    match text(a, "timeZone") {
        None => Ok(jiff::tz::TimeZone::system()),
        Some(name) => {
            if name.eq_ignore_ascii_case("utc") || name.eq_ignore_ascii_case("etc/utc") {
                return Ok(jiff::tz::TimeZone::UTC);
            }
            if let Some(o) = offset(name) {
                return Ok(jiff::tz::TimeZone::fixed(o));
            }
            jiff::tz::TimeZone::get(name)
                .map_err(|_| format!("Invalid time zone specified: {name}"))
        }
    }
}

/// "+05:30" and "-08" as offsets.
fn offset(s: &str) -> Option<jiff::tz::Offset> {
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = s[1..].replace(':', "");
    if !rest.bytes().all(|b| b.is_ascii_digit()) || !(rest.len() == 2 || rest.len() == 4) {
        return None;
    }
    let h: i32 = rest[..2].parse().ok()?;
    let m: i32 = rest
        .get(2..)
        .filter(|m| !m.is_empty())
        .map_or(Some(0), |m| m.parse().ok())?;
    jiff::tz::Offset::from_seconds(sign * (h * 3600 + m * 60)).ok()
}

/// The name of a question's time zone, as resolvedOptions gives it.
fn zone(a: &Value) -> Result<Value, String> {
    let tz = time_zone(a)?;
    Ok(json!(zone_name(&tz, text(a, "timeZone"))))
}

fn zone_name(tz: &jiff::tz::TimeZone, asked: Option<&str>) -> String {
    match tz.iana_name() {
        Some(n) => n.to_string(),
        None if tz == &jiff::tz::TimeZone::UTC => "UTC".into(),
        None => asked.unwrap_or("UTC").to_string(),
    }
}

fn date(a: &Value) -> Result<Value, String> {
    use icu_datetime::DateTimeFormatter;
    use icu_datetime::fieldbag::{DateTimeFieldBag, field};
    use icu_datetime::fieldsets::builder::{DateFields, FieldSetBuilder};
    use icu_datetime::options::{Length, TimePrecision};
    let l = locale(a)?;
    let ms = a["v"].as_f64().ok_or("Invalid time value")?;
    let tz = time_zone(a)?;
    let when = jiff::Timestamp::from_millisecond(ms as i64).map_err(|_| "Invalid time value")?;
    let zoned = when.to_zoned(tz.clone());
    let o = &a["o"];
    let style = |k: &str| match text(o, k) {
        Some("full") => Some(Length::Long),
        Some("long") => Some(Length::Long),
        Some("medium") => Some(Length::Medium),
        Some("short") => Some(Length::Short),
        _ => None,
    };
    let fields = if text(o, "dateStyle").is_some() || text(o, "timeStyle").is_some() {
        let mut b = FieldSetBuilder::default();
        let date = text(o, "dateStyle");
        let time = text(o, "timeStyle");
        b.length = style("dateStyle").or(style("timeStyle"));
        if let Some(d) = date {
            b.date_fields = Some(if d == "full" {
                DateFields::YMDE
            } else {
                DateFields::YMD
            });
        }
        if let Some(t) = time {
            b.time_precision = Some(if t == "short" {
                TimePrecision::Minute
            } else {
                TimePrecision::Second
            });
            if t == "full" || t == "long" {
                b.zone_style = Some(if t == "full" {
                    icu_datetime::fieldsets::builder::ZoneStyle::SpecificLong
                } else {
                    icu_datetime::fieldsets::builder::ZoneStyle::SpecificShort
                });
            }
        }
        b.build_composite().map_err(|e| format!("{e:?}"))?
    } else {
        let mut bag = DateTimeFieldBag::default();
        let two = |k: &str| text(o, k) == Some("2-digit");
        let has = |k: &str| text(o, k).is_some();
        if has("era") {
            bag.era = Some(match text(o, "era") {
                Some("long") => field::Era::Long,
                Some("narrow") => field::Era::Narrow,
                _ => field::Era::Short,
            });
        }
        if has("year") {
            bag.year = Some(if two("year") {
                field::Year::TwoDigit
            } else {
                field::Year::Numeric
            });
        }
        if has("month") {
            bag.month = Some(match text(o, "month") {
                Some("2-digit") => field::Month::TwoDigit,
                Some("long") => field::Month::Long,
                Some("short") => field::Month::Short,
                Some("narrow") => field::Month::Narrow,
                _ => field::Month::Numeric,
            });
        }
        if has("day") {
            bag.day = Some(if two("day") {
                field::Day::TwoDigit
            } else {
                field::Day::Numeric
            });
        }
        if has("weekday") {
            bag.weekday = Some(match text(o, "weekday") {
                Some("long") => field::Weekday::Long,
                Some("narrow") => field::Weekday::Narrow,
                _ => field::Weekday::Short,
            });
        }
        if has("hour") {
            bag.hour = Some(if two("hour") {
                field::Hour::TwoDigit
            } else {
                field::Hour::Numeric
            });
            match o.get("hour12").and_then(Value::as_bool) {
                Some(true) => bag.hour_kind = Some(field::HourKind::Clock12),
                Some(false) => bag.hour_kind = Some(field::HourKind::Clock24),
                None => {}
            }
        }
        if has("minute") {
            bag.minute = Some(if two("minute") {
                field::Minute::TwoDigit
            } else {
                field::Minute::Numeric
            });
        }
        if has("second") {
            bag.second = Some(if two("second") {
                field::Second::TwoDigit
            } else {
                field::Second::Numeric
            });
        }
        match o.get("fractionalSecondDigits").and_then(Value::as_u64) {
            Some(1) => bag.fractional_second_digits = Some(field::FractionalSecondDigits::F1),
            Some(2) => bag.fractional_second_digits = Some(field::FractionalSecondDigits::F2),
            Some(3) => bag.fractional_second_digits = Some(field::FractionalSecondDigits::F3),
            _ => {}
        }
        if has("timeZoneName") {
            bag.time_zone_name = Some(match text(o, "timeZoneName") {
                Some("long") => field::TimeZoneName::LongSpecific,
                Some("shortOffset") => field::TimeZoneName::ShortOffset,
                Some("longOffset") => field::TimeZoneName::LongOffset,
                Some("shortGeneric") => field::TimeZoneName::ShortGeneric,
                Some("longGeneric") => field::TimeZoneName::LongGeneric,
                _ => field::TimeZoneName::ShortSpecific,
            });
        }
        bag.to_composite_field_set()
    };
    let f = DateTimeFormatter::try_new((&l).into(), fields).map_err(|e| e.to_string())?;
    // Read as RFC 9557 text, which carries the zone's name as ICU wants it.
    let stamp = zoned.to_string();
    let stamp = if tz.iana_name().is_some() {
        stamp
    } else {
        // A fixed offset, or UTC: the offset alone.
        let (head, _) = stamp.split_once('[').unwrap_or((&stamp, ""));
        format!("{head}[{}]", zoned.offset())
    };
    let input = icu_time::ZonedDateTime::try_strict_from_str(
        &stamp,
        icu_calendar::Iso,
        icu_time::zone::IanaParser::new(),
    )
    .or_else(|_| {
        // A zone ICU doesn't know, or none: its offset.
        let (head, _) = stamp.split_once('[').unwrap_or((&stamp, ""));
        icu_time::ZonedDateTime::try_strict_from_str(
            &format!("{head}[Etc/Unknown]"),
            icu_calendar::Iso,
            icu_time::zone::IanaParser::new(),
        )
    })
    .map_err(|e| format!("{e:?}"))?;
    let mut out = parts(&f.format(&input));
    out["timeZone"] = json!(zone_name(&tz, text(a, "timeZone")));
    Ok(out)
}

fn relative(a: &Value) -> Result<Value, String> {
    use icu_experimental::relativetime::{
        RelativeTimeFormatter as F, RelativeTimeFormatterOptions, options::Numeric,
    };
    let l = locale(a)?;
    let mut o = RelativeTimeFormatterOptions::default();
    if text(a, "numeric") == Some("auto") {
        o.numeric = Some(Numeric::Auto);
    }
    let p = (&l).into();
    let unit = text(a, "unit").unwrap_or("second").trim_end_matches('s');
    let f = match (text(a, "style").unwrap_or("long"), unit) {
        ("short", "second") => F::try_new_short_second(p, o),
        ("short", "minute") => F::try_new_short_minute(p, o),
        ("short", "hour") => F::try_new_short_hour(p, o),
        ("short", "day") => F::try_new_short_day(p, o),
        ("short", "week") => F::try_new_short_week(p, o),
        ("short", "month") => F::try_new_short_month(p, o),
        ("short", "quarter") => F::try_new_short_quarter(p, o),
        ("short", "year") => F::try_new_short_year(p, o),
        ("narrow", "second") => F::try_new_narrow_second(p, o),
        ("narrow", "minute") => F::try_new_narrow_minute(p, o),
        ("narrow", "hour") => F::try_new_narrow_hour(p, o),
        ("narrow", "day") => F::try_new_narrow_day(p, o),
        ("narrow", "week") => F::try_new_narrow_week(p, o),
        ("narrow", "month") => F::try_new_narrow_month(p, o),
        ("narrow", "quarter") => F::try_new_narrow_quarter(p, o),
        ("narrow", "year") => F::try_new_narrow_year(p, o),
        (_, "second") => F::try_new_long_second(p, o),
        (_, "minute") => F::try_new_long_minute(p, o),
        (_, "hour") => F::try_new_long_hour(p, o),
        (_, "day") => F::try_new_long_day(p, o),
        (_, "week") => F::try_new_long_week(p, o),
        (_, "month") => F::try_new_long_month(p, o),
        (_, "quarter") => F::try_new_long_quarter(p, o),
        (_, "year") => F::try_new_long_year(p, o),
        (_, u) => return Err(format!("Invalid unit argument for format() '{u}'")),
    }
    .map_err(|e| e.to_string())?;
    Ok(parts(&f.format(decimal(a)?)))
}

fn display(a: &Value) -> Result<Value, String> {
    use icu_experimental::displaynames::{
        DisplayNamesOptions, Fallback, Style,
        multi::{
            LanguageDisplayNames, LocaleDisplayNamesFormatter, RegionDisplayNames,
            ScriptDisplayNames,
        },
    };
    let l = locale(a)?;
    let mut o = DisplayNamesOptions::default();
    o.style = Some(match text(a, "style").unwrap_or("long") {
        "short" => Style::Short,
        "narrow" => Style::Narrow,
        _ => Style::Long,
    });
    o.fallback = Fallback::None;
    let code = text(a, "code").unwrap_or("");
    let p = (&l).into();
    let wrong = |e: icu_provider::DataError| e.to_string();
    let bad = || format!("invalid_argument: {code}");
    let name: Option<String> = match text(a, "type").unwrap_or("language") {
        "region" => {
            let r = code.parse().map_err(|_| bad())?;
            RegionDisplayNames::try_new(p, o)
                .map_err(wrong)?
                .of(r)
                .map(String::from)
        }
        "script" => {
            let s = code.parse().map_err(|_| bad())?;
            ScriptDisplayNames::try_new(p, o)
                .map_err(wrong)?
                .of(s)
                .map(String::from)
        }
        "language" => {
            let asked = Locale::try_from_str(code).map_err(|_| bad())?;
            if asked.id.script.is_none() && asked.id.region.is_none() {
                LanguageDisplayNames::try_new(p, o)
                    .map_err(wrong)?
                    .of(asked.id.language)
                    .map(String::from)
            } else {
                let f = LocaleDisplayNamesFormatter::try_new(p, o).map_err(wrong)?;
                Some(f.of(&asked).into_owned())
            }
        }
        _ => None,
    };
    Ok(json!(name))
}

/// `text`'s segments, as [start, end, word-like] in UTF-16 units, as JavaScript counts.
fn segment(a: &Value) -> Result<Value, String> {
    use icu_segmenter::options::{SentenceBreakInvariantOptions, WordBreakInvariantOptions};
    use icu_segmenter::{GraphemeClusterSegmenter, SentenceSegmenter, WordSegmenter};
    let s = text(a, "text").unwrap_or("");
    // A byte's place in UTF-16 units.
    let mut units = vec![0usize; s.len() + 1];
    let mut n = 0;
    for (at, c) in s.char_indices() {
        units[at] = n;
        n += c.len_utf16();
    }
    units[s.len()] = n;
    let mut out = vec![];
    let mut push = |from: usize, to: usize, word: Option<bool>| {
        if from < to {
            out.push(json!([units[from], units[to], word]));
        }
    };
    match text(a, "granularity").unwrap_or("grapheme") {
        "word" => {
            let w =
                WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default());
            let mut it = w.segment_str(s);
            let mut last = 0;
            while let Some(at) = it.next() {
                if at > 0 {
                    push(last, at, Some(it.is_word_like()));
                }
                last = at;
            }
        }
        "sentence" => {
            let w = SentenceSegmenter::new(SentenceBreakInvariantOptions::default());
            let mut last = 0;
            for at in w.segment_str(s) {
                push(last, at, None);
                last = at;
            }
        }
        _ => {
            let w = GraphemeClusterSegmenter::new();
            let mut last = 0;
            for at in w.segment_str(s) {
                push(last, at, None);
                last = at;
            }
        }
    }
    Ok(json!(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(op: &str, a: Value) -> Value {
        ask(op, &a, &mut Collators::new()).unwrap()
    }

    fn shown(op: &str, a: Value) -> String {
        said(op, a)["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn formats_as_browsers_do() {
        let n = |locale: &str, v: Value, more: Value| {
            let mut a = json!({"locale": locale, "v": v});
            a.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            shown("number", a)
        };
        assert_eq!(n("en-US", json!(1234567.891), json!({})), "1,234,567.891");
        assert_eq!(n("de-DE", json!(1234567.891), json!({})), "1.234.567,891");
        assert_eq!(
            n(
                "en-US",
                json!(0.256),
                json!({"style": "percent", "maximumFractionDigits": 0})
            ),
            "26%"
        );
        assert_eq!(
            n(
                "en-US",
                json!(12.5),
                json!({"style": "currency", "currency": "USD", "minimumFractionDigits": 2, "maximumFractionDigits": 2})
            ),
            "$12.50"
        );
        assert_eq!(
            n("en-US", json!(1.0), json!({"minimumFractionDigits": 2})),
            "1.00"
        );
        assert_eq!(
            n(
                "en-US",
                json!(123456),
                json!({"maximumSignificantDigits": 2})
            ),
            "120,000"
        );
        assert_eq!(
            n("en-US", json!(1234), json!({"notation": "compact"})),
            "1.2K"
        );
        assert_eq!(
            said("plural", json!({"locale": "en", "v": 1})),
            json!("one")
        );
        assert_eq!(
            said("plural", json!({"locale": "en", "v": 2, "type": "ordinal"})),
            json!("two")
        );
        assert_eq!(
            shown("list", json!({"locale": "en", "items": ["a", "b", "c"]})),
            "a, b, and c"
        );
        let ms = 1_700_000_000_000.0;
        assert_eq!(
            shown(
                "date",
                json!({"locale": "en-US", "v": ms, "timeZone": "UTC",
                       "o": {"year": "numeric", "month": "long", "day": "numeric"}})
            ),
            "November 14, 2023"
        );
        assert_eq!(
            shown(
                "relative",
                json!({"locale": "en", "v": -1, "unit": "day", "numeric": "auto"})
            ),
            "yesterday"
        );
        assert_eq!(
            said(
                "display",
                json!({"locale": "en", "type": "region", "code": "DE"})
            ),
            json!("Germany")
        );
        assert_eq!(
            said(
                "compare",
                json!({"locale": "de", "o": {}, "x": "ä", "y": "b"})
            ),
            json!(-1)
        );
        assert_eq!(
            said("segment", json!({"granularity": "word", "text": "Hi you"})),
            json!([[0, 2, true], [2, 3, false], [3, 6, true]])
        );
    }
}
