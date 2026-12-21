//! Platform-independent application core: state, layout, animation, input and drawing into a pixel buffer.
#![allow(clippy::too_many_arguments)]
use crate::gfx::*;
use crate::audio::Audio;
use crate::gifdata::*;
use crate::media::{self, Media, Still};
use crate::update::{self, Release};
use crate::video::{VFrame, VMsg, VideoHandle};
use crate::text::*;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const APP_NAME: &str = "Supercalifragilisticexpialidocious Media Viewer";
/// Window class / app id / desktop-entry id.
pub const APP_ID: &str = "supercalifragilisticexpialidocious-media-viewer";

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
const B_CAM: usize = 12;
const B_SHOT_CLOSE: usize = 13;
const B_SHOT_FIELD: usize = 14;
const B_SHOT_KEY: usize = 15;
const B_CAPTURE: usize = 16;
const B_SEEK: usize = 17;
const B_UPD: usize = 18;
const B_UPD_CLOSE: usize = 19;
const B_UPD_GO: usize = 20;
const B_UPD_HIDE: usize = 21;
const B_OPEN: usize = 22;
const B_CHECK: usize = 23;
const B_GITHUB: usize = 24;
const B_RETRY: usize = 25;
const B_COPYLOG: usize = 26;
const NB: usize = 27;
const C_LIGHT: u32 = 0xf4f4f4;
const C_DARKTXT: u32 = 0x161616;
const C_BTN2: u32 = 0x353535;
const C_FIELD: u32 = 0x222222;
const C_TRACK: u32 = 0x1f1f1f;

const SPEEDS: [f32; 11] = [0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 8.0];
const SPEED_DEFAULT: usize = 4;


#[derive(Clone, Copy, Default)]
pub struct Btn {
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
    Seek,
    Image { x: f32, y: f32, lx: f32, ly: f32, on_img: bool, panning: bool },
}

struct TextItem {
    s: String,
    r: R,
    color: u32,
    px: f32,
    flags: u32,
    clip: Option<R>,
    alpha: f32,
}

/// Requests the core makes of the platform shell.
pub enum Cmd {
    Minimize,
    ToggleMaximize,
    ToggleFullscreen,
    Close,
    DragWindow,
    #[allow(dead_code)] // Windows handles edges via native hit testing
    DragResize(Edge),
    SetTitle(String),
    OpenDialog,
    OpenUrl(String),
    BeginUpdate,
    SetClipboard(String),
    ResizeLogical(f32, f32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Key {
    Left,
    Right,
    Space,
    Escape,
    Backspace,
    Enter,
    F(u8),
    Char(char),
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Viewer,
    Updater,
}

#[derive(Clone)]
enum UpdState {
    Idle,
    Checking,
    Failed,
    UpToDate,
    Available(Release),
}

#[derive(Clone)]
pub struct UpdaterArgs {
    pub pid: u32,
    pub target: PathBuf,
}

pub struct Args {
    pub file: Option<PathBuf>,
    pub updater: Option<UpdaterArgs>,
    pub resume: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum UpPhase {
    Working,
    Failed,
}

enum UpMsg {
    Status(String),
    Log(String),
    Progress { done: u64, total: u64, speed: f64 },
    Done,
    Fail(String),
}

struct UpdaterUi {
    phase: UpPhase,
    status: String,
    done: u64,
    total: u64,
    speed: f64,
    log: Vec<String>,
    rx: Receiver<UpMsg>,
    args: UpdaterArgs,
    sized: Option<UpPhase>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    None,
    Gif,
    Still,
    Video,
}

/// A user-configurable keyboard shortcut such as Ctrl + F10.
#[derive(Clone, PartialEq)]
struct Shortcut {
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String, // "F10", "S", "5"
}

impl Shortcut {
    fn label(&self) -> String {
        let mut v = Vec::new();
        if self.ctrl {
            v.push("Ctrl".to_string());
        }
        if self.alt {
            v.push("Alt".to_string());
        }
        if self.shift {
            v.push("Shift".to_string());
        }
        v.push(self.key.clone());
        v.join(" + ")
    }
    fn save(&self) -> String {
        self.label().replace(" + ", "+")
    }
    fn parse(s: &str) -> Option<Shortcut> {
        let mut sc = Shortcut { ctrl: false, alt: false, shift: false, key: String::new() };
        for part in s.split('+') {
            match part.trim() {
                "Ctrl" => sc.ctrl = true,
                "Alt" => sc.alt = true,
                "Shift" => sc.shift = true,
                k if !k.is_empty() => sc.key = k.to_string(),
                _ => {}
            }
        }
        if sc.key.is_empty() {
            None
        } else {
            Some(sc)
        }
    }
    fn matches(&self, k: Key, m: Mods) -> bool {
        key_name(k).map(|n| n == self.key).unwrap_or(false) && m.ctrl == self.ctrl && m.alt == self.alt && m.shift == self.shift
    }
}

fn key_name(k: Key) -> Option<String> {
    match k {
        Key::F(n) => Some(format!("F{}", n)),
        Key::Char(c) if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase().to_string()),
        _ => None,
    }
}

struct VideoState {
    h: VideoHandle,
    canvas: Vec<u32>,
    cw: usize,
    ch: usize,
    cur: f64,
    t0: f64,
    base: Instant,
    gen: u32,
    awaiting: bool,
    ended: bool,
    queue: VecDeque<VFrame>,
    drag: Option<f64>,
    audio: Option<Audio>,
}

fn fmt_clock(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

pub const BTN_LEFT: u8 = 1;
pub const BTN_RIGHT: u8 = 2;
pub const BTN_MIDDLE: u8 = 4;

pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Layout {
    pills: Vec<R>,
    fade_pills: Vec<(R, f32)>,
    morph: Option<(R, f32)>, // info button <-> info panel (rect, radius)
    info_icon: Option<(f32, f32)>,
    shot: Option<(R, f32)>, // camera button <-> screenshot panel
    shot_icon: Option<(f32, f32)>,
    boxes: Vec<(R, f32, u32, f32)>, // extra rounded boxes: rect, radius, colour, alpha
    icons: Vec<(usize, f32, f32, f32, u32, f32)>, // id, cx, cy, size, colour, alpha
    tris: Vec<([(f32, f32); 3], u32)>,
    icol: [u32; NB],
    ocol: [u32; NB],
    seek_track: Option<R>,
    btns: [R; NB],
    active: [bool; NB],
    balpha: [f32; NB],
    isz: [f32; NB],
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

pub struct Loaded {
    gen: u64,
    path: PathBuf,
    res: Result<Media, String>,
}

pub struct App {
    pub w: i32,
    pub h: i32,
    pub s: f32,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    /// shell handles window edges / caption natively (Windows non-client hit testing)
    pub native_frame: bool,
    pub cmds: Vec<Cmd>,
    pub dirty: bool,
    te: TextEngine,
    base: Vec<u32>,
    ui_a: f32,
    info_t: f32,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    waker: Waker,
    thumb_progress: Arc<AtomicU64>,
    last_progress: u64,
    still: Option<Still>,
    video: Option<VideoState>,
    shot_open: bool,
    shot_t: f32,
    shot_dir: String,
    shot_key: Shortcut,
    shot_editing: bool,
    shot_capturing: bool,
    shot_flash: Option<(Instant, bool)>,
    shot_tx: Sender<Result<PathBuf, String>>,
    shot_rx: Receiver<Result<PathBuf, String>>,
    seek_last: Instant,
    pub mode: Mode,
    upd: UpdState,
    upd_tx: Sender<Result<Release, String>>,
    upd_rx: Receiver<Result<Release, String>>,
    upd_hidden: bool,
    upd_open: bool,
    upd_t: f32,
    upd_flash: Option<Instant>,
    check_started: bool,
    pending_resume: Option<(f64, bool)>,
    updater: Option<UpdaterUi>,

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
    lay: Layout,
    texts: Vec<TextItem>,
    animating: bool,
    last_tick: Instant,
}

fn lname(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Explorer-like natural ordering (case-insensitive, digit runs compared numerically).
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let na: String = a[si..i].iter().collect::<String>().trim_start_matches('0').to_string();
            let nb: String = b[sj..j].iter().collect::<String>().trim_start_matches('0').to_string();
            let o = na.len().cmp(&nb.len()).then(na.cmp(&nb));
            if o != std::cmp::Ordering::Equal {
                return o;
            }
        } else {
            if a[i] != b[j] {
                return a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

fn list_media(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| media::is_media(p))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| natural_cmp(&lname(a), &lname(b)));
    v
}

fn fmt_fps(f: f64) -> String {
    if (f - f.round()).abs() < 0.05 {
        format!("{}", f.round() as i64)
    } else {
        format!("{:.2}", f)
    }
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

impl App {
    pub fn new(waker: Waker) -> App {
        let (tx, rx) = channel();
        let (stx, srx) = channel();
        let (utx, urx) = channel();
        let mut app = App {
            w: 0, h: 0, s: 1.0, minimized: false, maximized: false, fullscreen: false, native_frame: false,
            cmds: Vec::new(), te: TextEngine::new(), base: Vec::new(), ui_a: 1.0, info_t: 0.0,
            tx, rx, waker, thumb_progress: Arc::new(AtomicU64::new(0)), last_progress: 0,
            still: None, video: None, shot_open: false, shot_t: 0.0, shot_dir: crate::plat::pictures_dir(),
            shot_key: Shortcut { ctrl: true, alt: false, shift: false, key: "F10".into() }, shot_editing: false, shot_capturing: false,
            shot_flash: None, shot_tx: stx, shot_rx: srx, seek_last: Instant::now(),
            mode: Mode::Viewer, upd: UpdState::Idle, upd_tx: utx, upd_rx: urx, upd_hidden: false, upd_open: false, upd_t: 0.0,
            upd_flash: None, check_started: false, pending_resume: None, updater: None,
            files: vec![], fidx: 0, cur_path: None, load_gen: 0, player: None, info: None, err: None,
            playing: true, resume_after_drawer: false, speed_i: SPEED_DEFAULT, next_frame_at: Instant::now(),
            zoom_user: false, scale: 1.0, pan: (0.0, 0.0), ui_visible: true, info_open: false,
            drawer_open: false, drawer_t: 0.0, drawer_scroll: 0.0,
            thumbs: Arc::new(Mutex::new(vec![])), thumb_token: Arc::new(AtomicU64::new(0)), thumbs_started: false,
            btn: [Btn { hover: 0.0, scale: 1.0, vel: 0.0, pressed: false }; NB],
            hit: Hit::None, cell_h: 0.0, down: Down::None,
            lay: Layout::default(), texts: vec![], dirty: true, animating: false, last_tick: Instant::now(),
        };
        app.load_settings();
        app
    }

    /// Apply command-line arguments (open a file, resume after an update, or run as the updater).
    pub fn start(&mut self, args: Args) {
        if let Some(u) = args.updater {
            self.mode = Mode::Updater;
            self.spawn_updater(u);
            return;
        }
        if args.resume {
            if let Some(st) = update::take_state() {
                let (mut file, mut t, mut playing) = (None, 0.0f64, true);
                for l in st.lines() {
                    match l.split_once('=') {
                        Some(("file", v)) => file = Some(PathBuf::from(v)),
                        Some(("time", v)) => t = v.parse().unwrap_or(0.0),
                        Some(("playing", v)) => playing = v == "1",
                        _ => {}
                    }
                }
                if let Some(f) = file {
                    self.pending_resume = Some((t, playing));
                    self.open(f);
                    return;
                }
            }
        }
        if let Some(f) = args.file {
            self.open(f);
        }
    }

    #[allow(dead_code)]
    pub fn initial_size(&self) -> (f32, f32) {
        if self.mode == Mode::Updater {
            (459.0, 198.5)
        } else {
            (876.0, 552.0)
        }
    }

    /// kick off the release lookup in the background (called after the first frame, never before launch)
    fn start_check(&mut self) {
        if matches!(self.upd, UpdState::Checking) {
            return;
        }
        self.upd = UpdState::Checking;
        let (tx, waker) = (self.upd_tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let _ = tx.send(update::fetch_latest());
            waker();
        });
        self.dirty = true;
    }

    fn begin_update(&mut self) {
        let mut st = String::new();
        if let Some(p) = &self.cur_path {
            st += &format!("file={}\n", p.display());
        }
        if let Some(v) = &self.video {
            st += &format!("time={:.3}\nplaying={}\n", v.cur, if self.playing { 1 } else { 0 });
        }
        update::save_state(&st);
        self.cmds.push(Cmd::BeginUpdate);
    }

    fn spawn_updater(&mut self, args: UpdaterArgs) {
        let (tx, rx) = channel::<UpMsg>();
        let (a2, waker) = (args.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let send = |m: UpMsg| {
                let _ = tx.send(m);
                waker();
            };
            let run = || -> Result<(), String> {
                send(UpMsg::Status("Waiting for SMV to close".into()));
                send(UpMsg::Log("Waiting for SMV to close...".into()));
                update::wait_for_exit(a2.pid);
                send(UpMsg::Status("Checking for the newest release".into()));
                send(UpMsg::Log("Looking up the newest release...".into()));
                let rel = update::fetch_latest()?;
                send(UpMsg::Log(format!("Newest release: {}", rel.name)));
                let new = PathBuf::from(format!("{}.new", a2.target.display()));
                send(UpMsg::Status("Downloading".into()));
                send(UpMsg::Log(format!("Downloading {}", rel.asset_url)));
                let (mut last_t, mut last_b, mut speed) = (Instant::now(), 0u64, 0.0f64);
                update::download(&rel.asset_url, &new, |b| {
                    let dt = last_t.elapsed().as_secs_f64();
                    if dt >= 0.3 {
                        speed = speed * 0.5 + (b.saturating_sub(last_b)) as f64 / dt * 0.5;
                        last_t = Instant::now();
                        last_b = b;
                    }
                    send(UpMsg::Progress { done: b, total: rel.asset_size, speed });
                })?;
                send(UpMsg::Status("Installing".into()));
                send(UpMsg::Log(format!("Replacing {}", a2.target.display())));
                update::replace_exe(&new, &a2.target)?;
                send(UpMsg::Log("Restarting SMV...".into()));
                update::relaunch(&a2.target)?;
                Ok(())
            };
            match run() {
                Ok(()) => send(UpMsg::Done),
                Err(e) => send(UpMsg::Fail(e)),
            }
        });
        self.updater = Some(UpdaterUi { phase: UpPhase::Working, status: "Starting".into(), done: 0, total: 0, speed: 0.0, log: Vec::new(), rx, args, sized: None });
        self.dirty = true;
    }

    fn pump_updates(&mut self) {
        while let Ok(r) = self.upd_rx.try_recv() {
            self.upd = match r {
                Ok(rel) => {
                    if update::is_newer(&rel.tag) {
                        UpdState::Available(rel)
                    } else {
                        self.upd_flash = Some(Instant::now());
                        UpdState::UpToDate
                    }
                }
                Err(e) => {
                    eprintln!("update check: {}", e);
                    UpdState::Failed
                }
            };
            self.dirty = true;
        }
        let mut finished = false;
        if let Some(u) = &mut self.updater {
            while let Ok(m) = u.rx.try_recv() {
                match m {
                    UpMsg::Status(t) => u.status = t,
                    UpMsg::Log(l) => u.log.push(l),
                    UpMsg::Progress { done, total, speed } => {
                        u.done = done;
                        u.total = total;
                        u.speed = speed;
                    }
                    UpMsg::Done => finished = true,
                    UpMsg::Fail(e) => {
                        u.log.push(format!("FAILED: {}", e));
                        u.phase = UpPhase::Failed;
                    }
                }
                self.dirty = true;
            }
        }
        if finished {
            update::cleanup_self();
            self.cmds.push(Cmd::Close);
        }
    }

    pub fn set_scale(&mut self, s: f32) {
        self.s = s.max(0.5);
        self.dirty = true;
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        if w != self.w || h != self.h {
            self.w = w;
            self.h = h;
            self.dirty = true;
        }
    }

    /// Drain results from worker threads (GIF decoded / thumbnails progressed).
    pub fn pump(&mut self) {
        while let Ok(b) = self.rx.try_recv() {
            self.on_loaded(b);
        }
        let p = self.thumb_progress.load(Ordering::Relaxed);
        if p != self.last_progress {
            self.last_progress = p;
            if self.drawer_open {
                self.dirty = true;
            }
        }
        while let Ok(r) = self.shot_rx.try_recv() {
            if let Err(e) = &r {
                eprintln!("screenshot failed: {}", e);
            }
            self.shot_flash = Some((Instant::now(), r.is_ok()));
            self.dirty = true;
        }
        self.pump_video();
        self.pump_updates();
    }

    fn pump_video(&mut self) {
        if let Some(v) = &mut self.video {
            while v.queue.len() < 6 {
                match v.h.rx.try_recv() {
                    Ok(VMsg::Frame(f)) => {
                        if f.gen == v.gen {
                            v.queue.push_back(f);
                        }
                    }
                    Ok(VMsg::Eof(g)) => {
                        if g == v.gen {
                            v.ended = true;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }

    // ---------- text helpers ----------
    fn text_w(&mut self, s: &str) -> f32 {
        self.te.measure(s, 14.0 * self.s)
    }

    fn cur_name(&self) -> String {
        self.cur_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| APP_NAME.into())
    }

    fn kind(&self) -> Kind {
        if self.player.is_some() {
            Kind::Gif
        } else if self.still.is_some() {
            Kind::Still
        } else if self.video.is_some() {
            Kind::Video
        } else {
            Kind::None
        }
    }

    /// pixel size of what is currently shown
    fn media_size(&self) -> Option<(usize, usize)> {
        if let Some(p) = &self.player {
            Some((p.g.w, p.g.h))
        } else if let Some(st) = &self.still {
            Some((st.w, st.h))
        } else if let Some(v) = &self.video {
            if v.cw > 0 {
                Some((v.cw, v.ch))
            } else {
                Some((v.h.info.w.max(1), v.h.info.h.max(1)))
            }
        } else {
            None
        }
    }

    /// current frame as (pixels, width, height)
    fn canvas(&self) -> Option<(&[u32], usize, usize)> {
        if let Some(p) = &self.player {
            Some((&p.canvas, p.g.w, p.g.h))
        } else if let Some(st) = &self.still {
            Some((&st.px, st.w, st.h))
        } else if let Some(v) = &self.video {
            if v.cw > 0 {
                Some((&v.canvas, v.cw, v.ch))
            } else {
                None
            }
        } else {
            None
        }
    }

    fn fit_scale(&self) -> f32 {
        let Some((mw, mh)) = self.media_size() else { return 1.0 };
        (self.w as f32 / mw as f32).min(self.h as f32 / mh as f32).min(1.0).max(0.01)
    }
    fn image_rect(&self) -> Option<R> {
        let (mw, mh) = self.media_size()?;
        Some(R::centered(self.w as f32 * 0.5 + self.pan.0, self.h as f32 * 0.5 + self.pan.1, mw as f32 * self.scale, mh as f32 * self.scale))
    }


    // ---------- layout ----------
    fn welcome(&self) -> bool {
        self.mode == Mode::Viewer && self.kind() == Kind::None && self.err.is_none() && self.cur_path.is_none()
    }

    fn base_layout() -> Layout {
        let mut l = Layout::default();
        l.balpha = [1.0; NB];
        l.icol = [C_ICON; NB];
        l.ocol = [C_WHITE; NB];
        l
    }

    fn relayout_welcome(&mut self) {
        let s = self.s;
        let (w, h) = (self.w as f32, self.h as f32);
        let mut l = Self::base_layout();
        let mut texts: Vec<TextItem> = Vec::new();
        let (m, ph) = (6.0 * s, 38.0 * s);
        let ti = |t: String, r: R, color: u32, flags: u32, px: f32, alpha: f32| TextItem { s: t, r, color, px, flags, clip: None, alpha };
        let wp = R::new(w - m - 98.0 * s, m, 98.0 * s, ph);
        l.pills.push(wp);
        for (i, dx, isz) in [(B_MIN, 19.0, 22.0), (B_MAX, 49.0, 20.0), (B_CLOSE, 79.0, 22.0)] {
            l.btns[i] = R::centered(wp.x + dx * s, wp.cy(), 30.0 * s, 30.0 * s);
            l.active[i] = true;
            l.isz[i] = isz * s;
        }
        // GitHub button expands on hover
        let hv = self.btn[B_GITHUB].hover;
        let gh = R::new(m, m, ph + (168.0 * s - ph) * hv, ph);
        l.pills.push(gh);
        l.btns[B_GITHUB] = gh;
        l.active[B_GITHUB] = true;
        l.icons.push((I_GITHUB, m + 19.0 * s, m + ph * 0.5, 26.0 * s, C_ICON, 1.0));
        if hv > 0.02 {
            texts.push(ti("Check out our repo!".into(), R::new(m + 40.0 * s, m, 126.0 * s, ph), C_TEXT, VCENTER, 14.0, hv));
        }
        let tr = R::centered(w * 0.5, m + ph * 0.5, 283.0 * s, ph);
        l.title = Some(tr);
        l.pills.push(tr);
        texts.push(ti("Welcome".into(), tr, C_TEXT, CENTER | VCENTER, 14.0, 1.0));
        // footer chips
        let cy = h - 8.0 * s - ph;
        let credit = "Developed with love by KhoiCookie & elliotyay".to_string();
        let cw = self.text_w(&credit) + 22.0 * s;
        let r1 = R::new(m, cy, cw, ph);
        l.pills.push(r1);
        texts.push(ti(credit, r1, C_DIM, CENTER | VCENTER, 14.0, 1.0));
        let ver = format!("Version {}", update::version_label());
        let vw = self.text_w(&ver) + 22.0 * s;
        let r2 = R::new(w - m - vw, cy, vw, ph);
        l.pills.push(r2);
        texts.push(ti(ver, r2, C_DIM, CENTER | VCENTER, 14.0, 1.0));
        // headline + buttons, vertically centred like the mockup
        let word = "Supercalifragilisticexpialidocious";
        let mut big = 24.0f32;
        for _ in 0..3 {
            big *= 328.0 * s / self.te.measure(word, big * s);
        }
        let lh = self.te.line_height(big * s);
        let lines = self.te.wrap(APP_NAME, big * s, 340.0 * s).len() as f32;
        let top = (h - (lines * lh + 17.0 * s + ph)) * 0.5;
        texts.push(ti(APP_NAME.into(), R::new(51.5 * s, top, 340.0 * s, lines * lh), C_TEXT, WRAP, big, 1.0));
        let by = top + lines * lh + 17.0 * s;
        let ow = self.text_w("Open a file") + 40.0 * s;
        let ob = R::new(51.5 * s, by, ow, ph);
        l.boxes.push((ob, 10.0 * s, C_PILL, 1.0));
        l.btns[B_OPEN] = ob;
        l.active[B_OPEN] = true;
        texts.push(ti("Open a file".into(), ob, C_TEXT, CENTER | VCENTER, 14.0, 1.0));
        let fresh = self.upd_flash.is_some();
        let (label, bg, fg, act) = match &self.upd {
            UpdState::Available(_) => ("Update available", C_BTN2, C_TEXT, true),
            UpdState::Checking => ("Checking...", 0x252525, 0x6a6a6a, false),
            UpdState::Failed => ("Check for updates", 0x252525, 0x5a5a5a, false),
            UpdState::UpToDate if fresh => ("Up to date!", C_PILL, C_TEXT, false),
            _ => ("Check for updates", C_PILL, C_TEXT, true),
        };
        let kw = self.text_w(label) + 40.0 * s;
        let kb = R::new(ob.x + ob.w + 6.0 * s, by, kw, ph);
        l.boxes.push((kb, 10.0 * s, bg, 1.0));
        l.btns[B_CHECK] = kb;
        l.active[B_CHECK] = act;
        texts.push(ti(label.into(), kb, fg, CENTER | VCENTER, 14.0, 1.0));
        if let UpdState::Available(rel) = &self.upd {
            let bw = self.te.measure(&rel.name, 13.0 * s) + 12.0 * s;
            let bh = 21.0 * s;
            let br = R::new(kb.x + 102.0 * s, kb.y + 2.0 * s - bh, bw, bh);
            l.boxes.push((br, 10.0 * s, C_LIGHT, 1.0));
            let bot = br.y + br.h;
            l.tris.push(([(br.x + 5.5 * s, bot - 2.0 * s), (br.x + 12.0 * s, bot - 2.0 * s), (br.x + 6.0 * s, bot + 5.0 * s)], C_LIGHT));
            texts.push(ti(rel.name.clone(), br, C_DARKTXT, CENTER | VCENTER, 13.0, 1.0));
        }
        l.drawer = R::new(0.0, h, 0.0, 0.0);
        self.lay = l;
        self.texts = texts;
    }

    fn relayout_updater(&mut self) {
        let s = self.s;
        let (w, _h) = (self.w as f32, self.h as f32);
        let mut l = Self::base_layout();
        let mut texts: Vec<TextItem> = Vec::new();
        let (m, ph) = (7.0 * s, 38.0 * s);
        let ti = |t: String, r: R, color: u32, flags: u32, px: f32, alpha: f32| TextItem { s: t, r, color, px, flags, clip: None, alpha };
        let tr = R::centered(w * 0.5, m + ph * 0.5, 283.0 * s, ph);
        l.title = Some(tr);
        l.pills.push(tr);
        texts.push(ti("Updater".into(), tr, C_TEXT, CENTER | VCENTER, 14.0, 1.0));
        let cp = R::new(w - m - 66.5 * s, m, 66.5 * s, ph);
        l.pills.push(cp);
        for (i, dx, isz) in [(B_MIN, 17.0, 22.0), (B_CLOSE, 48.5, 22.0)] {
            l.btns[i] = R::centered(cp.x + dx * s, cp.cy(), 30.0 * s, 30.0 * s);
            l.active[i] = true;
            l.isz[i] = isz * s;
        }
        let (x0, cw) = (12.0 * s, 435.0 * s);
        if let Some(u) = &self.updater {
            let phase = u.phase;
            let (status, done, total, speed) = (u.status.clone(), u.done, u.total, u.speed);
            let log: Vec<String> = u.log.clone();
            let n_log = log.len();
            let need = if phase == UpPhase::Working { (459.0, 198.5) } else { (459.0, 311.5) };
            let sized = u.sized;
            if sized != Some(phase) {
                self.cmds.push(Cmd::ResizeLogical(need.0, need.1));
                if let Some(u) = &mut self.updater {
                    u.sized = Some(phase);
                }
            }
            let row = |cy: f32, hgt: f32| R::new(x0, cy * s - hgt * 0.5 * s, cw, hgt * s);
            match phase {
                UpPhase::Working => {
                    texts.push(ti("Hi!".into(), row(63.0, 36.0), C_TEXT, VCENTER, 26.0, 1.0));
                    texts.push(ti("SMV is currently being updated. Hang tight!".into(), row(91.0, 28.0), C_TEXT, VCENTER, 18.0, 1.0));
                    let track = R::new(x0, 112.0 * s, cw, ph);
                    l.boxes.push((track, 10.0 * s, 0x2d2d2d, 1.0));
                    if total > 0 && done > 0 {
                        let f = (done as f32 / total as f32).clamp(0.0, 1.0);
                        l.boxes.push((R::new(x0, 112.0 * s, (cw * f).max(20.0 * s), ph), 10.0 * s, C_WHITE, 1.0));
                    }
                    texts.push(ti(status, row(164.0, 20.0), C_TEXT, VCENTER | ELLIPSIS, 14.0, 1.0));
                    if total > 0 {
                        let (unit, div) = if total >= 1 << 20 { ("MB", 1048576.0) } else { ("KB", 1024.0) };
                        let t1 = format!("{:.2} / {:.0} {}", done as f64 / div, total as f64 / div, unit);
                        let tw1 = self.te.measure(&t1, 14.0 * s);
                        texts.push(ti(t1, R::new(x0 + cw - tw1 - 1.0, 154.0 * s, tw1 + 2.0, 20.0 * s), C_TEXT, VCENTER, 14.0, 1.0));
                        let t2 = if speed >= 1048576.0 { format!("{:.1} MB/s", speed / 1048576.0) } else { format!("{:.0} KB/s", speed / 1024.0) };
                        let tw2 = self.te.measure(&t2, 11.0 * s);
                        texts.push(ti(t2, R::new(x0 + cw - tw2 - 1.0, 171.0 * s, tw2 + 2.0, 16.0 * s), C_TEXT, VCENTER, 11.0, 1.0));
                    }
                }
                UpPhase::Failed => {
                    texts.push(ti("We smell something burning!".into(), row(63.0, 36.0), C_TEXT, VCENTER, 26.0, 1.0));
                    texts.push(ti("SMV failed to update. Please retry.".into(), row(91.0, 28.0), C_TEXT, VCENTER, 18.0, 1.0));
                    let rb = R::new(x0, 112.0 * s, cw, ph);
                    l.boxes.push((rb, 10.0 * s, C_LIGHT, 1.0));
                    l.btns[B_RETRY] = rb;
                    l.active[B_RETRY] = true;
                    l.ocol[B_RETRY] = 0x000000;
                    let tw = self.te.measure("Try again", 17.0 * s);
                    l.icons.push((I_REFRESH, rb.cx() - tw * 0.5 - 18.0 * s, rb.cy(), 24.0 * s, C_DARKTXT, 1.0));
                    texts.push(ti("Try again".into(), R::new(rb.cx() - tw * 0.5 + 2.0 * s, rb.y, tw + 4.0 * s, rb.h), C_DARKTXT, VCENTER, 17.0, 1.0));
                    texts.push(ti("Failed".into(), row(164.0, 20.0), C_TEXT, VCENTER, 14.0, 1.0));
                    texts.push(ti("In any case, here's the log.".into(), row(181.0, 20.0), C_TEXT, VCENTER, 14.0, 1.0));
                    l.btns[B_COPYLOG] = R::centered(x0 + cw - 12.0 * s, 180.0 * s, 28.0 * s, 28.0 * s);
                    l.active[B_COPYLOG] = true;
                    l.icons.push((I_RESTORE, x0 + cw - 12.0 * s, 180.0 * s, 20.0 * s, C_ICON, 1.0));
                    let lb = R::new(x0, 191.5 * s, cw, 107.0 * s);
                    l.boxes.push((lb, 8.0 * s, 0x282828, 1.0));
                    let first = n_log.saturating_sub(7);
                    for (k, ln) in log.iter().enumerate().skip(first) {
                        let y = lb.y + 8.0 * s + (k - first) as f32 * 14.25 * s;
                        texts.push(ti(format!("{} {}", k + 1, ln), R::new(lb.x + 8.0 * s, y, lb.w - 16.0 * s, 15.0 * s), C_TEXT, VCENTER | ELLIPSIS, 12.5, 1.0));
                    }
                }
            }
        }
        self.lay = l;
        self.texts = texts;
    }

    fn fit_tail(&mut self, text: &str, px: f32, width: f32) -> String {
        let mut t: Vec<char> = text.chars().collect();
        while !t.is_empty() && self.te.measure(&t.iter().collect::<String>(), px) > width {
            t.remove(0);
        }
        t.into_iter().collect()
    }

    fn relayout(&mut self) {
        if self.mode == Mode::Updater {
            return self.relayout_updater();
        }
        if self.welcome() {
            return self.relayout_welcome();
        }
        let s = self.s;
        let (w, h) = (self.w as f32, self.h as f32);
        if !self.zoom_user {
            self.scale = self.fit_scale();
            self.pan = (0.0, 0.0);
        }
        let mut l = Self::base_layout();
        let mut texts: Vec<TextItem> = Vec::new();
        let (m, ph) = (6.0 * s, 38.0 * s);
        let kind = self.kind();
        let has = kind != Kind::None;
        let (is_gif, is_vid) = (kind == Kind::Gif, kind == Kind::Video);
        let anim = is_gif || is_vid;
        let slide = if is_gif { 104.0 * s * self.drawer_t } else { 0.0 };
        let bs = 32.0 * s;
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let ti = |s_: String, r: R, color: u32, flags: u32, px: f32, alpha: f32| TextItem { s: s_, r, color, px, flags, clip: None, alpha };

        // window controls
        let wp = R::new(w - m - 98.0 * s, m, 98.0 * s, ph);
        l.pills.push(wp);
        for (i, dx, isz) in [(B_MIN, 19.0, 22.0), (B_MAX, 49.0, 20.0), (B_CLOSE, 79.0, 22.0)] {
            l.btns[i] = R::centered(wp.x + dx * s, wp.cy(), 30.0 * s, 30.0 * s);
            l.active[i] = true;
            l.isz[i] = isz * s;
        }

        let mut left_ext = m;
        let mut right_x = wp.x;
        let mut closed_x = wp.x;
        let mut upd_cur = f32::MAX;
        let (left_end, right_start);
        if has {
            // ---------- info button <-> info panel ----------
            let it = self.info_t;
            let e = smooth(it);
            let ip = R::new(m, m, ph, ph);
            let sp = R::new(m + ph + 6.0 * s, m, 134.0 * s, ph);
            let vp = R::new(m, m + ph + 6.0 * s, ph, 111.0 * s);
            let ca = (1.0 - it * 2.5).clamp(0.0, 1.0);
            left_ext = if anim { sp.x + sp.w } else { ip.x + ip.w };
            if ca > 0.003 && anim {
                l.fade_pills.push((sp, ca));
                l.btns[B_SLOWER] = R::centered(sp.x + 20.0 * s, sp.cy(), bs, bs);
                l.btns[B_SPEED] = R::centered(sp.x + 67.0 * s, sp.cy(), 54.0 * s, bs);
                l.btns[B_FASTER] = R::centered(sp.x + 114.0 * s, sp.cy(), bs, bs);
                l.isz[B_SLOWER] = 26.0 * s;
                l.isz[B_FASTER] = 26.0 * s;
                for i in [B_SLOWER, B_SPEED, B_FASTER] {
                    l.active[i] = !self.info_open;
                    l.balpha[i] = ca.min(0.998);
                }
                texts.push(ti(format!("{:.2}x", SPEEDS[self.speed_i]), l.btns[B_SPEED], C_TEXT, CENTER | VCENTER | ELLIPSIS, 14.0, ca));
            }
            if ca > 0.003 && is_gif {
                l.fade_pills.push((vp, ca));
                for (i, dy, isz) in [(B_PREV, 21.5, 24.0), (B_PLAY, 55.5, 28.0), (B_NEXT, 89.5, 24.0)] {
                    l.btns[i] = R::centered(vp.cx(), vp.y + dy * s, bs, bs);
                    l.isz[i] = isz * s;
                    l.active[i] = !self.info_open;
                    l.balpha[i] = ca.min(0.998);
                }
            }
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
                    let hh = self.te.wrapped_height(val, 14.0 * s, vw).max(20.0 * s);
                    if cal > 0.003 {
                        texts.push(ti(lab.to_string(), R::new(m + 12.0 * s, y, 118.0 * s, hh), C_TEXT, WRAP, 14.0, cal));
                        texts.push(ti(val.clone(), R::new(vx, y, vw, hh), C_TEXT, WRAP, 14.0, cal));
                    }
                    y += hh + 5.0 * s;
                }
                let panel = R::new(m, m, pw, y - m + 6.0 * s);
                mr = R::new(ip.x + (panel.x - ip.x) * e, ip.y + (panel.y - ip.y) * e, ip.w + (panel.w - ip.w) * e, ip.h + (panel.h - ip.h) * e);
                rad = (10.0 + 2.0 * e) * s;
                if cal > 0.003 {
                    texts.push(ti(format!("{} attributions", self.cur_name()), R::new(m + 40.0 * s, m, pw - 40.0 * s - 44.0 * s, ph), C_TEXT, VCENTER | ELLIPSIS, 14.0, cal));
                }
                l.btns[B_INFO_CLOSE] = R::centered(m + pw - 22.0 * s, m + ph * 0.5, 30.0 * s, 30.0 * s);
                l.isz[B_INFO_CLOSE] = 22.0 * s;
                l.active[B_INFO_CLOSE] = self.info_open && cal > 0.5;
                l.balpha[B_INFO_CLOSE] = cal;
                let (hx, hy) = (m + 21.0 * s, m + ph * 0.5);
                l.info_icon = Some((ip.cx() + (hx - ip.cx()) * e, ip.cy() + (hy - ip.cy()) * e));
                left_ext += ((m + pw) - left_ext) * e;
            } else {
                l.info_icon = Some((ip.cx(), ip.cy()));
            }
            l.morph = Some((mr, rad));

            // ---------- camera button <-> screenshot panel ----------
            if anim {
                let cp = R::new(wp.x - 6.0 * s - ph, m, ph, ph);
                let st = self.shot_t;
                let es = smooth(st);
                let (pw2, ph2) = (180.0 * s, 145.0 * s);
                let panel = R::new(cp.x + cp.w - pw2, m, pw2, ph2);
                l.btns[B_CAM] = cp;
                l.active[B_CAM] = !self.shot_open && st < 0.3;
                let mut mr2 = cp;
                let mut rad2 = 10.0 * s;
                let mut icon = (cp.cx(), cp.cy());
                if self.shot_open || st > 0.001 {
                    let cal = ((st - 0.5) * 2.2).clamp(0.0, 1.0);
                    mr2 = R::new(cp.x + (panel.x - cp.x) * es, cp.y + (panel.y - cp.y) * es, cp.w + (panel.w - cp.w) * es, cp.h + (panel.h - cp.h) * es);
                    rad2 = (10.0 + 2.0 * es) * s;
                    icon = (cp.cx() + (panel.x + 21.0 * s - cp.cx()) * es, cp.cy() + (m + ph * 0.5 - cp.cy()) * es);
                    if cal > 0.003 {
                        texts.push(ti("Screenshot...".into(), R::new(panel.x + 39.0 * s, m, pw2 - 39.0 * s - 40.0 * s, ph), C_TEXT, VCENTER | ELLIPSIS, 14.0, cal));
                        l.btns[B_SHOT_CLOSE] = R::centered(panel.x + pw2 - 22.0 * s, m + ph * 0.5, 30.0 * s, 30.0 * s);
                        l.isz[B_SHOT_CLOSE] = 22.0 * s;
                        l.active[B_SHOT_CLOSE] = self.shot_open && cal > 0.5;
                        l.balpha[B_SHOT_CLOSE] = cal;
                        texts.push(ti("Default file path".into(), R::new(panel.x + 7.0 * s, panel.y + 43.0 * s, pw2 - 14.0 * s, 18.0 * s), C_TEXT, VCENTER, 13.0, cal));
                        let fr = R::new(panel.x + 5.0 * s, panel.y + 59.5 * s, 170.0 * s, 24.0 * s);
                        l.boxes.push((fr, 6.0 * s, C_FIELD, cal));
                        l.btns[B_SHOT_FIELD] = fr;
                        l.active[B_SHOT_FIELD] = self.shot_open && cal > 0.5;
                        let inner = R::new(fr.x + 7.0 * s, fr.y, fr.w - 14.0 * s, fr.h);
                        if self.shot_editing {
                            let dir = self.shot_dir.clone();
                            let tail = self.fit_tail(&dir, 13.0 * s, inner.w - 4.0 * s);
                            let tw = self.te.measure(&tail, 13.0 * s);
                            texts.push(ti(tail, inner, C_TEXT, VCENTER, 13.0, cal));
                            l.boxes.push((R::new(inner.x + tw + 1.0 * s, fr.y + 5.0 * s, 1.5 * s, fr.h - 10.0 * s), 0.7 * s, C_WHITE, cal));
                        } else {
                            texts.push(ti(self.shot_dir.clone(), inner, C_TEXT, VCENTER | ELLIPSIS, 13.0, cal));
                        }
                        texts.push(ti("Shortcut".into(), R::new(panel.x + 7.0 * s, panel.y + 87.0 * s, 80.0 * s, 20.0 * s), C_TEXT, VCENTER, 13.0, cal));
                        let key_t = if self.shot_capturing { "Press keys\u{2026}".to_string() } else { self.shot_key.label() };
                        let kw = (self.te.measure(&key_t, 13.0 * s) + 16.0 * s).max(61.0 * s);
                        let kr = R::new(panel.x + 175.0 * s - kw, panel.y + 86.0 * s, kw, 23.0 * s);
                        l.boxes.push((kr, 6.0 * s, C_FIELD, cal));
                        l.btns[B_SHOT_KEY] = kr;
                        l.active[B_SHOT_KEY] = self.shot_open && cal > 0.5;
                        texts.push(ti(key_t, kr, C_TEXT, CENTER | VCENTER, 13.0, cal));
                        let cb = R::new(panel.x + 5.0 * s, panel.y + 115.0 * s, 170.0 * s, 24.5 * s);
                        l.btns[B_CAPTURE] = cb;
                        l.active[B_CAPTURE] = self.shot_open && cal > 0.5;
                        l.boxes.push((cb.scaled(self.btn[B_CAPTURE].scale), 8.0 * s, 0xf2f2f2, cal));
                        let label = match self.shot_flash {
                            Some((_, true)) => "Saved!",
                            Some((_, false)) => "Failed",
                            None => "Capture!",
                        };
                        texts.push(ti(label.into(), cb, 0x111111, CENTER | VCENTER, 14.0, cal));
                    }
                }
                l.shot = Some((mr2, rad2));
                l.shot_icon = Some(icon);
                right_x = cp.x + (panel.x - cp.x) * es;
                closed_x = cp.x;
            }

            // ---------- update button <-> update panel (white) ----------
            if let (UpdState::Available(rel), false) = (&self.upd, self.upd_hidden) {
                let ub = R::new(closed_x - 6.0 * s - ph, m, ph, ph);
                let ut = self.upd_t;
                let eu = smooth(ut);
                let (pw3, ph3) = (245.0 * s, 145.0 * s);
                let panel = R::new(ub.x + ub.w - pw3, m, pw3, ph3);
                l.btns[B_UPD] = ub;
                l.active[B_UPD] = !self.upd_open && ut < 0.3;
                l.ocol[B_UPD] = 0x000000;
                let mut mr3 = ub;
                let mut rad3 = 10.0 * s;
                let mut icon = (ub.cx(), ub.cy());
                let name = rel.name.clone();
                if self.upd_open || ut > 0.001 {
                    let cal = ((ut - 0.5) * 2.2).clamp(0.0, 1.0);
                    mr3 = R::new(ub.x + (panel.x - ub.x) * eu, ub.y + (panel.y - ub.y) * eu, ub.w + (panel.w - ub.w) * eu, ub.h + (panel.h - ub.h) * eu);
                    rad3 = (10.0 + 2.0 * eu) * s;
                    icon = (ub.cx() + (panel.x + 18.5 * s - ub.cx()) * eu, ub.cy());
                    upd_cur = mr3.x;
                    if cal > 0.003 {
                        texts.push(ti(format!("Update to {}", name), R::new(panel.x + 35.5 * s, m, pw3 - 35.5 * s - 38.0 * s, ph), C_DARKTXT, VCENTER | ELLIPSIS, 14.0, cal));
                        l.btns[B_UPD_CLOSE] = R::centered(panel.x + pw3 - 19.0 * s, m + ph * 0.5, 30.0 * s, 30.0 * s);
                        l.isz[B_UPD_CLOSE] = 22.0 * s;
                        l.icol[B_UPD_CLOSE] = C_DARKTXT;
                        l.ocol[B_UPD_CLOSE] = 0x000000;
                        l.active[B_UPD_CLOSE] = self.upd_open && cal > 0.5;
                        l.balpha[B_UPD_CLOSE] = cal;
                        texts.push(ti("There is an update available for SMV. Click the button below to update.".into(), R::new(panel.x + 9.0 * s, panel.y + 40.0 * s, pw3 - 18.0 * s, 62.0 * s), C_DARKTXT, WRAP, 14.0, cal));
                        let go = R::new(panel.x + 6.0 * s, panel.y + 106.5 * s, 169.5 * s, 32.0 * s);
                        let hd = R::new(panel.x + 177.5 * s, panel.y + 106.5 * s, 61.0 * s, 32.0 * s);
                        l.boxes.push((mr3, rad3, C_LIGHT, 1.0));
                        l.boxes.push((go, 8.0 * s, C_PILL, cal));
                        l.boxes.push((hd, 8.0 * s, C_PILL, cal));
                        l.btns[B_UPD_GO] = go;
                        l.btns[B_UPD_HIDE] = hd;
                        l.active[B_UPD_GO] = self.upd_open && cal > 0.5;
                        l.active[B_UPD_HIDE] = self.upd_open && cal > 0.5;
                        texts.push(ti("Update!".into(), go, C_TEXT, CENTER | VCENTER, 14.0, cal));
                        texts.push(ti("Hide".into(), hd, C_TEXT, CENTER | VCENTER, 14.0, cal));
                    } else {
                        l.boxes.push((mr3, rad3, C_LIGHT, 1.0));
                    }
                } else {
                    l.boxes.push((mr3, rad3, C_LIGHT, 1.0));
                }
                l.icons.push((I_REFRESH, icon.0, icon.1, 26.0 * s, C_DARKTXT, 1.0));
                closed_x = ub.x;
            }

            // ---------- chips ----------
            let cy = h - 8.0 * s - ph - slide;
            let name_n = self.files.len().max(1);
            let size_t = self.info.as_ref().map(|i| i.size_text.clone()).unwrap_or_default();
            let file_t = format!("File {} out of {}", self.fidx + 1, name_n);
            let file_wide = format!("File {} out of {}", name_n, name_n);
            let pad = 22.0 * s;
            let mut x = m;
            for (t, wide_t) in [(size_t, None), (file_t, Some(file_wide))] {
                let tw = self.text_w(wide_t.as_deref().unwrap_or(&t)) + pad;
                let r = R::new(x, cy, tw, ph);
                l.pills.push(r);
                texts.push(ti(t, r, C_DIM, CENTER | VCENTER | ELLIPSIS, 14.0, 1.0));
                x += tw + 6.0 * s;
            }
            left_end = x - 6.0 * s;
            // right-hand chips, listed left to right
            let mut rchips: Vec<(String, String)> = Vec::new();
            match kind {
                Kind::Gif => {
                    let nf = self.player.as_ref().map(|p| p.g.frames.len()).unwrap_or(0);
                    let cur = self.player.as_ref().map(|p| p.cur.min(nf.saturating_sub(1)) + 1).unwrap_or(0);
                    rchips.push((format!("Frame #{}/{}", cur, nf), format!("Frame #{}/{}", nf, nf)));
                }
                Kind::Still => {
                    let t = self.media_size().map(|(a, b)| format!("{} x {}", a, b)).unwrap_or_default();
                    rchips.push((t.clone(), t));
                }
                Kind::Video => {
                    let (vw, vh, fps) = self.video.as_ref().map(|v| (v.h.info.w, v.h.info.h, v.h.info.fps)).unwrap_or((0, 0, 0.0));
                    let t = format!("{} x {}", vw, vh);
                    rchips.push((t.clone(), t));
                    let f = format!("{}FPS", fmt_fps(fps));
                    rchips.push((f.clone(), f));
                }
                Kind::None => {}
            }
            let mut xr = w - m;
            for (t, wide_t) in rchips.iter().rev() {
                let tw = self.text_w(wide_t) + pad;
                let r = R::new(xr - tw, cy, tw, ph);
                l.pills.push(r);
                texts.push(ti(t.clone(), r, C_DIM, CENTER | VCENTER | ELLIPSIS, 14.0, 1.0));
                xr -= tw + 6.0 * s;
            }
            right_start = xr + 6.0 * s;

            // ---------- GIF: frame drawer tab ----------
            if is_gif {
                let tab = R::new(w * 0.5 - 50.0 * s, h - slide - 30.0 * s, 100.0 * s, 30.0 * s);
                l.tab = Some(tab);
                l.btns[B_TAB] = tab;
                l.active[B_TAB] = true;
                l.drawer = R::new(m, h - slide, w - 2.0 * m, 98.0 * s);
            }

            // ---------- video: transport bar ----------
            if is_vid {
                let avail = right_start - left_end - 12.0 * s;
                let bw = (382.0 * s).min(avail);
                if bw >= 220.0 * s {
                    let bx = (w * 0.5 - bw * 0.5).clamp(left_end + 6.0 * s, right_start - 6.0 * s - bw);
                    let bar = R::new(bx, cy, bw, ph);
                    l.pills.push(bar);
                    for (i, dx, isz) in [(B_PREV, 16.0, 20.0), (B_PLAY, 41.0, 28.0), (B_NEXT, 66.5, 20.0)] {
                        l.btns[i] = R::centered(bar.x + dx * s, bar.cy(), 24.0 * s, bs);
                        l.isz[i] = isz * s;
                        l.active[i] = true;
                    }
                    let (tx0, tw) = (bar.x + 82.5 * s, bw - 82.5 * s - 70.0 * s);
                    if tw > 30.0 * s {
                        let track = R::new(tx0, bar.cy() - 6.0 * s, tw, 12.0 * s);
                        l.seek_track = Some(track);
                        l.btns[B_SEEK] = R::new(tx0 - 4.0 * s, bar.y, tw + 8.0 * s, ph);
                        l.active[B_SEEK] = true;
                        l.boxes.push((track, 6.0 * s, C_TRACK, 1.0));
                        let (cur, dur) = self.video.as_ref().map(|v| (v.drag.unwrap_or(v.cur), v.h.info.duration)).unwrap_or((0.0, 1.0));
                        let frac = (cur / dur.max(0.001)).clamp(0.0, 1.0) as f32;
                        let thx = tx0 + 3.0 * s + frac * (tw - 6.0 * s);
                        l.boxes.push((R::centered(thx, bar.cy(), 5.0 * s, 18.0 * s), 2.5 * s, C_WHITE, 1.0));
                    }
                    let (cur, dur) = self.video.as_ref().map(|v| (v.drag.unwrap_or(v.cur), v.h.info.duration)).unwrap_or((0.0, 0.0));
                    texts.push(ti(format!("{} / {}", fmt_clock(cur), fmt_clock(dur)), R::new(bar.x + bw - 70.0 * s, bar.y, 68.0 * s, ph), C_TEXT, CENTER | VCENTER, 13.0, 1.0));
                }
            }
        }

        // ---------- title ----------
        let half = w * 0.5 - left_ext.max(w - closed_x) - m;
        let name = self.cur_name();
        let want = (self.te.measure(&name, 14.0 * s) + 28.0 * s).max(283.0 * s);
        let tw = want.min(half * 2.0);
        if tw > 80.0 * s {
            let r = R::centered(w * 0.5, m + ph * 0.5, tw, ph);
            l.title = Some(r);
            l.pills.push(r);
            let mut it = ti(name, R::new(r.x + 10.0 * s, r.y, r.w - 20.0 * s, r.h), C_TEXT, CENTER | VCENTER | ELLIPSIS, 14.0, 1.0);
            it.clip = Some(R::new(0.0, 0.0, right_x.min(upd_cur), h));
            texts.push(it);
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
        if self.lay.pills.iter().any(|r| r.contains(x, y)) || self.lay.fade_pills.iter().any(|(r, _)| r.contains(x, y)) || self.lay.morph.map(|(r, _)| r.contains(x, y)).unwrap_or(false) || self.lay.shot.map(|(r, _)| r.contains(x, y)).unwrap_or(false) {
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
        if self.kind() == Kind::Video {
            if v {
                let ended = self.video.as_ref().map(|x| x.ended && x.queue.is_empty()).unwrap_or(false);
                let at_end = self.video.as_ref().map(|x| x.cur >= x.h.info.duration - 0.1).unwrap_or(false);
                if ended || at_end {
                    self.video_seek(0.0);
                }
                if let Some(x) = &mut self.video {
                    x.t0 = x.cur;
                    x.base = Instant::now();
                    if !x.awaiting && SPEEDS[self.speed_i] == 1.0 {
                        if let Some(a) = &mut x.audio {
                            x.base = Instant::now() + Duration::from_secs_f64(a.start(x.cur));
                        }
                    }
                }
            } else if let Some(a) = self.video.as_mut().and_then(|x| x.audio.as_mut()) {
                a.stop();
            }
            self.playing = v;
        } else {
            self.playing = v;
            if v {
                self.schedule(Instant::now());
            }
        }
        self.dirty = true;
    }

    fn video_seek(&mut self, t: f64) {
        if let Some(v) = &mut self.video {
            let t = t.clamp(0.0, (v.h.info.duration - 0.05).max(0.0));
            v.gen = v.gen.wrapping_add(1);
            v.h.seek(t, v.gen);
            if let Some(a) = &mut v.audio {
                a.stop();
            }
            v.queue.clear();
            v.awaiting = true;
            v.ended = false;
            v.cur = t;
            v.t0 = t;
            v.base = Instant::now();
        }
        self.dirty = true;
    }

    fn speed_changed(&mut self) {
        let (playing, normal) = (self.playing, SPEEDS[self.speed_i] == 1.0);
        if let Some(v) = &mut self.video {
            v.t0 = v.cur;
            v.base = Instant::now();
            if let Some(a) = &mut v.audio {
                // audio is only played at normal speed (no time-stretching)
                if playing && normal && !v.awaiting {
                    v.base = Instant::now() + Duration::from_secs_f64(a.start(v.cur));
                } else {
                    a.stop();
                }
            }
        }
    }

    fn step(&mut self, dir: isize) {
        if self.kind() == Kind::Video {
            let c = self.video.as_ref().map(|v| v.cur).unwrap_or(0.0);
            self.video_seek(c + dir as f64 * 5.0);
            return;
        }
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
        let progress = self.thumb_progress.clone();
        let waker = self.waker.clone();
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
                    progress.fetch_add(1, Ordering::Relaxed);
                    waker();
                }
            }
        });
    }

    // ---------- files ----------
    pub fn open(&mut self, path: PathBuf) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Some(dir) = abs.parent() {
            self.files = list_media(dir);
        }
        let name = lname(&abs);
        self.fidx = self.files.iter().position(|p| lname(p) == name).unwrap_or_else(|| {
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
        self.cmds.push(Cmd::SetTitle(format!("{} - {}", self.cur_name(), APP_NAME)));
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let waker2 = waker.clone();
        std::thread::spawn(move || {
            let res = media::load(&path, waker2);
            let _ = tx.send(Loaded { gen, path, res });
            waker();
        });
        self.dirty = true;
    }

    fn navigate(&mut self, dir: isize) {
        let Some(cur) = self.cur_path.clone() else { return };
        if let Some(d) = cur.parent() {
            self.files = list_media(d);
        }
        let name = lname(&cur);
        let at = self.files.iter().position(|p| lname(p) == name);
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
        self.player = None;
        self.still = None;
        self.video = None;
        let meta = std::fs::metadata(&b.path).ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let created = crate::plat::local_time(meta.as_ref().map(|m| m.created()).unwrap_or(Err(std::io::ErrorKind::Other.into())));
        let modified = crate::plat::local_time(meta.as_ref().map(|m| m.modified()).unwrap_or(Err(std::io::ErrorKind::Other.into())));
        let dir = b.path.to_string_lossy().into_owned();
        match b.res {
            Ok(m) => {
                let mut rows: Vec<(&'static str, String)> = vec![("File size", fmt_size(size))];
                match m {
                    Media::Gif(g) => {
                        rows.push(("Frames", g.frames.len().to_string()));
                        rows.push(("Directory", dir));
                        rows.push(("Dimensions", format!("{} x {}", g.w, g.h)));
                        rows.push(("Bit depth", g.depth.to_string()));
                        let mut p = Player::new(Arc::new(g), true);
                        p.advance();
                        self.player = Some(p);
                        self.playing = !self.drawer_open;
                        self.resume_after_drawer = false;
                        self.schedule(Instant::now());
                        if self.drawer_open {
                            self.start_thumbs();
                        }
                    }
                    Media::Still(st) => {
                        rows.push(("Format", st.format.to_string()));
                        rows.push(("Directory", dir));
                        rows.push(("Dimensions", format!("{} x {}", st.w, st.h)));
                        self.still = Some(st);
                        self.playing = false;
                        self.drawer_open = false;
                    }
                    Media::Video(h) => {
                        let h_audio = h.info.has_audio;
                        rows.push(("Duration", fmt_clock(h.info.duration)));
                        rows.push(("Directory", dir));
                        rows.push(("Dimensions", format!("{} x {}", h.info.w, h.info.h)));
                        rows.push(("Frame rate", format!("{} fps", fmt_fps(h.info.fps))));
                        rows.push(("Codec", h.info.codec.clone()));
                        self.video = Some(VideoState {
                            h,
                            canvas: Vec::new(),
                            cw: 0,
                            ch: 0,
                            cur: 0.0,
                            t0: 0.0,
                            base: Instant::now(),
                            gen: 0,
                            awaiting: true,
                            ended: false,
                            queue: VecDeque::new(),
                            drag: None,
                            audio: if h_audio { Some(Audio::new(b.path.clone())) } else { None },
                        });
                        self.playing = true;
                        self.drawer_open = false;
                        if let Some((t, play)) = self.pending_resume.take() {
                            self.video_seek(t);
                            self.playing = play;
                        }
                    }
                }
                rows.push(("Date created", created));
                rows.push(("Date modified", modified));
                self.info = Some(InfoData { size_text: fmt_size(size), rows });
            }
            Err(e) => {
                self.info = None;
                self.info_open = false;
                self.shot_open = false;
                self.drawer_open = false;
                self.err = Some(format!("Couldn't open this file\n{}", e));
            }
        }
        self.dirty = true;
    }

    // ---------- settings / screenshots ----------
    fn load_settings(&mut self) {
        let Ok(txt) = std::fs::read_to_string(crate::plat::config_file()) else { return };
        for l in txt.lines() {
            if let Some((k, v)) = l.split_once('=') {
                match k.trim() {
                    "screenshot_dir" if !v.trim().is_empty() => self.shot_dir = v.trim().to_string(),
                    "screenshot_key" => {
                        if let Some(sc) = Shortcut::parse(v.trim()) {
                            self.shot_key = sc;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn save_settings(&self) {
        let f = crate::plat::config_file();
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, format!("screenshot_dir={}\nscreenshot_key={}\n", self.shot_dir, self.shot_key.save()));
    }

    fn capture_screenshot(&mut self) {
        let Some((px, w, h)) = self.canvas() else { return };
        let px = px.to_vec();
        let stem = self.cur_path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Screenshot".into());
        let (y, mo, d, hh, mi, ss) = crate::plat::local_ymdhms(std::time::SystemTime::now());
        let name = format!("{} {:04}-{:02}-{:02} {:02}.{:02}.{:02}", stem, y, mo, d, hh, mi, ss);
        let dir = PathBuf::from(self.shot_dir.trim());
        let (tx, waker) = (self.shot_tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let r = (|| {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let mut path = dir.join(format!("{}.png", name));
                let mut n = 2;
                while path.exists() {
                    path = dir.join(format!("{} ({}).png", name, n));
                    n += 1;
                }
                media::save_png(&path, w, h, &px)?;
                Ok(path)
            })();
            let _ = tx.send(r);
            waker();
        });
    }

    fn commit_edit(&mut self) {
        if self.shot_editing {
            self.shot_editing = false;
            self.save_settings();
        }
    }

    // ---------- tick ----------
    pub fn tick(&mut self, now: Instant) {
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
        if self.mode == Mode::Viewer && !self.check_started && self.w > 0 {
            self.check_started = true; // after the first frame, so launching is never delayed
            self.start_check();
        }
        let mut vid_dirty = false;
        if let Some(v) = &mut self.video {
            let speed = SPEEDS[self.speed_i] as f64;
            if v.awaiting {
                if let Some(f) = v.queue.pop_front() {
                    v.cur = f.pts;
                    v.t0 = f.pts;
                    v.base = now;
                    v.awaiting = false;
                    if self.playing && SPEEDS[self.speed_i] == 1.0 {
                        if let Some(a) = &mut v.audio {
                            v.base = now + Duration::from_secs_f64(a.start(f.pts));
                        }
                    }
                    v.cw = f.w;
                    v.ch = f.h;
                    v.canvas = f.px;
                    vid_dirty = true;
                }
            } else if self.playing {
                let t = v.t0 + now.duration_since(v.base).as_secs_f64() * speed;
                let mut shown = false;
                while v.queue.front().map(|f| f.pts <= t + 0.0005).unwrap_or(false) {
                    let f = v.queue.pop_front().unwrap();
                    v.cur = f.pts;
                    v.cw = f.w;
                    v.ch = f.h;
                    v.canvas = f.px;
                    shown = true;
                }
                if shown {
                    vid_dirty = true;
                } else if v.ended && v.queue.is_empty() {
                    self.playing = false;
                    if let Some(a) = &mut v.audio {
                        a.stop();
                    }
                    v.cur = v.h.info.duration;
                    vid_dirty = true;
                }
            }
        }
        if vid_dirty {
            self.dirty = true;
        }
        self.pump_video();
        if self.shot_open && !matches!(self.kind(), Kind::Gif | Kind::Video) {
            self.shot_open = false;
            self.commit_edit();
            self.shot_capturing = false;
        }
        if let Some((t, _)) = self.shot_flash {
            if t.elapsed() > Duration::from_millis(1600) {
                self.shot_flash = None;
                self.dirty = true;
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
        let st_t = if self.shot_open { 1.0 } else { 0.0 };
        if self.shot_t != st_t {
            self.shot_t += (st_t - self.shot_t) * (1.0 - (-dt * 12.0).exp());
            if (st_t - self.shot_t).abs() < 0.002 {
                self.shot_t = st_t;
            }
            anim = true;
        }
        let up_t = if self.upd_open { 1.0 } else { 0.0 };
        if self.upd_t != up_t {
            self.upd_t += (up_t - self.upd_t) * (1.0 - (-dt * 12.0).exp());
            if (up_t - self.upd_t).abs() < 0.002 {
                self.upd_t = up_t;
            }
            anim = true;
        }
        if let Some(t) = self.upd_flash {
            if t.elapsed() > Duration::from_millis(2000) {
                self.upd_flash = None;
                self.dirty = true;
            }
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
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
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
        if self.playing {
            if let Some(v) = &self.video {
                if !v.awaiting {
                    if let Some(f) = v.queue.front() {
                        let due = v.base + Duration::from_secs_f64(((f.pts - v.t0) / SPEEDS[self.speed_i] as f64).max(0.0));
                        let d = due.saturating_duration_since(now);
                        best = Some(best.map_or(d, |b| b.min(d)));
                    }
                }
            }
        }
        if let Some(t) = self.upd_flash {
            let d = (t + Duration::from_millis(2000)).saturating_duration_since(now);
            best = Some(best.map_or(d, |b| b.min(d)));
        }
        if let Some((t, _)) = self.shot_flash {
            let d = (t + Duration::from_millis(1600)).saturating_duration_since(now);
            best = Some(best.map_or(d, |b| b.min(d)));
        }
        best
    }

    // ---------- render ----------
    pub fn draw(&mut self, px: &mut [u32]) {
        let n = (self.w * self.h) as usize;
        if self.w <= 0 || self.h <= 0 || px.len() < n {
            return;
        }
        self.relayout();
        let s = self.s;
        let mut cv = Canvas::new(&mut px[..n], self.w, self.h);
        cv.fill(C_BG);
        if let (Some((px, mw, mh)), Some(r)) = (self.canvas(), self.image_rect()) {
            cv.image(px, mw, mh, r);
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
                    dyn_texts.push(TextItem { s: format!("#{}", i + 1), r: R::new(cell.x + 6.0 * s, cell.y + 3.0 * s, 40.0 * s, 14.0 * s), color: 0x9a9a9a, px: 10.0, flags: VCENTER | ELLIPSIS, clip: Some(d), alpha: 1.0 });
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
            if let Some((r, rad)) = self.lay.shot {
                cv.rrect(r, rad, C_PILL, 1.0);
            }
            for (r, rad, color, a) in &self.lay.boxes {
                cv.rrect(*r, *rad, *color, *a);
            }
            for (pts, color) in &self.lay.tris {
                cv.triangle(*pts, *color, 1.0);
            }
            for (id, x, y, sz, color, a) in &self.lay.icons {
                cv.icon(*id, *x, *y, *sz, *color, *a);
            }
            if self.shot_editing {
                cv.outline(self.lay.btns[B_SHOT_FIELD], 6.0 * s, 1.5 * s, C_WHITE, 0.55 * self.lay.balpha[B_SHOT_CLOSE]);
            }
            if self.shot_capturing {
                cv.outline(self.lay.btns[B_SHOT_KEY], 6.0 * s, 1.5 * s, C_WHITE, 0.55 * self.lay.balpha[B_SHOT_CLOSE]);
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
            if let Some((x, y)) = self.lay.shot_icon {
                let k = if self.shot_t < 0.001 { self.btn[B_CAM].scale } else { 1.0 };
                cv.icon(I_CAMERA, x, y, 26.0 * s * k, C_ICON, 1.0);
            }
            // buttons: icons + hover outline
            for i in 0..NB {
                if !self.lay.active[i] && self.lay.balpha[i] >= 0.999 {
                    continue;
                }
                let b = self.btn[i];
                let r = self.lay.btns[i];
                let ic = match i {
                    B_SLOWER => Some(I_REWIND),
                    B_FASTER => Some(I_FF),
                    B_PREV => Some(I_SKIPB),
                    B_PLAY => Some(if self.playing { I_PAUSE } else { I_PLAY }),
                    B_NEXT => Some(I_SKIPF),
                    B_MIN => Some(I_MIN),
                    B_MAX => Some(if self.maximized || self.fullscreen { I_RESTORE } else { I_SQUARE }),
                    B_CLOSE | B_INFO_CLOSE | B_SHOT_CLOSE | B_UPD_CLOSE => Some(I_X),
                    _ => None,
                };
                if let Some(id) = ic {
                    cv.icon(id, r.cx(), r.cy(), self.lay.isz[i] * b.scale, self.lay.icol[i], self.lay.balpha[i]);
                }
                if b.hover > 0.01 && i != B_SEEK && i != B_GITHUB && !(i == B_CAM && self.shot_t > 0.01) && !(i == B_UPD && self.upd_t > 0.01) {
                    let o = r.scaled(b.scale);
                    if i == B_TAB {
                        cv.clip = (o.x as i32 - 1, o.y as i32 - 1, (o.x + o.w) as i32 + 1, (o.y + o.h) as i32);
                        cv.outline(R::new(o.x, o.y, o.w, o.h + 20.0 * s), 10.0 * s, 1.5 * s, C_WHITE, 0.38 * b.hover);
                        cv.clip = (0, 0, self.w, self.h);
                    } else {
                        let rad = if matches!(i, B_INFO | B_CAM | B_UPD | B_OPEN | B_CHECK | B_RETRY) { 10.0 } else if i == B_SHOT_FIELD || i == B_SHOT_KEY { 6.0 } else { 8.0 } * s;
                        cv.outline(o, rad, 1.5 * s, self.lay.ocol[i], 0.38 * b.hover * self.lay.balpha[i]);
                    }
                }
            }
        }
        // text (UI layer)
        if draw_ui {
            let texts = std::mem::take(&mut self.texts);
            for t in texts.iter().chain(dyn_texts.iter()) {
                draw_text_item(&mut self.te, &mut cv, s, t);
            }
            self.texts = texts;
            // cross-fade the whole UI layer against the plain scene
            if fading {
                let a = (ua * 256.0) as i32;
                for (d, b) in cv.px.iter_mut().zip(self.base.iter()) {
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
        if self.kind() == Kind::None && self.mode == Mode::Viewer && !self.welcome() {
            let msg = self.err.clone().unwrap_or_else(|| if self.cur_path.is_some() { "Loading\u{2026}".into() } else { "Drop a GIF, image or video here".into() });
            let c = R::new(8.0 * s, self.h as f32 * 0.5 - 60.0 * s, self.w as f32 - 16.0 * s, 120.0 * s);
            let t = TextItem { s: msg, r: c, color: C_DIM, px: 14.0, flags: CENTER | VCENTER | WRAP, clip: None, alpha: 1.0 };
            draw_text_item(&mut self.te, &mut cv, s, &t);
        }
        self.dirty = false;
    }

    // ---------- input ----------
    fn action(&mut self, i: usize) {
        if i != B_SHOT_FIELD {
            self.commit_edit();
        }
        if i != B_SHOT_KEY {
            self.shot_capturing = false;
        }
        match i {
            B_INFO => self.info_open = true,
            B_INFO_CLOSE => self.info_open = false,
            B_SLOWER => {
                self.speed_i = self.speed_i.saturating_sub(1);
                self.speed_changed();
            }
            B_FASTER => {
                self.speed_i = (self.speed_i + 1).min(SPEEDS.len() - 1);
                self.speed_changed();
            }
            B_SPEED => {
                self.speed_i = SPEED_DEFAULT;
                self.speed_changed();
            }
            B_PREV => self.step(-1),
            B_NEXT => self.step(1),
            B_PLAY => {
                self.resume_after_drawer = false;
                let v = !self.playing;
                self.set_playing(v);
            }
            B_MIN => self.cmds.push(Cmd::Minimize),
            B_MAX => {
                if self.fullscreen {
                    self.cmds.push(Cmd::ToggleFullscreen);
                } else {
                    self.cmds.push(Cmd::ToggleMaximize);
                }
            }
            B_CLOSE => self.cmds.push(Cmd::Close),
            B_TAB => self.toggle_drawer(),
            B_CAM => self.shot_open = true,
            B_SHOT_CLOSE => self.shot_open = false,
            B_SHOT_FIELD => self.shot_editing = true,
            B_SHOT_KEY => self.shot_capturing = true,
            B_CAPTURE => self.capture_screenshot(),
            B_UPD => self.upd_open = true,
            B_UPD_CLOSE => self.upd_open = false,
            B_UPD_HIDE => {
                self.upd_open = false;
                self.upd_hidden = true;
            }
            B_UPD_GO => self.begin_update(),
            B_OPEN => self.cmds.push(Cmd::OpenDialog),
            B_CHECK => {
                if matches!(self.upd, UpdState::Available(_)) {
                    self.begin_update();
                } else {
                    self.start_check();
                }
            }
            B_GITHUB => self.cmds.push(Cmd::OpenUrl(update::repo_url())),
            B_RETRY => {
                if let Some(u) = self.updater.take() {
                    let a = u.args.clone();
                    self.spawn_updater(a);
                }
            }
            B_COPYLOG => {
                if let Some(u) = &self.updater {
                    self.cmds.push(Cmd::SetClipboard(u.log.join("\n")));
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn seek_time_at(&self, x: f32) -> Option<f64> {
        let tr = self.lay.seek_track?;
        let d = self.video.as_ref()?.h.info.duration;
        let f = ((x - tr.x - 3.0 * self.s) / (tr.w - 6.0 * self.s)).clamp(0.0, 1.0) as f64;
        Some(f * d)
    }

    pub fn mouse_move(&mut self, x: f32, y: f32, btns: u8) {
        let left_down = btns & BTN_LEFT != 0;
        self.relayout();
        let h = self.hit_test(x, y);
        if h != self.hit {
            if matches!(h, Hit::Cell(_)) {
                self.cell_h = 0.0;
            }
            self.hit = h;
            self.dirty = true;
            self.animating = true;
        }
        let pannable = self.media_size().map(|(mw, mh)| (mw as f32 * self.scale > self.w as f32 + 0.5) || (mh as f32 * self.scale > self.h as f32 + 0.5)).unwrap_or(false);
        let mut start_drag = false;
        let mut seek_x: Option<f32> = None;
        match &mut self.down {
            Down::Seek => {
                if left_down {
                    seek_x = Some(x);
                }
            }
            Down::Pan { lx, ly } => {
                if btns & (BTN_RIGHT | BTN_MIDDLE) != 0 {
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
        if let Some(sx) = seek_x {
            if let Some(t) = self.seek_time_at(sx) {
                if let Some(v) = &mut self.video {
                    v.drag = Some(t);
                }
                let now = Instant::now();
                if now.duration_since(self.seek_last) > Duration::from_millis(120) {
                    self.video_seek(t);
                    self.seek_last = now;
                }
                self.dirty = true;
            }
        }
        self.clamp_pan();
        if start_drag {
            self.down = Down::None;
            self.dirty = true;
            self.cmds.push(Cmd::DragWindow);
        }
    }

    fn clamp_pan(&mut self) {
        if !self.zoom_user {
            return;
        }
        if let Some((mw, mh)) = self.media_size() {
            let s = self.s;
            let mx = (self.w as f32 + mw as f32 * self.scale) * 0.5 - 48.0 * s;
            let my = (self.h as f32 + mh as f32 * self.scale) * 0.5 - 48.0 * s;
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
    }

    fn on_pan_up(&mut self) {
        if matches!(self.down, Down::Pan { .. }) {
            self.down = Down::None;
        }
    }

    fn on_down(&mut self, x: f32, y: f32) {
        self.relayout();
        let h = self.hit_test(x, y);
        self.hit = h;
        if self.shot_editing && h != Hit::Btn(B_SHOT_FIELD) {
            self.commit_edit();
        }
        if self.shot_capturing && h != Hit::Btn(B_SHOT_KEY) {
            self.shot_capturing = false;
        }
        match h {
            Hit::Btn(B_SEEK) => {
                self.down = Down::Seek;
                if let Some(t) = self.seek_time_at(x) {
                    if let Some(v) = &mut self.video {
                        v.drag = Some(t);
                    }
                    self.video_seek(t);
                    self.seek_last = Instant::now();
                }
            }
            Hit::Btn(i) => {
                self.down = Down::Btn(i);
                self.btn[i].pressed = true;
            }
            Hit::Cell(i) => self.down = Down::Cell(i),
            Hit::Ui => self.down = Down::Ui { x, y },
            Hit::Image | Hit::None => self.down = Down::Image { x, y, lx: x, ly: y, on_img: h == Hit::Image, panning: false },
        }
        self.animating = true;
        self.dirty = true;
    }

    fn on_up(&mut self, x: f32, y: f32) {
        let d = self.down;
        self.down = Down::None;
        self.relayout();
        let h = self.hit_test(x, y);
        match d {
            Down::Btn(i) => {
                self.btn[i].pressed = false;
                if h == Hit::Btn(i) {
                    self.action(i);
                }
            }
            Down::Seek => {
                if let Some(t) = self.seek_time_at(x) {
                    self.video_seek(t);
                }
                if let Some(v) = &mut self.video {
                    v.drag = None;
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

    pub fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        self.relayout();
        if self.ui_visible && self.drawer_t > 0.5 && self.lay.drawer.contains(x, y) {
            let (_, pitch, _, _) = self.cell_geom();
            self.drawer_scroll = (self.drawer_scroll - notches * pitch * 1.5).clamp(0.0, self.max_scroll());
            self.dirty = true;
            return;
        }
        if self.media_size().is_none() {
            return;
        }
        let old = self.scale;
        let new = (old * 1.1f32.powf(notches)).clamp(0.02, 64.0);
        let (cx, cy) = (self.w as f32 * 0.5, self.h as f32 * 0.5);
        let (ux, uy) = ((x - cx - self.pan.0) / old, (y - cy - self.pan.1) / old);
        self.pan = (x - cx - ux * new, y - cy - uy * new);
        self.scale = new;
        self.zoom_user = true;
        self.dirty = true;
    }

    pub fn key(&mut self, k: Key, m: Mods, repeat: bool) {
        if self.shot_capturing {
            match k {
                Key::Escape => self.shot_capturing = false,
                _ => {
                    if let Some(name) = key_name(k) {
                        self.shot_key = Shortcut { ctrl: m.ctrl, alt: m.alt, shift: m.shift, key: name };
                        self.shot_capturing = false;
                        self.save_settings();
                    }
                }
            }
            self.dirty = true;
            return;
        }
        if self.shot_editing {
            match k {
                Key::Backspace => {
                    self.shot_dir.pop();
                }
                Key::Enter | Key::Escape => self.commit_edit(),
                Key::Char('V') if m.ctrl => {
                    if let Some(t) = crate::plat::clipboard_text() {
                        self.shot_dir.push_str(t.lines().next().unwrap_or("").trim());
                    }
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }
        let anim = matches!(self.kind(), Kind::Gif | Kind::Video);
        if anim && self.shot_key.matches(k, m) {
            if !repeat {
                self.capture_screenshot();
            }
            return;
        }
        if repeat {
            return;
        }
        match k {
            Key::Left => self.navigate(-1),
            Key::Right => self.navigate(1),
            Key::Space => {
                if anim {
                    self.action(B_PLAY)
                }
            }
            Key::F(11) => self.cmds.push(Cmd::ToggleFullscreen),
            Key::Escape => {
                if self.shot_open {
                    self.shot_open = false;
                } else if self.info_open {
                    self.info_open = false;
                } else if self.drawer_open {
                    self.toggle_drawer();
                } else if self.fullscreen {
                    self.cmds.push(Cmd::ToggleFullscreen);
                }
            }
            Key::Char('0') => self.zoom_user = false,
            _ => {}
        }
        self.dirty = true;
    }

    /// Typed text (only used while the screenshot path field is being edited).
    pub fn text(&mut self, t: &str) {
        if self.shot_editing {
            for c in t.chars() {
                if !c.is_control() {
                    self.shot_dir.push(c);
                }
            }
            self.dirty = true;
        }
    }

    pub fn mouse_down(&mut self, x: f32, y: f32, b: MouseBtn) {
        match b {
            MouseBtn::Left => {
                if !self.native_frame && !self.fullscreen && !self.maximized {
                    if let Some(e) = self.edge_at(x, y) {
                        self.cmds.push(Cmd::DragResize(e));
                        return;
                    }
                }
                if !self.native_frame && self.caption_hit(x, y) {
                    self.cmds.push(Cmd::DragWindow);
                    return;
                }
                self.on_down(x, y);
            }
            _ => self.on_pan_down(x, y),
        }
    }

    pub fn mouse_up(&mut self, x: f32, y: f32, b: MouseBtn) {
        match b {
            MouseBtn::Left => self.on_up(x, y),
            _ => self.on_pan_up(),
        }
    }

    pub fn mouse_leave(&mut self) {
        if matches!(self.down, Down::None) {
            self.hit = Hit::None;
            self.animating = true;
            self.dirty = true;
        }
    }

    pub fn capture_lost(&mut self) {
        if let Down::Btn(i) = self.down {
            self.btn[i].pressed = false;
        }
        self.down = Down::None;
    }

    /// True when (x, y) is in the top strip and not on a button: the shell may use it to drag the window.
    pub fn caption_hit(&mut self, x: f32, y: f32) -> bool {
        self.relayout();
        self.ui_visible && y < 50.0 * self.s && !matches!(self.hit_test(x, y), Hit::Btn(_))
    }

    pub fn edge_at(&self, x: f32, y: f32) -> Option<Edge> {
        let b = 5.0 * self.s;
        let (w, h) = (self.w as f32, self.h as f32);
        let (l, r, t, bt) = (x < b, x >= w - b, y < b, y >= h - b);
        match (l, r, t, bt) {
            (true, _, true, _) => Some(Edge::NW),
            (_, true, true, _) => Some(Edge::NE),
            (true, _, _, true) => Some(Edge::SW),
            (_, true, _, true) => Some(Edge::SE),
            (true, ..) => Some(Edge::W),
            (_, true, ..) => Some(Edge::E),
            (_, _, true, _) => Some(Edge::N),
            (_, _, _, true) => Some(Edge::S),
            _ => None,
        }
    }

    pub fn min_size(&self) -> (i32, i32) {
        if self.mode == Mode::Updater {
            return ((459.0 * self.s) as i32, (198.0 * self.s) as i32);
        }
        ((520.0 * self.s) as i32, (300.0 * self.s) as i32)
    }
}

fn draw_text_item(te: &mut TextEngine, cv: &mut Canvas, s: f32, t: &TextItem) {
    let px = t.px * s;
    let old = cv.clip;
    if let Some(c) = t.clip {
        cv.clip = (old.0.max(c.x as i32), old.1.max(c.y as i32), old.2.min((c.x + c.w) as i32), old.3.min((c.y + c.h) as i32));
    }
    te.draw(cv, &t.s, t.r, px, t.color, t.alpha, t.flags);
    cv.clip = old;
}
