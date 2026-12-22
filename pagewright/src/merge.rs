//! Joining PDFs without losing what surrounds the pages: form fields stay fillable, links keep
//! working, bookmarks and hidden layers come along.
use crate::structure::{append_outline, catalog_part, text, untext};
use anyhow::{anyhow, Result};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};

fn get<'a>(doc: &'a Document, d: &'a Dictionary, k: &[u8]) -> Option<&'a Object> {
    Some(doc.dereference(d.get(k).ok()?).ok()?.1)
}
fn list(doc: &Document, d: &Dictionary, k: &[u8]) -> Vec<Object> {
    get(doc, d, k).and_then(|o| o.as_array().ok()).cloned().unwrap_or_default()
}
fn part(doc: &Document, d: &Dictionary, k: &[u8]) -> Dictionary {
    get(doc, d, k).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default()
}
/// Pages may inherit their size and resources from the tree; write them on the page itself.
fn settle_pages(doc: &mut Document) -> Result<Vec<ObjectId>> {
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for id in &ids {
        for k in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
            let mut cur = *id;
            for _ in 0..32 {
                let d = doc.get_dictionary(cur)?;
                if let Ok(v) = d.get(k).cloned() {
                    if cur != *id {
                        doc.get_object_mut(*id)?.as_dict_mut()?.set(k, v);
                    }
                    break;
                }
                match d.get(b"Parent").and_then(|p| p.as_reference()) {
                    Ok(p) => cur = p,
                    Err(_) => break,
                }
            }
        }
    }
    Ok(ids)
}
fn named(doc: &Document, d: &Dictionary, out: &mut HashMap<Vec<u8>, Object>, depth: usize) {
    for p in list(doc, d, b"Names").chunks_exact(2) {
        if let (Ok(Object::String(k, _)), Ok((_, v))) = (doc.dereference(&p[0]).map(|x| x.1), doc.dereference(&p[1])) {
            out.insert(k.clone(), v.clone());
        }
    }
    if depth < 16 {
        for k in list(doc, d, b"Kids") {
            if let Ok((_, Object::Dictionary(k))) = doc.dereference(&k) {
                named(doc, k, out, depth + 1);
            }
        }
    }
}
/// Links by name would clash between files, so point them straight at their page.
fn settle_links(doc: &mut Document) {
    let Ok(cat) = doc.catalog().cloned() else { return };
    let mut names = HashMap::new();
    named(doc, &part(doc, &part(doc, &cat, b"Names"), b"Dests"), &mut names, 0);
    for (k, v) in part(doc, &cat, b"Dests").iter() {
        if let Ok((_, v)) = doc.dereference(v) {
            names.insert(k.clone(), v.clone());
        }
    }
    let look = |o: &Object| -> Option<Object> {
        let k = match o {
            Object::String(s, _) => s,
            Object::Name(n) => n,
            _ => return None,
        };
        Some(match names.get(k)? {
            Object::Dictionary(d) => d.get(b"D").ok()?.clone(),
            o => o.clone(),
        })
    };
    for o in doc.objects.values_mut() {
        let Ok(d) = o.as_dict_mut() else { continue };
        if let Some(n) = d.get(b"Dest").ok().and_then(look) {
            d.set("Dest", n);
        }
        let fix = |a: &mut Dictionary| {
            if a.get(b"S").and_then(|s| s.as_name()).is_ok_and(|s| s == b"GoTo") {
                if let Some(n) = a.get(b"D").ok().and_then(look) {
                    a.set("D", n);
                }
            }
        };
        fix(d);
        if let Ok(Object::Dictionary(a)) = d.get_mut(b"A") {
            fix(a);
        }
    }
}
/// The field and everything below it
fn below(doc: &Document, o: &Object, out: &mut Vec<ObjectId>) {
    if let Ok(id) = o.as_reference() {
        if out.len() < 100_000 && !out.contains(&id) {
            out.push(id);
            if let Ok(d) = doc.get_dictionary(id) {
                list(doc, d, b"Kids").iter().for_each(|k| below(doc, k, out));
            }
        }
    }
}
fn join_forms(base: &mut Document, src: &Document, form: &Dictionary) -> Result<()> {
    let mut add = list(src, form, b"Fields");
    // A signature covers one whole file; in a new one only its picture can stay.
    add.retain(|f| !src.dereference(f).ok().and_then(|f| f.1.as_dict().ok()).is_some_and(|d| d.get(b"FT").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Sig")));
    if add.is_empty() {
        return Ok(());
    }
    let id = catalog_part(base, "AcroForm", dictionary! {})?;
    let mine = base.get_dictionary(id)?.clone();
    let mut fields = list(base, &mine, b"Fields");
    let name = |doc: &Document, f: &Object| doc.dereference(f).ok().and_then(|f| f.1.as_dict().ok()?.get(b"T").ok().map(untext));
    let mut taken: HashSet<String> = fields.iter().filter_map(|f| name(base, f)).collect();
    // Fields with one name share one answer, so a second copy of a form needs new names.
    for f in &add {
        if let (Some(n), Ok(id)) = (name(base, f), f.as_reference()) {
            let new = (1..).map(|k| if k == 1 { n.clone() } else { format!("{n} {k}") }).find(|x| !taken.contains(x)).unwrap();
            if new != n {
                base.get_object_mut(id)?.as_dict_mut()?.set("T", text(&new));
            }
            taken.insert(new);
        }
    }
    // Answers are drawn with fonts listed by name.
    let (mut dr, theirs) = (part(base, &mine, b"DR"), part(base, form, b"DR"));
    let mut fonts = part(base, &dr, b"Font");
    let mut renamed = vec![];
    for (k, v) in part(base, &theirs, b"Font").iter() {
        let face = |o: &Object| base.dereference(o).ok().and_then(|f| f.1.as_dict().ok()?.get(b"BaseFont").ok().cloned());
        match fonts.get(k) {
            Ok(old) if old == v || face(old) == face(v) => {}
            Ok(_) => {
                let n = (2..).map(|n| [k.as_slice(), format!("x{n}").as_bytes()].concat()).find(|n| !fonts.has(n)).unwrap();
                renamed.push((k.clone(), n.clone()));
                fonts.set(n, v.clone());
            }
            Err(_) => fonts.set(k.clone(), v.clone()),
        }
    }
    for (k, v) in theirs.iter() {
        if !dr.has(k) {
            dr.set(k.clone(), v.clone());
        }
    }
    dr.set("Font", fonts);
    let mut all = vec![];
    add.iter().for_each(|f| below(base, f, &mut all));
    let da = form.get(b"DA").cloned().ok();
    for id in all {
        let Ok(d) = base.get_object_mut(id).and_then(|o| o.as_dict_mut()) else { continue };
        if let (false, true, Some(da)) = (d.has(b"DA"), d.has(b"FT"), &da) {
            d.set("DA", da.clone());
        }
        if let Ok(Object::String(s, _)) = d.get_mut(b"DA") {
            for (a, b) in &renamed {
                let mut words: Vec<Vec<u8>> = s.split(|c| c.is_ascii_whitespace()).map(|w| w.to_vec()).collect();
                words.iter_mut().filter(|w| w.first() == Some(&b'/') && w[1..] == a[..]).for_each(|w| *w = [b"/", b.as_slice()].concat());
                *s = words.join(&b' ');
            }
        }
    }
    fields.extend(add);
    let mut co = list(base, &mine, b"CO");
    co.extend(list(src, form, b"CO"));
    let need = [&mine, form].iter().any(|f| f.get(b"NeedAppearances").and_then(|n| n.as_bool()).unwrap_or(false));
    let d = base.get_object_mut(id)?.as_dict_mut()?;
    d.set("Fields", fields);
    d.set("DR", dr);
    d.remove(b"XFA");
    if !co.is_empty() {
        d.set("CO", co);
    }
    if need {
        d.set("NeedAppearances", true);
    }
    Ok(())
}
fn join_layers(base: &mut Document, theirs: Dictionary) -> Result<()> {
    if theirs.is_empty() {
        return Ok(());
    }
    let mut p = part(base, base.catalog()?, b"OCProperties");
    if p.is_empty() {
        p = theirs;
    } else {
        let more = |base: &Document, a: &mut Dictionary, b: &Dictionary, k: &str| {
            let v = [list(base, a, k.as_bytes()), list(base, b, k.as_bytes())].concat();
            if !v.is_empty() {
                a.set(k, v);
            }
        };
        more(base, &mut p, &theirs, "OCGs");
        let (mut a, b) = (part(base, &p, b"D"), part(base, &theirs, b"D"));
        for k in ["ON", "OFF", "Order", "Locked", "RBGroups", "AS"] {
            more(base, &mut a, &b, k);
        }
        if b.get(b"BaseState").and_then(|s| s.as_name()).is_ok_and(|s| s == b"OFF") {
            let on = list(base, &b, b"ON");
            let off: Vec<Object> = [list(base, &a, b"OFF"), list(base, &theirs, b"OCGs").into_iter().filter(|o| !on.contains(o)).collect()].concat();
            a.set("OFF", off);
        }
        p.set("D", a);
    }
    base.catalog_mut()?.set("OCProperties", p);
    Ok(())
}

/// Put every page of `src` into `base` before page `at`. With a title, the bookmarks of `src`
/// come along under one bookmark of that name.
pub fn graft_pages(base: &mut Document, mut src: Document, at: usize, title: Option<&str>) -> Result<()> {
    settle_links(&mut src);
    src.renumber_objects_with(base.max_id + 1);
    let ids = settle_pages(&mut src)?;
    let mut all = settle_pages(base)?;
    let root = base.catalog()?.get(b"Pages")?.as_reference().map_err(|_| anyhow!("This PDF has no page list."))?;
    let cat = src.catalog()?.clone();
    let form = part(&src, &cat, b"AcroForm");
    let layers = part(&src, &cat, b"OCProperties");
    let outline = cat.get(b"Outlines").and_then(|o| o.as_reference()).ok();
    base.max_id = src.max_id;
    for (id, o) in &src.objects {
        let mut o = o.clone();
        // Accessibility tags are numbered per file and the tree they point into stays behind.
        if let Ok(d) = o.as_dict_mut() {
            d.remove(b"StructParents");
            d.remove(b"StructParent");
        }
        base.objects.insert(*id, o);
    }
    let at = at.min(all.len());
    all.splice(at..at, ids.iter().copied());
    for id in &all {
        base.get_object_mut(*id)?.as_dict_mut()?.set("Parent", root);
    }
    let d = base.get_object_mut(root)?.as_dict_mut()?;
    d.set("Count", all.len() as i64);
    d.set("Kids", all.into_iter().map(Object::Reference).collect::<Vec<_>>());
    for k in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
        d.remove(k);
    }
    join_forms(base, &src, &form)?;
    join_layers(base, layers)?;
    if let (Some(t), Some(first)) = (title, ids.first()) {
        append_outline(base, t, *first, outline)?;
    }
    Ok(())
}
