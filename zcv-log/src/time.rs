//! 基于标准库系统时钟的 UTC 时间格式化，避免仅为日志时间戳引入外部日期库。
use std::time::{SystemTime, UNIX_EPOCH};

struct UtcDateTime {
    year: i32,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    nanos: u32,
}

impl UtcDateTime {
    fn now() -> Self {
        let duration = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self::from_unix_secs_nanos(duration.as_secs(), duration.subsec_nanos())
    }

    fn from_unix_secs_nanos(total_secs: u64, nanos: u32) -> Self {
        let days = (total_secs / 86_400) as i64;
        let secs_of_day = (total_secs % 86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (secs_of_day / 3_600) as u8,
            minute: ((secs_of_day % 3_600) / 60) as u8,
            second: (secs_of_day % 60) as u8,
            nanos,
        }
    }

    fn format_rfc3339(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.nanos
        )
    }

    fn format_session_stamp(&self) -> (String, u32) {
        (
            format!(
                "{:04}{:02}{:02}T{:02}{:02}{:02}",
                self.year, self.month, self.day, self.hour, self.minute, self.second
            ),
            self.nanos,
        )
    }
}

/// 将自 1970-01-01 起的 UTC 天数转换为公历 `(year, month, day)`（Howard Hinnant 算法）。
fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (y + i64::from(month <= 2)) as i32;
    (year, month, day)
}

pub(crate) fn utc_now_rfc3339() -> String {
    UtcDateTime::now().format_rfc3339()
}

pub(crate) fn utc_now_session_stamp() -> (String, u32) {
    UtcDateTime::now().format_session_stamp()
}

#[cfg(test)]
mod tests {
    use super::UtcDateTime;

    #[test]
    fn formats_epoch_and_leap_dates() {
        assert_eq!(
            UtcDateTime::from_unix_secs_nanos(0, 0).format_rfc3339(),
            "1970-01-01T00:00:00.000000000Z"
        );
        // 2000-02-29T23:59:59.123456789Z
        assert_eq!(
            UtcDateTime::from_unix_secs_nanos(951_868_799, 123_456_789).format_rfc3339(),
            "2000-02-29T23:59:59.123456789Z"
        );
        // 2024-02-29T12:34:56Z
        let (stamp, nanos) =
            UtcDateTime::from_unix_secs_nanos(1_709_210_096, 42).format_session_stamp();
        assert_eq!(stamp, "20240229T123456");
        assert_eq!(nanos, 42);
    }
}
