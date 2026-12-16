//! Small platform-specific helpers shared by the core.
use std::time::SystemTime;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn fmt(day: u32, mon: u32, year: i32, h: u32, m: u32) -> String {
    format!("{:02} {} {} {:02}:{:02}", day, MONTHS[(mon as usize).clamp(1, 12) - 1], year, h, m)
}

#[cfg(windows)]
pub fn local_time(t: std::io::Result<SystemTime>) -> String {
    use std::ptr::null;
    use std::time::UNIX_EPOCH;
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let Ok(t) = t else { return "-".into() };
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let t100 = d.as_secs() * 10_000_000 + (d.subsec_nanos() / 100) as u64 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: t100 as u32, dwHighDateTime: (t100 >> 32) as u32 };
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut loc: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut loc) == 0 {
            return "-".into();
        }
        fmt(loc.wDay as u32, loc.wMonth as u32, loc.wYear as i32, loc.wHour as u32, loc.wMinute as u32)
    }
}

#[cfg(unix)]
pub fn local_time(t: std::io::Result<SystemTime>) -> String {
    use std::time::UNIX_EPOCH;
    let Ok(t) = t else { return "-".into() };
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return "-".into();
        }
        fmt(tm.tm_mday as u32, tm.tm_mon as u32 + 1, tm.tm_year + 1900, tm.tm_hour as u32, tm.tm_min as u32)
    }
}

/// Fonts to try (lazily) when the embedded font lacks a glyph, e.g. CJK file names.
#[cfg(windows)]
pub fn fallback_fonts() -> Vec<String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Fonts\\";
    ["segoeui.ttf", "msyh.ttc", "YuGothR.ttc", "meiryo.ttc", "malgun.ttf", "simsun.ttc", "seguisym.ttf"].iter().map(|f| format!("{}{}", dir, f)).collect()
}

#[cfg(unix)]
pub fn fallback_fonts() -> Vec<String> {
    [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}
