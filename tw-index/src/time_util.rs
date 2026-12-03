use std::time::{SystemTime, UNIX_EPOCH};

/// Taipei wall clock (UTC+8, no DST).
#[derive(Debug, Clone, Copy)]
pub struct TpeTime {
    /// 0 = Monday .. 6 = Sunday
    pub weekday: u32,
    /// Minutes since local midnight
    pub minute_of_day: u32,
    pub second: u32,
}

impl TpeTime {
    pub fn now() -> Self {
        let utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        Self::from_unix(utc)
    }

    pub fn from_unix(utc: i64) -> Self {
        let local = utc + 8 * 3600;
        let days = local.div_euclid(86400);
        let sod = local.rem_euclid(86400) as u32;
        // 1970-01-01 was a Thursday (weekday 3 with Monday = 0)
        let weekday = (days + 3).rem_euclid(7) as u32;
        Self {
            weekday,
            minute_of_day: sod / 60,
            second: sod % 60,
        }
    }

    pub fn hhmmss(&self) -> String {
        format!(
            "{:02}:{:02}:{:02}",
            self.minute_of_day / 60,
            self.minute_of_day % 60,
            self.second
        )
    }

    fn is_workday(&self) -> bool {
        self.weekday < 5
    }

    /// Stock market + TX day session window (pre-open 08:30 through final prints before 14:00).
    pub fn in_day_session(&self) -> bool {
        self.is_workday() && (8 * 60 + 30..14 * 60).contains(&self.minute_of_day)
    }

    /// TX night session that starts on a workday evening: 15:00 – 05:00 next morning.
    pub fn in_night_session(&self) -> bool {
        let evening = self.is_workday() && self.minute_of_day >= 15 * 60;
        // Tue..Sat early morning continues the previous workday's night session
        let early = (1..=5).contains(&self.weekday) && self.minute_of_day < 5 * 60;
        evening || early
    }
}

/// yyyymmdd minus `n` days.
pub fn days_before(date: u32, n: i64) -> u32 {
    let (y, m, d) = ((date / 10000) as i64, date / 100 % 100, date % 100);
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) - n);
    (y as u32) * 10000 + m * 100 + d
}

/// Howard Hinnant's civil date -> days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Howard Hinnant's days -> civil date algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-04 00:29 Taipei = 2026-12-03 16:29 UTC (Friday early morning)
    const FRI_0029: i64 = 1796315340;

    #[test]
    fn taipei_conversion() {
        let t = TpeTime::from_unix(FRI_0029);
        assert_eq!(t.weekday, 4);
        assert_eq!(t.minute_of_day, 29);
    }

    #[test]
    fn date_arithmetic() {
        assert_eq!(days_before(20261203, 14), 20261119);
        assert_eq!(days_before(20270105, 7), 20261229);
        assert_eq!(days_before(20240301, 1), 20240229);
    }

    #[test]
    fn sessions() {
        // Fri 00:29 is still Thursday's night session
        let t = TpeTime::from_unix(FRI_0029);
        assert!(t.in_night_session());
        assert!(!t.in_day_session());

        // Fri 10:00
        let t = TpeTime::from_unix(FRI_0029 + (9 * 60 + 31) * 60);
        assert!(t.in_day_session());
        assert!(!t.in_night_session());

        // Sat 03:00 continues Friday night; Sat 10:00 and Mon 03:00 are idle
        let sat_0300 = FRI_0029 + 86400 + (2 * 60 + 31) * 60;
        assert!(TpeTime::from_unix(sat_0300).in_night_session());
        assert!(!TpeTime::from_unix(sat_0300 + 7 * 3600).in_day_session());
        let mon_0300 = sat_0300 + 2 * 86400;
        assert!(!TpeTime::from_unix(mon_0300).in_night_session());
    }
}
