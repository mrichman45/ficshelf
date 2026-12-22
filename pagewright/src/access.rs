//! Accessibility: tags that tell screen readers what is a heading, a paragraph or a picture.
use crate::content;
use crate::engine::*;
use crate::geom::*;
use crate::structure::{self, catalog_part, text, untext};
use anyhow::Result;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct Facts {
    pub title: String,
    pub lang: String,
    pub tagged: bool,
    /// Pages with no readable text
    pub scans: Vec<usize>,
    /// Every picture: page, number on that page, description
    pub pictures: Vec<(usize, usize, String)>,
    pub unnamed_fields: usize,
    pub pages: usize,
    pub bookmarks: bool,
}
pub fn look(d: &Pdf) -> Result<Facts> {
    let doc = Document::load_mem(&d.save()?)?;
    let cat = doc.catalog()?;
    let ids = doc.get_pages();
    let mut f = Facts { title: structure::info(&doc)[0].clone(), lang: cat.get(b"Lang").map(untext).unwrap_or_default(), tagged: cat.has(b"StructTreeRoot"), pages: d.page_count(), bookmarks: !d.outline().is_empty(), ..Default::default() };
    f.unnamed_fields = structure::fields(&doc).iter().filter(|x| !doc.get_dictionary(x.id).is_ok_and(|d| d.has(b"TU"))).count();
    let known = known(&doc);
    for i in 0..f.pages {
        let (w, h) = d.page_size(i);
        if d.chars(i)?.iter().all(|c| c.c.is_whitespace() || c.c.is_control()) && d.render(i, 0.3, false, false)?.pixels().any(|p| p[0] < 200) {
            f.scans.push(i);
        }
        for (n, _) in d.items(i)?.iter().filter(|x| x.kind == ItemKind::Image && x.rect.w() > 8. && x.rect.h() > 8. && x.rect.w() * x.rect.h() < w * h * 0.95).enumerate() {
            f.pictures.push((i, n, ids.get(&(i as u32 + 1)).and_then(|id| known.get(&(*id, n))).cloned().unwrap_or_default()));
        }
        d.trim_pages(16);
    }
    Ok(f)
}
/// Descriptions written earlier by this app
fn known(doc: &Document) -> BTreeMap<(ObjectId, usize), String> {
    doc.objects.values().filter_map(|o| {
        let d = o.as_dict().ok()?;
        let n = d.get(b"PWNum").ok()?.as_i64().ok()? as usize;
        Some(((d.get(b"Pg").ok()?.as_reference().ok()?, n), d.get(b"Alt").map(untext).unwrap_or_default()))
    }).collect()
}

/// Reading order: columns left to right, each from top to bottom.
pub fn order(mut v: Vec<(Rect, usize)>, depth: usize) -> Vec<usize> {
    if v.len() < 2 || depth > 12 {
        return v.into_iter().map(|x| x.1).collect();
    }
    // Widest clean gap across the whole group, first side by side, then stacked.
    let gap = |v: &[(Rect, usize)], side: bool, least: f64| {
        let mut s: Vec<(f64, f64)> = v.iter().map(|(r, _)| if side { (r.x0, r.x1) } else { (r.y0, r.y1) }).collect();
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut end, mut best) = (s[0].1, None::<(f64, f64)>);
        for (a, b) in &s[1..] {
            if *a - end > best.map(|b| b.0).unwrap_or(least) {
                best = Some((*a - end, (*a + end) / 2.));
            }
            end = end.max(*b);
        }
        best.map(|b| b.1)
    };
    for (side, least) in [(true, 8.), (false, 0.)] {
        if let Some(at) = gap(&v, side, least) {
            let (a, b): (Vec<_>, Vec<_>) = v.iter().partition(|(r, _)| if side { r.x1 <= at } else { r.y1 <= at });
            // A single number beside a paragraph is not a column.
            if !side || (a.len() > 1 && b.len() > 1) {
                return [order(a, depth + 1), order(b, depth + 1)].concat();
            }
        }
    }
    v.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0).then(a.0.x0.total_cmp(&b.0.x0)));
    v.into_iter().map(|x| x.1).collect()
}

/// Pieces of text that stand in rows and columns: rows of cells, each cell the pieces in it
pub struct Table {
    pub area: Rect,
    pub rows: Vec<Vec<Vec<usize>>>,
    pub head: bool,
}
/// `cells`: box, number, words, bold
pub fn tables(cells: &[(Rect, usize, String, bool)], wide: f64) -> Vec<Table> {
    let mut v: Vec<&(Rect, usize, String, bool)> = cells.iter().filter(|c| !c.2.trim().is_empty() && c.0.w() < wide * 0.5 && c.2.chars().count() < 90).collect();
    v.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
    let mut rows: Vec<(Rect, Vec<&(Rect, usize, String, bool)>)> = vec![];
    for c in v {
        match rows.last_mut() {
            Some((r, l)) if c.0.y0 < r.y0 + (r.y1 - r.y0) * 0.6 => {
                *r = r.union(&c.0);
                l.push(c);
            }
            _ => rows.push((c.0, vec![c])),
        }
    }
    // Text outside these rows, such as a paragraph, also ends a table.
    let blocks = |a: f64, b: f64| cells.iter().any(|c| (c.0.y0 + c.0.y1) / 2. > a && (c.0.y0 + c.0.y1) / 2. < b);
    let (mut out, mut k) = (vec![], 0);
    while k < rows.len() {
        let mut end = k;
        while end < rows.len() && rows[end].1.len() > 1 && (end == k || (rows[end].0.y0 - rows[end - 1].0.y1 < rows[end].0.h().max(rows[end - 1].0.h()) * 2.2 && !blocks(rows[end - 1].0.y1, rows[end].0.y0))) {
            end += 1;
        }
        let group = &rows[k..end];
        k = end.max(k + 1);
        if group.len() < 3 {
            continue;
        }
        // Columns are what is left after squashing every row onto one line.
        let mut x: Vec<(f64, f64)> = group.iter().flat_map(|r| r.1.iter().map(|c| (c.0.x0, c.0.x1))).collect();
        x.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cols: Vec<(f64, f64)> = vec![];
        for (a, b) in x {
            match cols.last_mut() { Some(c) if a < c.1 + 2. => c.1 = c.1.max(b), _ => cols.push((a, b)) }
        }
        let filled: usize = group.iter().map(|r| r.1.len()).sum();
        if cols.len() < 2 || filled * 10 < group.len() * cols.len() * 6 {
            continue;
        }
        let digits = |s: &str| s.chars().any(|c| c.is_ascii_digit());
        let first = &group[0].1;
        let head = first.iter().all(|c| c.3) && !group[1].1.iter().all(|c| c.3) || !first.iter().any(|c| digits(&c.2)) && group[1..].iter().filter(|r| r.1.iter().any(|c| digits(&c.2))).count() * 2 > group.len() - 1;
        out.push(Table {
            area: group.iter().skip(1).fold(group[0].0, |a, r| a.union(&r.0)),
            rows: group.iter().map(|r| cols.iter().map(|c| { let mut l: Vec<_> = r.1.iter().filter(|p| (p.0.x0 + p.0.x1) / 2. >= c.0 && (p.0.x0 + p.0.x1) / 2. <= c.1).collect(); l.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0).then(a.0.x0.total_cmp(&b.0.x0))); l.iter().map(|p| p.1).collect() }).collect()).collect(),
            head,
        });
    }
    out
}

/// Add tags from scratch. Returns pages that could not be tagged.
pub fn tag(d: &mut Pdf, title: &str, lang: &str, alts: &BTreeMap<(usize, usize), String>) -> Result<usize> {
    struct Piece {
        kind: &'static str,
        area: Rect,
        objs: Vec<usize>,
        pic: Option<usize>,
    }
    let mut pages = vec![];
    // The size most text uses is body text; clearly larger is a heading.
    let mut sizes: BTreeMap<i64, usize> = BTreeMap::new();
    for i in 0..d.page_count() {
        let (w, h) = d.page_size(i);
        let paras = d.paras(i)?;
        paras.iter().for_each(|p| *sizes.entry((p.style.size * 2.).round() as i64).or_default() += p.text.len());
        let items = d.items(i)?;
        let mut v: Vec<Piece> = paras.iter().map(|p| Piece { kind: "P", area: p.rect, objs: p.as_item().objs, pic: None }).collect();
        let look: Vec<(f64, bool, usize)> = paras.iter().map(|p| (p.style.size, p.style.bold, p.text.len())).collect();
        for x in items.iter().filter(|x| x.kind != ItemKind::Image && !paras.iter().any(|p| p.contains(x.objs[0]))) {
            v.push(Piece { kind: "P", area: x.rect, objs: x.objs.clone(), pic: None });
        }
        for (n, x) in items.iter().filter(|x| x.kind == ItemKind::Image && x.rect.w() > 8. && x.rect.h() > 8. && x.rect.w() * x.rect.h() < w * h * 0.95).enumerate() {
            v.push(Piece { kind: "Figure", area: x.rect, objs: x.objs.clone(), pic: Some(n) });
        }
        let cells: Vec<_> = v.iter().enumerate().filter(|p| p.1.pic.is_none()).map(|(n, p)| (p.area, n, paras.get(n).map(|q| q.text.clone()).unwrap_or_default(), paras.get(n).is_some_and(|q| q.style.bold))).collect();
        let tables = tables(&cells, w);
        // Links, and the text under each
        let links: Vec<(usize, Rect, Vec<usize>)> = d.annots(i)?.into_iter().filter(|a| a.subtype == AN_LINK).map(|a| {
            let on = items.iter().filter(|x| x.kind != ItemKind::Image && a.rect.grow(1.5).contains(pt((x.rect.x0 + x.rect.x1) / 2., (x.rect.y0 + x.rect.y1) / 2.)) && x.rect.w() < a.rect.w() * 1.3).flat_map(|x| x.objs.clone()).collect();
            (a.index, a.rect, on)
        }).collect();
        pages.push((v, look, d.object_kinds(i)?, tables, links));
        d.trim_pages(16);
    }
    let body = sizes.iter().max_by_key(|s| s.1).map(|s| *s.0 as f64 / 2.).unwrap_or(11.);
    let mut heads: Vec<i64> = sizes.keys().copied().filter(|s| *s as f64 / 2. > body * 1.18).collect();
    heads.sort_unstable_by(|a, b| b.cmp(a));
    for (v, look, _, tables, _) in &mut pages {
        for (n, (p, (size, _, len))) in v.iter_mut().zip(look.iter()).enumerate() {
            if *len < 160 && !tables.iter().any(|t| t.rows.iter().flatten().flatten().any(|x| *x == n)) {
                if let Some(k) = heads.iter().position(|h| *h == (size * 2.).round() as i64) {
                    p.kind = ["H1", "H2", "H3"][k.min(2)];
                }
            }
        }
    }
    let mut failed = 0;
    d.restructure(|doc| {
        let old = known(doc);
        let root = doc.new_object_id();
        let top = doc.new_object_id();
        let (mut kids, mut nums): (Vec<Object>, Vec<Object>) = (vec![], vec![]);
        let mut late: Vec<Object> = vec![];
        let count = doc.get_pages().len();
        for (i, id) in doc.get_pages().into_values().enumerate() {
            let (v, _, (texts, pics), tables, links) = &pages[i];
            let celled: BTreeMap<usize, &'static str> = tables.iter().flat_map(|t| t.rows.iter().enumerate().flat_map(move |(k, r)| r.iter().flatten().map(move |n| (*n, if k == 0 && t.head { "TH" } else { "TD" })))).collect();
            // A table is read as one thing, row by row.
            let things = v.iter().enumerate().filter(|(n, _)| !celled.contains_key(n)).map(|(n, p)| (p.area, n)).chain(tables.iter().enumerate().map(|(n, t)| (t.area, v.len() + n))).collect();
            let order = order(things, 0);
            let annots: Vec<ObjectId> = structure::annot_ids(doc, i).unwrap_or_default();
            let mut used: Vec<Option<ObjectId>> = vec![None; links.len()];
            // text run or picture -> mark number
            let (mut shows, mut images, mut owners): (BTreeMap<usize, (usize, &str)>, BTreeMap<usize, (usize, &str)>, Vec<Object>) = (BTreeMap::new(), BTreeMap::new(), vec![]);
            let mut made: Vec<(ObjectId, Dictionary)> = vec![];
            let mut tops: Vec<Object> = vec![];
            // piece number, element it belongs to
            let mut jobs: Vec<(usize, ObjectId, ObjectId)> = vec![];
            for n in order {
                let e = doc.new_object_id();
                tops.push(e.into());
                let Some(t) = n.checked_sub(v.len()).map(|k| &tables[k]) else { jobs.push((n, e, top)); continue };
                let mut trs: Vec<Object> = vec![];
                for (k, r) in t.rows.iter().enumerate() {
                    let tr = doc.new_object_id();
                    let mut tds: Vec<Object> = vec![];
                    for c in r {
                        let td = doc.new_object_id();
                        let mut el = dictionary! { "Type" => "StructElem", "S" => if k == 0 && t.head { "TH" } else { "TD" }, "P" => tr, "Pg" => id };
                        if k == 0 && t.head { el.set("A", dictionary! { "O" => "Table", "Scope" => "Column" }); }
                        // One paragraph fills the cell itself; more get an element each.
                        let mut inner: Vec<Object> = vec![];
                        for n in c {
                            let x = doc.new_object_id();
                            inner.push(x.into());
                            jobs.push((*n, x, td));
                        }
                        el.set("K", inner);
                        made.push((td, el));
                        tds.push(td.into());
                    }
                    made.push((tr, dictionary! { "Type" => "StructElem", "S" => "TR", "P" => e, "K" => tds }));
                    trs.push(tr.into());
                }
                made.push((e, dictionary! { "Type" => "StructElem", "S" => "Table", "P" => top, "K" => trs }));
            }
            let mut empty = vec![];
            for (n, e, up) in jobs {
                let p = &v[n];
                let mut marks: Vec<Object> = vec![];
                for o in &p.objs {
                    let slot = if p.pic.is_some() { pics.iter().position(|x| x == o).map(|k| (&mut images, k)) } else { texts.iter().position(|x| x == o).map(|k| (&mut shows, k)) };
                    if let Some((map, k)) = slot {
                        let num = owners.len() as i64;
                        match links.iter().position(|l| l.2.contains(o)).filter(|k| links[*k].0 < annots.len()) {
                            Some(l) => {
                                // The words of a link sit inside an element of their own.
                                let x = *used[l].get_or_insert_with(|| {
                                    let x = doc.new_object_id();
                                    marks.push(x.into());
                                    made.push((x, dictionary! { "Type" => "StructElem", "S" => "Link", "P" => e, "Pg" => id, "K" => Vec::<Object>::new() }));
                                    x
                                });
                                let el = made.iter_mut().find(|m| m.0 == x).unwrap();
                                el.1.get_mut(b"K")?.as_array_mut()?.push(num.into());
                                map.insert(k, (owners.len(), "Link"));
                                owners.push(x.into());
                            }
                            None => {
                                map.insert(k, (owners.len(), p.kind));
                                marks.push(num.into());
                                owners.push(e.into());
                            }
                        }
                    }
                }
                if marks.is_empty() { empty.push(Object::from(e)); continue; }
                let mut el = dictionary! { "Type" => "StructElem", "S" => p.kind, "P" => up, "Pg" => id, "K" => marks };
                if let Some(n) = p.pic {
                    let alt = alts.get(&(i, n)).cloned().or_else(|| old.get(&(id, n)).cloned()).unwrap_or_default();
                    el.set("Alt", text(&alt));
                    el.set("PWNum", n as i64);
                }
                made.push((e, el));
            }
            if content::tag(doc, id, texts.len(), pics.len(), &shows, &images).is_err() {
                failed += 1;
                doc.get_object_mut(id)?.as_dict_mut()?.remove(b"StructParents");
                continue;
            }
            for (l, x) in links.iter().zip(used) {
                let Some(a) = annots.get(l.0).copied() else { continue };
                let x = x.unwrap_or_else(|| {
                    let x = doc.new_object_id();
                    tops.push(x.into());
                    made.push((x, dictionary! { "Type" => "StructElem", "S" => "Link", "P" => top, "Pg" => id, "K" => Vec::<Object>::new() }));
                    x
                });
                let el = made.iter_mut().find(|m| m.0 == x).unwrap();
                el.1.get_mut(b"K")?.as_array_mut()?.push(dictionary! { "Type" => "OBJR", "Obj" => a, "Pg" => id }.into());
                let key = (count + late.len() / 2) as i64;
                late.extend([key.into(), x.into()]);
                let url = doc.get_dictionary(a).ok().and_then(|d| structure::dict(doc, d, b"A")).and_then(|d| d.get(b"URI").ok()).map(untext);
                let d = doc.get_object_mut(a)?.as_dict_mut()?;
                d.set("StructParent", key);
                if !d.has(b"Contents") { d.set("Contents", text(&url.unwrap_or_else(|| "Link within this document".into()))); }
            }
            for (e, mut el) in made {
                if let Ok(Object::Array(k)) = el.get_mut(b"K") { k.retain(|k| !empty.contains(k)); }
                doc.set_object(e, el);
            }
            kids.extend(tops.into_iter().filter(|t| !empty.contains(t)));
            let page = doc.get_object_mut(id)?.as_dict_mut()?;
            page.set("StructParents", i as i64);
            page.set("Tabs", "S");
            nums.extend([(i as i64).into(), owners.into()]);
        }
        let n = (count + late.len() / 2) as i64;
        nums.extend(late);
        doc.set_object(top, dictionary! { "Type" => "StructElem", "S" => "Document", "P" => root, "K" => kids });
        doc.set_object(root, dictionary! { "Type" => "StructTreeRoot", "K" => top, "ParentTree" => dictionary! { "Nums" => nums }, "ParentTreeNextKey" => n });
        let fields = structure::fields(doc);
        for f in fields {
            let d = doc.get_object_mut(f.id)?.as_dict_mut()?;
            if !d.has(b"TU") { d.set("TU", text(&f.name)); }
        }
        let mut info = structure::info(doc);
        info[0] = title.trim().into();
        structure::set_info(doc, &info)?;
        let prefs = catalog_part(doc, "ViewerPreferences", Dictionary::new())?;
        doc.get_object_mut(prefs)?.as_dict_mut()?.set("DisplayDocTitle", true);
        let c = doc.catalog_mut()?;
        c.set("StructTreeRoot", root);
        c.set("MarkInfo", dictionary! { "Marked" => true });
        c.set("Lang", text(lang.trim()));
        doc.prune_objects();
        Ok(())
    })?;
    Ok(failed)
}
