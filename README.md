# Supercalifragilisticexpialidocious Media Viewer

A tiny GIF viewer (Rust, software-rendered, Windows + Linux).

One small executable, no GPU, no runtime dependencies. Idle CPU use is zero.

## Controls
| Input | Action |
|---|---|
| Left / Right | previous / next .gif in the same folder |
| Mouse wheel | zoom at cursor (over the Frame Drawer: scroll it) |
| Click on GIF | hide / show the UI (fades) |
| Left-drag | move the window (or pan when the GIF is larger than the window) |
| Right / Middle-drag | pan the GIF at any zoom level |
| F11 | fullscreen (Esc also leaves it) |
| Space | play / pause |
| 0 | reset zoom / re-fit |
| Esc | close info panel / drawer / fullscreen |
| Drop a .gif on the window | open it |

`supercalifragilisticexpialidocious-media-viewer file.gif` opens a file directly. (To get a shorter command name, change `name` in `Cargo.toml`.)

## Build
Windows (native, MSVC or GNU toolchain):
    cargo build --release                      # remove .cargo/config.toml only if you want to override the linker

Windows exe cross-compiled from Linux/macOS (needs MinGW: `gcc-mingw-w64-x86-64`):
    rustup target add x86_64-pc-windows-gnu
    cargo build --release --target x86_64-pc-windows-gnu

Linux (needs only a Rust toolchain + C linker; X11/Wayland libraries are loaded at runtime):
    cargo build --release
    sh packaging/install-linux.sh target/release/supercalifragilisticexpialidocious-media-viewer     # optional: desktop entry + .gif association

## Layout
    src/app.rs      platform-independent core: state, layout, animation, input, drawing into a &mut [u32]
    src/text.rs     text engine (embedded Roboto subset + lazy system fallback fonts for CJK etc.)
    src/gfx.rs      AA rounded rects, icon masks (Phosphor), image scaling
    src/gifdata.rs  GIF decode, frame compositing/disposal, seeking, resampling
    src/win.rs      Windows shell (raw Win32 + GDI blit, DWM rounded corners)
    src/linux.rs    Linux shell (winit X11/Wayland + softbuffer)
    src/plat.rs     small per-OS helpers

## Known limits
- Linux: rounded window corners need X11 with a compositor; Wayland windows are square (softbuffer has no alpha there).
- Linux: needs glibc 2.34+ (Ubuntu 22.04, Debian 12, Fedora 35 or newer).
- Windows 10: square corners (rounded corners need Windows 11).
