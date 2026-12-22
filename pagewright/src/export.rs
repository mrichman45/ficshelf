//! PDF to Word, Excel and PowerPoint. Plain OOXML written by hand.
use crate::engine::*;
use crate::geom::*;
use anyhow::Result;
use std::fmt::Write as _;
use std::io::{Cursor, Write};
use zip::{write::SimpleFileOptions, ZipWriter};

type Files = Vec<(String, Vec<u8>)>;
const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006";

fn esc(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{fffe}' | '\u{ffff}'))
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        })
        .collect()
}
fn pack(files: Files) -> Result<Vec<u8>> {
    let mut z = ZipWriter::new(Cursor::new(vec![]));
    for (n, d) in files {
        z.start_file(n, SimpleFileOptions::default())?;
        z.write_all(&d)?;
    }
    Ok(z.finish()?.into_inner())
}
fn rels(v: &[(String, &str, String)]) -> Vec<u8> {
    let mut s = format!(r#"{HEAD}<Relationships xmlns="{PKG}/relationships">"#);
    for (id, ty, target) in v {
        let _ = write!(s, r#"<Relationship Id="{id}" Type="{REL}/{ty}" Target="{target}"/>"#);
    }
    (s + "</Relationships>").into_bytes()
}
fn types(over: &[(String, &str)]) -> Vec<u8> {
    let mut s = format!(r#"{HEAD}<Types xmlns="{PKG}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/>"#);
    for (p, t) in over {
        let _ = write!(s, r#"<Override PartName="{p}" ContentType="application/vnd.openxmlformats-officedocument.{t}+xml"/>"#);
    }
    (s + "</Types>").into_bytes()
}

/// Rows of (box, text) cells, top to bottom, left to right.
pub fn cells(chars: &[Ch]) -> Vec<Vec<(Rect, String)>> {
    let mut rows: Vec<(f64, f64, Vec<&Ch>)> = vec![];
    for c in chars.iter().filter(|c| !c.c.is_control() && c.r.h() > 0.1 && (c.c != ' ' || c.r.w() > 0.)) {
        let (mid, h) = ((c.r.y0 + c.r.y1) / 2., c.r.h());
        match rows.iter_mut().rev().find(|r| (r.0 - mid).abs() < r.1.min(h) * 0.45) {
            Some(r) => r.2.push(c),
            None => rows.push((mid, h, vec![c])),
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter()
        .filter_map(|(_, h, mut cs)| {
            cs.sort_by(|a, b| a.r.x0.total_cmp(&b.r.x0));
            let mut out: Vec<(Rect, String)> = vec![];
            for c in cs.into_iter().filter(|c| !c.c.is_whitespace()) {
                match out.last_mut() {
                    Some((r, s)) if c.r.x0 - r.x1 < h * 0.75 => {
                        if c.r.x0 - r.x1 > h * 0.12 {
                            s.push(' ');
                        }
                        s.push(c.c);
                        *r = r.union(&c.r);
                    }
                    _ => out.push((c.r, c.c.to_string())),
                }
            }
            (!out.is_empty()).then_some(out)
        })
        .collect()
}

struct Line {
    rect: Rect,
    runs: Vec<(String, Style)>,
}
enum Block {
    Para(Vec<(String, Style)>, f64),
    Pic(usize, f64, f64),
}

pub fn docx(pdf: &Pdf, progress: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    let n = pdf.page_count();
    let mut media: Vec<Vec<u8>> = vec![];
    let mut body = String::new();
    let mut sect = String::new();
    for i in 0..n {
        progress(i as f64 / n as f64);
        let (pw, ph) = pdf.page_size(i);
        let items = pdf.items(i)?;
        let has_text = items.iter().any(|t| matches!(t.kind, ItemKind::Text { .. }));
        let mut blocks: Vec<Block> = vec![];
        let mut lines: Vec<Line> = vec![];
        let left = items.iter().filter(|t| t.kind != ItemKind::Image).map(|t| t.rect.x0).fold(f64::MAX, f64::min).clamp(0., pw);
        let right = items.iter().filter(|t| t.kind != ItemKind::Image).map(|t| t.rect.x1).fold(0., f64::max);
        let flush = |lines: &mut Vec<Line>, blocks: &mut Vec<Block>| {
            let mut prev: Option<(Rect, f64)> = None;
            for l in lines.drain(..) {
                let size = l.runs[0].1.size;
                let joined = prev.is_some_and(|(p, s): (Rect, f64)| {
                    (s - size).abs() < 0.6 && l.rect.y0 > p.y0 && l.rect.y1 - p.y1 < size * 1.75 && p.x1 > right - (right - left) * 0.18 && (l.rect.x0 - p.x0) < size * 1.2
                });
                match (joined, blocks.last_mut()) {
                    (true, Some(Block::Para(r, _))) => {
                        if let Some((t, _)) = r.last_mut() {
                            if !t.ends_with(' ') && !t.ends_with('-') {
                                t.push(' ');
                            }
                        }
                        r.extend(l.runs);
                    }
                    _ => blocks.push(Block::Para(l.runs, (l.rect.x0 - left).max(0.))),
                }
                prev = Some((l.rect, size));
            }
        };
        for it in &items {
            match &it.kind {
                ItemKind::Text { text, style, .. } => {
                    let same = lines.last().is_some_and(|l| {
                        let o = l.rect.y1.min(it.rect.y1) - l.rect.y0.max(it.rect.y0);
                        o > 0.5 * l.rect.h().min(it.rect.h()) && it.rect.x0 > l.rect.x1 - style.size * 0.4
                    });
                    if same {
                        let l = lines.last_mut().unwrap();
                        let gap = it.rect.x0 - l.rect.x1;
                        let ends = l.runs.last().is_some_and(|r| r.0.ends_with(' ')) || text.starts_with(' ');
                        let sep = if gap > style.size * 1.3 { "\t" } else if gap > style.size * 0.14 && !ends { " " } else { "" };
                        l.runs.push((format!("{sep}{text}"), *style));
                        l.rect = l.rect.union(&it.rect);
                    } else {
                        lines.push(Line { rect: it.rect, runs: vec![(text.clone(), *style)] });
                    }
                }
                ItemKind::Image if it.rect.w() > 8. && it.rect.h() > 8. => {
                    let backdrop = it.rect.w() > pw * 0.9 && it.rect.h() > ph * 0.9;
                    if backdrop && !pdf.text(i)?.trim().is_empty() {
                        continue;
                    }
                    if let Ok(img) = pdf.item_image(i, it) {
                        flush(&mut lines, &mut blocks);
                        let mut b = vec![];
                        img.write_to(&mut Cursor::new(&mut b), image::ImageFormat::Png)?;
                        media.push(b);
                        blocks.push(Block::Pic(media.len(), it.rect.w().min(pw - 72.), it.rect.h()));
                    }
                }
                _ => {}
            }
        }
        flush(&mut lines, &mut blocks);
        if !has_text {
            // OCR layers and text nested inside embedded artwork
            for row in cells(&pdf.chars(i)?) {
                let st = Style { size: (row[0].0.h() * 0.85).clamp(6., 40.), ..Default::default() };
                blocks.push(Block::Para(vec![(row.into_iter().map(|c| c.1).collect::<Vec<_>>().join("\t"), st)], 0.));
            }
        }
        for b in blocks {
            match b {
                Block::Para(runs, ind) => {
                    let ind = if ind < 4. { 0 } else { (ind * 20.) as i64 };
                    let _ = write!(body, r#"<w:p><w:pPr><w:spacing w:after="100"/><w:ind w:left="{ind}"/></w:pPr>"#);
                    for (t, s) in runs {
                        let f = match s.family {
                            Family::Sans => "Arial",
                            Family::Serif => "Times New Roman",
                            Family::Mono => "Courier New",
                            f => crate::fonts::name(f),
                        };
                        let _ = write!(body, r#"<w:r><w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}"/>{}{}<w:color w:val="{:02X}{:02X}{:02X}"/><w:sz w:val="{}"/></w:rPr>"#,
                            if s.bold { "<w:b/>" } else { "" }, if s.italic { "<w:i/>" } else { "" }, s.color[0], s.color[1], s.color[2], ((s.size * 2.).round() as i64).clamp(2, 400));
                        for (k, part) in t.split('\t').enumerate() {
                            if k > 0 {
                                body += "<w:tab/>";
                            }
                            let _ = write!(body, r#"<w:t xml:space="preserve">{}</w:t>"#, esc(part));
                        }
                        body += "</w:r>";
                    }
                    body += "</w:p>";
                }
                Block::Pic(id, w, h) => {
                    let (cx, cy) = ((w * 12700.) as i64, (h * 12700.) as i64);
                    let _ = write!(body, r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="Picture {id}"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="{id}" name="Picture {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#);
                }
            }
        }
        let m = if left < 200. { left.max(28.) } else { 72. };
        let mr = (pw - right).clamp(28., 72.);
        sect = format!(r#"<w:sectPr><w:pgSz w:w="{}" w:h="{}"{}/><w:pgMar w:top="900" w:right="{}" w:bottom="900" w:left="{}" w:header="400" w:footer="400" w:gutter="0"/></w:sectPr>"#,
            (pw * 20.) as i64, (ph * 20.) as i64, if pw > ph { r#" w:orient="landscape""# } else { "" }, (mr * 20.) as i64, (m * 20.) as i64);
        if i + 1 < n {
            let _ = write!(body, "<w:p><w:pPr>{sect}</w:pPr></w:p>");
        }
    }
    let doc = format!(r#"{HEAD}<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body>{body}{sect}</w:body></w:document>"#);
    let mut f: Files = vec![
        ("[Content_Types].xml".into(), types(&[("/word/document.xml".into(), "wordprocessingml.document.main")])),
        ("_rels/.rels".into(), rels(&[("rId1".into(), "officeDocument", "word/document.xml".into())])),
        ("word/document.xml".into(), doc.into_bytes()),
        ("word/_rels/document.xml.rels".into(), rels(&(1..=media.len()).map(|k| (format!("rId{k}"), "image", format!("media/image{k}.png"))).collect::<Vec<_>>())),
    ];
    f.extend(media.into_iter().enumerate().map(|(k, d)| (format!("word/media/image{}.png", k + 1), d)));
    pack(f)
}

/// Numbers become real numbers; IDs with leading zeros and long digit strings stay text.
fn number(s: &str) -> Option<(f64, bool)> {
    let neg = s.starts_with('-') || (s.starts_with('(') && s.ends_with(')'));
    let t = s.trim_matches(|c| c == '(' || c == ')').trim_start_matches('-');
    let money = t.starts_with('$');
    let t = t.trim_start_matches('$').trim();
    if t.contains(',') {
        let whole = t.split('.').next()?;
        let mut p = whole.split(',');
        if !(1..=3).contains(&p.next()?.len()) || !p.all(|x| x.len() == 3) {
            return None;
        }
    }
    let t = t.replace(',', "");
    if t.is_empty() || t.len() > 15 || !t.starts_with(|c: char| c.is_ascii_digit()) || !t.chars().all(|c| c.is_ascii_digit() || c == '.') || (t.len() > 1 && t.starts_with('0') && !t.starts_with("0.")) {
        return None;
    }
    t.parse::<f64>().ok().map(|v| (if neg { -v } else { v }, money))
}
fn col(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return s;
        }
        n = n / 26 - 1;
    }
}

pub fn xlsx(pdf: &Pdf, progress: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    let n = pdf.page_count();
    let mut over = vec![("/xl/workbook.xml".to_string(), "spreadsheetml.sheet.main"), ("/xl/styles.xml".into(), "spreadsheetml.styles")];
    let (mut sheets, mut rl, mut parts) = (String::new(), vec![], Files::new());
    for i in 0..n {
        progress(i as f64 / n as f64);
        let rows = cells(&pdf.chars(i)?);
        let (pw, _) = pdf.page_size(i);
        // Columns are the horizontal bands that cells share; titles and sentences do not count.
        let mut bands: Vec<(f64, f64)> = rows.iter().filter(|r| r.len() > 1).flatten().filter(|c| c.0.w() < pw * 0.45).map(|c| (c.0.x0, c.0.x1)).collect();
        bands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cols: Vec<(f64, f64)> = vec![];
        for b in bands {
            match cols.last_mut() {
                Some(c) if b.0 < c.1 => c.1 = c.1.max(b.1),
                _ => cols.push(b),
            }
        }
        let mut s = format!(r#"{HEAD}<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#);
        if !cols.is_empty() {
            s += "<cols>";
            for (k, c) in cols.iter().enumerate() {
                let _ = write!(s, r#"<col min="{0}" max="{0}" width="{1:.1}" customWidth="1"/>"#, k + 1, ((c.1 - c.0) / 5.0 + 3.0).clamp(8., 60.));
            }
            s += "</cols>";
        }
        s += "<sheetData>";
        for (y, r) in rows.iter().enumerate() {
            let _ = write!(s, r#"<row r="{}">"#, y + 1);
            let mut next = 0;
            for (rect, t) in r {
                let mid = (rect.x0 + rect.x1) / 2.;
                let best = if r.len() == 1 && rect.w() > pw * 0.45 { 0 } else {
                    (0..cols.len()).min_by(|a, b| {
                        let d = |c: &(f64, f64)| (c.0 - mid).max(mid - c.1).max(0.);
                        d(&cols[*a]).total_cmp(&d(&cols[*b]))
                    }).unwrap_or(0)
                };
                let x = best.max(next);
                next = x + 1;
                let at = format!("{}{}", col(x), y + 1);
                match number(t) {
                    Some((v, money)) => { let _ = write!(s, r#"<c r="{at}" s="{}"><v>{v}</v></c>"#, money as u8); }
                    None => { let _ = write!(s, r#"<c r="{at}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, esc(t)); }
                }
            }
            s += "</row>";
        }
        s += "</sheetData></worksheet>";
        let k = i + 1;
        let _ = write!(sheets, r#"<sheet name="Page {k}" sheetId="{k}" r:id="rId{k}"/>"#);
        over.push((format!("/xl/worksheets/sheet{k}.xml"), "spreadsheetml.worksheet"));
        rl.push((format!("rId{k}"), "worksheet", format!("worksheets/sheet{k}.xml")));
        parts.push((format!("xl/worksheets/sheet{k}.xml"), s.into_bytes()));
    }
    rl.push((format!("rId{}", n + 1), "styles", "styles.xml".into()));
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let styles = format!(r#"{HEAD}<styleSheet xmlns="{ns}"><numFmts count="1"><numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0.00"/></numFmts><fonts count="1"><font><sz val="11"/><name val="Arial"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf xfId="0"/><xf numFmtId="164" xfId="0" applyNumberFormat="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#);
    let mut f: Files = vec![
        ("[Content_Types].xml".into(), types(&over)),
        ("_rels/.rels".into(), rels(&[("rId1".into(), "officeDocument", "xl/workbook.xml".into())])),
        ("xl/workbook.xml".into(), format!(r#"{HEAD}<workbook xmlns="{ns}" xmlns:r="{REL}"><sheets>{sheets}</sheets></workbook>"#).into_bytes()),
        ("xl/_rels/workbook.xml.rels".into(), rels(&rl)),
        ("xl/styles.xml".into(), styles.into_bytes()),
    ];
    f.extend(parts);
    pack(f)
}

/// Each page becomes a full-slide picture, which always looks right but is not editable text.
pub fn pptx(pdf: &Pdf, editable: bool, progress: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    let n = pdf.page_count();
    let (w, h) = pdf.page_size(0);
    let (sx, sy) = ((w * 12700.) as i64, (h * 12700.) as i64);
    let ns = format!(r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#);
    let tree = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
    let mut over = vec![
        ("/ppt/presentation.xml".to_string(), "presentationml.presentation.main"),
        ("/ppt/slideMasters/slideMaster1.xml".into(), "presentationml.slideMaster"),
        ("/ppt/slideLayouts/slideLayout1.xml".into(), "presentationml.slideLayout"),
        ("/ppt/theme/theme1.xml".into(), "theme"),
    ];
    let mut rl = vec![("rId1".to_string(), "slideMaster", "slideMasters/slideMaster1.xml".to_string()), ("rId2".into(), "theme", "theme/theme1.xml".into())];
    let (mut ids, mut parts) = (String::new(), Files::new());
    for i in 0..n {
        progress(i as f64 / n as f64);
        let k = i + 1;
        let (pw, ph) = pdf.page_size(i);
        let z = (w / pw).min(h / ph) * 12700.;
        let (cx, cy) = ((pw * z) as i64, (ph * z) as i64);
        let paras = if editable { pdf.paras(i)? } else { vec![] };
        let words: Vec<usize> = paras.iter().flat_map(|p| p.as_item().objs).collect();
        let j = crate::surgery::jpeg(&image::DynamicImage::ImageRgb8(pdf.render_without(i, &words, 170.)?), 88)?;
        let mut boxes = String::new();
        for (n, p) in paras.iter().enumerate() {
            let one = p.line_count() == 1;
            // A little extra room, because fonts differ between computers.
            let (bw, bh) = (p.rect.w() * 1.04 + 6., p.rect.h() + 4.);
            let runs: String = p.runs().iter().map(|(t, s)| format!(r#"<a:r><a:rPr lang="en-US" sz="{}"{}{}><a:solidFill><a:srgbClr val="{:02X}{:02X}{:02X}"/></a:solidFill><a:latin typeface="{}"/></a:rPr><a:t>{}</a:t></a:r>"#,
                ((s.size * z / 12700. * 100.).round() as i64).clamp(100, 40000), if s.bold { r#" b="1""# } else { "" }, if s.italic { r#" i="1""# } else { "" }, s.color[0], s.color[1], s.color[2],
                esc(match s.family { Family::Serif => "Times New Roman", Family::Mono => "Courier New", Family::Sans => "Arial", f => crate::fonts::name(f) }), esc(t))).collect();
            let _ = write!(boxes, r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="Text {}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="{}" lIns="0" tIns="0" rIns="0" bIns="0"/><a:lstStyle/><a:p>{runs}</a:p></p:txBody></p:sp>"#,
                n + 3, n + 1, (sx - cx) / 2 + (p.rect.x0 * z) as i64, (sy - cy) / 2 + (p.rect.y0 * z) as i64, (bw * z) as i64, (bh * z) as i64, if one { "none" } else { "square" });
        }
        pdf.trim_pages(8);
        parts.push((format!("ppt/media/image{k}.jpeg"), j));
        parts.push((format!("ppt/slides/slide{k}.xml"), format!(r#"{HEAD}<p:sld {ns}><p:cSld><p:spTree>{tree}<p:pic><p:nvPicPr><p:cNvPr id="2" name="Page {k}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>{boxes}</p:spTree></p:cSld></p:sld>"#, (sx - cx) / 2, (sy - cy) / 2).into_bytes()));
        parts.push((format!("ppt/slides/_rels/slide{k}.xml.rels"), rels(&[("rId1".into(), "slideLayout", "../slideLayouts/slideLayout1.xml".into()), ("rId2".into(), "image", format!("../media/image{k}.jpeg"))])));
        over.push((format!("/ppt/slides/slide{k}.xml"), "presentationml.slide"));
        rl.push((format!("rId{}", k + 2), "slide", format!("slides/slide{k}.xml")));
        let _ = write!(ids, r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + k, k + 2);
    }
    let clr: String = [("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "1F2937"), ("lt2", "F3F4F6"), ("accent1", "2F6FED"), ("accent2", "E07A3F"), ("accent3", "3A9D6E"), ("accent4", "B8487A"), ("accent5", "7A5CC9"), ("accent6", "C79A2B"), ("hlink", "2F6FED"), ("folHlink", "7A5CC9")]
        .iter().map(|(n, c)| format!(r#"<a:{n}><a:srgbClr val="{c}"/></a:{n}>"#)).collect();
    let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#.repeat(3);
    let ln = r#"<a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#.repeat(3);
    let fx = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let mut f: Files = vec![
        ("[Content_Types].xml".into(), types(&over)),
        ("_rels/.rels".into(), rels(&[("rId1".into(), "officeDocument", "ppt/presentation.xml".into())])),
        ("ppt/presentation.xml".into(), format!(r#"{HEAD}<p:presentation {ns}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{sx}" cy="{sy}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#).into_bytes()),
        ("ppt/_rels/presentation.xml.rels".into(), rels(&rl)),
        ("ppt/slideMasters/slideMaster1.xml".into(), format!(r#"{HEAD}<p:sldMaster {ns}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#).into_bytes()),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), rels(&[("rId1".into(), "slideLayout", "../slideLayouts/slideLayout1.xml".into()), ("rId2".into(), "theme", "../theme/theme1.xml".into())])),
        ("ppt/slideLayouts/slideLayout1.xml".into(), format!(r#"{HEAD}<p:sldLayout {ns} type="blank"><p:cSld name="Blank"><p:spTree>{tree}</p:spTree></p:cSld></p:sldLayout>"#).into_bytes()),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), rels(&[("rId1".into(), "slideMaster", "../slideMasters/slideMaster1.xml".into())])),
        ("ppt/theme/theme1.xml".into(), format!(r#"{HEAD}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Pagewright"><a:themeElements><a:clrScheme name="P">{clr}</a:clrScheme><a:fontScheme name="P"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="P"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>{ln}</a:lnStyleLst><a:effectStyleLst>{fx}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#).into_bytes()),
    ];
    f.extend(parts);
    pack(f)
}

pub fn csv(pdf: &Pdf) -> Result<Vec<u8>> {
    let mut s = String::from("\u{feff}");
    for i in 0..pdf.page_count() {
        for row in cells(&pdf.chars(i)?) {
            let r: Vec<String> = row.iter().map(|c| if c.1.contains([',', '"', '\n']) { format!("\"{}\"", c.1.replace('"', "\"\"")) } else { c.1.clone() }).collect();
            s += &r.join(",");
            s += "\r\n";
        }
        pdf.trim_pages(16);
    }
    Ok(s.into_bytes())
}

/// Paragraphs, headings and pictures in reading order, as one self-contained page.
pub fn html(pdf: &Pdf, title: &str, progress: &mut dyn FnMut(f64)) -> Result<Vec<u8>> {
    let mut s = format!("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{}</title><style>body{{max-width:46rem;margin:2rem auto;padding:0 1rem;font:1rem/1.5 sans-serif}}img{{max-width:100%}}hr{{border:0;border-top:1px solid #ccc;margin:2rem 0}}</style></head><body>\n", esc(title));
    let n = pdf.page_count();
    for i in 0..n {
        progress(i as f64 / n as f64);
        if i > 0 {
            s += "<hr>\n";
        }
        let paras = pdf.paras(i)?;
        let mut sizes: Vec<f64> = paras.iter().flat_map(|p| std::iter::repeat_n(p.style.size, p.text.len() / 20 + 1)).collect();
        sizes.sort_by(f64::total_cmp);
        let body = sizes.get(sizes.len() / 2).copied().unwrap_or(12.);
        let (pw, ph) = pdf.page_size(i);
        let mut parts: Vec<(f64, String)> = vec![];
        for p in &paras {
            let k = p.style.size / body;
            let tag = if k > 1.6 { "h1" } else if k > 1.25 { "h2" } else if k > 1.08 && p.style.bold { "h3" } else { "p" };
            let (b, e) = if p.style.bold && tag == "p" { ("<b>", "</b>") } else { ("", "") };
            parts.push((p.rect.y0, format!("<{tag}>{b}{}{e}</{tag}>\n", esc(&p.text))));
        }
        for it in pdf.items(i)?.iter().filter(|t| t.kind == ItemKind::Image && t.rect.w() > 16. && t.rect.h() > 16.) {
            if it.rect.w() > pw * 0.9 && it.rect.h() > ph * 0.9 && !pdf.text(i)?.trim().is_empty() {
                continue;
            }
            if let Ok(img) = pdf.item_image(i, it) {
                let mut b = vec![];
                img.write_to(&mut Cursor::new(&mut b), image::ImageFormat::Png)?;
                parts.push((it.rect.y0, format!("<p><img alt=\"\" width=\"{:.0}\" src=\"data:image/png;base64,{}\"></p>\n", it.rect.w() * 96. / 72., base64(&b))));
            }
        }
        if paras.is_empty() {
            for row in cells(&pdf.chars(i)?) {
                parts.push((row[0].0.y0, format!("<p>{}</p>\n", esc(&row.into_iter().map(|c| c.1).collect::<Vec<_>>().join(" ")))));
            }
        } else {
            // Pictures slot in by height; text keeps the document's own order.
            let pics = parts.split_off(paras.len());
            for p in pics {
                let at = parts.iter().position(|x| x.0 > p.0).unwrap_or(parts.len());
                parts.insert(at, p);
            }
        }
        s.extend(parts.into_iter().map(|p| p.1));
        pdf.trim_pages(16);
    }
    Ok((s + "</body></html>\n").into_bytes())
}
fn base64(d: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    d.chunks(3)
        .flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            [0, 1, 2, 3].map(|k| if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' })
        })
        .collect()
}
