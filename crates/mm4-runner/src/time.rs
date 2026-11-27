//! Time stamps as the TimeStamp command stores them: `MM/dd/yyyy HH:mm:ss`.
//!
//! The clock's time is used as is (no time zone conversion), so stamps a run
//! writes and the Wait steps that read them always agree.

/// Format seconds since the Unix epoch.
pub fn format_timestamp(epoch_seconds: f64) -> String {
    let secs = epoch_seconds.floor();
    // Far outside any real run time: clamp instead of overflowing.
    #[allow(clippy::cast_possible_truncation)]
    let secs = secs.clamp(0.0, 253_402_300_799.0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{m:02}/{d:02}/{y:04} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// What the TimeStamp command stores, as MM4 does (check 06, 27 Nov 2026):
/// `TimeStamp;11/27/2026 16:43:49.924`.
pub fn timestamp_value(epoch_seconds: f64) -> String {
    let whole = epoch_seconds.floor();
    // Milliseconds, 0..=999.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ms = (((epoch_seconds - whole) * 1000.0).floor() as u32).min(999);
    format!("TimeStamp;{}.{ms:03}", format_timestamp(whole))
}

/// Parse a stamp written by [`format_timestamp`] or [`timestamp_value`]
/// (the `TimeStamp;` prefix and fractions of a second are allowed).
pub fn parse_timestamp(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_prefix("TimeStamp;").unwrap_or(text);
    let (date, clock) = text.split_once(' ')?;
    let mut d = date.split('/');
    let (m, day, y): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    if !(1970..=9999).contains(&y) {
        return None;
    }
    let mut c = clock.split(':');
    let (h, min): (i64, i64) = (c.next()?.parse().ok()?, c.next()?.parse().ok()?);
    let s: f64 = c.next()?.parse().ok()?;
    if c.next().is_some()
        || !(0..24).contains(&h)
        || !(0..60).contains(&min)
        || !(0.0..60.0).contains(&s)
    {
        return None;
    }
    let days = days_from_civil(y, m, day);
    // Within the checked ranges these fit exactly in f64.
    #[allow(clippy::cast_precision_loss)]
    Some((days * 86_400 + h * 3600 + min * 60) as f64 + s)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        // 2026-10-19 12:45:47 UTC
        let t = 1_792_413_947.0;
        let s = format_timestamp(t);
        assert_eq!(s, "10/19/2026 12:45:47");
        assert_eq!(parse_timestamp(&s), Some(t));
        assert_eq!(format_timestamp(0.0), "01/01/1970 00:00:00");
        assert_eq!(
            parse_timestamp("02/29/2024 23:59:59.5"),
            Some(1_709_251_199.5)
        );
    }

    #[test]
    fn stores_stamps_as_mm4_does() {
        let v = timestamp_value(1_795_797_829.924);
        assert_eq!(v, "TimeStamp;11/27/2026 16:43:49.924");
        let back = parse_timestamp(&v).unwrap_or(0.0);
        assert!((back - 1_795_797_829.924).abs() < 1e-6);
    }

    #[test]
    fn rejects_bad_stamps() {
        for bad in [
            "",
            "10/19/2026",
            "13/01/2026 00:00:00",
            "10/19/2026 24:00:00",
            "a/b/c d:e:f",
        ] {
            assert_eq!(parse_timestamp(bad), None, "{bad}");
        }
    }
}
