//! Web pages, email, text and tables as a PDF without any other program: the page becomes a simple
//! Word document, which is then laid out like any other.
use anyhow::Result;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::io::Write;

pub fn esc(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).fold(String::new(), |mut o, c| {
        match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '"' => o.push_str("&quot;"), c => o.push(c) }
        o
    })
}
#[derive(Clone, Default)]
struct Look {
    bold: bool,
    italic: bool,
    under: bool,
    strike: bool,
    mono: bool,
    pre: bool,
    /// half points
    size: u32,
    color: Option<String>,
    /// twentieths of a point
    indent: u32,
    center: bool,
    right: bool,
    /// Room across, in twentieths of a point
    wide: u32,
}
#[derive(Default)]
struct Out {
    body: String,
    /// The paragraph being filled
    runs: String,
    lead: Option<String>,
    space: bool,
    media: Vec<(String, Vec<u8>)>,
    depth: usize,
}
fn attr(n: &Handle, k: &str) -> Option<String> {
    match &n.data { NodeData::Element { attrs, .. } => attrs.borrow().iter().find(|a| &*a.name.local == k).map(|a| a.value.to_string()), _ => None }
}
fn tag(n: &Handle) -> String {
    match &n.data { NodeData::Element { name, .. } => name.local.to_string(), _ => String::new() }
}
fn find_all(n: &Handle, want: &[&str], stop: &[&str], out: &mut Vec<Handle>) {
    for c in n.children.borrow().iter() {
        let t = tag(c);
        if want.contains(&t.as_str()) { out.push(c.clone()); } else if !stop.contains(&t.as_str()) { find_all(c, want, stop, out); }
    }
}
fn letters(n: &Handle) -> usize {
    match &n.data { NodeData::Text { contents } => contents.borrow().trim().chars().count(), _ => n.children.borrow().iter().map(letters).sum() }
}
/// #rgb, #rrggbb or a few names
fn color(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    if let Some(h) = s.strip_prefix('#').filter(|h| h.is_ascii()) {
        let full: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
        return (full.len() == 6 && u32::from_str_radix(&full, 16).is_ok()).then_some(full);
    }
    Some(match s.as_str() { "red" => "ff0000", "blue" => "0000ff", "green" => "008000", "gray" | "grey" => "808080", "black" => "000000", "navy" => "000080", "maroon" => "800000", "purple" => "800080", "orange" => "ffa500", _ => return None }.into())
}

impl Out {
    fn text(&mut self, s: &str, l: &Look) {
        let mut t = String::new();
        if l.pre {
            t = s.to_string();
        } else {
            for c in s.chars() {
                if c.is_whitespace() && c != '\u{a0}' {
                    if !self.space { t.push(' '); }
                    self.space = true;
                } else {
                    t.push(c);
                    self.space = false;
                }
            }
            if self.runs.is_empty() && self.lead.is_none() { t = t.trim_start().to_string(); }
        }
        if t.is_empty() { return; }
        let mut p = String::new();
        if l.mono { p.push_str("<w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\"/>"); }
        if l.bold { p.push_str("<w:b/>"); }
        if l.italic { p.push_str("<w:i/>"); }
        if l.strike { p.push_str("<w:strike/>"); }
        if let Some(c) = &l.color { p.push_str(&format!("<w:color w:val=\"{c}\"/>")); }
        p.push_str(&format!("<w:sz w:val=\"{}\"/>", l.size));
        if l.under { p.push_str("<w:u w:val=\"single\"/>"); }
        for (k, line) in t.replace("\r\n", "\n").split('\n').enumerate() {
            if k > 0 { self.runs.push_str("<w:r><w:br/></w:r>"); }
            for (j, part) in line.split('\t').enumerate() {
                if j > 0 { self.runs.push_str("<w:r><w:tab/></w:r>"); }
                if !part.is_empty() { self.runs.push_str(&format!("<w:r><w:rPr>{p}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>", esc(part))); }
            }
        }
    }
    fn end(&mut self, l: &Look, before: u32, after: u32, extra: &str) {
        self.space = true;
        if self.runs.trim().is_empty() && extra.is_empty() { return; }
        let hang = if self.lead.is_some() { " w:hanging=\"300\"" } else { "" };
        let lead = self.lead.take().unwrap_or_default();
        let jc = if l.center { "<w:jc w:val=\"center\"/>" } else if l.right { "<w:jc w:val=\"right\"/>" } else { "" };
        self.body.push_str(&format!("<w:p><w:pPr>{extra}<w:spacing w:before=\"{before}\" w:after=\"{after}\"/><w:ind w:left=\"{}\"{hang}/>{jc}</w:pPr>{lead}{}</w:p>", l.indent, std::mem::take(&mut self.runs)));
    }
    fn image(&mut self, n: &Handle, l: &Look) {
        let Some(src) = attr(n, "src") else { return };
        let Some((_, b)) = src.strip_prefix("data:").and_then(|s| s.split_once(";base64,")) else { return };
        let Some(data) = base64(b) else { return };
        let Ok(img) = image::load_from_memory(&data) else { return };
        let mut png = vec![];
        let kind = if data.starts_with(&[0xff, 0xd8]) { png = data; "jpeg" } else if img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_ok() { "png" } else { return };
        let num = |k: &str| attr(n, k).and_then(|v| v.trim_end_matches("px").parse::<f64>().ok()).filter(|v| *v > 0.);
        let (iw, ih) = (img.width().max(1) as f64, img.height().max(1) as f64);
        let (w, h) = match (num("width"), num("height")) { (Some(w), Some(h)) => (w, h), (Some(w), None) => (w, w * ih / iw), (None, Some(h)) => (h * iw / ih, h), _ => (iw, ih) };
        let z = ((l.wide.saturating_sub(l.indent)) as f64 / 15. / w).min(830. / h).min(1.);
        let (cx, cy) = ((w * z * 9525.) as u64, (h * z * 9525.) as u64);
        let k = self.media.len() + 1;
        self.media.push((format!("i{k}.{kind}"), png));
        self.runs.push_str(&format!("<w:r><w:drawing><wp:inline><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{k}\" name=\"p{k}\"/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{k}\" name=\"p{k}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"m{k}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"));
        self.space = false;
    }
    fn table(&mut self, n: &Handle, l: &Look) {
        let mut rows = vec![];
        find_all(n, &["tr"], &["table"], &mut rows);
        let cells: Vec<Vec<Handle>> = rows.iter().map(|r| { let mut v = vec![]; find_all(r, &["td", "th"], &["table"], &mut v); v }).collect();
        let span = |c: &Handle| attr(c, "colspan").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).clamp(1, 60);
        let cols = cells.iter().map(|r| r.iter().map(span).sum::<usize>()).max().unwrap_or(0);
        let ruled = attr(n, "border").is_some_and(|b| b != "0") || cells.iter().flatten().any(|c| tag(c) == "th" || attr(c, "style").is_some_and(|s| s.contains("border") && !s.contains("border:0") && !s.contains("border: 0") && !s.contains("none")));
        // Email uses tables to arrange things on the page; those read fine one after another.
        if !ruled || cols == 0 || cols > 60 {
            for c in cells.iter().flatten() { self.block(c, l); self.end(l, 0, 60, ""); }
            return;
        }
        let mut want = vec![3f64; cols];
        for r in &cells {
            let mut k = 0;
            for c in r {
                let s = span(c);
                if s == 1 { want[k] = want[k].max((letters(c) as f64).min(60.)); }
                k += s;
            }
        }
        want.iter_mut().for_each(|w| *w = *w + 2.);
        let room = l.wide.saturating_sub(l.indent).max(600) as f64;
        let sum: f64 = want.iter().sum();
        let fit = room.min(sum * 130.);
        let w: Vec<u32> = want.iter().map(|x| (x / sum * fit) as u32).collect();
        let side = |s: &str| format!("<w:{s} w:val=\"single\" w:sz=\"4\" w:color=\"999999\"/>");
        self.body.push_str(&format!("<w:tbl><w:tblPr><w:tblW w:w=\"{}\" w:type=\"dxa\"/><w:tblBorders>{}</w:tblBorders><w:tblLayout w:type=\"fixed\"/><w:tblCellMar><w:left w:w=\"70\" w:type=\"dxa\"/><w:right w:w=\"70\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr><w:tblGrid>{}</w:tblGrid>",
            w.iter().sum::<u32>(), ["top", "left", "bottom", "right", "insideH", "insideV"].map(side).concat(), w.iter().map(|x| format!("<w:gridCol w:w=\"{x}\"/>")).collect::<String>()));
        for (n, r) in cells.iter().enumerate() {
            if r.is_empty() { continue; }
            let head = r.iter().all(|c| tag(c) == "th");
            self.body.push_str(&format!("<w:tr><w:trPr><w:cantSplit/>{}</w:trPr>", if head && n == 0 && cells.len() > 1 { "<w:tblHeader/>" } else { "" }));
            let mut k = 0;
            for c in r.iter().map(Some).chain(std::iter::repeat(None)) {
                if k >= cols { break; }
                let s = c.map_or(1, span).min(cols - k);
                let cw: u32 = w[k..k + s].iter().sum();
                let fill = if c.is_some_and(|c| tag(c) == "th") { "<w:shd w:val=\"clear\" w:fill=\"EEEEEE\"/>" } else { "" };
                self.body.push_str(&format!("<w:tc><w:tcPr><w:tcW w:w=\"{cw}\" w:type=\"dxa\"/><w:gridSpan w:val=\"{s}\"/>{fill}</w:tcPr>"));
                let at = self.body.len();
                if let Some(c) = c {
                    let mut x = Look { indent: 0, wide: cw.saturating_sub(140), bold: l.bold || tag(c) == "th", right: attr(c, "align").is_some_and(|a| a == "right"), ..l.clone() };
                    if cols > 8 { x.size = x.size.min(16); }
                    self.block(c, &x);
                    self.end(&x, 0, 0, "");
                }
                // Every cell has to end in a paragraph.
                if !self.body[at..].ends_with("</w:p>") { self.body.push_str("<w:p/>"); }
                self.body.push_str("</w:tc>");
                k += s;
            }
            self.body.push_str("</w:tr>");
        }
        self.body.push_str("</w:tbl><w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"60\"/></w:pPr></w:p>");
    }
    fn block(&mut self, n: &Handle, l: &Look) {
        // Deeply nested junk must not exhaust the stack.
        if self.depth > 200 { return; }
        self.depth += 1;
        for c in n.children.borrow().iter() { self.node(c, l); }
        self.depth -= 1;
    }
    fn node(&mut self, n: &Handle, l: &Look) {
        if let NodeData::Text { contents } = &n.data { return self.text(&contents.borrow(), l); }
        let t = tag(n);
        let mut x = l.clone();
        let css = attr(n, "style").unwrap_or_default().to_lowercase();
        for (k, v) in css.split(';').filter_map(|p| p.split_once(':')).map(|(k, v)| (k.trim(), v.trim())) {
            match k {
                "font-weight" => x.bold = v.starts_with("bold") || v.parse::<u32>().is_ok_and(|w| w >= 600),
                "font-style" => x.italic = v == "italic",
                "color" => x.color = color(v).or(x.color),
                "text-align" => (x.center, x.right) = (v == "center", v == "right"),
                "page-break-before" if v == "always" => { self.end(l, 0, 120, ""); self.body.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"); }
                "display" if v == "none" => return,
                _ => {}
            }
        }
        if let Some(a) = attr(n, "align") { (x.center, x.right) = (a == "center", a == "right"); }
        match t.as_str() {
            "script" | "style" | "head" | "title" | "template" | "noscript" => {}
            "br" => { self.runs.push_str("<w:r><w:br/></w:r>"); self.space = true; }
            "hr" => { self.end(l, 0, 120, ""); self.end(l, 60, 120, "<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"999999\"/></w:pBdr>"); }
            "img" => self.image(n, l),
            "input" if attr(n, "type").is_some_and(|t| t == "checkbox") => self.text(if attr(n, "checked").is_some() { "☑ " } else { "☐ " }, l),
            "table" => { self.end(l, 0, 120, ""); self.table(n, &x); }
            "b" | "strong" => { x.bold = true; self.block(n, &x) }
            "i" | "em" | "cite" => { x.italic = true; self.block(n, &x) }
            "u" | "ins" => { x.under = true; self.block(n, &x) }
            "s" | "del" | "strike" => { x.strike = true; self.block(n, &x) }
            "code" | "tt" | "kbd" | "samp" => { x.mono = true; self.block(n, &x) }
            "small" => { x.size = x.size * 5 / 6; self.block(n, &x) }
            "font" => { x.color = attr(n, "color").and_then(|c| color(&c)).or(x.color); self.block(n, &x) }
            "a" => { if attr(n, "href").is_some() { (x.under, x.color) = (true, Some("0563c1".into())); } self.block(n, &x) }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end(l, 0, 120, "");
                (x.bold, x.size) = (true, [40, 32, 27, 24, 22, 22][t.as_bytes()[1] as usize - b'1' as usize]);
                self.block(n, &x);
                self.end(&x, 200, 100, "<w:keepNext/>");
            }
            "pre" | "textarea" => {
                self.end(l, 0, 120, "");
                (x.mono, x.pre, x.size) = (true, true, x.size.min(19));
                self.block(n, &x);
                self.end(&x, 0, 120, "");
            }
            "ul" | "ol" => {
                self.end(l, 0, if l.indent > 0 { 40 } else { 120 }, "");
                x.indent += 440;
                let mut k = attr(n, "start").and_then(|s| s.parse::<i64>().ok()).unwrap_or(1);
                for c in n.children.borrow().iter() {
                    if tag(c) != "li" { self.node(c, &x); continue; }
                    let mark = if t == "ul" { "•".to_string() } else { format!("{k}.") };
                    self.lead = Some(format!("<w:r><w:rPr><w:sz w:val=\"{}\"/></w:rPr><w:t>{mark}</w:t></w:r><w:r><w:tab/></w:r>", x.size));
                    self.block(c, &x);
                    self.end(&x, 0, 40, "");
                    self.lead = None;
                    k += 1;
                }
            }
            "blockquote" | "dd" => { self.end(l, 0, 120, ""); x.indent += 440; self.block(n, &x); self.end(&x, 0, 120, ""); }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "center" | "figure" | "figcaption" | "dt" | "address" | "form" | "fieldset" | "li" => {
                let gap = if t == "p" { 140 } else { 0 };
                self.end(l, 0, gap, "");
                if t == "center" { x.center = true; }
                self.block(n, &x);
                self.end(&x, 0, gap, "");
            }
            _ => self.block(n, &x),
        }
    }
}
fn base64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, _ => return None };
        acc = (acc << 6 | v as u32) & 0xff_ffff;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((acc >> bits) as u8); }
    }
    Some(out)
}
/// `turned`: landscape, for wide tables
pub fn docx(html: &str, turned: bool) -> Result<Vec<u8>> {
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    let (w, h) = if turned { (15840, 12240) } else { (12240, 15840) };
    let m = if turned { 720 } else { 1260 };
    let look = Look { size: 22, wide: w - 2 * m, ..Default::default() };
    let mut o = Out { space: true, ..Default::default() };
    o.block(&dom.document, &look);
    o.end(&look, 0, 120, "");
    let ns = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"";
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut put = |n: &str, d: &[u8]| -> Result<()> { z.start_file(n, opt)?; Ok(z.write_all(d)?) };
    put("[Content_Types].xml", format!("{xml}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/></Types>").as_bytes())?;
    put("_rels/.rels", format!("{xml}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"{rel}/officeDocument\" Target=\"word/document.xml\"/></Relationships>").as_bytes())?;
    put("word/_rels/document.xml.rels", format!("{xml}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"s1\" Type=\"{rel}/styles\" Target=\"styles.xml\"/>{}</Relationships>", o.media.iter().enumerate().map(|(k, m)| format!("<Relationship Id=\"m{}\" Type=\"{rel}/image\" Target=\"media/{}\"/>", k + 1, m.0)).collect::<String>()).as_bytes())?;
    put("word/styles.xml", format!("{xml}<w:styles {ns}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\" w:cs=\"Arial\"/><w:sz w:val=\"22\"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style></w:styles>").as_bytes())?;
    put("word/document.xml", format!("{xml}<w:document {ns}><w:body>{}<w:sectPr><w:pgSz w:w=\"{w}\" w:h=\"{h}\"/><w:pgMar w:top=\"1080\" w:right=\"{m}\" w:bottom=\"1080\" w:left=\"{m}\" w:header=\"500\" w:footer=\"500\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>", o.body).as_bytes())?;
    for (n, d) in &o.media { put(&format!("word/media/{n}"), d)?; }
    Ok(z.finish()?.into_inner())
}
/// Rows as a page with one table
pub fn sheet(title: Option<&str>, rows: &[Vec<String>]) -> String {
    let head = title.map(|t| format!("<h3>{}</h3>", esc(t))).unwrap_or_default();
    let body: String = rows.iter().map(|r| format!("<tr>{}</tr>", r.iter().map(|c| format!("<td{}>{}</td>", if c.trim_start_matches(['-', '$', '(']).starts_with(|c: char| c.is_ascii_digit()) && c.chars().all(|c| c.is_ascii_digit() || "-$(),.% ".contains(c)) { " align=\"right\"" } else { "" }, esc(c))).collect::<String>())).collect();
    format!("{head}<table border=\"1\">{body}</table>")
}
pub fn csv(t: &str, sep: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut q) = (vec![], vec![], String::new(), false);
    let mut it = t.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if q && it.peek() == Some(&'"') => { cell.push('"'); it.next(); }
            '"' if q || cell.is_empty() => q = !q,
            c if c == sep && !q => row.push(std::mem::take(&mut cell)),
            '\r' if !q => {}
            '\n' if !q => { row.push(std::mem::take(&mut cell)); rows.push(std::mem::take(&mut row)); }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() { row.push(cell); rows.push(row); }
    rows
}
/// Words, bold, italic and underline from an RTF file
pub fn rtf(d: &[u8]) -> String {
    #[derive(Clone, Copy, Default, PartialEq)]
    struct S { b: bool, i: bool, u: bool, skip: bool, uc: usize }
    let (mut st, mut stack, mut out) = (S { uc: 1, ..Default::default() }, vec![], String::from("<p>"));
    let mut drop = 0;
    let mut k = 0;
    let say = |out: &mut String, s: S, t: &str| if !s.skip {
        let (mut a, mut z) = (String::new(), String::new());
        for (on, n) in [(s.b, "b"), (s.i, "i"), (s.u, "u")] { if on { a.push_str(&format!("<{n}>")); z.insert_str(0, &format!("</{n}>")); } }
        out.push_str(&format!("{a}{}{z}", esc(t)));
    };
    let win = |b: u8| if (0x80..0xa0).contains(&b) { crate::structure::WIN_EXTRA.iter().find(|x| x.1 == b).map_or(' ', |x| x.0) } else { b as char };
    while k < d.len() {
        match d[k] {
            b'{' => { stack.push(st); k += 1; }
            b'}' => { st = stack.pop().unwrap_or_default(); drop = 0; k += 1; }
            b'\r' | b'\n' => k += 1,
            b'\\' if d.get(k + 1).is_some_and(|c| c.is_ascii_alphabetic()) => {
                let a = k + 1;
                k = a;
                while d.get(k).is_some_and(|c| c.is_ascii_alphabetic()) { k += 1; }
                let w = std::str::from_utf8(&d[a..k]).unwrap_or("");
                let b = k;
                if d.get(k) == Some(&b'-') { k += 1; }
                while d.get(k).is_some_and(|c| c.is_ascii_digit()) { k += 1; }
                let n = std::str::from_utf8(&d[b..k]).ok().and_then(|s| s.parse::<i64>().ok());
                if d.get(k) == Some(&b' ') { k += 1; }
                match w {
                    "par" | "row" | "sect" if !st.skip => out.push_str("</p><p>"),
                    "line" if !st.skip => out.push_str("<br>"),
                    "page" if !st.skip => out.push_str("</p><p style=\"page-break-before:always\">"),
                    "tab" | "cell" => say(&mut out, st, " \u{a0}\u{a0}\u{a0} "),
                    "b" => st.b = n != Some(0),
                    "i" => st.i = n != Some(0),
                    "ul" => st.u = n != Some(0),
                    "ulnone" => st.u = false,
                    "plain" => (st.b, st.i, st.u) = (false, false, false),
                    "uc" => st.uc = n.unwrap_or(1).clamp(0, 9) as usize,
                    "u" => { if let Some(c) = n.and_then(|n| char::from_u32(if n < 0 { n + 65536 } else { n } as u32)) { say(&mut out, st, &c.to_string()); } drop = st.uc; }
                    "bullet" => say(&mut out, st, "•"),
                    "emdash" => say(&mut out, st, "—"),
                    "endash" => say(&mut out, st, "–"),
                    "lquote" => say(&mut out, st, "‘"),
                    "rquote" => say(&mut out, st, "’"),
                    "ldblquote" => say(&mut out, st, "“"),
                    "rdblquote" => say(&mut out, st, "”"),
                    "bin" => k = (k + n.unwrap_or(0).max(0) as usize).min(d.len()),
                    "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf" | "themedata" | "datastore" | "latentstyles" | "fldinst" | "nonshppict" | "object" => st.skip = true,
                    _ => {}
                }
            }
            b'\\' => {
                let c = d.get(k + 1).copied().unwrap_or(b' ');
                k += 2;
                match c {
                    b'*' => st.skip = true,
                    b'\'' => {
                        let h = d.get(k..k + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                        k += 2;
                        if drop > 0 { drop -= 1; } else if let Some(b) = h { say(&mut out, st, &win(b).to_string()); }
                    }
                    b'~' => say(&mut out, st, "\u{a0}"),
                    b'_' => say(&mut out, st, "-"),
                    b'\\' | b'{' | b'}' => say(&mut out, st, &(c as char).to_string()),
                    _ => {}
                }
            }
            _ => {
                let a = k;
                while k < d.len() && !b"\\{}\r\n".contains(&d[k]) { k += 1; }
                let t: String = d[a..k].iter().map(|b| win(*b)).collect();
                let n = drop.min(t.chars().count());
                drop -= n;
                say(&mut out, st, &t.chars().skip(n).collect::<String>());
            }
        }
    }
    out + "</p>"
}
