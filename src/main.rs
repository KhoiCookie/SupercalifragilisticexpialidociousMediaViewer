#![windows_subsystem = "windows"]
#![allow(static_mut_refs, clippy::too_many_arguments)]
#![deny(unreachable_patterns)]

mod gfx;
mod gifdata;

use gfx::*;
use gifdata::*;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Media::timeBeginPeriod;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Time::*;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ---------- palette ----------
const C_BG: u32 = 0x1c1c1c;
const C_PILL: u32 = 0x2a2a2a;
const C_CELL: u32 = 0x202020;
const C_ICON: u32 = 0xe6e6e6;
const C_TEXT: u32 = 0xececec;
const C_DIM: u32 = 0x808080;
const C_WHITE: u32 = 0xffffff;

// ---------- buttons ----------
const B_INFO: usize = 0;
const B_SLOWER: usize = 1;
const B_FASTER: usize = 2;
const B_SPEED: usize = 3;
const B_PREV: usize = 4;
const B_PLAY: usize = 5;
const B_NEXT: usize = 6;
const B_MIN: usize = 7;
const B_MAX: usize = 8;
const B_CLOSE: usize = 9;
const B_TAB: usize = 10;
const B_INFO_CLOSE: usize = 11;
const NB: usize = 12;

const SPEEDS: [f32; 11] = [0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 8.0];
const SPEED_DEFAULT: usize = 4;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_LOADED: u32 = WM_APP + 1;
const WM_THUMB: u32 = WM_APP + 2;

#[derive(Clone, Copy, Default)]
struct Btn {
    hover: f32,
    scale: f32,
    vel: f32,
    pressed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    None,
    Btn(usize),
    Cell(usize),
    Ui,
    Image,
}

#[derive(Clone, Copy)]
enum Down {
    None,
    Btn(usize),
    Cell(usize),
    Ui { x: f32, y: f32 },
    Pan { lx: f32, ly: f32 },
    Image { x: f32, y: f32, lx: f32, ly: f32, on_img: bool, panning: bool },
}

struct TextItem {
    s: String,
    r: R,
    color: u32,
    small: bool,
    flags: u32,
    clip: Option<R>,
    alpha: f32,
}

#[derive(Default)]
struct Layout {
    pills: Vec<R>,
    fade_pills: Vec<(R, f32)>,
    morph: Option<(R, f32)>, // info button <-> info panel (rect, radius)
    info_icon: Option<(f32, f32)>,
    btns: [R; NB],
    active: [bool; NB],
    balpha: [f32; NB],
    title: Option<R>,
    tab: Option<R>,
    drawer: R,
}

struct Thumb {
    w: usize,
    h: usize,
    px: Vec<u32>,
}

type ThumbStore = Arc<Mutex<Vec<Option<Thumb>>>>;

struct InfoData {
    rows: Vec<(&'static str, String)>,
    size_text: String,
}

struct Loaded {
    gen: u64,
    path: PathBuf,
    res: Result<Gif, String>,
}

struct App {
    hwnd: HWND,
    memdc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
    s: f32,
    font: HFONT,
    font_s: HFONT,
    minimized: bool,
    fs: bool,
    saved_rect: RECT,
    saved_max: bool,
    base: Vec<u32>,
    ui_a: f32,
    info_t: f32,

    files: Vec<PathBuf>,
    fidx: usize,
    cur_path: Option<PathBuf>,
    load_gen: u64,
    player: Option<Player>,
    info: Option<InfoData>,
    err: Option<String>,

    playing: bool,
    resume_after_drawer: bool,
    speed_i: usize,
    next_frame_at: Instant,

    zoom_user: bool,
    scale: f32,
    pan: (f32, f32),
    ui_visible: bool,
    info_open: bool,
    drawer_open: bool,
    drawer_t: f32,
    drawer_scroll: f32,
    thumbs: ThumbStore,
    thumb_token: Arc<AtomicU64>,
    thumbs_started: bool,

    btn: [Btn; NB],
    hit: Hit,
    cell_h: f32,
    down: Down,
    tracking: bool,
    lay: Layout,
    texts: Vec<TextItem>,
    dirty: bool,
    animating: bool,
    last_tick: Instant,
}

static mut APP: *mut App = null_mut();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
fn cref(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}
fn mk_rect(r: R) -> RECT {
    RECT { left: r.x.round() as i32, top: r.y.round() as i32, right: (r.x + r.w).round() as i32, bottom: (r.y + r.h).round() as i32 }
}

const DT_C: u32 = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
const DT_L: u32 = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
const DT_WRAP: u32 = DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL;

fn list_gifs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("gif")).unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| {
        let (wa, wb) = (wide(&a.file_name().unwrap_or_default().to_string_lossy()), wide(&b.file_name().unwrap_or_default().to_string_lossy()));
        unsafe { StrCmpLogicalW(wa.as_ptr(), wb.as_ptr()) }.cmp(&0)
    });
    v
}

fn fmt_size(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.2}MB", b as f64 / 1048576.0)
    } else if b >= 1024 {
        format!("{:.1}KB", b as f64 / 1024.0)
    } else {
        format!("{}B", b)
    }
}

fn fmt_time(t: std::io::Result<SystemTime>) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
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
        format!("{:02} {} {} {:02}:{:02}", loc.wDay, MONTHS[(loc.wMonth as usize).clamp(1, 12) - 1], loc.wYear, loc.wHour, loc.wMinute)
    }
}

impl App {
    fn new() -> App {
        unsafe {
            let memdc = CreateCompatibleDC(null_mut());
            SetBkMode(memdc, TRANSPARENT as _);
            App {
                hwnd: null_mut(), memdc, dib: null_mut(), old_bmp: null_mut(), bits: null_mut(), w: 0, h: 0,
                s: 1.0, font: null_mut(), font_s: null_mut(), minimized: false,
                fs: false, saved_rect: std::mem::zeroed(), saved_max: false, base: Vec::new(), ui_a: 1.0, info_t: 0.0,
                files: vec![], fidx: 0, cur_path: None, load_gen: 0, player: None, info: None, err: None,
                playing: true, resume_after_drawer: false, speed_i: SPEED_DEFAULT, next_frame_at: Instant::now(),
                zoom_user: false, scale: 1.0, pan: (0.0, 0.0), ui_visible: true, info_open: false,
                drawer_open: false, drawer_t: 0.0, drawer_scroll: 0.0,
                thumbs: Arc::new(Mutex::new(vec![])), thumb_token: Arc::new(AtomicU64::new(0)), thumbs_started: false,
                btn: [Btn { hover: 0.0, scale: 1.0, vel: 0.0, pressed: false }; NB],
                hit: Hit::None, cell_h: 0.0, down: Down::None, tracking: false,
                lay: Layout::default(), texts: vec![], dirty: true, animating: false, last_tick: Instant::now(),
            }
        }
    }

    fn set_dpi(&mut self, dpi: u32) {
        self.s = dpi as f32 / 96.0;
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font);
                DeleteObject(self.font_s);
            }
            let mk = |px: f32| {
                CreateFontW(
                    -(px * self.s).round() as i32, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _,
                    CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, DEFAULT_PITCH as _, wide("Segoe UI").as_ptr(),
                )
            };
            self.font = mk(14.0);
            self.font_s = mk(10.0);
        }
        self.dirty = true;
    }

    fn ensure_buffer(&mut self, w: i32, h: i32) {
        if w == self.w && h == self.h && !self.dib.is_null() {
            return;
        }
        unsafe {
            if !self.dib.is_null() {
                SelectObject(self.memdc, self.old_bmp);
                DeleteObject(self.dib);
                self.dib = null_mut();
            }
            self.w = w;
            self.h = h;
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
        self.dirty = true;
    }

    // ---------- text helpers ----------
    fn text_w(&self, s: &str, small: bool) -> f32 {
        unsafe {
            SelectObject(self.memdc, if small { self.font_s } else { self.font });
            let ws: Vec<u16> = s.encode_utf16().collect();
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(self.memdc, ws.as_ptr(), ws.len() as i32, &mut sz);
            sz.cx as f32
        }
    }
    fn wrapped_h(&self, s: &str, width: f32) -> f32 {
        unsafe {
            SelectObject(self.memdc, self.font);
            let ws: Vec<u16> = s.encode_utf16().collect();
            let mut rc = RECT { left: 0, top: 0, right: width as i32, bottom: 0 };
            DrawTextW(self.memdc, ws.as_ptr(), ws.len() as i32, &mut rc, DT_WRAP | DT_CALCRECT);
            rc.bottom as f32
        }
    }

    fn cur_name(&self) -> String {
        self.cur_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "GIF Viewer".into())
    }

    fn fit_scale(&self) -> f32 {
        let Some(p) = &self.player else { return 1.0 };
        (self.w as f32 / p.g.w as f32).min(self.h as f32 / p.g.h as f32).min(1.0).max(0.01)
    }
    fn image_rect(&self) -> Option<R> {
        let p = self.player.as_ref()?;
        Some(R::centered(self.w as f32 * 0.5 + self.pan.0, self.h as f32 * 0.5 + self.pan.1, p.g.w as f32 * self.scale, p.g.h as f32 * self.scale))
    }

    // ---------- layout ----------
    fn relayout(&mut self) {
        let s = self.s;
        let (w, h) = (self.w as f32, self.h as f32);
        if !self.zoom_user {
            self.scale = self.fit_scale();
            self.pan = (0.0, 0.0);
        }
        let mut l = Layout::default();
        let mut texts: Vec<TextItem> = Vec::new();
        let (m, ph) = (6.0 * s, 38.0 * s);
        let has = self.player.is_some();
        let slide = 104.0 * s * self.drawer_t;
        let bs = 32.0 * s;

        let wp = R::new(w - m - 98.0 * s, m, 98.0 * s, ph);
        l.pills.push(wp);
        for (i, dx) in [(B_MIN, 19.0), (B_MAX, 49.0), (B_CLOSE, 79.0)] {
            l.btns[i] = R::centered(wp.x + dx * s, wp.cy(), 30.0 * s, 30.0 * s);
            l.active[i] = true;
        }

        l.balpha = [1.0; NB];
        let mut left_ext = m;
        if has {
            let it = self.info_t;
            let e = it * it * (3.0 - 2.0 * it);
            let ip = R::new(m, m, ph, ph);
            let sp = R::new(m + ph + 6.0 * s, m, 134.0 * s, ph);
            let vp = R::new(m, m + ph + 6.0 * s, ph, 111.0 * s);
            let ca = (1.0 - it * 2.5).clamp(0.0, 1.0);
            left_ext = sp.x + sp.w;
            // playback controls (fade out while the panel grows)
            if ca > 0.003 {
                l.fade_pills.push((sp, ca));
                l.fade_pills.push((vp, ca));
                l.btns[B_SLOWER] = R::centered(sp.x + 20.0 * s, sp.cy(), bs, bs);
                l.btns[B_SPEED] = R::centered(sp.x + 67.0 * s, sp.cy(), 54.0 * s, bs);
                l.btns[B_FASTER] = R::centered(sp.x + 114.0 * s, sp.cy(), bs, bs);
                for (i, dy) in [(B_PREV, 21.5), (B_PLAY, 55.5), (B_NEXT, 89.5)] {
                    l.btns[i] = R::centered(vp.cx(), vp.y + dy * s, bs, bs);
                }
                for i in [B_SLOWER, B_SPEED, B_FASTER, B_PREV, B_PLAY, B_NEXT] {
                    l.active[i] = !self.info_open;
                    l.balpha[i] = ca.min(0.998);
                }
                texts.push(TextItem { s: format!("{:.2}x", SPEEDS[self.speed_i]), r: l.btns[B_SPEED], color: C_TEXT, small: false, flags: DT_C, clip: None, alpha: ca });
            }
            // info button -> info panel morph
            l.btns[B_INFO] = ip;
            l.active[B_INFO] = !self.info_open && it < 0.3;
            let mut mr = ip;
            let mut rad = 10.0 * s;
            if let (Some(info), true) = (&self.info, self.info_open || it > 0.001) {
                let pw = 284.0 * s;
                let (vx, vw) = (m + 132.0 * s, 142.0 * s);
                let cal = ((it - 0.5) * 2.2).clamp(0.0, 1.0);
                let mut y = m + 44.0 * s;
                for (lab, val) in &info.rows {
                    let hh = self.wrapped_h(val, vw).max(20.0 * s);
                    if cal > 0.003 {
                        texts.push(TextItem { s: lab.to_string(), r: R::new(m + 12.0 * s, y, 118.0 * s, hh), color: C_TEXT, small: false, flags: DT_WRAP, clip: None, alpha: cal });
                        texts.push(TextItem { s: val.clone(), r: R::new(vx, y, vw, hh), color: C_TEXT, small: false, flags: DT_WRAP, clip: None, alpha: cal });
                    }
                    y += hh + 5.0 * s;
                }
                let panel = R::new(m, m, pw, y - m + 6.0 * s);
                mr = R::new(ip.x + (panel.x - ip.x) * e, ip.y + (panel.y - ip.y) * e, ip.w + (panel.w - ip.w) * e, ip.h + (panel.h - ip.h) * e);
                rad = (10.0 + 2.0 * e) * s;
                if cal > 0.003 {
                    texts.push(TextItem {
                        s: format!("{} attributions", self.cur_name()), r: R::new(m + 40.0 * s, m, pw - 40.0 * s - 44.0 * s, ph),
                        color: C_TEXT, small: false, flags: DT_L, clip: None, alpha: cal,
                    });
                }
                l.btns[B_INFO_CLOSE] = R::centered(m + pw - 22.0 * s, m + ph * 0.5, 30.0 * s, 30.0 * s);
                l.active[B_INFO_CLOSE] = self.info_open && cal > 0.5;
                l.balpha[B_INFO_CLOSE] = cal;
                let (hx, hy) = (m + 21.0 * s, m + ph * 0.5);
                l.info_icon = Some((ip.cx() + (hx - ip.cx()) * e, ip.cy() + (hy - ip.cy()) * e));
                left_ext = left_ext + ((m + pw) - left_ext) * e;
            } else {
                l.info_icon = Some((ip.cx(), ip.cy()));
            }
            l.morph = Some((mr, rad));
            // chips
            let cy = h - 8.0 * s - ph - slide;
            let name_n = self.files.len().max(1);
            let nf = self.player.as_ref().map(|p| p.g.frames.len()).unwrap_or(0);
            let size_t = self.info.as_ref().map(|i| i.size_text.clone()).unwrap_or_default();
            let file_t = format!("File {} out of {}", self.fidx + 1, name_n);
            let file_wide = format!("File {} out of {}", name_n, name_n);
            let cur = self.player.as_ref().map(|p| p.cur.min(nf.saturating_sub(1)) + 1).unwrap_or(0);
            let frame_t = format!("Frame #{}/{}", cur, nf);
            let frame_wide = format!("Frame #{}/{}", nf, nf);
            let pad = 22.0 * s;
            let mut x = m;
            for (t, wide_t) in [(size_t, None), (file_t, Some(file_wide))] {
                let tw = self.text_w(wide_t.as_deref().unwrap_or(&t), false) + pad;
                let r = R::new(x, cy, tw, ph);
                l.pills.push(r);
                texts.push(TextItem { s: t, r, color: C_DIM, small: false, flags: DT_C, clip: None, alpha: 1.0 });
                x += tw + 6.0 * s;
            }
            let fw = self.text_w(&frame_wide, false) + pad;
            let fr = R::new(w - m - fw, cy, fw, ph);
            l.pills.push(fr);
            texts.push(TextItem { s: frame_t, r: fr, color: C_DIM, small: false, flags: DT_C, clip: None, alpha: 1.0 });
            // tab + drawer
            let tab = R::new(w * 0.5 - 50.0 * s, h - slide - 30.0 * s, 100.0 * s, 30.0 * s);
            l.tab = Some(tab);
            l.btns[B_TAB] = tab;
            l.active[B_TAB] = true;
            l.drawer = R::new(m, h - slide, w - 2.0 * m, 98.0 * s);
        }

        // title
        let right_ext = w - wp.x;
        let half = w * 0.5 - left_ext.max(right_ext) - m;
        let tw = (283.0 * s).min(half * 2.0);
        if tw > 80.0 * s {
            let r = R::centered(w * 0.5, m + ph * 0.5, tw, ph);
            l.title = Some(r);
            l.pills.push(r);
            texts.push(TextItem { s: self.cur_name(), r: R::new(r.x + 10.0 * s, r.y, r.w - 20.0 * s, r.h), color: C_TEXT, small: false, flags: DT_C, clip: None, alpha: 1.0 });
        }
        self.lay = l;
        self.texts = texts;
    }

    fn cell_geom(&self) -> (f32, f32, f32, f32) {
        let s = self.s;
        (6.0 * s, 92.0 * s, 88.0 * s, 86.0 * s) // pad, pitch, w, h
    }
    fn max_scroll(&self) -> f32 {
        let n = self.player.as_ref().map(|p| p.g.frames.len()).unwrap_or(0) as f32;
        let (pad, pitch, _, _) = self.cell_geom();
        (pad * 2.0 + n * pitch - 4.0 * self.s - self.lay.drawer.w).max(0.0)
    }
    fn center_cell(&mut self, i: usize) {
        let (pad, pitch, cw, _) = self.cell_geom();
        let target = pad + i as f32 * pitch + cw * 0.5 - self.lay.drawer.w * 0.5;
        self.drawer_scroll = target.clamp(0.0, self.max_scroll());
    }
    fn ensure_cell_visible(&mut self, i: usize) {
        let (pad, pitch, cw, _) = self.cell_geom();
        let x = pad + i as f32 * pitch - self.drawer_scroll;
        if x < 0.0 || x + cw > self.lay.drawer.w {
            self.center_cell(i);
        }
    }

    // ---------- hit testing ----------
    fn hit_test(&self, x: f32, y: f32) -> Hit {
        let img = self.image_rect().map(|r| r.contains(x, y)).unwrap_or(false);
        if !self.ui_visible {
            return if img { Hit::Image } else { Hit::None };
        }
        for i in 0..NB {
            if self.lay.active[i] && self.lay.btns[i].contains(x, y) {
                return Hit::Btn(i);
            }
        }
        if self.drawer_t > 0.01 && self.lay.drawer.contains(x, y) {
            let (pad, pitch, cw, ch) = self.cell_geom();
            let rx = x - self.lay.drawer.x - pad + self.drawer_scroll;
            if rx >= 0.0 && y >= self.lay.drawer.y + 6.0 * self.s && y < self.lay.drawer.y + 6.0 * self.s + ch {
                let i = (rx / pitch) as usize;
                let n = self.player.as_ref().map(|p| p.g.frames.len()).unwrap_or(0);
                if i < n && rx - i as f32 * pitch < cw {
                    return Hit::Cell(i);
                }
            }
            return Hit::Ui;
        }
        if self.lay.pills.iter().any(|r| r.contains(x, y)) || self.lay.fade_pills.iter().any(|(r, _)| r.contains(x, y)) || self.lay.morph.map(|(r, _)| r.contains(x, y)).unwrap_or(false) {
            return Hit::Ui;
        }
        if img { Hit::Image } else { Hit::None }
    }

    // ---------- playback ----------
    fn schedule(&mut self, now: Instant) {
        if let Some(p) = &self.player {
            let d = p.g.frames[p.cur.min(p.g.frames.len() - 1)].delay as f32 / SPEEDS[self.speed_i];
            self.next_frame_at = now + Duration::from_secs_f32(d / 1000.0);
        }
    }
    fn set_playing(&mut self, v: bool) {
        self.playing = v;
        if v {
            self.schedule(Instant::now());
        }
        self.dirty = true;
    }
    fn step(&mut self, dir: isize) {
        self.resume_after_drawer = false;
        self.playing = false;
        let Some(p) = &mut self.player else { return };
        let n = p.g.frames.len() as isize;
        let t = (p.cur as isize + dir).rem_euclid(n) as usize;
        p.seek(t);
        if self.drawer_open {
            self.ensure_cell_visible(t);
        }
        self.dirty = true;
    }
    fn toggle_drawer(&mut self) {
        if self.player.is_none() {
            return;
        }
        self.drawer_open = !self.drawer_open;
        if self.drawer_open {
            self.resume_after_drawer = self.playing;
            self.playing = false;
            self.start_thumbs();
            self.relayout();
            let c = self.player.as_ref().map(|p| p.cur).unwrap_or(0);
            self.center_cell(c);
        } else if self.resume_after_drawer {
            self.resume_after_drawer = false;
            self.set_playing(true);
        }
        self.dirty = true;
    }

    fn start_thumbs(&mut self) {
        if self.thumbs_started {
            return;
        }
        let Some(p) = &self.player else { return };
        self.thumbs_started = true;
        let g = p.g.clone();
        let n = g.frames.len();
        let store: ThumbStore = Arc::new(Mutex::new((0..n).map(|_| None).collect()));
        self.thumbs = store.clone();
        let my = self.thumb_token.fetch_add(1, Ordering::SeqCst) + 1;
        let token = self.thumb_token.clone();
        // thumbnail size budget (~48MB total)
        let mut k = (120.0 / g.w as f32).min(112.0 / g.h as f32).min(1.0);
        let area = g.w as f32 * g.h as f32 * k * k * 4.0 * n as f32;
        if area > 48e6 {
            k *= (48e6 / area).sqrt();
        }
        let tw = ((g.w as f32 * k).round() as usize).max(1);
        let th = ((g.h as f32 * k).round() as usize).max(1);
        let hw = self.hwnd as usize;
        std::thread::spawn(move || {
            let mut p = Player::new(g.clone(), false);
            for i in 0..n {
                if token.load(Ordering::SeqCst) != my {
                    return;
                }
                p.advance();
                let px = box_scale(&p.canvas, g.w, g.h, tw, th);
                if let Ok(mut st) = store.lock() {
                    st[i] = Some(Thumb { w: tw, h: th, px });
                }
                if i % 4 == 3 || i + 1 == n {
                    unsafe { PostMessageW(hw as HWND, WM_THUMB, 0, 0) };
                }
            }
        });
    }

    // ---------- files ----------
    fn open(&mut self, path: PathBuf) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Some(dir) = abs.parent() {
            self.files = list_gifs(dir);
        }
        let name = abs.file_name().map(|n| n.to_ascii_lowercase_lossy());
        self.fidx = self.files.iter().position(|p| p.file_name().map(|n| n.to_ascii_lowercase_lossy()) == name).unwrap_or_else(|| {
            self.files.push(abs.clone());
            self.files.len() - 1
        });
        self.start_load(abs);
    }

    fn start_load(&mut self, path: PathBuf) {
        self.load_gen += 1;
        let gen = self.load_gen;
        self.cur_path = Some(path.clone());
        self.err = None;
        let title = wide(&format!("{} - GIF Viewer", self.cur_name()));
        unsafe { SetWindowTextW(self.hwnd, title.as_ptr()) };
        let hw = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = load_gif(&path);
            let b = Box::new(Loaded { gen, path, res });
            unsafe { PostMessageW(hw as HWND, WM_LOADED, 0, Box::into_raw(b) as isize) };
        });
        self.dirty = true;
    }

    fn navigate(&mut self, dir: isize) {
        let Some(cur) = self.cur_path.clone() else { return };
        if let Some(d) = cur.parent() {
            self.files = list_gifs(d);
        }
        let name = cur.file_name().map(|n| n.to_ascii_lowercase_lossy());
        let at = self.files.iter().position(|p| p.file_name().map(|n| n.to_ascii_lowercase_lossy()) == name);
        let n = self.files.len() as isize;
        if n == 0 {
            return;
        }
        let i = match at {
            Some(i) => (i as isize + dir).rem_euclid(n) as usize,
            None => 0,
        };
        self.fidx = i;
        let p = self.files[i].clone();
        self.start_load(p);
    }

    fn on_loaded(&mut self, b: Loaded) {
        if b.gen != self.load_gen {
            return;
        }
        self.thumb_token.fetch_add(1, Ordering::SeqCst);
        self.thumbs_started = false;
        *self.thumbs.lock().unwrap() = vec![];
        self.zoom_user = false;
        self.drawer_scroll = 0.0;
        match b.res {
            Ok(g) => {
                let meta = std::fs::metadata(&b.path).ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let info = InfoData {
                    size_text: fmt_size(size),
                    rows: vec![
                        ("File size", fmt_size(size)),
                        ("Frames", g.frames.len().to_string()),
                        ("Directory", b.path.to_string_lossy().into_owned()),
                        ("Dimensions", format!("{} x {}", g.w, g.h)),
                        ("Bit depth", g.depth.to_string()),
                        ("Date created", fmt_time(meta.as_ref().map(|m| m.created()).unwrap_or(Err(std::io::ErrorKind::Other.into())))),
                        ("Date modified", fmt_time(meta.as_ref().map(|m| m.modified()).unwrap_or(Err(std::io::ErrorKind::Other.into())))),
                    ],
                };
                let mut p = Player::new(Arc::new(g), true);
                p.advance();
                self.player = Some(p);
                self.info = Some(info);
                self.playing = !self.drawer_open;
                self.resume_after_drawer = false;
                self.schedule(Instant::now());
                if self.drawer_open {
                    self.start_thumbs();
                }
            }
            Err(e) => {
                self.player = None;
                self.info = None;
                self.info_open = false;
                self.drawer_open = false;
                self.err = Some(format!("Couldn't open this GIF\n{}", e));
            }
        }
        self.dirty = true;
    }

    // ---------- tick ----------
    fn tick(&mut self, now: Instant) {
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        if self.minimized {
            return;
        }
        if self.playing {
            if let Some(p) = &mut self.player {
                if p.g.frames.len() > 1 {
                    let mut n = 0;
                    while now >= self.next_frame_at && n < 3 {
                        p.advance();
                        let d = p.g.frames[p.cur].delay as f32 / SPEEDS[self.speed_i];
                        self.next_frame_at += Duration::from_secs_f32(d / 1000.0);
                        n += 1;
                        self.dirty = true;
                    }
                    if n == 3 {
                        self.next_frame_at = now;
                    }
                }
            }
        }
        let mut anim = false;
        for i in 0..NB {
            let hov = (self.hit == Hit::Btn(i)) as i32 as f32;
            let b = &mut self.btn[i];
            let d = hov - b.hover;
            if d != 0.0 {
                b.hover += d * (1.0 - (-dt * 24.0).exp());
                if (hov - b.hover).abs() < 0.01 {
                    b.hover = hov;
                }
                anim = true;
            }
            let target = if b.pressed { 0.86 } else { 1.0 };
            if (target - b.scale).abs() > 0.001 || b.vel.abs() > 0.02 {
                let steps = ((dt / 0.004).ceil() as i32).max(1);
                let hstep = dt / steps as f32;
                for _ in 0..steps {
                    let a = 650.0 * (target - b.scale) - 26.0 * b.vel;
                    b.vel += a * hstep;
                    b.scale += b.vel * hstep;
                }
                anim = true;
            } else {
                b.scale = target;
                b.vel = 0.0;
            }
        }
        let ct = matches!(self.hit, Hit::Cell(_)) as i32 as f32;
        if (ct - self.cell_h).abs() > 0.0 {
            self.cell_h += (ct - self.cell_h) * (1.0 - (-dt * 24.0).exp());
            if (ct - self.cell_h).abs() < 0.01 {
                self.cell_h = ct;
            }
            anim = true;
        }
        let ut = if self.ui_visible { 1.0 } else { 0.0 };
        if self.ui_a != ut {
            self.ui_a += (ut - self.ui_a) * (1.0 - (-dt * 13.0).exp());
            if (ut - self.ui_a).abs() < 0.004 {
                self.ui_a = ut;
            }
            anim = true;
        }
        let it_t = if self.info_open && self.info.is_some() { 1.0 } else { 0.0 };
        if self.info_t != it_t {
            self.info_t += (it_t - self.info_t) * (1.0 - (-dt * 12.0).exp());
            if (it_t - self.info_t).abs() < 0.002 {
                self.info_t = it_t;
            }
            anim = true;
        }
        let tt = if self.drawer_open { 1.0 } else { 0.0 };
        if self.drawer_t != tt {
            self.drawer_t += (tt - self.drawer_t) * (1.0 - (-dt * 14.0).exp());
            if (tt - self.drawer_t).abs() < 0.002 {
                self.drawer_t = tt;
            }
            anim = true;
        }
        self.animating = anim;
        if anim {
            self.dirty = true;
        }
    }

    /// ms until the next thing needs to happen; None = sleep until a message arrives
    fn next_wake(&self, now: Instant) -> Option<u32> {
        if self.minimized {
            return None;
        }
        let mut best: Option<Duration> = None;
        if self.animating {
            best = Some(Duration::from_millis(8));
        }
        if self.playing && self.player.as_ref().map(|p| p.g.frames.len() > 1).unwrap_or(false) {
            let d = self.next_frame_at.saturating_duration_since(now);
            best = Some(best.map_or(d, |b| b.min(d)));
        }
        best.map(|d| ((d.as_micros() + 999) / 1000) as u32)
    }

    // ---------- render ----------
    fn draw_frame(&mut self) {
        if self.w <= 0 || self.h <= 0 || self.bits.is_null() {
            return;
        }
        self.relayout();
        let s = self.s;
        let n = (self.w * self.h) as usize;
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
        let mut cv = Canvas::new(px, self.w, self.h);
        cv.fill(C_BG);
        if let (Some(p), Some(r)) = (&self.player, self.image_rect()) {
            cv.image(&p.canvas, p.g.w, p.g.h, r);
        }
        let mut dyn_texts: Vec<TextItem> = Vec::new();
        let ua = self.ui_a;
        let draw_ui = ua > 0.003;
        let fading = ua < 0.997;
        if draw_ui && fading {
            self.base.clear();
            self.base.extend_from_slice(cv.px);
        }
        if draw_ui {
            // drawer first (tab + chips sit above it)
            if self.drawer_t > 0.001 {
                let d = self.lay.drawer;
                cv.rrect(R::new(d.x, d.y, d.w, d.h + 40.0 * s), 12.0 * s, C_PILL, 1.0);
                cv.clip = (d.x as i32, d.y.max(0.0) as i32, (d.x + d.w) as i32, (d.y + d.h) as i32);
                let (pad, pitch, cw, ch) = self.cell_geom();
                let n_f = self.player.as_ref().map(|p| p.g.frames.len()).unwrap_or(0);
                let cur = self.player.as_ref().map(|p| p.cur).unwrap_or(usize::MAX);
                let g = self.player.as_ref().map(|p| p.g.clone());
                let store = self.thumbs.lock().ok();
                let first = ((self.drawer_scroll - pad) / pitch).floor().max(0.0) as usize;
                for i in first..n_f {
                    let x = d.x + pad + i as f32 * pitch - self.drawer_scroll;
                    if x > d.x + d.w {
                        break;
                    }
                    let cell = R::new(x, d.y + 6.0 * s, cw, ch);
                    cv.rrect(cell, 8.0 * s, C_CELL, 1.0);
                    if let (Some(st), Some(g)) = (&store, &g) {
                        if let Some(Some(t)) = st.get(i) {
                            let inner = R::new(cell.x + 4.0 * s, cell.y + 4.0 * s, cell.w - 8.0 * s, cell.h - 8.0 * s);
                            let k = (inner.w / g.w as f32).min(inner.h / g.h as f32);
                            let dr = R::centered(cell.cx(), cell.cy(), g.w as f32 * k, g.h as f32 * k);
                            cv.image(&t.px, t.w, t.h, dr);
                        }
                    }
                    if i == cur {
                        cv.outline(cell, 8.0 * s, 1.6 * s, C_WHITE, 0.8);
                    } else if self.hit == Hit::Cell(i) {
                        cv.outline(cell, 8.0 * s, 1.5 * s, C_WHITE, 0.38 * self.cell_h);
                    }
                    dyn_texts.push(TextItem { s: format!("#{}", i + 1), r: R::new(cell.x + 6.0 * s, cell.y + 3.0 * s, 40.0 * s, 14.0 * s), color: 0x9a9a9a, small: true, flags: DT_L, clip: Some(d), alpha: 1.0 });
                }
                cv.clip = (0, 0, self.w, self.h);
            }
            // pills
            for r in &self.lay.pills {
                cv.rrect(*r, 10.0 * s, C_PILL, 1.0);
            }
            for (r, a) in &self.lay.fade_pills {
                cv.rrect(*r, 10.0 * s, C_PILL, *a);
            }
            if let Some((r, rad)) = self.lay.morph {
                cv.rrect(r, rad, C_PILL, 1.0);
            }
            if let Some(t) = self.lay.tab {
                cv.rrect(R::new(t.x, t.y, t.w, t.h + 20.0 * s), 10.0 * s, C_PILL, 1.0);
                // six dots (3 x 2)
                for row in 0..2 {
                    for col in 0..3 {
                        cv.rrect(R::centered(t.cx() + (col as f32 - 1.0) * 8.5 * s, t.y + (11.5 + row as f32 * 8.0) * s, 4.0 * s, 4.0 * s), 2.0 * s, 0x777777, 1.0);
                    }
                }
            }
            if let Some((x, y)) = self.lay.info_icon {
                let k = if self.info_t < 0.001 { self.btn[B_INFO].scale } else { 1.0 };
                cv.icon(I_INFO, x, y, 26.0 * s * k, C_ICON, 1.0);
            }
            // buttons: icons + hover outline
            for i in 0..NB {
                if !self.lay.active[i] && self.lay.balpha[i] >= 0.999 {
                    continue;
                }
                let b = self.btn[i];
                let r = self.lay.btns[i];
                let ic = match i {
                    B_SLOWER => Some((I_REWIND, 26.0)),
                    B_FASTER => Some((I_FF, 26.0)),
                    B_PREV => Some((I_SKIPB, 26.0)),
                    B_PLAY => Some((if self.playing { I_PAUSE } else { I_PLAY }, 26.0)),
                    B_NEXT => Some((I_SKIPF, 26.0)),
                    B_MIN => Some((I_MIN, 22.0)),
                    B_MAX => Some((if unsafe { IsZoomed(self.hwnd) } != 0 || self.fs { I_RESTORE } else { I_SQUARE }, 20.0)),
                    B_CLOSE | B_INFO_CLOSE => Some((I_X, 22.0)),
                    _ => None,
                };
                if let Some((id, sz)) = ic {
                    cv.icon(id, r.cx(), r.cy(), sz * s * b.scale, C_ICON, self.lay.balpha[i]);
                }
                if b.hover > 0.01 {
                    let o = r.scaled(b.scale);
                    if i == B_TAB {
                        cv.clip = (o.x as i32 - 1, o.y as i32 - 1, (o.x + o.w) as i32 + 1, (o.y + o.h) as i32);
                        cv.outline(R::new(o.x, o.y, o.w, o.h + 20.0 * s), 10.0 * s, 1.5 * s, C_WHITE, 0.38 * b.hover);
                        cv.clip = (0, 0, self.w, self.h);
                    } else {
                        let rad = if i == B_INFO { 10.0 } else { 8.0 } * s;
                        cv.outline(o, rad, 1.5 * s, C_WHITE, 0.38 * b.hover * self.lay.balpha[i]);
                    }
                }
            }
        }
        // text pass (UI)
        if draw_ui {
            unsafe {
                SetBkMode(self.memdc, TRANSPARENT as _);
                for t in self.texts.iter().chain(dyn_texts.iter()) {
                    self.draw_text_item(t);
                }
                GdiFlush();
            }
            // cross-fade the whole UI layer against the plain scene
            if fading {
                let a = (ua * 256.0) as i32;
                let px = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
                for (d, b) in px.iter_mut().zip(self.base.iter()) {
                    if *d == *b {
                        continue;
                    }
                    let mix = |sh: u32| -> u32 {
                        let x = ((*b >> sh) & 255) as i32;
                        let y = ((*d >> sh) & 255) as i32;
                        (x + (((y - x) * a) >> 8)) as u32
                    };
                    *d = 0xFF00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0);
                }
            }
        }
        // empty / error state (not part of the UI layer)
        if self.player.is_none() {
            let msg = self.err.clone().unwrap_or_else(|| if self.cur_path.is_some() { "Loading…".into() } else { "Drop a GIF here".into() });
            let c = R::new(0.0, self.h as f32 * 0.5 - 40.0 * s, self.w as f32, 80.0 * s);
            let t = TextItem { s: msg, r: c, color: C_DIM, small: false, flags: DT_CENTER | DT_VCENTER | DT_NOPREFIX, clip: None, alpha: 1.0 };
            unsafe {
                self.draw_text_item(&t);
                GdiFlush();
            }
        }
        // keep the DWM-extended top row opaque
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
        for p in px[..self.w as usize].iter_mut() {
            *p |= 0xFF00_0000;
        }
        self.dirty = false;
    }

    unsafe fn draw_text_item(&self, t: &TextItem) {
        if t.alpha <= 0.01 {
            return;
        }
        SelectObject(self.memdc, if t.small { self.font_s } else { self.font });
        SetTextColor(self.memdc, cref(t.color));
        let ws: Vec<u16> = t.s.encode_utf16().collect();
        let mut rc = mk_rect(t.r);
        let fade = t.alpha < 0.995;
        let (x0, y0, x1, y1) = (rc.left.max(0), rc.top.max(0), rc.right.min(self.w), rc.bottom.min(self.h));
        let mut before: Vec<u32> = Vec::new();
        if fade {
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            GdiFlush();
            let px = std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize);
            for y in y0..y1 {
                before.extend_from_slice(&px[(y * self.w + x0) as usize..(y * self.w + x1) as usize]);
            }
        }
        let saved = if let Some(c) = t.clip {
            let sv = SaveDC(self.memdc);
            let cr = mk_rect(c);
            IntersectClipRect(self.memdc, cr.left, cr.top, cr.right, cr.bottom);
            sv
        } else {
            0
        };
        DrawTextW(self.memdc, ws.as_ptr(), ws.len() as i32, &mut rc, t.flags);
        if saved != 0 {
            RestoreDC(self.memdc, saved);
        }
        if fade {
            GdiFlush();
            let px = std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize);
            let a = (t.alpha * 256.0) as i32;
            let rw = (x1 - x0) as usize;
            for (ry, y) in (y0..y1).enumerate() {
                for rx in 0..rw {
                    let b = before[ry * rw + rx];
                    let d = &mut px[(y * self.w) as usize + x0 as usize + rx];
                    if *d == b {
                        continue;
                    }
                    let mix = |sh: u32| -> u32 {
                        let p = ((b >> sh) & 255) as i32;
                        let q = ((*d >> sh) & 255) as i32;
                        (p + (((q - p) * a) >> 8)) as u32
                    };
                    *d = 0xFF00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0);
                }
            }
        }
    }

    fn present(&self, hdc: HDC) {
        if !self.dib.is_null() {
            unsafe { BitBlt(hdc, 0, 0, self.w, self.h, self.memdc, 0, 0, SRCCOPY) };
        }
    }

    fn render_now(&mut self) {
        if self.minimized || self.hwnd.is_null() {
            return;
        }
        self.draw_frame();
        unsafe {
            let dc = GetDC(self.hwnd);
            self.present(dc);
            ReleaseDC(self.hwnd, dc);
        }
    }

    // ---------- input ----------
    fn action(&mut self, i: usize) {
        match i {
            B_INFO => self.info_open = true,
            B_INFO_CLOSE => self.info_open = false,
            B_SLOWER => self.speed_i = self.speed_i.saturating_sub(1),
            B_FASTER => self.speed_i = (self.speed_i + 1).min(SPEEDS.len() - 1),
            B_SPEED => self.speed_i = SPEED_DEFAULT,
            B_PREV => self.step(-1),
            B_NEXT => self.step(1),
            B_PLAY => {
                self.resume_after_drawer = false;
                let v = !self.playing;
                self.set_playing(v);
            }
            B_MIN => unsafe {
                ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            B_MAX => {
                if self.fs {
                    self.toggle_fullscreen();
                } else {
                    unsafe { ShowWindow(self.hwnd, if IsZoomed(self.hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE }) };
                }
            }
            B_CLOSE => unsafe {
                PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
            },
            B_TAB => self.toggle_drawer(),
            _ => {}
        }
        self.dirty = true;
    }

    fn on_move(&mut self, x: f32, y: f32, btns: usize) {
        let left_down = btns & 1 != 0;
        self.relayout();
        if !self.tracking {
            self.tracking = true;
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            unsafe { TrackMouseEvent(&mut t) };
        }
        let h = self.hit_test(x, y);
        if h != self.hit {
            if matches!(h, Hit::Cell(_)) {
                self.cell_h = 0.0;
            }
            self.hit = h;
            self.dirty = true;
            self.animating = true;
        }
        let mut start_drag = false;
        match &mut self.down {
            Down::Pan { lx, ly } => {
                if btns & (2 | 0x10) != 0 {
                    self.pan.0 += x - *lx;
                    self.pan.1 += y - *ly;
                    *lx = x;
                    *ly = y;
                    self.dirty = true;
                }
            }
            Down::Btn(i) => {
                let p = h == Hit::Btn(*i);
                if self.btn[*i].pressed != p {
                    self.btn[*i].pressed = p;
                    self.animating = true;
                }
            }
            Down::Ui { x: sx, y: sy } => {
                if left_down && ((x - *sx).abs() > 4.0 || (y - *sy).abs() > 4.0) {
                    start_drag = true;
                }
            }
            Down::Image { x: sx, y: sy, lx, ly, on_img, panning } => {
                if left_down {
                    if *panning {
                        self.pan.0 += x - *lx;
                        self.pan.1 += y - *ly;
                        *lx = x;
                        *ly = y;
                        self.dirty = true;
                    } else if (x - *sx).abs() > 4.0 || (y - *sy).abs() > 4.0 {
                        let pannable = self.player.as_ref().map(|p| (p.g.w as f32 * self.scale > self.w as f32 + 0.5) || (p.g.h as f32 * self.scale > self.h as f32 + 0.5)).unwrap_or(false);
                        if *on_img && pannable {
                            *panning = true;
                            *lx = x;
                            *ly = y;
                        } else {
                            start_drag = true;
                        }
                    }
                }
            }
            _ => {}
        }
        self.clamp_pan();
        if start_drag {
            self.down = Down::None;
            unsafe {
                ReleaseCapture();
                let mut p = POINT { x: 0, y: 0 };
                GetCursorPos(&mut p);
                SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, ((p.y as u32 as isize) << 16) | (p.x as u32 & 0xFFFF) as isize);
            }
        }
    }

    fn clamp_pan(&mut self) {
        if !self.zoom_user {
            return;
        }
        if let Some(p) = &self.player {
            let s = self.s;
            let mx = (self.w as f32 + p.g.w as f32 * self.scale) * 0.5 - 48.0 * s;
            let my = (self.h as f32 + p.g.h as f32 * self.scale) * 0.5 - 48.0 * s;
            self.pan.0 = self.pan.0.clamp(-mx.max(0.0), mx.max(0.0));
            self.pan.1 = self.pan.1.clamp(-my.max(0.0), my.max(0.0));
        }
    }

    fn on_pan_down(&mut self, x: f32, y: f32) {
        if !matches!(self.down, Down::None) || self.player.is_none() {
            return;
        }
        self.relayout();
        if matches!(self.hit_test(x, y), Hit::Btn(_) | Hit::Cell(_)) {
            return;
        }
        self.zoom_user = true; // keep the current scale, stop auto-fit
        self.down = Down::Pan { lx: x, ly: y };
        unsafe { SetCapture(self.hwnd) };
    }

    fn on_pan_up(&mut self) {
        if matches!(self.down, Down::Pan { .. }) {
            self.down = Down::None;
            unsafe { ReleaseCapture() };
        }
    }

    fn toggle_fullscreen(&mut self) {
        unsafe {
            let hwnd = self.hwnd;
            if !self.fs {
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
                self.fs = true;
                set_corners(hwnd, false);
                let r = mi.rcMonitor;
                SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED);
            } else {
                self.fs = false;
                set_corners(hwnd, true);
                let r = self.saved_rect;
                SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED);
                if self.saved_max {
                    ShowWindow(hwnd, SW_MAXIMIZE);
                }
            }
        }
        self.dirty = true;
    }

    fn on_down(&mut self, x: f32, y: f32) {
        self.relayout();
        let h = self.hit_test(x, y);
        self.hit = h;
        match h {
            Hit::Btn(i) => {
                self.down = Down::Btn(i);
                self.btn[i].pressed = true;
            }
            Hit::Cell(i) => self.down = Down::Cell(i),
            Hit::Ui => self.down = Down::Ui { x, y },
            Hit::Image | Hit::None => self.down = Down::Image { x, y, lx: x, ly: y, on_img: h == Hit::Image, panning: false },
        }
        unsafe { SetCapture(self.hwnd) };
        self.animating = true;
        self.dirty = true;
    }

    fn on_up(&mut self, x: f32, y: f32) {
        // read the press state first: ReleaseCapture() synchronously sends WM_CAPTURECHANGED
        let d = self.down;
        self.down = Down::None;
        unsafe { ReleaseCapture() };
        self.relayout();
        let h = self.hit_test(x, y);
        match d {
            Down::Btn(i) => {
                self.btn[i].pressed = false;
                if h == Hit::Btn(i) {
                    self.action(i);
                }
            }
            Down::Cell(i) => {
                if h == Hit::Cell(i) {
                    self.resume_after_drawer = false;
                    self.playing = false;
                    if let Some(p) = &mut self.player {
                        p.seek(i);
                    }
                }
            }
            Down::Image { x: sx, y: sy, on_img, panning, .. } => {
                if on_img && !panning && (x - sx).abs() <= 4.0 && (y - sy).abs() <= 4.0 {
                    self.ui_visible = !self.ui_visible;
                    if !self.ui_visible {
                        self.hit = Hit::None;
                    }
                }
            }
            _ => {}
        }
        self.hit = h;
        self.animating = true;
        self.dirty = true;
    }

    fn on_wheel(&mut self, x: f32, y: f32, delta: i16) {
        self.relayout();
        let notches = delta as f32 / 120.0;
        if self.ui_visible && self.drawer_t > 0.5 && self.lay.drawer.contains(x, y) {
            let (_, pitch, _, _) = self.cell_geom();
            self.drawer_scroll = (self.drawer_scroll - notches * pitch * 1.5).clamp(0.0, self.max_scroll());
            self.dirty = true;
            return;
        }
        let Some(p) = &self.player else { return };
        let _ = p;
        let old = self.scale;
        let new = (old * 1.1f32.powf(notches)).clamp(0.02, 64.0);
        let (cx, cy) = (self.w as f32 * 0.5, self.h as f32 * 0.5);
        let (ux, uy) = ((x - cx - self.pan.0) / old, (y - cy - self.pan.1) / old);
        self.pan = (x - cx - ux * new, y - cy - uy * new);
        self.scale = new;
        self.zoom_user = true;
        self.dirty = true;
    }

    fn on_key(&mut self, vk: u32) {
        match vk {
            x if x == VK_LEFT as u32 => self.navigate(-1),
            x if x == VK_RIGHT as u32 => self.navigate(1),
            x if x == VK_SPACE as u32 => {
                if self.player.is_some() {
                    self.action(B_PLAY)
                }
            }
            x if x == VK_F11 as u32 => self.toggle_fullscreen(),
            x if x == VK_ESCAPE as u32 => {
                if self.info_open {
                    self.info_open = false;
                } else if self.drawer_open {
                    self.toggle_drawer();
                } else if self.fs {
                    self.toggle_fullscreen();
                }
            }
            0x30 | 0x60 => {
                self.zoom_user = false;
            }
            _ => {}
        }
        self.dirty = true;
    }
}

trait LowerName {
    fn to_ascii_lowercase_lossy(&self) -> String;
}
impl LowerName for std::ffi::OsStr {
    fn to_ascii_lowercase_lossy(&self) -> String {
        self.to_string_lossy().to_lowercase()
    }
}

fn app() -> &'static mut App {
    unsafe { &mut *APP }
}

fn xy(lp: LPARAM) -> (f32, f32) {
    ((lp & 0xFFFF) as u16 as i16 as f32, ((lp >> 16) & 0xFFFF) as u16 as i16 as f32)
}

static mut TRACE: [(u32, isize); 48] = [(0, 0); 48];
static mut TRACE_N: usize = 0;
static mut NCCREATE_ERR: u32 = 0;
static mut E2: u32 = 0;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = wndproc_inner(hwnd, msg, wp, lp);
    if TRACE_N < 48 {
        TRACE[TRACE_N] = (msg, r);
        TRACE_N += 1;
    }
    r
}

unsafe extern "system" fn wndproc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if APP.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let a = app();
    if a.hwnd.is_null() {
        a.hwnd = hwnd;
    }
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
            if IsZoomed(hwnd) == 0 && !a.fs {
                let b = (5.0 * a.s) as i32;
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
            if a.ui_visible && (y as f32) < 50.0 * a.s {
                a.relayout();
                let h = a.hit_test(x as f32, y as f32);
                if !matches!(h, Hit::Btn(_)) {
                    return HTCAPTION as LRESULT;
                }
            }
            HTCLIENT as LRESULT
        }
        WM_NCACTIVATE => DefWindowProcW(hwnd, msg, wp, -1),
        WM_GETMINMAXINFO => {
            let mm = lp as *mut MINMAXINFO;
            (*mm).ptMinTrackSize = POINT { x: (520.0 * a.s) as i32, y: (300.0 * a.s) as i32 };
            (*mm).ptMaxTrackSize = POINT { x: 16384, y: 16384 };
            0
        }
        WM_SIZE => {
            a.minimized = wp as u32 == SIZE_MINIMIZED;
            if !a.minimized {
                let (w, h) = ((lp & 0xFFFF) as i32, ((lp >> 16) & 0xFFFF) as i32);
                a.ensure_buffer(w, h);
                a.render_now();
            }
            0
        }
        WM_DPICHANGED => {
            a.set_dpi((wp & 0xFFFF) as u32);
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if a.dirty {
                a.draw_frame();
            }
            a.present(dc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            a.on_move(x, y, wp);
            0
        }
        WM_MOUSELEAVE => {
            a.tracking = false;
            if matches!(a.down, Down::None) {
                a.hit = Hit::None;
                a.animating = true;
                a.dirty = true;
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            a.on_down(x, y);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = xy(lp);
            a.on_up(x, y);
            0
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let (x, y) = xy(lp);
            a.on_pan_down(x, y);
            0
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            a.on_pan_up();
            0
        }
        WM_CAPTURECHANGED => {
            if let Down::Btn(i) = a.down {
                a.btn[i].pressed = false;
            }
            a.down = Down::None;
            0
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: (lp & 0xFFFF) as u16 as i16 as i32, y: ((lp >> 16) & 0xFFFF) as u16 as i16 as i32 };
            ScreenToClient(hwnd, &mut p);
            a.on_wheel(p.x as f32, p.y as f32, ((wp >> 16) & 0xFFFF) as u16 as i16);
            0
        }
        WM_KEYDOWN => {
            a.on_key(wp as u32);
            0
        }
        WM_DROPFILES => {
            let hd = wp as HDROP;
            let mut buf = [0u16; 1024];
            let n = DragQueryFileW(hd, 0, buf.as_mut_ptr(), 1024) as usize;
            DragFinish(hd);
            if n > 0 {
                a.open(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
            }
            0
        }
        WM_LOADED => {
            let b = Box::from_raw(lp as *mut Loaded);
            a.on_loaded(*b);
            0
        }
        WM_THUMB => {
            if a.drawer_open {
                a.dirty = true;
            }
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
            a.tick(Instant::now());
            if a.dirty {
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

fn set_corners(hwnd: HWND, round: bool) {
    let v: i32 = if round { 2 } else { 1 }; // DWMWCP_ROUND / DWMWCP_DONOTROUND
    let border: u32 = if round { 0x00383838 } else { 0xFFFF_FFFE }; // DWMWA_COLOR_NONE when fullscreen
    unsafe {
        DwmSetWindowAttribute(hwnd, 33, &v as *const _ as *const _, 4);
        DwmSetWindowAttribute(hwnd, 34, &border as *const _ as *const _, 4);
    }
}

fn msgbox(t: &str) {
    unsafe { MessageBoxW(null_mut(), wide(t).as_ptr(), wide("GIF Viewer").as_ptr(), MB_OK | MB_ICONERROR) };
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        msgbox(&format!("GIF Viewer crashed:\n{}", info));
    }));
    unsafe {
        timeBeginPeriod(1);
        let app_box = Box::new(App::new());
        APP = Box::into_raw(app_box);
        let a = app();
        let dpi = GetDpiForSystem();
        a.set_dpi(dpi);

        let hinst = GetModuleHandleW(null());
        let cls = wide("RustGifViewer");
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

        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let ww = ((876.0 * a.s) as i32).min(sw * 9 / 10);
        let wh = ((552.0 * a.s) as i32).min(sh * 9 / 10);
        let title = wide("GIF Viewer");
        let mut hwnd = CreateWindowExW(
            WS_EX_APPWINDOW, cls.as_ptr(), title.as_ptr(),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
            (sw - ww) / 2, (sh - wh) / 2, ww, wh, null_mut(), null_mut(), hinst, null(),
        );
        if hwnd.is_null() {
            let e1 = GetLastError();
            TRACE_N = 0;
            a.hwnd = null_mut();
            // fallback: plain overlapped window, frame stripped afterwards
            hwnd = CreateWindowExW(
                WS_EX_APPWINDOW, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW,
                (sw - ww) / 2, (sh - wh) / 2, ww, wh, null_mut(), null_mut(), hinst, null(),
            );
            if hwnd.is_null() {
                E2 = GetLastError();
                TRACE_N = 0;
                let cls2 = wide("RustGifViewerMin");
                let mut wc2: WNDCLASSW = std::mem::zeroed();
                wc2.lpfnWndProc = Some(wndproc);
                wc2.hInstance = hinst;
                wc2.lpszClassName = cls2.as_ptr();
                wc2.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
                RegisterClassW(&wc2);
                hwnd = CreateWindowExW(0, cls2.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, 100, 100, ww, wh, null_mut(), null_mut(), hinst, null());
                if !hwnd.is_null() {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU) as isize);
                }
            }
            if hwnd.is_null() {
                let e3 = GetLastError();
                let mut t = format!("CreateWindowExW failed (errors {} / {} / {}), NCCREATE default err {}\nmessages (msg=result):", e1, E2, e3, NCCREATE_ERR);
                for i in 0..TRACE_N.min(48) {
                    t += &format!("\n{:#06x}={}", TRACE[i].0, TRACE[i].1);
                }
                msgbox(&t);
                return;
            }
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_VISIBLE) as isize & !(WS_VISIBLE as isize));
        }
        a.hwnd = hwnd;
        set_corners(hwnd, true);
        let border: u32 = 0x00383838;
        DwmSetWindowAttribute(hwnd, 34, &border as *const _ as *const _, 4);
        let mg = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        DwmExtendFrameIntoClientArea(hwnd, &mg);
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        DragAcceptFiles(hwnd, 1);

        if let Some(p) = std::env::args_os().nth(1) {
            a.open(PathBuf::from(p));
        }
        ShowWindow(hwnd, SW_SHOW);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        a.ensure_buffer(rc.right, rc.bottom);
        a.render_now();
        a.last_tick = Instant::now();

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
            a.tick(now);
            if a.dirty {
                a.render_now();
            }
            let wait = a.next_wake(now).unwrap_or(0xFFFF_FFFFu32);
            MsgWaitForMultipleObjects(0, null(), 0, wait, QS_ALLINPUT);
        }
    }
}
