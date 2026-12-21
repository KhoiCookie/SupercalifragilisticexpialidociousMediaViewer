//! Audio for video files. The audio track is decoded to 48 kHz stereo 16-bit PCM and played by the OS:
//!   * Windows: Media Foundation (decode) + waveOut (output)
//!   * Unix:    the system `ffmpeg` (decode) + ALSA via dlopen (output; PulseAudio/PipeWire expose ALSA)
//! Playback is started/stopped by the app whenever the video clock (re)starts, so the two stay aligned.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

pub struct Audio {
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Audio {
    pub fn new(path: PathBuf) -> Audio {
        Audio { path, cancel: Arc::new(AtomicBool::new(true)), handle: None }
    }

    /// Begin playing from `t` seconds. Returns the expected start-up delay (seconds) so the caller can
    /// hold the video back by the same amount.
    pub fn start(&mut self, t: f64) -> f64 {
        self.stop();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let (path, prev) = (self.path.clone(), self.handle.take());
        self.handle = std::thread::Builder::new().name("audio".into()).spawn(move || sys::session(path, t, cancel, prev)).ok();
        sys::LATENCY
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

// ----------------------------------------------------------------------------------------------
#[cfg(unix)]
mod sys {
    use super::*;
    use std::ffi::{c_void, CString};
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    pub const LATENCY: f64 = 0.25;

    type Pcm = *mut c_void;
    struct Alsa {
        open: unsafe extern "C" fn(*mut Pcm, *const std::ffi::c_char, i32, i32) -> i32,
        set_params: unsafe extern "C" fn(Pcm, i32, i32, u32, u32, i32, u32) -> i32,
        writei: unsafe extern "C" fn(Pcm, *const c_void, u64) -> i64,
        recover: unsafe extern "C" fn(Pcm, i32, i32) -> i32,
        drain: unsafe extern "C" fn(Pcm) -> i32,
        drop_: unsafe extern "C" fn(Pcm) -> i32,
        close: unsafe extern "C" fn(Pcm) -> i32,
    }

    fn load() -> Option<Alsa> {
        unsafe {
            let name = CString::new("libasound.so.2").ok()?;
            let h = libc::dlopen(name.as_ptr(), libc::RTLD_NOW);
            if h.is_null() {
                return None;
            }
            let sym = |n: &str| -> *mut c_void {
                let c = CString::new(n).unwrap();
                libc::dlsym(h, c.as_ptr())
            };
            let (a, b, c, d, e, f, g) = (
                sym("snd_pcm_open"),
                sym("snd_pcm_set_params"),
                sym("snd_pcm_writei"),
                sym("snd_pcm_recover"),
                sym("snd_pcm_drain"),
                sym("snd_pcm_drop"),
                sym("snd_pcm_close"),
            );
            if [a, b, c, d, e, f, g].iter().any(|p| p.is_null()) {
                return None;
            }
            Some(Alsa {
                open: std::mem::transmute(a),
                set_params: std::mem::transmute(b),
                writei: std::mem::transmute(c),
                recover: std::mem::transmute(d),
                drain: std::mem::transmute(e),
                drop_: std::mem::transmute(f),
                close: std::mem::transmute(g),
            })
        }
    }

    static ALSA: OnceLock<Option<Alsa>> = OnceLock::new();

    fn read_full(r: &mut impl Read, buf: &mut [u8]) -> usize {
        let mut n = 0;
        while n < buf.len() {
            match r.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        n
    }

    pub fn session(path: PathBuf, t: f64, cancel: Arc<AtomicBool>, prev: Option<JoinHandle<()>>) {
        if let Some(p) = prev {
            let _ = p.join(); // never have two sessions on the sound device at once
        }
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(alsa) = ALSA.get_or_init(load).as_ref() else { return };
        let ffmpeg = std::env::var("SMV_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if t > 0.0 {
            cmd.arg("-ss").arg(format!("{:.3}", t));
        }
        cmd.arg("-i").arg(&path).args(["-vn", "-sn", "-dn", "-f", "s16le", "-ac", "2", "-ar", "48000", "-"]);
        let Ok(mut child) = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn() else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let dev = CString::new(std::env::var("SMV_AUDIO_DEVICE").unwrap_or_else(|_| "default".into())).unwrap_or_default();
        let mut pcm: Pcm = std::ptr::null_mut();
        unsafe {
            if (alsa.open)(&mut pcm, dev.as_ptr(), 0, 0) < 0 || pcm.is_null() {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            // S16_LE (2), RW_INTERLEAVED (3), 2 channels, 48 kHz, allow resampling, 100 ms latency
            if (alsa.set_params)(pcm, 2, 3, 2, 48000, 1, 100_000) < 0 {
                (alsa.close)(pcm);
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            let log = std::env::var_os("SMV_AUDIO_LOG").is_some();
            let mut total = 0usize;
            let mut buf = vec![0u8; 4096 * 4];
            'outer: loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let n = read_full(&mut out, &mut buf);
                if n < 4 {
                    break;
                }
                let frames = n / 4;
                let mut off = 0usize;
                while off < frames {
                    if cancel.load(Ordering::Relaxed) {
                        break 'outer;
                    }
                    let r = (alsa.writei)(pcm, buf.as_ptr().add(off * 4) as *const c_void, (frames - off) as u64);
                    if r < 0 {
                        if (alsa.recover)(pcm, r as i32, 1) < 0 {
                            break 'outer;
                        }
                    } else {
                        off += r as usize;
                    }
                }
                total += frames;
            }
            if log {
                eprintln!("audio: wrote {} frames ({:.2}s) from t={:.2}", total, total as f64 / 48000.0, t);
            }
            if cancel.load(Ordering::Relaxed) {
                (alsa.drop_)(pcm);
            } else {
                (alsa.drain)(pcm);
            }
            (alsa.close)(pcm);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

// ----------------------------------------------------------------------------------------------
#[cfg(windows)]
mod sys {
    use super::*;
    use std::mem::ManuallyDrop;
    use std::time::Duration;
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::VT_I8;
    use windows_sys::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_MAPPER,
    };

    pub const LATENCY: f64 = 0.12;
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
    const WHDR_DONE: u32 = 1;

    unsafe fn open_audio(path: &std::path::Path) -> Option<IMFSourceReader> {
        let wpath: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wpath.as_ptr()), None).ok()?;
        reader.SetStreamSelection(ALL, false).ok()?;
        reader.SetStreamSelection(AUDIO, true).ok()?;
        let mt = MFCreateMediaType().ok()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).ok()?;
        mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).ok()?;
        mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000).ok()?;
        mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
        mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).ok()?;
        mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000).ok()?;
        reader.SetCurrentMediaType(AUDIO, None, &mt).ok()?;
        Some(reader)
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

    struct Slot {
        buf: Vec<u8>,
        hdr: Box<WAVEHDR>,
        queued: bool,
    }

    pub fn session(path: PathBuf, t: f64, cancel: Arc<AtomicBool>, prev: Option<JoinHandle<()>>) {
        if let Some(p) = prev {
            let _ = p.join();
        }
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
                return;
            }
            let Some(reader) = open_audio(&path) else { return };
            if t > 0.05 {
                seek_to(&reader, t);
            }
            let fmt = WAVEFORMATEX { wFormatTag: 1, nChannels: 2, nSamplesPerSec: 48000, nAvgBytesPerSec: 192_000, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
            let mut dev: HWAVEOUT = std::ptr::null_mut();
            if waveOutOpen(&mut dev, WAVE_MAPPER, &fmt, 0, 0, 0) != 0 {
                return;
            }
            let hsz = std::mem::size_of::<WAVEHDR>() as u32;
            let mut slots: Vec<Slot> = (0..8).map(|_| Slot { buf: Vec::new(), hdr: Box::new(std::mem::zeroed()), queued: false }).collect();
            let mut ended = false;
            'run: loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                // find a free slot
                let mut free = None;
                for (i, s) in slots.iter_mut().enumerate() {
                    if !s.queued {
                        free = Some(i);
                        break;
                    }
                    if s.hdr.dwFlags & WHDR_DONE != 0 {
                        waveOutUnprepareHeader(dev, &mut *s.hdr, hsz);
                        s.queued = false;
                        free = Some(i);
                        break;
                    }
                }
                let Some(i) = free else {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                };
                if ended {
                    // wait for the tail to finish playing
                    if slots.iter().all(|s| !s.queued || s.hdr.dwFlags & WHDR_DONE != 0) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let (mut flags, mut ts) = (0u32, 0i64);
                let mut sample: Option<IMFSample> = None;
                if reader.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    ended = true;
                    continue;
                }
                let Some(sample) = sample else { continue };
                let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
                let (mut p, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
                if buf.Lock(&mut p, None, Some(&mut len)).is_err() || p.is_null() {
                    continue;
                }
                let s = &mut slots[i];
                s.buf.clear();
                s.buf.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
                let _ = buf.Unlock();
                if s.buf.is_empty() {
                    continue;
                }
                *s.hdr = std::mem::zeroed();
                s.hdr.lpData = s.buf.as_mut_ptr();
                s.hdr.dwBufferLength = s.buf.len() as u32;
                if waveOutPrepareHeader(dev, &mut *s.hdr, hsz) != 0 {
                    break 'run;
                }
                if waveOutWrite(dev, &mut *s.hdr, hsz) != 0 {
                    waveOutUnprepareHeader(dev, &mut *s.hdr, hsz);
                    break 'run;
                }
                s.queued = true;
            }
            waveOutReset(dev);
            for s in slots.iter_mut() {
                if s.queued {
                    waveOutUnprepareHeader(dev, &mut *s.hdr, hsz);
                }
            }
            waveOutClose(dev);
        }
    }
}
