#![cfg_attr(windows, windows_subsystem = "windows")]
#![deny(unreachable_patterns)]

mod app;
mod audio;
mod gfx;
mod gifdata;
mod media;
mod video;
mod plat;
mod text;
mod update;

#[cfg(windows)]
mod win;

#[cfg(unix)]
mod linux;

fn parse_args() -> app::Args {
    let mut a = app::Args { file: None, updater: None, resume: false };
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let (mut updater, mut pid, mut target) = (false, 0u32, None);
    let mut i = 0;
    while i < argv.len() {
        match argv[i].to_string_lossy().as_ref() {
            "--updater" => updater = true,
            "--resume" => a.resume = true,
            "--pid" => {
                i += 1;
                pid = argv.get(i).and_then(|v| v.to_string_lossy().parse().ok()).unwrap_or(0);
            }
            "--target" => {
                i += 1;
                target = argv.get(i).map(std::path::PathBuf::from);
            }
            _ => a.file = Some(std::path::PathBuf::from(&argv[i])),
        }
        i += 1;
    }
    if updater {
        if let Some(t) = target {
            a.updater = Some(app::UpdaterArgs { pid, target: t });
        }
    }
    a
}

fn main() {
    let args = parse_args();
    #[cfg(windows)]
    win::run(args);
    #[cfg(unix)]
    linux::run(args);
}
