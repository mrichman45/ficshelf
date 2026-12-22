//! Headers and footers that another program put in a PDF: finding them and taking them off.
//!
//! Word, Acrobat and LibreOffice label theirs. For the rest, whatever stands in the same place near
//! the top or bottom edge on several pages counts, with page numbers read as "some number".
use super::*;
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Text(usize),
    Image(usize),
    Path(usize),
    Form(usize),
}
#[derive(Clone, Debug)]
struct Bit {
    page: usize,
    top: bool,
    marked: bool,
    area: Rect,
    /// Words, or None for a picture or line
    text: Option<String>,
    key: String,
    /// Distance from its edge of the page
    off: f64,
    parts: Vec<Part>,
    /// Runs on into the text of the page, line after line
    body: bool,
}
/// One header or footer entry, the same on all its pages apart from numbers
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Found {
    pub top: bool,
    /// Labeled as header or footer by the program that made it
    pub marked: bool,
    pub key: String,
    /// How it reads on one page
    pub text: Option<String>,
    pub pages: usize,
    /// Page range as typed, or nothing for all pages
    pub range: String,
    /// Its first page
    pub from: usize,
    /// and its last
    pub to: usize,
    /// l, c or r
    pub side: char,
    /// With <<1>> and {t} for the page numbers, and the number on its first page
    pub code: String,
    pub first: i64,
    /// Font, size, color, bold, italic
    pub style: Option<(String, f64, Rgb, bool, bool)>,
}

/// "C - 12" or "AAAAAAA - 3": an exhibit or section, and the page in it. Exhibit letters double up
/// after Z (AA, BB, ... then AAA), so long names happen in big packets. Returns where the number starts.
fn stamped(s: &str) -> Option<usize> {
    let t = s.trim_end();
    let d = t.len() - t.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (head, num) = t.split_at(d);
    let name = head.trim_end().strip_suffix(['-', '–', '—'])?.trim();
    ((1..=4).contains(&num.len()) && (1..=16).contains(&name.chars().count()) && name.chars().all(|c| c.is_alphanumeric() || c == '.')).then_some(d)
}
fn normal(s: &str) -> String {
    // Exhibits 1 and 2 are two different footers, so only the page counts as "some number".
    if let Some(d) = stamped(s) {
        return s[..d].chars().filter(|c| !c.is_whitespace()).map(|c| if matches!(c, '–' | '—') { '-' } else { c }).collect::<String>().to_lowercase() + "#";
    }
    let mut out = String::new();
    for c in s.chars().filter(|c| !c.is_whitespace()) {
        if !c.is_ascii_digit() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('#') {
            out.push('#');
        }
    }
    out
}
fn numbers(s: &str) -> Vec<(Range<usize>, i64)> {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let a = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i > a {
            if let Ok(n) = s[a..i].parse() {
                out.push((a..i, n));
            }
        } else {
            i += 1;
        }
    }
    out
}

impl Pdf {
    /// What stands in the margins of page `i`, or nothing if the page can't be taken apart safely.
    /// `strict`: only when Pagewright's own reading of the page lines up with PDFium's, as changing
    /// it needs. Without it, a page that doesn't line up is still read, for finding.
    fn margin_bits(&self, doc: &lopdf::Document, id: lopdf::ObjectId, i: usize, strict: bool, own: &HashMap<String, Option<HashSet<usize>>>) -> Result<(content::Page, Vec<Mat>, Vec<Bit>)> {
        let page = content::Page::read(doc, id)?;
        let (view, (w, h)) = (self.view_matrix(i)?, self.page_size(i));
        let p = self.page(i)?;
        let mut kinds: [Vec<(Rect, Mat)>; 4] = Default::default();
        // Size and color of each run of text, so that a footer is not joined to page text beside it
        let mut looks: Vec<(f64, [u32; 3])> = vec![];
        // Which object draws which letters: a footer is read from its own letters only, never from
        // page text that happens to lie inside its box.
        let (mut text_h, mut form_h): (Vec<H>, Vec<HashSet<usize>>) = (vec![], vec![]);
        fn inner(o: H, out: &mut HashSet<usize>, depth: u32) {
            if depth > 8 { return; }
            unsafe {
                for k in 0..FPDFFormObj_CountObjects(o).max(0) {
                    let x = FPDFFormObj_GetObject(o, k as std::ffi::c_ulong);
                    match FPDFPageObj_GetType(x) { 1 => { out.insert(x as usize); } 5 => inner(x, out, depth + 1), _ => {} }
                }
            }
        }
        unsafe {
            for k in 0..FPDFPage_CountObjects(p) {
                let o = FPDFPage_GetObject(p, k);
                let slot = match FPDFPageObj_GetType(o) { 1 => 0, 3 => 1, 2 => 2, 5 => 3, _ => continue };
                let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
                FPDFPageObj_GetBounds(o, &mut l, &mut b, &mut r, &mut t);
                let m = obj_matrix(o);
                if slot == 0 { text_h.push(o); }
                if slot == 3 { let mut set = HashSet::new(); inner(o, &mut set, 0); form_h.push(set); }
                if slot == 0 {
                    let (mut size, mut c) = (0f32, [0u32; 4]);
                    FPDFTextObj_GetFontSize(o, &mut size);
                    FPDFPageObj_GetFillColor(o, &mut c[0], &mut c[1], &mut c[2], &mut c[3]);
                    looks.push((size as f64 * (m.a * m.d - m.b * m.c).abs().sqrt(), [c[0], c[1], c[2]]));
                }
                kinds[slot].push((view.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64)), m));
            }
        }
        let [text, pics, paths, forms] = kinds;
        let aligned = page.shows.len() == text.len();
        if strict { content::check(aligned)?; }
        let at: Vec<Mat> = text.iter().map(|t| t.1).collect();
        let band = (h * 0.13).min(100.);
        let chars = self.chars_with_owner(i)?;
        let words = |r: &Rect, own: &HashSet<usize>| -> String {
            let mut out = String::new();
            let mut end: Option<Rect> = None;
            for (c, o) in chars.iter().filter(|(c, o)| !c.c.is_control() && c.c != ' ' && (o.is_null() || own.is_empty() || own.contains(&(*o as usize))) && r.grow(0.6).contains(pt((c.r.x0 + c.r.x1) / 2., (c.r.y0 + c.r.y1) / 2.))) {
                let _ = o;
                if end.is_some_and(|e| c.r.x0 - e.x1 > e.h() * 0.12 || c.r.x1 < e.x0 || c.r.y0 > e.y1 || c.r.y1 < e.y0) {
                    out.push(' ');
                }
                out.push(c.c);
                end = Some(c.r);
            }
            out
        };
        let mut bits: Vec<Bit> = vec![];
        let mut add = |part: Part, r: &Rect, mark: content::Mark, layer: Option<&str>| {
            let (marked, top) = match mark {
                // Pagewright's own, here: changed in its own way. One that came in with pages from
                // another file is a header or footer like any other.
                content::Mark::Ours if layer.is_some_and(|l| own.get(l).is_some_and(|p| p.as_ref().is_none_or(|p| p.contains(&i)))) => return,
                content::Mark::Ours => (true, r.y1 < h / 2.),
                content::Mark::Header => (true, true),
                content::Mark::Footer => (true, false),
                content::Mark::Other if r.y0 > -1. && r.y1 < band && r.x1 > 0. && r.x0 < w => (false, true),
                content::Mark::Other if r.y1 < h + 1. && r.y0 > h - band && r.x1 > 0. && r.x0 < w => (false, false),
                content::Mark::Other => return,
            };
            let wordy = matches!(part, Part::Text(_) | Part::Form(_));
            // Runs on one line belong together, when they look alike.
            let alike = |x: &Part, y: &Part| match (x, y) {
                (Part::Text(x), Part::Text(y)) => match (looks.get(*x), looks.get(*y)) {
                    (Some(p), Some(q)) => p.1 == q.1 && (p.0 - q.0).abs() <= p.0.max(q.0) * 0.15 + 0.1,
                    _ => true,
                },
                _ => false,
            };
            if let (Part::Text(_), Some(b)) = (part, bits.iter_mut().rev().find(|b| b.marked == marked && b.top == top && alike(&b.parts[0], &part) && (b.area.y0 + b.area.y1 - r.y0 - r.y1).abs() < b.area.h().max(r.h()) && r.x0 - b.area.x1 < 14. && b.area.x0 - r.x1 < 14.)) {
                b.area = b.area.union(r);
                b.parts.push(part);
                return;
            }
            bits.push(Bit { page: i, top, marked, area: *r, text: wordy.then(String::new), key: String::new(), off: 0., parts: vec![part], body: false });
        };
        for (n, (r, _)) in text.iter().enumerate() {
            let (m, l) = if aligned { let s = page.show_span(n); (page.mark(&s), page.layer_name(&s)) } else { (content::Mark::Other, None) };
            add(Part::Text(n), r, m, l);
        }
        if page.images.len() == pics.len() { for (n, (r, _)) in pics.iter().enumerate() { add(Part::Image(n), r, page.mark(&page.images[n]), page.layer_name(&page.images[n])); } }
        if page.paths.len() == paths.len() { for (n, (r, _)) in paths.iter().enumerate() { add(Part::Path(n), r, page.mark(&page.paths[n]), page.layer_name(&page.paths[n])); } }
        if page.forms.len() == forms.len() { for (n, (r, _)) in forms.iter().enumerate() { add(Part::Form(n), r, page.mark(&page.forms[n]), page.layer_name(&page.forms[n])); } }
        for b in &mut bits {
            // Follow the lines toward the middle of the page. A header ends in a gap before that.
            let (mut edge, mut tall) = (if b.top { b.area.y1 } else { b.area.y0 }, b.area.h().max(4.));
            loop {
                let next = text.iter().filter(|t| t.0.h() > 1.).filter(|t| if b.top { t.0.y1 > edge + 1. && t.0.y0 - edge < tall * 0.9 } else { t.0.y0 < edge - 1. && edge - t.0.y1 < tall * 0.9 });
                let Some(n) = (if b.top { next.min_by(|x, y| x.0.y1.total_cmp(&y.0.y1)) } else { next.max_by(|x, y| x.0.y0.total_cmp(&y.0.y0)) }) else { break };
                (edge, tall) = (if b.top { n.0.y1 } else { n.0.y0 }, n.0.h().max(4.));
                if if b.top { edge > band } else { edge < h - band } { b.body = true; break; }
            }
            b.off = if b.top { b.area.y1 } else { h - b.area.y0 };
            let own: HashSet<usize> = b.parts.iter().flat_map(|p| match p {
                Part::Text(n) => text_h.get(*n).map(|h| HashSet::from([*h as usize])).unwrap_or_default(),
                Part::Form(n) => form_h.get(*n).cloned().unwrap_or_default(),
                _ => HashSet::new(),
            }).collect();
            let t = b.text.take().map(|_| words(&b.area, &own)).filter(|t| !t.trim().is_empty());
            b.key = match &t {
                Some(t) => normal(t),
                // Invisible blanks go along with whatever else goes.
                None if matches!(b.parts[0], Part::Text(_)) => " ".into(),
                None => format!(" {:.0}x{:.0}", b.area.w() / 4., b.area.h() / 4.),
            };
            b.text = t;
        }
        bits.retain(|b| b.key != " " || b.marked);
        Ok((page, at, bits))
    }
    /// Only those that count as header or footer: labeled as such, or repeated in the same place.
    /// `lone`: "C - 1" counts even where an exhibit has only that one page.
    fn margin_scan(&self, doc: &lopdf::Document, pages: &[usize], lone: bool, strict: bool, step: &mut dyn FnMut(f64)) -> Vec<Bit> {
        let ids = doc.get_pages();
        let own = crate::tools::layer_pages(doc);
        let mut all: Vec<Bit> = vec![];
        for (k, i) in pages.iter().enumerate() {
            step(k as f64 / pages.len() as f64);
            if let Some(id) = ids.get(&(*i as u32 + 1)) {
                if let Ok((_, _, b)) = self.margin_bits(doc, *id, *i, strict, &own) { all.extend(b); }
            }
            self.trim_pages(16);
        }
        let mut where_: HashMap<(bool, &str), Vec<(usize, f64)>> = HashMap::new();
        for b in &all { where_.entry((b.top, &b.key)).or_default().push((b.page, b.off)); }
        // Amounts and headings from tables also turn up in the same place here and there. What counts
        // is a number that climbs from page to page, or the same thing on at least half of the pages.
        let half = (pages.len().div_ceil(2)).max(if pages.len() <= 4 { 2 } else { 3 });
        let mut climb: HashSet<(bool, &str, usize)> = HashSet::new();
        for ((top, key), v) in &where_ {
            if !key.contains('#') { continue; }
            let here: Vec<&Bit> = all.iter().filter(|b| b.top == *top && b.key == *key && b.text.is_some()).collect();
            let _ = v;
            for (n, b) in here.iter().enumerate() {
                let Some(c) = here[n + 1..].iter().find(|c| c.page > b.page && c.page <= b.page + 2 && (c.off - b.off).abs() < 5.) else { continue };
                let (x, y) = (numbers(b.text.as_ref().unwrap()), numbers(c.text.as_ref().unwrap()));
                if x.len() == y.len() && x.iter().zip(&y).any(|(x, y)| y.1 - x.1 == (c.page - b.page) as i64) {
                    climb.extend([(*top, *key, b.page), (*top, *key, c.page)]);
                }
            }
        }
        let keep: Vec<bool> = all.iter().map(|b| b.marked || climb.contains(&(b.top, b.key.as_str(), b.page)) || {
            let n = where_[&(b.top, b.key.as_str())].iter().filter(|o| (o.1 - b.off).abs() < 5.).map(|o| o.0).collect::<HashSet<_>>().len();
            (n >= half && !b.body) || (lone && b.text.as_ref().is_some_and(|t| stamped(t).is_some() && t.starts_with(|c: char| c.is_ascii_uppercase())))
        }).collect();
        all.into_iter().zip(keep).filter(|x| x.1).map(|x| x.0).collect()
    }
    /// Headers and footers from other programs.
    pub fn margins(&self) -> Result<Vec<Found>> {
        let doc = lopdf::Document::load_mem(&self.save()?)?;
        let total = self.page_count();
        let pages: Vec<usize> = (0..total).collect();
        let mut groups: Vec<Vec<Bit>> = vec![];
        for b in self.margin_scan(&doc, &pages, true, false, &mut |_| {}) {
            match groups.iter_mut().find(|g| g[0].top == b.top && g[0].key == b.key) { Some(g) => g.push(b), None => groups.push(vec![b]) }
        }
        groups.retain(|g| g[0].text.is_some());
        groups.sort_by(|a, b| (!a[0].top, a[0].text.is_none()).cmp(&(!b[0].top, b[0].text.is_none())).then(a[0].area.y0.total_cmp(&b[0].area.y0)).then(a[0].area.x0.total_cmp(&b[0].area.x0)));
        Ok(groups.into_iter().map(|g| {
            let b = g.last().unwrap();
            let w = self.page_size(b.page).0;
            let mid = (b.area.x0 + b.area.x1) / 2. / w;
            let side = if b.area.w() > w * 0.6 { if b.area.x0 < w * 0.15 { 'l' } else { 'c' } } else if mid < 0.38 { 'l' } else if mid > 0.62 { 'r' } else { 'c' };
            let mut code = b.text.clone().unwrap_or_default();
            let (from, to) = (g[0].page, b.page);
            let mut first = 1;
            // A number that climbs by one per page is the page number.
            let lists: Vec<(usize, Vec<(Range<usize>, i64)>)> = g.iter().filter_map(|b| Some((b.page, numbers(b.text.as_ref()?)))).collect();
            if let (Some((_, one)), Some((_, last))) = (lists.first(), lists.last()) {
                let climbs = |k: usize| lists.windows(2).any(|w| matches!((w[0].1.get(k), w[1].1.get(k)), (Some(x), Some(y)) if w[1].0 > w[0].0 && y.1 - x.1 == (w[1].0 - w[0].0) as i64));
                if let Some(n) = (0..last.len()).rev().find(|k| climbs(*k)).filter(|n| one.len() > *n) {
                    // The last one that climbs is the page within "Exhibit 3, page 7"; "7 of 7" has the total after it.
                    let n = (0..n).find(|k| climbs(*k)).unwrap_or(n);
                    first = one[n].1;
                    let end = first + (to - from) as i64;
                    for (k, (r, v)) in last.iter().enumerate().rev() {
                        if k == n { code.replace_range(r.clone(), "<<1>>"); } else if k > n && (*v == end || *v == total as i64 + first - 1) { code.replace_range(r.clone(), "{t}"); }
                    }
                }
            }
            let range = if (from, to) == (0, total - 1) { String::new() } else if from == to { (from + 1).to_string() } else { format!("{}-{}", from + 1, to + 1) };
            let style = self.items(b.page).ok().and_then(|v| v.into_iter().find_map(|x| match x.kind { ItemKind::Text { style: s, .. } if b.area.grow(1.).contains(pt((x.rect.x0 + x.rect.x1) / 2., (x.rect.y0 + x.rect.y1) / 2.)) => Some((crate::fonts::name(s.family).to_string(), s.size, s.color, s.bold, s.italic)), _ => None }));
            Found { top: b.top, marked: g.iter().any(|b| b.marked), key: b.key.clone(), text: b.text.clone(), pages: g.len(), range, from, to, side, code, first, style }
        }).collect())
    }
    /// Take them off. `want` says which, by top or bottom and key. Returns how many pages changed,
    /// and how many had to be left alone.
    /// `sure`: where the file labels its headers, trust that and leave other repeated text alone.
    /// `only`: just these pages. `check`: compare every page before and after.
    pub fn strip_margins(&mut self, sure: bool, only: Option<&[usize]>, check: bool, want: &dyn Fn(bool, &str) -> bool, step: &mut dyn FnMut(f64)) -> Result<(usize, usize)> {
        self.strip_margins_once(sure, only, check, want, step, true)
    }
    fn strip_margins_once(&mut self, sure: bool, only: Option<&[usize]>, check: bool, want: &dyn Fn(bool, &str) -> bool, step: &mut dyn FnMut(f64), tidy: bool) -> Result<(usize, usize)> {
        let data = self.save()?;
        self.swap(data)?;
        let mut doc = lopdf::Document::load_mem(&self.data)?;
        let all: Vec<usize> = only.map_or_else(|| (0..self.page_count()).collect(), |o| o.to_vec());
        let mut by: BTreeMap<usize, Vec<Bit>> = BTreeMap::new();
        let mut found = self.margin_scan(&doc, &all, true, false, &mut |f| step(f * 0.4));
        if sure {
            // A one-page "E - 1" goes too, but only in a packet whose other exhibits are stamped the same way.
            let mut count: HashMap<(bool, &str), usize> = HashMap::new();
            for b in &found { *count.entry((b.top, b.key.as_str())).or_default() += 1; }
            let packet: HashSet<bool> = count.iter().filter(|(k, n)| **n >= 2 && k.1.ends_with("-#")).map(|(k, _)| k.0).collect();
            let lone: HashSet<(bool, String)> = count.iter().filter(|(k, n)| **n == 1 && k.1.ends_with("-#") && !packet.contains(&k.0)).map(|(k, _)| (k.0, k.1.to_string())).collect();
            found.retain(|b| !lone.contains(&(b.top, b.key.clone())));
        }
        let own = crate::tools::layer_pages(&doc);
        let labeled = sure && found.iter().any(|b| b.marked && b.key != " ");
        for b in found {
            if labeled && !b.marked { continue; }
            if want(b.top, &b.key) { by.entry(b.page).or_default().push(b); }
        }
        by.retain(|_, v| v.iter().any(|b| b.key != " "));
        if by.is_empty() { return Ok((0, 0)); }
        let ids = doc.get_pages();
        let mut old = BTreeMap::new();
        let mut left = 0;
        let mut odd = vec![];
        for (i, bits) in &by {
            let id = ids[&(*i as u32 + 1)];
            // A page Pagewright can't take apart safely keeps what it has.
            let Ok((page, at, _)) = self.margin_bits(&doc, id, *i, true, &own) else { left += 1; odd.push(*i); continue };
            let mut ch = content::Changes::default();
            for p in bits.iter().flat_map(|b| &b.parts) {
                match p {
                    Part::Text(n) => { ch.blank.insert(*n); }
                    Part::Image(n) => ch.images.push((*n, content::Pic::Delete)),
                    Part::Path(n) => if !page.clips(*n) { ch.paths.push((*n, content::Line::Delete)) },
                    Part::Form(n) => ch.forms.push(*n),
                }
            }
            let was = doc.get_dictionary(id)?.get(b"Contents")?.clone();
            match page.rewrite(&mut doc, &at, &ch) { Ok(()) => { old.insert(*i, was); } Err(_) => { left += 1; odd.push(*i) } }
        }
        // Such pages are first written out again by PDFium in its own plain form, which looks the
        // same and which Pagewright reads exactly; then everything is looked at once more.
        if tidy && !odd.is_empty() {
            drop(doc);
            for i in &odd { self.tidy_page(*i)?; }
            return self.strip_margins_once(sure, only, check, want, step, false);
        }
        // Nothing else on a page may look different; if it does, that page goes back to how it was.
        let mut out = vec![];
        doc.save_to(&mut out)?;
        let new = Pdf::load(Arc::new(out), None)?;
        content::check(new.page_count() == self.page_count())?;
        let count = old.len();
        let mut bad = vec![];
        for (k, i) in old.keys().enumerate().filter(|_| check) {
            step(0.4 + 0.6 * k as f64 / count as f64);
            let (a, b) = (self.render(*i, 1., false, false)?, new.render(*i, 1., false, false)?);
            let moved = a.enumerate_pixels().filter(|(x, y, p)| {
                let q = b.get_pixel(*x, *y);
                (0..3).any(|c| p[c].abs_diff(q[c]) > 48) && !by[i].iter().any(|r| r.area.grow(4.).contains(pt(*x as f64, *y as f64)))
            }).count();
            if moved >= 12 { bad.push(*i); }
            self.trim_pages(16);
            new.trim_pages(16);
        }
        if tidy && !bad.is_empty() {
            drop(doc);
            drop(new);
            for i in &bad { self.tidy_page(*i)?; }
            return self.strip_margins_once(sure, only, check, want, step, false);
        }
        for i in &bad { doc.get_object_mut(ids[&(*i as u32 + 1)])?.as_dict_mut()?.set("Contents", old[i].clone()); }
        doc.prune_objects();
        let mut out = vec![];
        doc.save_to(&mut out)?;
        self.swap(out)?;
        Ok((count - bad.len(), left + bad.len()))
    }
}
