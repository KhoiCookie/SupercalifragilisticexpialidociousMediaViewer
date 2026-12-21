//! Media loading: dispatches on file extension to the GIF, still-image or video loaders.
use crate::app::Waker;
use crate::gifdata::{load_gif, Gif};
use crate::video::{self, VideoHandle};
use image::{DynamicImage, ImageDecoder};
use std::path::Path;

pub struct Still {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    pub format: &'static str,
}

pub enum Media {
    Gif(Gif),
    Still(Still),
    Video(VideoHandle),
}

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "jpe", "jfif", "webp", "bmp"];
#[cfg(windows)]
pub const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "avi", "wmv"];
#[cfg(unix)]
pub const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm", "avi"];

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_media(p: &Path) -> bool {
    let e = ext(p);
    e == "gif" || IMAGE_EXTS.contains(&e.as_str()) || VIDEO_EXTS.contains(&e.as_str())
}

pub fn load(path: &Path, waker: Waker) -> Result<Media, String> {
    let e = ext(path);
    if e == "gif" {
        load_gif(path).map(Media::Gif)
    } else if VIDEO_EXTS.contains(&e.as_str()) {
        video::open(path, waker).map(Media::Video)
    } else {
        load_still(path).map(Media::Still)
    }
}

fn load_still(path: &Path) -> Result<Still, String> {
    let reader = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let format = match reader.format() {
        Some(image::ImageFormat::Png) => "PNG",
        Some(image::ImageFormat::Jpeg) => "JPEG",
        Some(image::ImageFormat::WebP) => "WebP",
        Some(image::ImageFormat::Bmp) => "BMP",
        _ => "Image",
    };
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    let rgba = img.into_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let mut px = Vec::with_capacity(w * h);
    for p in rgba.pixels() {
        let [r, g, b, a] = p.0;
        px.push(if a == 255 {
            0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
        } else {
            let m = |c: u8| (c as u32 * a as u32 + 127) / 255;
            (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b)
        });
    }
    Ok(Still { w, h, px, format })
}

/// Write premultiplied-ARGB pixels as an (straight-alpha) RGBA PNG.
pub fn save_png(path: &Path, w: usize, h: usize, px: &[u32]) -> Result<(), String> {
    let mut bytes = Vec::with_capacity(w * h * 4);
    for &p in px {
        let a = p >> 24;
        let un = |c: u32| if a == 0 || a == 255 { c } else { (c * 255 / a).min(255) };
        bytes.extend_from_slice(&[un((p >> 16) & 255) as u8, un((p >> 8) & 255) as u8, un(p & 255) as u8, a as u8]);
    }
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}
