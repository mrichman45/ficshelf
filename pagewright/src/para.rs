//! Paragraph-level editing: groups lines into paragraphs and re-wraps them after a change,
//! keeping bold, italic and colours on the words that had them.
use super::*;
use crate::script::{breaks, cjk, rtl, shaped};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
struct Line {
    rect: Rect,
    /// where the pen starts, slightly left of the first letter's ink
    start: f64,
    base: f64,
    size: f64,
    /// letter and the page object whose look it shares
    chars: Vec<(char, usize)>,
    objs: Vec<usize>,
    head: Item,
    tail: Item,
}
#[derive(Clone, Debug)]
pub struct Para {
    pub rect: Rect,
    pub text: String,
    /// Look of most of the paragraph
    pub style: Style,
    chars: Vec<(char, usize)>,
    lines: Vec<Line>,
    /// index in `chars` where each line starts
    starts: Vec<usize>,
    justified: bool,
    looks: HashMap<usize, Style>,
}
pub struct Rewrite {
    pub para: Para,
    chars: Vec<(char, usize)>,
    from: usize,
    style: Option<Style>,
    align: Option<Align>,
    /// Line spacing, 1 being as it was
    spacing: f64,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}
impl Rewrite {
    pub fn lay_out(mut self, align: Option<Align>, spacing: f64) -> Self {
        (self.align, self.spacing) = (align, spacing);
        self
    }
}
impl Para {
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
    /// The whole paragraph as one movable, deletable thing.
    pub fn as_item(&self) -> Item {
        let mut it = self.lines[0].tail.clone();
        it.rect = self.rect;
        it.objs = self.lines.iter().flat_map(|l| l.objs.clone()).collect();
        it.kind = ItemKind::Text { text: self.text.clone(), style: self.style, font: String::new() };
        it
    }
    /// Stretches of text that share a look
    pub fn runs(&self) -> Vec<(String, Style)> {
        let mut v: Vec<(String, Style)> = vec![];
        for (c, o) in &self.chars {
            let s = self.looks[o];
            match v.last_mut() {
                Some(l) if l.1 == s => l.0.push(*c),
                _ => v.push((c.to_string(), s)),
            }
        }
        v
    }
    pub fn contains(&self, obj: usize) -> bool {
        self.lines.iter().any(|l| l.objs.contains(&obj))
    }
    /// Typed text: unchanged letters at both ends keep their look, new ones copy their neighbour.
    pub fn rewrite(&self, new: &str, style: &Style) -> Rewrite {
        let new: Vec<char> = new.replace('\r', "").replace('\t', " ").chars().collect();
        let old = &self.chars;
        let a = old.iter().zip(&new).take_while(|(o, n)| o.0 == **n).count();
        let b = old[a..].iter().rev().zip(new[a..].iter().rev()).take_while(|(o, n)| o.0 == **n).count();
        let like = if a > 0 { old[a - 1].1 } else { old[0].1 };
        let mut chars = old[..a].to_vec();
        chars.extend(new[a..new.len() - b].iter().map(|c| (*c, like)));
        chars.extend(&old[old.len() - b..]);
        Rewrite { para: self.clone(), chars, from: a, style: (*style != self.style).then_some(*style), align: None, spacing: 1. }
    }
    pub fn replace(&self, find: &str, with: &str, case: bool, whole: bool) -> Option<(Rewrite, usize)> {
        let low = |c: char| if case { c } else { c.to_lowercase().next().unwrap_or(c) };
        let need: Vec<char> = find.chars().map(low).collect();
        let (mut out, mut k, mut n, mut from) = (vec![], 0, 0, usize::MAX);
        while k < self.chars.len() {
            if !need.is_empty() && k + need.len() <= self.chars.len() && self.chars[k..k + need.len()].iter().map(|c| low(c.0)).eq(need.iter().copied()) && (!whole || !(k > 0 && self.chars[k - 1].0.is_alphanumeric() || self.chars.get(k + need.len()).is_some_and(|c| c.0.is_alphanumeric()))) {
                from = from.min(out.len());
                out.extend(with.chars().map(|c| (c, self.chars[k].1)));
                k += need.len();
                n += 1;
            } else {
                out.push(self.chars[k]);
                k += 1;
            }
        }
        (n > 0).then(|| (Rewrite { para: self.clone(), chars: out, from, style: None, align: None, spacing: 1. }, n))
    }
}

struct Face {
    slot: usize,
    map: HashMap<char, Vec<u8>>,
    widths: HashMap<char, f64>,
    /// text-space font size, and how wide one unit of it is on the page
    size: f64,
    hscale: f64,
    style: Style,
}
struct Sub {
    text: String,
    style: Style,
    at: Pt,
}

fn bullet(l: &[(char, usize)]) -> bool {
    let s: String = l.iter().take(6).map(|c| c.0).collect();
    let w = s.split(' ').next().unwrap_or("");
    s.starts_with(['•', '▪', '●', '○', '◦', '–', '‣', '·', '\u{f0b7}']) || s.starts_with("- ") || s.starts_with("* ") || (w.len() > 1 && w.ends_with(['.', ')']) && w.trim_end_matches(['.', ')']).chars().all(|c| c.is_ascii_digit()))
}

/// Is `l` the next line of paragraph `p`?
fn follows(p: &[Line], l: &Line) -> bool {
    let prev = p.last().unwrap();
    let lead = l.base - prev.base;
    let s = l.size;
    if (prev.size - s).abs() > 0.6 || lead < s * 0.8 || lead > s * 1.95 || bullet(&l.chars) {
        return false;
    }
    let left = if p.len() > 1 { p[1].rect.x0 } else { prev.rect.x0 };
    let near = (l.rect.x0 - left).abs() < s * 0.25;
    // A first line may be indented, or hang to the left of a bullet's text.
    let same_left = near || (p.len() == 1 && ((left > l.rect.x0 && left - l.rect.x0 < s * 4.) || (bullet(&prev.chars) && l.rect.x0 > left && l.rect.x0 - left < s * 4.)));
    let right = p.iter().map(|x| x.rect.x1).fold(l.rect.x1, f64::max);
    let word = l.chars.iter().position(|c| c.0 == ' ').unwrap_or(l.chars.len()) as f64 / l.chars.len().max(1) as f64 * l.rect.w();
    same_left && (p.len() < 2 || (lead - (p[1].base - p[0].base)).abs() < s * 0.15) && right - left > s * 16. && prev.rect.x1 + word + s * 0.1 > right - s * 0.5
}

impl Pdf {
    pub fn paras(&self, i: usize) -> Result<Vec<Para>> {
        let mut lines: Vec<Line> = vec![];
        let mut looks: HashMap<usize, Style> = HashMap::new();
        for it in self.items(i)? {
            let ItemKind::Text { text, style, .. } = &it.kind else { continue };
            if it.dir.0 < 0.99 {
                continue;
            }
            let like = it.objs[0];
            looks.insert(like, *style);
            let new = text.chars().filter(|c| !c.is_control()).map(|c| (c, like));
            if let Some(l) = lines.iter_mut().rev().take(6).find(|l| it.rect.x0 > l.tail.rect.x0 && joins(&l.tail, &it, false)) {
                let gap = it.rect.x0 - l.tail.rect.x1;
                if rtl(text) && l.chars.iter().any(|c| rtl(&c.0.to_string())) {
                    // Reads from the right, so what stands further right comes first.
                    let space = (gap > style.size * 0.14 && !text.ends_with(' ') && l.chars.first().is_some_and(|c| c.0 != ' ')).then_some((' ', like));
                    l.chars.splice(..0, new.chain(space));
                } else {
                if gap > style.size * 0.14 && l.chars.last().is_some_and(|c| c.0 != ' ') && !text.starts_with(' ') {
                    l.chars.push((' ', l.tail.objs[0]));
                }
                l.chars.extend(new);
                }
                l.rect = l.rect.union(&it.rect);
                l.objs.extend(&it.objs);
                l.tail = it;
            } else {
                lines.push(Line { rect: it.rect, start: it.baseline.x, base: it.baseline.y, size: style.size, chars: new.collect(), objs: it.objs.clone(), head: it.clone(), tail: it });
            }
        }
        lines.retain(|l| !l.chars.is_empty());
        // Edited text is drawn last, so pieces of a line can arrive in any order.
        while let Some((a, b)) = (0..lines.len()).flat_map(|a| (0..lines.len()).map(move |b| (a, b))).find(|(a, b)| a != b && lines[*b].rect.x0 > lines[*a].tail.rect.x0 && joins(&lines[*a].tail, &lines[*b].head, false)) {
            let l = lines.remove(b);
            let m = &mut lines[if b < a { a - 1 } else { a }];
            if l.head.rect.x0 - m.tail.rect.x1 > l.size * 0.14 && m.chars.last().is_some_and(|c| c.0 != ' ') && l.chars.first().is_some_and(|c| c.0 != ' ') {
                m.chars.push((' ', m.tail.objs[0]));
            }
            m.chars.extend(l.chars);
            m.rect = m.rect.union(&l.rect);
            m.objs.extend(l.objs);
            m.tail = l.tail;
        }
        let mut out: Vec<Vec<Line>> = vec![];
        for l in lines {
            if out.last().is_some_and(|p| follows(p, &l)) { out.last_mut().unwrap().push(l) } else { out.push(vec![l]) }
        }
        while let Some((a, b)) = (0..out.len()).flat_map(|a| (0..out.len()).map(move |b| (a, b))).find(|(a, b)| a != b && follows(&out[*a], &out[*b][0])) {
            let l = out.remove(b);
            out[if b < a { a - 1 } else { a }].extend(l);
        }
        Ok(out
            .into_iter()
            .map(|lines| {
                let (mut chars, mut starts) = (vec![], vec![]);
                for l in &lines {
                    if let Some(last) = chars.last().copied() as Option<(char, usize)> {
                        let tight = cjk(last.0) && l.chars.first().is_some_and(|c| cjk(c.0));
                        if last.0 != ' ' && last.0 != '-' && !tight {
                            chars.push((' ', last.1));
                        }
                    }
                    starts.push(chars.len());
                    for c in &l.chars {
                        if c.0 != ' ' || chars.last().is_some_and(|x| x.0 != ' ') {
                            chars.push(*c);
                        }
                    }
                }
                while chars.len() > 1 && chars.last().is_some_and(|c| c.0 == ' ') {
                    chars.pop();
                }
                let mut votes: HashMap<usize, usize> = HashMap::new();
                chars.iter().for_each(|c| *votes.entry(c.1).or_default() += 1);
                // Runs that look alike vote together.
                let main = votes.keys().max_by_key(|k| (votes.iter().filter(|v| looks[v.0] == looks[*k]).map(|v| v.1).sum::<usize>(), std::cmp::Reverse(**k))).unwrap();
                let rect = lines.iter().skip(1).fold(lines[0].rect, |a, l| a.union(&l.rect));
                let full = &lines[..lines.len() - 1];
                let justified = lines.len() > 2 && full.iter().all(|l| (l.rect.x1 - rect.x1).abs() < 1.5);
                Para { rect, text: chars.iter().map(|c| c.0).collect(), style: looks[main], looks: chars.iter().map(|c: &(char, usize)| (c.1, looks[&c.1])).collect(), chars, lines, starts, justified }
            })
            .collect())
    }

    fn face(&self, doc: &lopdf::Document, i: usize, page: &content::Page, runs: &Runs, like: usize, need: &str) -> Result<Face> {
        let slot = runs.slots(&[like])?[0];
        let view = self.view_matrix(i)?;
        unsafe {
            let o = FPDFPage_GetObject(self.page(i)?, like as c_int);
            let f = FPDFTextObj_GetFont(o);
            let mut size = 0f32;
            FPDFTextObj_GetFontSize(o, &mut size);
            let m = runs.at[slot].then(&view);
            let map = self.letters(doc, i, page, runs, slot, need);
            let mut widths: HashMap<char, f64> = need.chars().map(|c| (c, font_width(f, &c.to_string()))).collect();
            if !map.contains_key(&' ') {
                widths.insert(' ', 0.3);
            }
            Ok(Face { slot, map, widths, size: size as f64, hscale: m.a.hypot(m.b), style: obj_style(o, &m).0 })
        }
    }

    /// Returns true if some letters had to use a substitute font.
    pub fn rewrite(&mut self, i: usize, edits: &[Rewrite]) -> Result<bool> {
        let view = self.view_matrix(i)?;
        let inv = view.inv();
        let mut subs: Vec<Sub> = vec![];
        let mut grown = 0.;
        self.surgery(i, &[], |pdf, doc, page, runs| {
            let mut ch = content::Changes::default();
            for e in edits {
                let p = &e.para;
                let scale = e.style.map(|s| s.size / p.style.size).unwrap_or(1.);
                let color = e.style.filter(|s| s.color != p.style.color).map(|s| s.color);
                let swap_face = e.style.is_some_and(|s| (s.family, s.bold, s.italic) != (p.style.family, p.style.bold, p.style.italic));
                // Lines above the first change stay exactly as they are.
                let laid = e.align.is_some() || (e.spacing - 1.).abs() > 0.01;
                let k = if e.style.is_some() || laid { 0 } else { p.starts.iter().rposition(|s| *s <= e.from).unwrap_or(0) };
                let blank: Vec<usize> = p.lines[k..].iter().flat_map(|l| l.objs.clone()).collect();
                ch.blank.extend(runs.slots(&blank)?);
                let chars = &e.chars[p.starts[k].min(e.chars.len())..];
                if chars.iter().any(|c| shaped(c.0)) {
                    // Joined and right-to-left writing is laid out line by line in one look.
                    let mut s = e.style.unwrap_or(p.style);
                    if e.style.is_none() { s.size = p.style.size; }
                    let text: String = chars.iter().map(|c| c.0).collect();
                    check_chars(&text)?;
                    let left = p.lines.iter().map(|l| l.rect.x0).fold(f64::MAX, f64::min);
                    let room = if p.lines.len() > 1 { p.rect.w() + 1. } else { f64::MAX };
                    let lead = if p.lines.len() > 1 { (p.lines[p.lines.len() - 1].base - p.lines[0].base) / (p.lines.len() - 1) as f64 } else { s.size / scale * 1.4 } * scale * e.spacing;
                    let rows = pdf.wrap_text(&text, &s, room);
                    let (mut x0, mut x1) = (p.rect.x0, p.rect.x1);
                    for (n, r) in rows.iter().enumerate().filter(|r| !r.1.trim().is_empty()) {
                        let w = pdf.text_width(r, &s);
                        let x = match e.align {
                            Some(Align::Center) => (left + p.rect.x1 - w) / 2.,
                            Some(Align::Right) => p.rect.x1 - w,
                            Some(Align::Left) => left,
                            _ if rtl(&text) => p.rect.x1 - w,
                            _ => left,
                        };
                        (x0, x1) = (x0.min(x), x1.max(x + w));
                        subs.push(Sub { text: r.clone(), style: s, at: pt(x, p.lines[k].base + lead * n as f64) });
                    }
                    grown = p.lines[k].base + lead * rows.len().saturating_sub(1) as f64 - p.lines[p.lines.len() - 1].base;
                    ch.touched.push(Rect::new(x0 - 3., p.lines[k].rect.y0.min(p.lines[k].base - s.size * 1.3), x1 + s.size, (p.lines[k].base + lead * rows.len() as f64).max(p.rect.y1) + 2.));
                    continue;
                }
                let mut faces: HashMap<usize, Face> = HashMap::new();
                for like in chars.iter().map(|c| c.1).collect::<BTreeSet<_>>() {
                    let need: String = chars.iter().filter(|c| c.1 == like).map(|c| c.0).chain([' ']).filter(|c| *c != '\n').collect();
                    faces.insert(like, pdf.face(doc, i, page, runs, like, &need)?);
                }
                // --- words, each drawn in the page's font or a stand-in
                struct Word {
                    c: Vec<(char, usize)>,
                    w: f64,
                    sub: bool,
                    brk: bool,
                    /// No space after it
                    tight: bool,
                }
                let look = |f: &Face| {
                    let mut s = f.style;
                    s.size *= scale;
                    if let Some(n) = e.style {
                        if color.is_some() { s.color = n.color }
                        if swap_face { (s.family, s.bold, s.italic) = (n.family, n.bold, n.italic) }
                    }
                    s
                };
                let em = |f: &Face| f.size * f.hscale * scale;
                let mut words = vec![];
                for (n, para) in chars.split(|c| c.0 == '\n').enumerate() {
                    let mut parts: Vec<(&[(char, usize)], bool)> = vec![];
                    for w in para.split(|c| c.0 == ' ') {
                        let mut a = 0;
                        for k in 1..w.len() {
                            if breaks(w[k - 1].0, w[k].0) {
                                parts.push((&w[a..k], true));
                                a = k;
                            }
                        }
                        parts.push((&w[a..], false));
                    }
                    for (m, (w, tight)) in parts.into_iter().enumerate() {
                        let sub = w.iter().any(|c| swap_face || !faces[&c.1].map.contains_key(&c.0));
                        if sub {
                            check_chars(&w.iter().map(|c| c.0).collect::<String>())?;
                        }
                        let width = w.iter().map(|c| if sub { pdf.text_width(&c.0.to_string(), &look(&faces[&c.1])) } else { faces[&c.1].widths[&c.0] * em(&faces[&c.1]) }).sum();
                        words.push(Word { c: w.to_vec(), w: width, sub, brk: n > 0 && m == 0, tight });
                    }
                }
                let space = |like: usize| { let f = &faces[&like]; f.widths[&' '] * em(f) };
                let gap_of = |w: &Word| if w.tight { 0. } else { space(w.c.last().map(|c| c.1).unwrap_or(chars.first().map(|c| c.1).unwrap_or(p.chars[0].1))) };
                // --- wrap
                let left = p.lines.get(1).map(|l| l.rect.x0).unwrap_or(p.lines[0].rect.x0);
                let x_of = |n: usize| if n == 0 { p.lines[0].start } else { p.lines.get(1).map(|l| l.start).unwrap_or(left) };
                let wraps = p.lines.len() > 1;
                let lead = if wraps { (p.lines[p.lines.len() - 1].base - p.lines[0].base) / (p.lines.len() - 1) as f64 } else { p.lines[0].size * 1.2 } * scale * e.spacing;
                // Lines after a bullet or number start under its text, not under the bullet.
                let hang = |w: &Word| if chars.iter().any(|c| c.0 == '\n') && bullet(&w.c.iter().copied().chain([(' ', 0)]).collect::<Vec<_>>()) { w.w + gap_of(w) } else { 0. };
                let (mut inset, mut hangs) = (0., vec![0.]);
                let mut rows: Vec<(Vec<Word>, bool)> = vec![(vec![], false)];
                let mut x = 0.;
                for w in words {
                    let row = k + rows.len() - 1;
                    let room = p.rect.x1 - x_of(row) - hangs[rows.len() - 1] + 0.75;
                    if w.brk || (rows.len() == 1 && rows[0].0.is_empty()) { inset = hang(&w); }
                    let cur = rows.last_mut().unwrap();
                    let add = if cur.0.is_empty() { w.w } else { gap_of(cur.0.last().unwrap()) + w.w };
                    if w.brk || (wraps && !cur.0.is_empty() && x + add > room) {
                        cur.1 = w.brk;
                        x = w.w;
                        hangs.push(if w.brk { 0. } else { inset });
                        rows.push((vec![w], false));
                    } else {
                        x += add;
                        cur.0.push(w);
                    }
                }
                // --- place
                let count = rows.len();
                let mut far = p.rect.x1;
                for (n, (row, forced)) in rows.iter().enumerate() {
                    let base = p.lines[k].base + lead * n as f64;
                    let mut x = x_of(k + n) + hangs[n];
                    let natural: f64 = row.iter().map(|w| w.w).sum::<f64>() + row.iter().take(row.len().saturating_sub(1)).map(gap_of).sum::<f64>();
                    let edge = p.lines.iter().map(|l| l.start).fold(f64::MAX, f64::min);
                    match e.align {
                        Some(Align::Center) => x = (edge + p.rect.x1 - natural) / 2.,
                        Some(Align::Right) => x = p.rect.x1 - natural,
                        _ => {}
                    }
                    let justified = e.align.map(|a| a == Align::Justify).unwrap_or(p.justified);
                    let extra = if justified && n + 1 < count && !forced && row.len() > 1 { ((p.rect.x1 - x - natural) / (row.len() - 1) as f64).max(0.) } else { 0. };
                    // consecutive letters that share a look become one piece of text
                    let mut seg: Option<(usize, f64, Vec<u8>)> = None;
                    let flush = |seg: &mut Option<(usize, f64, Vec<u8>)>, ch: &mut content::Changes| {
                        if let Some((like, x, body)) = seg.take() {
                            let f = &faces[&like];
                            let (m, o) = (&runs.at[f.slot], inv.apply(pt(x, base)));
                            ch.draw.push(content::Draw { like: f.slot, at: Mat::new(m.a * scale, m.b * scale, m.c * scale, m.d * scale, o.x, o.y), body: Some(body), color, plain: true });
                        }
                    };
                    let mut joined: Option<(f64, Style)> = None;
                    for (j, w) in row.iter().enumerate() {
                        if w.sub {
                            flush(&mut seg, &mut ch);
                            let mut a = 0;
                            while a < w.c.len() {
                                let b = a + w.c[a..].iter().take_while(|c| c.1 == w.c[a].1).count();
                                let (text, style) = (w.c[a..b].iter().map(|c| c.0).collect::<String>(), look(&faces[&w.c[a].1]));
                                let width = pdf.text_width(&text, &style);
                                match subs.last_mut() {
                                    Some(l) if a == 0 && joined == Some((x, style)) => l.text += &text,
                                    _ => subs.push(Sub { text, style, at: pt(x, base) }),
                                }
                                joined = Some((x + width, style));
                                x += width;
                                a = b;
                            }
                        } else {
                            for (c, like) in &w.c {
                                let f = &faces[like];
                                if seg.as_ref().is_none_or(|s| s.0 != *like) {
                                    flush(&mut seg, &mut ch);
                                    seg = Some((*like, x, vec![]));
                                }
                                seg.as_mut().unwrap().2.extend(content::spell(&c.to_string(), &f.map).unwrap_or_default());
                                x += f.widths[c] * em(f);
                            }
                        }
                        if j + 1 < row.len() {
                            let g = gap_of(w) + extra;
                            if let Some((like, _, body)) = &mut seg {
                                let f = &faces[like];
                                let drawn = f.map.get(&' ').filter(|_| !w.tight).map(|c| { body.extend(content::spell(" ", &HashMap::from([(' ', c.clone())])).unwrap()); f.widths[&' '] * em(f) }).unwrap_or(0.);
                                body.extend(format!(" {:.2} ", -(g - drawn) / em(f) * 1000.).bytes());
                            }
                            x += g;
                        }
                    }
                    flush(&mut seg, &mut ch);
                    far = far.max(x);
                }
                grown = p.lines[k].base + lead * (count - 1) as f64 - p.lines[p.lines.len() - 1].base;
                let s = p.style.size * scale.max(1.) * 1.3;
                let bottom = (p.lines[k].base + lead * count as f64).max(p.rect.y1);
                ch.touched.push(Rect::new(p.rect.x0 - 3., p.lines[k].rect.y0.min(p.lines[k].base - s), far + s, bottom + 2.));
            }
            Ok(ch)
        })?;
        self.grown = grown;
        if subs.is_empty() {
            return Ok(false);
        }
        self.layered(&[i], false, |_, l, k, _, inv| {
            for s in &subs {
                l.insert(k, l.new_text(&s.text, &s.style, &Mat::new(s.style.size, 0., 0., -s.style.size, s.at.x, s.at.y).then(inv))?)?;
            }
            Ok(())
        })?;
        self.grown = grown;
        Ok(edits.iter().all(|e| e.style.is_none_or(|s| (s.family, s.bold, s.italic) == (e.para.style.family, e.para.style.bold, e.para.style.italic))))
    }

    pub fn spots(&self, i: usize) -> Result<Vec<Rect>> {
        Ok(self.items(i)?.iter().map(|x| x.rect).collect())
    }
    /// Move what is below `old` (a paragraph's former box) down by `d`. False if there is no room,
    /// or if drawings there would end up in the wrong place.
    /// `was` is `spots` from before the edit, so that the paragraph's own new lines stay put.
    pub fn make_room(&mut self, i: usize, old: &Rect, d: f64, was: &[Rect]) -> Result<bool> {
        let (_, h) = self.page_size(i);
        let below = |r: &Rect| r.y0 > old.y1 - old.h().min(12.) * 0.3 && r.x0 < old.x1 && r.x1 > old.x0;
        let foot = |r: &Rect| r.y0 > h - 62.;
        let items = self.items(i)?;
        let moving: Vec<&Item> = items.iter().filter(|x| below(&x.rect) && !foot(&x.rect) && was.iter().any(|w| (w.x0 - x.rect.x0).abs() + (w.y0 - x.rect.y0).abs() + (w.x1 - x.rect.x1).abs() < 0.5)).collect();
        let floor = items.iter().filter(|x| foot(&x.rect)).map(|x| x.rect.y0 - 4.).fold(h - 30., f64::min);
        if moving.is_empty() {
            return Ok(old.y1 + d < floor);
        }
        // Only if it would touch; a big gap can absorb the change.
        let next = moving.iter().map(|x| x.rect.y0).fold(f64::MAX, f64::min);
        if next - old.y1 > d + 6. {
            return Ok(true);
        }
        let end = moving.iter().map(|x| x.rect.y1).fold(0., f64::max);
        let drawn = self.other_shapes(i)?;
        if end + d > floor || drawn.iter().any(|r| below(r) && !foot(r) && r.y0 < end + 2.) {
            return Ok(false);
        }
        let view = self.view_matrix(i)?;
        let t = view.then(&Mat::new(1., 0., 0., 1., 0., d)).then(&view.inv());
        let words: Vec<usize> = moving.iter().filter(|x| x.kind != ItemKind::Image).flat_map(|x| x.objs.clone()).collect();
        let pics: Vec<usize> = moving.iter().filter(|x| x.kind == ItemKind::Image).map(|x| x.objs[0]).collect();
        let touched = Rect::new(-1e5, old.y0.min(next) - 2., 1e5, end + d + 4.);
        self.surgery(i, &[touched], |pdf, _, _, runs| {
            let n = if words.is_empty() { vec![] } else { runs.slots(&words)? };
            let mut ch = content::Changes { draw: n.iter().map(|k| content::Draw { like: *k, at: runs.at[*k].then(&t), body: None, color: None, plain: false }).collect(), blank: n.into_iter().collect(), ..Default::default() };
            for o in &pics {
                let c = obj_matrix(unsafe { FPDFPage_GetObject(pdf.page(i)?, *o as c_int) });
                ch.images.push((runs.pic(*o)?, content::Pic::Move(c.then(&t).then(&c.inv()))));
            }
            Ok(ch)
        })?;
        for a in self.annots(i)?.into_iter().filter(|a| below(&a.rect) && !foot(&a.rect) && a.reply_to.is_none()) {
            self.place_annot(i, a.index, &a.rect.shift(0., d))?;
        }
        Ok(true)
    }
    /// Returns (replacements made, whether a substitute font was needed).
    pub fn replace_all(&mut self, pages: std::ops::Range<usize>, find: &str, with: &str, case: bool, whole: bool) -> Result<(usize, bool)> {
        let (mut total, mut sub) = (0, false);
        for i in pages {
            let mut edits = vec![];
            for p in self.paras(i)? {
                if let Some((r, n)) = p.replace(find, with, case, whole) {
                    edits.push(r);
                    total += n;
                }
            }
            if !edits.is_empty() {
                sub |= self.rewrite(i, &edits)?;
            }
            self.trim_pages(16);
        }
        Ok((total, sub))
    }
}
