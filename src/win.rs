//! Windows shell: raw Win32 window + GDI DIB presentation around the platform-independent `App`.
#![allow(static_mut_refs)]
use crate::app::*;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Media::timeBeginPeriod;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// WM_MOUSELEAVE lives in the Controls module; define it here (an unresolved name in a `match`
// arm would silently become a catch-all binding).
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_WAKE: u32 = WM_APP + 1;

static HWND_RAW: AtomicUsize = AtomicUsize::new(0);

struct Shell {
    app: App,
    hwnd: HWND,
    memdc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    bw: i32,
    bh: i32,
    saved_rect: RECT,
    saved_max: bool,
    tracking: bool,
}

static mut SH: *mut Shell = null_mut();

fn sh() -> &'static mut Shell {
    unsafe { &mut *SH }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn xy(lp: LPARAM) -> (f32, f32) {
    ((lp & 0xFFFF) as u16 as i16 as f32, ((lp >> 16) & 0xFFFF) as u16 as i16 as f32)
}

fn set_corners(hwnd: HWND, round: bool) {
    let v: i32 = if round { 2 } else { 1 }; // DWMWCP_ROUND / DWMWCP_DONOTROUND
    let border: u32 = if round { 0x00383838 } else { 0xFFFF_FFFE }; // DWMWA_COLOR_NONE when fullscreen
    unsafe {
        DwmSetWindowAttribute(hwnd, 33, &v as *const _ as *const _, 4);
        DwmSetWindowAttribute(hwnd, 34, &border as *const _ as *const _, 4);
    }
}

fn msgbox(t: &str) {
    unsafe { MessageBoxW(null_mut(), wide(t).as_ptr(), wide(APP_NAME).as_ptr(), MB_OK | MB_ICONERROR) };
}

impl Shell {
    fn ensure_buffer(&mut self, w: i32, h: i32) {
        if w == self.bw && h == self.bh && !self.dib.is_null() {
            return;
        }
        unsafe {
            if !self.dib.is_null() {
                SelectObject(self.memdc, self.old_bmp);
                DeleteObject(self.dib);
                self.dib = null_mut();
                self.bits = null_mut();
            }
            self.bw = w;
            self.bh = h;
            if w <= 0 || h <= 0 {
                return;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut p: *mut std::ffi::c_void = null_mut();
            self.dib = CreateDIBSection(self.memdc, &bi, DIB_RGB_COLORS, &mut p, null_mut(), 0);
            self.bits = p as *mut u32;
            self.old_bmp = SelectObject(self.memdc, self.dib);
        }
        self.app.dirty = true;
    }

    fn draw(&mut self) {
        if self.bits.is_null() || self.bw <= 0 || self.bh <= 0 {
            return;
        }
        let n = (self.bw * self.bh) as usize;
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
        self.app.draw(px);
        // keep the DWM-extended top row opaque
        for p in px[..self.bw as usize].iter_mut() {
            *p |= 0xFF00_0000;
        }
    }

    fn present(&self, hdc: HDC) {
        if !self.dib.is_null() {
            unsafe { BitBlt(hdc, 0, 0, self.bw, self.bh, self.memdc, 0, 0, SRCCOPY) };
        }
    }

    fn render_now(&mut self) {
        if self.app.minimized || self.hwnd.is_null() {
            return;
        }
        self.draw();
        unsafe {
            let dc = GetDC(self.hwnd);
            self.present(dc);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn toggle_fullscreen(&mut self) {
        unsafe {
            let hwnd = self.hwnd;
            if !self.app.fullscreen {
                self.saved_max = IsZoomed(hwnd) != 0;
                if self.saved_max {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                GetWindowRect(hwnd, &mut self.saved_rect);
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(mon, &mut mi) == 0 {
                    return;
                }
                self.app.fullscreen = true;
                set_corners(hwnd, false);
                let r = mi.rcMonitor;
                SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED);
            } else {
                self.app.fullscreen = false;
                set_corners(hwnd, true);
                let r = self.saved_rect;
                SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED);
                if self.saved_max {
                    ShowWindow(hwnd, SW_MAXIMIZE);
                }
            }
        }
        self.app.dirty = true;
    }

    fn apply_cmds(&mut self) {
        if self.app.cmds.is_empty() {
            return;
        }
        let cmds = std::mem::take(&mut self.app.cmds);
        for c in cmds {
            unsafe {
                match c {
                    Cmd::Minimize => {
                        ShowWindow(self.hwnd, SW_MINIMIZE);
                    }
                    Cmd::ToggleMaximize => {
                        ShowWindow(self.hwnd, if IsZoomed(self.hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                    Cmd::ToggleFullscreen => self.toggle_fullscreen(),
                    Cmd::Close => {
                        PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                    }
                    Cmd::DragWindow => {
                        ReleaseCapture();
                        let mut p = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut p);
                        SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, ((p.y as u32 as isize) << 16) | (p.x as u32 & 0xFFFF) as isize);
                    }
                    Cmd::DragResize(_) => {} // native non-client hit testing handles edges
                    Cmd::SetTitle(t) => {
                        SetWindowTextW(self.hwnd, wide(&t).as_ptr());
                    }
                    Cmd::OpenDialog => {
                        if let Some(p) = crate::plat::pick_file() {
                            self.app.open(p);
                        }
                    }
                    Cmd::OpenUrl(u) => crate::plat::open_url(&u),
                    Cmd::SetClipboard(t) => crate::plat::set_clipboard(&t),
                    Cmd::ResizeLogical(w, h) => {
                        let s = self.app.s;
                        let mut rc: RECT = std::mem::zeroed();
                        GetWindowRect(self.hwnd, &mut rc);
                        SetWindowPos(self.hwnd, null_mut(), rc.left, rc.top, (w * s) as i32, (h * s) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    Cmd::BeginUpdate => match crate::update::launch_updater() {
                        Ok(()) => {
                            PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                        }
                        Err(e) => msgbox(&e),
                    },
                }
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = wndproc_inner(hwnd, msg, wp, lp);
    if !SH.is_null() && !sh().hwnd.is_null() {
        sh().apply_cmds();
    }
    r
}

unsafe extern "system" fn wndproc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if SH.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let a = sh();
    match msg {
        WM_NCCALCSIZE => {
            if wp != 0 {
                if IsZoomed(hwnd) != 0 {
                    let p = lp as *mut NCCALCSIZE_PARAMS;
                    let dpi = GetDpiForWindow(hwnd);
                    let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let fx = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + pad;
                    let fy = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + pad;
                    let r = &mut (*p).rgrc[0];
                    r.left += fx;
                    r.right -= fx;
                    r.top += fy;
                    r.bottom -= fy;
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_NCHITTEST => {
            let (sx, sy) = ((lp & 0xFFFF) as u16 as i16 as i32, ((lp >> 16) & 0xFFFF) as u16 as i16 as i32);
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut rc);
            let (x, y) = (sx - rc.left, sy - rc.top);
            if IsZoomed(hwnd) == 0 && !a.app.fullscreen && a.app.mode == Mode::Viewer {
                let b = (5.0 * a.app.s) as i32;
                let (l, r, t, bt) = (x < b, x >= rc.right - rc.left - b, y < b, y >= rc.bottom - rc.top - b);
                let hit = match (l, r, t, bt) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT,
                    (_, true, ..) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => 0,
                };
                if hit != 0 {
                    return hit as LRESULT;
                }
            }
            if a.app.caption_hit(x as f32, y as f32) {
                return HTCAPTION as LRESULT;
            }
            HTCLIENT as LRESULT
        }
        WM_NCACTIVATE => DefWindowProcW(hwnd, msg, wp, -1),
        WM_GETMINMAXINFO => {
            let mm = lp as *mut MINMAXINFO;
            let (mw, mh) = a.app.min_size();
            (*mm).ptMinTrackSize = POINT { x: mw, y: mh };
            (*mm).ptMaxTrackSize = POINT { x: 16384, y: 16384 };
            0
        }
        WM_SIZE => {
            a.app.minimized = wp as u32 == SIZE_MINIMIZED;
            a.app.maximized = wp as u32 == SIZE_MAXIMIZED;
            if !a.app.minimized {
                let (w, h) = ((lp & 0xFFFF) as i32, ((lp >> 16) & 0xFFFF) as i32);
                a.ensure_buffer(w, h);
                a.app.resize(w, h);
                a.render_now();
            }
            0
        }
        WM_DPICHANGED => {
            a.app.set_scale((wp & 0xFFFF) as f32 / 96.0);
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if a.app.dirty {
                a.draw();
            }
            a.present(dc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEMOVE => {
            if !a.tracking {
                a.tracking = true;
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            }
            let (x, y) = xy(lp);
            let mut b = 0u8;
            if wp & 0x0001 != 0 {
                b |= BTN_LEFT;
            }
            if wp & 0x0002 != 0 {
                b |= BTN_RIGHT;
            }
            if wp & 0x0010 != 0 {
                b |= BTN_MIDDLE;
            }
            a.app.mouse_move(x, y, b);
            0
        }
        WM_MOUSELEAVE => {
            a.tracking = false;
            a.app.mouse_leave();
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            SetCapture(hwnd);
            a.app.mouse_down(x, y, MouseBtn::Left);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = xy(lp);
            a.app.mouse_up(x, y, MouseBtn::Left);
            ReleaseCapture();
            0
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let (x, y) = xy(lp);
            SetCapture(hwnd);
            a.app.mouse_down(x, y, if msg == WM_RBUTTONDOWN { MouseBtn::Right } else { MouseBtn::Middle });
            0
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = xy(lp);
            a.app.mouse_up(x, y, if msg == WM_RBUTTONUP { MouseBtn::Right } else { MouseBtn::Middle });
            ReleaseCapture();
            0
        }
        WM_CAPTURECHANGED => {
            a.app.capture_lost();
            0
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: (lp & 0xFFFF) as u16 as i16 as i32, y: ((lp >> 16) & 0xFFFF) as u16 as i16 as i32 };
            ScreenToClient(hwnd, &mut p);
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16;
            a.app.wheel(p.x as f32, p.y as f32, delta as f32 / 120.0);
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u32;
            let repeat = (lp >> 30) & 1 != 0;
            let k = if vk == VK_LEFT as u32 {
                Some(Key::Left)
            } else if vk == VK_RIGHT as u32 {
                Some(Key::Right)
            } else if vk == VK_SPACE as u32 {
                Some(Key::Space)
            } else if vk == VK_ESCAPE as u32 {
                Some(Key::Escape)
            } else if vk == VK_BACK as u32 {
                Some(Key::Backspace)
            } else if vk == VK_RETURN as u32 {
                Some(Key::Enter)
            } else if (VK_F1 as u32..=VK_F12 as u32).contains(&vk) {
                Some(Key::F((vk - VK_F1 as u32 + 1) as u8))
            } else if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
                Some(Key::Char(vk as u8 as char))
            } else if (VK_NUMPAD0 as u32..=VK_NUMPAD0 as u32 + 9).contains(&vk) {
                Some(Key::Char((b'0' + (vk - VK_NUMPAD0 as u32) as u8) as char))
            } else {
                None
            };
            let down = |v: u16| GetKeyState(v as i32) < 0;
            let m = Mods { ctrl: down(VK_CONTROL), alt: down(VK_MENU), shift: down(VK_SHIFT) };
            if let Some(k) = k {
                a.app.key(k, m, repeat);
            }
            0
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp as u32) {
                let mut b = [0u8; 4];
                a.app.text(c.encode_utf8(&mut b));
            }
            0
        }
        WM_DROPFILES => {
            let hd = wp as HDROP;
            let mut buf = [0u16; 1024];
            let n = DragQueryFileW(hd, 0, buf.as_mut_ptr(), 1024) as usize;
            DragFinish(hd);
            if n > 0 {
                a.app.open(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
            }
            0
        }
        WM_WAKE => {
            a.app.pump();
            0
        }
        WM_ENTERSIZEMOVE => {
            SetTimer(hwnd, 1, 10, None);
            0
        }
        WM_EXITSIZEMOVE => {
            KillTimer(hwnd, 1);
            0
        }
        WM_TIMER => {
            a.app.tick(Instant::now());
            if a.app.dirty {
                a.render_now();
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn run(args: Args) {
    std::panic::set_hook(Box::new(|info| {
        msgbox(&format!("{} crashed:\n{}", APP_NAME, info));
    }));
    unsafe {
        timeBeginPeriod(1);
        let waker: Waker = Arc::new(|| {
            let h = HWND_RAW.load(Ordering::Relaxed);
            if h != 0 {
                PostMessageW(h as HWND, WM_WAKE, 0, 0);
            }
        });
        let mut app = App::new(waker);
        app.native_frame = true;
        app.set_scale(GetDpiForSystem() as f32 / 96.0);
        let scale = app.s;
        let updater_mode = args.updater.is_some();
        let mut args = Some(args);
        SH = Box::into_raw(Box::new(Shell {
            app,
            hwnd: null_mut(),
            memdc: CreateCompatibleDC(null_mut()),
            dib: null_mut(),
            old_bmp: null_mut(),
            bits: null_mut(),
            bw: 0,
            bh: 0,
            saved_rect: std::mem::zeroed(),
            saved_max: false,
            tracking: false,
        }));
        let a = sh();

        let hinst = GetModuleHandleW(null());
        let cls = wide(APP_ID);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadImageW(hinst, 1 as _, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE) as _,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&wc) == 0 {
            msgbox(&format!("RegisterClassExW failed (error {})", GetLastError()));
            return;
        }

        let (sw, shh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let isz = if updater_mode { (459.0, 198.5) } else { (876.0, 552.0) };
        let ww = ((isz.0 * scale) as i32).min(sw * 9 / 10);
        let wh = ((isz.1 * scale) as i32).min(shh * 9 / 10);
        let title = wide(APP_NAME);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW, cls.as_ptr(), title.as_ptr(),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
            (sw - ww) / 2, (shh - wh) / 2, ww, wh, null_mut(), null_mut(), hinst, null(),
        );
        if hwnd.is_null() {
            msgbox(&format!("CreateWindowExW failed (error {})", GetLastError()));
            return;
        }
        a.hwnd = hwnd;
        HWND_RAW.store(hwnd as usize, Ordering::Relaxed);
        set_corners(hwnd, true);
        let mg = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        DwmExtendFrameIntoClientArea(hwnd, &mg);
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        DragAcceptFiles(hwnd, 1);

        if let Some(ar) = args.take() {
            a.app.mode = if updater_mode { Mode::Updater } else { Mode::Viewer };
            a.app.start(ar);
            a.apply_cmds();
        }
        ShowWindow(hwnd, SW_SHOW);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        a.ensure_buffer(rc.right, rc.bottom);
        a.app.resize(rc.right, rc.bottom);
        a.render_now();

        let mut msg: MSG = std::mem::zeroed();
        loop {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let now = Instant::now();
            a.app.tick(now);
            if a.app.dirty {
                a.render_now();
            }
            let wait = a.app.next_wake(now).map(|d| ((d.as_micros() + 999) / 1000) as u32).unwrap_or(0xFFFF_FFFF);
            MsgWaitForMultipleObjects(0, null(), 0, wait, QS_ALLINPUT);
        }
    }
}
