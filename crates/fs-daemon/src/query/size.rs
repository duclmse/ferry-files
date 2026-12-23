use super::ast::RangeExpr;
use crate::error::{AppError, Result};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

pub fn parse_size_value(s: &str) -> Result<RangeExpr<u64>> {
    let s = s.trim();
    match s.to_ascii_lowercase().as_str() {
        "empty" => return Ok(RangeExpr::Eq(0)),
        "tiny" => return Ok(RangeExpr::Between(1, 100 * KB)),
        "small" => return Ok(RangeExpr::Between(100 * KB + 1, MB)),
        "medium" => return Ok(RangeExpr::Between(MB + 1, 100 * MB)),
        "large" => return Ok(RangeExpr::Between(100 * MB + 1, GB)),
        "huge" => return Ok(RangeExpr::Between(GB + 1, 10 * GB)),
        "gigantic" => return Ok(RangeExpr::Gte(10 * GB + 1)),
        _ => {}
    }
    // Range: 1mb..10mb or 1mb-10mb
    if let Some((lo, hi)) = s.split_once("..").or_else(|| s.split_once('-')) {
        return Ok(RangeExpr::Between(parse_bytes(lo)?, parse_bytes(hi)?));
    }
    // Comparison prefixes
    if let Some(rest) = s.strip_prefix("<=") {
        return Ok(RangeExpr::Lte(parse_bytes(rest)?));
    }
    if let Some(rest) = s.strip_prefix(">=") {
        return Ok(RangeExpr::Gte(parse_bytes(rest)?));
    }
    if let Some(rest) = s.strip_prefix('<') {
        return Ok(RangeExpr::Lt(parse_bytes(rest)?));
    }
    if let Some(rest) = s.strip_prefix('>') {
        return Ok(RangeExpr::Gt(parse_bytes(rest)?));
    }
    if let Some(rest) = s.strip_prefix('=') {
        return Ok(RangeExpr::Eq(parse_bytes(rest)?));
    }
    Ok(RangeExpr::Eq(parse_bytes(s)?))
}

fn parse_bytes(s: &str) -> Result<u64> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let (num_str, mult) = if lower.ends_with("kb") {
        (&s[..s.len() - 2], 1024u64)
    } else if lower.ends_with("mb") {
        (&s[..s.len() - 2], 1024 * 1024)
    } else if lower.ends_with("gb") {
        (&s[..s.len() - 2], 1024 * 1024 * 1024)
    } else if lower.ends_with("tb") {
        (&s[..s.len() - 2], 1024u64.pow(4))
    } else if lower.ends_with('k') {
        (&s[..s.len() - 1], 1024)
    } else if lower.ends_with('m') {
        (&s[..s.len() - 1], 1024 * 1024)
    } else if lower.ends_with('g') {
        (&s[..s.len() - 1], 1024 * 1024 * 1024)
    } else if lower.ends_with('t') {
        (&s[..s.len() - 1], 1024u64.pow(4))
    } else {
        (s, 1)
    };
    let invalid = || AppError::Query(format!("invalid size value: '{s}'"));
    let n: f64 = num_str.trim().parse().map_err(|_| invalid())?;
    // `-1`, `nan` and `inf` parse as f64 but are not sizes.
    if !n.is_finite() || n < 0.0 {
        return Err(invalid());
    }
    Ok((n * mult as f64) as u64)
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_sizes_follow_one_another() {
        let mut next = 1;
        for (name, most) in [
            ("tiny", 100 * KB),
            ("small", MB),
            ("medium", 100 * MB),
            ("large", GB),
            ("huge", 10 * GB),
        ] {
            let r = parse_size_value(name).unwrap();
            assert!(
                matches!(r, RangeExpr::Between(lo, hi) if lo == next && hi == most),
                "{name}: {r:?}"
            );
            next = most + 1;
        }
        let r = parse_size_value("gigantic").unwrap();
        assert!(matches!(r, RangeExpr::Gte(v) if v == next));
        assert!(matches!(
            parse_size_value("empty").unwrap(),
            RangeExpr::Eq(0)
        ));
    }

    #[test]
    fn gt_mb() {
        let r = parse_size_value(">1mb").unwrap();
        assert!(matches!(r, RangeExpr::Gt(v) if v == 1024*1024));
    }

    #[test]
    fn range_mb() {
        let r = parse_size_value("2mb..10mb").unwrap();
        assert!(matches!(r, RangeExpr::Between(lo, hi)
            if lo == 2*1024*1024 && hi == 10*1024*1024));
    }
}
