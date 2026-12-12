//! Liquid-glass backdrop.
//!
//! The widget lives on the desktop layer, so what sits behind it is the wallpaper.
//! We keep a screen-sized copy of the wallpaper (capped at 1920 px wide to save memory)
//! and, for the window's current rectangle, compute a glass panel over it:
//! clear in the middle, lens-bent and slightly dispersed near the rim,
//! with a specular edge highlight. Pixels outside the rounded corners are the plain
//! wallpaper, so the opaque window blends into the desktop.

use std::path::{Path, PathBuf};

use image::{imageops, ImageReader, Rgb, RgbImage};
use slint::{Rgb8Pixel, SharedPixelBuffer};

/// Widest backdrop we keep in memory (1920×1080×3 ≈ 6 MB).
const MAX_CANVAS_W: f32 = 1920.0;

// All in logical pixels; multiplied by the scale factor when rendering.
const RADIUS: f32 = 24.0;
const BEZEL: f32 = 18.0; // width of the bent rim; must stay <= RADIUS
const DISPLACE: f32 = 16.0; // how far the rim pulls the background
const DISPERSION: [f32; 3] = [0.92, 1.0, 1.08]; // per-channel bend, gives a faint colour fringe

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    Fill,
    Fit,
    Stretch,
    Center,
    Tile,
}

pub struct Wallpaper {
    pub path: PathBuf,
    pub fit: Fit,
    pub background: [u8; 3],
}

pub struct Backdrop {
    canvas: RgbImage,
    /// canvas pixels per screen pixel
    factor: f32,
}

impl Backdrop {
    pub fn load(wallpaper: &Wallpaper, screen_w: u32, screen_h: u32) -> Backdrop {
        let factor = (MAX_CANVAS_W / screen_w.max(1) as f32).min(1.0);
        let cw = ((screen_w as f32 * factor).round() as u32).max(1);
        let ch = ((screen_h as f32 * factor).round() as u32).max(1);
        let mut canvas = RgbImage::from_pixel(cw, ch, Rgb(wallpaper.background));
        if let Some(img) = decode(&wallpaper.path) {
            compose(&mut canvas, &img, wallpaper.fit, factor);
        }
        Backdrop { canvas, factor }
    }

    /// Bilinear sample at a screen position (physical pixels).
    #[inline]
    fn sample(&self, sx: f32, sy: f32) -> [f32; 3] {
        let (w, h) = self.canvas.dimensions();
        let x = (sx * self.factor - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (sy * self.factor - 0.5).clamp(0.0, (h - 1) as f32);
        let x0 = x as u32;
        let y0 = y as u32;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let p00 = self.canvas.get_pixel(x0, y0).0;
        let p10 = self.canvas.get_pixel(x1, y0).0;
        let p01 = self.canvas.get_pixel(x0, y1).0;
        let p11 = self.canvas.get_pixel(x1, y1).0;
        let mut out = [0.0; 3];
        for c in 0..3 {
            let top = p00[c] as f32 + (p10[c] as f32 - p00[c] as f32) * fx;
            let bottom = p01[c] as f32 + (p11[c] as f32 - p01[c] as f32) * fx;
            out[c] = top + (bottom - top) * fy;
        }
        out
    }

    /// Average brightness (0–255) of the wallpaper behind a rectangle.
    fn mean_luma(&self, x: i32, y: i32, w: u32, h: u32) -> f32 {
        const N: u32 = 12;
        let mut sum = 0.0;
        for j in 0..N {
            for i in 0..N {
                let sx = x as f32 + (i as f32 + 0.5) * w as f32 / N as f32;
                let sy = y as f32 + (j as f32 + 0.5) * h as f32 / N as f32;
                sum += luma(self.sample(sx, sy));
            }
        }
        sum / (N * N) as f32
    }

    /// Renders the glass panel for a window at (x, y) of size w×h, all in physical pixels.
    /// Also returns whether the backdrop is dark (so the text should be light).
    pub fn render(&self, x: i32, y: i32, w: u32, h: u32, scale: f32) -> (SharedPixelBuffer<Rgb8Pixel>, bool) {
        let dark = self.mean_luma(x, y, w, h) < 140.0;
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
        let out = buffer.make_mut_slice();

        let radius = RADIUS * scale;
        let bezel = BEZEL * scale;
        let displace = DISPLACE * scale;
        let half_w = w as f32 / 2.0;
        let half_h = h as f32 / 2.0;
        // light comes from the top-left
        let (lx, ly) = (-std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2);

        for j in 0..h {
            for i in 0..w {
                let px = i as f32 + 0.5;
                let py = j as f32 + 0.5;
                let sx = x as f32 + px;
                let sy = y as f32 + py;
                let backdrop = self.sample(sx, sy);
                let idx = (j * w + i) as usize;

                // signed distance to the rounded rectangle; d > 0 inside
                let cx = px - half_w;
                let cy = py - half_h;
                let qx = cx.abs() - (half_w - radius);
                let qy = cy.abs() - (half_h - radius);
                let ox = qx.max(0.0);
                let oy = qy.max(0.0);
                let outside = (ox * ox + oy * oy).sqrt();
                let d = radius - outside - qx.max(qy).min(0.0);

                if d <= -1.5 * scale {
                    out[idx] = to_pixel(backdrop);
                    continue;
                }

                // outward normal
                let (mut nx, mut ny) = if qx > 0.0 && qy > 0.0 {
                    (qx / outside, qy / outside)
                } else if qx > qy {
                    (1.0, 0.0)
                } else {
                    (0.0, 1.0)
                };
                nx *= cx.signum();
                ny *= cy.signum();

                // lens: the rim pulls in the background from just outside the panel
                let t = (d / bezel).clamp(0.0, 1.0);
                let k = (1.0 - t) * (1.0 - t);
                let mut c = if k > 0.0 {
                    let mut c = [0.0; 3];
                    for ch in 0..3 {
                        let off = displace * k * DISPERSION[ch];
                        c[ch] = self.sample(sx + nx * off, sy + ny * off)[ch];
                    }
                    c
                } else {
                    backdrop
                };

                // a touch more saturation, like real glass
                let l = luma(c);
                for v in c.iter_mut() {
                    *v = l + (*v - l) * 1.2;
                }
                // very light tint so text stays readable
                for v in c.iter_mut() {
                    *v = if dark { *v * 0.82 } else { *v * 0.88 + 255.0 * 0.12 };
                }
                // soft sheen fading down from the top, and a brighter bent rim
                let sheen = 0.07 * (1.0 - py / h as f32).powi(2) + 0.12 * k;
                // thin specular edge, brightest where it faces the light
                let rim = (1.0 - ((d - 1.2 * scale).abs() / (1.2 * scale))).clamp(0.0, 1.0);
                let facing = nx * lx + ny * ly;
                let spec = 0.2 + 0.75 * facing.max(0.0).powf(1.5) + 0.35 * (-facing).max(0.0).powi(2);
                let glow = (sheen + rim * spec).min(1.0);
                for v in c.iter_mut() {
                    *v += (255.0 - *v) * glow;
                }

                // a faint dark line just outside the edge gives definition on bright wallpapers
                let mut base = backdrop;
                if d < 0.0 {
                    let shade = 0.12 * (1.0 + d / (1.5 * scale)).clamp(0.0, 1.0);
                    for v in base.iter_mut() {
                        *v *= 1.0 - shade;
                    }
                }

                let cover = (d + 0.5).clamp(0.0, 1.0);
                let mut px_out = [0.0; 3];
                for ch in 0..3 {
                    px_out[ch] = base[ch] + (c[ch] - base[ch]) * cover;
                }
                out[idx] = to_pixel(px_out);
            }
        }
        (buffer, dark)
    }
}

#[inline]
fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

#[inline]
fn to_pixel(c: [f32; 3]) -> Rgb8Pixel {
    Rgb8Pixel {
        r: c[0].clamp(0.0, 255.0) as u8,
        g: c[1].clamp(0.0, 255.0) as u8,
        b: c[2].clamp(0.0, 255.0) as u8,
    }
}

fn decode(path: &Path) -> Option<RgbImage> {
    let img = ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(img.to_rgb8())
}

fn scaled(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    if w < img.width() {
        imageops::thumbnail(img, w, h)
    } else {
        imageops::resize(img, w, h, imageops::FilterType::Triangle)
    }
}

/// Lays the wallpaper out on the canvas the way Windows does for the given fit mode.
fn compose(canvas: &mut RgbImage, img: &RgbImage, fit: Fit, factor: f32) {
    let (cw, ch) = (canvas.width() as f32, canvas.height() as f32);
    let (iw, ih) = (img.width() as f32, img.height() as f32);

    if fit == Fit::Tile {
        let tw = (iw * factor).round().max(1.0) as u32;
        let th = (ih * factor).round().max(1.0) as u32;
        let tile = scaled(img, tw, th);
        let mut y = 0;
        while y < canvas.height() {
            let mut x = 0;
            while x < canvas.width() {
                imageops::replace(canvas, &tile, x as i64, y as i64);
                x += tw;
            }
            y += th;
        }
        return;
    }

    let (dw, dh) = match fit {
        Fit::Fill => {
            let s = (cw / iw).max(ch / ih);
            (iw * s, ih * s)
        }
        Fit::Fit => {
            let s = (cw / iw).min(ch / ih);
            (iw * s, ih * s)
        }
        Fit::Stretch => (cw, ch),
        Fit::Center | Fit::Tile => (iw * factor, ih * factor),
    };
    let dw = dw.round().max(1.0) as u32;
    let dh = dh.round().max(1.0) as u32;
    let placed = scaled(img, dw, dh);
    let ox = (canvas.width() as i64 - dw as i64) / 2;
    let oy = (canvas.height() as i64 - dh as i64) / 2;
    imageops::replace(canvas, &placed, ox, oy);
}
