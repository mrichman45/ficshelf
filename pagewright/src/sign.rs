//! Turns a drawn, typed or photographed signature into a transparent picture.
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

/// Strokes in pixels on a w x h pad.
pub fn from_strokes(strokes: &[Vec<(f32, f32)>], w: u32, h: u32, ink: [u8; 3]) -> RgbaImage {
    const K: f32 = 3.0;
    const R: f32 = 1.35 * K;
    let mut a = vec![0f32; (w as f32 * K) as usize * (h as f32 * K) as usize];
    let (pw, ph) = ((w as f32 * K) as i32, (h as f32 * K) as i32);
    for s in strokes {
        let pts: Vec<(f32, f32)> = if s.len() == 1 { vec![s[0], s[0]] } else { s.clone() };
        for q in pts.windows(2) {
            let (x0, y0, x1, y1) = (q[0].0 * K, q[0].1 * K, q[1].0 * K, q[1].1 * K);
            let (dx, dy) = (x1 - x0, y1 - y0);
            let l2 = (dx * dx + dy * dy).max(1e-6);
            for y in ((y0.min(y1) - R - 1.) as i32).max(0)..((y0.max(y1) + R + 2.) as i32).min(ph) {
                for x in ((x0.min(x1) - R - 1.) as i32).max(0)..((x0.max(x1) + R + 2.) as i32).min(pw) {
                    let (px, py) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                    let t = ((px * dx + py * dy) / l2).clamp(0., 1.);
                    let d = (px - t * dx).hypot(py - t * dy);
                    let c = &mut a[(y * pw + x) as usize];
                    *c = c.max((R + 0.5 - d).clamp(0., 1.));
                }
            }
        }
    }
    trim(RgbaImage::from_fn(pw as u32, ph as u32, |x, y| Rgba([ink[0], ink[1], ink[2], (a[(y * pw as u32 + x) as usize] * 255.) as u8])))
}

pub fn from_text(t: &str, ink: [u8; 3]) -> RgbaImage {
    let font = FontRef::try_from_slice(crate::ui::theme::SCRIPT).unwrap();
    let scale = PxScale::from(160.);
    let f = font.as_scaled(scale);
    let w: f32 = t.chars().map(|c| f.h_advance(f.glyph_id(c))).sum();
    let mut img = RgbaImage::from_pixel(w as u32 + 160, 320, Rgba([ink[0], ink[1], ink[2], 0]));
    let mut x = 80.;
    for c in t.chars() {
        let id = f.glyph_id(c);
        if let Some(o) = font.outline_glyph(id.with_scale_and_position(scale, ab_glyph::point(x, 200.))) {
            let b = o.px_bounds();
            o.draw(|gx, gy, v| {
                let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                    let p = img.get_pixel_mut(px as u32, py as u32);
                    p[3] = p[3].max((v * 255.) as u8);
                }
            });
        }
        x += f.h_advance(id);
    }
    trim(img)
}

/// Drop the paper from a photo or scan of a signature.
pub fn from_photo(img: &RgbaImage) -> RgbaImage {
    let img = if img.width() > 1200 { image::imageops::thumbnail(img, 1200, (1200 * img.height() / img.width()).max(1)) } else { img.clone() };
    let lum = |p: &Rgba<u8>| (p[0] as f32 * 0.3 + p[1] as f32 * 0.59 + p[2] as f32 * 0.11).min(255.);
    if img.pixels().any(|p| p[3] < 200) {
        return trim(img);
    }
    let mut v: Vec<u8> = img.pixels().map(|p| lum(p) as u8).collect();
    v.sort_unstable();
    let paper = v[v.len() * 7 / 10] as f32;
    let dark = v[v.len() / 200] as f32;
    let (hi, lo) = (paper - (paper - dark) * 0.22, paper - (paper - dark) * 0.6);
    let mut out = img.clone();
    for p in out.pixels_mut() {
        p[3] = (((hi - lum(p)) / (hi - lo).max(1.)).clamp(0., 1.) * 255.) as u8;
    }
    trim(out)
}

fn trim(img: RgbaImage) -> RgbaImage {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 8 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 > x1 {
        return RgbaImage::new(1, 1);
    }
    image::imageops::crop_imm(&img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}
