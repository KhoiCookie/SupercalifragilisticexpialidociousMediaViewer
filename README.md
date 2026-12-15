<h1 align="left">
  <img src="app.ico" width="40" alt="" align="top">
  GIFView
</h1>

Build (cross-compile from Linux/macOS or native on Windows):
`rustup target add x86_64-pc-windows-gnu      # (not needed on Windows MSVC: remove .cargo/config.toml)`
`cargo build --release`

<p align="left">
  <img src="https://img.shields.io/badge/claude-%23D97757.svg?style=for-the-badge&logo=claude&logoColor=white" alt="Claude" />
  <img src="https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Fuck%20it-Ship%20it-blue?style=for-the-badge" alt="Fuck it">
   <img src="https://img.shields.io/badge/LICENSE-THE%20UNLICENSE-red?style=for-the-badge" alt="LICENSE">
</p>
Controls

| Input               | What it does                                                              |
| ------------------- | ------------------------------------------------------------------------- |
| Left / Right        | previous / next .gif in the same folder                                   |
| Mouse wheel         | zoom at cursor (wheel over the Frame Drawer scrolls it)                   |
| Click on GIF        | hide / show UI (fades)   (left-drag = move window, or pan when zoomed in) |
| Right / Middle drag | pan the GIF around (any zoom level)                                       |
| F11                 | fullscreen (Esc also exits)                                               |
| Space               | play / pause                                                              |
| 0                   | reset zoom                                                                |
| Esc                 | close panel/drawer                                                        |

  Drag & drop a .gif onto the window to open it. Command line: gifview.exe file.gif
