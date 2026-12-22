//! Surgical edits to a page's drawing instructions.
//!
//! PDFium can regenerate a page after a change, but doing so confuses fonts that share a name and
//! drops Type 3 text. So existing text and pictures are changed here instead, by rewriting only the
//! instructions that draw them and leaving every other byte of the page alone.
use crate::geom::*;
use anyhow::{anyhow, bail, Result};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Clone, Debug, Default)]
struct State {
    font: Vec<u8>,
    size: f64,
    tc: f64,
    tw: f64,
    tr: i64,
    fill: Vec<u8>,
    stroke: Vec<u8>,
    gs: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct Show {
    /// operands and operator
    span: Range<usize>,
    /// strings and spacing as one TJ array body
    body: Vec<u8>,
    codes: Vec<u8>,
    prefix: Vec<u8>,
    /// continues from where the previous text ended, with no repositioning in between
    flows: bool,
    st: State,
}
/// Who labeled a stretch of the page as what
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mark {
    Header,
    Footer,
    /// Put there by Pagewright, which changes it in its own way
    Ours,
    Other,
}
fn mark_of(p: &[u8]) -> Mark {
    let has = |w: &[u8]| p.windows(w.len()).any(|x| x == w);
    if has(b"/PWLayer") { Mark::Ours } else if has(b"/Watermark") || has(b"/Background") { Mark::Other } else if has(b"/Header") { Mark::Header } else if has(b"/Footer") { Mark::Footer } else if has(b"/Pagination") && has(b"/Top") { Mark::Header } else if has(b"/Pagination") && has(b"/Bottom") { Mark::Footer } else { Mark::Other }
}
pub struct Page {
    /// Uses of drawings kept elsewhere in the file
    pub forms: Vec<Range<usize>>,
    marks: Vec<(Range<usize>, Mark)>,
    /// Pagewright's layer name for each of its own marked stretches
    names: Vec<(Range<usize>, String)>,
    pub src: Vec<u8>,
    pub shows: Vec<Show>,
    pub images: Vec<Range<usize>>,
    /// Painted lines and shapes
    pub paths: Vec<Range<usize>>,
    depth: i32,
    min_depth: i32,
    pub id: ObjectId,
    fonts: Dictionary,
}

fn ws(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delim(c: u8) -> bool {
    b"()<>[]{}/%".contains(&c)
}

/// End of the token or composite object starting at `i`.
fn object_end(s: &[u8], mut i: usize) -> Option<usize> {
    let start = i;
    match *s.get(i)? {
        b'(' => {
            let mut d = 0;
            while i < s.len() {
                match s[i] {
                    b'\\' => i += 1,
                    b'(' => d += 1,
                    b')' => {
                        d -= 1;
                        if d == 0 {
                            return Some(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            None
        }
        b'<' if s.get(i + 1) != Some(&b'<') => s[i..].iter().position(|c| *c == b'>').map(|p| i + p + 1),
        b'[' | b'<' => {
            let (w, close): (usize, &[u8]) = if s[i] == b'[' { (1, b"]") } else { (2, b">>") };
            i += w;
            loop {
                i = skip(s, i);
                if s.get(i..)?.starts_with(close) {
                    return Some(i + w);
                }
                i = object_end(s, i)?;
            }
        }
        b'/' => {
            i += 1;
            while i < s.len() && !ws(s[i]) && !delim(s[i]) {
                i += 1;
            }
            Some(i)
        }
        _ => {
            while i < s.len() && !ws(s[i]) && !delim(s[i]) {
                i += 1;
            }
            Some(i.max(start + 1))
        }
    }
}
fn skip(s: &[u8], mut i: usize) -> usize {
    while i < s.len() {
        if s[i] == b'%' {
            while i < s.len() && s[i] != b'\n' && s[i] != b'\r' {
                i += 1;
            }
        } else if ws(s[i]) {
            i += 1;
        } else {
            break;
        }
    }
    i
}
fn string_bytes(t: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    if t[0] == b'<' {
        let mut h: Vec<u8> = t.iter().filter_map(|c| (*c as char).to_digit(16).map(|d| d as u8)).collect();
        if h.len() % 2 == 1 {
            h.push(0);
        }
        return h.chunks(2).map(|c| c[0] * 16 + c[1]).collect();
    }
    let t = &t[1..t.len() - 1];
    let mut i = 0;
    while i < t.len() {
        if t[i] != b'\\' {
            out.push(t[i]);
            i += 1;
            continue;
        }
        i += 1;
        match t.get(i) {
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'\r') => {
                if t.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            Some(b'\n') | None => {}
            Some(b'0'..=b'7') => {
                let (mut v, mut n) = (0u32, 0);
                while n < 3 && t.get(i).is_some_and(|c| (b'0'..=b'7').contains(c)) {
                    v = v * 8 + (t[i] - b'0') as u32;
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
                continue;
            }
            Some(c) => out.push(*c),
        }
        i += 1;
    }
    out
}

impl Page {
    pub fn read(doc: &Document, id: ObjectId) -> Result<Page> {
        let mut src = vec![];
        for s in doc.get_page_contents(id) {
            let st = doc.get_object(s)?.as_stream()?;
            let c = if st.dict.has(b"Filter") { st.decompressed_content().map_err(|_| anyhow!("This page is stored in a way that can’t be edited."))? } else { st.content.clone() };
            src.extend(c);
            src.push(b'\n');
        }
        let (mut fonts, mut xobj, mut props) = (Dictionary::new(), Dictionary::new(), Dictionary::new());
        let mut cur = Some(id);
        for _ in 0..32 {
            let Some(c) = cur else { break };
            let d = doc.get_dictionary(c)?;
            if let Ok(r) = d.get(b"Resources").and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()) {
                let sub = |k: &[u8]| r.get(k).and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()).cloned().unwrap_or_default();
                (fonts, xobj, props) = (sub(b"Font"), sub(b"XObject"), sub(b"Properties"));
                break;
            }
            cur = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
        }
        let is_image = |n: &[u8]| xobj.get(n).and_then(|o| doc.dereference(o)).and_then(|o| o.1.as_stream()).is_ok_and(|s| s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Image"));
        let label = |n: &[u8]| {
            let d = props.get(n).and_then(|o| doc.dereference(o)).and_then(|o| o.1.as_dict()).cloned().unwrap_or_default();
            // Layers have properties too; only artifacts say what kind they are.
            let flat: Vec<u8> = d.iter().filter(|(k, _)| matches!(k.as_slice(), b"Type" | b"Subtype" | b"Attached")).flat_map(|(_, v)| match v {
                Object::Name(n) => vec![n.clone()],
                Object::Array(a) => a.iter().filter_map(|x| x.as_name().ok().map(|n| n.to_vec())).collect(),
                _ => vec![],
            }).flat_map(|n| [b"/".to_vec(), n].concat()).collect();
            mark_of(&flat)
        };
        let mut p = Page { forms: vec![], marks: vec![], names: vec![], src, shows: vec![], images: vec![], paths: vec![], depth: 0, min_depth: 0, id, fonts };
        p.scan(&is_image, &label)?;
        Ok(p)
    }

    pub fn mark(&self, r: &Range<usize>) -> Mark {
        self.marks.iter().find(|m| m.0.start <= r.start && m.0.end >= r.end).map_or(Mark::Other, |m| m.1)
    }
    /// The Pagewright layer this stretch belongs to, if it is one of Pagewright's
    pub fn layer_name(&self, r: &Range<usize>) -> Option<&str> {
        self.names.iter().find(|m| m.0.start <= r.start && m.0.end >= r.end).map(|m| m.1.as_str())
    }
    pub fn show_span(&self, n: usize) -> Range<usize> {
        self.shows[n].span.clone()
    }
    /// Does this shape also cut out what is drawn after it?
    pub fn clips(&self, n: usize) -> bool {
        self.src[self.paths[n].clone()].split(|c| ws(*c)).any(|w| w == b"W" || w == b"W*")
    }

    fn scan(&mut self, is_image: &dyn Fn(&[u8]) -> bool, label: &dyn Fn(&[u8]) -> Mark) -> Result<()> {
        let mut open: Vec<(usize, Mark, Option<String>)> = vec![];
        let s = std::mem::take(&mut self.src);
        let mut args: Vec<Range<usize>> = vec![];
        let (mut st, mut stack) = (State::default(), vec![]);
        let mut flows = false;
        let mut path: Option<usize> = None;
        let mut i = 0;
        loop {
            i = skip(&s, i);
            if i >= s.len() {
                break;
            }
            let e = object_end(&s, i).ok_or_else(|| anyhow!("This page’s instructions are damaged, so it can’t be edited."))?;
            let t = &s[i..e];
            let c = t[0];
            let operand = b"/(<[+-.".contains(&c) || c.is_ascii_digit() || matches!(t, b"true" | b"false" | b"null");
            if operand || b")]>{}".contains(&c) {
                args.push(i..e);
                i = e;
                continue;
            }
            let span = args.first().map(|a| a.start).unwrap_or(i)..e;
            let num = |k: usize| args.get(k).and_then(|r| std::str::from_utf8(&s[r.clone()]).ok()).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.);
            let all = s[span.clone()].to_vec();
            match t {
                b"m" | b"re" if path.is_none() => path = Some(span.start),
                b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" => self.paths.extend(path.take().map(|a| a..e)),
                b"n" => path = None,
                b"q" => {
                    stack.push(st.clone());
                    self.depth += 1;
                }
                b"Q" => {
                    if let Some(x) = stack.pop() {
                        st = x;
                    }
                    self.depth -= 1;
                    self.min_depth = self.min_depth.min(self.depth);
                }
                b"BT" | b"Tm" | b"Td" | b"T*" | b"ET" => flows = false,
                b"TD" => flows = false,
                b"Tf" => {
                    st.font = args.first().map(|r| s[r.clone()].to_vec()).unwrap_or_default();
                    st.size = num(1);
                }
                b"Tc" => st.tc = num(0),
                b"Tw" => st.tw = num(0),
                b"Tr" => st.tr = num(0) as i64,
                b"g" | b"rg" | b"k" | b"cs" => st.fill = all,
                b"sc" | b"scn" => {
                    // keep the colour space that this colour belongs to
                    let keep = st.fill.windows(2).position(|w| w == b"cs").map(|p| st.fill[..p + 2].to_vec()).unwrap_or_default();
                    st.fill = [keep, b" ".to_vec(), all].concat();
                }
                b"G" | b"RG" | b"K" | b"CS" => st.stroke = all,
                b"SC" | b"SCN" => {
                    let keep = st.stroke.windows(2).position(|w| w == b"CS").map(|p| st.stroke[..p + 2].to_vec()).unwrap_or_default();
                    st.stroke = [keep, b" ".to_vec(), all].concat();
                }
                b"gs" => {
                    st.gs.extend(all);
                    st.gs.push(b' ');
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    let last = args.last().cloned().unwrap_or(i..i);
                    let mut prefix = vec![];
                    if t == b"'" || t == b"\"" {
                        flows = false;
                        if t == b"\"" {
                            (st.tw, st.tc) = (num(0), num(1));
                            prefix = format!("{} Tw {} Tc ", st.tw, st.tc).into_bytes();
                        }
                        prefix.extend(b"T* ");
                    }
                    let (mut codes, body) = (vec![], if t == b"TJ" { s[last.start + 1..last.end.max(last.start + 2) - 1].to_vec() } else { s[last.clone()].to_vec() });
                    let mut k = skip(&body, 0);
                    while k < body.len() {
                        let Some(e) = object_end(&body, k) else { break };
                        if body[k] == b'(' || body[k] == b'<' {
                            codes.extend(string_bytes(&body[k..e]));
                        }
                        k = skip(&body, e);
                    }
                    if !codes.is_empty() {
                        self.shows.push(Show { span, body, codes, prefix, flows, st: st.clone() });
                        flows = true;
                    }
                }
                b"Do" => {
                    if args.last().is_some_and(|r| is_image(&s[r.start + 1..r.end])) {
                        self.images.push(span);
                    } else {
                        self.forms.push(span);
                    }
                }
                b"BMC" => open.push((e, Mark::Other, None)),
                b"BDC" => {
                    let tag = args.first().map(|r| &s[r.clone()]).unwrap_or_default();
                    let p = args.last().map(|r| &s[r.clone()]).unwrap_or_default();
                    let m = if tag != b"/Artifact" { Mark::Other } else if p.starts_with(b"/") { label(&p[1..]) } else { mark_of(p) };
                    let name = (m == Mark::Ours).then(|| p.windows(9).position(|w| w == b"/PWLayer ").map(|k| {
                        let r = &p[k + 9..];
                        let r = r.strip_prefix(b"/").unwrap_or(r);
                        String::from_utf8_lossy(&r[..r.iter().position(|c| !(c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')).unwrap_or(r.len())]).into_owned()
                    })).flatten();
                    open.push((e, m, name));
                }
                b"EMC" => {
                    if let Some((a, m, name)) = open.pop().filter(|o| o.1 != Mark::Other) {
                        if let Some(n) = name { self.names.push((a..i, n)); }
                        self.marks.push((a..i, m));
                    }
                }
                b"BI" => {
                    // Binary data runs to an EI standing on its own and followed by something sane.
                    let id = s[e..].windows(3).position(|w| w[0..2] == *b"ID" && ws(w[2])).map(|p| e + p + 3).ok_or_else(|| anyhow!("Unreadable picture on this page."))?;
                    let mut k = id;
                    let end = loop {
                        let p = s[k..].windows(3).position(|w| ws(w[0]) && w[1..] == *b"EI").ok_or_else(|| anyhow!("Unreadable picture on this page."))?;
                        let at = k + p + 3;
                        let tail = &s[at..(at + 12).min(s.len())];
                        if tail.first().is_none_or(|c| ws(*c)) && tail.iter().all(|c| ws(*c) || (32..127).contains(c)) {
                            break at;
                        }
                        k = at;
                    };
                    self.images.push(i..end);
                    args.clear();
                    i = end;
                    continue;
                }
                _ => {}
            }
            args.clear();
            i = e;
        }
        self.src = s;
        Ok(())
    }

    /// 2 for composite fonts, 1 for simple ones, None when the encoding is something exotic.
    pub fn code_len(&self, doc: &Document, n: usize) -> Option<usize> {
        let f = self.font(doc, n)?;
        if f.get(b"Subtype").ok()?.as_name().ok()? != b"Type0" {
            return Some(1);
        }
        (f.get(b"Encoding").and_then(|e| doc.dereference(e)).ok()?.1.as_name().ok()? == b"Identity-H").then_some(2)
    }
    fn font<'a>(&'a self, doc: &'a Document, n: usize) -> Option<&'a Dictionary> {
        doc.dereference(self.fonts.get(self.shows[n].st.font.get(1..)?).ok()?).ok()?.1.as_dict().ok()
    }
    pub fn font_id(&self, n: usize) -> Option<ObjectId> {
        self.fonts.get(self.shows[n].st.font.get(1..)?).ok()?.as_reference().ok()
    }
    /// Fonts that every reader supplies itself can draw letters the document never used:
    /// None, or Some(true) for the full Windows set and Some(false) for plain ASCII.
    pub fn built_in(&self, doc: &Document, n: usize) -> Option<bool> {
        let f = self.font(doc, n)?;
        let mut win = false;
        let named = match f.get(b"Encoding").and_then(|e| doc.dereference(e)).map(|e| e.1) {
            Ok(Object::Name(n)) => {
                win = n == b"WinAnsiEncoding";
                win || n == b"MacRomanEncoding"
            }
            Ok(_) => false,
            Err(_) => !f.get(b"BaseFont").and_then(|b| b.as_name()).is_ok_and(|b| b == b"Symbol" || b == b"ZapfDingbats"),
        };
        let outside = match f.get(b"FontDescriptor").and_then(|d| doc.dereference(d)).and_then(|d| d.1.as_dict()) {
            Ok(d) => !d.has(b"FontFile") && !d.has(b"FontFile2") && !d.has(b"FontFile3"),
            Err(_) => true,
        };
        (named && outside && f.get(b"Subtype").and_then(|s| s.as_name()).is_ok_and(|s| s == b"Type1" || s == b"TrueType")).then_some(win)
    }
    pub fn codes(&self, n: usize) -> &[u8] {
        &self.shows[n].codes
    }

    /// Apply changes. `at` gives each text run's position matrix, as PDFium reports it.
    pub fn rewrite(&self, doc: &mut Document, at: &[Mat], ch: &Changes) -> Result<()> {
        let mut edits: Vec<(Range<usize>, Vec<u8>)> = vec![];
        for n in &ch.blank {
            let s = &self.shows[*n];
            let mut v = s.prefix.clone();
            // Later text may start where this ended: keep that spot in place.
            if let Some(next) = self.shows.get(n + 1).filter(|x| x.flows) {
                let (m, o) = (&at[*n], &at[n + 1]);
                let l2 = m.a * m.a + m.b * m.b;
                if l2 > 0. && s.st.size != 0. {
                    let adv = ((o.e - m.e) * m.a + (o.f - m.f) * m.b) / l2;
                    v.extend(format!("[{:.3}] TJ", -adv / s.st.size * 1000.).bytes());
                }
                let _ = next;
            }
            edits.push((s.span.clone(), v));
        }
        for (n, m) in &ch.images {
            let r = self.images[*n].clone();
            let v = match m {
                Pic::Move(m) => [format!("q {} cm ", mat(m)).into_bytes(), self.src[r.clone()].to_vec(), b" Q".to_vec()].concat(),
                Pic::Swap(name, m) => format!("q {} cm /{name} Do Q", mat(m)).into_bytes(),
                Pic::Delete => vec![],
            };
            edits.push((r, v));
        }
        edits.extend(ch.forms.iter().map(|n| (self.forms[*n].clone(), vec![])));
        for (n, m) in &ch.paths {
            let r = self.paths[*n].clone();
            let body = &self.src[r.clone()];
            // A shape that also clips what follows can't be wrapped up by itself.
            if self.clips(*n) {
                bail!("That shape also cuts out what is drawn after it, so it can’t be changed safely.");
            }
            let v = match m {
                Line::Move(m) => [format!("q {} cm ", mat(m)).into_bytes(), body.to_vec(), b" Q".to_vec()].concat(),
                Line::Look(c, w) => {
                    let c = c.map(|c| c as f64 / 255.);
                    let rgb = format!("{:.4} {:.4} {:.4}", c[0], c[1], c[2]);
                    [format!("q {rgb} rg {rgb} RG {} ", w.map(|w| format!("{w:.4} w")).unwrap_or_default()).into_bytes(), body.to_vec(), b" Q".to_vec()].concat()
                }
                Line::Delete => vec![],
            };
            edits.push((r, v));
        }
        edits.sort_by_key(|e| e.0.start);
        let mut out = vec![];
        const MARK: &[u8] = b"%pagewright\n";
        let wrapped = self.src.starts_with(MARK) && self.depth == 0 && self.min_depth == 0;
        if !wrapped {
            out.extend(MARK);
            out.extend(b"q ".repeat(1 + (-self.min_depth) as usize));
        }
        let mut k = 0;
        for (r, v) in edits {
            out.extend(&self.src[k..r.start]);
            out.push(b' ');
            out.extend(v);
            out.push(b' ');
            k = r.end;
        }
        out.extend(&self.src[k..]);
        if !wrapped {
            out.extend(b" Q".repeat((1 - self.min_depth + self.depth).max(0) as usize));
            out.push(b'\n');
        }
        for d in &ch.draw {
            let s = &self.shows[d.like];
            let st = &s.st;
            let fill = match d.color {
                Some(c) => format!("{:.4} {:.4} {:.4} rg", c[0] as f64 / 255., c[1] as f64 / 255., c[2] as f64 / 255.).into_bytes(),
                None => st.fill.clone(),
            };
            out.extend(b"q ");
            for p in [&st.gs, &fill, &st.stroke] {
                out.extend(p);
                out.push(b' ');
            }
            out.extend(b"BT ");
            out.extend(&st.font);
            out.extend(format!(" {} Tf {} Tc {} Tw {} Tr {} Tm [", st.size, if d.plain { 0. } else { st.tc }, if d.plain { 0. } else { st.tw }, st.tr, mat(&d.at)).bytes());
            out.extend(d.body.as_ref().unwrap_or(&s.body));
            out.extend(b"] TJ ET Q\n");
        }
        let id = doc.add_object(Stream::new(Dictionary::new(), out));
        doc.get_object_mut(self.id)?.as_dict_mut()?.set("Contents", id);
        Ok(())
    }
}
fn mat(m: &Mat) -> String {
    format!("{:.6} {:.6} {:.6} {:.6} {:.4} {:.4}", m.a, m.b, m.c, m.d, m.e, m.f)
}

pub struct Draw {
    /// Take font, spacing and colour from this run
    pub like: usize,
    pub at: Mat,
    /// New TJ array body, or the original text when None
    pub body: Option<Vec<u8>>,
    pub color: Option<[u8; 3]>,
    /// Ignore the original letter and word spacing
    pub plain: bool,
}
/// What to do with a drawn line or shape
pub enum Line {
    Move(Mat),
    /// Colour, and line width if given
    Look([u8; 3], Option<f64>),
    Delete,
}
/// What to do with a picture; matrices apply before the current one.
pub enum Pic {
    Move(Mat),
    /// Draw this resource instead
    Swap(String, Mat),
    Delete,
}
#[derive(Default)]
pub struct Changes {
    pub blank: HashSet<usize>,
    /// Drawings to leave out
    pub forms: Vec<usize>,
    pub images: Vec<(usize, Pic)>,
    pub paths: Vec<(usize, Line)>,
    pub draw: Vec<Draw>,
    /// Areas (as displayed) that are expected to look different
    pub touched: Vec<Rect>,
}

/// Spell `text` with codes the document already uses for each letter.
pub fn spell(text: &str, map: &HashMap<char, Vec<u8>>) -> Option<Vec<u8>> {
    let mut v = vec![];
    for c in text.chars() {
        match map.get(&c) {
            Some(code) => v.extend(format!("<{}>", code.iter().map(|b| format!("{b:02X}")).collect::<String>()).bytes()),
            // Typeset documents often have no space character, only gaps.
            None if c == ' ' => v.extend(b" -300 "),
            None => return None,
        }
    }
    Some(v)
}
pub fn check(ok: bool) -> Result<()> {
    if !ok {
        bail!("This page is built in an unusual way, so that text can’t be changed safely.");
    }
    Ok(())
}

/// Copy each layer page's drawing onto a page of `doc`, over or under what is there.
/// `pairs` is (target page, layer page), both zero-based.
pub fn graft(doc: &mut Document, mut layer: Document, pairs: &[(usize, usize)], behind: bool, kind: Option<&str>) -> Result<()> {
    let first = doc.max_id;
    layer.renumber_objects_with(doc.max_id + 1);
    doc.max_id = layer.max_id;
    let from = layer.get_pages();
    let to = doc.get_pages();
    let mut jobs = vec![];
    for (n, (t, l)) in pairs.iter().enumerate() {
        // Unique per layer, so stacking several on one page never mixes up their fonts.
        let tag = format!("Pw{first:x}x{n:x}");
        let lid = *from.get(&(*l as u32 + 1)).ok_or_else(|| anyhow!("Missing layer."))?;
        let tid = *to.get(&(*t as u32 + 1)).ok_or_else(|| anyhow!("Page {} is missing.", t + 1))?;
        let mut raw = vec![];
        for s in layer.get_page_contents(lid) {
            let st = layer.get_object(s)?.as_stream()?;
            raw.extend(if st.dict.has(b"Filter") { st.decompressed_content()? } else { st.content.clone() });
            raw.push(b'\n');
        }
        let res = layer.get_dictionary(lid)?.get(b"Resources").and_then(|r| layer.dereference(r)).and_then(|r| r.1.as_dict()).cloned().unwrap_or_default();
        let mut subs = vec![];
        let mut names = HashSet::new();
        for (k, v) in res.iter() {
            if let Ok((_, Object::Dictionary(d))) = layer.dereference(v) {
                names.extend(d.iter().map(|x| x.0.clone()));
                subs.push((k.clone(), d.clone()));
            }
        }
        let mut out = kind.map(layer_start).unwrap_or_default();
        out.extend(b"q ");
        let mut i = skip(&raw, 0);
        while i < raw.len() {
            let e = object_end(&raw, i).ok_or_else(|| anyhow!("Bad layer."))?;
            if raw[i] == b'/' && names.contains(&raw[i + 1..e]) {
                out.push(b'/');
                out.extend(tag.bytes());
                out.extend(&raw[i + 1..e]);
            } else {
                out.extend(&raw[i..e]);
            }
            out.push(b' ');
            i = skip(&raw, e);
        }
        out.extend(b"Q\n");
        if kind.is_some() {
            out.extend(LAYER_END);
        }
        jobs.push((tid, out, subs, tag));
    }
    let skip_ids: HashSet<ObjectId> = from.values().copied().collect();
    for (id, mut o) in layer.objects {
        if !skip_ids.contains(&id) {
            if let Object::Stream(s) = &mut o {
                let _ = s.compress();
            }
            doc.objects.insert(id, o);
        }
    }
    for (tid, out, subs, tag) in jobs {
        let mut res = resources(doc, tid)?;
        for (k, add) in subs {
            let mut d = res.get(&k).and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()).cloned().unwrap_or_default();
            for (n, v) in add.iter() {
                d.set([tag.as_bytes(), n].concat(), v.clone());
            }
            res.set(k, d);
        }
        let old = doc.get_page_contents(tid);
        // Unbalanced pages would otherwise leak their coordinate system into ours.
        let (mut open, mut close) = ([OPEN, b"q\n"].concat(), [b"\n", CLOSE, b"Q\n"].concat());
        let mut fenced = false;
        if let Ok(p) = Page::read(doc, tid) {
            open = [OPEN, &b"q ".repeat((1 - p.min_depth) as usize)].concat();
            close = [b"\n", CLOSE, &b" Q".repeat((1 - p.min_depth + p.depth).max(0) as usize), b"\n"].concat();
            // Updating a header over and over should not pile up more of these.
            let parts: Vec<Vec<u8>> = old.iter().map(|o| stream(doc, *o).unwrap_or_default()).collect();
            let outside = |v: &[Vec<u8>]| v.iter().all(|p| p.starts_with(LAYER));
            if let (Some(a), Some(b)) = (parts.iter().position(|p| p.starts_with(OPEN)), parts.iter().rposition(|p| p[p.len().min(1)..].starts_with(CLOSE))) {
                fenced = a < b && outside(&parts[..a]) && outside(&parts[b + 1..]) && p.depth == 0 && p.min_depth == 0;
            }
        }
        let mut add = |b: Vec<u8>| Object::Reference(doc.add_object(Stream::new(Dictionary::new(), b)));
        let mut list = vec![];
        if behind {
            list.push(add(out.clone()));
        }
        if !fenced {
            list.push(add(open));
        }
        list.extend(old.into_iter().map(Object::Reference));
        if !fenced {
            list.push(add(close));
        }
        if !behind {
            list.push(add(out));
        }
        let page = doc.get_object_mut(tid)?.as_dict_mut()?;
        page.set("Contents", list);
        page.set("Resources", res);
    }
    Ok(())
}

/// Flip, scale or move a page's drawing by `f`. Comments and drawings turn over with it;
/// form fields and note icons only move, so they stay readable.
pub fn mirror(doc: &mut Document, page: ObjectId, f: &Mat) -> Result<()> {
    let p = Page::read(doc, page)?;
    let open = [OPEN, &b"q ".repeat((1 - p.min_depth) as usize), format!("{} cm\n", mat(f)).as_bytes()].concat();
    let close = [b"\n", CLOSE, &b" Q".repeat((1 - p.min_depth + p.depth).max(0) as usize), b"\n"].concat();
    let mut list = vec![Object::Reference(doc.add_object(Stream::new(Dictionary::new(), open)))];
    list.extend(doc.get_page_contents(page).into_iter().map(Object::Reference));
    list.push(doc.add_object(Stream::new(Dictionary::new(), close)).into());
    let nums = |doc: &Document, o: &Object| -> Vec<f64> { doc.dereference(o).ok().and_then(|o| o.1.as_array().ok()).map(|a| a.iter().filter_map(|n| n.as_float().ok().map(|n| n as f64)).collect()).unwrap_or_default() };
    let real = |v: &[f64]| Object::Array(v.iter().map(|n| Object::Real(*n as f32)).collect());
    // The same thing with its own matrix followed by the flip
    let turned = |doc: &mut Document, o: &Object| -> Option<Object> {
        let mut o = doc.dereference(o).ok()?.1.clone();
        let d = match &mut o {
            Object::Stream(s) => &mut s.dict,
            Object::Dictionary(d) => d,
            _ => return None,
        };
        let m = d.get(b"Matrix").map(|m| nums(doc, m)).unwrap_or_default();
        let m = if m.len() == 6 { Mat::new(m[0], m[1], m[2], m[3], m[4], m[5]) } else { Mat::new(1., 0., 0., 1., 0., 0.) }.then(f);
        d.set("Matrix", real(&[m.a, m.b, m.c, m.d, m.e, m.f]));
        Some(doc.add_object(o).into())
    };
    // Pattern fills ignore the page's current matrix, so each needs the flip itself.
    let mut res = resources(doc, page)?;
    if let Ok(Object::Dictionary(pat)) = res.get(b"Pattern").and_then(|p| doc.dereference(p)).map(|p| p.1.clone()) {
        let mut new = Dictionary::new();
        for (k, v) in pat.iter() {
            new.set(k.clone(), turned(doc, v).unwrap_or_else(|| v.clone()));
        }
        res.set("Pattern", new);
    }
    let pts = |v: &[f64]| -> Vec<f64> { v.chunks_exact(2).map(|c| f.apply(pt(c[0], c[1]))).flat_map(|p| [p.x, p.y]).collect() };
    let mut annots = match doc.get_dictionary(page)?.get(b"Annots").cloned() {
        Ok(o) => doc.dereference(&o)?.1.as_array().cloned().unwrap_or_default(),
        Err(_) => vec![],
    };
    for o in &mut annots {
        let Ok((_, Object::Dictionary(d))) = doc.dereference(o) else { continue };
        let mut d = d.clone();
        let sub = d.get(b"Subtype").and_then(|s| s.as_name()).unwrap_or_default().to_vec();
        let r = d.get(b"Rect").map(|r| nums(doc, r)).unwrap_or_default();
        if r.len() == 4 {
            let r = f.rect(&Rect::new(r[0], r[1], r[2], r[3]));
            d.set("Rect", real(&[r.x0, r.y0, r.x1, r.y1]));
        }
        for k in ["QuadPoints", "CL", "L", "Vertices"] {
            if let Ok(v) = d.get(k.as_bytes()).map(|v| nums(doc, v)) {
                d.set(k, real(&pts(&v)));
            }
        }
        if let Ok(Object::Array(ink)) = d.get(b"InkList").cloned() {
            d.set("InkList", ink.iter().map(|s| real(&pts(&nums(doc, s)))).collect::<Vec<_>>());
        }
        let rd = d.get(b"RD").map(|v| nums(doc, v)).unwrap_or_default();
        if rd.len() == 4 {
            d.set("RD", real(&if f.a < 0. { [rd[2], rd[1], rd[0], rd[3]] } else { [rd[0], rd[3], rd[2], rd[1]] }));
        }
        if sub != b"Widget" && sub != b"Text" {
            let ap = d.get(b"AP").and_then(|a| doc.dereference(a)).and_then(|a| a.1.as_dict()).cloned().unwrap_or_default();
            if let Some(n) = ap.get(b"N").ok().and_then(|n| turned(doc, n)) {
                d.set("AP", lopdf::dictionary! { "N" => n });
            }
        }
        match o {
            Object::Reference(id) => doc.set_object(*id, d),
            o => *o = d.into(),
        }
    }
    let p = doc.get_object_mut(page)?.as_dict_mut()?;
    p.set("Contents", list);
    p.set("Resources", res);
    if !annots.is_empty() {
        p.set("Annots", annots);
    }
    Ok(())
}
const OPEN: &[u8] = b"%pwopen\n";
const CLOSE: &[u8] = b"%pwclose\n";
const LAYER: &[u8] = b"/Artifact <</Type /Pagination /PWLayer /";
const LAYER_END: &[u8] = b"EMC %pwend\n";
fn layer_start(kind: &str) -> Vec<u8> {
    [LAYER, kind.as_bytes(), b">> BDC\n"].concat()
}
fn stream(doc: &Document, id: ObjectId) -> Result<Vec<u8>> {
    let s = doc.get_object(id)?.as_stream()?;
    Ok(if s.dict.has(b"Filter") { s.decompressed_content()? } else { s.content.clone() })
}
/// A page's resources, which it may inherit or share with other pages.
pub fn resources(doc: &Document, page: ObjectId) -> Result<Dictionary> {
    let mut cur = Some(page);
    for _ in 0..32 {
        let Some(c) = cur else { break };
        let d = doc.get_dictionary(c)?;
        if let Ok(r) = d.get(b"Resources").and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()) {
            return Ok(r.clone());
        }
        cur = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
    }
    Ok(Dictionary::new())
}
/// Replace a page's tags: each text run or picture gets (number, kind); the rest is decoration.
pub fn tag(doc: &mut Document, page: ObjectId, texts: usize, pics: usize, shows: &std::collections::BTreeMap<usize, (usize, &str)>, images: &std::collections::BTreeMap<usize, (usize, &str)>) -> Result<()> {
    let p = Page::read(doc, page)?;
    check(p.shows.len() == texts && p.images.len() == pics)?;
    let s = &p.src;
    let mut edits: Vec<(Range<usize>, Vec<u8>)> = vec![];
    // --- old tags out, except layers and our own headers
    let (mut i, mut prev, mut open) = (0, [0..0, 0..0], vec![]);
    let inline: Vec<&Range<usize>> = p.images.iter().filter(|r| s[(*r).clone()].starts_with(b"BI")).collect();
    let mut kept = vec![];
    loop {
        i = skip(s, i);
        if i >= s.len() {
            break;
        }
        if let Some(r) = inline.iter().find(|r| r.start == i) {
            i = r.end;
            continue;
        }
        let e = object_end(s, i).ok_or_else(|| anyhow!("damaged"))?;
        match &s[i..e] {
            t @ (b"BDC" | b"BMC") => {
                let first = if t == b"BDC" { &prev[0] } else { &prev[1] };
                let name = &s[first.clone()];
                let keep = name == b"/OC" || name == b"/Artifact";
                if !keep {
                    edits.push((first.start..e, vec![]));
                } else if name == b"/Artifact" {
                    kept.push((first.start, usize::MAX));
                }
                open.push((keep, name == b"/Artifact"));
            }
            b"EMC" => match open.pop() {
                Some((false, _)) => edits.push((i..e, vec![])),
                Some((true, true)) => if let Some(k) = kept.iter_mut().rev().find(|k| k.1 == usize::MAX) { k.1 = e },
                _ => {}
            },
            _ => {}
        }
        prev = [prev[1].clone(), i..e];
        i = e;
    }
    check(open.is_empty())?;
    let inside = |r: &Range<usize>| kept.iter().any(|k| k.0 <= r.start && r.end <= k.1);
    let spans = p.shows.iter().map(|x| &x.span).enumerate().map(|(n, r)| (r, shows.get(&n))).chain(p.images.iter().enumerate().map(|(n, r)| (r, images.get(&n))));
    for (r, t) in spans.filter(|x| !inside(x.0)) {
        let start = match t {
            Some((n, kind)) => format!(" /{kind} <</MCID {n}>> BDC "),
            None => " /Artifact BMC ".to_string(),
        };
        edits.push((r.start..r.start, start.into_bytes()));
        edits.push((r.end..r.end, b" EMC ".to_vec()));
    }
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let (mut out, mut k) = (vec![], 0);
    for (r, v) in edits {
        check(r.start >= k)?;
        out.extend(&s[k..r.start]);
        out.push(b' ');
        out.extend(v);
        out.push(b' ');
        k = r.end;
    }
    out.extend(&s[k..]);
    let id = doc.add_object(Stream::new(Dictionary::new(), out));
    doc.get_object_mut(page)?.as_dict_mut()?.set("Contents", id);
    Ok(())
}
/// Every token and composite object; an inline picture counts as one.
fn tokens(s: &[u8]) -> Result<Vec<Range<usize>>> {
    let (mut v, mut i) = (vec![], 0);
    loop {
        i = skip(s, i);
        if i >= s.len() {
            return Ok(v);
        }
        let mut e = object_end(s, i).ok_or_else(|| anyhow!("This page is damaged."))?;
        if &s[i..e] == b"BI" {
            let id = (e..s.len()).find(|k| s[*k..].starts_with(b"ID") && ws(s[k - 1]) && s.get(k + 2).is_some_and(|c| ws(*c)));
            e = id.and_then(|a| (a + 3..s.len()).find(|k| s[*k..].starts_with(b"EI") && ws(s[k - 1]) && s.get(k + 2).is_none_or(|c| ws(*c)))).ok_or_else(|| anyhow!("This page is damaged."))? + 2;
        }
        v.push(i..e);
        i = e;
    }
}
fn is_op(t: &[u8]) -> bool {
    !matches!(t[0], b'/' | b'(' | b'<' | b'[' | b'+' | b'-' | b'.' | b'0'..=b'9') && !matches!(t, b"true" | b"false" | b"null")
}
/// Paint all text one color, leaving everything drawn around it alone.
pub fn recolor(s: &[u8], c: [u8; 3], keep_white: bool) -> Result<Vec<u8>> {
    let ours = format!(" {:.4} {:.4} {:.4} rg\n", c[0] as f64 / 255., c[1] as f64 / 255., c[2] as f64 / 255.).into_bytes();
    // Current color space and color, as written
    #[derive(Clone)]
    struct Fill(Vec<u8>, Vec<u8>, bool);
    let mut now = Fill(vec![], b"0 g".to_vec(), false);
    let (mut stack, mut inside, mut from, mut out, mut kept) = (vec![], false, None::<usize>, vec![], 0);
    for t in tokens(s)? {
        let a = *from.get_or_insert(t.start);
        let op = &s[t.clone()];
        if !is_op(op) {
            continue;
        }
        from = None;
        let mut paint = false;
        match op {
            b"q" => stack.push(now.clone()),
            b"Q" => now = stack.pop().unwrap_or(now),
            b"cs" => {
                now = Fill(s[a..t.end].to_vec(), vec![], false);
                paint = true;
            }
            b"g" | b"rg" | b"k" | b"sc" | b"scn" => {
                let n: Vec<f64> = String::from_utf8_lossy(&s[a..t.start]).split_whitespace().filter_map(|n| n.parse().ok()).collect();
                let white = !n.is_empty() && n.iter().all(|x| if op == b"k" || (n.len() == 4 && op != b"g") { *x < 0.02 } else { *x > 0.98 });
                now = Fill(if op == b"sc" || op == b"scn" { std::mem::take(&mut now.0) } else { vec![] }, s[a..t.end].to_vec(), white);
                paint = true;
            }
            _ => {}
        }
        let white = keep_white && now.2;
        if inside && paint {
            out.extend(&s[kept..a]);
            if white {
                out.extend([&b" "[..], &now.0, b" ", &now.1, b"\n"].concat());
            } else {
                out.extend(&ours);
            }
            kept = t.end;
        } else if op == b"BT" {
            inside = true;
            if !white {
                out.extend(&s[kept..t.end]);
                out.extend(&ours);
                kept = t.end;
            }
        } else if op == b"ET" {
            inside = false;
            out.extend(&s[kept..t.end]);
            out.extend([&b" "[..], &now.0, b" ", &now.1, b"\n"].concat());
            kept = t.end;
        }
    }
    out.extend(&s[kept..]);
    Ok(out)
}
/// Cut out what belongs to layers that are switched off.
pub fn drop_layers(doc: &mut Document, off: &HashSet<ObjectId>) -> Result<()> {
    let hidden = |doc: &Document, o: &Object| -> bool {
        if o.as_reference().is_ok_and(|r| off.contains(&r)) {
            return true;
        }
        // A group of layers: hidden when every one of them is.
        let Some(Ok(g)) = doc.dereference(o).ok().and_then(|o| o.1.as_dict().ok()).map(|d| d.get(b"OCGs")) else { return false };
        match g {
            Object::Reference(r) if off.contains(r) => true,
            g => doc.dereference(g).ok().and_then(|g| g.1.as_array().ok()).is_some_and(|a| !a.is_empty() && a.iter().all(|x| x.as_reference().is_ok_and(|r| off.contains(&r)))),
        }
    };
    let cut = |doc: &Document, s: &[u8], res: &Dictionary| -> Result<Vec<u8>> {
        let props = res.get(b"Properties").and_then(|p| doc.dereference(p)).and_then(|p| p.1.as_dict()).cloned().unwrap_or_default();
        let t = tokens(s)?;
        let (mut out, mut kept, mut depth, mut start) = (vec![], 0, 0, None::<(usize, usize)>);
        for (k, r) in t.iter().enumerate() {
            match &s[r.clone()] {
                b"BMC" | b"BDC" => {
                    depth += 1;
                    if start.is_none() && k > 1 && &s[t[k - 2].clone()] == b"/OC" && s[t[k - 1].start] == b'/' && props.get(&s[t[k - 1].start + 1..t[k - 1].end]).is_ok_and(|o| hidden(doc, o)) {
                        start = Some((t[k - 2].start, depth));
                    }
                }
                b"EMC" => {
                    if let Some((a, _)) = start.filter(|x| x.1 == depth) {
                        out.extend(&s[kept..a]);
                        kept = r.end;
                        start = None;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        out.extend(&s[kept..]);
        Ok(out)
    };
    for id in doc.get_pages().into_values().collect::<Vec<_>>() {
        let p = Page::read(doc, id)?;
        let new = cut(doc, &p.src, &resources(doc, id)?)?;
        let new = doc.add_object(Stream::new(Dictionary::new(), new));
        doc.get_object_mut(id)?.as_dict_mut()?.set("Contents", new);
        // Comments can belong to a layer too.
        let Ok(a) = doc.get_dictionary(id)?.get(b"Annots").and_then(|a| doc.dereference(a)).and_then(|a| a.1.as_array()).cloned() else { continue };
        let keep: Vec<Object> = a.into_iter().filter(|o| !doc.dereference(o).ok().and_then(|o| o.1.as_dict().ok()?.get(b"OC").ok()).is_some_and(|o| hidden(doc, o))).collect();
        doc.get_object_mut(id)?.as_dict_mut()?.set("Annots", keep);
    }
    let parts: Vec<ObjectId> = doc.objects.iter().filter(|o| o.1.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Form" || t == b"Image"))).map(|o| *o.0).collect();
    for id in parts {
        let s = doc.get_object(id)?.as_stream()?.clone();
        if s.dict.get(b"OC").is_ok_and(|o| hidden(doc, o)) {
            doc.set_object(id, Stream::new(lopdf::dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] }, vec![]));
        } else if s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Form") {
            if let Ok(res) = s.dict.get(b"Resources").and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()).cloned() {
                if res.has(b"Properties") {
                    let src = if s.dict.has(b"Filter") { s.decompressed_content()? } else { s.content.clone() };
                    let new = cut(doc, &src, &res)?;
                    let s = doc.get_object_mut(id)?.as_stream_mut()?;
                    s.dict.remove(b"Filter");
                    s.dict.remove(b"DecodeParms");
                    s.set_content(new);
                }
            }
        }
    }
    // Their names would still tell.
    for id in off {
        doc.set_object(*id, Dictionary::new());
    }
    Ok(())
}
/// Draw on top of a page, in plain page space.
pub fn over(doc: &mut Document, page: ObjectId, body: Vec<u8>) -> Result<()> {
    let p = Page::read(doc, page)?;
    let open = b"q ".repeat((1 - p.min_depth) as usize);
    let close = [b"\n".to_vec(), b" Q".repeat((1 - p.min_depth + p.depth).max(0) as usize), b"\n".to_vec(), body].concat();
    let mut list: Vec<Object> = vec![doc.add_object(Stream::new(Dictionary::new(), open)).into()];
    list.extend(doc.get_page_contents(page).into_iter().map(Object::Reference));
    list.push(doc.add_object(Stream::new(Dictionary::new(), close)).into());
    doc.get_object_mut(page)?.as_dict_mut()?.set("Contents", list);
    Ok(())
}
/// Take hidden copies of words out of a page: "actual text" notes inside its instructions.
pub fn scrub(doc: &mut Document, page: ObjectId) -> Result<()> {
    let p = Page::read(doc, page)?;
    let s = &p.src;
    let mut edits: Vec<Range<usize>> = vec![];
    let mut last = 0..0;
    let pics: Vec<Range<usize>> = p.images.clone();
    let mut i = 0;
    loop {
        i = skip(s, i);
        // Binary picture data is not instructions.
        if let Some(r) = pics.iter().find(|r| r.start == i && s[i..].starts_with(b"BI")) {
            i = r.end;
            continue;
        }
        if i >= s.len() {
            break;
        }
        let e = object_end(s, i).ok_or_else(|| anyhow!("damaged"))?;
        if matches!(&s[i..e], b"BDC" | b"DP") && s[last.start] == b'<' && !s[last.clone()].windows(8).any(|w| w == b"/PWLayer") {
            edits.push(last.start..e);
        }
        last = i..e;
        i = e;
    }
    let (mut out, mut k) = (vec![], 0);
    for r in edits {
        out.extend(&s[k..r.start]);
        out.extend(if s[..r.end].ends_with(b"DP") { &b" MP"[..] } else { b" BMC" });
        k = r.end;
    }
    out.extend(&s[k..]);
    let mut res = resources(doc, page)?;
    if let Ok(Object::Dictionary(mut props)) = res.get(b"Properties").and_then(|p| doc.dereference(p)).map(|p| p.1.clone()) {
        for (_, v) in props.iter_mut() {
            if let Ok((_, Object::Dictionary(d))) = doc.dereference(v) {
                // Layers keep working; anything else may quote the page.
                if !d.get(b"Type").and_then(|t| t.as_name()).is_ok_and(|t| t == b"OCG" || t == b"OCMD") {
                    *v = Dictionary::new().into();
                }
            }
        }
        res.set("Properties", props);
    }
    let id = doc.add_object(Stream::new(Dictionary::new(), out));
    let d = doc.get_object_mut(page)?.as_dict_mut()?;
    d.set("Contents", id);
    d.set("Resources", res);
    Ok(())
}
/// Give every page only the pictures it draws. Otherwise a replaced one stays in the file.
pub fn drop_unused(doc: &mut Document) {
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for id in &ids {
        let (Ok(mut res), Ok(p)) = (resources(doc, *id), Page::read(doc, *id)) else { continue };
        if let Ok(Object::Dictionary(x)) = res.get(b"XObject").and_then(|x| doc.dereference(x)).map(|x| x.1.clone()) {
            let used: HashSet<Vec<u8>> = p.src.split(|c| *c == b'/').skip(1).map(|w| w[..w.iter().position(|c| ws(*c) || delim(*c)).unwrap_or(w.len())].to_vec()).collect();
            let mut keep = Dictionary::new();
            // Names may be written with #20 style escapes; leave those alone.
            let odd = used.iter().any(|u| u.contains(&b'#'));
            x.iter().filter(|(k, _)| odd || used.contains(*k)).for_each(|(k, v)| keep.set(k.clone(), v.clone()));
            res.set("XObject", keep);
        }
        if let Ok(d) = doc.get_object_mut(*id).and_then(|d| d.as_dict_mut()) {
            d.set("Resources", res);
        }
    }
    for o in doc.objects.values_mut() {
        if let Ok(d) = o.as_dict_mut() {
            if d.get(b"Type").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Pages") {
                d.remove(b"Resources");
            }
        }
    }
}
/// Name a new resource on this page only.
pub fn own_resource(doc: &mut Document, page: ObjectId, class: &str, name: &str, id: ObjectId) -> Result<()> {
    let mut res = resources(doc, page)?;
    let mut d = res.get(class.as_bytes()).and_then(|r| doc.dereference(r)).and_then(|r| r.1.as_dict()).cloned().unwrap_or_default();
    d.set(name, id);
    res.set(class, d);
    doc.get_object_mut(page)?.as_dict_mut()?.set("Resources", res);
    Ok(())
}
/// Remove every layer of this kind that Pagewright added, with the fonts only it used.
pub fn strip(doc: &mut Document, kind: &str) -> Result<bool> {
    let find = |h: &[u8], n: &[u8], from: usize| h.get(from..).and_then(|h| memchr::memmem::find(h, n)).map(|p| p + from);
    let start = layer_start(kind);
    let names = |b: &[u8]| -> HashSet<Vec<u8>> { b.split(|c| *c == b'/').skip(1).map(|w| w[..w.iter().position(|c| !c.is_ascii_alphanumeric()).unwrap_or(w.len())].to_vec()).filter(|w| w.starts_with(b"Pw")).collect() };
    let mut had = false;
    // Copied pages can share streams, so remember what was cut from each.
    let mut done: HashMap<ObjectId, (HashSet<Vec<u8>>, bool)> = HashMap::new();
    // Only on the pages this one is on here: the same name on pages that came from another file
    // belongs to that file's own header and stays.
    let on = crate::tools::layer_pages(doc).remove(kind).flatten();
    for (n, page) in doc.get_pages().into_iter().map(|(n, id)| (n as usize - 1, id)).collect::<Vec<_>>() {
        if on.as_ref().is_some_and(|on| !on.contains(&n)) { continue; }
        let list = doc.get_page_contents(page);
        let mut cut = HashSet::new();
        for id in &list {
            if !done.contains_key(id) {
                let Ok(mut b) = stream(doc, *id) else { continue };
                let mut mine = HashSet::new();
                let mut empty = false;
                while let Some(a) = find(&b, &start, 0) {
                    let Some(e) = find(&b, LAYER_END, a) else { break };
                    mine.extend(names(&b[a..e]));
                    b.drain(a..e + LAYER_END.len());
                    empty = b.iter().all(|c| c.is_ascii_whitespace());
                    had = true;
                }
                if !mine.is_empty() || empty {
                    doc.set_object(*id, Stream::new(Dictionary::new(), b));
                }
                done.insert(*id, (mine, empty));
            }
            cut.extend(done[id].0.iter().cloned());
        }
        if cut.is_empty() {
            continue;
        }
        let keep: Vec<ObjectId> = list.into_iter().filter(|i| !done.get(i).is_some_and(|d| d.1)).collect();
        let mut used = HashSet::new();
        for id in &keep {
            used.extend(names(&stream(doc, *id).unwrap_or_default()));
        }
        let mut res = resources(doc, page)?;
        for (_, v) in res.iter_mut() {
            let mut d = match doc.dereference(v) {
                Ok((_, Object::Dictionary(d))) => d.clone(),
                _ => continue,
            };
            for n in cut.iter().filter(|n| !used.contains(*n)) {
                d.remove(n);
            }
            *v = d.into();
        }
        let p = doc.get_object_mut(page)?.as_dict_mut()?;
        p.set("Resources", res);
        p.set("Contents", keep.into_iter().map(Object::Reference).collect::<Vec<_>>());
    }
    Ok(had)
}

/// What happens to a page's contents when its paper changes
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    /// Made larger or smaller to fit
    Scale,
    /// Same size, in the middle of the new page
    Keep,
}
/// Give a page another size, as displayed. Text, links, fields and comments all stay what they are.
pub fn resize(doc: &mut Document, id: ObjectId, size: (f64, f64), fit: Fit) -> Result<()> {
    let inherited = |doc: &Document, k: &[u8]| -> Option<Object> {
        let mut cur = Some(id);
        for _ in 0..32 {
            let d = doc.get_dictionary(cur?).ok()?;
            if let Ok(v) = d.get(k) {
                return doc.dereference(v).ok().map(|v| v.1.clone());
            }
            cur = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
        }
        None
    };
    let nums = |doc: &Document, o: &Object| -> Option<Vec<f64>> {
        o.as_array().ok()?.iter().map(|x| doc.dereference(x).ok().and_then(|x| x.1.as_float().ok()).map(|f| f as f64)).collect()
    };
    let area = |doc: &Document, k: &[u8]| inherited(doc, k).and_then(|o| nums(doc, &o)).filter(|v| v.len() == 4).map(|v| Rect::new(v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])));
    let media = area(doc, b"MediaBox").unwrap_or(Rect::new(0., 0., 612., 792.));
    let crop = area(doc, b"CropBox").map(|c| Rect::new(c.x0.max(media.x0), c.y0.max(media.y0), c.x1.min(media.x1), c.y1.min(media.y1))).filter(|c| c.x1 > c.x0 && c.y1 > c.y0).unwrap_or(media);
    let turned = inherited(doc, b"Rotate").and_then(|r| r.as_i64().ok()).unwrap_or(0).rem_euclid(180) == 90;
    let unit = doc.get_dictionary(id)?.get(b"UserUnit").and_then(|u| u.as_float()).map(|u| u as f64).unwrap_or(1.).max(0.01);
    let (w, h) = if turned { (size.1 / unit, size.0 / unit) } else { (size.0 / unit, size.1 / unit) };
    let z = match fit { Fit::Scale => (w / crop.w()).min(h / crop.h()), Fit::Keep => 1. };
    let (dx, dy) = ((w - crop.w() * z) / 2. - crop.x0 * z, (h - crop.h() * z) / 2. - crop.y0 * z);
    let page = Page::read(doc, id)?;
    let old = doc.get_page_contents(id);
    let cut = format!("{:.4} {:.4} {:.4} {:.4} re W n ", crop.x0, crop.y0, crop.w(), crop.h());
    let open = [format!("q {} cm {cut}", mat(&Mat::new(z, 0., 0., z, dx, dy))).into_bytes(), b"q ".repeat((-page.min_depth) as usize), b"\n".to_vec()].concat();
    let close = [b"\n".to_vec(), b"Q ".repeat((1 - page.min_depth + page.depth).max(0) as usize), b"\n".to_vec()].concat();
    let (a, b) = (doc.add_object(Stream::new(Dictionary::new(), open)), doc.add_object(Stream::new(Dictionary::new(), close)));
    let list: Vec<Object> = [a].into_iter().chain(old).chain([b]).map(Object::Reference).collect();
    // Comments, links and fields move along. Some are objects of their own, others part of the page.
    let mut notes = doc.get_dictionary(id)?.get(b"Annots").ok().and_then(|a| doc.dereference(a).ok()).and_then(|a| a.1.as_array().ok().cloned()).unwrap_or_default();
    let moved = |v: Vec<f64>| -> Vec<Object> { v.iter().enumerate().map(|(i, v)| Object::Real((v * z + if i % 2 == 0 { dx } else { dy }) as f32)).collect() };
    for n in &mut notes {
        let Some(mut d) = doc.dereference(n).ok().and_then(|o| o.1.as_dict().ok().cloned()) else { continue };
        for k in [&b"Rect"[..], b"QuadPoints", b"L", b"Vertices", b"CL"] {
            if let Some(v) = d.get(k).ok().and_then(|o| doc.dereference(o).ok()).and_then(|o| nums(doc, o.1)) {
                d.set(k, moved(v));
            }
        }
        if let Some(v) = d.get(b"InkList").ok().and_then(|o| doc.dereference(o).ok()).and_then(|o| o.1.as_array().ok().cloned()) {
            let v: Vec<Object> = v.iter().map(|s| match doc.dereference(s).ok().and_then(|s| nums(doc, s.1)) { Some(v) => Object::Array(moved(v)), None => s.clone() }).collect();
            d.set("InkList", v);
        }
        match n.as_reference() {
            Ok(r) => { doc.objects.insert(r, Object::Dictionary(d)); }
            Err(_) => *n = Object::Dictionary(d),
        }
    }
    let p = doc.get_object_mut(id)?.as_dict_mut()?;
    for k in [&b"TrimBox"[..], b"BleedBox", b"ArtBox"] { p.remove(k); }
    let whole = vec![Object::Integer(0), Object::Integer(0), Object::Real(w as f32), Object::Real(h as f32)];
    // Set here as well, or an inherited one would cut the new page.
    p.set("CropBox", whole.clone());
    p.set("MediaBox", whole);
    if !notes.is_empty() { p.set("Annots", notes); }
    p.set("Contents", list);
    Ok(())
}
