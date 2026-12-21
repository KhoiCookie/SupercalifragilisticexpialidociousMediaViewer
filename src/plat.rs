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

// ---------------------------------------------------------------------------------------------
// settings location, default screenshot folder, clipboard, timestamps

pub fn config_file() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    #[cfg(unix)]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("smv").join("settings.conf")
}

pub fn pictures_dir() -> String {
    #[cfg(windows)]
    {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\user".into());
        format!("{}\\Pictures", home)
    }
    #[cfg(unix)]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        if let Ok(txt) = std::fs::read_to_string(format!("{}/.config/user-dirs.dirs", home)) {
            for l in txt.lines() {
                if let Some(v) = l.trim().strip_prefix("XDG_PICTURES_DIR=") {
                    return v.trim_matches('"').replace("$HOME", &home);
                }
            }
        }
        format!("{}/Pictures", home)
    }
}

#[cfg(unix)]
pub fn clipboard_text() -> Option<String> {
    use std::process::{Command, Stdio};
    for (cmd, args) in [("wl-paste", &["-n"][..]), ("xclip", &["-selection", "clipboard", "-o"][..]), ("xsel", &["-b", "-o"][..])] {
        if let Ok(o) = Command::new(cmd).args(args).stderr(Stdio::null()).output() {
            if o.status.success() {
                return Some(String::from_utf8_lossy(&o.stdout).to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
pub fn clipboard_text() -> Option<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let mut out = None;
        let h = GetClipboardData(13); // CF_UNICODETEXT
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

/// Local time broken down as (year, month, day, hour, minute, second).
#[cfg(unix)]
pub fn local_ymdhms(t: SystemTime) -> (i32, u32, u32, u32, u32, u32) {
    use std::time::UNIX_EPOCH;
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        (tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32, tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
    }
}

#[cfg(windows)]
pub fn local_ymdhms(_t: SystemTime) -> (i32, u32, u32, u32, u32, u32) {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        (st.wYear as i32, st.wMonth as u32, st.wDay as u32, st.wHour as u32, st.wMinute as u32, st.wSecond as u32)
    }
}

// ---------------------------------------------------------------------------------------------
// dialogs and shell helpers

#[cfg(unix)]
pub fn pick_file() -> Option<std::path::PathBuf> {
    use std::process::{Command, Stdio};
    let exts = "*.gif *.png *.jpg *.jpeg *.jpe *.jfif *.webp *.bmp *.mp4 *.m4v *.mov *.mkv *.webm *.avi";
    let tries: [(&str, Vec<String>); 2] = [
        ("zenity", vec!["--file-selection".into(), "--title=Open a file".into(), format!("--file-filter=Media | {}", exts)]),
        ("kdialog", vec!["--getopenfilename".into(), ".".into(), exts.into()]),
    ];
    for (cmd, args) in tries {
        if let Ok(o) = Command::new(cmd).args(&args).stderr(Stdio::null()).output() {
            let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if o.status.success() && !p.is_empty() {
                return Some(p.into());
            }
            return None;
        }
    }
    None
}

#[cfg(windows)]
pub fn pick_file() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OPENFILENAMEW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST};
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().collect() };
    let mut filter = w("Media files");
    filter.push(0);
    filter.extend(w("*.gif;*.png;*.jpg;*.jpeg;*.jpe;*.jfif;*.webp;*.bmp;*.mp4;*.m4v;*.mov;*.avi;*.wmv"));
    filter.extend([0, 0]);
    let mut buf = [0u16; 1024];
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = buf.as_mut_ptr();
        o.nMaxFile = buf.len() as u32;
        o.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
        if GetOpenFileNameW(&mut o) != 0 {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            return Some(String::from_utf16_lossy(&buf[..n]).into());
        }
    }
    None
}

#[cfg(unix)]
pub fn open_url(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

#[cfg(windows)]
pub fn open_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    unsafe { ShellExecuteW(std::ptr::null_mut(), w("open").as_ptr(), w(url).as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
}

#[cfg(unix)]
pub fn set_clipboard(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for (cmd, args) in [("wl-copy", &[][..]), ("xclip", &["-selection", "clipboard"][..]), ("xsel", &["-b", "-i"][..])] {
        if let Ok(mut c) = Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            if let Some(mut i) = c.stdin.take() {
                let _ = i.write_all(text.as_bytes());
            }
            return;
        }
    }
}

#[cfg(windows)]
pub fn set_clipboard(text: &str) {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    let u: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, u.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(u.as_ptr(), p, u.len());
                GlobalUnlock(h);
                SetClipboardData(13, h);
            }
        }
        CloseClipboard();
    }
}
