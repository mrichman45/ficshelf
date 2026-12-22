//! Fast web view (a "linearized" PDF): the first page and everything it needs come first in the
//! file, with a table of hints so a viewer can show page 1 before the rest has arrived and jump to
//! any page without reading everything before it.
//!
//! Objects are placed the way qpdf places them (PDF 1.4 Annex F, parts 1 to 11), so qpdf's strict
//! `--check-linearization` finds nothing to complain about. qpdf itself is no longer needed.

use anyhow::{anyhow, bail, Result};
use lopdf::writer::Writer;
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum C {
    Root,
    Open,
    FirstShared,
    FirstPrivate,
    OtherShared,
    OtherPrivate,
    ThumbShared,
    ThumbPrivate,
    PagesObj,
    OutlinesObj,
    Outlines,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Cat {
    c: C,
    page: i64,
}
impl Default for Cat {
    fn default() -> Self {
        Cat { c: C::Other, page: -1 }
    }
}
impl Cat {
    /// Combines what is known so far with one more place that uses the object. Earlier parts win.
    fn update(&mut self, o: Cat) {
        let (lo, hi) = (self.c.min(o.c), self.c.max(o.c));
        let this = self.page;
        self.page = if this <= 0 || o.page <= 0 { this.max(o.page) } else { this.min(o.page) };
        self.c = match lo {
            _ if lo <= C::FirstShared => lo,
            C::FirstPrivate if hi == C::OtherPrivate || hi == C::OtherShared => C::FirstShared,
            C::FirstPrivate => C::FirstPrivate,
            C::OtherShared => C::OtherShared,
            C::OtherPrivate if hi == C::OtherPrivate && this != o.page => C::OtherShared,
            C::OtherPrivate => C::OtherPrivate,
            C::ThumbShared => C::ThumbShared,
            C::ThumbPrivate if hi == C::ThumbPrivate && this != o.page => C::ThumbShared,
            C::ThumbPrivate => C::ThumbPrivate,
            _ => lo,
        };
    }
}

/// Who uses an object
#[derive(Clone, Copy)]
enum User {
    Page(usize),
    Thumb(usize),
    Key(C),
}
impl User {
    fn cat(self, top: bool) -> Cat {
        match self {
            User::Page(n) => Cat { c: if n == 0 { C::FirstPrivate } else { C::OtherPrivate }, page: n as i64 },
            User::Thumb(n) => Cat { c: C::ThumbPrivate, page: n as i64 },
            User::Key(C::Outlines) if top => Cat { c: C::OutlinesObj, page: -1 },
            User::Key(c) => Cat { c, page: -1 },
        }
    }
}

fn root_key(k: &[u8]) -> C {
    match k {
        b"ViewerPreferences" | b"PageMode" | b"Threads" | b"OpenAction" | b"AcroForm" => C::Open,
        b"Outlines" => C::Outlines,
        b"Pages" => C::PagesObj,
        _ => C::Other,
    }
}

fn sorted(d: &Dictionary) -> Vec<(&[u8], &Object)> {
    let mut v: Vec<_> = d.iter().map(|(k, v)| (k.as_slice(), v)).collect();
    v.sort_by(|a, b| a.0.cmp(b.0));
    v
}

fn type_is(d: &Dictionary, t: &[u8]) -> bool {
    matches!(d.get(b"Type"), Ok(Object::Name(n)) if n == t)
}

/// Follows everything reachable from `start` without crossing into other pages or up the page tree.
fn walk(doc: &Document, cats: &mut BTreeMap<ObjectId, Cat>, page_objs: &mut [Vec<ObjectId>], user: User, start: &Object) {
    let mut seen = HashSet::new();
    let mut todo: Vec<(User, &Object, bool)> = vec![(user, start, true)];
    while let Some((u, o, top)) = todo.pop() {
        let mut page_node = false;
        let mut o = o;
        if let Object::Reference(id) = o {
            if !seen.insert(*id) {
                continue;
            }
            let Some(t) = doc.objects.get(id) else { continue };
            if let Object::Dictionary(d) = t {
                if type_is(d, b"Page") {
                    page_node = true;
                    if !top {
                        continue;
                    }
                } else if matches!(user, User::Page(_)) && type_is(d, b"Pages") {
                    continue;
                }
            }
            cats.entry(*id).or_default().update(u.cat(top));
            if let User::Page(n) = u {
                page_objs[n].push(*id);
            }
            o = t;
        }
        let d = match o {
            Object::Array(a) => {
                todo.extend(a.iter().map(|x| (u, x, false)));
                continue;
            }
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        for (k, v) in sorted(d) {
            if matches!(v, Object::Null) {
                continue;
            }
            match (page_node, k, u) {
                (true, b"Thumb", User::Page(n)) => todo.push((User::Thumb(n), v, false)),
                (true, b"Parent", _) => {}
                _ => todo.push((u, v, false)),
            }
        }
    }
}

const INHERIT: [&[u8]; 4] = [b"MediaBox", b"CropBox", b"Resources", b"Rotate"];

/// Lists the pages in order, moving values inherited from the page tree onto each page (as the
/// rules for these files require) and repairing loops, repeats and pages stored inside the tree.
fn pages(doc: &mut Document, id: ObjectId, parent: Option<ObjectId>, inh: &[(&'static [u8], Object)], out: &mut Vec<ObjectId>, seen: &mut HashSet<ObjectId>, depth: u32) -> Result<i64> {
    let Some(Object::Dictionary(d)) = doc.objects.get_mut(&id) else { return Ok(0) };
    let kids = match d.get(b"Kids") {
        Ok(Object::Array(k)) => Some(k.clone()),
        _ => None,
    };
    let Some(kids) = kids else {
        d.set("Type", Object::Name(b"Page".to_vec()));
        for (k, v) in inh {
            if d.get(k).is_err() {
                d.set(*k, v.clone());
            }
        }
        out.push(id);
        return Ok(1);
    };
    if depth > 100 {
        return Ok(0);
    }
    d.set("Type", Object::Name(b"Pages".to_vec()));
    let mut mine = inh.to_vec();
    for k in INHERIT {
        if let Some(v) = d.remove(k) {
            mine.retain(|x| x.0 != k);
            mine.push((k, v));
        }
    }
    let _ = parent;
    let mut new = Vec::new();
    let mut count = 0;
    for kid in kids {
        let mut kid_id = match kid {
            Object::Reference(r) if doc.objects.contains_key(&r) => r,
            Object::Dictionary(dd) => doc.add_object(Object::Dictionary(dd)),
            _ => continue,
        };
        let leaf = matches!(doc.objects.get(&kid_id), Some(Object::Dictionary(k)) if k.get(b"Kids").is_err());
        if !matches!(doc.objects.get(&kid_id), Some(Object::Dictionary(_))) {
            continue;
        }
        if !seen.insert(kid_id) {
            if !leaf {
                continue;
            }
            // The same page twice: give the second one its own copy
            let copy = doc.objects[&kid_id].clone();
            kid_id = doc.add_object(copy);
            seen.insert(kid_id);
        }
        if let Some(Object::Dictionary(k)) = doc.objects.get_mut(&kid_id) {
            k.set("Parent", Object::Reference(id));
        }
        let n = pages(doc, kid_id, Some(id), &mine, out, seen, depth + 1)?;
        if n > 0 || leaf {
            new.push(Object::Reference(kid_id));
            count += n;
        }
    }
    if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&id) {
        d.set("Kids", Object::Array(new));
        d.set("Count", Object::Integer(count));
    }
    Ok(count)
}

/// Gives every reference its new number, or null when the object is not kept
fn renumber(o: &mut Object, map: &HashMap<ObjectId, u32>) {
    match o {
        Object::Reference(r) => match map.get(r) {
            Some(n) => *r = (*n, 0),
            None => *o = Object::Null,
        },
        Object::Array(a) => a.iter_mut().for_each(|x| renumber(x, map)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, x)| renumber(x, map)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, x)| renumber(x, map)),
        _ => {}
    }
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}
impl Bits {
    fn new() -> Self {
        Bits { out: Vec::new(), acc: 0, n: 0 }
    }
    fn put(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }
    /// Each row of a hint table starts on a whole byte
    fn flush(&mut self) {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
            self.acc = 0;
            self.n = 0;
        }
    }
}

fn nbits(v: u64) -> u32 {
    64 - v.leading_zeros()
}

pub fn linearize(data: &[u8]) -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(data)?;
    if doc.trailer.get(b"Encrypt").is_ok() {
        bail!("This PDF has a password. Remove it first (Protect, then Remove Password), then try again.");
    }
    crate::busy::at(0.1);
    let root_id = doc.trailer.get(b"Root").and_then(|o| o.as_reference()).map_err(|_| anyhow!("This PDF has no catalog."))?;
    let pages_id = doc.get_dictionary(root_id)?.get(b"Pages").and_then(|o| o.as_reference()).map_err(|_| anyhow!("This PDF has no page list."))?;
    let mut page_ids = Vec::new();
    pages(&mut doc, pages_id, None, &[], &mut page_ids, &mut HashSet::from([pages_id]), 0)?;
    if page_ids.is_empty() {
        bail!("This PDF has no pages.");
    }
    // Outlines must be a separate object
    if let Ok(Object::Dictionary(o)) = doc.get_dictionary(root_id).and_then(|r| r.get(b"Outlines")).cloned() {
        let r = doc.add_object(Object::Dictionary(o));
        doc.get_dictionary_mut(root_id)?.set("Outlines", Object::Reference(r));
    }
    // Stream lengths are written directly, so separate length objects are no longer used
    for o in doc.objects.values_mut() {
        if let Object::Stream(s) = o {
            s.dict.set("Length", Object::Integer(s.content.len() as i64));
        }
    }
    let info = doc.trailer.get(b"Info").ok().filter(|o| matches!(o, Object::Reference(r) if doc.objects.contains_key(r))).cloned();
    let id = match doc.trailer.get(b"ID") {
        Ok(Object::Array(a)) if a.len() == 2 && a.iter().all(|x| matches!(x, Object::String(..))) => Object::Array(a.clone()),
        _ => {
            use sha2::Digest;
            let h = sha2::Sha256::digest(data)[..16].to_vec();
            Object::Array(vec![Object::String(h.clone(), lopdf::StringFormat::Hexadecimal), Object::String(h, lopdf::StringFormat::Hexadecimal)])
        }
    };
    crate::busy::at(0.2);

    // Sort every object into the part of the file where it belongs
    let n = page_ids.len();
    let mut cats: BTreeMap<ObjectId, Cat> = BTreeMap::new();
    let mut page_objs = vec![Vec::new(); n];
    for (i, p) in page_ids.iter().enumerate() {
        walk(&doc, &mut cats, &mut page_objs, User::Page(i), &Object::Reference(*p));
    }
    let mut trailer_keys: Vec<(&[u8], &Object)> = vec![(b"ID", &id)];
    if let Some(i) = &info {
        trailer_keys.push((b"Info", i));
    }
    for (_, v) in trailer_keys {
        walk(&doc, &mut cats, &mut page_objs, User::Key(C::Other), v);
    }
    let root = doc.get_dictionary(root_id)?.clone();
    for (k, v) in sorted(&root) {
        if !matches!(v, Object::Null) {
            walk(&doc, &mut cats, &mut page_objs, User::Key(root_key(k)), v);
        }
    }
    cats.entry(root_id).or_default().update(Cat { c: C::Root, page: -1 });
    for v in &mut page_objs {
        v.sort();
        v.dedup();
    }
    crate::busy::at(0.35);

    let thumbs: Vec<Option<ObjectId>> = page_ids.iter().map(|p| doc.get_dictionary(*p).ok().and_then(|d| d.get(b"Thumb").ok()).and_then(|o| o.as_reference().ok())).collect();
    let outlines_first = matches!(root.get(b"PageMode"), Ok(Object::Name(m)) if m == b"UseOutlines") && root.get(b"Outlines").is_ok();
    let (mut p4, mut p4a, mut p6, mut p6a, mut p6b, mut p8, mut p9) = (vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut p7a, mut p7b, mut p9a, mut p9b) = (vec![vec![]; n], vec![vec![]; n], vec![vec![]; n], vec![vec![]; n]);
    let (mut p9c, mut p9d, mut out_obj, mut out_rest) = (vec![], vec![], vec![], vec![]);
    let mut shared = HashSet::new();
    for (&o, c) in &cats {
        let pg = c.page.max(0) as usize;
        match c.c {
            C::Root => p4.push(o),
            C::Open => p4a.push(o),
            C::FirstShared => {
                shared.insert(o);
                p6b.push(o)
            }
            C::FirstPrivate if o == page_ids[0] => p6.push(o),
            C::FirstPrivate => p6a.push(o),
            C::OtherShared => {
                shared.insert(o);
                p8.push(o)
            }
            C::OtherPrivate if page_ids.get(pg) == Some(&o) => p7a[pg].push(o),
            C::OtherPrivate => p7b[pg].push(o),
            C::ThumbPrivate if thumbs.get(pg) == Some(&Some(o)) => p9a[pg].push(o),
            C::ThumbPrivate => p9b[pg].push(o),
            C::ThumbShared => p9c.push(o),
            C::OutlinesObj => out_obj.push(o),
            C::Outlines => out_rest.push(o),
            C::PagesObj => p9.push(o),
            C::Other => p9d.push(o),
        }
    }
    if p4.len() != 1 || p6.len() != 1 {
        bail!("The page structure of this PDF is too unusual to reorder.");
    }
    let outline_first_obj = out_obj.first().or(out_rest.first()).copied();
    let outline_count = out_obj.len().min(1) + out_rest.len();
    p4.append(&mut p4a);
    p6.append(&mut p6a);
    p6.append(&mut p6b);
    if outlines_first {
        p6.append(&mut out_obj);
        p6.append(&mut out_rest);
    }
    let mut counts = vec![p6.len()];
    let mut p7 = vec![];
    for i in 1..n {
        if p7a[i].len() != 1 {
            bail!("Page {} of this PDF could not be placed.", i + 1);
        }
        counts.push(1 + p7b[i].len());
        p7.append(&mut p7a[i]);
        p7.append(&mut p7b[i]);
    }
    for i in 0..n {
        p9.append(&mut p9a[i]);
        p9.append(&mut p9b[i]);
    }
    p9.append(&mut p9c);
    if !outlines_first {
        p9.append(&mut out_obj);
        p9.append(&mut out_rest);
    }
    p9.append(&mut p9d);

    // Shared object table: all of part 6, then part 8. Pages after the first list what they share.
    let table: Vec<ObjectId> = p6.iter().chain(&p8).copied().collect();
    let index: HashMap<ObjectId, usize> = table.iter().enumerate().map(|(i, o)| (*o, i)).collect();
    let page_shared: Vec<Vec<usize>> = (0..n).map(|i| if i == 0 { vec![] } else { page_objs[i].iter().filter(|o| shared.contains(*o)).map(|o| index[o]).collect() }).collect();

    // New numbers: the second half (parts 7, 8, 9) first, then the linearization dictionary,
    // part 4, part 6 and the hint stream
    let mut map = HashMap::new();
    let mut next = 1u32;
    for o in p7.iter().chain(&p8).chain(&p9) {
        map.insert(*o, next);
        next += 1;
    }
    let second = next - 1;
    let lin_no = next;
    next += 1;
    for o in p4.iter().chain(&p6) {
        map.insert(*o, next);
        next += 1;
    }
    let hint_no = next;
    let size = hint_no + 1;
    crate::busy::at(0.45);

    // Write out each object
    let keep: HashSet<ObjectId> = map.keys().copied().collect();
    doc.objects.retain(|k, _| keep.contains(k));
    let mut body: HashMap<ObjectId, Vec<u8>> = HashMap::with_capacity(map.len());
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for (j, k) in ids.into_iter().enumerate() {
        let mut o = doc.objects.remove(&k).unwrap();
        renumber(&mut o, &map);
        let mut b = format!("{} 0 obj\n", map[&k]).into_bytes();
        Writer::write_object(&mut b, &o)?;
        b.extend_from_slice(b"\nendobj\n");
        body.insert(k, b);
        if j % 64 == 0 {
            crate::busy::at(0.45 + 0.4 * j as f64 / map.len().max(1) as f64);
        }
    }
    let renum = |o: &Object| {
        let mut o = o.clone();
        renumber(&mut o, &map);
        let mut b = Vec::new();
        Writer::write_object(&mut b, &o).map(|_| String::from_utf8_lossy(&b).into_owned())
    };
    let mut tdict = format!("/Root {} 0 R /ID {}", map[&root_id], renum(&id)?);
    if let Some(i) = &info {
        tdict += &format!(" /Info {}", renum(i)?);
    }

    // Layout without the hint stream; the hint tables count positions that way
    let head = format!("%PDF-{}\n%\u{bf}\u{f7}\u{a2}\u{fe}\n", if doc.version.is_empty() { "1.7" } else { &doc.version });
    let head = head.chars().map(|c| c as u8).collect::<Vec<u8>>();
    let lin = |l: usize, ho: usize, hl: usize, e: usize, t: usize| {
        format!("{lin_no} 0 obj\n<< /Linearized 1 /L {l:<10} /H [ {ho:<10} {hl:<10} ] /O {} /E {e:<10} /N {n} /T {t:<10} >>\nendobj\n", map[&page_ids[0]]).into_bytes()
    };
    let first_xref = |offs: &[usize], prev: usize| {
        let mut s = format!("xref\n{lin_no} {}\n", size - lin_no);
        for o in offs {
            s += &format!("{o:010} 00000 n \n");
        }
        s += &format!("trailer\n<< /Size {size} {tdict} /Prev {prev:<10} >>\nstartxref\n0\n%%EOF\n");
        s.into_bytes()
    };
    let n_first = (size - lin_no) as usize;
    let start = head.len() + lin(0, 0, 0, 0, 0).len() + first_xref(&vec![0; n_first], 0).len();
    let mut pos = start;
    let mut at: HashMap<ObjectId, usize> = HashMap::new();
    for o in &p4 {
        at.insert(*o, pos);
        pos += body[o].len();
    }
    let hint_at = pos;
    for o in p6.iter().chain(&p7).chain(&p8).chain(&p9) {
        at.insert(*o, pos);
        pos += body[o].len();
    }
    let len = |o: &ObjectId| body[o].len() as u64;

    // Page offset hint table
    let mut h = Bits::new();
    let mut page_len = vec![];
    let mut k = 0;
    for (i, c) in counts.iter().enumerate() {
        let objs: &[ObjectId] = if i == 0 { &p6 } else { &p7[k..k + c] };
        if i > 0 {
            k += c;
        }
        page_len.push(objs.iter().map(len).sum::<u64>());
    }
    let (min_n, max_n) = (*counts.iter().min().unwrap() as u64, *counts.iter().max().unwrap() as u64);
    let (min_l, max_l) = (*page_len.iter().min().unwrap(), *page_len.iter().max().unwrap());
    let max_sh = page_shared.iter().map(|v| v.len()).max().unwrap_or(0) as u64;
    let (bn, bl, bs, bi) = (nbits(max_n - min_n), nbits(max_l - min_l), nbits(max_sh), nbits(table.len() as u64));
    for (v, b) in [(min_n, 32), (at[&page_ids[0]] as u64, 32), (bn as u64, 16), (min_l, 32), (bl as u64, 16), (0, 32), (0, 16), (min_l, 32), (bl as u64, 16), (bs as u64, 16), (bi as u64, 16), (0, 16), (4, 16)] {
        h.put(v, b);
    }
    for c in &counts {
        h.put(*c as u64 - min_n, bn);
    }
    h.flush();
    for l in &page_len {
        h.put(l - min_l, bl);
    }
    h.flush();
    for s in &page_shared {
        h.put(s.len() as u64, bs);
    }
    h.flush();
    for s in page_shared.iter().flatten() {
        h.put(*s as u64, bi);
    }
    h.flush();
    h.flush(); // numerators take no bits
    h.flush(); // nor do content offsets
    for l in &page_len {
        h.put(l - min_l, bl);
    }
    h.flush();
    let s_at = h.out.len();

    // Shared object hint table
    let glen: Vec<u64> = table.iter().map(len).collect();
    let (min_g, max_g) = (*glen.iter().min().unwrap(), *glen.iter().max().unwrap());
    let bg = nbits(max_g - min_g);
    let (fso, fsoff) = p8.first().map(|o| (map[o] as u64, at[o] as u64)).unwrap_or((0, 0));
    for (v, b) in [(fso, 32), (fsoff, 32), (p6.len() as u64, 32), (table.len() as u64, 32), (0, 16), (min_g, 32), (bg as u64, 16)] {
        h.put(v, b);
    }
    for g in &glen {
        h.put(g - min_g, bg);
    }
    h.flush();
    for _ in &glen {
        h.put(0, 1);
    }
    h.flush();
    h.flush();

    // Outline hint table
    let mut o_at = None;
    if let (Some(first), true) = (outline_first_obj, outline_count > 0) {
        o_at = Some(h.out.len());
        let fnum = map[&first];
        let group: u64 = body.iter().filter(|(k, _)| (fnum..fnum + outline_count as u32).contains(&map[*k])).map(|(_, b)| b.len() as u64).sum();
        for v in [fnum as u64, at[&first] as u64, outline_count as u64, group] {
            h.put(v, 32);
        }
    }
    let packed = {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&h.out)?;
        z.finish()?
    };
    let mut hint = format!("{hint_no} 0 obj\n<< /Filter /FlateDecode /Length {} /S {s_at}", packed.len()).into_bytes();
    if let Some(o) = o_at {
        hint.extend_from_slice(format!(" /O {o}").as_bytes());
    }
    hint.extend_from_slice(b" >>\nstream\n");
    hint.extend_from_slice(&packed);
    hint.extend_from_slice(b"\nendstream\nendobj\n");
    crate::busy::at(0.9);

    // Real positions: everything after the hint stream moves along by its length
    let hl = hint.len();
    let real = |o: &ObjectId| at[o] + if at[o] >= hint_at { hl } else { 0 };
    let e = p6.iter().map(|o| real(o) + body[o].len()).max().unwrap();
    let main_xref = pos + hl;
    let xref_head = format!("xref\n0 {}\n", second + 1);
    let t = main_xref + xref_head.len() - 1;
    let mut tail = xref_head.into_bytes();
    tail.extend_from_slice(b"0000000000 65535 f \n");
    let mut by_no: Vec<(u32, usize)> = map.iter().map(|(o, n)| (*n, real(o))).collect();
    by_no.sort();
    for (_, off) in by_no.iter().take(second as usize) {
        tail.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    tail.extend_from_slice(format!("trailer\n<< /Size {} >>\nstartxref\n{}\n%%EOF\n", second + 1, head.len() + lin(0, 0, 0, 0, 0).len()).as_bytes());
    let total = main_xref + tail.len();
    let mut firsts = vec![head.len()];
    firsts.extend(by_no.iter().skip(second as usize).map(|x| x.1));
    firsts.push(hint_at);

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&head);
    out.extend_from_slice(&lin(total, hint_at, hl, e, t));
    out.extend_from_slice(&first_xref(&firsts, main_xref));
    debug_assert_eq!(out.len(), start);
    for o in &p4 {
        out.extend_from_slice(&body[o]);
    }
    out.extend_from_slice(&hint);
    for o in p6.iter().chain(&p7).chain(&p8).chain(&p9) {
        out.append(body.get_mut(o).unwrap());
    }
    out.extend_from_slice(&tail);
    if out.len() != total {
        bail!("Fast web view made a file of the wrong size.");
    }
    crate::busy::at(1.0);
    Ok(out)
}
