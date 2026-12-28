//! Other kinds of files on their way to becoming PDFs. Runs off the main thread, so no PDFium here.
use crate::tools::{self, locate, quiet};
use anyhow::{anyhow, bail, Context, Result};
use lopdf::{dictionary, Document, Object, Stream};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
/// Nothing in a message or book may fetch from the internet or pull in this computer's own files.
pub fn offline(html: &str) -> String {
    let re = |s: &str| regex_lite::Regex::new(s).unwrap();
    let s = re(r"(?is)<(script|iframe|object|embed|frameset|audio|video)\b.*?</(script|iframe|object|embed|frameset|audio|video)\s*>").replace_all(html, "");
    let s = re(r"(?is)<(script|iframe|object|embed|frame|link|base|meta\s+http-equiv)\b[^>]*>").replace_all(&s, "");
    let s = re(r#"(?i)\b(src|background|srcset|poster|data|lowsrc|dynsrc)(\s*=\s*)("(?:[^"]*)"|'(?:[^']*)'|[^\s>]+)"#).replace_all(&s, |c: &regex_lite::Captures| {
        let v = c[3].trim_matches(['"', '\'']).trim_start().to_lowercase();
        if v.starts_with("data:image/") { c[0].to_string() } else { format!("alt{}\"\"", &c[2]) }
    });
    let s = re(r"(?i)@import[^;]*;?").replace_all(&s, "");
    re(r#"(?i)url\(\s*["']?(?:[^)"']*)["']?\s*\)"#).replace_all(&s, "none").into_owned()
}
fn page(title: &str, body: &str) -> String {
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title><style>body {{ font-family: Arial, sans-serif; font-size: 11pt }} pre, code {{ font-family: 'Courier New', monospace; font-size: 9.5pt }} table {{ border-collapse: collapse }} td, th {{ border: 1px solid #999; padding: 3px 6px }}</style></head><body>{body}</body></html>", esc(title))
}
fn base64(d: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    d.chunks(3).flat_map(|c| { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32; (0..4).map(move |k| if k > c.len() { '=' } else { A[(n >> (18 - 6 * k)) as usize & 63] as char }) }).collect()
}
fn letter(head: &[(&str, String)], body: &str, files: &[String]) -> String {
    let mut s = String::new();
    for (k, v) in head.iter().filter(|h| !h.1.is_empty()) {
        s += &format!("<b>{k}:</b> {}<br>", esc(v));
    }
    if !files.is_empty() {
        s += &format!("<b>Attachments:</b> {}<br>", esc(&files.join(", ")));
    }
    format!("<p>{s}</p><hr>{body}")
}
fn plain(t: &str) -> String {
    format!("<p>{}</p>", esc(t.trim()).replace("\r\n", "\n").replace('\n', "<br>"))
}
fn eml(data: &[u8]) -> Result<(String, String)> {
    use mail_parser::{MessageParser, MimeHeaders};
    let m = MessageParser::default().parse(data).ok_or_else(|| anyhow!("That is not an email."))?;
    let who = |a: Option<&mail_parser::Address>| a.map(|a| a.iter().map(|x| match (x.name(), x.address()) { (Some(n), Some(a)) => format!("{n} <{a}>"), (n, a) => n.or(a).unwrap_or("").to_string() }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let mut body = match m.body_html(0) { Some(h) => h.into_owned(), None => plain(&m.body_text(0).unwrap_or_default()) };
    let mut files = vec![];
    for p in m.attachments() {
        let kind = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or(""))).unwrap_or_default();
        match p.content_id().filter(|c| kind.starts_with("image/") && body.contains(&format!("cid:{c}"))) {
            Some(c) => body = body.replace(&format!("cid:{c}"), &format!("data:{kind};base64,{}", base64(p.contents()))),
            None => files.extend(p.attachment_name().map(String::from)),
        }
    }
    let subject = m.subject().unwrap_or("Email").to_string();
    Ok((subject.clone(), letter(&[("From", who(m.from())), ("To", who(m.to())), ("Cc", who(m.cc())), ("Date", m.date().map(|d| d.to_rfc822()).unwrap_or_default()), ("Subject", subject)], &body, &files)))
}
/// Outlook's own message files
fn msg(data: Vec<u8>) -> Result<(String, String)> {
    let mut f = cfb::CompoundFile::open(Cursor::new(data)).map_err(|_| anyhow!("That is not an Outlook message."))?;
    let mut raw = |p: String| -> Option<Vec<u8>> { let mut v = vec![]; f.open_stream(p).ok()?.take(64 << 20).read_to_end(&mut v).ok()?; Some(v) };
    let mut text = |at: &str, id: &str| -> String {
        if let Some(v) = raw(format!("{at}/__substg1.0_{id}001F")) {
            return String::from_utf16_lossy(&v.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).trim_end_matches('\0').to_string();
        }
        raw(format!("{at}/__substg1.0_{id}001E")).map(|v| String::from_utf8(v).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect())).unwrap_or_default().trim_end_matches('\0').to_string()
    };
    let (subject, from, mail, to, cc, body) = (text("", "0037"), text("", "0C1A"), text("", "0C1F"), text("", "0E04"), text("", "0E03"), text("", "1000"));
    let sent = text("", "007D").lines().find_map(|l| l.strip_prefix("Date: ").map(String::from)).unwrap_or_default();
    let files = (0..200).map_while(|k| { let at = format!("/__attach_version1.0_#{k:08X}"); let n = text(&at, "3707"); let n = if n.is_empty() { text(&at, "3704") } else { n }; (!n.is_empty()).then_some(n) }).collect::<Vec<_>>();
    let html = raw("/__substg1.0_10130102".into()).map(|v| String::from_utf8(v).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect()));
    let from = if mail.contains('@') && mail != from { format!("{from} <{mail}>") } else { from };
    Ok((if subject.is_empty() { "Email".into() } else { subject.clone() }, letter(&[("From", from), ("To", to), ("Cc", cc), ("Date", sent), ("Subject", subject)], &html.unwrap_or_else(|| plain(&body)), &files)))
}
fn json(data: &[u8]) -> Result<String> {
    let t = String::from_utf8_lossy(data);
    let v: serde_json::Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| anyhow!("That JSON file has a mistake in it: {e}"))?;
    let s = esc(&serde_json::to_string_pretty(&v)?);
    let re = regex_lite::Regex::new(r#"(&quot;(?:[^&\\]|\\.|&(?:amp|lt|gt);|\\&quot;)*&quot;)(\s*:)?|\b(true|false|null)\b|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b"#).unwrap();
    Ok(format!("<pre>{}</pre>", re.replace_all(&s, |c: &regex_lite::Captures| match (c.get(1), c.get(2)) {
        (Some(k), Some(x)) => format!("<font color=\"#1E55B3\">{}</font>{}", k.as_str(), x.as_str()),
        (Some(k), _) => format!("<font color=\"#2E7D32\">{}</font>", k.as_str()),
        _ => format!("<font color=\"#B0480A\">{}</font>", &c[0]),
    })))
}
/// Pictures as a PDF, one per page, written without PDFium
pub fn album(pics: Vec<Vec<u8>>) -> Result<Vec<u8>> {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let mut kids: Vec<Object> = vec![];
    for data in pics {
        let jpg = data.starts_with(&[0xFF, 0xD8]);
        let img = tools::decode_image(&data)?;
        let (w, h) = (img.0.width(), img.0.height());
        let flat = image::RgbImage::from_fn(w, h, |x, y| { let p = img.0.get_pixel(x, y); let a = p[3] as u32; image::Rgb([0, 1, 2].map(|k| ((p[k] as u32 * a + 255 * (255 - a)) / 255) as u8)) });
        let body = if jpg && img.1 { data } else { crate::surgery::jpeg(&image::DynamicImage::ImageRgb8(flat), 92)? };
        let im = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode" }, body).with_compression(false));
        let z = 792. / w.max(h) as f64;
        let (pw, ph) = (w as f64 * z, h as f64 * z);
        let c = doc.add_object(Stream::new(dictionary! {}, format!("{pw:.2} 0 0 {ph:.2} 0 0 cm /I Do").into_bytes()));
        kids.push(doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), Object::Real(pw as f32), Object::Real(ph as f32)], "Resources" => dictionary! { "XObject" => dictionary! { "I" => im } }, "Contents" => c }).into());
    }
    finish(doc, pages, kids)
}
fn finish(mut doc: Document, pages: lopdf::ObjectId, kids: Vec<Object>) -> Result<Vec<u8>> {
    doc.objects.insert(pages, dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids }.into());
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let mut v = vec![];
    doc.save_to(&mut v)?;
    Ok(v)
}
/// "page 2" before "page 10"
fn natural(s: &str) -> Vec<(u64, String)> {
    let mut out = vec![(0u64, String::new())];
    for c in s.to_lowercase().chars() {
        match c.to_digit(10) {
            Some(d) => { if !out.last().unwrap().1.is_empty() { out.push((0, String::new())); } let l = out.last_mut().unwrap(); l.0 = l.0.saturating_mul(10).saturating_add(d as u64); }
            None => out.last_mut().unwrap().1.push(c),
        }
    }
    out
}
fn unzip(f: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(f)?).map_err(|_| anyhow!("{} is not a ZIP file this app can read.", f.display()))?;
    let (mut out, mut total) = (vec![], 0u64);
    for k in 0..z.len().min(5000) {
        let e = z.by_index(k).map_err(|_| anyhow!("{} is locked or damaged.", f.display()))?;
        let name = e.name().replace('\\', "/");
        if e.is_dir() || name.starts_with("__MACOSX") || name.rsplit('/').next().is_some_and(|n| n.starts_with('.')) {
            continue;
        }
        let mut v = vec![];
        e.take((1 << 30) - total.min(1 << 30) + 1).read_to_end(&mut v)?;
        total += v.len() as u64;
        if total > 1 << 30 {
            bail!("{} unpacks to more than 1 GB, which is too much.", f.display());
        }
        out.push((name, v));
    }
    out.sort_by_key(|x| natural(&x.0));
    Ok(out)
}
fn ext(p: &Path) -> String {
    p.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}
fn helper(names: &[&str], windows: &[&str], linux: &str, win: &str) -> Result<PathBuf> {
    locate(names, windows).ok_or_else(|| anyhow!("{}", if cfg!(windows) { win } else { linux }))
}
/// A Word file without LibreOffice
pub fn word(f: &Path, dir: &Path) -> Result<PathBuf> {
    use std::io::Write;
    let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let raw = std::fs::read(f).with_context(|| f.display().to_string())?;
    if raw.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) { bail!("{name} is locked with a password, or is an old Word file under a new name. Open it in Word and save it again without a password."); }
    let bad = || anyhow!("{name} is damaged, or is not a Word file.");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&raw)).map_err(|_| bad())?;
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let mut total = 0u64;
    for k in 0..z.len() {
        let mut e = z.by_index(k).map_err(|_| bad())?;
        let n = e.name().to_string();
        let mut v = vec![];
        (&mut e).take((1 << 30) - total + 1).read_to_end(&mut v).map_err(|_| bad())?;
        total += v.len() as u64;
        if total > 1 << 30 { bail!("{name} unpacks to more than 1 GB, which is too much."); }
        // Symbol and Wingdings only come with Windows: use ordinary characters for bullets and check boxes.
        if !cfg!(windows) && n.starts_with("word/") && n.ends_with(".xml") { if let Ok(s) = std::str::from_utf8(&v) { v = plain_symbols(s).into_bytes(); } }
        out.start_file(n, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated))?;
        out.write_all(&v)?;
    }
    let docx = out.finish()?.into_inner();
    lay_out(&docx, &name, dir)
}
fn fonts() -> impl Iterator<Item = Vec<u8>> {
    crate::engine::FONT_DATA.iter().chain(&crate::fonts::CARLITO).map(|d| d.to_vec())
}
/// Nothing in someone's file may take the whole program down.
fn guard<T>(name: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(anyhow!("it uses something Pagewright can’t lay out"))).map_err(|e| anyhow!("{name} could not be converted: {e}"))
}
fn lay_out(docx: &[u8], name: &str, dir: &Path) -> Result<PathBuf> {
    let o = fonts().fold(docxide_pdf::ConvertOptions::new().font_cache(false), |o, d| o.font(d));
    let made = dir.join("made.pdf");
    std::fs::write(&made, guard(name, || docxide_pdf::convert(docx, &o).map(|c| c.pdf).map_err(|e| anyhow!("{e}")))?)?;
    Ok(made)
}
const WORD: &[&str] = &["docx", "docm", "dotx", "dotm"];
const OFFICE: &[&str] = &["xlsx", "xlsm", "xltx", "pptx", "pptm", "ppsx"];
const SHEETS: &[&str] = &["xls", "xlsb", "ods"];
const PAGES: &[&str] = &["html", "htm", "txt", "csv", "tsv", "rtf", "epub"];
/// A Word file Pagewright can look inside
pub fn is_word(f: &Path) -> bool {
    WORD.contains(&ext(f).as_str())
}
/// Kinds of file that need no other program
pub fn own(f: &Path) -> bool {
    [WORD, OFFICE, SHEETS, PAGES].iter().any(|l| l.contains(&ext(f).as_str()))
}
fn words(d: Vec<u8>) -> String {
    if d.starts_with(&[0xff, 0xfe]) || d.starts_with(&[0xfe, 0xff]) {
        let big = d[0] == 0xfe;
        return String::from_utf16_lossy(&d[2..].chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect::<Vec<_>>());
    }
    String::from_utf8(d).unwrap_or_else(|e| e.into_bytes().iter().map(|b| crate::structure::WIN_EXTRA.iter().find(|x| x.1 == *b).map_or(*b as char, |x| x.0)).collect())
}
pub fn by_itself(f: &Path, dir: &Path) -> Result<PathBuf> {
    let e = ext(f);
    let e = e.as_str();
    if WORD.contains(&e) { return word(f, dir); }
    let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let raw = std::fs::read(f).with_context(|| f.display().to_string())?;
    if OFFICE.contains(&e) {
        if raw.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) { bail!("{name} is locked with a password. Open it in Office and save it again without one."); }
        let (kind, sheet) = if e.starts_with('x') { (office2pdf::config::Format::Xlsx, true) } else { (office2pdf::config::Format::Pptx, false) };
        let o = office2pdf::config::ConvertOptions { xlsx_ui_script: office2pdf::config::XlsxUiScript::Latin, font_bytes: fonts().collect(), ..Default::default() };
        let v = guard(&name, || office2pdf::convert_bytes(&raw, kind, &o).map(|r| r.pdf).map_err(|e| anyhow!("{e}")))?;
        // Formulas that were never worked out have no result to show.
        if sheet && unsolved(&raw) { bail!("{name} has formulas without saved results, so numbers would be missing. Open it in Excel, save it, and try again."); }
        let made = dir.join("made.pdf");
        std::fs::write(&made, v)?;
        return Ok(made);
    }
    let mut turned = false;
    let html = match e {
        "txt" => format!("<pre>{}</pre>", crate::html::esc(&words(raw))),
        "csv" | "tsv" => {
            let t = words(raw);
            let first = t.lines().next().unwrap_or("");
            let sep = if e == "tsv" { '\t' } else { [',', ';', '\t'].into_iter().max_by_key(|s| (first.matches(*s).count(), *s == ',')).unwrap() };
            let rows = crate::html::csv(&t, sep);
            turned = rows.iter().any(|r| r.len() > 6);
            crate::html::sheet(None, &rows)
        }
        "rtf" => crate::html::rtf(&raw),
        "epub" => book(f)?,
        "xls" | "xlsb" | "ods" => guard(&name, || {
            use calamine::{Data, Reader};
            let mut w = calamine::open_workbook_auto_from_rs(std::io::Cursor::new(raw)).map_err(|e| anyhow!("{e}"))?;
            let names = w.sheet_names().to_vec();
            let mut out = String::new();
            for n in &names {
                let r = w.worksheet_range(n).map_err(|e| anyhow!("{e}"))?;
                let rows: Vec<Vec<String>> = r.rows().map(|r| r.iter().map(|c| match c {
                    Data::Float(x) => { let t = format!("{x:.10}"); t.trim_end_matches('0').trim_end_matches('.').to_string() }
                    Data::DateTime(d) => { let (y, m, d, h, n, _, _) = d.to_ymd_hms_milli(); if (h, n) == (0, 0) { format!("{y}-{m:02}-{d:02}") } else { format!("{y}-{m:02}-{d:02} {h:02}:{n:02}") } },
                    c => c.to_string(),
                }).collect()).collect();
                if rows.is_empty() { continue; }
                turned |= rows[0].len() > 6;
                if !out.is_empty() { out.push_str("<div style=\"page-break-before:always\"></div>"); }
                out.push_str(&crate::html::sheet((names.len() > 1).then_some(n), &rows));
            }
            Ok(out)
        })?,
        _ => offline(&words(raw)),
    };
    lay_out(&crate::html::docx(&html, turned)?, &name, dir)
}
fn unsolved(raw: &[u8]) -> bool {
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(raw)) else { return false };
    let re = regex_lite::Regex::new(r"</f>\s*(<v\s*/>|<v></v>)?\s*</c>").unwrap();
    let some = regex_lite::Regex::new(r"</f>\s*<v>[^<]").unwrap();
    (0..z.len()).any(|k| {
        let Ok(e) = z.by_index(k) else { return false };
        if !e.name().starts_with("xl/worksheets/") { return false; }
        let mut s = String::new();
        e.take(200 << 20).read_to_string(&mut s).is_ok() && s.contains("</f>") && re.is_match(&s) && !some.is_match(&s)
    })
}
/// An e-book's chapters in reading order, pictures included
fn book(f: &Path) -> Result<String> {
    let files: std::collections::HashMap<String, Vec<u8>> = unzip(f)?.into_iter().collect();
    if files.contains_key("META-INF/encryption.xml") && files.contains_key("META-INF/rights.xml") { bail!("{} is copy-protected, so it can’t be converted.", f.display()); }
    let re = |r: &str| regex_lite::Regex::new(r).unwrap();
    let bad = || anyhow!("{} is not an e-book this app can read.", f.display());
    let text = |n: &str| files.get(n).map(|d| String::from_utf8_lossy(d).into_owned());
    let opf = re(r#"full-path\s*=\s*["']([^"']+)"#).captures(&text("META-INF/container.xml").ok_or_else(bad)?).ok_or_else(bad)?[1].to_string();
    let main = text(&opf).ok_or_else(bad)?;
    let join = |base: &str, rel: &str| {
        let mut v: Vec<&str> = base.rsplit_once('/').map(|b| b.0.split('/').collect()).unwrap_or_default();
        for p in rel.split('#').next().unwrap_or("").split('/') { match p { ".." => { v.pop(); } "." | "" => {} p => v.push(p) } }
        v.join("/").replace("%20", " ")
    };
    let get = |t: &str, k: &str| re(&format!(r#"\b{k}\s*=\s*["']([^"']*)"#)).captures(t).map(|c| c[1].to_string()).unwrap_or_default();
    let items: std::collections::HashMap<String, String> = re(r"<(?:\w+:)?item\b[^>]*>").find_iter(&main).map(|m| (get(m.as_str(), "id"), join(&opf, &get(m.as_str(), "href")))).collect();
    let mut out = String::new();
    for m in re(r"<(?:\w+:)?itemref\b[^>]*>").find_iter(&main) {
        let Some((path, t)) = items.get(&get(m.as_str(), "idref")).and_then(|p| Some((p, text(p)?))) else { continue };
        let t = re(r#"(?is)<(?:img|image)\b[^>]*>"#).replace_all(&t, |c: &regex_lite::Captures| {
            let src = Some(get(&c[0], "src")).filter(|s| !s.is_empty()).unwrap_or_else(|| get(&c[0], "xlink:href"));
            files.get(&join(path, &src)).map(|d| format!("<img src=\"data:image/{};base64,{}\">", if d.starts_with(&[0xff, 0xd8]) { "jpeg" } else { "png" }, base64(d))).unwrap_or_default()
        });
        let body = re(r"(?is)<body\b[^>]*>(.*)</body>").captures(&t).map(|c| c[1].to_string()).unwrap_or_default();
        if !out.is_empty() { out.push_str("<div style=\"page-break-before:always\"></div>"); }
        out.push_str(&offline(&body));
    }
    if out.is_empty() { return Err(bad()); }
    Ok(out)
}
pub fn plain_symbols(s: &str) -> String {
    let re = |r: &str| regex_lite::Regex::new(r).unwrap();
    let of = |font: &str, c: u32| Some(match (font, c & 0xff) {
        ("Symbol", 0xb7) | ("Wingdings", 0x6c | 0x9f) => '•',
        ("Wingdings", 0xa7) => '▪',
        ("Wingdings", 0x6e) => '■',
        ("Wingdings", 0xd8) => '➢',
        ("Wingdings", 0xe0) => '→',
        ("Wingdings", 0x6f | 0x71 | 0x72 | 0xa8) | ("Wingdings 2", 0xa3 | 0x2a) => '☐',
        ("Wingdings", 0xfe) | ("Wingdings 2", 0x52) => '☑',
        ("Wingdings", 0xfd | 0x78) | ("Wingdings 2", 0x54 | 0x51) => '☒',
        ("Wingdings", 0xfc) | ("Wingdings 2", 0x50) => '✓',
        ("Wingdings", 0xfb) | ("Wingdings 2", 0x4f) => '✗',
        _ => return None,
    });
    let s = re(r#"<w:sym\b[^>]*/>"#).replace_all(s, |c: &regex_lite::Captures| {
        let get = |k: &str| re(&format!(r#"w:{k}="([^"]*)""#)).captures(&c[0]).map(|m| m[1].to_string()).unwrap_or_default();
        u32::from_str_radix(&get("char"), 16).ok().and_then(|n| of(&get("font"), n)).map_or(c[0].to_string(), |x| format!("<w:t>{x}</w:t>"))
    }).into_owned();
    re(r#"(?s)<w:lvl\b.*?</w:lvl>"#).replace_all(&s, |c: &regex_lite::Captures| {
        let font = re(r#"w:ascii="(Symbol|Wingdings|Wingdings 2)""#).captures(&c[0]).map(|m| m[1].to_string()).unwrap_or_default();
        let text = re(r#"<w:lvlText\b[^>]*w:val="([^"]*)""#).captures(&c[0]).map(|m| m[1].to_string()).unwrap_or_default();
        let n = text.strip_prefix("&#x").and_then(|t| u32::from_str_radix(t.trim_end_matches(';'), 16).ok()).or_else(|| text.chars().next().filter(|_| text.chars().count() == 1).map(|c| c as u32));
        match n.and_then(|n| of(&font, n)) {
            Some(x) => c[0].replacen(&format!("w:val=\"{text}\""), &format!("w:val=\"{x}\""), 1).replace(&format!("=\"{font}\""), "=\"Arial\""),
            None => c[0].to_string(),
        }
    }).into_owned()
}
/// Files LibreOffice can't read, or reads badly. None means: leave it to LibreOffice.
pub fn special(f: &Path, dir: &Path) -> Result<Option<PathBuf>> {
    let e = ext(f);
    let stem = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let out = dir.join("made.pdf");
    let read = || std::fs::read(f).with_context(|| f.display().to_string());
    let html = match e.as_str() {
        "md" | "markdown" => {
            use pulldown_cmark::{html, Options, Parser};
            let t = String::from_utf8_lossy(&read()?).into_owned();
            let mut s = String::new();
            html::push_html(&mut s, Parser::new_ext(&t, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES));
            page(&stem, &s.replace("<table>", "<table border=\"1\" cellpadding=\"4\" cellspacing=\"0\">"))
        }
        "json" => page(&stem, &json(&read()?)?),
        "eml" => { let (t, b) = eml(&read()?)?; page(&t, &b) }
        "msg" => { let (t, b) = msg(read()?)?; page(&t, &b) }
        "mobi" | "azw" | "azw3" | "prc" => {
            let bad = || anyhow!("{stem} is copy-protected or damaged, so it can’t be converted.");
            let m = mobi::Mobi::new(read()?).map_err(|_| bad())?;
            if m.encryption() != mobi::headers::Encryption::No { return Err(bad()); }
            let t = m.content_as_string_lossy();
            if t.trim().is_empty() { return Err(bad()); }
            // Pictures are numbered in the order they are stored.
            let pics = m.image_records();
            let re = regex_lite::Regex::new(r#"(?i)<img\b[^>]*\brecindex\s*=\s*["']?0*(\d+)["']?[^>]*>"#).unwrap();
            let t = re.replace_all(&t, |c: &regex_lite::Captures| c[1].parse::<usize>().ok().and_then(|n| pics.get(n.checked_sub(1)?)).map(|r| { let k = if r.content.starts_with(&[0x89, b'P']) { "png" } else if r.content.starts_with(b"GIF") { "gif" } else { "jpeg" }; format!("<img src=\"data:image/{k};base64,{}\">", base64(r.content)) }).unwrap_or_default()).into_owned();
            let t = regex_lite::Regex::new(r"(?i)<mbp:pagebreak[^>]*>").unwrap().replace_all(&t, "<p style=\"page-break-before: always\"></p>").into_owned();
            page(&m.title(), &t)
        }
        "cbz" => {
            let v: Vec<Vec<u8>> = unzip(f)?.into_iter().filter(|x| tools::IMG_EXT.contains(&ext(Path::new(&x.0)).as_str())).map(|x| x.1).collect();
            if v.is_empty() { bail!("{stem} has no pictures in it."); }
            std::fs::write(&out, album(v)?)?;
            return Ok(Some(out));
        }
        "djvu" | "djv" => {
            let exe = helper(&["ddjvu"], &[r"C:\Program Files (x86)\DjVuLibre\ddjvu.exe", r"C:\Program Files\DjVuLibre\ddjvu.exe"], "DjVu files need DjVuLibre. On CachyOS or Arch: sudo pacman -S djvulibre", "DjVu files need DjVuLibre. In a terminal: winget install DjVuLibre.DjView")?;
            let r = quiet(Command::new(exe).args(["-format=pdf", "-quality=85"]).arg(std::path::absolute(f)?).arg(&out)).output()?;
            if !r.status.success() || !out.exists() { bail!("{stem} could not be converted. {}", String::from_utf8_lossy(&r.stderr).trim()); }
            return Ok(Some(out));
        }
        "xps" | "oxps" => {
            let r = match locate(&["xpstopdf"], &[]) {
                Some(x) => quiet(Command::new(x).arg(std::path::absolute(f)?).arg(&out)).output()?,
                None => quiet(Command::new(helper(&["mutool"], &[], "XPS files need MuPDF’s tools. On CachyOS or Arch: sudo pacman -S mupdf-tools", "XPS files need MuPDF’s tools. In a terminal: winget install ArtifexSoftware.mutool")?).args(["convert", "-o"]).arg(&out).arg(std::path::absolute(f)?)).output()?,
            };
            if !out.exists() { bail!("{stem} could not be converted. {}", String::from_utf8_lossy(&r.stderr).trim()); }
            return Ok(Some(out));
        }
        "zip" => {
            let mut doc = Document::with_version("1.7");
            let pages = doc.new_object_id();
            let mut base = Document::load_mem(&finish(std::mem::take(&mut doc), pages, vec![])?)?;
            let mut n = 0;
            for (k, (name, data)) in unzip(f)?.into_iter().enumerate() {
                let e = ext(Path::new(&name));
                let title = Path::new(&name).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let made = if e == "pdf" { data } else if tools::IMG_EXT.contains(&e.as_str()) { album(vec![data])? } else if tools::OFFICE_EXT.contains(&e.as_str()) && e != "zip" {
                    let d = dir.join(format!("z{k}"));
                    std::fs::create_dir(&d)?;
                    let p = d.join(format!("in.{e}"));
                    std::fs::write(&p, data)?;
                    std::fs::read(tools::office(&p, &d).with_context(|| name.clone())?)?
                } else { continue };
                let src = Document::load_mem(&made).map_err(|_| anyhow!("{name} could not be read."))?;
                if src.is_encrypted() { bail!("{name} is locked with a password. Unlock it first."); }
                crate::merge::graft_pages(&mut base, src, usize::MAX, Some(&title))?;
                n += 1;
            }
            if n == 0 { bail!("{stem} has nothing in it that can become a PDF."); }
            base.prune_objects();
            let mut v = vec![];
            base.save_to(&mut v)?;
            std::fs::write(&out, v)?;
            return Ok(Some(out));
        }
        _ => return Ok(None),
    };
    if tools::libreoffice().is_none() { return lay_out(&crate::html::docx(&offline(&html), false)?, &stem, dir).map(Some); }
    let h = dir.join("made.html");
    std::fs::write(&h, offline(&html))?;
    tools::libre(&h, dir, true).map(Some)
}
/// Photoshop files: the finished picture stored at the end
pub fn psd(d: &[u8]) -> Result<image::RgbaImage> {
    let bad = || anyhow!("That Photoshop file can’t be read. Save it as PNG first.");
    let u16 = |p: usize| d.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).ok_or_else(bad);
    let u32 = |p: usize| d.get(p..p + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(bad);
    if !d.starts_with(b"8BPS") || u16(4)? != 1 { return Err(bad()); }
    let (ch, h, w, depth, mode) = (u16(12)?, u32(14)?, u32(18)?, u16(22)?, u16(24)?);
    let need = match mode { 1 => 1, 3 => 3, 4 => 4, _ => return Err(bad()) };
    if !matches!(depth, 8 | 16) || ch < need || w * h == 0 || w > 30000 || h > 30000 || w * h > 400_000_000 { return Err(bad()); }
    let mut p = 26;
    for _ in 0..3 { p += 4 + u32(p)?; }
    let (how, row) = (u16(p)?, w * depth / 8);
    p += 2;
    let mut planes: Vec<Vec<u8>> = vec![];
    match how {
        0 => for c in 0..need { planes.push(d.get(p + c * row * h..p + (c + 1) * row * h).ok_or_else(bad)?.to_vec()); },
        1 => {
            let mut at = p + ch * h * 2;
            for c in 0..need {
                let mut v = Vec::with_capacity(row * h);
                for y in 0..h {
                    let n = u16(p + (c * h + y) * 2)?;
                    let (src, mut k, stop) = (d.get(at..at + n).ok_or_else(bad)?, 0, v.len() + row);
                    while k < n && v.len() < stop {
                        let b = src[k] as i8 as i32;
                        k += 1;
                        if b >= 0 { let m = (b as usize + 1).min(n - k); v.extend(&src[k..k + m]); k += b as usize + 1; } else if b > -128 && k < n { v.extend(std::iter::repeat_n(src[k], (1 - b) as usize)); k += 1; }
                    }
                    v.resize(stop, 0);
                    at += n;
                }
                planes.push(v);
            }
        }
        _ => return Err(bad()),
    }
    let step = depth / 8;
    Ok(image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let k = (y as usize * w + x as usize) * step;
        let c = |n: usize| planes[n][k];
        image::Rgba(match mode { 1 => [c(0), c(0), c(0), 255], 3 => [c(0), c(1), c(2), 255], _ => { let m = |n: usize| (c(n) as u32 * c(3) as u32 / 255) as u8; [m(0), m(1), m(2), 255] } })
    }))
}
pub fn heic(d: &[u8]) -> Result<image::RgbaImage> {
    let bad = |e: String| anyhow!("That HEIC photo can’t be read. {e}");
    let mut x = zune_heic::HeifDecoder::new(zune_heic::zune_core::bytestream::ZCursor::new(d));
    let px = x.decode().map_err(|e| bad(format!("{e:?}")))?;
    let (w, h) = (x.width().unwrap_or(0), x.height().unwrap_or(0));
    let n = px.len() / (w * h).max(1);
    if !(1..=4).contains(&n) { return Err(bad(String::new())); }
    Ok(image::RgbaImage::from_fn(w as u32, h as u32, |a, b| { let p = &px[(b as usize * w + a as usize) * n..][..n]; image::Rgba(match n { 1 => [p[0], p[0], p[0], 255], 2 => [p[0], p[0], p[0], p[1]], 3 => [p[0], p[1], p[2], 255], _ => [p[0], p[1], p[2], p[3]] }) }))
}
