//! Video playback. A backend decodes frames on worker threads and delivers them through a bounded
//! queue as premultiplied-ARGB `u32` canvases; the app owns the clock, seeking UI and display.
//!   * Windows: Media Foundation (built into the OS; H.264, HEVC, ... whatever Windows can decode)
//!   * Unix:    the system `ffmpeg` binary, piping raw BGRA frames
use crate::app::Waker;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct VideoInfo {
    pub w: usize,
    pub h: usize,
    pub duration: f64,
    pub fps: f64,
    pub codec: String,
    pub has_audio: bool,
}

pub struct VFrame {
    pub pts: f64,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    pub gen: u32,
}

pub enum VMsg {
    Frame(VFrame),
    /// the stream of generation `.0` has ended
    Eof(u32),
}

pub(crate) enum Ctl {
    Seek(f64, u32),
}

pub struct VideoHandle {
    pub info: VideoInfo,
    ctl: Sender<Ctl>,
    pub rx: Receiver<VMsg>,
    stop: Arc<AtomicBool>,
}

impl VideoHandle {
    /// Continue playback from `t` seconds; all following messages carry generation `gen`.
    pub fn seek(&self, t: f64, gen: u32) {
        let _ = self.ctl.send(Ctl::Seek(t, gen));
    }
}

impl Drop for VideoHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Queue a message; gives up when `cancel` is raised or the receiver is gone.
#[allow(dead_code)]
pub(crate) fn deliver(mut m: VMsg, tx: &SyncSender<VMsg>, cancel: &AtomicBool, waker: &Waker) -> bool {
    loop {
        match tx.try_send(m) {
            Ok(()) => {
                waker();
                return true;
            }
            Err(TrySendError::Full(x)) => {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                m = x;
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
}

pub fn open(path: &Path, waker: Waker) -> Result<VideoHandle, String> {
    #[cfg(unix)]
    return ffmpeg::open(path, waker);
    #[cfg(windows)]
    return mf::open(path, waker);
}

// ----------------------------------------------------------------------------------------------
#[cfg(unix)]
mod ffmpeg {
    use super::*;
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{channel, sync_channel};

    fn bin() -> String {
        std::env::var("SMV_FFMPEG").unwrap_or_else(|_| "ffmpeg".into())
    }

    struct Probe {
        w: usize,
        h: usize,
        fps: f64,
        duration: f64,
        codec: String,
        has_audio: bool,
    }

    fn parse_time(s: &str) -> Option<f64> {
        let mut it = s.trim().split(':');
        let (h, m, sec) = (it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?);
        Some(h * 3600.0 + m * 60.0 + sec)
    }

    fn probe(path: &Path) -> Result<Probe, String> {
        let out = Command::new(bin())
            .args(["-hide_banner", "-nostdin", "-i"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "Video playback needs ffmpeg installed (for example: sudo apt install ffmpeg).".to_string()
                } else {
                    e.to_string()
                }
            })?;
        let text = String::from_utf8_lossy(&out.stderr).to_string();
        let mut duration = 0.0;
        let (mut w, mut h, mut fps, mut codec, mut rot) = (0usize, 0usize, 0.0f64, String::new(), 0.0f64);
        let mut seen_video = false;
        let has_audio = text.lines().any(|l| l.trim().contains("Audio:"));
        for line in text.lines() {
            let l = line.trim();
            if let Some(i) = l.find("Duration:") {
                if let Some(t) = parse_time(l[i + 9..].split(',').next().unwrap_or("")) {
                    duration = t;
                }
            }
            if !seen_video && l.contains("Video:") && !l.contains("(attached pic)") {
                seen_video = true;
                if let Some(i) = l.find("Video:") {
                    codec = l[i + 6..].trim().split(|c: char| c == ' ' || c == ',').next().unwrap_or("").to_string();
                }
                let clean = l.replace(['[', ']', '(', ')'], " ");
                for tok in clean.split(|c: char| c == ',' || c == ' ') {
                    if let Some((a, b)) = tok.split_once('x') {
                        if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
                            if a >= 16 && b >= 16 && w == 0 {
                                w = a;
                                h = b;
                            }
                        }
                    }
                }
                let toks: Vec<&str> = clean.split(|c: char| c == ',' || c == ' ').filter(|t| !t.is_empty()).collect();
                for (i, t) in toks.iter().enumerate() {
                    if (*t == "fps" || *t == "tbr") && i > 0 {
                        if let Ok(v) = toks[i - 1].parse::<f64>() {
                            if t == &"fps" || fps == 0.0 {
                                fps = v;
                            }
                        }
                    }
                }
            } else if seen_video && l.contains("rotation of") {
                if let Some(i) = l.find("rotation of") {
                    rot = l[i + 11..].split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                }
            }
        }
        if !seen_video || w == 0 {
            let first = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            return Err(if first.is_empty() { "No video stream found".into() } else { first });
        }
        if (rot.abs() - 90.0).abs() < 1.0 {
            std::mem::swap(&mut w, &mut h);
        }
        if fps <= 0.0 {
            fps = 30.0;
        }
        Ok(Probe { w, h, fps, duration, codec, has_audio })
    }

    struct Session {
        child: Child,
        cancel: Arc<AtomicBool>,
    }

    impl Session {
        fn end(mut self) {
            self.cancel.store(true, Ordering::Relaxed);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn start(path: &Path, t: f64, gen: u32, (tw, th): (usize, usize), fps: f64, tx: SyncSender<VMsg>, waker: Waker) -> Result<Session, String> {
        let mut cmd = Command::new(bin());
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if t > 0.0 {
            cmd.arg("-ss").arg(format!("{:.3}", t));
        }
        cmd.arg("-i").arg(path);
        cmd.args(["-an", "-sn", "-dn", "-vf"]).arg(format!("scale={}:{}", tw, th));
        cmd.args(["-f", "rawvideo", "-pix_fmt", "bgra", "-"]);
        cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let mut out = child.stdout.take().ok_or("no ffmpeg output")?;
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::Builder::new()
            .name("video-read".into())
            .spawn(move || {
                let n = tw * th * 4;
                let mut k = 0u64;
                loop {
                    let mut buf = vec![0u8; n];
                    if out.read_exact(&mut buf).is_err() {
                        if !c2.load(Ordering::Relaxed) {
                            deliver(VMsg::Eof(gen), &tx, &c2, &waker);
                        }
                        return;
                    }
                    let px: Vec<u32> = buf.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 255])).collect();
                    let f = VFrame { pts: t + k as f64 / fps, w: tw, h: th, px, gen };
                    k += 1;
                    if !deliver(VMsg::Frame(f), &tx, &c2, &waker) {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Session { child, cancel })
    }

    pub fn open(path: &Path, waker: Waker) -> Result<VideoHandle, String> {
        let p = probe(path)?;
        // keep the pipe light: cap the decoded size
        let (mut tw, mut th) = (p.w, p.h);
        if tw > 1920 {
            th = (th * 1920 / tw).max(2);
            tw = 1920;
        }
        let (tw, th) = (tw & !1, th & !1);
        let (ftx, frx) = sync_channel::<VMsg>(4);
        let (ctx, crx) = channel::<Ctl>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let path = path.to_path_buf();
        let first = start(&path, 0.0, 0, (tw, th), p.fps, ftx.clone(), waker.clone())?;
        std::thread::Builder::new()
            .name("video-ctl".into())
            .spawn(move || {
                let mut cur = Some(first);
                loop {
                    match crx.recv_timeout(Duration::from_millis(200)) {
                        Ok(Ctl::Seek(mut t, mut g)) => {
                            // coalesce queued seeks
                            while let Ok(Ctl::Seek(t2, g2)) = crx.try_recv() {
                                t = t2;
                                g = g2;
                            }
                            if let Some(s) = cur.take() {
                                s.end();
                            }
                            cur = start(&path, t, g, (tw, th), p.fps, ftx.clone(), waker.clone()).ok();
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if stop2.load(Ordering::Relaxed) {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                if let Some(s) = cur.take() {
                    s.end();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(VideoHandle { info: VideoInfo { w: p.w, h: p.h, duration: p.duration, fps: p.fps, codec: p.codec, has_audio: p.has_audio }, ctl: ctx, rx: frx, stop })
    }
}

// ----------------------------------------------------------------------------------------------
#[cfg(windows)]
mod mf {
    use super::*;
    use std::mem::ManuallyDrop;
    use std::sync::mpsc::{channel, sync_channel, TryRecvError};
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::VT_I8;

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
    const MEDIASRC: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

    fn es(e: windows::core::Error) -> String {
        e.message().to_string()
    }

    #[derive(Clone, Copy)]
    struct Fmt {
        w: usize,
        h: usize,
        stride: i32,
    }

    unsafe fn query_fmt(r: &IMFSourceReader) -> Result<Fmt, String> {
        let mt = r.GetCurrentMediaType(VIDEO).map_err(es)?;
        let sz = mt.GetUINT64(&MF_MT_FRAME_SIZE).map_err(es)?;
        let (w, h) = ((sz >> 32) as usize, (sz & 0xFFFF_FFFF) as usize);
        let stride = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|v| v as i32).unwrap_or((w * 4) as i32);
        Ok(Fmt { w, h, stride })
    }

    unsafe fn open_reader(path: &Path) -> Result<(IMFSourceReader, Fmt, VideoInfo), String> {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 2).map_err(es)?;
        let attrs = attrs.ok_or("Couldn't create attributes")?;
        // lets the reader convert whatever the decoder produces (YUV) to RGB for us
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(es)?;
        let wpath: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wpath.as_ptr()), &attrs).map_err(|e| format!("Windows can't open this video ({})", es(e)))?;
        reader.SetStreamSelection(ALL, false).map_err(es)?;
        reader.SetStreamSelection(VIDEO, true).map_err(es)?;
        // codec name from the native (compressed) type
        let mut codec = "video".to_string();
        if let Ok(nt) = reader.GetNativeMediaType(VIDEO, 0) {
            if let Ok(sub) = nt.GetGUID(&MF_MT_SUBTYPE) {
                codec = if sub == MFVideoFormat_H264 {
                    "H.264".into()
                } else if sub == MFVideoFormat_HEVC {
                    "HEVC".into()
                } else if sub == MFVideoFormat_VP90 {
                    "VP9".into()
                } else if sub == MFVideoFormat_MPEG2 {
                    "MPEG-2".into()
                } else {
                    "video".into()
                };
            }
        }
        let mt = MFCreateMediaType().map_err(es)?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(es)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(es)?;
        reader.SetCurrentMediaType(VIDEO, None, &mt).map_err(|e| format!("Couldn't decode this video ({})", es(e)))?;
        let f = query_fmt(&reader)?;
        // stride may be negative (bottom-up rows); the read loop flips those
        let cur = reader.GetCurrentMediaType(VIDEO).map_err(es)?;
        let fr = cur.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
        let fps = if (fr & 0xFFFF_FFFF) != 0 { (fr >> 32) as f64 / (fr & 0xFFFF_FFFF) as f64 } else { 30.0 };
        let duration = reader.GetPresentationAttribute(MEDIASRC, &MF_PD_DURATION).map(|pv| pv.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7).unwrap_or(0.0);
        if f.w == 0 || f.h == 0 {
            return Err("The video has no picture".into());
        }
        let has_audio = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0).is_ok();
        let info = VideoInfo { w: f.w, h: f.h, duration, fps: if fps > 0.0 { fps } else { 30.0 }, codec, has_audio };
        Ok((reader, f, info))
    }

    unsafe fn seek_to(r: &IMFSourceReader, t: f64) {
        let mut pv = PROPVARIANT::default();
        pv.Anonymous.Anonymous = ManuallyDrop::new(PROPVARIANT_0_0 {
            vt: VT_I8,
            wReserved1: 0,
            wReserved2: 0,
            wReserved3: 0,
            Anonymous: PROPVARIANT_0_0_0 { hVal: (t * 1e7) as i64 },
        });
        let _ = r.SetCurrentPosition(&GUID::zeroed(), &pv);
    }

    fn send(mut m: VMsg, tx: &SyncSender<VMsg>, ctl: &Receiver<Ctl>, stop: &AtomicBool, stash: &mut Option<(f64, u32)>, waker: &Waker) -> bool {
        loop {
            match tx.try_send(m) {
                Ok(()) => {
                    waker();
                    return true;
                }
                Err(TrySendError::Full(x)) => {
                    m = x;
                    if stop.load(Ordering::Relaxed) {
                        return false;
                    }
                    match ctl.try_recv() {
                        Ok(Ctl::Seek(t, g)) => {
                            *stash = Some((t, g));
                            return false;
                        }
                        Err(TryRecvError::Disconnected) => return false,
                        Err(TryRecvError::Empty) => {}
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(TrySendError::Disconnected(_)) => {
                    stop.store(true, Ordering::Relaxed);
                    return false;
                }
            }
        }
    }

    fn worker(path: std::path::PathBuf, tx: SyncSender<VMsg>, ctl: Receiver<Ctl>, stop: Arc<AtomicBool>, waker: Waker, itx: Sender<Result<VideoInfo, String>>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                let _ = itx.send(Err(es(e)));
                return;
            }
            let (reader, mut fmt, info) = match open_reader(&path) {
                Ok(x) => x,
                Err(e) => {
                    let _ = itx.send(Err(e));
                    return;
                }
            };
            let _ = itx.send(Ok(info));
            let (mut gen, mut skip, mut eof) = (0u32, -1.0f64, false);
            let mut stash: Option<(f64, u32)> = None;
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                loop {
                    match ctl.try_recv() {
                        Ok(Ctl::Seek(t, g)) => stash = Some((t, g)),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                if let Some((t, g)) = stash.take() {
                    seek_to(&reader, t);
                    gen = g;
                    skip = t - 0.002;
                    eof = false;
                }
                if eof {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let (mut flags, mut ts) = (0u32, 0i64);
                let mut sample: Option<IMFSample> = None;
                if reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() {
                    eof = true;
                    send(VMsg::Eof(gen), &tx, &ctl, &stop, &mut stash, &waker);
                    continue;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    eof = true;
                    send(VMsg::Eof(gen), &tx, &ctl, &stop, &mut stash, &waker);
                    continue;
                }
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    if let Ok(f) = query_fmt(&reader) {
                        fmt = f;
                    }
                }
                let Some(sample) = sample else { continue };
                let pts = ts as f64 / 1e7;
                if pts < skip {
                    continue;
                }
                let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
                let (mut p, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
                if buf.Lock(&mut p, None, Some(&mut len)).is_err() || p.is_null() {
                    continue;
                }
                let (w, h) = (fmt.w, fmt.h);
                let row = fmt.stride.unsigned_abs() as usize;
                let mut px = vec![0u32; w * h];
                if row >= w * 4 && (row * h) as u32 <= len {
                    for y in 0..h {
                        let mem_row = if fmt.stride >= 0 { y } else { h - 1 - y };
                        let line = std::slice::from_raw_parts(p.add(mem_row * row), w * 4);
                        for (x, c) in line.chunks_exact(4).enumerate() {
                            px[y * w + x] = u32::from_le_bytes([c[0], c[1], c[2], 255]);
                        }
                    }
                }
                let _ = buf.Unlock();
                send(VMsg::Frame(VFrame { pts, w, h, px, gen }), &tx, &ctl, &stop, &mut stash, &waker);
            }
        }
    }

    pub fn open(path: &Path, waker: Waker) -> Result<VideoHandle, String> {
        let (ftx, frx) = sync_channel::<VMsg>(4);
        let (ctx, crx) = channel::<Ctl>();
        let (itx, irx) = channel::<Result<VideoInfo, String>>();
        let stop = Arc::new(AtomicBool::new(false));
        let (p, st) = (path.to_path_buf(), stop.clone());
        std::thread::Builder::new().name("video-mf".into()).spawn(move || worker(p, ftx, crx, st, waker, itx)).map_err(|e| e.to_string())?;
        let info = irx.recv_timeout(Duration::from_secs(20)).map_err(|_| "Timed out opening the video".to_string())??;
        Ok(VideoHandle { info, ctl: ctx, rx: frx, stop })
    }
}
