//! Calendar dates without a library: unix seconds plus the local offset to a date and back.

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Monday.
    pub weekday: u32,
}

/// The current time in unix seconds.
pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Day number (days since 1970-01-01) of a local time.
pub fn day_number(t_unix: f64, utc_offset: i64) -> i64 {
    (t_unix.floor() as i64 + utc_offset).div_euclid(86_400)
}

pub fn civil(t_unix: f64, utc_offset: i64) -> Civil {
    let t = t_unix.floor() as i64 + utc_offset;
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Civil {
        year: yoe + era * 400 + (month <= 2) as i64,
        month: month as u32,
        day: (doy - (153 * mp + 2) / 5 + 1) as u32,
        hour: (secs / 3600) as u32,
        minute: (secs % 3600 / 60) as u32,
        second: (secs % 60) as u32,
        weekday: (days + 3).rem_euclid(7) as u32,
    }
}

/// Unix time of a calendar date; the offset is the one of the zone the date is given in.
pub fn unix(year: i64, month: u32, day: u32, seconds_of_day: f64, utc_offset: i64) -> f64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    ((era * 146_097 + doe - 719_468) * 86_400 - utc_offset) as f64 + seconds_of_day
}

/// "2026-12-23T08:23:42.576Z" (event log, battery report) to unix seconds.
pub fn parse_utc(text: &str) -> Option<f64> {
    let digits = |from: usize, to: usize| text.get(from..to).and_then(|s| s.parse::<f64>().ok());
    let (year, month, day) = (digits(0, 4)?, digits(5, 7)?, digits(8, 10)?);
    let time = digits(11, 13).unwrap_or(0.0) * 3600.0 + digits(14, 16).unwrap_or(0.0) * 60.0 + digits(17, 19).unwrap_or(0.0);
    let fraction = text.get(19..).filter(|t| t.starts_with('.')).map(|t| t.chars().skip(1).take_while(char::is_ascii_digit).collect::<String>());
    let fraction = fraction.and_then(|f| format!("0.{f}").parse::<f64>().ok()).unwrap_or(0.0);
    ((1.0..=12.0).contains(&month) && (1.0..=31.0).contains(&day)).then(|| unix(year as i64, month as u32, day as u32, time + fraction, 0))
}

/// "2026-12-23 14:05"
pub fn date_time(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", c.year, c.month, c.day, c.hour, c.minute)
}

/// "2026-12-23"
pub fn date(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{:04}-{:02}-{:02}", c.year, c.month, c.day)
}

/// "23 Dec"
pub fn day(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{} {}", c.day, MONTHS[(c.month as usize).clamp(1, 12) - 1])
}

/// "Dec 2026"
pub fn month(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{} {}", MONTHS[(c.month as usize).clamp(1, 12) - 1], c.year)
}

/// "Wed"
pub fn weekday(t: f64, utc_offset: i64) -> &'static str {
    WEEKDAYS[civil(t, utc_offset).weekday as usize % 7]
}

/// "14:05"
pub fn time(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{:02}:{:02}", c.hour, c.minute)
}

/// "today 14:05", "yesterday 09:12", "Mon 22:40", "23 Dec 14:05", "23 Dec 2025"
pub fn friendly(t: f64, now: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    let clock = format!("{:02}:{:02}", c.hour, c.minute);
    match day_number(now, utc_offset) - day_number(t, utc_offset) {
        0 => format!("today {clock}"),
        1 => format!("yesterday {clock}"),
        -1 => format!("tomorrow {clock}"),
        2..=6 | -6..=-2 => format!("{} {clock}", WEEKDAYS[c.weekday as usize % 7]),
        days if days.abs() < 300 => format!("{} {clock}", day(t, utc_offset)),
        _ => format!("{} {}", day(t, utc_offset), c.year),
    }
}

/// "20261223-140500" for file names.
pub fn stamp(t: f64, utc_offset: i64) -> String {
    let c = civil(t, utc_offset);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", c.year, c.month, c.day, c.hour, c.minute, c.second)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago"
pub fn ago(t: f64, now: f64) -> String {
    let s = (now - t).max(0.0);
    match s {
        s if s < 45.0 => "just now".to_owned(),
        s if s < 3600.0 => format!("{:.0} min ago", (s / 60.0).max(1.0)),
        s if s < 48.0 * 3600.0 => format!("{:.0} h ago", s / 3600.0),
        s => format!("{:.0} days ago", s / 86_400.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_both_ways() {
        // 2026-12-23 08:23:42 UTC, a Wednesday
        let t = unix(2026, 12, 23, 8.0 * 3600.0 + 23.0 * 60.0 + 42.0, 0);
        assert_eq!(t, 1_798_014_222.0);
        let c = civil(t, 5 * 3600);
        assert_eq!((c.year, c.month, c.day, c.hour, c.minute, c.second, c.weekday), (2026, 12, 23, 13, 23, 42, 2));
        assert_eq!(date_time(t, 5 * 3600), "2026-12-23 13:23");
        assert_eq!(stamp(t, 0), "20261223-082342");
        for days in [0i64, 58, 59, 60, 365, 11_016, 20_000] {
            let at = days as f64 * 86_400.0;
            let c = civil(at, 0);
            assert_eq!(unix(c.year, c.month, c.day, 0.0, 0), at);
        }
    }

    #[test]
    fn words() {
        let now = unix(2026, 12, 23, 13.0 * 3600.0, 0);
        assert_eq!(friendly(now - 600.0, now, 0), "today 12:50");
        assert_eq!(friendly(now - 14.0 * 3600.0, now, 0), "yesterday 23:00");
        assert_eq!(friendly(now - 3.0 * 86_400.0, now, 0), "Sun 13:00");
        assert_eq!(friendly(now - 40.0 * 86_400.0, now, 0), "13 Nov 13:00");
        assert_eq!(ago(now - 300.0, now), "5 min ago");
    }

    #[test]
    fn event_log_time() {
        assert_eq!(parse_utc("2026-12-23T08:23:42.500Z"), Some(1_798_014_222.5));
        assert_eq!(parse_utc("2026-12-23"), Some(unix(2026, 12, 23, 0.0, 0)));
        assert_eq!(parse_utc("not a date"), None);
    }
}
