//! More page, cleanup and export tools.
use crate::content;
use crate::engine::*;
use crate::geom::*;
use crate::script;
use crate::structure::{self, dict};
use crate::tools::{ghostscript, quiet, Scratch};
use anyhow::{anyhow, bail, Result};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, HashSet};
use std::process::Command;
use std::sync::Arc;

fn store(mut doc: Document) -> Result<Vec<u8>> {
    doc.prune_objects();
    let mut v = vec![];
    doc.save_to(&mut v)?;
    Ok(v)
}
/// Order for pages of several files taken in turn: first of each, second of each, and so on.
/// `flip`: every other file was scanned back to front.
pub fn interleave(counts: &[usize], flip: bool) -> Vec<usize> {
    let starts: Vec<usize> = counts.iter().scan(0, |s, n| { let a = *s; *s += n; Some(a) }).collect();
    (0..counts.iter().copied().max().unwrap_or(0)).flat_map(|k| counts.iter().zip(&starts).enumerate().filter(move |(_, (n, _))| k < **n).map(move |(f, (n, s))| s + if flip && f % 2 == 1 { n - 1 - k } else { k })).collect()
}
/// Cut every page in two.
pub fn halves(d: &Pdf, pages: &[usize], across: bool) -> Result<Vec<u8>> {
    let n = d.page_count();
    let order: Vec<(usize, u8)> = (0..n).flat_map(|i| if pages.contains(&i) { vec![(i, 1), (i, 2)] } else { vec![(i, 0)] }).collect();
    let out = Pdf::load(Arc::new(d.extract(&order.iter().map(|o| o.0).collect::<Vec<_>>())?), None)?;
    for (k, (_, part)) in order.iter().enumerate().filter(|o| o.1 .1 > 0) {
        let (w, h) = out.page_size(k);
        match (across, part) {
            (false, 1) => out.crop(k, 0., 0., w / 2., 0.)?,
            (false, _) => out.crop(k, w / 2., 0., 0., 0.)?,
            (true, 1) => out.crop(k, 0., 0., 0., h / 2.)?,
            _ => out.crop(k, 0., h / 2., 0., 0.)?,
        }
    }
    out.close_pages();
    out.save()
}
/// Pages with nothing to see on them. `specks`: ignore dust, as on a scan.
pub fn blanks(d: &Pdf, specks: bool, step: &mut dyn FnMut(f64)) -> Result<Vec<usize>> {
    let n = d.page_count();
    let mut out = vec![];
    for i in 0..n {
        step(i as f64 / n as f64);
        // A page with real words on it, even just a stamped "D - 1", is not blank.
        if d.text(i).is_ok_and(|t| t.chars().any(|c| !c.is_whitespace())) {
            d.trim_pages(8);
            continue;
        }
        let s = d.page_size(i);
        let img = d.render(i, 700. / s.0.max(s.1), true, false)?;
        let (w, h) = img.dimensions();
        // Scans often have a dark rim.
        let m = if specks { 0.04 } else { 0. };
        let inside = |x: u32, y: u32| x as f64 >= w as f64 * m && x as f64 <= w as f64 * (1. - m) && y as f64 >= h as f64 * m && y as f64 <= h as f64 * (1. - m);
        let lum = |p: &image::Rgba<u8>| (p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) >> 8;
        // Paper need not be pure white.
        let mut v: Vec<u32> = img.enumerate_pixels().filter(|(x, y, _)| inside(*x, *y)).map(|(_, _, p)| lum(p)).collect();
        v.sort_unstable();
        let paper = v[v.len() / 2];
        let tol = if specks { 60 } else { 6 };
        let ink = if specks {
            // Dust: on a scan, specks of a few dots on their own don't count.
            let mut mask: Vec<bool> = img.enumerate_pixels().map(|(x, y, p)| inside(x, y) && lum(p).abs_diff(paper) > tol).collect();
            let mut count = 0;
            for start in 0..mask.len() {
                if !mask[start] { continue; }
                mask[start] = false;
                let (mut todo, mut size) = (vec![start], 0);
                while let Some(k) = todo.pop() {
                    size += 1;
                    let (x, y) = ((k as u32 % w) as i64, (k as u32 / w) as i64);
                    for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 { continue; }
                        let j = (ny * w as i64 + nx) as usize;
                        if mask[j] { mask[j] = false; todo.push(j); }
                    }
                }
                if size > 4 { count += size; }
            }
            count
        } else { v.iter().filter(|l| l.abs_diff(paper) > tol).count() };
        if paper > 150 && ink as f64 <= if specks { v.len() as f64 * 0.0004 } else { 0. } {
            out.push(i);
        }
        d.trim_pages(8);
    }
    Ok(out)
}
/// A clickable contents page at the front, made from the bookmarks.
pub fn contents(d: &mut Pdf, title: &str) -> Result<usize> {
    let list: Vec<(String, usize, usize)> = d.outline().into_iter().filter_map(|b| Some((b.title, b.page?, b.depth.min(4)))).collect();
    if list.is_empty() {
        bail!("This PDF has no bookmarks to build a contents page from.");
    }
    let (w, h) = d.page_size(0);
    let side = (w * 0.1).min(60.);
    let st = |depth: usize| Style { size: if depth == 0 { 12. } else { 11. }, bold: depth == 0, ..Default::default() };
    let toc = Pdf::new()?;
    toc.insert_blank(0, w, h)?;
    let big = Style { size: 20., bold: true, ..Default::default() };
    toc.write_line(0, pt(side, side + 20.), title, &big)?;
    let (mut y, mut page, mut rows) = (side + 46., 0, vec![]);
    for (t, to, depth) in &list {
        let s = st(*depth);
        let x = side + 16. * *depth as f64;
        let t: String = t.chars().filter(|c| !c.is_control()).collect();
        let t = if script::shape(&t, &s).is_ok() { t } else { t.chars().map(|c| if script::complex(c) { '?' } else { c }).collect() };
        let lines = toc.wrap_text(&t, &s, w - side - x - 46.);
        if y + lines.len() as f64 * s.size * 1.5 > h - side {
            page += 1;
            toc.insert_blank(page, w, h)?;
            y = side;
        }
        rows.push((page, y, x, lines, *to, s));
        y += rows.last().unwrap().3.len() as f64 * s.size * 1.5;
    }
    let extra = page + 1;
    let mut links = vec![];
    for (p, y, x, lines, to, s) in rows {
        let high = s.size * 1.5;
        for (k, l) in lines.iter().enumerate().filter(|l| !l.1.trim().is_empty()) {
            toc.write_line(p, pt(x, y + s.size + k as f64 * high), l, &s)?;
        }
        let base = y + s.size + (lines.len() - 1) as f64 * high;
        let num = (to + extra + 1).to_string();
        let nx = w - side - toc.text_width(&num, &s);
        toc.write_line(p, pt(nx, base), &num, &s)?;
        let plain = Style { size: 9., color: [120; 3], ..Default::default() };
        let (a, dot) = (x + toc.text_width(lines.last().map(String::as_str).unwrap_or(""), &s) + 6., toc.text_width(". ", &plain));
        let n = ((nx - 6. - a) / dot).floor();
        if n >= 2. {
            toc.write_line(p, pt(nx - 6. - n * dot, base), &". ".repeat(n as usize), &plain)?;
        }
        links.push((p, Rect::new(x, y, w - side, y + lines.len() as f64 * high), to + extra));
    }
    toc.close_pages();
    d.import(&toc, &(0..extra).collect::<Vec<_>>(), 0)?;
    let m = (0..extra).map(|p| Ok(d.view_matrix(p)?.inv())).collect::<Result<Vec<_>>>()?;
    d.restructure(|doc| links.iter().try_for_each(|(p, r, to)| structure::add_link(doc, *p, &m[*p].rect(r), &structure::Target::Page(*to))))?;
    Ok(extra)
}
fn gs(data: &[u8], how: &[&str]) -> Result<Vec<u8>> {
    let t = Scratch::new()?;
    std::fs::write(t.0.join("in.pdf"), data)?;
    let mut c = Command::new(ghostscript().ok_or_else(|| anyhow!("This needs Ghostscript."))?);
    c.args(["-q", "-dBATCH", "-dNOPAUSE", "-dSAFER", "-sDEVICE=pdfwrite", "-dCompatibilityLevel=1.7", "-dAutoRotatePages=/None", "-dDownsampleColorImages=false", "-dDownsampleGrayImages=false", "-dDownsampleMonoImages=false"]).args(how);
    let r = quiet(c.arg(format!("-sOutputFile={}", t.0.join("out.pdf").display())).arg(t.0.join("in.pdf"))).output()?;
    let v = std::fs::read(t.0.join("out.pdf")).unwrap_or_default();
    let pages = |v: &[u8]| Pdf::load(Arc::new(v.to_vec()), None).map(|p| p.page_count()).unwrap_or(0);
    if !r.status.success() || pages(&v) != pages(data) {
        bail!("Ghostscript could not convert this file. {}", String::from_utf8_lossy(&r.stderr).lines().next().unwrap_or(""));
    }
    Ok(v)
}
pub fn outlines(data: &[u8]) -> Result<Vec<u8>> {
    gs(data, &["-dNoOutputFonts"])
}
/// Cover every page with a sheet that changes the colors below it.
fn veil(data: &[u8], blend: &str, gray: f64) -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(data)?;
    let state = doc.add_object(dictionary! { "Type" => "ExtGState", "BM" => Object::Name(blend.as_bytes().to_vec()), "ca" => 1, "CA" => 1, "SMask" => "None" });
    for id in doc.get_pages().into_values().collect::<Vec<_>>() {
        let all = "-20000 -20000 40000 40000 re f";
        content::over(&mut doc, id, format!("q /PwVeil gs {gray} g {all} Q\n").into_bytes())?;
        content::own_resource(&mut doc, id, "ExtGState", "PwVeil", state)?;
        // Blending needs real paper underneath, not nothing.
        let paper = doc.add_object(Stream::new(Dictionary::new(), format!("q 1 g {all} Q\n").into_bytes()));
        let p = doc.get_object_mut(id)?.as_dict_mut()?;
        p.get_mut(b"Contents")?.as_array_mut()?.insert(0, paper.into());
        p.set("Group", dictionary! { "Type" => "Group", "S" => "Transparency", "CS" => "DeviceRGB", "I" => true });
    }
    store(doc)
}
pub fn invert(data: &[u8]) -> Result<Vec<u8>> {
    veil(data, "Difference", 1.)
}
/// Returns the file and whether the colors are really gone (not just covered).
pub fn gray(data: &[u8]) -> Result<(Vec<u8>, bool)> {
    if ghostscript().is_some() {
        return Ok((gs(data, &["-sColorConversionStrategy=Gray", "-sProcessColorModel=DeviceGray"])?, true));
    }
    Ok((veil(data, "Color", 0.5)?, false))
}
/// Drawings inside drawings that pages use, not those of comments or fields
fn forms_in(doc: &Document, res: &Dictionary, seen: &mut HashSet<ObjectId>) {
    let Some(x) = dict(doc, res, b"XObject") else { return };
    for o in x.iter().filter_map(|x| x.1.as_reference().ok()) {
        let Ok(s) = doc.get_object(o).and_then(|o| o.as_stream()) else { continue };
        if s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Form") && seen.insert(o) {
            if let Some(r) = dict(doc, &s.dict, b"Resources") {
                forms_in(doc, r, seen);
            }
        }
    }
}
pub fn recolor_text(data: &[u8], color: Rgb, keep_white: bool) -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(data)?;
    let mut forms = HashSet::new();
    for id in doc.get_pages().into_values().collect::<Vec<_>>() {
        forms_in(&doc, &content::resources(&doc, id)?, &mut forms);
        let p = content::Page::read(&doc, id)?;
        let new = doc.add_object(Stream::new(Dictionary::new(), content::recolor(&p.src, color, keep_white)?));
        doc.get_object_mut(id)?.as_dict_mut()?.set("Contents", new);
    }
    for id in forms {
        let s = doc.get_object_mut(id)?.as_stream_mut()?;
        let src = if s.dict.has(b"Filter") { s.decompressed_content()? } else { s.content.clone() };
        s.dict.remove(b"Filter");
        s.dict.remove(b"DecodeParms");
        s.set_content(content::recolor(&src, color, keep_white)?);
    }
    store(doc)
}
/// Remove every comment, drawing and stamp. Links and form fields stay.
pub fn uncomment(doc: &mut Document) -> Result<usize> {
    drop_annots(doc, |s| !matches!(s, b"Link" | b"Widget"))
}
fn drop_annots(doc: &mut Document, gone: impl Fn(&[u8]) -> bool) -> Result<usize> {
    let mut n = 0;
    for id in doc.get_pages().into_values().collect::<Vec<_>>() {
        let Ok(a) = doc.get_dictionary(id)?.get(b"Annots").cloned() else { continue };
        let list = doc.dereference(&a)?.1.as_array().cloned().unwrap_or_default();
        let keep: Vec<Object> = list.iter().filter(|o| !doc.dereference(o).ok().and_then(|o| o.1.as_dict().ok()?.get(b"Subtype").ok()?.as_name().ok()).is_some_and(|s| gone(s))).cloned().collect();
        n += list.iter().filter(|o| !keep.contains(o) && doc.dereference(o).ok().and_then(|o| o.1.as_dict().ok()?.get(b"Subtype").ok()?.as_name().ok()).is_some_and(|s| s != b"Popup")).count();
        doc.get_object_mut(id)?.as_dict_mut()?.set("Annots", keep);
    }
    Ok(n)
}
/// Take out everything a reader can't see: scripts, attached files, hidden layers, author details, thumbnails.
pub fn sanitize(data: &[u8], comments: bool) -> Result<(Vec<u8>, Vec<String>)> {
    let mut doc = Document::load_mem(data)?;
    let mut did: Vec<String> = vec![];
    let many = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    // Layers that are switched off
    let off: HashSet<ObjectId> = structure::layers(&doc).into_iter().filter(|l| !l.2).map(|l| l.0).collect();
    if !off.is_empty() {
        content::drop_layers(&mut doc, &off)?;
        did.push(many(off.len(), "hidden layer"));
    }
    doc.catalog_mut()?.remove(b"OCProperties");
    let files = structure::attachments(&doc).len();
    let bad = |s: &[u8]| matches!(s, b"JavaScript" | b"Launch" | b"SubmitForm" | b"ImportData" | b"GoToE" | b"GoToR" | b"Rendition" | b"Movie" | b"Sound" | b"RichMediaExecute" | b"Trans" | b"GoTo3DView");
    let pieces = drop_annots(&mut doc, |s| matches!(s, b"FileAttachment" | b"Screen" | b"Movie" | b"Sound" | b"RichMedia" | b"3D") || comments && !matches!(s, b"Link" | b"Widget"))?;
    if pieces > 0 {
        did.push(many(pieces, if comments { "comment or media item" } else { "media item" }));
    }
    let cat = doc.catalog()?.clone();
    if let Some(mut names) = dict(&doc, &cat, b"Names").cloned() {
        names.remove(b"JavaScript");
        names.remove(b"EmbeddedFiles");
        names.remove(b"AlternatePresentations");
        names.remove(b"Renditions");
        doc.catalog_mut()?.set("Names", names);
    }
    if files > 0 {
        did.push(many(files, "attached file"));
    }
    for k in [&b"AA"[..], b"Collection", b"AF", b"SpiderInfo", b"PagewrightLayers", b"Perms", b"Legal", b"Threads"] {
        doc.catalog_mut()?.remove(k);
    }
    // Actions that run something. Found by looking through what each action slot leads to.
    let run: HashSet<ObjectId> = doc.objects.iter().filter(|(_, o)| o.as_dict().is_ok_and(|d| d.get(b"S").and_then(|s| s.as_name()).is_ok_and(bad))).map(|x| *x.0).collect();
    let mut scripts = 0;
    fn sweep(o: &mut Object, run: &HashSet<ObjectId>, bad: &dyn Fn(&[u8]) -> bool, n: &mut usize) {
        let d = match o {
            Object::Array(a) => return a.iter_mut().for_each(|o| sweep(o, run, bad, n)),
            Object::Dictionary(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => return,
        };
        for k in [&b"Metadata"[..], b"PieceInfo", b"LastModified", b"Thumb", b"XFA", b"PMD", b"SeparationInfo", b"JS"] {
            if d.remove(k).is_some() && k == b"JS" {
                *n += 1;
            }
        }
        // Event slots run on opening, typing and so on.
        if d.get(b"AA").is_ok() {
            d.remove(b"AA");
            *n += 1;
        }
        for k in [&b"A"[..], b"PA", b"OpenAction", b"Next"] {
            let gone = match d.get(k) {
                Ok(Object::Reference(r)) => run.contains(r),
                Ok(Object::Dictionary(a)) => a.get(b"S").and_then(|s| s.as_name()).is_ok_and(bad),
                _ => false,
            };
            if gone {
                d.remove(k);
                *n += 1;
            }
        }
        d.iter_mut().for_each(|(_, v)| sweep(v, run, bad, n));
    }
    for (id, o) in doc.objects.iter_mut() {
        if run.contains(id) {
            *o = Object::Null;
        } else {
            sweep(o, &run, &bad, &mut scripts);
        }
    }
    if scripts > 0 {
        did.push("scripts and automatic actions".into());
    }
    if let Some(i) = doc.trailer.remove(b"Info") {
        if doc.dereference(&i).is_ok_and(|i| i.1.as_dict().is_ok_and(|d| !d.is_empty())) {
            did.push("title, author and app details".into());
        }
    }
    let v = store(doc)?;
    // Nothing visible may change, apart from comments and media that were asked for.
    let (mut a, mut b) = (Pdf::load(Arc::new(data.to_vec()), None)?, Pdf::load(Arc::new(v.clone()), None)?);
    a.enable_form();
    b.enable_form();
    if a.page_count() != b.page_count() {
        bail!("The cleaned file failed its check, so it was not saved.");
    }
    for i in 0..a.page_count() {
        let (x, y) = (a.render(i, 0.6, false, false)?, b.render(i, 0.6, false, false)?);
        if x.dimensions() != y.dimensions() || x.pixels().zip(y.pixels()).filter(|(a, b)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 40)).count() > 12 {
            bail!("Page {} would look different without its hidden parts, so nothing was saved. Try Pages to Pictures instead.", i + 1);
        }
        a.trim_pages(4);
        b.trim_pages(4);
    }
    Ok((v, did))
}
/// Every picture in a file, in its stored form where that is a JPEG.
pub fn pictures(data: &[u8], step: &mut dyn FnMut(f64)) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let mut doc = Document::load_mem(data)?;
    let is = |s: &Stream| s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Image");
    let num = |doc: &Document, s: &Stream, k: &[u8]| s.dict.get(k).and_then(|o| doc.dereference(o)).and_then(|o| o.1.as_i64()).unwrap_or(0);
    let masks: HashSet<ObjectId> = doc.objects.values().filter_map(|o| o.as_stream().ok()).filter(|s| is(s)).flat_map(|s| [&b"SMask"[..], b"Mask"].into_iter().filter_map(|k| s.dict.get(k).ok()?.as_reference().ok())).collect();
    let (mut out, mut draw, mut seen) = (vec![], vec![], HashSet::new());
    for (id, o) in doc.objects.iter().filter(|x| !masks.contains(x.0)) {
        let Ok(s) = o.as_stream() else { continue };
        let (w, h) = (num(&doc, s, b"Width"), num(&doc, s, b"Height"));
        if !is(s) || w < 8 || h < 8 || w * h > 400_000_000 || s.dict.get(b"ImageMask").and_then(|m| m.as_bool()).unwrap_or(false) {
            continue;
        }
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut k = DefaultHasher::new();
        (&s.content, w, h).hash(&mut k);
        if !seen.insert(k.finish()) {
            continue;
        }
        let f: Vec<Vec<u8>> = s.filters().map(|f| f.iter().map(|f| f.to_vec()).collect()).unwrap_or_default();
        if f.len() == 1 && f[0] == b"DCTDecode" && !s.dict.has(b"SMask") && !s.dict.has(b"Decode") {
            out.push(("jpg", s.content.clone()));
        } else {
            draw.push((*id, w, h));
        }
    }
    if draw.is_empty() {
        return Ok(out);
    }
    // Let PDFium decode the rest: one page per picture.
    let root = doc.catalog()?.get(b"Pages")?.as_reference()?;
    let mut kids: Vec<Object> = vec![];
    for (id, w, h) in &draw {
        let c = doc.add_object(Stream::new(Dictionary::new(), format!("{w} 0 0 {h} 0 0 cm /I Do").into_bytes()));
        kids.push(doc.add_object(dictionary! { "Type" => "Page", "Parent" => root, "MediaBox" => vec![0.into(), 0.into(), Object::Integer(*w), Object::Integer(*h)], "Resources" => dictionary! { "XObject" => dictionary! { "I" => *id } }, "Contents" => c }).into());
    }
    doc.set_object(root, dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids });
    for k in [&b"AcroForm"[..], b"Outlines", b"Names", b"StructTreeRoot", b"OpenAction"] {
        doc.catalog_mut()?.remove(k);
    }
    let p = Pdf::load(Arc::new(store(doc)?), None)?;
    for i in 0..p.page_count() {
        step(i as f64 / draw.len() as f64);
        let Some(it) = p.items(i)?.into_iter().find(|x| x.kind == ItemKind::Image) else { continue };
        if let Ok(img) = p.item_image(i, &it) {
            let mut v = vec![];
            let img = if img.pixels().all(|p| p[3] == 255) { image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img).to_rgb8()) } else { image::DynamicImage::ImageRgba8(img) };
            img.write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Png)?;
            out.push(("png", v));
        }
        p.trim_pages(2);
    }
    Ok(out)
}
/// Pages as plain pictures: nothing to select, copy or edit.
pub fn raster(d: &Pdf, dpi: f64, step: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    let out = Pdf::new()?;
    let n = d.page_count();
    for i in 0..n {
        step(i as f64 / n as f64);
        let (w, h) = d.page_size(i);
        let img = image::DynamicImage::ImageRgb8(d.render_rgb(i, dpi.min(72. * 12000. / w.max(h)))?);
        let jpg = crate::surgery::jpeg(&img, 88)?;
        out.insert_blank(i, w, h)?;
        out.add_image_new_page(i, &img.to_rgba8(), Some(&jpg), &Rect::new(0., 0., w, h))?;
        out.close_pages();
        d.trim_pages(4);
    }
    out.save()
}
/// "Pages 1-3: Letter, 8.5 × 11 in (216 × 279 mm), upright"
pub fn sizes(d: &Pdf) -> Vec<String> {
    let name = |w: f64, h: f64| [("Letter", 612., 792.), ("Legal", 612., 1008.), ("Tabloid", 792., 1224.), ("A3", 841.89, 1190.55), ("A4", 595.28, 841.89), ("A5", 419.53, 595.28), ("A6", 297.64, 419.53), ("Executive", 522., 756.)].iter().find(|s| (s.1 - w.min(h)).abs() < 3. && (s.2 - w.max(h)).abs() < 3.).map(|s| format!("{}, ", s.0)).unwrap_or_default();
    let mut runs: Vec<(usize, usize, (f64, f64))> = vec![];
    for i in 0..d.page_count() {
        let s = d.page_size(i);
        match runs.last_mut() {
            Some(r) if (r.2 .0 - s.0).abs() < 0.5 && (r.2 .1 - s.1).abs() < 0.5 => r.1 = i,
            _ => runs.push((i, i, s)),
        }
    }
    let t = |v: f64| { let s = format!("{v:.2}"); s.trim_end_matches('0').trim_end_matches('.').to_string() };
    runs.into_iter().map(|(a, b, (w, h))| format!("{}: {}{} × {} in ({:.0} × {:.0} mm), {}", if a == b { format!("Page {}", a + 1) } else { format!("Pages {}-{}", a + 1, b + 1) }, name(w, h), t(w / 72.), t(h / 72.), w / 72. * 25.4, h / 72. * 25.4, if (w - h).abs() < 1. { "square" } else if w > h { "sideways" } else { "upright" })).collect()
}

// ---------------------------------------------------------------- text formats

/// Web links on a page with the words under each
fn links(d: &Pdf, i: usize) -> Result<Vec<(Rect, String, String)>> {
    let chars = d.chars(i)?;
    Ok(d.annots(i)?.into_iter().filter(|a| a.subtype == AN_LINK).filter_map(|a| {
        let mid = |r: &Rect| pt((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.);
        let Some(LinkTarget::Url(u)) = d.link_at(i, mid(&a.rect)) else { return None };
        let t: String = chars.iter().filter(|c| a.rect.contains(mid(&c.r)) && !c.c.is_control()).map(|c| c.c).collect();
        Some((a.rect, t.trim().to_string(), u))
    }).collect())
}
pub fn markdown(d: &Pdf, step: &mut dyn FnMut(f64)) -> Result<String> {
    let n = d.page_count();
    let mut pages = vec![];
    // Body text is the size most letters have.
    let mut body: BTreeMap<i64, usize> = BTreeMap::new();
    for i in 0..n {
        step(i as f64 / n as f64);
        let v = d.paras(i)?;
        for p in &v {
            *body.entry((p.style.size * 2.).round() as i64).or_default() += p.text.chars().count();
        }
        pages.push((v, links(d, i)?));
        d.trim_pages(8);
    }
    let body = body.iter().max_by_key(|b| b.1).map(|b| *b.0 as f64 / 2.).unwrap_or(11.);
    let mut heads: Vec<i64> = pages.iter().flat_map(|p| &p.0).filter(|p| p.style.size > body * 1.12 && p.text.chars().count() < 160).map(|p| (p.style.size * 2.).round() as i64).collect();
    heads.sort_unstable_by(|a, b| b.cmp(a));
    heads.dedup();
    let esc = |s: &str| s.trim().chars().flat_map(|c| if "\\`*_[]<>|".contains(c) { vec!['\\', c] } else { vec![c] }).collect::<String>();
    let mut out = String::new();
    let mut list = false;
    for (i, (paras, links)) in pages.iter().enumerate() {
        let (w, _) = d.page_size(i);
        let cells: Vec<_> = paras.iter().enumerate().map(|(n, p)| (p.rect, n, p.text.clone(), p.style.bold)).collect();
        let tables = crate::access::tables(&cells, w);
        let held: HashSet<usize> = tables.iter().flat_map(|t| t.rows.iter().flatten().flatten().copied()).collect();
        let things = paras.iter().enumerate().filter(|p| !held.contains(&p.0)).map(|(n, p)| (p.rect, n)).chain(tables.iter().enumerate().map(|(k, t)| (t.area, paras.len() + k))).collect();
        let words = |p: &Para| {
            let mut t = esc(&p.text);
            for (r, said, url) in links.iter().filter(|l| !l.1.is_empty() && p.rect.grow(3.).contains(pt((l.0.x0 + l.0.x1) / 2., (l.0.y0 + l.0.y1) / 2.))) {
                let _ = r;
                let s = esc(said);
                if let Some(k) = t.find(&s) {
                    t.replace_range(k..k + s.len(), &format!("[{s}]({})", url.replace(' ', "%20").replace(')', "%29")));
                }
            }
            t
        };
        for n in crate::access::order(things, 0) {
            if let Some(t) = n.checked_sub(paras.len()).map(|k| &tables[k]) {
                if list { out += "\n"; list = false; }
                for (k, r) in t.rows.iter().enumerate() {
                    let row: Vec<String> = r.iter().map(|c| c.iter().map(|n| words(&paras[*n])).collect::<Vec<_>>().join(" ")).collect();
                    // Markdown tables always have a heading row.
                    if k == 0 && !t.head { out += &format!("|{}\n|{}\n", " |".repeat(row.len()), " --- |".repeat(row.len())); }
                    out += &format!("| {} |\n", row.join(" | "));
                    if k == 0 && t.head { out += &format!("|{}\n", " --- |".repeat(row.len())); }
                }
                out += "\n";
                continue;
            }
            let p = &paras[n];
            let t = words(p);
            if t.is_empty() { continue; }
            let size = (p.style.size * 2.).round() as i64;
            let first = p.text.trim().split_whitespace().next().unwrap_or("");
            let dot = first.chars().count() == 1 && "•◦▪‣●○■–-·*".contains(first);
            let num = first.len() < 5 && first.len() > 1 && first.ends_with(['.', ')']) && first[..first.len() - 1].chars().all(|c| c.is_ascii_digit());
            let head = heads.iter().position(|h| *h == size).filter(|_| p.text.chars().count() < 160);
            let item = (dot || num) && head.is_none();
            if list && !item { out += "\n"; }
            list = item;
            if let Some(h) = head {
                out += &format!("{} {t}\n\n", "#".repeat((h + 1).min(6)));
            } else if dot {
                out += &format!("- {}\n", t.trim_start_matches('\\').chars().skip(1).collect::<String>().trim());
            } else if num {
                let rest = t.split_once(' ').map(|x| x.1).unwrap_or("");
                out += &format!("{}. {}\n", &first[..first.len() - 1], rest.trim());
            } else {
                let t = if t.starts_with(['#', '+', '-', '=']) { format!("\\{t}") } else { t };
                out += &match (p.style.bold, p.style.italic) { (true, true) => format!("***{t}***\n\n"), (true, _) => format!("**{t}**\n\n"), (_, true) => format!("*{t}*\n\n"), _ => format!("{t}\n\n") };
            }
        }
    }
    Ok(out.trim().to_string() + "\n")
}
pub fn json(d: &Pdf, name: &str, step: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    use serde_json::json;
    let doc = Document::load_mem(&d.save()?)?;
    let info = structure::info(&doc);
    let n = d.page_count();
    let r1 = |v: f64| (v * 10.).round() / 10.;
    let at = |r: &Rect| json!([r1(r.x0), r1(r.y0), r1(r.x1), r1(r.y1)]);
    let mut pages = vec![];
    for i in 0..n {
        step(i as f64 / n as f64);
        let (w, h) = d.page_size(i);
        pages.push(json!({
            "number": i + 1, "width": r1(w), "height": r1(h), "text": d.text(i)?.replace("\r\n", "\n"),
            "paragraphs": d.paras(i)?.iter().map(|p| json!({ "text": p.text, "box": at(&p.rect), "size": r1(p.style.size), "bold": p.style.bold, "italic": p.style.italic })).collect::<Vec<_>>(),
            "links": links(d, i)?.iter().map(|l| json!({ "text": l.1, "url": l.2, "box": at(&l.0) })).collect::<Vec<_>>(),
        }));
        d.trim_pages(8);
    }
    let fields: BTreeMap<String, String> = structure::values(&doc).into_iter().collect();
    Ok(serde_json::to_vec_pretty(&json!({
        "file": name, "title": info[0], "author": info[1], "subject": info[2], "keywords": info[3], "page_count": n,
        "bookmarks": d.outline().iter().map(|b| json!({ "title": b.title, "page": b.page.map(|p| p + 1), "level": b.depth + 1 })).collect::<Vec<_>>(),
        "form_fields": fields, "pages": pages,
    }))?)
}
/// Reorder for web servers, so that the first page shows before the rest has arrived
pub fn web_view(data: &[u8]) -> Result<Vec<u8>> {
    crate::linearize::linearize(data)
}

// ---------------------------------------------------------------- OCR with review

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Word {
    pub page: usize,
    pub area: [f64; 4],
    pub text: String,
    /// How sure the OCR is, 0 to 100
    pub sure: f64,
}
/// Reads Tesseract's table of words
pub fn words(tsv: &str, page: usize, dpi: f64) -> Vec<Word> {
    let z = 72. / dpi;
    tsv.lines().skip(1).filter_map(|l| {
        let c: Vec<&str> = l.split('\t').collect();
        let n = |k: usize| c.get(k)?.parse::<f64>().ok();
        let text = c.get(11)?.trim();
        (n(0)? == 5. && !text.is_empty()).then_some(Word { page, area: [n(6)? * z, n(7)? * z, (n(6)? + n(8)?) * z, (n(7)? + n(9)?) * z], text: text.into(), sure: n(10)? })
    }).collect()
}
