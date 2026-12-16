//! Small text engine: embedded Roboto subset + lazily loaded system fallback fonts.
use crate::gfx::{Canvas, R};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;

static PRIMARY: &[u8] = include_bytes!("font.ttf");

pub const CENTER: u32 = 1;
pub const VCENTER: u32 = 2;
pub const WRAP: u32 = 4;
pub const ELLIPSIS: u32 = 8;

struct Glyph {
    w: usize,
    h: usize,
    xmin: i32,
    ymin: i32,
    adv: f32,
    cov: Vec<u8>,
}

pub struct TextEngine {
    fonts: Vec<Font>,
    fallbacks_loaded: bool,
    cache: HashMap<(char, u32), Glyph>,
    lut: [u8; 256],
}

impl TextEngine {
    pub fn new() -> Self {
        let f = Font::from_bytes(PRIMARY, FontSettings::default()).expect("embedded font");
        // slight contrast boost: light text on dark backgrounds looks thin with linear coverage
        let mut lut = [0u8; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = ((i as f32 / 255.0).powf(0.78) * 255.0 + 0.5) as u8;
        }
        TextEngine { fonts: vec![f], fallbacks_loaded: false, cache: HashMap::new(), lut }
    }

    fn load_fallbacks(&mut self) {
        if self.fallbacks_loaded {
            return;
        }
        self.fallbacks_loaded = true;
        for path in crate::plat::fallback_fonts() {
            if self.fonts.len() >= 5 {
                break;
            }
            if let Ok(data) = std::fs::read(&path) {
                if let Ok(f) = Font::from_bytes(data, FontSettings { collection_index: 0, ..Default::default() }) {
                    self.fonts.push(f);
                }
            }
        }
    }

    fn font_for(&mut self, c: char) -> usize {
        if c.is_control() || c == ' ' || self.fonts[0].lookup_glyph_index(c) != 0 {
            return 0;
        }
        self.load_fallbacks();
        for i in 1..self.fonts.len() {
            if self.fonts[i].lookup_glyph_index(c) != 0 {
                return i;
            }
        }
        0
    }

    fn glyph(&mut self, c: char, px: f32) -> &Glyph {
        let key = (c, (px * 4.0).round() as u32);
        if !self.cache.contains_key(&key) {
            let fi = self.font_for(c);
            let (m, mut bm) = self.fonts[fi].rasterize(c, px);
            for v in bm.iter_mut() {
                *v = self.lut[*v as usize];
            }
            self.cache.insert(key, Glyph { w: m.width, h: m.height, xmin: m.xmin, ymin: m.ymin, adv: m.advance_width, cov: bm });
        }
        &self.cache[&key]
    }

    pub fn measure(&mut self, s: &str, px: f32) -> f32 {
        s.chars().map(|c| self.glyph(c, px).adv).sum()
    }

    /// (ascent, line height)
    fn vmetrics(&self, px: f32) -> (f32, f32) {
        match self.fonts[0].horizontal_line_metrics(px) {
            Some(m) => (m.ascent, (m.ascent - m.descent + m.line_gap).max(px)),
            None => (px * 0.93, px * 1.17),
        }
    }

    pub fn line_height(&self, px: f32) -> f32 {
        self.vmetrics(px).1.round()
    }

    pub fn wrap(&mut self, s: &str, px: f32, width: f32) -> Vec<String> {
        let mut out = Vec::new();
        for para in s.split('\n') {
            let mut line = String::new();
            let mut w = 0.0f32;
            let mut last_space: Option<usize> = None; // byte index in `line`
            for c in para.chars() {
                let a = self.glyph(c, px).adv;
                if w + a > width && !line.is_empty() && c != ' ' {
                    if let Some(i) = last_space {
                        let rest = line[i + 1..].to_string();
                        line.truncate(i);
                        out.push(std::mem::take(&mut line));
                        line = rest;
                    } else {
                        out.push(std::mem::take(&mut line));
                    }
                    w = self.measure(&line, px);
                    last_space = None;
                }
                if c == ' ' {
                    last_space = Some(line.len());
                }
                line.push(c);
                w += a;
            }
            out.push(line);
        }
        out
    }

    pub fn wrapped_height(&mut self, s: &str, px: f32, width: f32) -> f32 {
        self.wrap(s, px, width).len() as f32 * self.line_height(px)
    }

    fn ellipsize(&mut self, s: &str, px: f32, width: f32) -> String {
        if self.measure(s, px) <= width {
            return s.to_string();
        }
        let mut t: Vec<char> = s.chars().collect();
        while !t.is_empty() {
            t.pop();
            let cand: String = t.iter().collect::<String>() + "\u{2026}";
            if self.measure(&cand, px) <= width {
                return cand;
            }
        }
        String::new()
    }

    pub fn draw(&mut self, cv: &mut Canvas, s: &str, r: R, px: f32, color: u32, alpha: f32, flags: u32) {
        if alpha <= 0.01 || s.is_empty() {
            return;
        }
        let lines: Vec<String> = if flags & WRAP != 0 {
            self.wrap(s, px, r.w)
        } else if flags & ELLIPSIS != 0 {
            vec![self.ellipsize(s, px, r.w)]
        } else {
            s.split('\n').map(|x| x.to_string()).collect()
        };
        let (asc, lh_raw) = self.vmetrics(px);
        let lh = lh_raw.round();
        let block_h = lines.len() as f32 * lh;
        let y0 = if flags & VCENTER != 0 { r.y + (r.h - block_h) * 0.5 } else { r.y };
        let old_clip = cv.clip;
        cv.clip = (
            old_clip.0.max(r.x.floor() as i32 - 1),
            old_clip.1.max(r.y.floor() as i32 - 1),
            old_clip.2.min((r.x + r.w).ceil() as i32 + 1),
            old_clip.3.min((r.y + r.h).ceil() as i32 + 1),
        );
        for (i, line) in lines.iter().enumerate() {
            let w = self.measure(line, px);
            let mut pen = if flags & CENTER != 0 { r.x + (r.w - w) * 0.5 } else { r.x };
            let base = (y0 + i as f32 * lh + asc + (lh - lh_raw) * 0.5).round();
            for c in line.chars() {
                let g = self.glyph(c, px);
                if g.w > 0 {
                    let gx = (pen + g.xmin as f32).round() as i32;
                    let gy = (base - (g.ymin + g.h as i32) as f32) as i32;
                    cv.mask(gx, gy, g.w, g.h, &g.cov, color, alpha);
                }
                pen += g.adv;
            }
        }
        cv.clip = old_clip;
    }
}
