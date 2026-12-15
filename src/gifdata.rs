use std::path::Path;
use std::sync::Arc;

pub struct Frame {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub delay: u32, // ms
    pub dispose: u8, // 0 none/keep, 2 background, 3 previous
    pub idx: Vec<u8>,
    pub pal: Box<[u32]>, // 256 entries, 0 = transparent, else 0xFFRRGGBB
}

pub struct Gif {
    pub w: usize,
    pub h: usize,
    pub frames: Vec<Frame>,
    pub depth: u32,
}

pub fn load_gif(path: &Path) -> Result<Gif, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut o = gif::DecodeOptions::new();
    o.set_color_output(gif::ColorOutput::Indexed);
    let mut d = o.read_info(&data[..]).map_err(|e| e.to_string())?;
    let (w, h) = (d.width() as usize, d.height() as usize);
    if w == 0 || h == 0 {
        return Err("Empty image".into());
    }
    let gp: Option<Vec<u8>> = d.global_palette().map(|p| p.to_vec());
    let mut frames = Vec::new();
    let mut maxpal = 2usize;
    loop {
        let f = match d.read_next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                if frames.is_empty() {
                    return Err(e.to_string());
                }
                break; // keep what we decoded
            }
        };
        let src: &[u8] = f.palette.as_deref().or(gp.as_deref()).unwrap_or(&[]);
        let n = (src.len() / 3).min(256);
        maxpal = maxpal.max(n);
        let mut pal = vec![0u32; 256];
        for i in 0..n {
            pal[i] = 0xFF00_0000 | (src[i * 3] as u32) << 16 | (src[i * 3 + 1] as u32) << 8 | src[i * 3 + 2] as u32;
        }
        if let Some(t) = f.transparent {
            pal[t as usize] = 0;
        }
        frames.push(Frame {
            x: f.left as usize,
            y: f.top as usize,
            w: f.width as usize,
            h: f.height as usize,
            delay: if f.delay <= 1 { 100 } else { f.delay as u32 * 10 },
            dispose: match f.dispose {
                gif::DisposalMethod::Background => 2,
                gif::DisposalMethod::Previous => 3,
                _ => 0,
            },
            idx: f.buffer.to_vec(),
            pal: pal.into_boxed_slice(),
        });
    }
    if frames.is_empty() {
        return Err("No frames".into());
    }
    let depth = (usize::BITS - (maxpal - 1).leading_zeros()).max(1);
    Ok(Gif { w, h, frames, depth })
}

pub struct Player {
    pub g: Arc<Gif>,
    pub canvas: Vec<u32>,
    prev: Vec<u32>,
    pub cur: usize, // usize::MAX = nothing drawn yet
    cps: Vec<(usize, Vec<u32>)>,
    cp_every: usize,
}

impl Player {
    pub fn new(g: Arc<Gif>, checkpoints: bool) -> Self {
        let n = g.frames.len();
        let bytes = g.w * g.h * 4;
        let max_cp = if checkpoints { (64usize << 20) / bytes.max(1) } else { 0 }.min(48);
        let cp_every = if max_cp == 0 { usize::MAX } else { ((n + max_cp - 1) / max_cp).max(8) };
        Player { canvas: vec![0; g.w * g.h], prev: Vec::new(), cur: usize::MAX, cps: Vec::new(), cp_every, g }
    }

    fn draw(&mut self, i: usize) {
        let g = self.g.clone();
        let f = &g.frames[i];
        if f.dispose == 3 {
            if self.prev.len() != self.canvas.len() {
                self.prev = vec![0; self.canvas.len()];
            }
            self.prev.copy_from_slice(&self.canvas);
        }
        for row in 0..f.h {
            let y = f.y + row;
            if y >= g.h {
                break;
            }
            let Some(src) = f.idx.get(row * f.w..(row + 1) * f.w) else { break };
            if f.x >= g.w {
                break;
            }
            let dst = &mut self.canvas[y * g.w + f.x..(y + 1) * g.w];
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                let c = f.pal[s as usize];
                if c != 0 {
                    *d = c;
                }
            }
        }
        self.cur = i;
    }

    fn dispose_after(&mut self) {
        if self.cur == usize::MAX {
            return;
        }
        let g = self.g.clone();
        let f = &g.frames[self.cur];
        match f.dispose {
            2 => {
                for row in 0..f.h {
                    let y = f.y + row;
                    if y >= g.h {
                        break;
                    }
                    let x1 = (f.x + f.w).min(g.w);
                    if f.x < x1 {
                        self.canvas[y * g.w + f.x..y * g.w + x1].fill(0);
                    }
                }
            }
            3 => {
                if self.prev.len() == self.canvas.len() {
                    self.canvas.copy_from_slice(&self.prev);
                }
            }
            _ => {}
        }
    }

    fn step_to(&mut self, n: usize) {
        if n == 0 {
            self.canvas.fill(0);
        } else {
            self.dispose_after();
            if n % self.cp_every == 0 && !self.cps.iter().any(|c| c.0 == n) {
                self.cps.push((n, self.canvas.clone()));
            }
        }
        self.draw(n);
    }

    /// Advance to the next frame, wrapping at the end.
    pub fn advance(&mut self) {
        let n = if self.cur == usize::MAX { 0 } else { (self.cur + 1) % self.g.frames.len() };
        self.step_to(n);
    }

    pub fn seek(&mut self, i: usize) {
        let i = i.min(self.g.frames.len() - 1);
        if i == self.cur {
            return;
        }
        let cp = self.cps.iter().filter(|c| c.0 <= i).max_by_key(|c| c.0).map(|c| c.0);
        let cpi = cp.unwrap_or(0);
        if self.cur != usize::MAX && self.cur < i && self.cur >= cpi {
            for n in self.cur + 1..=i {
                self.step_to(n);
            }
        } else if let Some(c) = cp {
            let idx = self.cps.iter().position(|x| x.0 == c).unwrap();
            self.canvas.copy_from_slice(&self.cps[idx].1);
            self.draw(c);
            for n in c + 1..=i {
                self.step_to(n);
            }
        } else {
            self.step_to(0);
            for n in 1..=i {
                self.step_to(n);
            }
        }
    }
}

/// Box-filter one destination row. `scx`/`scy` = dest/src scale. Output is premultiplied ARGB.
pub fn box_row(
    src: &[u32], sw: usize, sh: usize, ox: f32, oy: f32, scx: f32, scy: f32,
    x0: i32, x1: i32, y: i32, acc: &mut Vec<[u32; 4]>, out: &mut [u32],
) {
    let sy0 = (((y as f32 - oy) / scy).floor().max(0.0) as usize).min(sh - 1);
    let sy1 = ((((y + 1) as f32 - oy) / scy).ceil().max(0.0) as usize).clamp(sy0 + 1, sh);
    let cx0 = (((x0 as f32 - ox) / scx).floor().max(0.0) as usize).min(sw - 1);
    let cx1 = ((((x1) as f32 - ox) / scx).ceil().max(0.0) as usize).clamp(cx0 + 1, sw);
    acc.clear();
    acc.resize(cx1 - cx0, [0; 4]);
    for sy in sy0..sy1 {
        let row = &src[sy * sw + cx0..sy * sw + cx1];
        for (a, &p) in acc.iter_mut().zip(row) {
            a[0] += p >> 24;
            a[1] += (p >> 16) & 255;
            a[2] += (p >> 8) & 255;
            a[3] += p & 255;
        }
    }
    let rows = (sy1 - sy0) as u32;
    for x in x0..x1 {
        let a = (((x as f32 - ox) / scx).floor().max(0.0) as usize).clamp(cx0, cx1 - 1);
        let b = ((((x + 1) as f32 - ox) / scx).ceil().max(0.0) as usize).clamp(a + 1, cx1);
        let mut s = [0u32; 4];
        for t in &acc[a - cx0..b - cx0] {
            s[0] += t[0];
            s[1] += t[1];
            s[2] += t[2];
            s[3] += t[3];
        }
        let n = (b - a) as u32 * rows;
        out[(x - x0) as usize] = (s[0] / n) << 24 | (s[1] / n) << 16 | (s[2] / n) << 8 | (s[3] / n);
    }
}

pub fn box_scale(src: &[u32], sw: usize, sh: usize, tw: usize, th: usize) -> Vec<u32> {
    let mut out = vec![0u32; tw * th];
    let mut acc = Vec::new();
    for y in 0..th {
        box_row(
            src, sw, sh, 0.0, 0.0, tw as f32 / sw as f32, th as f32 / sh as f32,
            0, tw as i32, y as i32, &mut acc, &mut out[y * tw..(y + 1) * tw],
        );
    }
    out
}
