//! Redaction that leaves the rest of a page as real text.
//!
//! Marked letters are taken out of the page's instructions, marked parts of pictures are painted
//! over in the picture itself. Anything this can't take apart with certainty makes the whole page
//! fall back to a picture (see `surgery::redact`), so a doubtful case is never left readable.
use super::*;
use std::collections::HashSet;

struct Glyph {
    origin: Pt,
    /// as displayed
    area: Rect,
}
/// How much of `r` the marks cover together, from 0 to 1.
fn covered(r: &Rect, marks: &[Rect]) -> f64 {
    const N: usize = 12;
    let r = if r.w() < 0.01 || r.h() < 0.01 { r.grow(0.05) } else { *r };
    let hit = (0..N * N).filter(|k| {
        let p = pt(r.x0 + r.w() * ((k % N) as f64 + 0.5) / N as f64, r.y0 + r.h() * ((k / N) as f64 + 0.5) / N as f64);
        marks.iter().any(|m| m.contains(p))
    });
    hit.count() as f64 / (N * N) as f64
}
fn meets(a: &Rect, marks: &[Rect]) -> bool {
    marks.iter().any(|m| a.x0 < m.x1 && a.x1 > m.x0 && a.y0 < m.y1 && a.y1 > m.y0)
}
/// Letters covered by more than this go. A box that grazes the line above leaves it alone.
const TOUCH: f64 = 0.25;
/// Box around a letter's ink, as displayed
unsafe fn ink_box(tp: H, k: c_int, view: &Mat) -> Rect {
    let (mut l, mut r, mut b, mut t) = (0., 0., 0., 0.);
    FPDFText_GetCharBox(tp, k, &mut l, &mut r, &mut b, &mut t);
    if r - l < 0.01 || t - b < 0.01 {
        let mut x = RectF::default();
        FPDFText_GetLooseCharBox(tp, k, &mut x);
        (l, r, b, t) = (x.left as f64, x.right as f64, x.bottom as f64, x.top as f64);
    }
    view.rect(&Rect::new(l, b, r, t))
}

impl Pdf {
    fn glyphs(&self, i: usize, runs: &Runs) -> Result<Vec<Vec<Glyph>>> {
        let view = self.view_matrix(i)?;
        self.with_text(i, |p, tp| unsafe {
            let slot: HashMap<H, usize> = runs.text.iter().enumerate().map(|(n, k)| (FPDFPage_GetObject(p, *k as c_int), n)).collect();
            let mut out: Vec<Vec<Glyph>> = runs.text.iter().map(|_| vec![]).collect();
            for k in 0..FPDFText_CountChars(tp) {
                let Some(s) = slot.get(&FPDFText_GetTextObject(tp, k)) else { continue };
                if FPDFText_IsGenerated(tp, k) == 1 {
                    continue;
                }
                let (mut x, mut y) = (0., 0.);
                FPDFText_GetCharOrigin(tp, k, &mut x, &mut y);
                let area = ink_box(tp, k, &view);
                match out[*s].last_mut() {
                    Some(g) if g.origin == pt(x, y) => g.area = g.area.union(&area),
                    _ => out[*s].push(Glyph { origin: pt(x, y), area }),
                }
            }
            out
        })
    }
    /// Remove everything under the marks from page `i`. An error means: not possible with certainty.
    pub fn cut_out(&mut self, i: usize, marks: &[Rect]) -> Result<()> {
        let view = self.view_matrix(i)?;
        let unsure = || anyhow!("too complex");
        // --- things that are neither text nor pictures
        let p = self.page(i)?;
        let mut pics: Vec<usize> = vec![];
        unsafe {
            for k in 0..FPDFPage_CountObjects(p) {
                let o = FPDFPage_GetObject(p, k);
                let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
                FPDFPageObj_GetBounds(o, &mut l, &mut b, &mut r, &mut t);
                let area = view.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64)).grow(0.1);
                match FPDFPageObj_GetType(o) {
                    1 => {}
                    3 => if meets(&area, marks) { pics.push(k as usize) },
                    // Rules, frames and backgrounds that run past the mark say nothing by themselves.
                    2 => if meets(&area, marks) && (FPDFPath_CountSegments(o) > 5 || covered(&area, marks) > 0.6) { return Err(unsure()) },
                    4 => {}
                    _ => if meets(&area, marks) { return Err(unsure()) },
                }
            }
        }
        let all: Vec<Rect> = marks.iter().map(|m| m.grow(1.)).collect();
        let items = self.items(i)?;
        let mut new: Vec<(usize, RgbaImage)> = vec![];
        for k in &pics {
            let it = items.iter().find(|x| x.objs == [*k] && x.kind == ItemKind::Image).ok_or_else(unsure)?;
            let o = obj_matrix(unsafe { FPDFPage_GetObject(self.page(i)?, *k as c_int) }).then(&view);
            let mut img = self.picture(i, it, true)?;
            let (w, h) = (img.width() as f64, img.height() as f64);
            // A pixel goes if any part of it is under a mark.
            let reach = (o.a.abs() + o.b.abs()) / w + (o.c.abs() + o.d.abs()) / h;
            let wide: Vec<Rect> = marks.iter().map(|m| m.grow(reach / 2. + 0.05)).collect();
            for (x, y, px) in img.enumerate_pixels_mut() {
                if wide.iter().any(|m| m.contains(o.apply(pt((x as f64 + 0.5) / w, 1. - (y as f64 + 0.5) / h)))) {
                    *px = image::Rgba([0, 0, 0, 255]);
                }
            }
            new.push((*k, img));
        }
        self.surgery(i, &all, |pdf, doc, page, runs| {
            let res = content::resources(doc, page.id)?;
            if let Ok((_, Object::Dictionary(d))) = res.get(b"Pattern").and_then(|p| doc.dereference(p)) {
                // A repeating tile can hold text of its own.
                if d.iter().any(|(_, v)| doc.dereference(v).is_ok_and(|v| v.1.as_stream().is_ok())) {
                    bail!("pattern");
                }
            }
            let mut ch = content::Changes::default();
            for (n, g) in pdf.glyphs(i, runs)?.iter().enumerate() {
                let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
                unsafe { FPDFPageObj_GetBounds(FPDFPage_GetObject(pdf.page(i)?, runs.text[n] as c_int), &mut l, &mut b, &mut r, &mut t) };
                let ink = view.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64));
                let gone: Vec<bool> = g.iter().map(|g| covered(&g.area, marks) > TOUCH).collect();
                let codes = page.codes(n);
                let len = page.code_len(doc, n);
                // PDFium reports several spaces in a row as one, so line letters and codes up by hand.
                let space = match len {
                    Some(1) => Some(vec![32u8]),
                    Some(_) => pdf.letters(doc, i, page, runs, n, " ").remove(&' '),
                    None => None,
                };
                let pairs: Option<Vec<(Vec<u8>, usize)>> = len.and_then(|l| {
                    if codes.len() == l * g.len() {
                        return Some(codes.chunks(l).map(|c| c.to_vec()).zip(0..).collect());
                    }
                    let (mut v, mut k) = (vec![], 0);
                    for c in codes.chunks(l) {
                        let blank = space.as_deref() == Some(c);
                        if blank && runs.letters[n].get(k).is_none_or(|x| x.trim() != "") {
                            continue;
                        }
                        v.push((c.to_vec(), k));
                        k += 1;
                    }
                    (k == g.len() && k == runs.letters[n].len()).then_some(v)
                });
                let paired = pairs.is_some();
                if !gone.contains(&true) && (paired || !meets(&ink, marks)) {
                    continue;
                }
                ch.blank.insert(n);
                ch.touched.extend(g.iter().zip(&gone).filter(|x| *x.1).map(|x| x.0.area.grow(2.)));
                if gone.iter().all(|g| *g) && (paired || covered(&ink, marks) > 0.97) {
                    continue;
                }
                let Some(pairs) = pairs else { bail!("letters") };
                for (code, k) in pairs.into_iter().filter(|c| !gone[c.1]) {
                    let hex: String = code.iter().map(|b| format!("{b:02X}")).collect();
                    ch.draw.push(content::Draw { like: n, at: Mat { e: g[k].origin.x, f: g[k].origin.y, ..runs.at[n] }, body: Some(format!("<{hex}>").into_bytes()), color: None, plain: true });
                }
            }
            for (k, img) in &new {
                let id = crate::surgery::picture(doc, img, None)?;
                let name = format!("PwP{}", id.0);
                content::own_resource(doc, page.id, "XObject", &name, id)?;
                ch.images.push((runs.pic(*k)?, content::Pic::Swap(name, Mat::new(1., 0., 0., 1., 0., 0.))));
            }
            Ok(ch)
        })?;
        // --- trust nothing: look again
        let left = self.with_text(i, |_, tp| unsafe {
            (0..FPDFText_CountChars(tp)).filter(|k| FPDFText_IsGenerated(tp, *k) != 1).any(|k| char::from_u32(FPDFText_GetUnicode(tp, k)).is_some_and(|c| !c.is_whitespace() && !c.is_control()) && covered(&ink_box(tp, k, &view), marks) > TOUCH + 0.05)
        })?;
        if left {
            bail!("left over");
        }
        let inv = view.inv();
        let boxes: String = marks.iter().map(|m| inv.rect(m)).map(|r| format!("{:.3} {:.3} {:.3} {:.3} re ", r.x0, r.y0, r.w(), r.h())).collect();
        self.restructure(|doc| {
            let id = *doc.get_pages().get(&(i as u32 + 1)).ok_or_else(unsure)?;
            content::scrub(doc, id)?;
            content::over(doc, id, format!("q 0 g {boxes}f Q\n").into_bytes())?;
            // Comments, links and fields under a mark carry their own words.
            let list = match doc.get_dictionary(id)?.get(b"Annots").cloned() {
                Ok(o) => doc.dereference(&o)?.1.as_array().cloned().unwrap_or_default(),
                Err(_) => vec![],
            };
            let dict = |doc: &Document, o: &Object| doc.dereference(o).ok().and_then(|o| o.1.as_dict().ok()).cloned().unwrap_or_default();
            let mut dead: HashSet<usize> = HashSet::new();
            for (n, o) in list.iter().enumerate() {
                let r: Vec<f64> = dict(doc, o).get(b"Rect").and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_array()).map(|a| a.iter().filter_map(|n| n.as_float().ok().map(|n| n as f64)).collect()).unwrap_or_default();
                if r.len() != 4 || meets(&view.rect(&Rect::new(r[0], r[1], r[2], r[3])), marks) {
                    dead.insert(n);
                }
            }
            // Replies and pop-up windows repeat what they belong to.
            loop {
                let more: Vec<usize> = (0..list.len()).filter(|n| !dead.contains(n) && { let d = dict(doc, &list[*n]); [&b"IRT"[..], b"Parent", b"Popup"].iter().any(|k| d.get(k).is_ok_and(|up| dead.iter().any(|x| list[*x] == *up))) }).collect();
                if more.is_empty() {
                    break;
                }
                dead.extend(more);
            }
            crate::surgery::kill_annots(doc, dead.iter().filter_map(|n| list[*n].as_reference().ok()).collect());
            let keep: Vec<Object> = list.into_iter().enumerate().filter(|(n, _)| !dead.contains(n)).map(|x| x.1).collect();
            let page = doc.get_object_mut(id)?.as_dict_mut()?;
            page.set("Annots", keep);
            for k in [&b"Thumb"[..], b"PieceInfo", b"Metadata", b"StructParents", b"AF"] {
                page.remove(k);
            }
            Ok(())
        })
    }
}
use lopdf::{Document, Object};
