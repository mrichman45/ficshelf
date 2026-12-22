//! Whole-file operations done on the raw PDF structure: passwords, compression, true redaction.
use crate::engine::Pdf;
use crate::geom::*;
use anyhow::{anyhow, bail, Context, Result};
use image::{imageops::FilterType, DynamicImage, GrayImage, RgbImage};
use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{dictionary, Dictionary, Document, EncryptionState, EncryptionVersion, Object, ObjectId, Permissions, SaveOptions, Stream};
use rand::Rng;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::sync::Arc;

fn load(d: &[u8]) -> Result<Document> {
    Document::load_mem(d).context("This PDF's structure could not be read.")
}
fn store(mut doc: Document) -> Result<Vec<u8>> {
    let mut v = vec![];
    doc.save_to(&mut v)?;
    Ok(v)
}

/// AES-256. The same password opens the file and grants full rights.
pub fn encrypt(data: &[u8], password: &str) -> Result<Vec<u8>> {
    if password.is_empty() {
        bail!("Enter a password.");
    }
    lock(data, password, password, Permissions::all())
}
fn aes256<'a>(key: &'a [u8; 32], user: &'a str, owner: &'a str, allow: Permissions, meta: bool) -> Result<EncryptionState> {
    let f: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: meta,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), f)]),
        file_encryption_key: key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: owner,
        user_password: user,
        permissions: allow,
    }).map_err(|e| anyhow!("Encryption failed: {e}"))
}
/// Encrypt with a given key, described by a given security dictionary.
pub fn scramble(data: &[u8], key: &[u8; 32], how: lopdf::Dictionary) -> Result<Vec<u8>> {
    let mut doc = load(data)?;
    if doc.trailer.get(b"ID").is_err() {
        let id: [u8; 16] = rand::rng().random();
        let s = Object::String(id.to_vec(), lopdf::StringFormat::Hexadecimal);
        doc.trailer.set("ID", Object::Array(vec![s.clone(), s]));
    }
    doc.encrypt(&aes256(key, "x", "x", Permissions::all(), true)?).map_err(|e| anyhow!("Encryption failed: {e}"))?;
    let id = doc.trailer.get(b"Encrypt")?.as_reference()?;
    doc.set_object(id, how);
    store(doc)
}
/// The other way. An added note at the end says the same key belongs to an empty password, which PDFium understands.
pub fn unscramble(data: &[u8], key: &[u8; 32], meta: bool) -> Result<Vec<u8>> {
    let old = lopdf::Document::load_mem(data)?;
    let mut dummy = lopdf::Document::with_version("1.7");
    let c = dummy.add_object(lopdf::dictionary! { "Type" => "Catalog" });
    dummy.trailer.set("Root", c);
    dummy.trailer.set("ID", old.trailer.get(b"ID")?.clone());
    dummy.encrypt(&aes256(key, "", "", Permissions::all(), meta)?).map_err(|e| anyhow!("{e}"))?;
    let e = dummy.get_object(dummy.trailer.get(b"Encrypt")?.as_reference()?)?.as_dict()?.clone();
    let text = String::from_utf8_lossy(&data[data.len().saturating_sub(2048)..]).into_owned();
    let prev: usize = text.rsplit("startxref").next().and_then(|t| t.split_whitespace().next()).and_then(|t| t.parse().ok()).ok_or_else(|| anyhow!("This PDF is damaged."))?;
    let n = old.trailer.get(b"Size").and_then(|s| s.as_i64()).unwrap_or(0).max(old.max_id as i64 + 1);
    let hex = |o: &Object| format!("<{}>", o.as_str().unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect::<String>());
    let get = |k: &[u8]| e.get(k).map(hex).unwrap_or_default();
    let id = old.trailer.get(b"ID")?.as_array()?.iter().map(hex).collect::<String>();
    let root = old.trailer.get(b"Root")?.as_reference()?;
    let mut out = data.to_vec();
    out.push(b'\n');
    let at = out.len();
    out.extend(format!("{n} 0 obj\n<</Filter/Standard/V 5/R {}/Length 256/P {}/EncryptMetadata {meta}/CF<</StdCF<</CFM/AESV3/AuthEvent/DocOpen/Length 32>>>>/StmF/StdCF/StrF/StdCF/O{}/U{}/OE{}/UE{}/Perms{}>>\nendobj\n", e.get(b"R")?.as_i64()?, e.get(b"P")?.as_i64()?, get(b"O"), get(b"U"), get(b"OE"), get(b"UE"), get(b"Perms")).bytes());
    let x = out.len();
    out.extend(format!("xref\n{n} 1\n{at:010} 00000 n \ntrailer\n<</Size {}/Root {} {} R/Encrypt {n} 0 R/ID[{id}]/Prev {prev}>>\nstartxref\n{x}\n%%EOF\n", n + 1, root.0, root.1).bytes());
    let p = Pdf::load(Arc::new(out), None)?;
    p.save()
}
/// `user` opens the file (empty: anyone can); `owner` lifts the limits in `allow`.
pub fn lock(data: &[u8], user: &str, owner: &str, allow: Permissions) -> Result<Vec<u8>> {
    if owner.is_empty() {
        bail!("Enter a password.");
    }
    if user.len() > 127 || owner.len() > 127 {
        bail!("That password is too long.");
    }
    let mut doc = load(data)?;
    if doc.trailer.get(b"ID").is_err() {
        let id: [u8; 16] = rand::rng().random();
        let s = Object::String(id.to_vec(), lopdf::StringFormat::Hexadecimal);
        doc.trailer.set("ID", Object::Array(vec![s.clone(), s]));
    }
    let key: [u8; 32] = rand::rng().random();
    let st = aes256(&key, user, owner, allow, true)?;
    doc.encrypt(&st).map_err(|e| anyhow!("Encryption failed: {e}"))?;
    let out = store(doc)?;
    // Never hand back a "protected" file that opens without the password, or not at all.
    let a = Arc::new(out);
    let open = Pdf::load(a.clone(), None);
    if open.is_ok() != user.is_empty() || open.is_ok_and(|p| allow != Permissions::all() && !p.restricted()) || !Pdf::load(a.clone(), Some(owner)).is_ok_and(|p| !p.restricted()) {
        bail!("The protected file failed its check, so it was not saved.");
    }
    Ok(Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone()))
}

/// After deleting pages: drop form answers, and any page bodies still referenced by
/// bookmarks or links, that belonged to them.
pub fn purge_deleted(data: &[u8]) -> Result<Vec<u8>> {
    let mut doc = load(data)?;
    let pages: HashSet<ObjectId> = doc.get_pages().into_values().collect();
    let mut live: HashSet<ObjectId> = HashSet::new();
    for id in &pages {
        if let Ok(a) = doc.get_dictionary(*id).and_then(|d| d.get(b"Annots")) {
            if let Ok((_, Object::Array(a))) = doc.dereference(a) {
                live.extend(a.iter().filter_map(|o| o.as_reference().ok()));
            }
        }
    }
    // A field is live if it, or anything below it, is on a page; parents hold shared values.
    let mut keep = live.clone();
    for id in &live {
        let mut cur = *id;
        for _ in 0..32 {
            match doc.get_dictionary(cur).and_then(|d| d.get(b"Parent")).and_then(|p| p.as_reference()) {
                Ok(p) if !pages.contains(&p) => {
                    keep.insert(p);
                    cur = p;
                }
                _ => break,
            }
        }
    }
    let name = |d: &Dictionary, k: &[u8]| d.get(k).and_then(|n| n.as_name()).map(|n| n.to_vec()).unwrap_or_default();
    let dead: HashSet<ObjectId> = doc
        .objects
        .iter()
        .filter(|(id, o)| match o {
            Object::Dictionary(d) => (name(d, b"Type") == b"Page" && !pages.contains(id)) || ((name(d, b"Subtype") == b"Widget" || d.has(b"FT") || (d.has(b"T") && d.has(b"Kids"))) && !keep.contains(id)),
            _ => false,
        })
        .map(|x| *x.0)
        .collect();
    let gone = |x: &Object| x.as_reference().map(|r| dead.contains(&r)).unwrap_or(false);
    let clean = |d: &mut Dictionary| {
        for k in [&b"Kids"[..], b"Fields", b"CO"] {
            if let Ok(Object::Array(a)) = d.get_mut(k) {
                a.retain(|x| !gone(x));
            }
        }
        if !dead.is_empty() {
            d.remove(b"XFA");
        }
    };
    for o in doc.objects.values_mut() {
        match o {
            Object::Dictionary(d) => {
                clean(d);
                if let Ok(Object::Dictionary(f)) = d.get_mut(b"AcroForm") {
                    clean(f);
                }
            }
            _ => {}
        }
    }
    for id in dead {
        doc.objects.insert(id, Object::Null);
    }
    doc.prune_objects();
    store(doc)
}

fn ascii85(d: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut g, mut n) = (Vec::with_capacity(d.len() * 4 / 5), 0u32, 0);
    for &c in d {
        match c {
            b'~' => break,
            b'z' if n == 0 => out.extend([0; 4]),
            b'!'..=b'u' => {
                g = g.wrapping_mul(85).wrapping_add((c - b'!') as u32);
                n += 1;
                if n == 5 {
                    out.extend(g.to_be_bytes());
                    (g, n) = (0, 0);
                }
            }
            c if c.is_ascii_whitespace() || c == 0 => {}
            _ => return None,
        }
    }
    if n > 1 {
        for _ in n..5 {
            g = g.wrapping_mul(85).wrapping_add(84);
        }
        out.extend(&g.to_be_bytes()[..n - 1]);
    }
    Some(out)
}

pub fn strip_metadata(data: &[u8]) -> Result<Vec<u8>> {
    let mut doc = load(data)?;
    doc.trailer.remove(b"Info");
    for o in doc.objects.values_mut() {
        match o {
            Object::Dictionary(d) => {
                d.remove(b"Metadata");
                d.remove(b"PieceInfo");
            }
            Object::Stream(s) => {
                s.dict.remove(b"Metadata");
                s.dict.remove(b"PieceInfo");
            }
            _ => {}
        }
    }
    doc.prune_objects();
    store(doc)
}

#[derive(Clone, Copy)]
pub struct Preset {
    pub dpi: f64,
    pub quality: u8,
}

fn components(doc: &Document, d: &Dictionary) -> Option<usize> {
    let mut cs = d.get(b"ColorSpace").ok()?;
    cs = doc.dereference(cs).ok()?.1;
    match cs {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"G" => Some(1),
            b"DeviceRGB" | b"RGB" => Some(3),
            _ => None,
        },
        Object::Array(a) => match a.first()?.as_name().ok()? {
            b"ICCBased" => {
                let s = doc.dereference(a.get(1)?).ok()?.1.as_stream().ok()?;
                match s.dict.get(b"N").ok()?.as_i64().ok()? {
                    1 => Some(1),
                    3 => Some(3),
                    _ => None,
                }
            }
            b"CalRGB" => Some(3),
            b"CalGray" => Some(1),
            _ => None,
        },
        _ => None,
    }
}

pub fn jpeg(img: &DynamicImage, q: u8) -> Result<Vec<u8>> {
    let mut v = vec![];
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, q))?;
    Ok(v)
}

fn shrink(doc: &Document, s: &Stream, cap: f64, q: u8) -> Option<(Vec<u8>, u32, u32)> {
    let d = &s.dict;
    let int = |k: &[u8]| doc.dereference(d.get(k).ok()?).ok()?.1.as_i64().ok();
    if d.has(b"Decode") || d.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) || int(b"BitsPerComponent")? != 8 {
        return None;
    }
    // A colour-key mask would no longer match after re-encoding.
    if let Ok(m) = d.get(b"Mask") {
        if matches!(doc.dereference(m).ok()?.1, Object::Array(_)) {
            return None;
        }
    }
    let (w, h, n) = (int(b"Width")? as u32, int(b"Height")? as u32, components(doc, d)?);
    if w < 32 || h < 32 || w as u64 * h as u64 > 400_000_000 {
        return None;
    }
    let mut filters: Vec<Vec<u8>> = match d.get(b"Filter") {
        Ok(_) => s.filters().ok()?.iter().map(|f| f.to_vec()).collect(),
        Err(_) => vec![],
    };
    let mut body = std::borrow::Cow::Borrowed(&s.content);
    if filters.first().is_some_and(|f| f == b"ASCII85Decode") && filters.get(1).is_some_and(|f| f == b"DCTDecode") {
        body = std::borrow::Cow::Owned(ascii85(&s.content)?);
        filters.remove(0);
    }
    let was_jpeg = filters.len() == 1 && filters[0] == b"DCTDecode";
    let img = if was_jpeg {
        let i = image::load_from_memory_with_format(&body, image::ImageFormat::Jpeg).ok()?;
        if i.width() != w || i.height() != h || i.color().channel_count() as usize != n {
            return None;
        }
        i
    } else if filters.is_empty() || (filters.len() == 1 && filters[0] == b"FlateDecode") {
        let raw = if filters.is_empty() { s.content.clone() } else { s.decompressed_content().ok()? };
        let want = w as usize * h as usize * n;
        if raw.len() < want {
            return None;
        }
        let raw = raw[..want].to_vec();
        if n == 1 { DynamicImage::ImageLuma8(GrayImage::from_raw(w, h, raw)?) } else { DynamicImage::ImageRgb8(RgbImage::from_raw(w, h, raw)?) }
    } else {
        return None;
    };
    let k = (cap / w.max(h) as f64).min(1.0);
    let img = if k < 0.95 { img.resize_exact(((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1), FilterType::Lanczos3) } else { img };
    let j = jpeg(&img, q).ok()?;
    // Lossless pictures (screenshots, charts) only become JPEG when it clearly pays off.
    let limit = if was_jpeg { 0.92 } else { 0.6 };
    ((j.len() as f64) < s.content.len() as f64 * limit).then(|| (j, img.width(), img.height()))
}

/// Files made by Compress before 0.5.1 have an index with holes in it. Returns a whole one for those.
pub fn mend(data: &[u8]) -> Option<Vec<u8>> {
    let tail = String::from_utf8_lossy(&data[data.len().saturating_sub(64)..]).into_owned();
    let at: usize = tail.rsplit("startxref").next()?.split_whitespace().next()?.parse().ok()?;
    let head = data.get(at..(at + 2000).min(data.len()))?;
    let mark = b"/W[1 4 2]/Index[1 ";
    // Only packed files lost anything.
    let has = |m: &[u8]| head.windows(m.len()).any(|w| w == m);
    if !has(mark) || has(b"/Encrypt") || !data.windows(12).any(|w| w == b"/Type/ObjStm") {
        return None;
    }
    full_index(data.to_vec())
}
/// lopdf leaves the first and last entries out of a packed file's index, and strict readers then give up.
/// Write that index again, complete.
fn full_index(mut v: Vec<u8>) -> Option<Vec<u8>> {
    let tail = String::from_utf8_lossy(&v[v.len().checked_sub(64)?..]).into_owned();
    let at: usize = tail.rsplit("startxref").next()?.split_whitespace().next()?.parse().ok()?;
    let part = v.get(at..)?;
    let id: u32 = std::str::from_utf8(&part[..part.iter().position(|c| *c == b' ')?]).ok()?.parse().ok()?;
    let doc = Document::load_mem(&v).ok()?;
    // Blocks of packed objects it forgot, found by looking for them
    let find = |n: u32| {
        let mark = format!("\n{n} 0 obj\n<</Type/ObjStm").into_bytes();
        v.windows(mark.len()).position(|w| w == mark).map(|p| p as u32 + 1)
    };
    let mut rows = vec![];
    let mut here = HashSet::new();
    let mut boxes = HashSet::new();
    for n in 0..=id {
        use lopdf::xref::XrefEntry::*;
        let (kind, a, b) = match doc.reference_table.get(n) {
            _ if n == id => (1u8, at as u32, 0u16),
            Some(Normal { offset, generation }) => (1, *offset, *generation),
            Some(Compressed { container, index }) => (2, *container, *index),
            _ if n == 0 => (0, 0, 65535),
            _ => find(n).map(|a| (1, a, 0)).unwrap_or((0, 0, 0)),
        };
        match kind { 1 => { here.insert(n); } 2 => { boxes.insert(a); } _ => {} }
        rows.push(kind);
        rows.extend(a.to_be_bytes());
        rows.extend(b.to_be_bytes());
    }
    if !boxes.is_subset(&here) {
        return None;
    }
    let mut d = Dictionary::new();
    for k in [&b"Root"[..], b"Info", b"ID"] {
        if let Ok(o) = doc.trailer.get(k) {
            d.set(k.to_vec(), o.clone());
        }
    }
    let z = flate(&rows).ok()?;
    let hex = |o: &Object| format!("<{}>", o.as_str().unwrap_or_default().iter().map(|b| format!("{b:02X}")).collect::<String>());
    let refer = |k: &[u8]| d.get(k).ok()?.as_reference().ok().map(|r| format!("/{} {} {} R", String::from_utf8_lossy(k), r.0, r.1));
    let ids = d.get(b"ID").ok().and_then(|i| i.as_array().ok()).map(|a| format!("/ID[{}]", a.iter().map(hex).collect::<String>())).unwrap_or_default();
    v.truncate(at);
    v.extend(format!("{id} 0 obj\n<</Type/XRef/Size {}/W[1 4 2]/Index[0 {}]{}{}{ids}/Filter/FlateDecode/Length {}>>\nstream\n", id + 1, id + 1, refer(b"Root")?, refer(b"Info").unwrap_or_default(), z.len()).bytes());
    v.extend(z);
    v.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    Some(v)
}

/// Every page must say the same, and a good sample must look the same.
fn same_content(a: &Pdf, b: &Pdf) -> Result<()> {
    let n = a.page_count();
    let bad = |i: usize| anyhow!("Page {} did not survive compressing, so nothing was saved. Your original is unchanged.", i + 1);
    if b.page_count() != n {
        return Err(bad(n.min(b.page_count())));
    }
    for i in 0..n {
        if a.text(i)? != b.text(i)? || a.annots(i)?.len() != b.annots(i)?.len() {
            return Err(bad(i));
        }
        if i % n.div_ceil(40) == 0 {
            let s = a.page_size(i);
            let z = 220. / s.0.max(s.1);
            let (x, y) = (a.render(i, z, true, false)?, b.render(i, z, true, false)?);
            let off: u64 = x.pixels().zip(y.pixels()).map(|(p, q)| (0..3).map(|k| p[k].abs_diff(q[k]) as u64).sum::<u64>()).sum();
            // Smaller pictures blur a little; missing ones are far off.
            let (dark, gone) = (x.pixels().filter(|p| p[1] < 128).count(), x.pixels().zip(y.pixels()).filter(|(p, q)| p[1] < 110 && q[1] > 225).count());
            if x.dimensions() != y.dimensions() || off / (x.pixels().len() as u64 * 3).max(1) > 8 || gone * 5 > dark + 20 {
                return Err(bad(i));
            }
        }
        a.trim_pages(4);
        b.trim_pages(4);
    }
    Ok(())
}
/// Returns None when the file is already as small as it will get.
pub fn compress(data: &[u8], p: Preset, longest_page_pt: f64, progress: &mut dyn FnMut(f64)) -> Result<Option<Vec<u8>>> {
    let mut doc = load(data)?;
    let cap = (longest_page_pt / 72.0 * p.dpi).max(400.0);
    let mut soft: HashSet<ObjectId> = HashSet::new();
    let mut imgs = vec![];
    for (id, o) in &doc.objects {
        if let Object::Stream(s) = o {
            if s.dict.get(b"Subtype").and_then(|n| n.as_name()).unwrap_or(b"") == b"Image" {
                imgs.push(*id);
                for k in [&b"SMask"[..], b"Mask"] {
                    if let Ok(Object::Reference(r)) = s.dict.get(k) {
                        soft.insert(*r);
                    }
                }
            }
        }
    }
    let total = imgs.len().max(1) as f64;
    for (n, id) in imgs.into_iter().enumerate() {
        progress(n as f64 / total);
        if soft.contains(&id) {
            continue;
        }
        let Some(Object::Stream(s)) = doc.objects.get(&id) else { continue };
        if let Some((bytes, w, h)) = shrink(&doc, s, cap, p.quality) {
            if let Some(Object::Stream(s)) = doc.objects.get_mut(&id) {
                s.dict.remove(b"DecodeParms");
                s.dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
                s.dict.set("Width", w as i64);
                s.dict.set("Height", h as i64);
                s.dict.set("Length", bytes.len() as i64);
                s.content = bytes;
                s.allows_compression = false;
            }
        }
    }
    doc.prune_objects();
    doc.renumber_objects();
    doc.compress();
    let mut v = vec![];
    for k in [&b"Type"[..], b"W", b"Index", b"Filter", b"DecodeParms", b"Length", b"XRefStm", b"Prev"] {
        doc.trailer.remove(k);
    }
    // The plain layout opens everywhere. The packed one is only worth it when the plain one saves nothing.
    doc.reference_table = lopdf::xref::Xref::new(0, lopdf::xref::XrefType::CrossReferenceTable);
    doc.clone().save_to(&mut v)?;
    if v.len() as f64 > data.len() as f64 * 0.95 {
        let mut w = vec![];
        doc.save_with_options(&mut w, SaveOptions::builder().use_object_streams(true).use_xref_streams(true).compression_level(9).build())?;
        if let Some(w) = full_index(w) {
            v = w;
        }
    }
    // Make sure nothing was lost before preferring the smaller file.
    if v.len() >= data.len() {
        return Ok(None);
    }
    same_content(&Pdf::load(Arc::new(data.to_vec()), None)?, &Pdf::load(Arc::new(v.clone()), None)?)?;
    Ok(Some(v))
}

/// Permanently remove everything under `areas`. Each affected page becomes a picture of
/// itself with black boxes, and the original text, images, comments and field values
/// for that page are deleted from the file.
pub fn redact(src: &mut Pdf, areas: &BTreeMap<usize, Vec<Rect>>, pictures: bool) -> Result<(Vec<u8>, usize)> {
    const DPI: f64 = 200.0;
    let mut work = Pdf::load(Arc::new(src.save()?), None)?;
    let mut hard = BTreeMap::new();
    for (i, rects) in areas.iter().filter(|a| !a.1.is_empty()) {
        // Work on a copy, so a half-done page never counts.
        let mut t = Pdf::load(Arc::new(work.save()?), None)?;
        match if pictures { Err(anyhow!("asked for")) } else { t.cut_out(*i, rects) } {
            Ok(()) => work = t,
            Err(_e) => {
                #[cfg(test)]
                println!("picture page {i}: {_e}");
                hard.insert(*i, rects.clone());
            }
        }
    }
    let src = &mut work;
    src.enable_form();
    let mut pics = vec![];
    for (i, rects) in &hard {
        let mut img = src.render_rgb(*i, DPI)?;
        let k = DPI / 72.0;
        for r in rects {
            let (x0, y0) = ((r.x0 * k).floor().max(0.) as u32, (r.y0 * k).floor().max(0.) as u32);
            let (x1, y1) = (((r.x1 * k).ceil().max(0.) as u32).min(img.width()), ((r.y1 * k).ceil().max(0.) as u32).min(img.height()));
            for y in y0..y1 {
                for x in x0..x1 {
                    img.put_pixel(x, y, image::Rgb([0, 0, 0]));
                }
            }
        }
        pics.push((*i, img, src.page_size(*i)));
    }
    let mut doc = load(&src.save()?)?;
    let ids = doc.get_pages();
    let mut dead: BTreeSet<ObjectId> = BTreeSet::new();
    for (i, img, (w, h)) in pics {
        let id = *ids.get(&(i as u32 + 1)).ok_or_else(|| anyhow!("Page {} is missing.", i + 1))?;
        let parent = doc.get_dictionary(id)?.get(b"Parent").cloned()?;
        // Comments and fields hold their own copies of text.
        if let Ok(a) = doc.get_dictionary(id)?.get(b"Annots").cloned() {
            if let Object::Array(a) = doc.dereference(&a)?.1.clone() {
                dead.extend(a.iter().filter_map(|o| o.as_reference().ok()));
            }
        }
        let (iw, ih) = img.dimensions();
        let j = jpeg(&DynamicImage::ImageRgb8(img.clone()), 88)?;
        let mut z = flate(img.as_raw())?;
        let filter: &[u8] = if z.len() <= j.len() {
            b"FlateDecode"
        } else {
            z = j;
            b"DCTDecode"
        };
        let im = doc.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => iw as i64, "Height" => ih as i64,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => Object::Name(filter.to_vec()) },
            z,
        ).with_compression(false));
        let c = doc.add_object(Stream::new(dictionary! {}, format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q").into_bytes()));
        doc.objects.insert(id, Object::Dictionary(dictionary! {
            "Type" => "Page", "Parent" => parent, "MediaBox" => vec![0.into(), 0.into(), Object::Real(w as f32), Object::Real(h as f32)],
            "Rotate" => 0, "Contents" => c, "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => im } }
        }));
    }
    kill_annots(&mut doc, dead.into_iter().collect());
    for o in doc.objects.values_mut() {
        if let Object::Dictionary(d) = o {
            // XFA forms duplicate every field value; tagged structure can duplicate page text.
            for k in [&b"XFA"[..], b"StructTreeRoot", b"MarkInfo"] {
                d.remove(k);
            }
            if let Ok(Object::Dictionary(f)) = d.get_mut(b"AcroForm") {
                f.remove(b"XFA");
            }
        }
    }
    crate::content::drop_unused(&mut doc);
    doc.prune_objects();
    doc.compress();
    Ok((store(doc)?, hard.len()))
}
/// Remove these comments and fields, with every answer and drawing they hold.
pub fn kill_annots(doc: &mut Document, dead: BTreeSet<ObjectId>) {
    for id in &dead {
        let mut cur = Some(*id);
        for _ in 0..16 {
            let Some(c) = cur else { break };
            cur = None;
            if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&c) {
                for k in [&b"V"[..], b"DV", b"RV", b"Contents", b"RC", b"AP", b"MK", b"TU"] {
                    d.remove(k);
                }
                cur = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
            }
        }
    }
    let gone = |o: &Object| o.as_reference().map(|r| dead.contains(&r)).unwrap_or(false);
    for o in doc.objects.values_mut() {
        if let Object::Dictionary(d) = o {
            for k in [&b"Kids"[..], b"Fields"] {
                if let Ok(Object::Array(a)) = d.get_mut(k) {
                    a.retain(|x| !gone(x));
                }
            }
            if let Ok(Object::Dictionary(f)) = d.get_mut(b"AcroForm") {
                f.remove(b"XFA");
                if let Ok(Object::Array(a)) = f.get_mut(b"Fields") {
                    a.retain(|x| !gone(x));
                }
            }
        }
    }
    for id in &dead {
        doc.objects.remove(id);
    }
}

pub fn flate(d: &[u8]) -> Result<Vec<u8>> {
    let mut e = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    e.write_all(d)?;
    Ok(e.finish()?)
}

/// Store a picture in the file, choosing JPEG for photographs that would be huge otherwise.
pub fn picture(doc: &mut Document, img: &image::RgbaImage, jpg: Option<&[u8]>) -> Result<ObjectId> {
    let base = |w: u32, h: u32, cs: &str, filter: &str| lopdf::dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => cs, "BitsPerComponent" => 8, "Filter" => filter };
    let (w, h) = img.dimensions();
    let rgb = DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    if jpg.is_some() {
        // Re-encoding keeps odd colour models and camera rotation out of the file.
        return Ok(doc.add_object(Stream::new(base(w, h, "DeviceRGB", "DCTDecode"), jpeg(&DynamicImage::ImageRgb8(rgb), 93)?)));
    }
    let gray = rgb.pixels().all(|p| p[0] == p[1] && p[1] == p[2]);
    let mut s = if gray { Stream::new(base(w, h, "DeviceGray", "FlateDecode"), flate(&rgb.pixels().map(|p| p[0]).collect::<Vec<_>>())?) } else { Stream::new(base(w, h, "DeviceRGB", "FlateDecode"), flate(rgb.as_raw())?) };
    if s.content.len() > 1_000_000 {
        let j = jpeg(&DynamicImage::ImageRgb8(rgb), 93)?;
        if j.len() * 3 < s.content.len() {
            s = Stream::new(base(w, h, "DeviceRGB", "DCTDecode"), j);
        }
    }
    if img.pixels().any(|p| p[3] < 255) {
        let a: Vec<u8> = img.pixels().map(|p| p[3]).collect();
        let m = doc.add_object(Stream::new(base(w, h, "DeviceGray", "FlateDecode"), flate(&a)?));
        s.dict.set("SMask", m);
    }
    Ok(doc.add_object(s))
}
