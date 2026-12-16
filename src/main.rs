#![cfg_attr(windows, windows_subsystem = "windows")]
#![deny(unreachable_patterns)]

mod app;
mod gfx;
mod gifdata;
mod plat;
mod text;

#[cfg(windows)]
mod win;

#[cfg(unix)]
mod linux;

fn main() {
    #[cfg(windows)]
    win::run();
    #[cfg(unix)]
    linux::run();
}
