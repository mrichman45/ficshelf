//! Finding the blanks on a flat form, and moving answers in and out of spreadsheets.
use crate::engine::*;
use crate::geom::*;
use crate::structure::{self, Field};
use anyhow::{anyhow, bail, Result};
use lopdf::{Document, Object};
use std::collections::BTreeMap;

pub struct Blank {
    pub area: Rect,
    pub kind: Field,
    pub name: String,
}
/// Places on a page that look meant for filling in.
pub fn blanks(d: &Pdf, i: usize) -> Result<Vec<Blank>> {
    let chars = d.chars(i)?;
    let (pw, _) = d.page_size(i);
    let taken: Vec<Rect> = d.annots(i)?.iter().filter(|a| a.subtype == AN_WIDGET).map(|a| a.rect).collect();
    let ink: Vec<&Ch> = chars.iter().filter(|c| !c.c.is_whitespace() && !c.c.is_control() && !matches!(c.c, '_' | '☐' | '□' | '\u{f0a8}' | '\u{f06f}')).collect();
    let mid = |r: &Rect| pt((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.);
    let words_in = |r: &Rect| ink.iter().any(|c| r.contains(mid(&c.r)));
    let mut out: Vec<(Rect, Field)> = vec![];
    // ____ typed as letters
    let mut run: Option<Rect> = None;
    for c in chars.iter().map(Some).chain([None]) {
        match (c.filter(|c| c.c == '_'), &mut run) {
            (Some(c), Some(r)) if c.r.x0 - r.x1 < 4. && (c.r.y1 - r.y1).abs() < 2. => *r = r.union(&c.r),
            (c, _) => {
                if let Some(r) = run.take().filter(|r| r.w() > 24.) {
                    out.push((Rect::new(r.x0, r.y0.min(r.y1 - 13.), r.x1, r.y1), Field::Text));
                }
                run = c.map(|c| c.r);
            }
        }
    }
    for c in chars.iter().filter(|c| matches!(c.c, '☐' | '□' | '\u{f0a8}' | '\u{f06f}')) {
        let m = mid(&c.r);
        let s = c.r.w().min(c.r.h()).clamp(7., 16.) / 2.;
        out.push((Rect::new(m.x - s, m.y - s, m.x + s, m.y + s), Field::Check));
    }
    // --- drawn rules and boxes
    let shapes = d.plain_shapes(i)?;
    let upright: Vec<&Rect> = shapes.iter().filter(|r| r.w() < 2.5 && r.h() > 6.).collect();
    for r in &shapes {
        if r.h() < 2.5 && r.w() > 36. && r.w() < pw * 0.88 {
            let room = Rect::new(r.x0, r.y0 - 13., r.x1, r.y0 - 1.);
            let end = |x: f64| upright.iter().any(|u| (u.x0 - x).abs() < 3. && u.y0 < r.y1 + 1. && u.y1 > r.y0 - 1.);
            // Underlined words and table grids are not blanks.
            if !words_in(&room) && !end(r.x0) && !end(r.x1) {
                out.push((room, Field::Text));
            }
        } else if (6. ..=18.).contains(&r.w()) && (6. ..=18.).contains(&r.h()) && (r.w() - r.h()).abs() < 2.5 && !words_in(r) {
            out.push((*r, Field::Check));
        } else if r.w() > 36. && r.w() < pw * 0.95 && (11. ..=160.).contains(&r.h()) && !words_in(r) && !shapes.iter().any(|s| s != r && s.w() > 4. && s.h() > 4. && r.grow(0.5).contains(pt(s.x0, s.y0)) && r.grow(0.5).contains(pt(s.x1, s.y1))) {
            out.push((r.grow(-1.), if r.h() > 32. { Field::Multiline } else { Field::Text }));
        }
    }
    let over = |a: &Rect, b: &Rect| a.x0 < b.x1 - 1. && a.x1 > b.x0 + 1. && a.y0 < b.y1 - 1. && a.y1 > b.y0 + 1.;
    let mut keep: Vec<(Rect, Field)> = vec![];
    for o in out {
        if !taken.iter().any(|t| over(t, &o.0)) && !keep.iter().any(|k| over(&k.0, &o.0)) {
            keep.push(o);
        }
    }
    Ok(keep.into_iter().map(|(area, kind)| {
        // A checkbox is usually named by what follows it, a blank by what comes before.
        let line: Vec<&&Ch> = ink.iter().filter(|c| mid(&c.r).y > area.y1 - area.h().min(15.) - 3. && mid(&c.r).y < area.y1 + 3.).collect();
        let side = |right: bool| {
            let mut v: Vec<&&&Ch> = line.iter().filter(|c| if right { c.r.x0 >= area.x1 - 1. } else { c.r.x1 <= area.x0 + 1. }).collect();
            v.sort_by(|a, b| a.r.x0.total_cmp(&b.r.x0));
            if !right { v.reverse(); }
            let (mut s, mut x) = (vec![], if right { area.x1 } else { area.x0 });
            for c in v {
                let gap = if right { c.r.x0 - x } else { x - c.r.x1 };
                if gap > 28. || s.len() > 34 { break; }
                if gap > c.r.h() * 0.18 && !s.is_empty() { s.push(' '); }
                s.push(c.c);
                x = if right { c.r.x1 } else { c.r.x0 };
            }
            if !right { s.reverse(); }
            s.into_iter().collect::<String>().trim_matches([':', ' ', '.', '(', ')']).to_string()
        };
        let name = if kind == Field::Check { side(true) } else { side(false) };
        Blank { area, kind, name: name.replace('.', "") }
    }).collect())
}

pub fn read_csv(s: &str) -> Vec<Vec<String>> {
    let s = s.trim_start_matches('\u{feff}');
    let first = s.lines().next().unwrap_or("");
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| first.matches(*c).count()).unwrap();
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if quoted && it.peek() == Some(&'"') => { it.next(); cell.push('"'); }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            '\r' if !quoted => {}
            '\n' if !quoted => { row.push(std::mem::take(&mut cell)); rows.push(std::mem::take(&mut row)); }
            c if c == sep && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() { row.push(cell); rows.push(row); }
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    rows
}
pub fn csv_cell(s: &str) -> String {
    // Spreadsheets run cells that start like a formula; plain numbers are safe.
    let s = if s.starts_with(['=', '+', '-', '@']) && s.parse::<f64>().is_err() { format!("'{s}") } else { s.to_string() };
    if s.contains(['"', ',', ';', '\n', '\r', '\t']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

/// Put answers into fields by name. Returns names that the form doesn't have.
pub fn fill(doc: &mut Document, v: &BTreeMap<String, String>) -> Result<Vec<String>> {
    let unknown = put(doc, v)?;
    structure::recalc(doc, &mut Default::default(), None)?;
    Ok(unknown)
}
pub fn put(doc: &mut Document, v: &BTreeMap<String, String>) -> Result<Vec<String>> {
    let all = structure::fields(doc);
    if all.is_empty() {
        bail!("That PDF has no form fields.");
    }
    let mut unknown = vec![];
    for (name, value) in v {
        let Some(f) = all.iter().find(|f| f.name == *name) else { unknown.push(name.clone()); continue };
        if f.kind != b"Btn" {
            structure::put_text(doc, f.id, value, f.flags)?;
            continue;
        }
        let d = doc.get_dictionary(f.id)?.clone();
        let boxes: Vec<_> = d.get(b"Kids").and_then(|k| doc.dereference(k)).and_then(|k| k.1.as_array()).map(|k| k.iter().filter_map(|k| k.as_reference().ok()).collect()).unwrap_or(vec![f.id]);
        let low = value.trim().to_lowercase();
        let radio = f.flags & (1 << 15) != 0;
        let mut chosen = None;
        for b in boxes {
            let w = doc.get_dictionary(b)?;
            let states: Vec<Vec<u8>> = w.get(b"AP").and_then(|a| doc.dereference(a)).and_then(|a| a.1.as_dict()).and_then(|a| a.get(b"N")).and_then(|n| doc.dereference(n)).and_then(|n| n.1.as_dict()).map(|n| n.iter().map(|x| x.0.clone()).filter(|k| k != b"Off").collect()).unwrap_or_default();
            let on = states.iter().find(|s| String::from_utf8_lossy(s).to_lowercase() == low).or(if !radio && matches!(low.as_str(), "yes" | "y" | "x" | "true" | "1" | "on") { states.first() } else { None }).cloned();
            if on.is_some() { chosen = on.clone(); }
            doc.get_object_mut(b)?.as_dict_mut()?.set("AS", Object::Name(on.unwrap_or(b"Off".to_vec())));
        }
        doc.get_object_mut(f.id)?.as_dict_mut()?.set("V", Object::Name(chosen.unwrap_or(b"Off".to_vec())));
    }
    Ok(unknown)
}
/// One row per file, one column per field.
pub fn table(files: &[(String, Document)]) -> Result<Vec<u8>> {
    let all: Vec<_> = files.iter().map(|(n, d)| (n, structure::fields(d))).collect();
    let mut cols: Vec<&String> = vec![];
    for (_, f) in &all {
        for f in f.iter().filter(|f| f.kind != b"Sig" && f.flags & (1 << 16) == 0) {
            if !cols.contains(&&f.name) { cols.push(&f.name); }
        }
    }
    if cols.is_empty() {
        return Err(anyhow!("There are no form fields in there."));
    }
    let line = |v: Vec<String>| v.join(",") + "\r\n";
    let mut s = String::from("\u{feff}") + &line([csv_cell("File")].into_iter().chain(cols.iter().map(|c| csv_cell(c))).collect());
    for (n, f) in &all {
        s += &line([csv_cell(n)].into_iter().chain(cols.iter().map(|c| f.iter().find(|f| f.name == **c).map(|f| csv_cell(if f.kind == b"Btn" && f.value == "Off" { "" } else { &f.value })).unwrap_or_default())).collect());
    }
    Ok(s.into_bytes())
}
