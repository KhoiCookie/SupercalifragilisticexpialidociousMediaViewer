<h1 align="left">
  <img src="app.ico" width="40" alt="" align="top">
  Supercalifragilisticexpialidocious Media Viewer
</h1>

A tiny, software-rendered viewer for **GIFs, pictures and videos** (Windows + Linux). One executable, no GPU,
zero CPU while idle.

<p align="left">
  <img src="https://img.shields.io/badge/claude-%23D97757.svg?style=for-the-badge&logo=claude&logoColor=white" alt="Claude" />
  <img src="https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Fuck%20it-Ship%20it-blue?style=for-the-badge" alt="Fuck it">
   <img src="https://img.shields.io/badge/LICENSE-THE%20UNLICENSE-red?style=for-the-badge" alt="LICENSE">
</p>

## What it opens
| Kind | Formats | Notes |
|---|---|---|
| GIF | `.gif` | speed control, frame stepping, **frame drawer** with thumbnails |
| Pictures | PNG, JPEG (EXIF rotation honoured), WebP, BMP | zoom / pan |
| Video | MP4, M4V, MOV, AVI, WMV (Windows) / MP4, M4V, MOV, MKV, WebM, AVI (Linux) | silent playback, seek bar, speed control |

Video decoding uses the OS: **Media Foundation on Windows** (whatever Windows can decode: H.264, HEVC, ...),
and the system **`ffmpeg`** on Linux (`sudo apt install ffmpeg`).

**Audio** plays with video: the audio track is decoded to PCM (Media Foundation / ffmpeg) and played through
`waveOut` on Windows and ALSA on Linux (`libasound.so.2` is loaded at runtime; PulseAudio and PipeWire provide an
ALSA device). Audio restarts in sync whenever you play, seek or return to normal speed, and is muted at other
playback speeds (there is no time-stretching). Set `SMV_AUDIO_DEVICE` to pick a different ALSA device.

## Controls
| Input | Action |
|---|---|
| Left / Right | previous / next supported file in the same folder |
| Mouse wheel | zoom at the cursor (over the Frame Drawer: scroll it) |
| Click on the picture | hide / show the UI (fades) |
| Left-drag | move the window (or pan when the picture is larger than the window) |
| Right / Middle-drag | pan at any zoom level |
| Space | play / pause (GIF, video) |
| Skip buttons | GIF: previous / next frame. Video: -5 s / +5 s |
| Seek bar (video) | click or drag |
| Ctrl + F10 (configurable) | save a screenshot of the current frame as PNG |
| F11 / Esc | fullscreen / leave fullscreen |
| 0 | reset zoom |
| Drop a file on the window | open it |

The camera button opens the **screenshot panel**: default folder (editable, Ctrl+V pastes), shortcut (click the
chip, then press the new combination) and a Capture! button. Settings live in
`%APPDATA%\smv\settings.conf` / `~/.config/smv/settings.conf`.

## Updates
* The app checks the newest GitHub release **after** it has started (never before launch). A newer release shows
  an **Update** button (viewer) or **Update available** (welcome screen).
* Updating: the viewer saves what you were doing (file, video position), copies itself to a temp file and starts
  that copy as the **Updater** (Windows shows a UAC prompt first). It waits for SMV to close, downloads the newest
  release asset, replaces the executable where it lives, and starts it again with `--resume`, which reopens your
  file at the saved position. If anything fails the Updater shows the log and a *Try again* button.
* Configure the repo in `src/update.rs` (`REPO = "owner/repo"`) or at runtime with `SMV_REPO=owner/repo`.
  Release assets: the Windows asset must end in `.exe`; the Linux asset must have `linux` in its name (raw
  executables, not archives). Needs `curl` (built into Windows 10 1803+; on virtually every Linux box).

## Build
Native (Linux needs only a Rust toolchain + C linker; X11/Wayland libraries are loaded at runtime):

    cargo build --release

Windows exe cross-compiled from Linux/macOS (needs MinGW: `gcc-mingw-w64-x86-64`):

    rustup target add x86_64-pc-windows-gnu
    cargo build --release --target x86_64-pc-windows-gnu

Optional Linux desktop integration (menu entry + file associations): `sh packaging/install-linux.sh target/release/smv`

## Layout
    src/app.rs      platform-independent core: state, layout, animation, input, drawing into a &mut [u32]
    src/media.rs    media loading (stills via `image`, GIF, video dispatch), PNG saving
    src/video.rs    video backends (Media Foundation / ffmpeg pipe) behind one frame-queue interface
    src/update.rs   release check, download, executable replacement, updater launch, state hand-over
    src/text.rs     text engine (embedded Roboto subset + lazy system fallback fonts for CJK etc.)
    src/gfx.rs      AA rounded rects, icon masks (Phosphor), image scaling
    src/gifdata.rs  GIF decode, compositing/disposal, seeking, resampling
    src/win.rs      Windows shell (raw Win32 + GDI blit, DWM rounded corners)
    src/linux.rs    Linux shell (winit X11/Wayland + softbuffer)
    src/plat.rs     per-OS helpers (settings path, clipboard, file dialog, time)

## Known limits
* Linux: rounded window corners need X11 with a compositor (softbuffer has no alpha on Wayland).
* Linux needs glibc 2.34+. Windows 10: square corners (rounded corners need Windows 11).
* Windows video and audio were written against the Media Foundation / waveOut APIs but could not be run during development.
* Audio start-up delay is estimated (`LATENCY` in `src/audio.rs`), so lip-sync can be off by a fraction of a second.
