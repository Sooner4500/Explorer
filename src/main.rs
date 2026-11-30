use std::time::{SystemTime, UNIX_EPOCH};

/// Converts a Unix timestamp (seconds since 1970-01-01 00:00:00 UTC)
/// into an ISO-8601-like UTC string: `YYYY-MM-DD HH:MM:SS UTC`.
fn format_utc_datetime(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);

    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn current_utc_datetime() -> String {
    let unix_secs = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(err) => -(err.duration().as_secs() as i64),
    };
    format_utc_datetime(unix_secs)
}

fn main() {
    println!("Hello, world! Current time: {}", current_utc_datetime());
}

#[cfg(test)]
mod tests {
    use super::format_utc_datetime;

    #[test]
    fn formats_unix_epoch() {
        assert_eq!(format_utc_datetime(0), "1970-01-01 00:00:00 UTC");
    }

    #[test]
    fn formats_leap_day() {
        assert_eq!(
            format_utc_datetime(1_709_210_096),
            "2024-02-29 12:34:56 UTC"
        );
    }

    #[test]
    fn formats_century_leap_day() {
        assert_eq!(format_utc_datetime(951_868_799), "2000-02-29 23:59:59 UTC");
    }
}
