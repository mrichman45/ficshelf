//! Cleaning up scanned pages: straighten, whiten the paper, remove specks.
use image::{imageops::FilterType, GrayImage, Rgba, RgbaImage};

pub struct Clean {
    pub straighten: bool,
    pub whiten: bool,
    pub specks: bool,
}
fn gray(img: &RgbaImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        image::Luma([((p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) >> 8) as u8])
    })
}
/// Where ink ends and paper begins (Otsu)
fn level(g: &GrayImage) -> u8 {
    let mut h = [0f64; 256];
    g.pixels().for_each(|p| h[p[0] as usize] += 1.);
    let (n, sum) = (g.pixels().len() as f64, h.iter().enumerate().map(|(i, c)| i as f64 * c).sum::<f64>());
    let (mut w, mut s, mut best, mut at) = (0., 0., 0., 128);
    for i in 0..255 {
        w += h[i];
        s += i as f64 * h[i];
        if w > 0. && w < n {
            let d = s / w - (sum - s) / (n - w);
            let v = w * (n - w) * d * d;
            if v > best {
                (best, at) = (v, i);
            }
        }
    }
    at as u8
}
/// Degrees the page leans, clockwise positive. Rows of text line up best at the right angle.
pub fn lean(img: &RgbaImage) -> f64 {
    let z = (900. / img.width().max(img.height()) as f64).min(1.);
    let g = image::imageops::resize(&gray(img), (img.width() as f64 * z) as u32 + 1, (img.height() as f64 * z) as u32 + 1, FilterType::Triangle);
    let cut = level(&g);
    let (w, h) = (g.width() as f64, g.height() as f64);
    // Scanner shadows along the edges would fool it.
    let dots: Vec<(f64, f64)> = g.enumerate_pixels().filter(|(x, y, p)| p[0] < cut && (*x as f64) > w * 0.04 && (*x as f64) < w * 0.96 && (*y as f64) > h * 0.04 && (*y as f64) < h * 0.96).map(|(x, y, _)| (x as f64 - w / 2., y as f64 - h / 2.)).collect();
    if dots.len() < 200 || dots.len() as f64 > w * h * 0.5 {
        return 0.;
    }
    let score = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        let mut rows = vec![0f64; (w + h) as usize * 2 + 4];
        dots.iter().for_each(|(x, y)| rows[((y * c - x * s) + w + h) as usize] += 1.);
        rows.windows(2).map(|r| (r[0] - r[1]) * (r[0] - r[1])).sum::<f64>()
    };
    let best = |v: Vec<f64>| v.into_iter().map(|d| (d, score(d))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
    let a = best((-28..=28).map(|k| k as f64 * 0.25).collect());
    let a = best((-10..=10).map(|k| a + k as f64 * 0.03).collect());
    // Only believe a clear winner.
    if a.abs() < 0.08 || score(a) < score(0.) * 1.05 { 0. } else { a }
}
fn turn(img: &RgbaImage, deg: f64) -> RgbaImage {
    let (s, c) = deg.to_radians().sin_cos();
    let (w, h) = (img.width() as f64, img.height() as f64);
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let (dx, dy) = (x as f64 - w / 2., y as f64 - h / 2.);
        let (sx, sy) = (dx * c - dy * s + w / 2., dx * s + dy * c + h / 2.);
        if sx < 0. || sy < 0. || sx > w - 1.001 || sy > h - 1.001 {
            return Rgba([255; 4]);
        }
        let (x0, y0, fx, fy) = (sx as u32, sy as u32, sx.fract(), sy.fract());
        let at = |x: u32, y: u32| img.get_pixel(x.min(img.width() - 1), y.min(img.height() - 1)).0;
        let (a, b, d, e) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        Rgba([0, 1, 2, 3].map(|k| ((a[k] as f64 * (1. - fx) + b[k] as f64 * fx) * (1. - fy) + (d[k] as f64 * (1. - fx) + e[k] as f64 * fx) * fy).round() as u8))
    })
}
/// Divide by the paper's own brightness, measured patch by patch, so shadows go too.
fn whiten(img: &mut RgbaImage) {
    const T: u32 = 32;
    let (w, h) = (img.width().div_ceil(T), img.height().div_ceil(T));
    let patch = RgbaImage::from_fn(w, h, |px, py| {
        let mut v: [Vec<u8>; 3] = Default::default();
        for y in (py * T..((py + 1) * T).min(img.height())).step_by(2) {
            for x in (px * T..((px + 1) * T).min(img.width())).step_by(2) {
                (0..3).for_each(|k| v[k].push(img.get_pixel(x, y)[k]));
            }
        }
        let p = v.map(|mut c| { c.sort_unstable(); c[c.len() * 85 / 100] });
        // A dark patch is a photo or a black bar, not paper.
        if p.iter().all(|c| *c > 120) { Rgba([p[0], p[1], p[2], 255]) } else { Rgba([0, 0, 0, 0]) }
    });
    let good: Vec<[u8; 3]> = patch.pixels().filter(|p| p[3] > 0).map(|p| [p[0], p[1], p[2]]).collect();
    if good.len() * 4 < (w * h) as usize {
        return;
    }
    let mean = [0, 1, 2].map(|k| (good.iter().map(|g| g[k] as u32).sum::<u32>() / good.len() as u32) as u8);
    let full = RgbaImage::from_fn(w, h, |x, y| if patch.get_pixel(x, y)[3] > 0 { *patch.get_pixel(x, y) } else { Rgba([mean[0], mean[1], mean[2], 255]) });
    let bg = image::imageops::resize(&image::imageops::blur(&full, 1.5), img.width(), img.height(), FilterType::Triangle);
    for (p, b) in img.pixels_mut().zip(bg.pixels()) {
        for k in 0..3 {
            let v = p[k] as f64 / b[k].max(1) as f64;
            // Faint show-through goes to white, ink keeps its weight.
            p[k] = (((v - 0.12) / 0.8).clamp(0., 1.) * 255.) as u8;
        }
    }
}
fn specks(img: &mut RgbaImage, dpi: f64) {
    let g = gray(img);
    let cut = level(&g).max(110);
    let (w, h) = (g.width() as i32, g.height() as i32);
    let most = ((dpi / 300.).powi(2) * 9.).max(1.) as usize;
    let mut seen = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let at = (y * w + x) as usize;
            if seen[at] || g.as_raw()[at] >= cut {
                continue;
            }
            seen[at] = true;
            let (mut spot, mut k) = (vec![(x, y)], 0);
            while k < spot.len() {
                let (a, b) = spot[k];
                k += 1;
                for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    let (c, d) = (a + dx, b + dy);
                    if c >= 0 && d >= 0 && c < w && d < h && !seen[(d * w + c) as usize] && g.as_raw()[(d * w + c) as usize] < cut {
                        seen[(d * w + c) as usize] = true;
                        spot.push((c, d));
                    }
                }
            }
            if spot.len() <= most {
                for (a, b) in spot {
                    for (c, d) in [(a, b), (a - 1, b), (a + 1, b), (a, b - 1), (a, b + 1)] {
                        if c >= 0 && d >= 0 && c < w && d < h {
                            img.put_pixel(c as u32, d as u32, Rgba([255; 4]));
                        }
                    }
                }
            }
        }
    }
}
/// Returns the angle it was straightened by.
pub fn clean(img: &mut RgbaImage, dpi: f64, o: &Clean) -> f64 {
    let a = if o.straighten { lean(img) } else { 0. };
    if o.whiten {
        whiten(img);
    }
    if a != 0. {
        *img = turn(img, a);
    }
    if o.specks {
        specks(img, dpi);
    }
    a
}
