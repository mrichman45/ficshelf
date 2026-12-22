//! Posters, portfolios, printed reports, document comparison and other bigger jobs.
use crate::engine::*;
use crate::geom::*;
use crate::structure;
use crate::tools::Event;
use anyhow::{anyhow, Result};
use lopdf::{dictionary, Object};
use std::path::Path;
use std::sync::Arc;

/// A plain document written top to bottom, for lists and summaries.
pub struct Report {
    pub pdf: Pdf,
    page: usize,
    y: f64,
}
const SIDE: f64 = 54.;
impl Report {
    pub fn new(title: &str) -> Result<Report> {
        let mut r = Report { pdf: Pdf::new()?, page: 0, y: SIDE };
        r.pdf.insert_blank(0, 612., 792.)?;
        r.line(title, 18., true, [20, 20, 20], 0.)?;
        r.y += 8.;
        Ok(r)
    }
    pub fn line(&mut self, text: &str, size: f64, bold: bool, color: Rgb, indent: f64) -> Result<()> {
        let st = Style { size, bold, color, ..Default::default() };
        // Letters the built-in fonts lack would stop the whole report.
        let fine = crate::script::shape(text, &st).is_ok();
        let text: String = text.chars().map(|c| { let n = c as u32; if fine { if c.is_control() { ' ' } else { c } } else if (0x590..0x1e00).contains(&n) || (0x2e80..0xfb00).contains(&n) || n >= 0xfb50 { '?' } else if c.is_control() { ' ' } else { c } }).collect();
        for row in self.pdf.wrap_text(&text, &st, 612. - 2. * SIDE - indent) {
            if self.y + size * 1.3 > 792. - SIDE {
                self.page += 1;
                self.pdf.insert_blank(self.page, 612., 792.)?;
                self.y = SIDE;
            }
            if !row.trim().is_empty() {
                self.pdf.write_line(self.page, pt(SIDE + indent, self.y + size), &row, &st)?;
            }
            self.y += size * 1.3;
        }
        Ok(())
    }
    pub fn gap(&mut self, h: f64) {
        self.y += h;
    }
    pub fn done(self) -> Result<Pdf> {
        self.pdf.close_pages();
        Ok(self.pdf)
    }
}

/// Split every page over several sheets, to be taped together.
pub fn poster(d: &Pdf, across: usize, sheet: (f64, f64), overlap: f64, step: &mut dyn FnMut(f64)) -> Result<(Vec<u8>, usize, usize)> {
    let mut doc = lopdf::Document::load_mem(&d.save()?)?;
    let ids: Vec<_> = doc.get_pages().into_values().collect();
    for id in &ids {
        let r = crate::content::resources(&doc, *id)?;
        doc.get_object_mut(*id)?.as_dict_mut()?.set("Resources", r);
    }
    let root = doc.catalog()?.get(b"Pages")?.as_reference()?;
    let (mut kids, mut tall) = (vec![], 1);
    let margin = 18.;
    for (i, id) in ids.iter().enumerate() {
        step(i as f64 / ids.len() as f64);
        let (w, h) = d.page_size(i);
        let sheet = if (w > h) == (sheet.0 > sheet.1) { sheet } else { (sheet.1, sheet.0) };
        let (iw, ih) = (sheet.0 - 2. * margin, sheet.1 - 2. * margin);
        let big = iw * across as f64 - overlap * (across - 1) as f64;
        let z = big / w;
        let down = ((h * z - overlap) / (ih - overlap)).ceil().max(1.) as usize;
        tall = tall.max(down);
        let view = d.view_matrix(i)?;
        for r in 0..down {
            for c in 0..across {
                let mut page = doc.get_dictionary(*id)?.clone();
                for k in [&b"CropBox"[..], b"TrimBox", b"BleedBox", b"ArtBox", b"Rotate", b"Annots", b"StructParents", b"Group"] {
                    page.remove(k);
                }
                page.set("Parent", root);
                page.set("MediaBox", vec![0.into(), 0.into(), Object::Real(sheet.0 as f32), Object::Real(sheet.1 as f32)]);
                let new = doc.add_object(page);
                let (x, y) = (margin - c as f64 * (iw - overlap), margin - r as f64 * (ih - overlap));
                // page, displayed, enlarged and shifted, then back to y-up
                let m = view.then(&Mat::new(z, 0., 0., z, x, y)).then(&Mat::new(1., 0., 0., -1., 0., sheet.1));
                crate::content::mirror(&mut doc, new, &m)?;
                // Trim guides in the margin, outside what is kept
                let (a, b) = (margin, margin);
                let guides: String = [(a, b), (sheet.0 - a, b), (a, sheet.1 - b), (sheet.0 - a, sheet.1 - b)].iter().map(|(x, y)| format!("{x} {} m {x} {} l S {} {y} m {} {y} l S ", if *y < sheet.1 / 2. { 2. } else { sheet.1 - 2. }, if *y < sheet.1 / 2. { y - 3. } else { y + 3. }, if *x < sheet.0 / 2. { 2. } else { sheet.0 - 2. }, if *x < sheet.0 / 2. { x - 3. } else { x + 3. })).collect();
                crate::content::over(&mut doc, new, format!("q 1 g 0 0 {0} {1} re {a} {b} {iw} {ih} re f* 0.5 G 0.5 w {guides}Q\n", sheet.0, sheet.1).into_bytes())?;
                kids.push(Object::Reference(new));
            }
        }
    }
    let n = kids.len() as i64;
    let p = doc.get_object_mut(root)?.as_dict_mut()?;
    p.set("Kids", kids);
    p.set("Count", n);
    for k in [&b"Outlines"[..], b"AcroForm", b"StructTreeRoot", b"MarkInfo", b"Names", b"Dests", b"OpenAction", b"PageLabels"] {
        doc.catalog_mut()?.remove(k);
    }
    doc.prune_objects();
    let mut v = vec![];
    doc.save_to(&mut v)?;
    Ok((v, across, tall))
}

/// Any files bundled into one PDF with a contents page.
pub fn portfolio(files: &[std::path::PathBuf]) -> Result<Vec<u8>> {
    let mut r = Report::new("Portfolio")?;
    r.line("This PDF carries the files below. Open them from your PDF app’s attachments list.", 11., false, [90, 90, 90], 0.)?;
    r.gap(10.);
    for f in files {
        let n = std::fs::metadata(f)?.len() as usize;
        r.line(&format!("{}   ({})", f.file_name().unwrap_or_default().to_string_lossy(), crate::tools::human(n)), 12., false, [20, 20, 20], 0.)?;
    }
    let mut p = r.done()?;
    p.restructure(|doc| {
        for f in files {
            structure::attach(doc, &f.file_name().unwrap_or_default().to_string_lossy(), std::fs::read(f)?)?;
        }
        doc.catalog_mut()?.set("Collection", dictionary! { "Type" => "Collection", "View" => "D" });
        doc.catalog_mut()?.set("PageMode", "UseAttachments");
        Ok(())
    })?;
    p.save()
}

// -------------------------------------------------------------------- compare

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edit {
    Same(usize, usize),
    Old(usize),
    New(usize),
}
/// Shortest list of changes between two sequences (Myers), or None if they have too little in common.
pub fn diff<T: PartialEq>(a: &[T], b: &[T], limit: usize) -> Option<Vec<Edit>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = ((n + m) as usize).min(limit) as isize;
    let o = max + 1;
    let mut v = vec![0isize; 2 * o as usize + 1];
    let mut trace: Vec<Vec<isize>> = vec![];
    let end = 'found: {
        for d in 0..=max {
            trace.push(v[(o - d - 1).max(0) as usize..=(o + d + 1) as usize].to_vec());
            for k in (-d..=d).step_by(2) {
                let mut x = if k == -d || (k != d && v[(o + k - 1) as usize] < v[(o + k + 1) as usize]) { v[(o + k + 1) as usize] } else { v[(o + k - 1) as usize] + 1 };
                while x < n && x - k < m && x - k >= 0 && a[x as usize] == b[(x - k) as usize] {
                    x += 1;
                }
                v[(o + k) as usize] = x;
                if x >= n && x - k >= m {
                    break 'found d;
                }
            }
        }
        return None;
    };
    let (mut x, mut y, mut out) = (n, m, vec![]);
    for d in (0..=end).rev() {
        let t = &trace[d as usize];
        let at = |k: isize| t[(k + d + 1) as usize];
        let k = x - y;
        let up = k == -d || (k != d && at(k - 1) < at(k + 1));
        let pk = if up { k + 1 } else { k - 1 };
        let (px, py) = if d == 0 { (0, 0) } else { (at(pk), at(pk) - pk) };
        while x > px.max(0) && y > py.max(0) && (d == 0 || (x > px + (!up) as isize || y > py + up as isize)) {
            x -= 1;
            y -= 1;
            out.push(Edit::Same(x as usize, y as usize));
        }
        if d > 0 {
            if up { y -= 1; out.push(Edit::New(y as usize)) } else { x -= 1; out.push(Edit::Old(x as usize)) }
        }
    }
    out.reverse();
    Some(out)
}
fn words(p: &Pdf, i: usize) -> Vec<String> {
    p.text(i).unwrap_or_default().split_whitespace().map(str::to_string).collect()
}
/// The same words top to bottom as seen, whatever order the file draws them in
fn seen(p: &Pdf, i: usize) -> Vec<String> {
    let (mut v, mut cur): (Vec<(Rect, String)>, Option<(Rect, String)>) = (vec![], None);
    for c in p.chars(i).unwrap_or_default() {
        if c.c.is_whitespace() || c.c.is_control() {
            v.extend(cur.take());
        } else if let Some((r, w)) = cur.as_mut().filter(|x| (c.r.x0 - x.0.x1).abs() < c.r.h()) {
            *r = r.union(&c.r);
            w.push(c.c);
        } else {
            v.extend(cur.take());
            cur = Some((c.r, c.c.to_string()));
        }
    }
    v.extend(cur);
    let mid = |r: &Rect| (r.y0 + r.y1) / 2.;
    v.sort_by(|a, b| mid(&a.0).total_cmp(&mid(&b.0)));
    let mut lines: Vec<Vec<(Rect, String)>> = vec![];
    for w in v {
        match lines.last_mut() {
            Some(l) if mid(&w.0) - mid(&l[0].0) < l[0].0.h() * 0.5 => l.push(w),
            _ => lines.push(vec![w]),
        }
    }
    lines.iter_mut().for_each(|l| l.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0)));
    lines.into_iter().flatten().map(|w| w.1).collect()
}
/// Which old page goes with which new one, so one inserted page doesn't throw off all the rest.
pub fn pair_pages(a: &Pdf, b: &Pdf) -> Vec<(Option<usize>, Option<usize>)> {
    let get = |p: &Pdf| (0..p.page_count()).map(|i| { let w = words(p, i); p.trim_pages(16); w }).collect::<Vec<_>>();
    let (x, y) = (get(a), get(b));
    let (n, m) = (x.len(), y.len());
    if x.iter().all(|w| w.is_empty()) || n * m > 4_000_000 {
        return (0..n.max(m)).map(|i| ((i < n).then_some(i), (i < m).then_some(i))).collect();
    }
    let sets: [Vec<std::collections::HashSet<&String>>; 2] = [x.iter().map(|w| w.iter().collect()).collect(), y.iter().map(|w| w.iter().collect()).collect()];
    let like = |i: usize, j: usize| {
        let (p, q) = (&sets[0][i], &sets[1][j]);
        if p.is_empty() && q.is_empty() { return 0.6; }
        2. * p.intersection(q).count() as f64 / (p.len() + q.len()).max(1) as f64
    };
    // Best total likeness, keeping the order
    let mut t = vec![vec![0f64; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let l = like(i, j);
            t[i][j] = (if l > 0.3 { t[i + 1][j + 1] + l } else { 0. }).max(t[i + 1][j]).max(t[i][j + 1]);
        }
    }
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < n || j < m {
        let l = if i < n && j < m { like(i, j) } else { 0. };
        if i < n && j < m && l > 0.3 && t[i][j] <= t[i + 1][j + 1] + l + 1e-9 {
            out.push((Some(i), Some(j)));
            (i, j) = (i + 1, j + 1);
        } else if i < n && (j >= m || t[i + 1][j] >= t[i][j + 1]) {
            out.push((Some(i), None));
            i += 1;
        } else {
            out.push((None, Some(j)));
            j += 1;
        }
    }
    out
}
pub struct Change {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub cut: String,
    pub added: String,
    pub before: String,
}
/// Wording changes, page pair by page pair.
pub fn wording(a: &Pdf, b: &Pdf, pairs: &[(Option<usize>, Option<usize>)]) -> Vec<Change> {
    let mut out: Vec<Change> = vec![];
    for (i, j) in pairs {
        // Drawing order and visual order can each mislead; the truth is whichever shows less change.
        let (x, y) = (i.map(|i| words(a, i)).unwrap_or_default(), j.map(|j| words(b, j)).unwrap_or_default());
        let (u, v) = (i.map(|i| seen(a, i)).unwrap_or_default(), j.map(|j| seen(b, j)).unwrap_or_default());
        let cost = |p: &[String], q: &[String]| diff(p, q, 3000).map(|e| e.iter().filter(|e| !matches!(e, Edit::Same(..))).count()).unwrap_or(usize::MAX);
        let (x, y) = if cost(&u, &v) < cost(&x, &y) { (u, v) } else { (x, y) };
        let few = |w: &[String]| if w.len() > 40 { format!("{} … ({} words)", w[..30].join(" "), w.len()) } else { w.join(" ") };
        let new = |cut: &[String], added: &[String], before: String| Change { old: *i, new: *j, cut: few(cut), added: few(added), before };
        match diff(&x, &y, 3000) {
            Some(e) => {
                let (mut k, mut cut, mut add) = (0, vec![], vec![]);
                while k <= e.len() {
                    match e.get(k) {
                        Some(Edit::Old(n)) => cut.push(x[*n].clone()),
                        Some(Edit::New(n)) => add.push(y[*n].clone()),
                        _ => {
                            if !cut.is_empty() || !add.is_empty() {
                                let at = match e.get(k) { Some(Edit::Same(p, _)) => *p, _ => x.len() } - cut.len();
                                out.push(new(&cut, &add, x[at.saturating_sub(5)..at].join(" ")));
                                cut.clear();
                                add.clear();
                            }
                        }
                    }
                    k += 1;
                }
            }
            None => out.push(new(&x, &y, String::new())),
        }
    }
    out
}

// -------------------------------------------------------------------- comments

pub fn comment_list(d: &Pdf) -> Vec<(usize, usize, Annot)> {
    let mut out = vec![];
    for i in 0..d.page_count() {
        let all: Vec<Annot> = d.annots(i).unwrap_or_default().into_iter().filter(|a| !matches!(a.subtype, AN_LINK | AN_POPUP | AN_WIDGET) && !AN_MEDIA[1..].contains(&a.subtype)).collect();
        fn add(all: &[Annot], a: &Annot, page: usize, depth: usize, out: &mut Vec<(usize, usize, Annot)>) {
            if depth > 20 { return; }
            out.push((page, depth, a.clone()));
            all.iter().filter(|r| r.reply_to == Some(a.index)).for_each(|r| add(all, r, page, depth + 1, out));
        }
        all.iter().filter(|a| a.reply_to.is_none()).for_each(|a| add(&all, a, i, 0, &mut out));
        d.trim_pages(16);
    }
    out
}
pub fn kind(a: &Annot) -> &'static str {
    match a.subtype { _ if a.reply_to.is_some() => "Reply", AN_TEXT => "Note", AN_FREETEXT => "Text Box", AN_HIGHLIGHT => "Highlight", AN_UNDERLINE => "Underline", AN_STRIKE => "Strikeout", AN_STAMP => "Drawing or Stamp", _ => "Markup" }
}
/// Words under a highlight, underline or strikeout
pub fn marked_text(d: &Pdf, page: usize, a: &Annot) -> String {
    if !matches!(a.subtype, AN_HIGHLIGHT | AN_UNDERLINE | AN_STRIKE) { return String::new(); }
    let t: String = d.chars(page).unwrap_or_default().iter().filter(|c| a.rect.contains(pt((c.r.x0 + c.r.x1) / 2., (c.r.y0 + c.r.y1) / 2.))).map(|c| if c.c.is_control() { ' ' } else { c.c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn comment_pdf(d: &Pdf, name: &str) -> Result<Vec<u8>> {
    let mut r = Report::new(&format!("Comments in {name}"))?;
    let mut last = usize::MAX;
    for (p, depth, a) in comment_list(d) {
        if p != last {
            r.gap(8.);
            r.line(&format!("Page {}", p + 1), 13., true, [14, 124, 116], 0.)?;
            last = p;
        }
        let who: Vec<&str> = [kind(&a), &a.author, &a.date, if a.resolved { "Resolved" } else { "" }].into_iter().filter(|s| !s.is_empty()).collect();
        let x = 18. * depth.min(6) as f64;
        r.line(&who.join(", "), 9.5, false, [110, 110, 110], x)?;
        let m = marked_text(d, p, &a);
        if !m.is_empty() { r.line(&format!("“{m}”"), 11., false, [70, 70, 70], x)?; }
        if !a.contents.trim().is_empty() { for l in a.contents.trim().lines() { r.line(l, 11., false, [20, 20, 20], x)?; } }
        r.gap(5.);
    }
    r.done()?.save()
}

// -------------------------------------------------------------------- print shop

/// One sheet per page with each printing plate in gray, and how much ink it needs.
pub fn plates(files: &[(usize, Vec<(String, image::RgbImage)>)]) -> Result<Vec<u8>> {
    let d = Pdf::new()?;
    for (n, (page, list)) in files.iter().enumerate() {
        let cols = 2.max((list.len() as f64).sqrt().ceil() as usize);
        let rows = list.len().div_ceil(cols).max(1);
        d.insert_blank(n, 612., 792.)?;
        d.write_line(n, pt(36., 40.), &format!("Page {}", page + 1), &Style { size: 14., bold: true, ..Default::default() })?;
        let (cw, ch) = ((612. - 72.) / cols as f64, (792. - 90.) / rows as f64);
        for (k, (name, img)) in list.iter().enumerate() {
            let (x, y) = (36. + cw * (k % cols) as f64, 60. + ch * (k / cols) as f64);
            let ink = img.pixels().map(|p| 255 - p[0] as u64).sum::<u64>() as f64 / (img.pixels().len() as f64 * 2.55);
            d.write_line(n, pt(x, y + 10.), &format!("{name}: {ink:.1}% ink"), &Style { size: 10., ..Default::default() })?;
            let z = ((cw - 12.) / img.width() as f64).min((ch - 30.) / img.height() as f64);
            let r = Rect::new(x, y + 16., x + img.width() as f64 * z, y + 16. + img.height() as f64 * z);
            let j = crate::surgery::jpeg(&image::DynamicImage::ImageRgb8(img.clone()), 85)?;
            d.add_image_new_page(n, &image::RgbaImage::new(1, 1), Some(&j), &r)?;
        }
        d.close_pages();
    }
    d.save()
}

// -------------------------------------------------------------------- searching folders

pub fn find_in_folder(dir: &Path, what: &str, emit: &mut dyn FnMut(Event)) -> Result<()> {
    if what.trim().is_empty() {
        return Err(anyhow!("Type what to look for."));
    }
    let (mut todo, mut files) = (vec![dir.to_path_buf()], vec![]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            // Links could lead round in circles.
            match e.file_type() {
                Ok(t) if t.is_dir() && !e.file_name().to_string_lossy().starts_with('.') => todo.push(p),
                Ok(t) if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) => files.push(p),
                _ => {}
            }
        }
        if files.len() > 20_000 { break; }
    }
    files.sort();
    let (mut hits, mut closed, mut blank) = (0, 0, 0);
    for (k, f) in files.iter().enumerate() {
        emit(Event::Progress(k as f64 / files.len() as f64, f.file_name().unwrap_or_default().to_string_lossy().into_owned()));
        let Ok(p) = std::fs::read(f).map_err(anyhow::Error::from).and_then(|b| Pdf::load(Arc::new(b), None)) else { closed += 1; continue };
        let mut any = false;
        for i in 0..p.page_count() {
            let c = p.chars(i).unwrap_or_default();
            any |= !c.is_empty();
            if let Some((a, n)) = find_in(&c, what).first() {
                let s: String = c[a.saturating_sub(40)..(a + n + 60).min(c.len())].iter().map(|c| if c.c.is_control() { ' ' } else { c.c }).collect();
                emit(Event::Hit(f.clone(), i, s.split_whitespace().collect::<Vec<_>>().join(" ")));
                hits += 1;
                if hits >= 2000 { emit(Event::Note("Stopped after 2,000 matches.".into())); return Ok(()); }
            }
            p.trim_pages(16);
        }
        blank += !any as usize;
    }
    let s = |n: usize, w: &str| if n == 1 { format!("1 {w}") } else { format!("{n} {w}s") };
    let mut t = format!("{} in {}.", if hits == 1 { "1 page matches".into() } else { format!("{hits} pages match") }, s(files.len(), "PDF"));
    if blank > 0 { t += &format!(" {} no text (scans need OCR first).", if blank == 1 { "1 has".into() } else { format!("{blank} have") }); }
    if closed > 0 { t += &format!(" {} could not be opened.", closed); }
    emit(Event::Note(t));
    Ok(())
}
