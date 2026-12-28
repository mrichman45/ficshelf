//! Tables in Word files whose columns are too narrow for their words. Word, LibreOffice and
//! Pagewright all split such a word across two lines ("Sub" / "mitted"), so the PDF comes out
//! the same way. Pagewright converts a fixed copy instead; the person's file is not changed.
//!
//! Files converted from a PDF often "center" a cell with a left indent, a right indent and a
//! first-line indent instead of real centering, which leaves a narrow column almost no room.

use roxmltree::{Document, Node};
use std::{collections::HashMap, io::Read};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// Word's own cell padding when a document doesn't set one.
const PAD: i64 = 108;

#[derive(Debug, Clone, PartialEq)]
pub struct Squeeze { pub column: String, pub word: String }

fn kid<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> { n.children().find(|c| c.is_element() && c.tag_name().name() == name && c.tag_name().namespace() == Some(W)) }
fn kids<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> { n.children().filter(move |c| c.is_element() && c.tag_name().name() == name && c.tag_name().namespace() == Some(W)) }
fn num(n: Option<Node>, a: &str) -> Option<i64> { n?.attribute((W, a))?.parse::<f64>().ok().map(|f| f as i64) }
fn side(n: Option<Node>, a: &str, b: &str) -> Option<i64> { n.and_then(|n| kid(n, a).or_else(|| kid(n, b))).and_then(|m| num(Some(m), "w")) }

/// Width of a word in thousandths of an em, from Times New Roman's widths.
fn em(word: &str) -> i64 {
    word.chars().map(|c| match c {
        ' ' | ',' | '.' => 250, 'i' | 'j' | 'l' | 't' | '/' | ':' | ';' | '\\' => 278,
        'f' | 'r' | '-' | '(' | ')' | '[' | ']' | 'I' | '\'' | '!' => 333, 's' => 389, 'J' => 389,
        'a' | 'c' | 'e' | 'z' | '?' => 444, 'm' => 778, 'w' => 722,
        'E' | 'L' | 'T' | 'Z' => 611, 'F' | 'P' | 'S' => 556, 'B' | 'C' | 'R' => 667, 'M' => 889, 'W' => 944,
        'A'..='Z' => 722, '%' => 833, '&' => 778, '@' => 921, '#' | '$' | '_' => 500, '+' | '<' | '=' | '>' => 564,
        _ => 500,
    }).sum()
}

/// What the font is, roughly: wider sans fonts need more room than Times.
fn scale(font: &str) -> f64 {
    let f = font.to_lowercase();
    if ["arial", "helvetica", "verdana", "tahoma", "segoe", "liberation sans"].iter().any(|x| f.contains(x)) { 1.12 } else { 1.0 }
}

/// Font size (half-points) and font name for each paragraph style, and for the document as a whole.
struct Styles { size: HashMap<String, i64>, font: HashMap<String, String>, size0: i64, font0: String }
impl Styles {
    fn read(xml: Option<&str>) -> Styles {
        let mut s = Styles { size: HashMap::new(), font: HashMap::new(), size0: 24, font0: "Times New Roman".into() };
        let Some(d) = xml.and_then(|x| Document::parse(x).ok()) else { return s };
        let root = d.root_element();
        if let Some(r) = kid(root, "docDefaults").and_then(|n| kid(n, "rPrDefault")).and_then(|n| kid(n, "rPr")) {
            if let Some(v) = num(kid(r, "sz"), "val") { s.size0 = v }
            if let Some(f) = kid(r, "rFonts").and_then(|f| f.attribute((W, "ascii"))) { s.font0 = f.into() }
        }
        let mut based = HashMap::new();
        for st in kids(root, "style") {
            let Some(id) = st.attribute((W, "styleId")) else { continue };
            if let Some(b) = kid(st, "basedOn").and_then(|b| b.attribute((W, "val"))) { based.insert(id.to_string(), b.to_string()); }
            if let Some(r) = kid(st, "rPr") {
                if let Some(v) = num(kid(r, "sz"), "val") { s.size.insert(id.into(), v); }
                if let Some(f) = kid(r, "rFonts").and_then(|f| f.attribute((W, "ascii"))) { s.font.insert(id.into(), f.into()); }
            }
        }
        // Styles take what they don't set from the style they're based on.
        for _ in 0..8 {
            for (id, b) in &based {
                if !s.size.contains_key(id) { if let Some(v) = s.size.get(b).copied() { s.size.insert(id.clone(), v); } }
                if !s.font.contains_key(id) { if let Some(v) = s.font.get(b).cloned() { s.font.insert(id.clone(), v); } }
            }
        }
        s
    }
}

/// One paragraph in a cell, measured.
struct Para<'a, 'i> { ind: Option<Node<'a, 'i>>, jc: Option<Node<'a, 'i>>, left: i64, right: i64, first: i64, words: Vec<(String, i64)> }

fn para<'a, 'i>(p: Node<'a, 'i>, st: &Styles) -> Para<'a, 'i> {
    let ppr = kid(p, "pPr");
    let style = ppr.and_then(|n| kid(n, "pStyle")).and_then(|n| n.attribute((W, "val"))).unwrap_or("Normal");
    let ind = ppr.and_then(|n| kid(n, "ind"));
    let (left, right) = (num(ind, "left").or(num(ind, "start")).unwrap_or(0), num(ind, "right").or(num(ind, "end")).unwrap_or(0));
    let first = num(ind, "firstLine").unwrap_or(0) - num(ind, "hanging").unwrap_or(0);
    let (mut size, mut font) = (st.size.get(style).copied().unwrap_or(st.size0), st.font.get(style).cloned().unwrap_or(st.font0.clone()));
    let mut text = String::new();
    for r in p.descendants().filter(|n| n.tag_name().name() == "r" && n.tag_name().namespace() == Some(W)) {
        if let Some(rp) = kid(r, "rPr") {
            if let Some(v) = num(kid(rp, "sz"), "val") { size = v }
            if let Some(f) = kid(rp, "rFonts").and_then(|f| f.attribute((W, "ascii"))) { font = f.into() }
        }
        for t in r.children() { match t.tag_name().name() { "t" => text.push_str(t.text().unwrap_or("")), "tab" | "br" => text.push(' '), _ => {} } }
    }
    // Half-points times twenty, halved: one em in twips is size * 10.
    let words = text.split_whitespace().map(|w| (w.to_string(), (em(w) as f64 * size as f64 * 10.0 * scale(&font) / 1000.0).ceil() as i64)).collect();
    Para { ind, jc: ppr.and_then(|n| kid(n, "jc")), left, right, first, words }
}

struct Cell<'a, 'i> { node: Node<'a, 'i>, col: usize, span: usize, width: Option<i64>, room: i64, paras: Vec<Para<'a, 'i>> }
struct Table<'a, 'i> { node: Node<'a, 'i>, grid: Vec<(Node<'a, 'i>, i64)>, rows: Vec<Vec<Cell<'a, 'i>>> }

fn tables<'a, 'i>(d: &'a Document<'i>, st: &Styles) -> Vec<Table<'a, 'i>> {
    let mut out = vec![];
    for t in d.descendants().filter(|n| n.tag_name().name() == "tbl" && n.tag_name().namespace() == Some(W)) {
        let grid: Vec<_> = kid(t, "tblGrid").map(|g| kids(g, "gridCol").map(|c| (c, num(Some(c), "w").unwrap_or(0))).collect()).unwrap_or_default();
        let mar = kid(t, "tblPr").and_then(|p| kid(p, "tblCellMar"));
        let mut rows = vec![];
        for tr in kids(t, "tr") {
            let rmar = kid(tr, "tblPrEx").and_then(|p| kid(p, "tblCellMar"));
            let mut col = num(kid(tr, "trPr").and_then(|p| kid(p, "gridBefore")), "val").unwrap_or(0) as usize;
            let mut row = vec![];
            for tc in kids(tr, "tc") {
                let pr = kid(tc, "tcPr");
                let span = num(pr.and_then(|p| kid(p, "gridSpan")), "val").unwrap_or(1).max(1) as usize;
                let tcw = pr.and_then(|p| kid(p, "tcW")).filter(|w| w.attribute((W, "type")).is_none_or(|t| t == "dxa"));
                let grid_w: i64 = grid.iter().skip(col).take(span).map(|g| g.1).sum();
                let width = num(tcw, "w").filter(|w| *w > 0).or((grid_w > 0).then_some(grid_w));
                let cm = pr.and_then(|p| kid(p, "tcMar"));
                let pad = |a, b| side(cm, a, b).or(side(rmar, a, b)).or(side(mar, a, b)).unwrap_or(PAD);
                let room = width.unwrap_or(0) - pad("left", "start") - pad("right", "end");
                let paras = tc.descendants().filter(|n| n.tag_name().name() == "p" && n.tag_name().namespace() == Some(W) && n.ancestors().find(|a| a.tag_name().name() == "tc") == Some(tc)).map(|p| para(p, st)).collect();
                row.push(Cell { node: tc, col, span, width, room, paras });
                col += span;
            }
            rows.push(row);
        }
        out.push(Table { node: t, grid, rows });
    }
    out
}

/// The words in a cell that can't fit on a line of their own.
fn split_words(c: &Cell) -> Vec<String> {
    if c.width.is_none() { return vec![] }
    let mut v = vec![];
    for p in &c.paras {
        for (i, (w, n)) in p.words.iter().enumerate() {
            let line = c.room - p.left - p.right - if i == 0 { p.first } else { 0 };
            if *n > line { v.push(w.clone()) }
        }
    }
    v
}

fn heading(t: &Table, col: usize) -> String {
    t.rows.first().and_then(|r| r.iter().find(|c| c.col == col)).map(|c| c.paras.iter().flat_map(|p| p.words.iter().map(|w| w.0.clone())).collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("column {}", col + 1))
}

fn squeezes_in(t: &Table) -> Vec<(usize, String)> {
    let mut v: Vec<(usize, String)> = vec![];
    for c in t.rows.iter().flatten() { for w in split_words(c) { if !v.iter().any(|x| x.0 == c.col && x.1 == w) { v.push((c.col, w)) } } }
    v
}

pub fn squeezed_xml(doc: &str, styles: Option<&str>) -> Vec<Squeeze> {
    let st = Styles::read(styles);
    let Ok(d) = Document::parse(doc) else { return vec![] };
    let mut v = vec![];
    for t in tables(&d, &st) { for (col, word) in squeezes_in(&t) { let s = Squeeze { column: heading(&t, col), word }; if !v.contains(&s) { v.push(s) } } }
    v
}

/// The fixed document.xml, or None when nothing needs fixing.
pub fn fix_xml(doc: &str, styles: Option<&str>) -> Option<String> {
    let st = Styles::read(styles);
    let d = Document::parse(doc).ok()?;
    let w = d.root_element().lookup_prefix(W).unwrap_or("w").to_string();
    let body = kid(d.root_element(), "body");
    let sect = body.and_then(|b| kid(b, "sectPr"));
    let text_width = num(sect.and_then(|s| kid(s, "pgSz")), "w").map(|pw| pw - num(sect.and_then(|s| kid(s, "pgMar")), "left").unwrap_or(1440) - num(sect.and_then(|s| kid(s, "pgMar")), "right").unwrap_or(1440));
    let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];

    for t in tables(&d, &st) {
        let bad = squeezes_in(&t);
        if bad.is_empty() || t.grid.is_empty() { continue }
        let mut need = vec![300i64; t.grid.len()];
        for c in t.rows.iter().flatten() {
            for p in &c.paras {
                // Indents standing in for centering go; the cell is centered for real.
                let (mut l, mut r, mut f) = (p.left, p.right, p.first.max(0));
                if p.right > 0 || (p.first > 0 && p.left > 0) {
                    if let Some(i) = p.ind { edits.push((i.range(), format!("<{w}:jc {w}:val=\"center\"/>"))) }
                    if let Some(j) = p.jc { edits.push((j.range(), String::new())) }
                    (l, r, f) = (0, 0, 0);
                }
                if c.span == 1 && c.col < need.len() {
                    // Some programs pad cells even when the document says not to, so leave room for Word's usual padding.
                    let pad = (c.width.unwrap_or(0) - c.room).max(2 * PAD);
                    for (i, (_, n)) in p.words.iter().enumerate() { need[c.col] = need[c.col].max(n + l + r + if i == 0 { f } else { 0 } + pad + 40) }
                }
            }
        }
        let mut cw: Vec<i64> = t.grid.iter().zip(&need).map(|(g, n)| g.1.max(*n)).collect();
        // Keep the table inside the page margins, taking room from the columns that have the most to spare.
        if let Some(tw) = text_width {
            let mut over = cw.iter().sum::<i64>() - tw;
            while over > 0 {
                let Some((i, spare)) = cw.iter().zip(&need).map(|(a, b)| a - b).enumerate().max_by_key(|x| x.1) else { break };
                if spare <= 0 { break }
                let cut = spare.min(over);
                cw[i] -= cut; over -= cut;
            }
        }
        for (g, n) in t.grid.iter().zip(&cw) { if g.1 != *n { edits.push((g.0.range(), format!("<{w}:gridCol {w}:w=\"{n}\"/>"))) } }
        for c in t.rows.iter().flatten() {
            let n: i64 = cw.iter().skip(c.col).take(c.span).sum();
            if let Some(tcw) = kid(c.node, "tcPr").and_then(|p| kid(p, "tcW")) { edits.push((tcw.range(), format!("<{w}:tcW {w}:w=\"{n}\" {w}:type=\"dxa\"/>"))) }
        }
        if let Some(tw) = kid(t.node, "tblPr").and_then(|p| kid(p, "tblW")) { edits.push((tw.range(), format!("<{w}:tblW {w}:w=\"{}\" {w}:type=\"dxa\"/>", cw.iter().sum::<i64>()))) }
    }
    if edits.is_empty() { return None }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
    edits.dedup_by_key(|e| e.0.start);
    let mut s = doc.to_string();
    for (r, t) in edits { s.replace_range(r, &t) }
    Some(s)
}

/// A copy of a Word file with its too-narrow table columns fixed, and what was wrong.
/// None when there is nothing to fix or the file can't be read; everything else in it is kept as it was.
pub fn fix_docx(raw: &[u8]) -> Option<(Vec<u8>, Vec<Squeeze>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(raw)).ok()?;
    let mut read = |n: &str| -> Option<String> { let mut s = String::new(); z.by_name(n).ok()?.take(64 << 20).read_to_string(&mut s).ok()?; Some(s) };
    let (doc, styles) = (read("word/document.xml")?, read("word/styles.xml"));
    let bad = squeezed_xml(&doc, styles.as_deref());
    if bad.is_empty() { return None }
    let new = fix_xml(&doc, styles.as_deref())?;
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let f = z.by_index_raw(i).ok()?;
        if f.name() == "word/document.xml" {
            drop(f);
            out.start_file("word/document.xml", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).ok()?;
            std::io::Write::write_all(&mut out, new.as_bytes()).ok()?;
        } else {
            out.raw_copy_file(f).ok()?;
        }
    }
    Some((out.finish().ok()?.into_inner(), bad))
}

/// What to tell the person, such as: Widened the Status column in Cover.docx, where "Submitted" was splitting across two lines.
pub fn note(name: &str, bad: &[Squeeze]) -> String {
    let mut cols: Vec<(&str, Vec<String>)> = vec![];
    for s in bad { let w = format!("\u{201c}{}\u{201d}", s.word); match cols.iter_mut().find(|c| c.0 == s.column) { Some(c) => { if c.1.len() < 3 { c.1.push(w) } } None => cols.push((&s.column, vec![w])) } }
    let list = |v: Vec<String>| match v.len() { 1 => v[0].clone(), _ => format!("{} and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]) };
    let names = list(cols.iter().map(|c| format!("the {} column", c.0)).collect());
    let words = list(cols.into_iter().flat_map(|c| c.1).collect());
    format!("Widened {names} in {name}, where {words} {} splitting across two lines. Your Word file wasn\u{2019}t changed.", if words.contains(" and ") { "were" } else { "was" })
}
