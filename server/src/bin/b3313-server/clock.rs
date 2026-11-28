//! The date and time each line of the log is marked with, on this machine's clock and in its
//! time zone, as the panel's log is.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, as `2026-11-28 14:03:22`; in UTC, marked so, where the local time cannot be had.
pub fn now() -> String {
    local().unwrap_or_else(utc)
}

#[cfg(unix)]
fn local() -> Option<String> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    // Of the type localtime_r takes, unnamed: the libc crate deprecates musl's `time_t` name, as
    // musl's type changed size once.
    let seconds = seconds.try_into().ok()?;
    let mut fields = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: `seconds` is read and `fields` written, both live for the call; localtime_r is
    // the form any thread may call.
    let filled = unsafe { libc::localtime_r(&raw const seconds, fields.as_mut_ptr()) };
    if filled.is_null() {
        return None;
    }
    // SAFETY: localtime_r succeeded, so it wrote every field of `fields`.
    let fields = unsafe { fields.assume_init() };
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        fields.tm_year + 1900,
        fields.tm_mon + 1,
        fields.tm_mday,
        fields.tm_hour,
        fields.tm_min,
        fields.tm_sec
    ))
}

#[cfg(windows)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "one signature on every platform; only Windows' clock never fails"
)]
fn local() -> Option<String> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    let mut time = SYSTEMTIME::default();
    // SAFETY: GetLocalTime only writes the structure it is given, which lives for the call.
    unsafe { GetLocalTime(&raw mut time) };
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    ))
}

#[cfg(not(any(unix, windows)))]
fn local() -> Option<String> {
    None
}

/// Now in UTC, from the days since 1970 (Howard Hinnant's `civil_from_days`).
fn utc() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, of_day) = (seconds / 86_400, seconds % 86_400);
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let of_era = shifted % 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_time_reads_as_a_date_and_a_time() {
        for written in [super::now(), super::utc()] {
            let (date, time) = written.split_once(' ').unwrap_or_default();
            assert_eq!(date.len(), 10, "{written}");
            assert_eq!(date.matches('-').count(), 2, "{written}");
            assert!(time.starts_with(|c: char| c.is_ascii_digit()), "{written}");
            assert_eq!(
                time.get(..8).map(|t| t.matches(':').count()),
                Some(2),
                "{written}"
            );
        }
        assert!(super::utc().get(..2) == Some("20"), "this century");
    }
}
