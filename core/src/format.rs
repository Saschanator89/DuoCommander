//! Größen, Zeiten und Zahlen in deutscher Schreibweise.

use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};

pub fn size(bytes: u64) -> String {
    size_with(bytes, 1)
}

/// Belegter Anteil und freier Platz eines Laufwerks.
pub fn space(free: u64, total: u64) -> String {
    let used = total.saturating_sub(free) as f64 * 100.0 / total.max(1) as f64;
    format!("{used:.0}% belegt, {} verfügbar", size_with(free, 2))
}

fn size_with(bytes: u64, digits: usize) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 999,95 würde sonst als „1000,0“ erscheinen.
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.digits$} {}", UNITS[unit]).replace('.', ",")
}

pub fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

const EPOCH_1601: u64 = 11_644_473_600;

/// Jahr, Monat, Tag, Stunde, Minute, Sekunde in Ortszeit.
pub fn to_local(time: SystemTime) -> Option<[u16; 6]> {
    let since_1601 = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d + Duration::from_secs(EPOCH_1601),
        Err(e) => Duration::from_secs(EPOCH_1601).saturating_sub(e.duration()),
    };
    let ticks = (since_1601.as_nanos() / 100) as u64;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let ok = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
    };
    ok.then_some([local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond])
}

/// Gegenstück zu [`to_local`].
pub fn from_local([year, month, day, hour, minute, second]: [u16; 6]) -> Option<SystemTime> {
    let local = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        ..Default::default()
    };
    let (mut utc, mut file_time) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut file_time).ok()?;
    }
    let ticks = (u64::from(file_time.dwHighDateTime) << 32) | u64::from(file_time.dwLowDateTime);
    let since_1601 = Duration::from_micros(ticks / 10);
    match since_1601.checked_sub(Duration::from_secs(EPOCH_1601)) {
        Some(d) => UNIX_EPOCH.checked_add(d),
        None => UNIX_EPOCH.checked_sub(Duration::from_secs(EPOCH_1601).saturating_sub(since_1601)),
    }
}

/// Ortszeit als `31.12.2026 23:59`.
pub fn date(time: SystemTime) -> String {
    to_local(time).map_or_else(String::new, |[y, mo, d, h, mi, _]| format!("{d:02}.{mo:02}.{y} {h:02}:{mi:02}"))
}

pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds % 3600 / 60),
    }
}
