# gifview — tiny Windows GIF viewer (Rust, raw Win32, software-rendered)

Build (cross-compile from Linux/macOS or native on Windows):
    rustup target add x86_64-pc-windows-gnu      # (not needed on Windows MSVC: remove .cargo/config.toml)
    cargo build --release

Controls
  Left / Right      previous / next .gif in the same folder
  Mouse wheel       zoom at cursor (wheel over the Frame Drawer scrolls it)
  Click on GIF      hide / show UI (fades)   (left-drag = move window, or pan when zoomed in)
  Right / Middle drag   pan the GIF around (any zoom level)
  F11               fullscreen (Esc also exits)
  Space             play / pause        0  reset zoom        Esc  close panel/drawer
  Drag & drop a .gif onto the window to open it. Command line: gifview.exe file.gif
