use crate::gifdata::box_row;

#[derive(Clone, Copy, Default, Debug)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
    pub fn centered(cx: f32, cy: f32, w: f32, h: f32) -> R {
        R { x: cx - w * 0.5, y: cy - h * 0.5, w, h }
    }
    pub fn scaled(&self, k: f32) -> R {
        R::centered(self.cx(), self.cy(), self.w * k, self.h * k)
    }
}

pub const ICON_N: usize = 64;
pub static ICONS: &[u8] = include_bytes!("icons.bin");
pub const I_INFO: usize = 0;
pub const I_REWIND: usize = 1;
pub const I_FF: usize = 2;
pub const I_SKIPB: usize = 3;
pub const I_SKIPF: usize = 4;
pub const I_PAUSE: usize = 5;
pub const I_PLAY: usize = 6;
pub const I_MIN: usize = 7;
pub const I_SQUARE: usize = 8;
pub const I_X: usize = 9;
pub const I_RESTORE: usize = 10;
pub const I_CAMERA: usize = 11;
pub const I_GITHUB: usize = 12;
pub const I_REFRESH: usize = 13;

pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
    pub clip: (i32, i32, i32, i32), // x0,y0,x1,y1
}

#[inline]
fn blend(d: &mut u32, c: u32, a: u32) {
    if a == 0 {
        return;
    }
    let inv = 255 - a;
    let r = (((c >> 16) & 255) * a + ((*d >> 16) & 255) * inv + 127) / 255;
    let g = (((c >> 8) & 255) * a + ((*d >> 8) & 255) * inv + 127) / 255;
    let b = ((c & 255) * a + (*d & 255) * inv + 127) / 255;
    *d = 0xFF00_0000 | r << 16 | g << 8 | b;
}

/// premultiplied ARGB over opaque destination
#[inline]
fn over(d: &mut u32, p: u32) {
    let a = p >> 24;
    if a == 0 {
        return;
    }
    if a == 255 {
        *d = p;
        return;
    }
    let inv = 255 - a;
    let r = ((p >> 16) & 255) + (((*d >> 16) & 255) * inv + 127) / 255;
    let g = ((p >> 8) & 255) + (((*d >> 8) & 255) * inv + 127) / 255;
    let b = (p & 255) + ((*d & 255) * inv + 127) / 255;
    *d = 0xFF00_0000 | r.min(255) << 16 | g.min(255) << 8 | b.min(255);
}

fn sd_rrect(px: f32, py: f32, r: &R, rad: f32) -> f32 {
    let qx = (px - r.cx()).abs() - (r.w * 0.5 - rad);
    let qy = (py - r.cy()).abs() - (r.h * 0.5 - rad);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - rad
}

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], w: i32, h: i32) -> Self {
        Canvas { px, w, h, clip: (0, 0, w, h) }
    }

    pub fn fill(&mut self, c: u32) {
        self.px.fill(0xFF00_0000 | c);
    }

    fn bbox(&self, r: &R, pad: f32) -> (i32, i32, i32, i32) {
        (
            ((r.x - pad).floor() as i32).max(self.clip.0).max(0),
            ((r.y - pad).floor() as i32).max(self.clip.1).max(0),
            ((r.x + r.w + pad).ceil() as i32).min(self.clip.2).min(self.w),
            ((r.y + r.h + pad).ceil() as i32).min(self.clip.3).min(self.h),
        )
    }

    pub fn rrect(&mut self, r: R, rad: f32, color: u32, alpha: f32) {
        let rad = rad.min(r.w * 0.5).min(r.h * 0.5);
        let (x0, y0, x1, y1) = self.bbox(&r, 1.0);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sd_rrect(x as f32 + 0.5, y as f32 + 0.5, &r, rad);
                let cov = (0.5 - d).clamp(0.0, 1.0) * alpha;
                if cov > 0.0 {
                    blend(&mut self.px[(y * self.w + x) as usize], color, (cov * 255.0 + 0.5) as u32);
                }
            }
        }
    }

    pub fn outline(&mut self, r: R, rad: f32, wd: f32, color: u32, alpha: f32) {
        let rad = rad.min(r.w * 0.5).min(r.h * 0.5);
        let (x0, y0, x1, y1) = self.bbox(&r, 1.0);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sd_rrect(x as f32 + 0.5, y as f32 + 0.5, &r, rad);
                let cov = ((0.5 - d).clamp(0.0, 1.0) - (0.5 - d - wd).clamp(0.0, 1.0)) * alpha;
                if cov > 0.0 {
                    blend(&mut self.px[(y * self.w + x) as usize], color, (cov * 255.0 + 0.5) as u32);
                }
            }
        }
    }

    pub fn icon(&mut self, id: usize, cx: f32, cy: f32, size: f32, color: u32, alpha: f32) {
        let mask = &ICONS[id * ICON_N * ICON_N..(id + 1) * ICON_N * ICON_N];
        let r = R::centered(cx, cy, size, size);
        let (x0, y0, x1, y1) = self.bbox(&r, 0.0);
        let k = ICON_N as f32 / size;
        let sample = |u: f32, v: f32| -> f32 {
            let u = (u - 0.5).clamp(0.0, (ICON_N - 1) as f32);
            let v = (v - 0.5).clamp(0.0, (ICON_N - 1) as f32);
            let (iu, iv) = (u as usize, v as usize);
            let (fu, fv) = (u - iu as f32, v - iv as f32);
            let (iu2, iv2) = ((iu + 1).min(ICON_N - 1), (iv + 1).min(ICON_N - 1));
            let g = |x: usize, y: usize| mask[y * ICON_N + x] as f32;
            (g(iu, iv) * (1.0 - fu) + g(iu2, iv) * fu) * (1.0 - fv) + (g(iu, iv2) * (1.0 - fu) + g(iu2, iv2) * fu) * fv
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let u0 = (x as f32 - r.x) * k;
                let v0 = (y as f32 - r.y) * k;
                let s = 0.25 * k;
                let a = (sample(u0 + s, v0 + s) + sample(u0 + 3.0 * s, v0 + s) + sample(u0 + s, v0 + 3.0 * s) + sample(u0 + 3.0 * s, v0 + 3.0 * s))
                    * 0.25
                    / 255.0;
                let cov = a * alpha;
                if cov > 0.003 {
                    blend(&mut self.px[(y * self.w + x) as usize], color, (cov * 255.0 + 0.5) as u32);
                }
            }
        }
    }

    pub fn image(&mut self, src: &[u32], sw: usize, sh: usize, d: R) {
        if sw == 0 || sh == 0 || d.w <= 0.0 || d.h <= 0.0 {
            return;
        }
        let (x0, y0, x1, y1) = self.bbox(&d, 0.0);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let scx = d.w / sw as f32;
        let scy = d.h / sh as f32;
        let (swi, shi) = (sw as i32, sh as i32);
        if scx >= 3.0 || ((scx - 1.0).abs() < 1e-4 && (scy - 1.0).abs() < 1e-4) {
            for y in y0..y1 {
                let sy = ((((y as f32 + 0.5) - d.y) / scy).floor() as i32).clamp(0, shi - 1) as usize;
                for x in x0..x1 {
                    let sx = ((((x as f32 + 0.5) - d.x) / scx).floor() as i32).clamp(0, swi - 1) as usize;
                    over(&mut self.px[(y * self.w + x) as usize], src[sy * sw + sx]);
                }
            }
        } else if scx > 1.0 {
            for y in y0..y1 {
                let fy = (((y as f32 + 0.5) - d.y) / scy - 0.5).clamp(0.0, (sh - 1) as f32);
                let iy = fy as usize;
                let iy2 = (iy + 1).min(sh - 1);
                let wy = ((fy - iy as f32) * 256.0) as u32;
                for x in x0..x1 {
                    let fx = (((x as f32 + 0.5) - d.x) / scx - 0.5).clamp(0.0, (sw - 1) as f32);
                    let ix = fx as usize;
                    let ix2 = (ix + 1).min(sw - 1);
                    let wx = ((fx - ix as f32) * 256.0) as u32;
                    let (p00, p10, p01, p11) = (src[iy * sw + ix], src[iy * sw + ix2], src[iy2 * sw + ix], src[iy2 * sw + ix2]);
                    let mut o = 0u32;
                    for sh_ in [24u32, 16, 8, 0] {
                        let c = |p: u32| (p >> sh_) & 255;
                        let top = c(p00) * (256 - wx) + c(p10) * wx;
                        let bot = c(p01) * (256 - wx) + c(p11) * wx;
                        o |= (((top * (256 - wy) + bot * wy) >> 16).min(255)) << sh_;
                    }
                    over(&mut self.px[(y * self.w + x) as usize], o);
                }
            }
        } else {
            let mut acc = Vec::new();
            let mut row = vec![0u32; (x1 - x0) as usize];
            for y in y0..y1 {
                box_row(src, sw, sh, d.x, d.y, scx, scy, x0, x1, y, &mut acc, &mut row);
                let base = (y * self.w) as usize;
                for (i, &p) in row.iter().enumerate() {
                    over(&mut self.px[base + x0 as usize + i], p);
                }
            }
        }
    }
}

impl<'a> Canvas<'a> {
    /// Blend an 8-bit coverage mask (glyph) at integer position.
    pub fn mask(&mut self, x: i32, y: i32, w: usize, h: usize, cov: &[u8], color: u32, alpha: f32) {
        let a256 = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
        for row in 0..h as i32 {
            let yy = y + row;
            if yy < self.clip.1 || yy >= self.clip.3 {
                continue;
            }
            for col in 0..w as i32 {
                let xx = x + col;
                if xx < self.clip.0 || xx >= self.clip.2 {
                    continue;
                }
                let c = cov[row as usize * w + col as usize] as u32;
                if c == 0 {
                    continue;
                }
                let a = (c * a256) >> 8;
                blend(&mut self.px[(yy * self.w + xx) as usize], color, a.min(255));
            }
        }
    }
}

impl<'a> Canvas<'a> {
    /// Anti-aliased filled triangle (4x4 supersampling).
    pub fn triangle(&mut self, p: [(f32, f32); 3], color: u32, alpha: f32) {
        let minx = p.iter().map(|q| q.0).fold(f32::MAX, f32::min).floor() as i32;
        let maxx = p.iter().map(|q| q.0).fold(f32::MIN, f32::max).ceil() as i32;
        let miny = p.iter().map(|q| q.1).fold(f32::MAX, f32::min).floor() as i32;
        let maxy = p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil() as i32;
        let edge = |a: (f32, f32), b: (f32, f32), x: f32, y: f32| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
        for y in miny.max(self.clip.1)..maxy.min(self.clip.3) {
            for x in minx.max(self.clip.0)..maxx.min(self.clip.2) {
                let mut hit = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let (fx, fy) = (x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0);
                        let (a, b, c) = (edge(p[0], p[1], fx, fy), edge(p[1], p[2], fx, fy), edge(p[2], p[0], fx, fy));
                        if (a >= 0.0 && b >= 0.0 && c >= 0.0) || (a <= 0.0 && b <= 0.0 && c <= 0.0) {
                            hit += 1;
                        }
                    }
                }
                if hit > 0 {
                    blend(&mut self.px[(y * self.w + x) as usize], color, ((hit as f32 / 16.0) * alpha * 255.0 + 0.5) as u32);
                }
            }
        }
    }
}
