//! What the panel asks the system about the user's settings and the PC: the time of day, how
//! they like times written, whether they turned on a contrast theme or turned animations off,
//! memory, and which system it is. Windows is asked through its API; on Linux the C library
//! gives the time and the region's clock, `/proc` the memory, GNOME's settings the contrast and
//! the clock, GNOME's or KDE's the animations, with plain defaults where none says.

use std::time::Duration;

/// How the user's folder is shown where it is hidden, as streamer mode and crash reports do:
/// as the system's own shorthand for it.
#[cfg(windows)]
pub const HOME_SHOWN_AS: &str = "%USERPROFILE%";
#[cfg(not(windows))]
pub const HOME_SHOWN_AS: &str = "~";

/// The user's folder, which streamer mode and crash reports hide.
#[must_use]
pub fn home_folder() -> Option<String> {
    #[cfg(windows)]
    let variable = "USERPROFILE";
    #[cfg(not(windows))]
    let variable = "HOME";
    std::env::var(variable).ok().filter(|home| !home.is_empty())
}

/// Seconds in a day.
const DAY: u64 = 24 * 60 * 60;

/// The local time of day, as time since midnight.
#[must_use]
pub fn local_time_of_day() -> Duration {
    #[cfg(windows)]
    {
        windows_time_of_day()
    }
    #[cfg(not(windows))]
    {
        // One reading of the clock for the seconds and their fraction, which two readings could
        // put a second apart.
        let since_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let now = local_at(since_epoch.as_secs());
        Duration::from_secs(
            u64::from(now.hour) * 3600 + u64::from(now.minute) * 60 + u64::from(now.second),
        ) + Duration::from_nanos(u64::from(since_epoch.subsec_nanos()))
    }
}

#[cfg(windows)]
fn windows_time_of_day() -> Duration {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only fills in the SYSTEMTIME it returns; it has no preconditions.
    let now = unsafe { GetLocalTime() };
    Duration::from_secs(
        u64::from(now.wHour) * 3600 + u64::from(now.wMinute) * 60 + u64::from(now.wSecond),
    ) + Duration::from_millis(u64::from(now.wMilliseconds))
}

/// Whether the user's region writes times with a 24-hour clock, as the panel's default.
#[must_use]
pub fn prefers_24_hour() -> bool {
    #[cfg(windows)]
    {
        windows_prefers_24_hour().unwrap_or(false)
    }
    #[cfg(target_os = "linux")]
    {
        linux::prefers_24_hour().unwrap_or(true)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        true
    }
}

/// Reads the user's time format, such as "h:mm:ss tt" or "HH:mm:ss": a capital H is the
/// 24-hour clock.
#[cfg(windows)]
fn windows_prefers_24_hour() -> Option<bool> {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_STIMEFORMAT};
    use windows::core::PCWSTR;
    let mut format = [0_u16; 80];
    // SAFETY: a null locale name means the user's own; the buffer is a valid, writable slice,
    // whose length the wrapper passes, so Windows writes within it.
    let written = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_STIMEFORMAT, Some(&mut format)) };
    let length = usize::try_from(written).ok()?.checked_sub(1)?;
    let text = String::from_utf16_lossy(format.get(..length)?);
    Some(text.contains('H'))
}

/// Whether a contrast theme is on, Windows' or the desktop's, which the panel then follows.
#[must_use]
pub fn high_contrast_on() -> bool {
    #[cfg(windows)]
    {
        windows_high_contrast_on()
    }
    #[cfg(target_os = "linux")]
    {
        linux::high_contrast_on()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

#[cfg(windows)]
fn windows_high_contrast_on() -> bool {
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let Ok(size) = u32::try_from(size_of::<HIGHCONTRASTW>()) else {
        return false;
    };
    let mut contrast = HIGHCONTRASTW {
        cbSize: size,
        ..HIGHCONTRASTW::default()
    };
    // SAFETY: SPI_GETHIGHCONTRAST writes a HIGHCONTRASTW, whose size `cbSize` gives, to the
    // pointer passed; `contrast` is one and outlives the call. It changes no setting.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// Whether the system's animations are on: Windows' "Animation effects" (Settings,
/// Accessibility, Visual effects), or the desktop's. The panel's own motion follows it: off,
/// everything changes at once.
#[must_use]
pub fn animations_on() -> bool {
    #[cfg(windows)]
    {
        windows_animations_on()
    }
    #[cfg(target_os = "linux")]
    {
        linux::animations_on()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        true
    }
}

/// Asks the system now what `animations_on`, `high_contrast_on` and `prefers_24_hour` would
/// later, where asking takes a while, so the panel's thread does not wait on it as it opens.
pub fn look_ahead() {
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        linux::high_contrast_on();
        linux::prefers_24_hour();
        linux::animations_on();
    });
}

#[cfg(windows)]
fn windows_animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    use windows::core::BOOL;
    let mut on = BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer passed; `on` is one and
    // outlives the call. It changes no setting.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    // Animate if the setting cannot be read, as Windows does by default.
    read.is_err() || on.as_bool()
}

/// A date and time of day, to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// The local date and time; UTC where the system will not say.
#[must_use]
pub fn local_now() -> LocalTime {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime only fills in the SYSTEMTIME it returns; it has no preconditions.
        let now = unsafe { GetLocalTime() };
        LocalTime {
            year: now.wYear,
            month: now.wMonth,
            day: now.wDay,
            hour: now.wHour,
            minute: now.wMinute,
            second: now.wSecond,
        }
    }
    #[cfg(not(windows))]
    {
        let since_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        local_at(since_epoch.as_secs())
    }
}

/// The local date and time `seconds` after 1970 began, or UTC's where the system gives none.
#[cfg(not(windows))]
fn local_at(seconds: u64) -> LocalTime {
    #[cfg(target_os = "linux")]
    if let Some(local) = linux::local(seconds) {
        return local;
    }
    utc_from_unix(seconds)
}

/// The UTC date and time `seconds` after 1970 began, by Howard Hinnant's days-to-civil method.
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "Windows gives the local time itself")
)]
fn utc_from_unix(seconds: u64) -> LocalTime {
    let (days, rest) = (seconds / DAY, seconds % DAY);
    // Days since 1 March of year 0, in 400-year eras, so leap days fall at each year's end.
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted / 146_097, shifted % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    let part = |value: u64| u16::try_from(value).unwrap_or(u16::MAX);
    LocalTime {
        year: part(year),
        month: part(month),
        day: part(day_of_year - (153 * month_from_march + 2) / 5 + 1),
        hour: part(rest / 3600),
        minute: part(rest / 60 % 60),
        second: part(rest % 60),
    }
}

/// Memory, in bytes: what the panel uses, and what the PC has free and in all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    pub panel: u64,
    pub available: u64,
    pub total: u64,
}

/// The panel's and the PC's memory, where the system tells it.
#[must_use]
pub fn memory() -> Option<Memory> {
    #[cfg(windows)]
    {
        windows_memory()
    }
    #[cfg(target_os = "linux")]
    {
        linux::memory()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(windows)]
fn windows_memory() -> Option<Memory> {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?,
        ..PROCESS_MEMORY_COUNTERS::default()
    };
    // SAFETY: GetCurrentProcess returns this process's pseudo-handle; it has no preconditions.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: `process` is valid for the process's life; `counters` is a writable
    // PROCESS_MEMORY_COUNTERS of the size given in `cb`, and outlives the call.
    let read = unsafe { K32GetProcessMemoryInfo(process, &raw mut counters, counters.cb) };
    if !read.as_bool() {
        return None;
    }
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?,
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: `status` is a writable MEMORYSTATUSEX whose `dwLength` gives its size, as the call
    // requires, and outlives it.
    unsafe { GlobalMemoryStatusEx(&raw mut status) }.ok()?;
    Some(Memory {
        panel: u64::try_from(counters.WorkingSetSize).ok()?,
        available: status.ullAvailPhys,
        total: status.ullTotalPhys,
    })
}

/// The system and its version, for a crash report: as `Windows 11 24H2, build 26100.4351`, or
/// `Ubuntu 24.04 LTS, Linux 6.8.0, on Wayland`.
#[must_use]
pub fn system_version() -> Option<String> {
    #[cfg(windows)]
    {
        // Read from the registry: the version functions report Windows 8 to a program whose
        // manifest does not name later versions, as GPUI's does not.
        let build: u32 = windows_current_version("CurrentBuildNumber")?
            .trim()
            .parse()
            .ok()?;
        let revision = windows_current_version("UBR").and_then(|text| text.parse().ok());
        let release = windows_current_version("DisplayVersion");
        Some(describe_windows(build, revision, release.as_deref()))
    }
    #[cfg(target_os = "linux")]
    {
        linux::version()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// `Windows 11 24H2, build 26100.4351`. Windows 11 still calls itself Windows 10 in places;
/// its builds start at 22000.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "only Windows has these to describe")
)]
fn describe_windows(build: u32, revision: Option<u32>, release: Option<&str>) -> String {
    let name = if build >= 22_000 {
        "Windows 11"
    } else {
        "Windows 10"
    };
    let release = release.map_or_else(String::new, |release| format!(" {release}"));
    let revision = revision.map_or_else(String::new, |revision| format!(".{revision}"));
    format!("{name}{release}, build {build}{revision}")
}

/// A value under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`, as text: a string, or a
/// number in decimal.
#[cfg(windows)]
fn windows_current_version(name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::core::{HSTRING, w};
    let name = HSTRING::from(name);
    let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let mut text = [0_u16; 64];
    let mut size = u32::try_from(size_of_val(&text)).ok()?;
    // SAFETY: the key and value names are valid wide strings; `text` is writable for the `size`
    // bytes given, which the call updates to what it wrote, and both outlive the call.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some((&raw mut text).cast()),
            Some(&raw mut size),
        )
    };
    if read.is_ok() {
        let length = text
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(text.len());
        return Some(String::from_utf16_lossy(text.get(..length)?));
    }
    let mut number = 0_u32;
    let mut size = u32::try_from(size_of::<u32>()).ok()?;
    // SAFETY: as above, with `number` the writable space of `size` bytes.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            &name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut number).cast()),
            Some(&raw mut size),
        )
    };
    read.is_ok().then(|| number.to_string())
}

/// What Linux and its desktop say. GNOME keeps its settings in dconf, which `gsettings` reads;
/// KDE in `kdeglobals`, a plain file.
#[cfg(target_os = "linux")]
mod linux {
    use super::{LocalTime, Memory};
    use std::mem::MaybeUninit;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    /// A GNOME setting, as `gsettings` prints it (a string in single quotes), if GNOME's
    /// settings are there and have it.
    fn gnome_setting(schema: &str, key: &str) -> Option<String> {
        let output = Command::new("gsettings")
            .args(["get", schema, key])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// A KDE setting from `kdeglobals`, under `[group]`, if it is there.
    fn kde_setting(group: &str, key: &str) -> Option<String> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|folder| !folder.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config"))
            })?;
        let text = std::fs::read_to_string(config.join("kdeglobals")).ok()?;
        setting_in(&text, group, key)
    }

    /// The value of `key` under `[group]` in an INI file's `text`.
    pub(super) fn setting_in(text: &str, group: &str, key: &str) -> Option<String> {
        let heading = format!("[{group}]");
        let mut in_group = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_group = line == heading;
            } else if in_group
                && let Some((name, value)) = line.split_once('=')
                && name.trim() == key
            {
                return Some(value.trim().to_owned());
            }
        }
        None
    }

    /// How long after asking `gsettings` for high contrast it is asked again, however often
    /// the panel asks, which it does all the while it is open: each asking starts a program,
    /// for a setting that changes perhaps once in a session, so a change may take this long
    /// to show.
    const ASK_AGAIN_AFTER: Duration = Duration::from_secs(15);

    /// Whether GNOME's high contrast is on, or the GTK theme is a contrast theme. Asking
    /// starts a program, which the panel's thread must not wait on each time the desktop's
    /// appearance changes: the first answer is waited for, as the panel's colors start from
    /// it, and `look_ahead` asks for it as the panel opens; later, each asking gives the last
    /// answer and asks again on a thread of its own, for the next.
    pub fn high_contrast_on() -> bool {
        static LATEST: OnceLock<AtomicBool> = OnceLock::new();
        static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
        let Some(latest) = LATEST.get() else {
            let first = LATEST.get_or_init(|| AtomicBool::new(read_high_contrast()));
            return first.load(Ordering::Relaxed);
        };
        let due = {
            let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
            let due = asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN_AFTER);
            if due {
                *asked = Some(Instant::now());
            }
            due
        };
        if due {
            let _ = std::thread::Builder::new()
                .name("high contrast".to_owned())
                .spawn(move || latest.store(read_high_contrast(), Ordering::Relaxed));
        }
        latest.load(Ordering::Relaxed)
    }

    fn read_high_contrast() -> bool {
        let theme = std::env::var("GTK_THEME").unwrap_or_default();
        theme.to_ascii_lowercase().contains("highcontrast")
            || gnome_setting("org.gnome.desktop.a11y.interface", "high-contrast").as_deref()
                == Some("true")
    }

    /// Whether the desktop animates: GNOME's "Animations" switch, or KDE's animation speed,
    /// which is 0 for none. Read once, as the panel asks before each animation and asking
    /// starts a program, so a change applies when the panel next starts.
    pub fn animations_on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let gnome = gnome_setting("org.gnome.desktop.interface", "enable-animations");
            let kde = kde_setting("KDE", "AnimationDurationFactor");
            gnome.as_deref() != Some("false")
                && kde.is_none_or(|factor| factor.parse::<f64>().is_ok_and(|factor| factor > 0.0))
        })
    }

    /// Whether the user writes times with a 24-hour clock: GNOME's clock setting, or else the
    /// time format of the region the user set (`LC_TIME`), where `%I`, `%l` and `%r` are the
    /// 12-hour clock's. Read once, as asking starts a program and the panel asks on its own
    /// thread, as when its preferences change; `look_ahead` reads it as the panel opens, and a
    /// change applies when the panel next starts.
    pub fn prefers_24_hour() -> Option<bool> {
        static PREFERS: OnceLock<Option<bool>> = OnceLock::new();
        *PREFERS.get_or_init(read_prefers_24_hour)
    }

    fn read_prefers_24_hour() -> Option<bool> {
        match gnome_setting("org.gnome.desktop.interface", "clock-format").as_deref() {
            Some("'24h'") => return Some(true),
            Some("'12h'") => return Some(false),
            _ => {}
        }
        let format = time_format()?;
        Some(
            !["%I", "%l", "%r"]
                .iter()
                .any(|twelve| format.contains(twelve)),
        )
    }

    /// The time format of the user's region, as `strftime` writes it.
    fn time_format() -> Option<String> {
        // SAFETY: the locale's name is a valid C string, empty for the user's own; a locale
        // made here is freed below, and none is made on failure, which returns null.
        let locale =
            unsafe { libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut()) };
        if locale.is_null() {
            return None;
        }
        // SAFETY: `locale` is valid until freed below; the text returned belongs to it.
        let text = unsafe { libc::nl_langinfo_l(libc::T_FMT, locale) };
        let format = (!text.is_null()).then(|| {
            // SAFETY: nl_langinfo_l returns a string ending in zero, valid while the locale is.
            unsafe { std::ffi::CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        });
        // SAFETY: `locale` came from newlocale and is freed once, after its last use.
        unsafe { libc::freelocale(locale) };
        format
    }

    /// The local date and time `seconds` after 1970 began, by the C library's time zone.
    pub fn local(seconds: u64) -> Option<LocalTime> {
        let seconds = seconds.try_into().ok()?;
        let mut fields = MaybeUninit::<libc::tm>::uninit();
        // SAFETY: both pointers are valid for the call, which writes only `fields`; this is the
        // thread-safe form, which keeps no state of its own.
        let filled = unsafe { libc::localtime_r(&raw const seconds, fields.as_mut_ptr()) };
        if filled.is_null() {
            return None;
        }
        // SAFETY: localtime_r succeeded, so it filled every field.
        let fields = unsafe { fields.assume_init() };
        let part = |value: libc::c_int| u16::try_from(value).ok();
        Some(LocalTime {
            year: part(fields.tm_year.checked_add(1900)?)?,
            month: part(fields.tm_mon.checked_add(1)?)?,
            day: part(fields.tm_mday)?,
            hour: part(fields.tm_hour)?,
            minute: part(fields.tm_min)?,
            second: part(fields.tm_sec.min(59))?,
        })
    }

    /// The panel's memory, from `/proc/self/status`, and the PC's, from `/proc/meminfo`, which
    /// both give kilobytes.
    pub fn memory() -> Option<Memory> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kilobytes = |text: &str, key: &str| -> Option<u64> {
            let line = text.lines().find(|line| line.starts_with(key))?;
            line.get(key.len()..)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        };
        Some(Memory {
            panel: kilobytes(&status, "VmRSS:")?,
            // What could be had without swapping, from Linux 3.14 on; before, as under WSL 1,
            // only what is free.
            available: kilobytes(&meminfo, "MemAvailable:")
                .or_else(|| kilobytes(&meminfo, "MemFree:"))?,
            total: kilobytes(&meminfo, "MemTotal:")?,
        })
    }

    /// The distribution, the kernel and the kind of desktop session, as `Ubuntu 24.04 LTS,
    /// Linux 6.8.0, on Wayland`.
    pub fn version() -> Option<String> {
        let release = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let name = release
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .map_or("Linux", |name| name.trim_matches('"'));
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
        let session = match std::env::var("XDG_SESSION_TYPE").as_deref() {
            Ok("wayland") => ", on Wayland",
            Ok("x11") => ", on X11",
            _ => "",
        };
        Some(format!("{name}, Linux {}{session}", kernel.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::{LocalTime, describe_windows, local_time_of_day, utc_from_unix};
    use std::time::Duration;

    #[test]
    fn windows_11_is_told_from_10_by_its_build() {
        assert_eq!(
            describe_windows(26_100, Some(4351), Some("24H2")),
            "Windows 11 24H2, build 26100.4351"
        );
        assert_eq!(
            describe_windows(19_045, None, None),
            "Windows 10, build 19045"
        );
    }

    #[test]
    fn unix_time_becomes_the_utc_date() {
        let at = |year, month, day, hour, minute, second| LocalTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        assert_eq!(utc_from_unix(0), at(1970, 1, 1, 0, 0, 0));
        // 29 February of a leap year, and the turn of a century that is one.
        assert_eq!(utc_from_unix(951_782_400), at(2000, 2, 29, 0, 0, 0));
        assert_eq!(utc_from_unix(1_709_251_199), at(2024, 2, 29, 23, 59, 59));
        assert_eq!(utc_from_unix(1_735_689_600), at(2025, 1, 1, 0, 0, 0));
    }

    #[test]
    fn the_time_of_day_is_within_a_day() {
        assert!(local_time_of_day() < Duration::from_hours(24));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_kde_setting_is_found_under_its_group_only() {
        let text = "[General]\nAnimationDurationFactor=1\n\n[KDE]\nAnimationDurationFactor = 0\n";
        let setting = |group, key| super::linux::setting_in(text, group, key);
        assert_eq!(
            setting("KDE", "AnimationDurationFactor").as_deref(),
            Some("0")
        );
        assert_eq!(
            setting("General", "AnimationDurationFactor").as_deref(),
            Some("1")
        );
        assert_eq!(setting("KDE", "ColorScheme"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_says_the_local_time_and_its_memory() {
        let now = super::local_now();
        assert!(
            (1..=12).contains(&now.month) && (1..=31).contains(&now.day),
            "{now:?}"
        );
        let memory = super::memory();
        assert!(
            memory.is_some_and(|memory| memory.panel > 0 && memory.available <= memory.total),
            "{memory:?}"
        );
        let version = super::system_version();
        assert!(
            version
                .as_deref()
                .is_some_and(|version| version.contains("Linux")),
            "{version:?}"
        );
    }
}
