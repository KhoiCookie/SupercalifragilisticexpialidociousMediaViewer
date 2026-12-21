//! Self-update support.
//!  * `fetch_latest` asks the GitHub releases API for the newest release (via `curl`, which ships with
//!    Windows 10 1803+ and is on practically every Linux box, so no TLS stack is linked into the app).
//!  * The viewer saves its state, copies itself to a temp file and launches that copy as the *updater*
//!    (elevated on Windows). The updater downloads the new executable, replaces the old one, and
//!    relaunches it with `--resume`.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// GitHub "owner/repo" that publishes the releases. Override at runtime with SMV_REPO.
pub const REPO: &str = "OWNER/REPO";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// "4.0.0" -> "4", "4.2.0" -> "4.2"
pub fn version_label() -> String {
    let mut parts: Vec<&str> = VERSION.split('.').collect();
    while parts.len() > 1 && parts.last() == Some(&"0") {
        parts.pop();
    }
    parts.join(".")
}

#[derive(Clone, Debug)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub asset_url: String,
    pub asset_size: u64,
}

pub fn repo() -> String {
    std::env::var("SMV_REPO").unwrap_or_else(|_| REPO.to_string())
}

pub fn repo_url() -> String {
    format!("https://github.com/{}", repo())
}

fn api_url() -> String {
    std::env::var("SMV_API_URL").unwrap_or_else(|_| format!("https://api.github.com/repos/{}/releases/latest", repo()))
}

fn curl() -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new("curl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Extract the JSON string value following `"key":` starting at or after byte `from`.
fn json_str(json: &str, key: &str, from: usize) -> Option<(String, usize)> {
    let pat = format!("\"{}\"", key);
    let i = json[from..].find(&pat)? + from + pat.len();
    let rest = &json[i..];
    let c = rest.find(':')? + 1;
    let rest2 = rest[c..].trim_start();
    let start = i + c + (rest[c..].len() - rest2.len());
    if !rest2.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut it = json[start + 1..].char_indices();
    while let Some((k, ch)) = it.next() {
        match ch {
            '"' => return Some((out, start + 1 + k + 1)),
            '\\' => match it.next().map(|x| x.1) {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = (0..4).filter_map(|_| it.next().map(|x| x.1)).collect();
                    out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                }
                Some(c2) => out.push(c2),
                None => return None,
            },
            _ => out.push(ch),
        }
    }
    None
}

fn json_num_before(json: &str, key: &str, before: usize) -> Option<u64> {
    let pat = format!("\"{}\":", key);
    let i = json[..before].rfind(&pat)? + pat.len();
    let digits: String = json[i..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn wanted_asset(url: &str) -> bool {
    let u = url.to_lowercase();
    let archive = [".zip", ".tar.gz", ".tgz", ".sha256", ".sig", ".txt", ".md5", ".7z"].iter().any(|e| u.ends_with(e));
    if archive {
        return false;
    }
    #[cfg(windows)]
    return u.ends_with(".exe");
    #[cfg(unix)]
    return u.contains("linux") && !u.ends_with(".exe");
}

pub fn parse_release(json: &str) -> Result<Release, String> {
    let (tag, after_tag) = json_str(json, "tag_name", 0).ok_or("The release has no tag")?;
    let name = json_str(json, "name", after_tag).map(|x| x.0).filter(|n| !n.is_empty()).unwrap_or_else(|| tag.clone());
    let mut pos = 0;
    while let Some((url, next)) = json_str(json, "browser_download_url", pos) {
        if wanted_asset(&url) {
            let size = json_num_before(json, "size", next).unwrap_or(0);
            return Ok(Release { tag, name, asset_url: url, asset_size: size });
        }
        pos = next;
    }
    Err("The latest release has no download for this platform".into())
}

pub fn fetch_latest() -> Result<Release, String> {
    if repo() == "OWNER/REPO" && std::env::var_os("SMV_API_URL").is_none() {
        return Err("No update repository configured".into());
    }
    let out = curl()
        .args(["-fsSL", "--max-time", "15", "-H", "User-Agent: smv-updater", "-H", "Accept: application/vnd.github+json"])
        .arg(api_url())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Couldn't run curl: {}", e))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if e.is_empty() { "Couldn't reach the update server".into() } else { e });
    }
    parse_release(&String::from_utf8_lossy(&out.stdout))
}

fn version_parts(v: &str) -> Vec<u64> {
    let v = v.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(tag: &str) -> bool {
    let (a, b) = (version_parts(tag), version_parts(VERSION));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Download `url` to `dest`, reporting the number of bytes written roughly every 100 ms.
pub fn download(url: &str, dest: &Path, mut progress: impl FnMut(u64)) -> Result<(), String> {
    let _ = std::fs::remove_file(dest);
    let mut child = curl()
        .args(["-fsSL", "--retry", "2", "-H", "User-Agent: smv-updater", "-o"])
        .arg(dest)
        .arg(url)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't run curl: {}", e))?;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(st) => {
                if st.success() {
                    progress(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                return Err(format!("Download failed ({}): {}", st, err.trim()));
            }
            None => {
                progress(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Swap the freshly downloaded file in for `target`, rolling back on failure.
pub fn replace_exe(new: &Path, target: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755));
    }
    let old = target.with_extension("old");
    let _ = std::fs::remove_file(&old);
    if target.exists() {
        std::fs::rename(target, &old).map_err(|e| format!("Couldn't move the old version aside: {}", e))?;
    }
    if let Err(e) = std::fs::rename(new, target).or_else(|_| std::fs::copy(new, target).map(|_| ())) {
        let _ = std::fs::rename(&old, target);
        return Err(format!("Couldn't install the new version: {}", e));
    }
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::remove_file(new);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// state hand-over between the old viewer, the updater and the new viewer

pub fn state_file() -> PathBuf {
    crate::plat::config_file().with_file_name("update_state.conf")
}

pub fn save_state(state: &str) {
    let f = state_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, state);
}

/// Read and delete the saved state.
pub fn take_state() -> Option<String> {
    let f = state_file();
    let s = std::fs::read_to_string(&f).ok();
    let _ = std::fs::remove_file(f);
    s
}

/// Copy the running executable to a temp file and start it as the updater (elevated on Windows).
pub fn launch_updater() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let tmp = std::env::temp_dir().join(format!("smv-updater-{}{}", std::process::id(), if cfg!(windows) { ".exe" } else { "" }));
    std::fs::copy(&exe, &tmp).map_err(|e| format!("Couldn't prepare the updater: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    let pid = std::process::id().to_string();
    #[cfg(unix)]
    {
        Command::new(&tmp).args(["--updater", "--pid", &pid, "--target"]).arg(&exe).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let args = format!("--updater --pid {} --target \"{}\"", pid, exe.display());
        let r = unsafe { ShellExecuteW(null_mut(), w("runas").as_ptr(), w(&tmp.to_string_lossy()).as_ptr(), w(&args).as_ptr(), null(), 1) };
        if (r as isize) > 32 {
            Ok(())
        } else {
            Err("The update was cancelled.".into())
        }
    }
}

/// Block until process `pid` has exited (best effort, up to ~20 s).
pub fn wait_for_exit(pid: u32) {
    for _ in 0..200 {
        #[cfg(unix)]
        let alive = Path::new(&format!("/proc/{}", pid)).exists() || unsafe { libc::kill(pid as i32, 0) } == 0;
        #[cfg(windows)]
        let alive = {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::OpenProcess;
            let h = unsafe { OpenProcess(0x0010_0000, 0, pid) }; // SYNCHRONIZE
            if h.is_null() {
                false
            } else {
                let r = unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(h, 0) };
                unsafe { CloseHandle(h) };
                r != 0
            }
        };
        if !alive {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn relaunch(target: &Path) -> Result<(), String> {
    Command::new(target).arg("--resume").spawn().map(|_| ()).map_err(|e| format!("Couldn't start the new version: {}", e))
}

/// Remove our temp copy after we exit.
pub fn cleanup_self() {
    if let Ok(me) = std::env::current_exe() {
        #[cfg(unix)]
        let _ = std::fs::remove_file(me);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("cmd")
                .args(["/c", "ping -n 3 127.0.0.1 >nul & del /f /q"])
                .arg(me)
                .creation_flags(0x0800_0000)
                .spawn();
        }
    }
}
