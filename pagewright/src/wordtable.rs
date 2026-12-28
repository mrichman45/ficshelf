//! Tables in Word files whose columns are too narrow for their words. Word, LibreOffice and
//! Pagewright all split such a word across lines ("Sub" / "mitted"), so the PDF comes out the
//! same way. Pagewright converts a fixed copy instead; the person's file is not changed.
//!
//! Every table counts: in the body, headers, footers, footnotes, endnotes, text boxes and inside
//! other tables. Words are measured with the font they're set in (or one drawn to the same
//! widths), at their size, bold, italic and capitals included.
//!
//! Files converted from a PDF often "center" a cell with a left indent, a right indent and a
//! first-line indent instead of real centering, which leaves a narrow column almost no room.
//! Those become real centering. Then columns are widened to fit their words, taking room from
//! columns that have some to spare, and the table is kept within the page (or the cell or text
//! box it sits in).

use roxmltree::{Document, Node};
use std::{collections::HashMap, io::Read, sync::Mutex};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
/// Word's own cell padding when a document doesn't set one. Some programs add it even when the
/// document says not to, so fixed columns leave room for it.
const PAD: i64 = 108;
/// Room left over in a widened column, so rounding in another program doesn't split the word again.
const SLACK: i64 = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct Squeeze { pub column: String, pub word: String }

fn is(n: &Node, name: &str) -> bool { n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(W) }
fn kid<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> { n.children().find(|c| is(c, name)) }
fn kids<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> { n.children().filter(move |c| is(c, name)) }
fn val<'a>(n: Option<Node<'a, '_>>, a: &str) -> Option<&'a str> { n?.attribute((W, a)) }
fn num(n: Option<Node>, a: &str) -> Option<i64> { val(n, a)?.trim().parse::<f64>().ok().map(|f| f as i64) }
fn side(n: Option<Node>, a: &str, b: &str) -> Option<i64> { n.and_then(|n| kid(n, a).or_else(|| kid(n, b))).and_then(|m| num(Some(m), "w")) }
/// An on/off property: present means on, unless it says false, 0 or off.
fn on(n: Option<Node>) -> Option<bool> { n.map(|n| !matches!(n.attribute((W, "val")), Some("false" | "0" | "off"))) }

/* ---------------------------------------------------------------- fonts */

/// A font to measure with, cached for as long as the program runs.
fn face_data(name: &str, bold: bool, italic: bool) -> &'static [u8] {
    static CACHE: Mutex<Option<HashMap<(String, bool, bool), &'static [u8]>>> = Mutex::new(None);
    let key = (name.to_lowercase(), bold, italic);
    if let Some(d) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&key) { return d }
    let k = (bold as usize) + 2 * (italic as usize);
    let ours = |set: &'static [&'static [u8]], at: usize| set[at + k];
    let n = key.0.as_str();
    // Fonts drawn to the same letter widths as the ones Word files usually ask for.
    let twin = match n {
        "times new roman" | "times" | "liberation serif" | "tinos" => Some(ours(&crate::engine::FONT_DATA, 4)),
        "arial" | "helvetica" | "liberation sans" | "arimo" => Some(ours(&crate::engine::FONT_DATA, 0)),
        "courier new" | "courier" | "liberation mono" | "cousine" => Some(ours(&crate::engine::FONT_DATA, 8)),
        "calibri" | "carlito" => Some(ours(&crate::fonts::CARLITO, 0)),
        _ => None,
    };
    let installed = || {
        let look = |n: &str| crate::fonts::by_name(n).ok().filter(|f| matches!(f, crate::engine::Family::System(_)))
            .and_then(|family| crate::fonts::data(&crate::engine::Style { family, bold, italic, ..Default::default() }).ok());
        look(name).or_else(|| match n { "cambria" => look("Caladea"), "georgia" => look("Gelasio"), _ => None })
    };
    // A font this computer doesn't have: measure with a wide one, so columns come out roomy rather than tight.
    let d = twin.or_else(installed).unwrap_or_else(|| ours(&crate::engine::FONT_DATA, 0));
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, d);
    d
}

struct Faces(HashMap<(String, bool, bool), Option<ttf_parser::Face<'static>>>);
impl Faces {
    /// Width in twips of one character, unrounded: a word is rounded once, as a whole.
    fn width(&mut self, c: char, f: &Run) -> f64 {
        let face = self.0.entry((f.font.clone(), f.bold, f.italic)).or_insert_with(|| ttf_parser::Face::parse(face_data(&f.font, f.bold, f.italic), 0).ok());
        let Some(face) = face else { return f.size as f64 * 5.0 };
        let adv = face.glyph_index(c).or_else(|| face.glyph_index('0')).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(face.units_per_em() / 2);
        // half-points × 10 = twips per em
        (adv as f64) * (f.size as f64) * 10.0 / face.units_per_em() as f64
    }
}

/* ---------------------------------------------------------------- styles */

#[derive(Clone, Default)]
struct RunProps { size: Option<i64>, font: Option<String>, bold: Option<bool>, italic: Option<bool>, caps: Option<bool> }
impl RunProps {
    fn read(r: Option<Node>, theme: &Theme) -> RunProps {
        let Some(r) = r else { return RunProps::default() };
        let f = kid(r, "rFonts");
        let font = val(f, "ascii").or(val(f, "hAnsi")).map(String::from).or_else(|| val(f, "asciiTheme").or(val(f, "hAnsiTheme")).map(|t| theme.font(t)));
        RunProps { size: num(kid(r, "sz"), "val"), font, bold: on(kid(r, "b")), italic: on(kid(r, "i")), caps: on(kid(r, "caps")).or(on(kid(r, "smallCaps"))) }
    }
    /// These settings, with `over` laid on top.
    fn and(&self, over: &RunProps) -> RunProps {
        RunProps { size: over.size.or(self.size), font: over.font.clone().or(self.font.clone()), bold: over.bold.or(self.bold), italic: over.italic.or(self.italic), caps: over.caps.or(self.caps) }
    }
}
#[derive(Clone, Copy, Default)]
struct Ind { left: Option<i64>, right: Option<i64>, first: Option<i64> }
impl Ind {
    fn read(n: Option<Node>) -> Ind {
        let first = num(n, "firstLine").or(num(n, "hanging").map(|h| -h));
        Ind { left: num(n, "left").or(num(n, "start")), right: num(n, "right").or(num(n, "end")), first }
    }
    fn and(self, o: Ind) -> Ind { Ind { left: o.left.or(self.left), right: o.right.or(self.right), first: o.first.or(self.first) } }
}

struct Theme { minor: String, major: String }
impl Theme {
    fn read(xml: Option<&str>) -> Theme {
        let mut t = Theme { minor: "Calibri".into(), major: "Calibri Light".into() };
        if let Some(d) = xml.and_then(|x| Document::parse(x).ok()) {
            let latin = |which: &str| d.descendants().find(|n| n.tag_name().name() == which && n.tag_name().namespace() == Some(A))
                .and_then(|n| n.children().find(|c| c.tag_name().name() == "latin")).and_then(|l| l.attribute("typeface")).filter(|s| !s.is_empty()).map(String::from);
            if let Some(f) = latin("minorFont") { t.minor = f }
            if let Some(f) = latin("majorFont") { t.major = f }
        }
        t
    }
    fn font(&self, which: &str) -> String { if which.starts_with("major") { self.major.clone() } else { self.minor.clone() } }
}

struct Style { based: Option<String>, run: RunProps, ind: Ind }
struct Styles { all: HashMap<String, Style>, defaults: RunProps, default_para: Option<String> }
impl Styles {
    fn read(xml: Option<&str>, theme: &Theme) -> Styles {
        // Word's own defaults when a file has no styles: Times New Roman, 10 points.
        let mut s = Styles { all: HashMap::new(), defaults: RunProps { size: Some(20), font: Some("Times New Roman".into()), ..Default::default() }, default_para: None };
        let Some(d) = xml.and_then(|x| Document::parse(x).ok()) else { return s };
        let root = d.root_element();
        if let Some(r) = kid(root, "docDefaults").and_then(|n| kid(n, "rPrDefault")) { s.defaults = s.defaults.and(&RunProps::read(kid(r, "rPr"), theme)) }
        for st in kids(root, "style") {
            let Some(id) = st.attribute((W, "styleId")) else { continue };
            if st.attribute((W, "type")) == Some("paragraph") && matches!(st.attribute((W, "default")), Some("1" | "true" | "on")) { s.default_para = Some(id.into()) }
            let ppr = kid(st, "pPr");
            s.all.insert(id.into(), Style {
                based: val(kid(st, "basedOn"), "val").map(String::from),
                run: RunProps::read(kid(st, "rPr"), theme),
                ind: Ind::read(ppr.and_then(|p| kid(p, "ind"))),
            });
        }
        s
    }
    fn chain(&self, id: Option<&str>) -> Vec<&Style> {
        let mut v = vec![];
        let mut at = id.map(String::from);
        while let Some(i) = at.take() {
            let Some(st) = self.all.get(&i) else { break };
            v.push(st);
            if v.len() > 12 { break }
            at = st.based.clone();
        }
        v.reverse();
        v
    }
    fn run(&self, id: Option<&str>) -> RunProps { self.chain(id).iter().fold(RunProps::default(), |a, s| a.and(&s.run)) }
    fn ind(&self, id: Option<&str>) -> Ind { self.chain(id).iter().fold(Ind::default(), |a, s| a.and(s.ind)) }
}

/// The settings that decide a run's letter widths.
#[derive(Clone)]
struct Run { font: String, size: i64, bold: bool, italic: bool, caps: bool }

/* ---------------------------------------------------------------- tables */

/// One paragraph in a cell, measured. Words are the stretches Word won't break inside.
struct Para<'a, 'i> { node: Node<'a, 'i>, ppr: Option<Node<'a, 'i>>, direct_ind: Option<Node<'a, 'i>>, jc: Option<Node<'a, 'i>>, ind: (i64, i64, i64), words: Vec<(String, i64)> }

struct Ctx<'s> { styles: &'s Styles, theme: &'s Theme, faces: Faces }

fn para<'a, 'i>(p: Node<'a, 'i>, table_style: Option<&str>, cx: &mut Ctx) -> Para<'a, 'i> {
    let ppr = kid(p, "pPr");
    let pstyle = val(ppr.and_then(|n| kid(n, "pStyle")), "val").map(String::from).or(cx.styles.default_para.clone());
    let direct_ind = ppr.and_then(|n| kid(n, "ind"));
    let mut ind = cx.styles.ind(pstyle.as_deref()).and(Ind::read(direct_ind));
    // A numbered or bulleted paragraph is indented by its list, usually half an inch.
    if ppr.and_then(|n| kid(n, "numPr")).is_some() && ind.left.is_none() { ind.left = Some(360) }
    let base = cx.styles.defaults.and(&cx.styles.run(table_style)).and(&cx.styles.run(pstyle.as_deref()));
    let mut words: Vec<(String, i64)> = vec![];
    let mut cur = (String::new(), 0f64);
    let flush = |cur: &mut (String, f64), words: &mut Vec<(String, i64)>| { if !cur.0.is_empty() { let (w, n) = std::mem::take(cur); words.push((w, n.round() as i64)) } };
    // Runs of this paragraph only, not of a table or text box inside it.
    let runs = p.descendants().filter(|n| is(n, "r") && n.ancestors().find(|a| is(a, "p")) == Some(p));
    for r in runs {
        let rpr = kid(r, "rPr");
        let rs = val(rpr.and_then(|n| kid(n, "rStyle")), "val");
        let rp = base.and(&cx.styles.run(rs)).and(&RunProps::read(rpr, cx.theme));
        let run = Run { font: rp.font.clone().unwrap_or_else(|| "Times New Roman".into()), size: rp.size.unwrap_or(20), bold: rp.bold.unwrap_or(false), italic: rp.italic.unwrap_or(false), caps: rp.caps.unwrap_or(false) };
        for t in r.children().filter(|c| c.is_element()) {
            match t.tag_name().name() {
                "t" => for c in t.text().unwrap_or("").chars() {
                    if c.is_whitespace() || c == '\u{200b}' { flush(&mut cur, &mut words); continue }
                    let shown = if run.caps { c.to_uppercase().next().unwrap_or(c) } else { c };
                    cur.0.push(c);
                    cur.1 += cx.faces.width(shown, &run);
                    // Word may break a line after a hyphen or dash.
                    if matches!(c, '-' | '\u{2013}' | '\u{2014}') { flush(&mut cur, &mut words) }
                },
                "noBreakHyphen" => { cur.0.push('-'); cur.1 += cx.faces.width('-', &run) }
                "tab" | "br" | "cr" | "softHyphen" | "ptab" => flush(&mut cur, &mut words),
                _ => {}
            }
        }
    }
    flush(&mut cur, &mut words);
    Para { node: p, ppr, direct_ind, jc: ppr.and_then(|n| kid(n, "jc")), ind: (ind.left.unwrap_or(0), ind.right.unwrap_or(0), ind.first.unwrap_or(0)), words }
}

struct Cell<'a, 'i> { node: Node<'a, 'i>, col: usize, span: usize, width: Option<i64>, pad: i64, paras: Vec<Para<'a, 'i>> }
struct Table<'a, 'i> { node: Node<'a, 'i>, grid: Vec<(Node<'a, 'i>, i64)>, rows: Vec<Vec<Cell<'a, 'i>>> }

fn table<'a, 'i>(t: Node<'a, 'i>, cx: &mut Ctx) -> Table<'a, 'i> {
    let grid: Vec<_> = kid(t, "tblGrid").map(|g| kids(g, "gridCol").map(|c| (c, num(Some(c), "w").unwrap_or(0))).collect()).unwrap_or_default();
    let tpr = kid(t, "tblPr");
    let style = val(tpr.and_then(|p| kid(p, "tblStyle")), "val");
    let mar = tpr.and_then(|p| kid(p, "tblCellMar"));
    let mut rows = vec![];
    for tr in kids(t, "tr") {
        let rmar = kid(tr, "tblPrEx").and_then(|p| kid(p, "tblCellMar"));
        let mut col = num(kid(tr, "trPr").and_then(|p| kid(p, "gridBefore")), "val").unwrap_or(0).max(0) as usize;
        let mut row = vec![];
        // Cells can sit inside content controls and custom markup in a row.
        let tcs = tr.descendants().filter(|n| is(n, "tc") && n.ancestors().find(|a| is(a, "tr")) == Some(tr));
        for tc in tcs {
            let pr = kid(tc, "tcPr");
            let span = num(pr.and_then(|p| kid(p, "gridSpan")), "val").unwrap_or(1).max(1) as usize;
            let tcw = pr.and_then(|p| kid(p, "tcW")).filter(|w| w.attribute((W, "type")).is_none_or(|t| t == "dxa"));
            let grid_w: i64 = grid.iter().skip(col).take(span).map(|g| g.1).sum();
            let width = num(tcw, "w").filter(|w| *w > 0).or((grid_w > 0).then_some(grid_w));
            let cm = pr.and_then(|p| kid(p, "tcMar"));
            let padding = |a, b| side(cm, a, b).or(side(rmar, a, b)).or(side(mar, a, b)).unwrap_or(PAD);
            let pad = padding("left", "start") + padding("right", "end");
            let paras = tc.descendants().filter(|n| is(n, "p") && n.ancestors().find(|a| is(a, "tc")) == Some(tc)).map(|p| para(p, style, cx)).collect();
            row.push(Cell { node: tc, col, span, width, pad, paras });
            col += span;
        }
        rows.push(row);
    }
    Table { node: t, grid, rows }
}

/// The words in a cell that can't fit on a line of their own.
fn split_words(c: &Cell) -> Vec<String> {
    let Some(w) = c.width else { return vec![] };
    let room = w - c.pad;
    let mut v = vec![];
    for p in &c.paras {
        let (l, r, f) = p.ind;
        for (i, (word, n)) in p.words.iter().enumerate() {
            if *n > room - l - r - if i == 0 { f } else { 0 } { v.push(word.clone()) }
        }
    }
    v
}

fn heading(t: &Table, col: usize) -> String {
    let h = t.rows.first().and_then(|r| r.iter().find(|c| c.col == col)).map(|c| c.paras.iter().flat_map(|p| p.words.iter().map(|w| w.0.clone())).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    if h.is_empty() || h.chars().count() > 40 { format!("column {}", col + 1) } else { h }
}

fn squeezes_in(t: &Table) -> Vec<(usize, String)> {
    let mut v: Vec<(usize, String)> = vec![];
    for c in t.rows.iter().flatten() { for w in split_words(c) { if !v.iter().any(|x| x.0 == c.col && x.1 == w) { v.push((c.col, w)) } } }
    v
}

/* ---------------------------------------------------------------- pages */

/// Width between the margins of each section, and where each section ends in the file.
fn sections(d: &Document) -> Vec<(usize, i64)> {
    let mut v = vec![];
    for s in d.descendants().filter(|n| is(n, "sectPr") && n.parent().is_some_and(|p| is(&p, "pPr") || is(&p, "body"))) {
        let w = num(kid(s, "pgSz"), "w").unwrap_or(12240) - num(kid(s, "pgMar"), "left").unwrap_or(1440) - num(kid(s, "pgMar"), "right").unwrap_or(1440);
        let cols = kid(s, "cols");
        let n = num(cols, "num").unwrap_or(1).max(1);
        let w = if n > 1 { (w - num(cols, "space").unwrap_or(720) * (n - 1)) / n } else { w };
        v.push((s.range().end, w.max(1440)));
    }
    v
}

/// How wide a table may be: its page's text width, the cell it sits in, or what it already is inside a text box.
fn room_for(t: &Table, secs: &[(usize, i64)], page: i64) -> i64 {
    let now: i64 = t.grid.iter().map(|g| g.1).sum();
    for a in t.node.ancestors().skip(1) {
        if a.tag_name().name() == "txbxContent" { return now }
        if is(&a, "tc") {
            let pr = kid(a, "tcPr");
            let w = num(pr.and_then(|p| kid(p, "tcW")).filter(|w| w.attribute((W, "type")).is_none_or(|t| t == "dxa")), "w").unwrap_or(now);
            return (w - 2 * PAD).max(now.min(w));
        }
    }
    secs.iter().find(|s| s.0 >= t.node.range().end).map_or(page, |s| s.1)
}

/* ---------------------------------------------------------------- fixing */

/// Where each paragraph setting goes inside <w:pPr>, as Word requires.
const PPR_ORDER: &[&str] = &["pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl", "numPr", "suppressLineNumbers", "pBdr", "shd", "tabs", "suppressAutoHyphens", "kinsoku", "wordWrap", "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN", "bidi", "adjustRightInd", "snapToGrid", "spacing", "ind", "contextualSpacing", "mirrorIndents", "suppressOverlap", "jc", "textDirection", "textAlignment", "textboxTightWrap", "outlineLvl", "divId", "cnfStyle", "rPr", "sectPr", "pPrChange"];

struct Edits<'s> { src: &'s str, w: String, list: Vec<(usize, usize, usize, String)> }
impl Edits<'_> {
    fn replace(&mut self, n: Node, with: String) { let r = n.range(); let k = self.list.len(); self.list.push((r.start, r.end, k, with)) }
    fn insert(&mut self, at: usize, with: String) { let k = self.list.len(); self.list.push((at, at, k, with)) }
    /// Puts a paragraph setting in its place, making <w:pPr> if the paragraph has none.
    fn put(&mut self, p: &Para, name: &str, xml: String) {
        let Some(ppr) = p.ppr else {
            let s = p.node.range().start;
            let end = self.src[s..].find('>').map_or(s, |i| s + i + 1);
            let w = self.w.clone();
            return self.insert(end, format!("<{w}:pPr>{xml}</{w}:pPr>"));
        };
        let me = PPR_ORDER.iter().position(|x| *x == name).unwrap_or(PPR_ORDER.len());
        if let Some(next) = ppr.children().filter(|c| c.is_element()).find(|c| PPR_ORDER.iter().position(|x| *x == c.tag_name().name()).unwrap_or(PPR_ORDER.len()) > me) {
            return self.insert(next.range().start, xml);
        }
        let r = ppr.range();
        let tag = &self.src[r.clone()];
        if tag.ends_with("/>") {
            let w = self.w.clone();
            self.list.push((r.start, r.end, self.list.len(), format!("{}>{xml}</{w}:pPr>", tag[..tag.len() - 2].trim_end())));
        } else {
            let close = tag.rfind("</").map_or(r.end, |i| r.start + i);
            self.insert(close, xml);
        }
    }
    fn apply(mut self) -> String {
        // From the end of the file back, so earlier positions stay right; two inserts at one spot keep their order.
        self.list.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.cmp(&a.2)));
        let mut s = self.src.to_string();
        let mut last = usize::MAX;
        for (a, b, _, t) in self.list {
            if b > last { continue }
            s.replace_range(a..b, &t);
            last = a;
        }
        s
    }
}

fn fix_table(t: &Table, limit: i64, e: &mut Edits) {
    let w = e.w.clone();
    let n = t.grid.len();
    let mut need = vec![300i64; n];
    let mut wide: Vec<(usize, usize, i64)> = vec![];
    for c in t.rows.iter().flatten() {
        let pad = c.pad.max(2 * PAD);
        let mut most = 0;
        for p in &c.paras {
            // Indents standing in for centering go; the cell is centered for real.
            let (mut l, mut r, mut f) = (p.ind.0, p.ind.1, p.ind.2.max(0));
            if !p.words.is_empty() && (p.ind.1 > 0 || (p.ind.2 > 0 && p.ind.0 > 0)) {
                let flat = format!("<{w}:ind {w}:left=\"0\" {w}:right=\"0\" {w}:firstLine=\"0\"/>");
                let center = format!("<{w}:jc {w}:val=\"center\"/>");
                match (p.direct_ind, p.jc) {
                    (Some(i), Some(j)) => { e.replace(i, flat); e.replace(j, center) }
                    (Some(i), None) => { e.replace(i, flat); e.put(p, "jc", center) }
                    (None, Some(j)) => { e.put(p, "ind", flat); e.replace(j, center) }
                    // One insert, so a paragraph without settings gets both in one <w:pPr>.
                    (None, None) => e.put(p, "ind", flat + &center),
                }
                (l, r, f) = (0, 0, 0);
            }
            for (i, (_, x)) in p.words.iter().enumerate() { most = most.max(x + l + r + if i == 0 { f } else { 0 } + pad + SLACK) }
        }
        if c.col >= n { continue }
        if c.span == 1 { need[c.col] = need[c.col].max(most) } else { wide.push((c.col, c.span, most)) }
    }
    let mut cw: Vec<i64> = t.grid.iter().zip(&need).map(|(g, x)| g.1.max(*x)).collect();
    // A merged cell gets its extra room in its last column.
    for (c, s, most) in wide {
        let end = (c + s).min(n);
        if end <= c { continue }
        let have: i64 = cw[c..end].iter().sum();
        if most > have { cw[end - 1] += most - have; need[end - 1] = need[end - 1].max(cw[end - 1]) }
    }
    let mut over = cw.iter().sum::<i64>() - limit;
    while over > 0 {
        let Some((i, spare)) = cw.iter().zip(&need).map(|(a, b)| a - b).enumerate().max_by_key(|x| x.1) else { break };
        if spare <= 0 { break }
        let cut = spare.min(over);
        cw[i] -= cut;
        over -= cut;
    }
    for (g, x) in t.grid.iter().zip(&cw) { if g.1 != *x { e.replace(g.0, format!("<{w}:gridCol {w}:w=\"{x}\"/>")) } }
    for c in t.rows.iter().flatten() {
        let x: i64 = cw.iter().skip(c.col).take(c.span).sum();
        if x == 0 { continue }
        if let Some(tcw) = kid(c.node, "tcPr").and_then(|p| kid(p, "tcW")) { e.replace(tcw, format!("<{w}:tcW {w}:w=\"{x}\" {w}:type=\"dxa\"/>")) }
    }
    if let Some(tw) = kid(t.node, "tblPr").and_then(|p| kid(p, "tblW")) { e.replace(tw, format!("<{w}:tblW {w}:w=\"{}\" {w}:type=\"dxa\"/>", cw.iter().sum::<i64>())) }
}

/// The parts of a Word file that hold text: the body, headers, footers, footnotes and endnotes.
fn text_part(name: &str) -> bool {
    let Some(n) = name.strip_prefix("word/") else { return false };
    n == "document.xml" || n == "footnotes.xml" || n == "endnotes.xml" || ((n.starts_with("header") || n.starts_with("footer")) && n.ends_with(".xml") && !n.contains('/'))
}

/// Checks one part, and with `fix` returns it fixed. `page`: the text width of the file's first section.
fn part(xml: &str, cx: &mut Ctx, page: i64, fix: bool) -> (Vec<Squeeze>, Option<String>) {
    let Ok(d) = Document::parse(xml) else { return (vec![], None) };
    let secs = sections(&d);
    let mut found = vec![];
    let mut e = Edits { src: xml, w: d.root_element().lookup_prefix(W).unwrap_or("w").to_string(), list: vec![] };
    // Innermost tables first, so a table inside a cell is settled before its cell is measured.
    let mut all: Vec<Node> = d.descendants().filter(|n| is(n, "tbl")).collect();
    all.sort_by_key(|n| std::cmp::Reverse(n.ancestors().count()));
    for n in all {
        let t = table(n, cx);
        let bad = squeezes_in(&t);
        if bad.is_empty() || t.grid.is_empty() { continue }
        for (col, word) in bad { let s = Squeeze { column: heading(&t, col), word }; if !found.contains(&s) { found.push(s) } }
        if fix { fix_table(&t, room_for(&t, &secs, page), &mut e) }
    }
    let out = (fix && !e.list.is_empty()).then(|| e.apply());
    (found, out)
}

fn first_page_width(doc: &str) -> i64 {
    Document::parse(doc).ok().and_then(|d| sections(&d).first().map(|s| s.1)).unwrap_or(9360)
}

/// Words that a too-narrow table column splits, in a Word file's own XML.
#[cfg(test)]
pub fn squeezed_xml(doc: &str, styles: Option<&str>) -> Vec<Squeeze> {
    let theme = Theme::read(None);
    let st = Styles::read(styles, &theme);
    let mut cx = Ctx { styles: &st, theme: &theme, faces: Faces(HashMap::new()) };
    part(doc, &mut cx, first_page_width(doc), false).0
}

/// A copy of a Word file with its too-narrow table columns fixed, and what was wrong.
/// None when there is nothing to fix or the file can't be read; everything else in it is kept as it was.
pub fn fix_docx(raw: &[u8]) -> Option<(Vec<u8>, Vec<Squeeze>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(raw)).ok()?;
    let names: Vec<String> = z.file_names().filter(|n| text_part(n)).map(String::from).collect();
    let mut read = |n: &str| -> Option<String> { let mut s = String::new(); z.by_name(n).ok()?.take(256 << 20).read_to_string(&mut s).ok()?; Some(s) };
    let (doc, styles, theme) = (read("word/document.xml")?, read("word/styles.xml"), read("word/theme/theme1.xml"));
    let theme = Theme::read(theme.as_deref());
    let st = Styles::read(styles.as_deref(), &theme);
    let mut cx = Ctx { styles: &st, theme: &theme, faces: Faces(HashMap::new()) };
    let page = first_page_width(&doc);
    let mut fixed: HashMap<String, String> = HashMap::new();
    let mut bad = vec![];
    for n in names {
        let Some(x) = (if n == "word/document.xml" { Some(doc.clone()) } else { read(&n) }) else { continue };
        let (found, out) = part(&x, &mut cx, page, true);
        for s in found { if !bad.contains(&s) { bad.push(s) } }
        if let Some(o) = out { fixed.insert(n, o); }
    }
    if fixed.is_empty() { return None }
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let f = z.by_index_raw(i).ok()?;
        match fixed.get(f.name()) {
            Some(x) => {
                let name = f.name().to_string();
                drop(f);
                out.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).ok()?;
                std::io::Write::write_all(&mut out, x.as_bytes()).ok()?;
            }
            None => out.raw_copy_file(f).ok()?,
        }
    }
    Some((out.finish().ok()?.into_inner(), bad))
}

/// What to tell the person, such as: Widened the Status column in Cover.docx, where “Submitted” was splitting across two lines.
pub fn note(name: &str, bad: &[Squeeze]) -> String {
    let mut cols: Vec<&str> = vec![];
    for s in bad { if !cols.contains(&s.column.as_str()) { cols.push(&s.column) } }
    let mut words: Vec<String> = vec![];
    for s in bad { let w = format!("\u{201c}{}\u{201d}", s.word); if !words.contains(&w) { words.push(w) } }
    let list = |v: Vec<String>, more: usize| {
        let mut v = v;
        if more > 0 { v.push(format!("{more} more")) }
        match v.len() { 0 => String::new(), 1 => v[0].clone(), _ => format!("{} and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]) }
    };
    let (nc, nw) = (cols.len(), words.len());
    let names = if nc == 1 { format!("the {} column", cols[0]) } else { format!("{nc} table columns ({})", list(cols.iter().take(3).map(|c| c.to_string()).collect(), nc.saturating_sub(3))) };
    let shown = list(words.into_iter().take(3).collect(), nw.saturating_sub(3));
    format!("Widened {names} in {name}, where {shown} {} splitting across two lines. Your file wasn\u{2019}t changed.", if nw > 1 { "were" } else { "was" })
}
