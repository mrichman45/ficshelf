//! Things that live in the file around the pages: form fields, links, bookmarks,
//! attachments and document properties.
use crate::geom::*;
use anyhow::{anyhow, bail, Result};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

pub fn text(s: &str) -> Object {
    if s.is_ascii() {
        return Object::String(s.as_bytes().to_vec(), StringFormat::Literal);
    }
    Object::String([0xFE, 0xFF].into_iter().chain(s.encode_utf16().flat_map(|u| u.to_be_bytes())).collect(), StringFormat::Hexadecimal)
}
pub fn untext(o: &Object) -> String {
    match o {
        Object::String(b, _) if b.starts_with(&[0xFE, 0xFF]) => String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        Object::String(b, _) => String::from_utf8(b.clone()).unwrap_or_else(|_| b.iter().map(|c| *c as char).collect()),
        _ => String::new(),
    }
}
fn rect(r: &Rect) -> Object {
    Object::Array([r.x0, r.y0, r.x1, r.y1].iter().map(|v| Object::Real(*v as f32)).collect())
}
fn page_id(doc: &Document, i: usize) -> Result<ObjectId> {
    doc.get_pages().get(&(i as u32 + 1)).copied().ok_or_else(|| anyhow!("Page {} is missing.", i + 1))
}
pub fn dict<'a>(doc: &'a Document, d: &'a Dictionary, k: &[u8]) -> Option<&'a Dictionary> {
    doc.dereference(d.get(k).ok()?).ok()?.1.as_dict().ok()
}
fn add_annot(doc: &mut Document, i: usize, a: Dictionary) -> Result<ObjectId> {
    let pid = page_id(doc, i)?;
    let id = doc.add_object(a);
    let old = doc.get_dictionary(pid)?.get(b"Annots").cloned();
    let mut list = match old {
        Ok(o) => doc.dereference(&o)?.1.as_array().cloned().unwrap_or_default(),
        Err(_) => vec![],
    };
    list.push(id.into());
    doc.get_object_mut(pid)?.as_dict_mut()?.set("Annots", list);
    Ok(id)
}
/// Make a catalog entry a separate, editable object and return its id.
pub fn catalog_part(doc: &mut Document, k: &str, empty: Dictionary) -> Result<ObjectId> {
    let cur = doc.catalog()?.get(k.as_bytes()).cloned();
    if let Ok(Object::Reference(r)) = cur {
        if doc.get_dictionary(r).is_ok() {
            return Ok(r);
        }
    }
    let d = match cur {
        Ok(Object::Dictionary(d)) => d,
        _ => empty,
    };
    let id = doc.add_object(d);
    doc.catalog_mut()?.set(k, id);
    Ok(id)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Field {
    Text,
    Multiline,
    Check,
    Choice,
    /// A place for someone's digital signature
    Sign,
    /// One button of a group: fields drawn with the same name belong together
    Radio,
}
#[derive(Clone, Copy, Default)]
pub struct Rules<'a> {
    pub required: bool,
    /// SUM, PRD, AVG, MIN or MAX of other fields
    pub calc: Option<(&'a str, &'a [String])>,
    /// Acrobat offers a calendar for these
    pub date: bool,
}
/// `r` is in page space. For a radio button, `options` holds its choice.
pub fn add_field(doc: &mut Document, i: usize, r: &Rect, kind: Field, name: &str, options: &[String], rules: Rules) -> Result<()> {
    let form = catalog_part(doc, "AcroForm", dictionary! { "Fields" => Vec::<Object>::new() })?;
    let mut fields = match doc.get_dictionary(form)?.get(b"Fields").cloned() {
        Ok(f) => doc.dereference(&f)?.1.as_array().cloned().unwrap_or_default(),
        Err(_) => vec![],
    };
    let taken: Vec<String> = fields.iter().filter_map(|f| doc.dereference(f).ok()?.1.as_dict().ok()?.get(b"T").ok().map(untext)).collect();
    let base = if name.trim().is_empty() { match kind { Field::Check => "Checkbox", Field::Choice => "List", Field::Sign => "Signature", Field::Radio => "Choice", _ => "Text" } } else { name.trim() };
    let group = fields.iter().filter_map(|f| f.as_reference().ok()).find(|f| kind == Field::Radio && doc.get_dictionary(*f).is_ok_and(|d| d.get(b"T").map(untext).is_ok_and(|t| t == base) && d.get(b"Ff").and_then(|f| f.as_i64()).unwrap_or(0) & (1 << 15) != 0));
    let name = (1..).map(|n| if n == 1 { base.to_string() } else { format!("{base} {n}") }).find(|n| !taken.contains(n)).unwrap();
    // Fonts the viewer needs to draw answers
    let helv = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let zadb = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "ZapfDingbats" });
    let fd = doc.get_dictionary(form)?;
    let mut dr = dict(doc, fd, b"DR").cloned().unwrap_or_default();
    let mut fonts = dict(doc, &dr, b"Font").cloned().unwrap_or_default();
    if !fonts.has(b"Helv") {
        fonts.set("Helv", helv);
    }
    if !fonts.has(b"ZaDb") {
        fonts.set("ZaDb", zadb);
    }
    dr.set("Font", fonts);
    let (w, h) = (r.w(), r.h());
    let frame = format!("0.55 0.6 0.65 RG 1 w 0.5 0.5 {:.2} {:.2} re S", w - 1., h - 1.);
    let ap = |doc: &mut Document, body: String| {
        doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), Object::Real(w as f32), Object::Real(h as f32)],
            "Resources" => dictionary! { "Font" => dictionary! { "ZaDb" => zadb, "Helv" => helv } } }, body.into_bytes()))
    };
    let mut f = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "T" => text(&name), "F" => 4, "Rect" => rect(r), "P" => page_id(doc, i)?,
        "MK" => dictionary! { "BC" => vec![Object::Real(0.55), Object::Real(0.6), Object::Real(0.65)] }, "BS" => dictionary! { "W" => 1, "S" => "S" } };
    let size = (h * 0.62).clamp(6., 12.);
    match kind {
        Field::Check => {
            let z = w.min(h) * 0.8;
            let on = ap(doc, format!("{frame} q BT /ZaDb {z:.2} Tf 0 g {:.2} {:.2} Td (4) Tj ET Q", (w - z * 0.85) / 2., (h - z * 0.7) / 2.));
            let off = ap(doc, frame);
            f.set("FT", "Btn");
            f.set("V", "Off");
            f.set("AS", "Off");
            f.set("DA", text("/ZaDb 0 Tf 0 g"));
            f.set("AP", dictionary! { "N" => dictionary! { "Yes" => on, "Off" => off } });
        }
        Field::Sign => {
            f.set("FT", "Sig");
            f.remove(b"BS");
            let n = ap(doc, format!("q 0.95 0.97 1 rg 0 0 {w:.2} {h:.2} re f Q {frame} BT /Helv {size:.1} Tf 0.45 0.5 0.55 rg 5 {:.2} Td (Sign here) Tj ET", (h - size * 0.7) / 2.));
            f.set("AP", dictionary! { "N" => n });
        }
        Field::Radio => {
            let z = w.min(h) - 1.5;
            let ring = |z: f64| {
                let (cx, cy, q, k) = (w / 2., h / 2., z / 2., z / 2. * 0.5523);
                format!("{:.2} {cy:.2} m {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {cy:.2} c {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {cy:.2} c ",
                    cx + q, cx + q, cy + k, cx + k, cy + q, cy + q, cx - k, cy + q, cx - q, cy + k, cx - q, cx - q, cy - k, cx - k, cy - q, cy - q, cx + k, cy - q, cx + q, cy - k, cx + q)
            };
            let edge = format!("0.55 0.6 0.65 RG 1 w {}s", ring(z));
            let on = ap(doc, format!("{edge} 0 g {}f", ring(z * 0.5)));
            let off = ap(doc, edge);
            let kids = group.and_then(|g| doc.get_dictionary(g).ok()?.get(b"Kids").ok()?.as_array().ok().cloned()).unwrap_or_default();
            let want: String = options.first().map(|o| o.trim()).unwrap_or("").chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
            let used: Vec<Vec<u8>> = kids.iter().filter_map(|k| Some(doc.get_dictionary(k.as_reference().ok()?).ok()?.get(b"AP").ok()?.as_dict().ok()?.get(b"N").ok()?.as_dict().ok()?.iter().map(|x| x.0.clone()).collect::<Vec<_>>())).flatten().collect();
            let want = if want.is_empty() || want == "Off" { format!("Choice{}", kids.len() + 1) } else { want };
            let value = (1..).map(|n| if n == 1 { want.clone() } else { format!("{want}_{n}") }).find(|v| !used.contains(&v.as_bytes().to_vec())).unwrap();
            let mut states = dictionary! { "Off" => off };
            states.set(value, on);
            f.remove(b"T");
            f.set("AS", "Off");
            f.set("AP", dictionary! { "N" => states });
            f.set("MK", dictionary! { "CA" => text("l"), "BC" => vec![Object::Real(0.55), Object::Real(0.6), Object::Real(0.65)] });
            f.set("DA", text("/ZaDb 0 Tf 0 g"));
            let parent = match group {
                Some(g) => g,
                None => {
                    let g = doc.add_object(dictionary! { "FT" => "Btn", "T" => text(&name), "Ff" => (1 << 15) | (1 << 14), "V" => "Off", "Kids" => Vec::<Object>::new() });
                    fields.push(g.into());
                    g
                }
            };
            f.set("Parent", parent);
            let id = add_annot(doc, i, f)?;
            let p = doc.get_object_mut(parent)?.as_dict_mut()?;
            p.set("Kids", kids.into_iter().chain([id.into()]).collect::<Vec<Object>>());
            if rules.required {
                p.set("Ff", (1 << 15) | (1 << 14) | 2);
            }
            return finish(doc, form, fields, dr);
        }
        _ => {
            f.set("FT", if kind == Field::Choice { "Ch" } else { "Tx" });
            f.set("DA", text(&format!("/Helv {:.1} Tf 0 g", if kind == Field::Multiline { 11. } else { size })));
            let n = ap(doc, format!("{frame} /Tx BMC EMC"));
            f.set("AP", dictionary! { "N" => n });
            if kind == Field::Multiline {
                f.set("Ff", 1 << 12);
            }
            if kind == Field::Choice {
                f.set("Ff", 1 << 17);
                f.set("Opt", options.iter().map(|o| text(o)).collect::<Vec<_>>());
            }
        }
    }
    let flag = |f: &mut Dictionary, bit: i64| {
        let old = f.get(b"Ff").and_then(|f| f.as_i64()).unwrap_or(0);
        f.set("Ff", old | bit);
    };
    if rules.required {
        flag(&mut f, 2);
    }
    if let Some((how, of)) = rules.calc {
        let q: Vec<String> = of.iter().map(|o| serde_json::to_string(o).unwrap()).collect();
        flag(&mut f, 1);
        f.set("Q", 2);
        f.set("AA", dictionary! { "C" => dictionary! { "S" => "JavaScript", "JS" => text(&format!("AFSimple_Calculate(\"{how}\", new Array({}));", q.join(", "))) } });
    }
    if rules.date {
        let js = |f: &str| dictionary! { "S" => "JavaScript", "JS" => text(&format!("{f}(\"yyyy-mm-dd\");")) };
        f.set("AA", dictionary! { "F" => js("AFDate_FormatEx"), "K" => js("AFDate_KeystrokeEx") });
    }
    let id = add_annot(doc, i, f)?;
    fields.push(id.into());
    if rules.calc.is_some() {
        let mut co = doc.get_dictionary(form)?.get(b"CO").and_then(|c| doc.dereference(c)).and_then(|c| c.1.as_array()).cloned().unwrap_or_default();
        co.push(id.into());
        doc.get_object_mut(form)?.as_dict_mut()?.set("CO", co);
    }
    finish(doc, form, fields, dr)
}
fn finish(doc: &mut Document, form: ObjectId, fields: Vec<Object>, dr: Dictionary) -> Result<()> {
    let fd = doc.get_object_mut(form)?.as_dict_mut()?;
    fd.set("Fields", fields);
    fd.set("DR", dr);
    if !fd.has(b"DA") {
        fd.set("DA", text("/Helv 0 Tf 0 g"));
    }
    Ok(())
}

pub struct FieldInfo {
    pub name: String,
    pub id: ObjectId,
    /// Tx, Ch, Btn or Sig
    pub kind: Vec<u8>,
    pub flags: i64,
    pub value: String,
}
/// Every fillable field with its full name.
pub fn fields(doc: &Document) -> Vec<FieldInfo> {
    fn walk(doc: &Document, o: &Object, above: (&str, &[u8], i64, &str), depth: usize, out: &mut Vec<FieldInfo>) {
        let Some((id, d)) = o.as_reference().ok().and_then(|r| Some((r, doc.get_dictionary(r).ok()?))) else { return };
        let own = d.get(b"T").map(untext).ok();
        let name = match &own {
            Some(t) if above.0.is_empty() => t.clone(),
            Some(t) => format!("{}.{t}", above.0),
            None => above.0.to_string(),
        };
        let kind = d.get(b"FT").and_then(|f| f.as_name()).unwrap_or(above.1);
        let flags = d.get(b"Ff").and_then(|f| f.as_i64()).unwrap_or(above.2);
        let value = match d.get(b"V").and_then(|v| doc.dereference(v)).map(|v| v.1) {
            Ok(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
            Ok(Object::Array(a)) => a.first().map(untext).unwrap_or_default(),
            Ok(Object::Stream(s)) => s.decompressed_content().map(|c| String::from_utf8_lossy(&c).into_owned()).unwrap_or_default(),
            Ok(v) => untext(v),
            Err(_) => above.3.to_string(),
        };
        let kids = d.get(b"Kids").and_then(|k| doc.dereference(k)).and_then(|k| k.1.as_array()).cloned().unwrap_or_default();
        // Nameless children are just copies of the box.
        let inner: Vec<&Object> = kids.iter().filter(|k| k.as_reference().ok().and_then(|k| doc.get_dictionary(k).ok()).is_some_and(|k| k.has(b"T"))).collect();
        if inner.is_empty() || depth > 16 {
            out.push(FieldInfo { name, id, kind: kind.to_vec(), flags, value });
        } else {
            inner.iter().for_each(|k| walk(doc, k, (&name, kind, flags, &value), depth + 1, out));
        }
    }
    let mut v = vec![];
    if let Some(f) = doc.catalog().ok().and_then(|c| dict(doc, c, b"AcroForm")) {
        if let Ok((_, Object::Array(a))) = f.get(b"Fields").and_then(|f| doc.dereference(f)) {
            a.iter().for_each(|f| walk(doc, f, ("", b"", 0, ""), 0, &mut v));
        }
    }
    v
}
/// Required fields that are still empty
pub fn unanswered(doc: &Document) -> Vec<String> {
    fields(doc).into_iter().filter(|f| f.flags & 2 != 0 && f.flags & 1 == 0 && f.kind != b"Sig" && (f.value.trim().is_empty() || (f.kind == b"Btn" && f.value == "Off"))).map(|f| f.name).collect()
}
pub fn calculates(doc: &Document) -> bool {
    doc.catalog().ok().and_then(|c| dict(doc, c, b"AcroForm")).is_some_and(|f| f.has(b"CO")) || fields(doc).iter().any(|f| [&b"F"[..], b"V"].iter().any(|k| field_js(doc, f.id, k).is_some()))
}
fn js_text(doc: &Document, a: &Dictionary) -> Option<String> {
    Some(match doc.dereference(a.get(b"JS").ok()?).ok()?.1 {
        Object::Stream(s) => { let v = s.decompressed_content().unwrap_or_else(|_| s.content.clone()); String::from_utf8(v).unwrap_or_else(|e| untext(&Object::String(e.into_bytes(), lopdf::StringFormat::Literal))) }
        o => untext(o),
    })
}
/// The script a field runs to calculate (C), format (F) or check (V)
fn field_js(doc: &Document, id: ObjectId, k: &[u8]) -> Option<String> {
    let d = doc.get_dictionary(id).ok()?;
    let kid = || doc.dereference(d.get(b"Kids").ok()?).ok()?.1.as_array().ok()?.first().and_then(|k| doc.get_dictionary(k.as_reference().ok()?).ok());
    js_text(doc, dict(doc, dict(doc, d, b"AA").or_else(|| dict(doc, kid()?, b"AA"))?, k)?)
}
/// Values by field name
pub type Values = std::collections::HashMap<String, String>;
pub fn values(doc: &Document) -> Values {
    fields(doc).into_iter().map(|f| (f.name, f.value)).collect()
}
/// Name and script of the button that is box number `index` on page `i`
pub fn button_js(doc: &Document, i: usize, index: usize) -> Option<(String, String)> {
    let p = doc.get_dictionary(page_id(doc, i).ok()?).ok()?;
    let id = doc.dereference(p.get(b"Annots").ok()?).ok()?.1.as_array().ok()?.get(index)?.as_reference().ok()?;
    let d = doc.get_dictionary(id).ok()?;
    let a = dict(doc, d, b"A").or_else(|| dict(doc, dict(doc, d, b"AA")?, b"U"))?;
    let up = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
    Some((fields(doc).into_iter().find(|f| f.id == id || Some(f.id) == up)?.name, js_text(doc, a)?))
}
/// Run a form's own scripts and put their answers in. Returns whether anything changed, and what they had to say.
fn run_scripts(doc: &mut Document, last: &Values, press: Option<(String, String)>) -> Result<(bool, Vec<String>)> {
    use crate::formjs as js;
    let all = fields(doc);
    let form = doc.catalog().ok().and_then(|c| dict(doc, c, b"AcroForm")).cloned().unwrap_or_default();
    let mut shared = vec![];
    if let Some(n) = doc.catalog().ok().and_then(|c| dict(doc, dict(doc, c, b"Names")?, b"JavaScript")) {
        fn walk(doc: &Document, n: &Dictionary, deep: usize, out: &mut Vec<String>) {
            let list = |k: &[u8]| n.get(k).and_then(|a| doc.dereference(a)).and_then(|a| a.1.as_array()).cloned().unwrap_or_default();
            out.extend(list(b"Names").iter().skip(1).step_by(2).filter_map(|a| js_text(doc, doc.dereference(a).ok()?.1.as_dict().ok()?)));
            if deep < 8 {
                list(b"Kids").iter().filter_map(|k| doc.dereference(k).ok()?.1.as_dict().ok()).for_each(|k| walk(doc, k, deep + 1, out));
            }
        }
        walk(doc, n, 0, &mut shared);
    }
    let kind = |f: &FieldInfo| match (f.kind.as_slice(), f.flags) {
        (b"Btn", n) if n & (1 << 16) != 0 => "button",
        (b"Btn", n) if n & (1 << 15) != 0 => "radiobutton",
        (b"Btn", _) => "checkbox",
        (b"Ch", n) if n & (1 << 17) != 0 => "combobox",
        (b"Ch", _) => "listbox",
        (b"Sig", _) => "signature",
        _ => "text",
    };
    let order = form.get(b"CO").and_then(|c| doc.dereference(c)).and_then(|c| c.1.as_array()).cloned().unwrap_or_default();
    let name_of = |id: ObjectId| { let up = doc.get_dictionary(id).ok().and_then(|d| d.get(b"Parent").ok()?.as_reference().ok()); all.iter().find(|f| f.id == id).or_else(|| all.iter().find(|f| Some(f.id) == up)).map(|f| f.name.clone()) };
    let input = js::Input {
        order: order.iter().filter_map(|o| name_of(o.as_reference().ok()?)).collect(),
        fields: all.iter().map(|f| js::Field {
            name: f.name.clone(),
            kind: kind(f).into(),
            value: f.value.clone(),
            start: doc.get_dictionary(f.id).ok().and_then(|d| d.get(b"DV").ok()).map(untext).unwrap_or_default(),
            was: last.get(&f.name).filter(|v| **v != f.value).cloned(),
            calc: field_js(doc, f.id, b"C"),
            format: field_js(doc, f.id, b"F"),
            check: field_js(doc, f.id, b"V"),
        }).collect(),
        shared,
        press,
    };
    let out = js::run(&input)?;
    let mut changed = !out.set.is_empty();
    let set = out.set.into_iter().collect();
    crate::forms::put(doc, &set)?;
    for f in all.iter().filter(|f| f.kind == b"Tx" && f.flags & (1 << 12) == 0) {
        let value = set.get(&f.name).unwrap_or(&f.value);
        let Some(shown) = out.show.get(&f.name).filter(|_| input.fields.iter().any(|x| x.name == f.name && x.format.is_some())) else { continue };
        let Ok(w) = winansi(shown) else { continue };
        // Leave the box alone if it already looks like that.
        let d = doc.get_dictionary(f.id)?;
        let b = d.get(b"Kids").and_then(|k| doc.dereference(k)).and_then(|k| k.1.as_array()).ok().and_then(|k| k.first()?.as_reference().ok()).and_then(|k| doc.get_dictionary(k).ok()).unwrap_or(d);
        let now = dict(doc, b, b"AP").and_then(|a| doc.dereference(a.get(b"N").ok()?).ok()?.1.as_stream().ok()).map(|s| s.decompressed_content().unwrap_or_else(|_| s.content.clone())).unwrap_or_default();
        let want = format!("({w}) Tj");
        if now.windows(want.len()).any(|x| x == want.as_bytes()) || (shown.is_empty() && value.is_empty()) {
            continue;
        }
        answer_as(doc, f.id, value, shown, &form)?;
        changed = true;
    }
    for (map, key, bit) in [(&out.hide, &b"F"[..], 2), (&out.lock, &b"Ff"[..], 1)] {
        for (n, on) in map {
            let Some(f) = all.iter().find(|f| f.name == *n) else { continue };
            let kids = doc.get_dictionary(f.id)?.get(b"Kids").and_then(|k| doc.dereference(k)).and_then(|k| k.1.as_array()).map(|k| k.iter().filter_map(|k| k.as_reference().ok()).collect::<Vec<_>>()).unwrap_or_default();
            for id in if key == b"F" && !kids.is_empty() { kids } else { vec![f.id] } {
                let d = doc.get_object_mut(id)?.as_dict_mut()?;
                let old = d.get(key).and_then(|v| v.as_i64()).unwrap_or(if key == b"F" { 4 } else { f.flags });
                let new = if *on { old | bit } else { old & !bit };
                if old != new {
                    d.set(key, new);
                    changed = true;
                }
            }
        }
    }
    Ok((changed, out.say))
}
/// Work out calculated fields (the standard sum, product, average, smallest, largest).
/// Anything beyond that runs as a script. `last` is what the fields held before.
/// Returns true if any answer changed, and messages for the person.
pub fn recalc(doc: &mut Document, last: &mut Values, press: Option<(String, String)>) -> Result<(bool, Vec<String>)> {
    // Typing in a box counts only once it is left.
    if press.is_none() && !last.is_empty() && values(doc) == *last {
        return Ok((false, vec![]));
    }
    let simple = regex_lite::Regex::new(r"^\s*AFSimple_Calculate\s*\([^;{}]*\)\s*;?\s*$").unwrap();
    let hard = press.is_some() || fields(doc).iter().any(|f| [&b"F"[..], b"V"].iter().any(|k| field_js(doc, f.id, k).is_some()) || field_js(doc, f.id, b"C").is_some_and(|s| !simple.is_match(&s)));
    let r = if hard { run_scripts(doc, last, press) } else { sums(doc).map(|c| (c, vec![])) };
    *last = values(doc);
    r
}
fn sums(doc: &mut Document) -> Result<bool> {
    let Some(form) = doc.catalog().ok().and_then(|c| dict(doc, c, b"AcroForm")).cloned() else { return Ok(false) };
    let order = form.get(b"CO").and_then(|c| doc.dereference(c)).and_then(|c| c.1.as_array()).cloned().unwrap_or_default();
    if order.is_empty() {
        return Ok(false);
    }
    let ask = regex_lite::Regex::new(r#"^\s*AFSimple_Calculate\s*\(\s*["'](\w+)["']\s*,\s*(?:new\s+Array\s*\(|\[)?([^\])]*)[\])]+\s*;?\s*$"#).unwrap();
    let word = regex_lite::Regex::new(r#""((?:[^"\\]|\\.)*)"|'([^']*)'"#).unwrap();
    let mut all = fields(doc);
    let mut changed = false;
    for c in order.iter().filter_map(|c| c.as_reference().ok()) {
        let js = field_js(doc, c, b"C");
        let Some(js) = js else { continue };
        let Some(m) = ask.captures(&js) else { continue };
        let names: Vec<String> = word.captures_iter(&m[2]).flat_map(|w| match (w.get(1), w.get(2)) {
            (Some(a), _) => serde_json::from_str::<String>(&format!("\"{}\"", a.as_str())).unwrap_or_default(),
            (_, Some(b)) => b.as_str().to_string(),
            _ => String::new(),
        }.split(',').map(|s| s.trim().to_string()).collect::<Vec<_>>()).collect();
        // Naming a group means everything in it.
        let v: Vec<f64> = all.iter().filter(|f| f.id != c && names.iter().any(|n| f.name == *n || f.name.starts_with(&format!("{n}.")))).map(|f| number(&f.value)).collect();
        let r = match &m[1] {
            "SUM" => v.iter().sum(),
            "PRD" => if v.is_empty() { 0. } else { v.iter().product() },
            "AVG" => if v.is_empty() { 0. } else { v.iter().sum::<f64>() / v.len() as f64 },
            "MIN" => v.iter().copied().reduce(f64::min).unwrap_or(0.),
            "MAX" => v.iter().copied().reduce(f64::max).unwrap_or(0.),
            _ => continue,
        };
        // Money and the like: no stray digits from binary fractions, none cut off either
        let s = format!("{:.6}", r + 0.);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        let s = if s == "-0" { "0" } else { s };
        let s = match s.split_once('.') { Some((a, b)) if b.len() == 1 => format!("{a}.{b}0"), _ => s.to_string() };
        let Some(f) = all.iter_mut().find(|f| f.id == c) else { continue };
        if number(&f.value) == number(&s) && !f.value.is_empty() {
            continue;
        }
        f.value = s.clone();
        answer(doc, c, &s, &form)?;
        changed = true;
    }
    Ok(changed)
}
/// "$1,234.50" to 1234.5, and "1.234,50" too
fn number(s: &str) -> f64 {
    let neg = s.trim_start().starts_with('(');
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || ".,-".contains(*c)).collect();
    let comma_last = t.rfind(',') > t.rfind('.');
    let one_comma = t.matches(',').count() == 1 && t.rfind(',').is_some_and(|p| t.len() - p != 4);
    let t = if comma_last && (one_comma || t.contains('.')) { t.replace('.', "").replace(',', ".") } else { t.replace(',', "") };
    let n = t.parse().unwrap_or(0.);
    if neg { -n } else { n }
}
/// Is this box, number `index` on page `i`, meant for a date?
pub fn is_date(doc: &Document, i: usize, index: usize) -> bool {
    (|| {
        let p = doc.get_dictionary(page_id(doc, i).ok()?).ok()?;
        let a = doc.dereference(p.get(b"Annots").ok()?).ok()?.1.as_array().ok()?;
        let d = doc.dereference(a.get(index)?).ok()?.1.as_dict().ok()?;
        let f = dict(doc, dict(doc, d, b"AA")?, b"F")?;
        Some(untext(doc.dereference(f.get(b"JS").ok()?).ok()?.1).contains("AFDate_"))
    })().unwrap_or(false)
}
/// Name of the empty signature field that is box number `index` on page `i`
pub fn empty_sign(doc: &Document, i: usize, index: usize) -> Option<String> {
    let p = doc.get_dictionary(page_id(doc, i).ok()?).ok()?;
    let id = doc.dereference(p.get(b"Annots").ok()?).ok()?.1.as_array().ok()?.get(index)?.as_reference().ok()?;
    fields(doc).into_iter().find(|f| f.id == id && f.kind == b"Sig" && !doc.get_dictionary(id).is_ok_and(|d| d.has(b"V") || dict(doc, d, b"Parent").is_some_and(|p| p.has(b"V")))).map(|f| f.name)
}
/// Any text into a text field or list.
pub fn put_text(doc: &mut Document, id: ObjectId, s: &str, flags: i64) -> Result<()> {
    let form = doc.catalog().ok().and_then(|c| dict(doc, c, b"AcroForm")).cloned().unwrap_or_default();
    match winansi(s) {
        Ok(_) if flags & (1 << 12) == 0 && !s.contains('\n') => answer(doc, id, s, &form),
        _ => {
            // Long or unusual text: let the PDF app lay it out.
            let d = doc.get_object_mut(id)?.as_dict_mut()?;
            d.set("V", text(s));
            d.remove(b"AP");
            let f = catalog_part(doc, "AcroForm", Dictionary::new())?;
            doc.get_object_mut(f)?.as_dict_mut()?.set("NeedAppearances", true);
            Ok(())
        }
    }
}
/// Write a short plain answer into a text field and draw it.
fn answer(doc: &mut Document, id: ObjectId, s: &str, form: &Dictionary) -> Result<()> {
    answer_as(doc, id, s, s, form)
}
/// The same with words that look different from the value, like $1,200.00 for 1200
fn answer_as(doc: &mut Document, id: ObjectId, value: &str, s: &str, form: &Dictionary) -> Result<()> {
    let f = doc.get_dictionary(id)?.clone();
    let boxes: Vec<ObjectId> = match f.get(b"Kids").and_then(|k| doc.dereference(k)).and_then(|k| k.1.as_array()) {
        Ok(k) => k.iter().filter_map(|k| k.as_reference().ok()).collect(),
        Err(_) => vec![id],
    };
    let dr = dict(doc, form, b"DR").cloned().unwrap_or_default();
    doc.get_object_mut(id)?.as_dict_mut()?.set("V", text(value));
    for b in boxes {
        let w = doc.get_dictionary(b)?.clone();
        let own = |k: &[u8]| w.get(k).or_else(|_| f.get(k)).cloned().ok();
        let nums = |o: &Object| o.as_array().map(|a| a.iter().filter_map(|n| n.as_float().ok().map(|n| n as f64)).collect::<Vec<_>>()).unwrap_or_default();
        let r = own(b"Rect").map(|r| nums(&r)).filter(|r| r.len() == 4).map(|r| Rect::new(r[0], r[1], r[2], r[3])).unwrap_or_default();
        let (w_, h) = (r.w(), r.h());
        let da = own(b"DA").or_else(|| form.get(b"DA").cloned().ok()).map(|d| untext(&d)).unwrap_or_else(|| "/Helv 0 Tf 0 g".into());
        let mut words: Vec<String> = da.split_whitespace().map(String::from).collect();
        let mut size = 10.;
        if let Some(p) = words.iter().position(|x| x == "Tf").filter(|p| *p > 0) {
            size = words[p - 1].parse().unwrap_or(0.);
            if size <= 0. {
                size = (h * 0.62).clamp(4., 12.);
            }
            words[p - 1] = format!("{size:.1}");
        }
        let long = s.chars().map(|c| match c { '.' | ',' => 0.278, '-' => 0.333, _ => 0.556 }).sum::<f64>() * size;
        let x = match own(b"Q").and_then(|q| q.as_i64().ok()) { Some(1) => (w_ - long) / 2., Some(2) => w_ - long - 3., _ => 3. };
        let mk = dict(doc, &w, b"MK").cloned().unwrap_or_default();
        let paint = |k: &[u8], ops: [&str; 3]| {
            let c = mk.get(k).map(nums).unwrap_or_default();
            let op = match c.len() { 1 => ops[0], 3 => ops[1], 4 => ops[2], _ => return None };
            Some(format!("{} {op}", c.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")))
        };
        let back = paint(b"BG", ["g", "rg", "k"]).map(|c| format!("q {c} 0 0 {w_:.2} {h:.2} re f Q ")).unwrap_or_default();
        let edge = paint(b"BC", ["G", "RG", "K"]).map(|c| format!("q {c} 1 w 0.5 0.5 {:.2} {:.2} re S Q ", w_ - 1., h - 1.)).unwrap_or_default();
        let body = format!("{back}{edge}/Tx BMC q 1 1 {:.2} {:.2} re W n BT {} {x:.2} {:.2} Td ({}) Tj ET Q EMC", w_ - 2., h - 2., words.join(" "), (h - size * 0.72) / 2., winansi(s)?);
        let n = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), Object::Real(w_ as f32), Object::Real(h as f32)], "Resources" => dr.clone() }, body.into_bytes()));
        doc.get_object_mut(b)?.as_dict_mut()?.set("AP", dictionary! { "N" => n });
    }
    Ok(())
}

// -------------------------------------------------------------------- comments

pub const WIN_EXTRA: [(char, u8); 27] = [('€', 0x80), ('‚', 0x82), ('ƒ', 0x83), ('„', 0x84), ('…', 0x85), ('†', 0x86), ('‡', 0x87), ('ˆ', 0x88), ('‰', 0x89), ('Š', 0x8a), ('‹', 0x8b), ('Œ', 0x8c), ('Ž', 0x8e), ('‘', 0x91), ('’', 0x92), ('“', 0x93), ('”', 0x94), ('•', 0x95), ('–', 0x96), ('—', 0x97), ('˜', 0x98), ('™', 0x99), ('š', 0x9a), ('›', 0x9b), ('œ', 0x9c), ('ž', 0x9e), ('Ÿ', 0x9f)];
fn winansi(s: &str) -> Result<String> {
    s.chars().map(|c| match c {
        '(' | ')' | '\\' => Ok(format!("\\{c}")),
        ' '..='~' => Ok(c.to_string()),
        '\u{a1}'..='\u{ff}' => Ok(format!("\\{:03o}", c as u32)),
        _ => WIN_EXTRA.iter().find(|x| x.0 == c).map(|x| format!("\\{:03o}", x.1)).ok_or_else(|| anyhow!("“{c}” can’t be used in a text box. Use the Text tool in Edit for other alphabets.")),
    }).collect()
}
pub fn stamp() -> String {
    let (c, o) = (crate::cert::local(), crate::cert::offset());
    format!("D:{:04}{:02}{:02}{:02}{:02}{:02}{}{:02}'{:02}'", c.0, c.1, c.2, c.3, c.4, c.5, if o < 0 { '-' } else { '+' }, o.abs() / 60, o.abs() % 60)
}
/// Ids of a page's comments and fields, in order; each gets an object of its own.
pub fn annot_ids(doc: &mut Document, i: usize) -> Result<Vec<ObjectId>> {
    let pid = page_id(doc, i)?;
    let mut list = match doc.get_dictionary(pid)?.get(b"Annots").cloned() {
        Ok(o) => doc.dereference(&o)?.1.as_array().cloned().unwrap_or_default(),
        Err(_) => vec![],
    };
    for o in &mut list {
        if o.as_reference().is_err() {
            *o = doc.add_object(std::mem::replace(o, Object::Null)).into();
        }
    }
    doc.get_object_mut(pid)?.as_dict_mut()?.set("Annots", list.clone());
    Ok(list.iter().filter_map(|o| o.as_reference().ok()).collect())
}
pub fn reply(doc: &mut Document, i: usize, index: usize, said: &str, author: &str) -> Result<()> {
    let to = *annot_ids(doc, i)?.get(index).ok_or_else(|| anyhow!("That comment is gone."))?;
    let r = doc.get_dictionary(to)?.get(b"Rect")?.clone();
    let mut a = dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => r, "F" => 30, "Contents" => text(said), "IRT" => to, "RT" => "R", "M" => text(&stamp()), "CreationDate" => text(&stamp()) };
    if !author.is_empty() {
        a.set("T", text(author));
    }
    add_annot(doc, i, a).map(|_| ())
}
/// Mark a comment resolved or open again, the way Acrobat does: as a hidden reply.
pub fn set_state(doc: &mut Document, i: usize, index: usize, done: bool, author: &str) -> Result<()> {
    let word = if done { "Completed" } else { "None" };
    reply(doc, i, index, &format!("{word} set by {}", if author.is_empty() { "someone" } else { author }), author)?;
    let id = *annot_ids(doc, i)?.last().ok_or_else(|| anyhow!("That comment is gone."))?;
    let d = doc.get_object_mut(id)?.as_dict_mut()?;
    d.set("State", text(word));
    d.set("StateModel", text("Review"));
    if !d.has(b"T") {
        d.set("T", text("someone"));
    }
    Ok(())
}

// -------------------------------------------------------------------- page labels and layers

/// Each page's label style: look (D, R, r, A, a or none), text in front, number.
pub type PageLabel = (Option<char>, String, i64);
pub fn page_labels(doc: &Document) -> Vec<PageLabel> {
    let n = doc.get_pages().len();
    let mut starts: Vec<(i64, PageLabel)> = vec![];
    fn walk(doc: &Document, d: &Dictionary, out: &mut Vec<(i64, PageLabel)>, depth: usize) {
        let arr = |k: &[u8]| d.get(k).ok().and_then(|o| doc.dereference(o).ok()).and_then(|o| o.1.as_array().ok()).cloned().unwrap_or_default();
        for p in arr(b"Nums").chunks_exact(2) {
            if let (Ok(at), Ok((_, Object::Dictionary(l)))) = (p[0].as_i64(), doc.dereference(&p[1])) {
                out.push((at, (l.get(b"S").and_then(|s| s.as_name()).ok().and_then(|s| s.first()).map(|c| *c as char), l.get(b"P").map(untext).unwrap_or_default(), l.get(b"St").and_then(|s| s.as_i64()).unwrap_or(1))));
            }
        }
        if depth < 12 {
            for k in arr(b"Kids") {
                if let Ok((_, Object::Dictionary(k))) = doc.dereference(&k) {
                    walk(doc, k, out, depth + 1);
                }
            }
        }
    }
    if let Some(l) = doc.catalog().ok().and_then(|c| dict(doc, c, b"PageLabels")) {
        walk(doc, l, &mut starts, 0);
    }
    starts.sort_by_key(|s| s.0);
    (0..n as i64).map(|i| match starts.iter().rev().find(|s| s.0 <= i) {
        Some((at, (s, p, st))) => (*s, p.clone(), st + i - at),
        None => (Some('D'), String::new(), i + 1),
    }).collect()
}
pub fn set_page_labels(doc: &mut Document, v: &[PageLabel]) -> Result<()> {
    let mut nums: Vec<Object> = vec![];
    for (i, l) in v.iter().enumerate() {
        let runs_on = i > 0 && v[i - 1].0 == l.0 && v[i - 1].1 == l.1 && v[i - 1].2 + 1 == l.2;
        if !runs_on {
            let mut d = dictionary! { "St" => l.2.max(1) };
            if let Some(s) = l.0 {
                d.set("S", s.to_string().as_str());
            }
            if !l.1.is_empty() {
                d.set("P", text(&l.1));
            }
            nums.extend([(i as i64).into(), d.into()]);
        }
    }
    if v.iter().enumerate().all(|(i, l)| *l == (Some('D'), String::new(), i as i64 + 1)) {
        doc.catalog_mut()?.remove(b"PageLabels");
    } else {
        doc.catalog_mut()?.set("PageLabels", dictionary! { "Nums" => nums });
    }
    Ok(())
}
pub fn spell_label(l: &PageLabel) -> String {
    let n = l.2.max(1);
    let num = match l.0 {
        Some('D') => n.to_string(),
        Some(c @ ('A' | 'a')) => { let s: String = std::iter::repeat_n((b'A' + ((n - 1) % 26) as u8) as char, ((n - 1) / 26 + 1) as usize).collect(); if c == 'a' { s.to_lowercase() } else { s } }
        Some(c @ ('R' | 'r')) => {
            let (mut n, mut s) = (n.min(3999), String::new());
            for (v, t) in [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")] {
                while n >= v {
                    s += t;
                    n -= v;
                }
            }
            if c == 'r' { s.to_lowercase() } else { s }
        }
        _ => String::new(),
    };
    format!("{}{num}", l.1)
}
/// Optional layers: name and whether shown
pub fn layers(doc: &Document) -> Vec<(ObjectId, String, bool)> {
    let Some(p) = doc.catalog().ok().and_then(|c| dict(doc, c, b"OCProperties")) else { return vec![] };
    let list = |d: &Dictionary, k: &[u8]| d.get(k).ok().and_then(|o| doc.dereference(o).ok()).and_then(|o| o.1.as_array().ok()).cloned().unwrap_or_default();
    let cfg = dict(doc, p, b"D").cloned().unwrap_or_default();
    let (on, off) = (list(&cfg, b"ON"), list(&cfg, b"OFF"));
    let base = !cfg.get(b"BaseState").and_then(|b| b.as_name()).is_ok_and(|b| b == b"OFF");
    list(p, b"OCGs").iter().filter_map(|o| {
        let id = o.as_reference().ok()?;
        Some((id, doc.get_dictionary(id).ok()?.get(b"Name").map(untext).unwrap_or_default(), if base { !off.contains(o) } else { on.contains(o) }))
    }).collect()
}
pub fn show_layer(doc: &mut Document, id: ObjectId, show: bool) -> Result<()> {
    let all = layers(doc);
    let pid = catalog_part(doc, "OCProperties", Dictionary::new())?;
    let mut cfg = dict(doc, doc.get_dictionary(pid)?, b"D").cloned().unwrap_or_default();
    let pick = |want: bool| all.iter().filter(|l| (if l.0 == id { show } else { l.2 }) == want).map(|l| Object::Reference(l.0)).collect::<Vec<_>>();
    cfg.set("ON", pick(true));
    cfg.set("OFF", pick(false));
    cfg.set("BaseState", "ON");
    // Print and view rules could override the choice.
    cfg.remove(b"AS");
    doc.get_object_mut(pid)?.as_dict_mut()?.set("D", cfg);
    Ok(())
}
/// A text box as drawn: everything in view space, with lines already broken.
pub struct TextBox {
    pub area: Rect,
    pub tip: Option<Pt>,
    pub text: String,
    pub lines: Vec<String>,
    pub size: f64,
    pub color: [u8; 3],
}
/// Add a text box, or redraw number `index`. `view` is the page-to-view matrix.
pub fn text_box(doc: &mut Document, i: usize, index: Option<usize>, t: &TextBox, view: &Mat, author: &str) -> Result<()> {
    let inv = view.inv();
    let all = match t.tip {
        Some(p) => t.area.union(&Rect::new(p.x, p.y, p.x, p.y)).grow(6.),
        None => t.area,
    };
    // Drawing space: the displayed box with y up
    let put = |p: Pt| (p.x - all.x0, all.y1 - p.y);
    let c = t.color.map(|c| c as f64 / 255.);
    let rgb = format!("{:.3} {:.3} {:.3}", c[0], c[1], c[2]);
    let (x, y) = put(pt(t.area.x0, t.area.y1));
    let mut body = format!("{rgb} RG {rgb} rg 1 w 1 j ");
    let mut line = vec![];
    if let Some(tip) = t.tip {
        let a = &t.area;
        let cx = (a.x0 + a.x1) / 2.;
        let cy = (a.y0 + a.y1) / 2.;
        // Leave from the side that faces the tip.
        let from = [pt(a.x0, cy), pt(a.x1, cy), pt(cx, a.y0), pt(cx, a.y1)].into_iter().min_by(|p, q| (p.x - tip.x).hypot(p.y - tip.y).total_cmp(&(q.x - tip.x).hypot(q.y - tip.y))).unwrap();
        let ((ax, ay), (bx, by)) = (put(from), put(tip));
        let len = (bx - ax).hypot(by - ay).max(0.01);
        let (ux, uy) = ((bx - ax) / len, (by - ay) / len);
        body += &format!("{ax:.2} {ay:.2} m {:.2} {:.2} l S {bx:.2} {by:.2} m {:.2} {:.2} l {:.2} {:.2} l f ", bx - ux * 6., by - uy * 6., bx - ux * 8. - uy * 3.2, by - uy * 8. + ux * 3.2, bx - ux * 8. + uy * 3.2, by - uy * 8. - ux * 3.2);
        line = [tip, from].iter().map(|p| inv.apply(*p)).flat_map(|p| [Object::Real(p.x as f32), Object::Real(p.y as f32)]).collect();
    }
    body += &format!("q 1 g {:.2} {:.2} {:.2} {:.2} re B Q q {x:.2} {y:.2} {:.2} {:.2} re W n BT /Helv {:.2} Tf {rgb} rg {:.2} TL {:.2} {:.2} Td ", x + 0.5, y + 0.5, t.area.w() - 1., t.area.h() - 1., t.area.w(), t.area.h(), t.size, t.size * 1.2, x + 4., y + t.area.h() - 4. - t.size * 0.93);
    let mut fonts = dictionary! {};
    for (n, l) in t.lines.iter().enumerate() {
        match winansi(l) {
            Ok(s) => body += &format!("({s}) Tj T* "),
            Err(_) => {
                let line = crate::script::shape(l, &Default::default())?;
                let b = line.bake()?;
                fonts.set(format!("W{n}"), b.embed(doc)?);
                // Right-to-left lines start at the right-hand edge.
                let dx = if crate::script::rtl(l) { t.area.w() - 8. - line.width() * t.size } else { 0. };
                body += &format!("/W{n} {:.2} Tf {dx:.2} 0 Td <{}> Tj {:.2} 0 Td T* /Helv {:.2} Tf ", t.size, b.hex(), -dx, t.size);
            }
        }
    }
    body += "ET Q";
    let helv = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    fonts.set("Helv", helv);
    let turn = Mat::new(1., 0., 0., -1., 0., 0.).then(&Mat { e: 0., f: 0., ..inv });
    let n = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), Object::Real(all.w() as f32), Object::Real(all.h() as f32)],
        "Matrix" => [turn.a, turn.b, turn.c, turn.d, 0., 0.].iter().map(|v| Object::Real(*v as f32)).collect::<Vec<_>>(), "Resources" => dictionary! { "Font" => fonts } }, body.into_bytes()));
    let (outer, inner) = (inv.rect(&all), inv.rect(&t.area));
    let id = match index {
        Some(k) => Some(*annot_ids(doc, i)?.get(k).ok_or_else(|| anyhow!("That text box is gone."))?),
        None => None,
    };
    let mut a = match id {
        Some(id) => doc.get_dictionary(id)?.clone(),
        None => dictionary! { "Type" => "Annot", "Subtype" => "FreeText", "F" => 4, "CreationDate" => text(&stamp()) },
    };
    // Formatted copies of the old words would win over the new ones.
    for k in [&b"RC"[..], b"DS", b"CL", b"RD", b"LE"] {
        a.remove(k);
    }
    a.set("Rect", rect(&outer));
    a.set("Contents", text(&t.text));
    a.set("DA", text(&format!("{rgb} rg /Helv {:.1} Tf", t.size)));
    a.set("C", vec![1.into(), 1.into(), 1.into()]);
    a.set("BS", dictionary! { "W" => 1, "S" => "S" });
    a.set("M", text(&stamp()));
    a.set("AP", dictionary! { "N" => n });
    if !author.is_empty() && !a.has(b"T") {
        a.set("T", text(author));
    }
    if t.tip.is_some() {
        a.set("IT", "FreeTextCallout");
        a.set("CL", line);
        a.set("LE", "ClosedArrow");
        a.set("RD", [inner.x0 - outer.x0, inner.y0 - outer.y0, outer.x1 - inner.x1, outer.y1 - inner.y1].iter().map(|v| Object::Real(*v as f32)).collect::<Vec<_>>());
    }
    match id {
        Some(id) => doc.set_object(id, a),
        None => {
            add_annot(doc, i, a)?;
        }
    }
    Ok(())
}
/// Read a text box back: its area, pointer tip, words, size and colour.
pub fn read_box(doc: &mut Document, i: usize, index: usize, view: &Mat) -> Result<TextBox> {
    let id = *annot_ids(doc, i)?.get(index).ok_or_else(|| anyhow!("That text box is gone."))?;
    let d = doc.get_dictionary(id)?;
    let nums = |k: &[u8]| d.get(k).and_then(|o| doc.dereference(o)).and_then(|o| o.1.as_array()).map(|a| a.iter().filter_map(|n| n.as_float().ok().map(|n| n as f64)).collect::<Vec<_>>()).unwrap_or_default();
    let r = nums(b"Rect");
    if r.len() != 4 {
        bail!("That text box could not be read.");
    }
    let mut area = Rect::new(r[0], r[1], r[2], r[3]);
    let rd = nums(b"RD");
    if rd.len() == 4 {
        area = Rect::new(area.x0 + rd[0], area.y0 + rd[1], area.x1 - rd[2], area.y1 - rd[3]);
    }
    let cl = nums(b"CL");
    let da = d.get(b"DA").map(untext).unwrap_or_default();
    let w: Vec<&str> = da.split_whitespace().collect();
    let before = |op: &str, n: usize| w.iter().position(|x| *x == op).filter(|p| *p >= n).map(|p| w[p - n..p].iter().map(|x| x.parse::<f64>().unwrap_or(0.)).collect::<Vec<_>>());
    let color = before("rg", 3).or_else(|| before("g", 1).map(|g| vec![g[0]; 3])).unwrap_or(vec![0.; 3]);
    let said = d.get(b"Contents").and_then(|o| doc.dereference(o)).map(|o| untext(o.1)).unwrap_or_default();
    Ok(TextBox {
        area: view.rect(&area),
        tip: (cl.len() >= 4).then(|| view.apply(pt(cl[0], cl[1]))),
        text: said.replace("\r\n", "\n").replace('\r', "\n"),
        lines: vec![],
        size: before("Tf", 1).map(|s| s[0]).filter(|s| *s > 0.).unwrap_or(12.),
        color: [0, 1, 2].map(|k| (color[k] * 255.).round() as u8),
    })
}

pub enum Target {
    Url(String),
    Page(usize),
}
pub fn add_link(doc: &mut Document, i: usize, r: &Rect, to: &Target) -> Result<()> {
    let mut a = dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => rect(r), "F" => 4, "Border" => vec![0.into(), 0.into(), 0.into()] };
    match to {
        Target::Url(u) => {
            let u = u.trim();
            let u = if u.contains("://") || u.starts_with("mailto:") { u.to_string() } else if u.contains('@') && !u.contains('/') { format!("mailto:{u}") } else { format!("https://{u}") };
            if !["http://", "https://", "mailto:"].iter().any(|p| u.to_lowercase().starts_with(p)) || !u.is_ascii() {
                bail!("Use a web address or an email address.");
            }
            a.set("A", dictionary! { "S" => "URI", "URI" => text(&u) });
        }
        Target::Page(p) => a.set("Dest", vec![page_id(doc, *p)?.into(), "Fit".into()]),
    }
    add_annot(doc, i, a).map(|_| ())
}

// -------------------------------------------------------------------- bookmarks

/// Bookmark objects in the order they are listed.
fn marks(doc: &Document) -> Vec<(ObjectId, ObjectId)> {
    fn walk(doc: &Document, parent: ObjectId, out: &mut Vec<(ObjectId, ObjectId)>, depth: usize) {
        let mut cur = doc.get_dictionary(parent).and_then(|d| d.get(b"First")).and_then(|f| f.as_reference()).ok();
        while let Some(c) = cur {
            if out.len() > 5000 || depth > 12 || out.iter().any(|o| o.0 == c) {
                return;
            }
            out.push((c, parent));
            walk(doc, c, out, depth + 1);
            cur = doc.get_dictionary(c).and_then(|d| d.get(b"Next")).and_then(|f| f.as_reference()).ok();
        }
    }
    let mut v = vec![];
    if let Some(r) = doc.catalog().ok().and_then(|c| c.get(b"Outlines").ok()?.as_reference().ok()) {
        walk(doc, r, &mut v, 0);
    }
    v
}
fn relink(doc: &mut Document, parent: ObjectId, kids: &[ObjectId]) -> Result<()> {
    for (n, k) in kids.iter().enumerate() {
        let d = doc.get_object_mut(*k)?.as_dict_mut()?;
        d.set("Parent", parent);
        for (key, at) in [("Prev", n.checked_sub(1)), ("Next", Some(n + 1))] {
            match at.and_then(|a| kids.get(a)) {
                Some(o) => d.set(key, *o),
                None => {
                    d.remove(key.as_bytes());
                }
            }
        }
    }
    let p = doc.get_object_mut(parent)?.as_dict_mut()?;
    match (kids.first(), kids.last()) {
        (Some(a), Some(b)) => {
            p.set("First", *a);
            p.set("Last", *b);
            p.set("Count", kids.len() as i64);
        }
        _ => {
            for k in [&b"First"[..], b"Last", b"Count"] {
                p.remove(k);
            }
        }
    }
    Ok(())
}
fn siblings(list: &[(ObjectId, ObjectId)], parent: ObjectId) -> Vec<ObjectId> {
    list.iter().filter(|m| m.1 == parent).map(|m| m.0).collect()
}
/// New bookmark after number `after`, or at the end.
pub fn add_bookmark(doc: &mut Document, after: Option<usize>, title: &str, page: usize) -> Result<()> {
    let root = catalog_part(doc, "Outlines", dictionary! { "Type" => "Outlines" })?;
    let list = marks(doc);
    let dest = vec![page_id(doc, page)?.into(), "Fit".into()];
    let id = doc.add_object(dictionary! { "Title" => text(title), "Dest" => dest });
    let (parent, prev) = after.and_then(|a| list.get(a)).map(|m| (m.1, Some(m.0))).unwrap_or((root, None));
    let mut kids = siblings(&list, parent);
    let at = prev.and_then(|p| kids.iter().position(|k| *k == p)).map(|p| p + 1).unwrap_or(kids.len());
    kids.insert(at, id);
    relink(doc, parent, &kids)
}
/// One bookmark at the end for a joined file, holding that file's own bookmarks.
pub fn append_outline(doc: &mut Document, title: &str, page: ObjectId, inner: Option<ObjectId>) -> Result<()> {
    let root = catalog_part(doc, "Outlines", dictionary! { "Type" => "Outlines" })?;
    let mut top = siblings(&marks(doc), root);
    let id = doc.add_object(dictionary! { "Title" => text(title), "Dest" => vec![page.into(), "Fit".into()] });
    let mut kids = vec![];
    let mut cur = inner.and_then(|o| doc.get_dictionary(o).ok()?.get(b"First").ok()?.as_reference().ok());
    while let Some(c) = cur.filter(|c| !kids.contains(c) && kids.len() < 5000) {
        kids.push(c);
        cur = doc.get_dictionary(c).ok().and_then(|d| d.get(b"Next").ok()?.as_reference().ok());
    }
    kids.retain(|k| doc.get_dictionary(*k).is_ok());
    relink(doc, id, &kids)?;
    if !kids.is_empty() {
        // Closed until clicked
        doc.get_object_mut(id)?.as_dict_mut()?.set("Count", -(kids.len() as i64));
    }
    top.push(id);
    relink(doc, root, &top)
}
pub fn rename_bookmark(doc: &mut Document, n: usize, title: &str) -> Result<()> {
    let id = marks(doc).get(n).ok_or_else(|| anyhow!("That bookmark is gone."))?.0;
    doc.get_object_mut(id)?.as_dict_mut()?.set("Title", text(title));
    Ok(())
}
/// Where a moved bookmark goes, next to another one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Before,
    After,
    /// As the last bookmark inside it
    Inside,
}
/// Move bookmark `n`, with the bookmarks inside it, before, after or into bookmark `to`.
/// Numbers count bookmarks top to bottom as listed, nested ones included.
pub fn move_bookmark(doc: &mut Document, n: usize, to: usize, place: Place) -> Result<()> {
    let list = marks(doc);
    let (id, from) = *list.get(n).ok_or_else(|| anyhow!("That bookmark is gone."))?;
    let (target, target_parent) = *list.get(to).ok_or_else(|| anyhow!("That bookmark is gone."))?;
    if id == target {
        return Ok(());
    }
    // Never into itself, or into a bookmark inside it.
    let parent_of = |x: ObjectId| list.iter().find(|m| m.0 == x).map(|m| m.1);
    let mut up = Some(target);
    while let Some(u) = up {
        if u == id {
            anyhow::bail!("A bookmark can't go inside itself.");
        }
        up = parent_of(u);
    }
    relink(doc, from, &siblings(&list, from).into_iter().filter(|k| *k != id).collect::<Vec<_>>())?;
    let (parent, mut kids) = match place {
        Place::Inside => (target, siblings(&list, target)),
        _ => (target_parent, siblings(&list, target_parent)),
    };
    kids.retain(|k| *k != id);
    let at = match place {
        Place::Inside => kids.len(),
        Place::Before => kids.iter().position(|k| *k == target).unwrap_or(0),
        Place::After => kids.iter().position(|k| *k == target).map(|p| p + 1).unwrap_or(kids.len()),
    };
    kids.insert(at, id);
    relink(doc, parent, &kids)
}
/// Point bookmark `n` at a page (counted from 0), the whole page in view.
pub fn set_bookmark_page(doc: &mut Document, n: usize, page: usize) -> Result<()> {
    let id = marks(doc).get(n).ok_or_else(|| anyhow!("That bookmark is gone."))?.0;
    let dest = vec![page_id(doc, page)?.into(), "Fit".into()];
    let d = doc.get_object_mut(id)?.as_dict_mut()?;
    // A bookmark goes either to its Dest or runs its action; the new page must win.
    d.remove(b"A");
    d.set("Dest", dest);
    Ok(())
}
pub fn delete_bookmark(doc: &mut Document, n: usize) -> Result<()> {
    let list = marks(doc);
    let (id, parent) = *list.get(n).ok_or_else(|| anyhow!("That bookmark is gone."))?;
    let kids: Vec<ObjectId> = siblings(&list, parent).into_iter().filter(|k| *k != id).collect();
    relink(doc, parent, &kids)
}

// -------------------------------------------------------------------- attachments

fn name_pairs(doc: &Document, d: &Dictionary, out: &mut Vec<(String, Object)>, depth: usize) {
    let arr = |k: &[u8]| d.get(k).ok().and_then(|o| doc.dereference(o).ok()).and_then(|o| o.1.as_array().ok()).cloned().unwrap_or_default();
    for p in arr(b"Names").chunks_exact(2) {
        out.push((untext(&p[0]), p[1].clone()));
    }
    if depth < 16 {
        for k in arr(b"Kids") {
            if let Ok((_, Object::Dictionary(k))) = doc.dereference(&k) {
                name_pairs(doc, k, out, depth + 1);
            }
        }
    }
}
fn files(doc: &Document) -> Vec<(String, Object)> {
    let mut v = vec![];
    if let Some(e) = doc.catalog().ok().and_then(|c| dict(doc, c, b"Names")).and_then(|n| dict(doc, n, b"EmbeddedFiles")) {
        name_pairs(doc, e, &mut v, 0);
    }
    v
}
pub fn attachments(doc: &Document) -> Vec<(String, Vec<u8>)> {
    files(doc)
        .into_iter()
        .filter_map(|(key, spec)| {
            let d = doc.dereference(&spec).ok()?.1.as_dict().ok()?;
            let name = d.get(b"UF").or(d.get(b"F")).map(untext).ok().filter(|n| !n.is_empty()).unwrap_or(key);
            let ef = dict(doc, d, b"EF")?;
            let s = doc.dereference(ef.get(b"F").or(ef.get(b"UF")).ok()?).ok()?.1.as_stream().ok()?;
            let data = if s.dict.has(b"Filter") { s.decompressed_content().ok()? } else { s.content.clone() };
            // Never let a stored name point outside the folder it is saved to.
            let safe = name.rsplit(['/', '\\']).next().unwrap_or("").replace([':', '\0'], "_");
            Some((if safe.is_empty() || safe.starts_with('.') { format!("file{safe}") } else { safe }, data))
        })
        .collect()
}
fn store_files(doc: &mut Document, mut v: Vec<(String, Object)>) -> Result<()> {
    v.sort_by(|a, b| a.0.cmp(&b.0));
    let names = catalog_part(doc, "Names", Dictionary::new())?;
    // Each file description is kept as its own object, which is what most readers expect.
    let list: Vec<Object> = v.into_iter().flat_map(|(k, o)| {
        let o = if matches!(o, Object::Dictionary(_)) { Object::Reference(doc.add_object(o)) } else { o };
        [text(&k), o]
    }).collect();
    doc.get_object_mut(names)?.as_dict_mut()?.set("EmbeddedFiles", dictionary! { "Names" => list });
    Ok(())
}
pub fn attach(doc: &mut Document, name: &str, data: Vec<u8>) -> Result<()> {
    let n = data.len() as i64;
    let mut s = Stream::new(dictionary! { "Type" => "EmbeddedFile", "Params" => dictionary! { "Size" => n } }, data);
    let _ = s.compress();
    let s = doc.add_object(s);
    let spec = doc.add_object(dictionary! { "Type" => "Filespec", "F" => text(name), "UF" => text(name), "EF" => dictionary! { "F" => s } });
    let mut v = files(doc);
    let key = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name} {n}") }).find(|k| v.iter().all(|x| x.0 != *k)).unwrap();
    v.push((key, spec.into()));
    store_files(doc, v)
}
pub fn detach(doc: &mut Document, n: usize) -> Result<()> {
    let mut v = files(doc);
    if n < v.len() {
        v.remove(n);
    }
    store_files(doc, v)
}

// -------------------------------------------------------------------- properties

pub const INFO: [&str; 4] = ["Title", "Author", "Subject", "Keywords"];
pub fn info(doc: &Document) -> [String; 4] {
    let d = doc.trailer.get(b"Info").and_then(|i| doc.dereference(i)).ok().and_then(|i| i.1.as_dict().ok());
    INFO.map(|k| d.and_then(|d| doc.dereference(d.get(k.as_bytes()).ok()?).ok()).map(|o| untext(o.1)).unwrap_or_default())
}
pub fn set_info(doc: &mut Document, v: &[String; 4]) -> Result<()> {
    let mut d = doc.trailer.get(b"Info").and_then(|i| doc.dereference(i)).ok().and_then(|i| i.1.as_dict().ok()).cloned().unwrap_or_default();
    for (k, v) in INFO.iter().zip(v) {
        if v.trim().is_empty() {
            d.remove(k.as_bytes());
        } else {
            d.set(*k, text(v.trim()));
        }
    }
    let id = doc.add_object(d);
    doc.trailer.set("Info", id);
    // The XML copy would otherwise contradict the new values.
    doc.catalog_mut()?.remove(b"Metadata");
    Ok(())
}

// -------------------------------------------------------------------- video, sound, 3D

pub const MEDIA: [&str; 29] = ["mp4", "m4v", "mov", "mkv", "webm", "avi", "mpg", "mpeg", "wmv", "flv", "ogv", "mp3", "m4a", "aac", "wav", "ogg", "oga", "opus", "flac", "aif", "wma", "u3d", "prc", "glb", "gltf", "stl", "obj", "step", "stp"];
fn ending(name: &str) -> String {
    name.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default()
}
/// Put a video, sound or 3D file on a page. Other PDF apps that can play video do so in place.
pub fn add_media(doc: &mut Document, i: usize, r: &Rect, view: &Mat, name: &str, data: Vec<u8>) -> Result<()> {
    let end = ending(name);
    let k = MEDIA.iter().position(|m| *m == end).ok_or_else(|| anyhow!("That is not a video, sound or 3D file."))?;
    let (kind, word) = match end.as_str() {
        "mp4" | "m4v" => ("video/mp4", "Video"), "mov" => ("video/quicktime", "Video"), "webm" => ("video/webm", "Video"), "avi" => ("video/avi", "Video"), "mpg" | "mpeg" => ("video/mpeg", "Video"), "wmv" => ("video/x-ms-wmv", "Video"),
        "mp3" => ("audio/mpeg", "Sound"), "wav" => ("audio/wav", "Sound"), "m4a" | "aac" => ("audio/mp4", "Sound"),
        _ if k < 11 => ("video/x-matroska", "Video"), _ if k < 21 => ("audio/ogg", "Sound"), _ => ("model/octet-stream", "3D Model"),
    };
    let n = data.len() as i64;
    let file = doc.add_object(Stream::new(dictionary! { "Type" => "EmbeddedFile", "Subtype" => Object::Name(kind.as_bytes().to_vec()), "Params" => dictionary! { "Size" => n } }, data));
    let spec = doc.add_object(dictionary! { "Type" => "Filespec", "F" => text(name), "UF" => text(name), "EF" => dictionary! { "F" => file } });
    let (w, h) = (r.w(), r.h());
    let (cx, cy, s) = (w / 2., h / 2. + 6., (w.min(h) * 0.2).min(26.));
    let label = format!("{word}: {}", name.chars().take(((w - 16.) / 5.) as usize).collect::<String>());
    let label = winansi(&label).unwrap_or_else(|_| word.to_string());
    let body = format!("0.13 0.16 0.16 rg 0 0 {w:.2} {h:.2} re f 0.05 0.49 0.45 rg {:.2} {:.2} {:.2} {:.2} re f 1 g {:.2} {:.2} m {:.2} {:.2} l {:.2} {cy:.2} l f BT /Helv 9 Tf 0.9 g 8 8 Td ({label}) Tj ET", cx - s * 1.3, cy - s, s * 2.6, s * 2., cx - s * 0.4, cy - s * 0.55, cx - s * 0.4, cy + s * 0.55, cx + s * 0.6);
    let helv = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let inv = view.inv();
    let turn = Mat::new(1., 0., 0., -1., 0., 0.).then(&Mat { e: 0., f: 0., ..inv });
    let ap = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), Object::Real(w as f32), Object::Real(h as f32)], "Matrix" => [turn.a, turn.b, turn.c, turn.d, 0., 0.].iter().map(|v| Object::Real(*v as f32)).collect::<Vec<_>>(), "Resources" => dictionary! { "Font" => dictionary! { "Helv" => helv } } }, body.into_bytes()));
    let mut a = dictionary! { "Type" => "Annot", "Rect" => rect(&inv.rect(r)), "F" => 4, "Contents" => text(name), "AP" => dictionary! { "N" => ap } };
    if k < 21 {
        a.set("Subtype", "Screen");
        a.set("T", text(name));
        a.set("P", page_id(doc, i)?);
        let id = add_annot(doc, i, a)?;
        let clip = dictionary! { "Type" => "MediaClip", "S" => "MCD", "N" => text(name), "CT" => text(kind), "D" => spec, "P" => dictionary! { "TF" => Object::string_literal("TEMPACCESS") } };
        let play = dictionary! { "Type" => "Rendition", "S" => "MR", "N" => text(name), "C" => clip, "P" => dictionary! { "BE" => dictionary! { "C" => true } } };
        doc.get_object_mut(id)?.as_dict_mut()?.set("A", dictionary! { "Type" => "Action", "S" => "Rendition", "OP" => 0, "AN" => id, "R" => play });
    } else {
        a.set("Subtype", "FileAttachment");
        a.set("FS", spec);
        add_annot(doc, i, a)?;
    }
    if doc.version.as_str() < "1.5" {
        doc.version = "1.5".into();
    }
    Ok(())
}
/// The video, sound or 3D file behind box number `index` on page `i`, made by any app
pub fn media_at(doc: &Document, i: usize, index: usize) -> Option<(String, Vec<u8>)> {
    let p = doc.get_dictionary(page_id(doc, i).ok()?).ok()?;
    let d = doc.dereference(doc.dereference(p.get(b"Annots").ok()?).ok()?.1.as_array().ok()?.get(index)?).ok()?.1.as_dict().ok()?;
    let sub = d.get(b"Subtype").ok()?.as_name().ok()?;
    let data = |o: &Object| { let s = doc.dereference(o).ok()?.1.as_stream().ok()?; if s.dict.has(b"Filter") { s.decompressed_content().ok() } else { Some(s.content.clone()) } };
    let file = |spec: &Object| {
        let f = doc.dereference(spec).ok()?.1.as_dict().ok()?;
        let name = f.get(b"UF").or(f.get(b"F")).map(untext).unwrap_or_default();
        let name = name.rsplit(['/', '\\']).next().unwrap_or("").replace([':', '\0'], "_");
        // Only things a player opens, never programs.
        if !MEDIA.contains(&ending(&name).as_str()) || name.starts_with(['.', '-']) {
            return None;
        }
        let ef = dict(doc, f, b"EF")?;
        Some((name, data(ef.get(b"F").or(ef.get(b"UF")).ok()?)?))
    };
    match sub {
        b"FileAttachment" => file(d.get(b"FS").ok()?),
        b"Screen" => file(dict(doc, dict(doc, dict(doc, d, b"A")?, b"R")?, b"C")?.get(b"D").ok()?),
        b"Movie" => file(dict(doc, d, b"Movie")?.get(b"F").ok()?),
        b"RichMedia" => {
            let names = dict(doc, dict(doc, d, b"RichMediaContent")?, b"Assets")?;
            let list = doc.dereference(names.get(b"Names").ok()?).ok()?.1.as_array().ok()?;
            list.iter().skip(1).step_by(2).find_map(file)
        }
        b"3D" => {
            let o = d.get(b"3DD").ok()?;
            let s = doc.dereference(o).ok()?.1.as_stream().ok()?;
            Some((format!("model.{}", if s.dict.get(b"Subtype").ok()?.as_name().ok()? == b"PRC" { "prc" } else { "u3d" }), data(o)?))
        }
        _ => None,
    }
}
