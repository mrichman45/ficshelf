//! Writing systems that need more than one letter after another: Chinese, Japanese, Korean, Arabic, Hebrew, Indic and so on.
//! Each line gets a small font of its own, in which every joined-up group of letters is one ready-made glyph.
//! That way any installed font works, whatever its format, and no PDF reader has to know about shaping.
use crate::engine::{Family, Style};
use anyhow::{anyhow, bail, Result};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Beyond what the built-in fonts and plain left-to-right writing can do
pub fn complex(c: char) -> bool {
    let n = c as u32;
    (0x300..0x370).contains(&n) || (0x590..0x1e00).contains(&n) || (0x2e80..0xfb00).contains(&n) && !(0xe000..0xf900).contains(&n) || n >= 0xfb1d
}
/// Chinese and Japanese: no spaces between words, letters stand alone
pub fn cjk(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x9fff | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x20000..=0x3ffff)
}
/// Letters that join, stack or run right to left
pub fn shaped(c: char) -> bool {
    complex(c) && !cjk(c) && !matches!(c as u32, 0x1100..=0x11ff | 0xa960..=0xa97f | 0xac00..=0xd7ff)
}
pub fn rtl(t: &str) -> bool {
    use unicode_bidi::BidiClass::*;
    t.chars().find_map(|c| match unicode_bidi::bidi_class(c) { R | AL => Some(true), L => Some(false), _ => None }).unwrap_or(false)
}
/// May a line break between these two letters, without a space there?
pub fn breaks(a: char, b: char) -> bool {
    (cjk(a) || cjk(b)) && a != ' ' && b != ' ' && !"、。，．・：；？！）」』】〕〉》”’ーぁぃぅぇぉっゃゅょァィゥェォッャュョ,.!?:;)]}%".contains(b) && !"（「『【〔〈《“‘([{$".contains(a)
}

struct Face {
    name: String,
    path: PathBuf,
    index: u32,
    bold: bool,
}
static FACES: OnceLock<Vec<Face>> = OnceLock::new();
type Src = (&'static [u8], u32, String);

fn faces() -> &'static [Face] {
    FACES.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db.faces().filter(|f| f.style == fontdb::Style::Normal && f.stretch == fontdb::Stretch::Normal && (350..=750).contains(&f.weight.0)).filter_map(|f| {
            let (fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _)) = &f.source else { return None };
            Some(Face { name: f.families.first()?.0.to_lowercase(), path: p.clone(), index: f.index, bold: f.weight.0 >= 600 })
        }).filter(|f| !f.name.starts_with('.')).collect()
    })
}
fn file(p: &PathBuf) -> Option<&'static [u8]> {
    static C: Mutex<Option<HashMap<PathBuf, &'static [u8]>>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    let c = c.get_or_insert_with(HashMap::new);
    if let Some(d) = c.get(p) {
        return Some(d);
    }
    let d: &'static [u8] = crate::fonts::open(p.as_ref()).ok()?;
    c.insert(p.clone(), d);
    Some(d)
}
/// 'j'apanese, 'k'orean or 'c'hinese, going by the letters only one of them uses
fn tongue(t: &str) -> char {
    if t.chars().any(|c| matches!(c as u32, 0x3040..=0x30ff | 0x31f0..=0x31ff)) { 'j' } else if t.chars().any(|c| matches!(c as u32, 0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7ff)) { 'k' } else { 'c' }
}
/// The best installed font that has this letter
fn fallback(c: char, lang: char, serif: bool, bold: bool) -> Option<Src> {
    type Key = (char, char, bool, bool);
    static C: Mutex<Option<HashMap<Key, Option<usize>>>> = Mutex::new(None);
    let all = faces();
    let east = cjk(c) || !shaped(c);
    let key = (c, if east { lang } else { ' ' }, serif, bold);
    let known = C.lock().unwrap().get_or_insert_with(HashMap::new).get(&key).copied();
    let n = known.unwrap_or_else(|| {
        let first: &[&str] = match (east, lang, serif) {
            (true, 'j', false) => &["noto sans cjk jp", "noto sans jp", "yu gothic", "meiryo", "ms gothic", "source han sans"],
            (true, 'j', true) => &["noto serif cjk jp", "noto serif jp", "yu mincho", "ms mincho", "source han serif"],
            (true, 'k', false) => &["noto sans cjk kr", "noto sans kr", "malgun gothic", "gulim", "nanum", "source han sans"],
            (true, 'k', true) => &["noto serif cjk kr", "noto serif kr", "batang", "source han serif"],
            (true, _, false) => &["noto sans cjk sc", "noto sans sc", "microsoft yahei", "source han sans", "wenquanyi", "simsun", "droid sans fallback"],
            (true, _, true) => &["noto serif cjk sc", "noto serif sc", "simsun", "source han serif"],
            (_, _, true) => &["noto naskh arabic", "noto serif", "times new roman", "dejavu serif"],
            _ => &["noto sans arabic", "noto sans hebrew", "segoe ui", "nirmala ui", "leelawadee ui", "noto sans", "arial", "tahoma", "dejavu sans"],
        };
        let mut order: Vec<usize> = (0..all.len()).collect();
        // Decorative and phone-menu cuts come last.
        order.sort_by_key(|k| { let f = &all[*k]; (first.iter().position(|p| f.name.starts_with(p)).unwrap_or(99), f.bold != bold, f.name.contains("mono") || f.name.contains(" ui") && f.name.starts_with("noto"), f.name.len(), *k) });
        let n = order.into_iter().find(|k| {
            let f = &all[*k];
            file(&f.path).and_then(|d| ttf_parser::Face::parse(d, f.index).ok()).is_some_and(|t| {
                t.glyph_index(c).is_some_and(|g| c.is_whitespace() || t.glyph_bounding_box(g).is_some()) && t.permissions() != Some(ttf_parser::Permissions::Restricted) && t.is_outline_embedding_allowed()
            })
        });
        C.lock().unwrap().as_mut().unwrap().insert(key, n);
        n
    })?;
    Some((file(&all[n].path)?, all[n].index, all[n].name.clone()))
}
/// Font files for on-screen typing: one each for Chinese/Japanese, Korean, Arabic, Hebrew, Hindi and Thai, if installed
pub fn for_screen() -> Vec<(&'static [u8], u32)> {
    let mut v: Vec<(&'static [u8], u32)> = vec![];
    for (c, l) in [('漢', 'j'), ('한', 'k'), ('ع', ' '), ('א', ' '), ('क', ' '), ('ไ', ' ')] {
        if let Some((d, i, _)) = fallback(c, l, false, false) {
            if !v.iter().any(|x| x.0.as_ptr() == d.as_ptr()) {
                v.push((d, i));
            }
        }
    }
    v
}

/// A piece of a line: what it says, its outline (in 1/2048 of the size) and how far the pen moves
#[derive(Clone, PartialEq)]
struct Piece {
    text: String,
    glyphs: Vec<(usize, u16, i32, i32)>,
    wide: f64,
}
/// A line of text turned into pieces, left to right as seen
pub struct Line {
    fonts: Vec<Src>,
    pieces: Vec<Piece>,
    bold: bool,
    italic: bool,
}
const EM: f64 = 2048.;

fn weight(bold: bool) -> f32 {
    if bold { 700. } else { 400. }
}
pub fn shape(text: &str, st: &Style) -> Result<Line> {
    let text: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    let lang = tongue(&text);
    let base: Src = match st.family {
        Family::System(_) => (crate::fonts::data(st)?, 0, crate::fonts::name(st.family).to_string()),
        _ => (crate::engine::built_in(st), 0, "Liberation".into()),
    };
    let mut fonts = vec![base];
    let has = |f: &Src, c: char| ttf_parser::Face::parse(f.0, f.1).is_ok_and(|t| t.glyph_index(c).is_some_and(|g| c.is_whitespace() || t.tables().cff.is_some() || t.tables().cff2.is_some() || t.glyph_bounding_box(g).is_some() || unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::BN));
    // Which font draws each letter. Marks and spaces stay with the letter before them.
    let mut which: Vec<(usize, usize)> = vec![];
    for (at, c) in text.char_indices() {
        use unicode_bidi::BidiClass::*;
        let k = unicode_bidi::bidi_class(c);
        let prev = which.last().map(|w| w.1);
        let stays = matches!(k, NSM | BN | WS);
        let n = match prev {
            Some(p) if stays && (k == BN || has(&fonts[p], c)) => p,
            _ if (!complex(c) || matches!(st.family, Family::System(_))) && has(&fonts[0], c) => 0,
            Some(p) if p > 0 && has(&fonts[p], c) && !cjk(c) => p,
            _ => {
                let f = fallback(c, lang, st.family == Family::Serif, st.bold).ok_or_else(|| anyhow!("No installed font can draw “{c}”. {}", if cfg!(windows) { "Add its language in Windows Settings." } else { "Install one, for example the noto-fonts or noto-fonts-cjk package." }))?;
                fonts.iter().position(|x| x.0.as_ptr() == f.0.as_ptr() && x.1 == f.1).unwrap_or_else(|| { fonts.push(f); fonts.len() - 1 })
            }
        };
        which.push((at, n));
    }
    let font_at = |at: usize| which[which.partition_point(|w| w.0 <= at) - 1].1;
    let bidi = unicode_bidi::BidiInfo::new(&text, None);
    let mut pieces = vec![];
    for p in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(p, p.range.clone());
        for r in runs {
            let back = levels[r.start].is_rtl();
            // Split where the font changes
            let mut parts: Vec<std::ops::Range<usize>> = vec![];
            for (at, c) in text[r.clone()].char_indices().map(|(a, c)| (a + r.start, c)) {
                match parts.last_mut() {
                    Some(q) if font_at(q.start) == font_at(at) => q.end = at + c.len_utf8(),
                    _ => parts.push(at..at + c.len_utf8()),
                }
            }
            if back {
                parts.reverse();
            }
            for q in parts {
                let n = font_at(q.start);
                let mut f = rustybuzz::Face::from_slice(fonts[n].0, fonts[n].1).ok_or_else(|| anyhow!("A font could not be read."))?;
                f.set_variations(&[rustybuzz::Variation { tag: ttf_parser::Tag::from_bytes(b"wght"), value: weight(st.bold) }]);
                let z = EM / f.units_per_em() as f64;
                let mut b = rustybuzz::UnicodeBuffer::new();
                b.push_str(&text[q.clone()]);
                b.set_direction(if back { rustybuzz::Direction::RightToLeft } else { rustybuzz::Direction::LeftToRight });
                if cjk(text[q.clone()].chars().next().unwrap()) {
                    b.set_language(match lang { 'j' => "ja", 'k' => "ko", _ => "zh-cn" }.parse().unwrap());
                }
                b.guess_segment_properties();
                let out = rustybuzz::shape(&f, &[], b);
                let (info, pos) = (out.glyph_infos(), out.glyph_positions());
                let mut starts: Vec<usize> = info.iter().map(|i| i.cluster as usize).collect();
                starts.sort_unstable();
                starts.dedup();
                starts.push(q.len());
                let mut k = 0;
                while k < info.len() {
                    let c = info[k].cluster as usize;
                    let end = starts[starts.partition_point(|s| *s <= c)];
                    let mut said = text[q.start + c..q.start + end].to_string();
                    if back {
                        // Brackets are turned round here, and readers turn them back.
                        said = said.chars().map(|c| { const B: &str = "()[]{}<>«»"; B.chars().position(|b| b == c).map(|k| B.chars().nth(k ^ 1).unwrap()).unwrap_or(c) }).collect();
                    }
                    let (mut pen, mut glyphs) = (0., vec![]);
                    while k < info.len() && info[k].cluster as usize == c {
                        if info[k].glyph_id == 0 && !said.trim().is_empty() {
                            bail!("The font {} can’t draw “{said}”.", fonts[n].2);
                        }
                        glyphs.push((n, info[k].glyph_id as u16, (pen + pos[k].x_offset as f64 * z).round() as i32, (pos[k].y_offset as f64 * z).round() as i32));
                        pen += pos[k].x_advance as f64 * z;
                        k += 1;
                    }
                    pieces.push(Piece { text: said, glyphs, wide: pen });
                }
            }
        }
    }
    Ok(Line { fonts, pieces, bold: st.bold, italic: st.italic })
}
/// Collects curves as TrueType wants them: points on and off the line.
struct Pen {
    z: f64,
    dx: f64,
    dy: f64,
    lean: f64,
    at: (f64, f64),
    out: Vec<Vec<(i16, i16, bool)>>,
}
impl Pen {
    fn put(&mut self, x: f64, y: f64, on: bool) {
        let (x, y) = (x * self.z, y * self.z);
        let r = |v: f64| v.round().clamp(-16000., 16000.) as i16;
        let p = (r(x + y * self.lean + self.dx), r(y + self.dy), on);
        if let Some(c) = self.out.last_mut() {
            c.push(p);
        }
    }
}
impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out.push(vec![]);
        self.line_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = (x as f64, y as f64);
        self.put(x as f64, y as f64, true);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.put(a as f64, b as f64, false);
        self.line_to(x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        // Four short quadratic pieces stay well within a unit of the cubic.
        const N: usize = 4;
        let p = [self.at, (a as f64, b as f64), (c as f64, d as f64), (x as f64, y as f64)];
        let mix = |t: f64, w: &dyn Fn(f64) -> [f64; 4]| { let w = w(t); ((0..4).map(|k| w[k] * p[k].0).sum::<f64>(), (0..4).map(|k| w[k] * p[k].1).sum::<f64>()) };
        let spot = |t: f64| mix(t, &|t| { let u = 1. - t; [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t] });
        let slope = |t: f64| mix(t, &|t| { let u = 1. - t; [-3. * u * u, 3. * u * u - 6. * u * t, 6. * u * t - 3. * t * t, 3. * t * t] });
        let h = 1. / N as f64;
        for k in 0..N {
            let (t0, t1) = (k as f64 * h, (k + 1) as f64 * h);
            let (s, e, m, n) = (spot(t0), spot(t1), slope(t0), slope(t1));
            // Control point halfway between the two ends' tangents
            self.put((s.0 + e.0) / 2. + (m.0 - n.0) * h / 4., (s.1 + e.1) / 2. + (m.1 - n.1) * h / 4., false);
            self.put(e.0, e.1, true);
        }
        self.at = p[3];
    }
    fn close(&mut self) {}
}
/// A finished font and the codes that write the line with it
pub struct Baked {
    pub ttf: Vec<u8>,
    pub codes: Vec<u32>,
    /// ToUnicode table
    pub says: String,
    pub name: String,
    widths: Vec<f64>,
}
impl Line {
    /// Width at size 1
    pub fn width(&self) -> f64 {
        self.pieces.iter().map(|p| p.wide).sum::<f64>() / EM
    }
    pub fn bake(&self) -> Result<Baked> {
        let mut kinds: Vec<&Piece> = vec![];
        let mut codes = vec![];
        let mut seen: HashMap<(&str, &[(usize, u16, i32, i32)], i64), usize> = HashMap::new();
        for p in &self.pieces {
            let n = *seen.entry((&p.text, &p.glyphs, p.wide.round() as i64)).or_insert_with(|| { kinds.push(p); kinds.len() });
            codes.push(n as u32);
        }
        let faces: Vec<ttf_parser::Face> = self.fonts.iter().map(|f| {
            let mut t = ttf_parser::Face::parse(f.0, f.1)?;
            t.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight(self.bold));
            Ok(t)
        }).collect::<std::result::Result<_, ttf_parser::FaceParsingError>>()?;
        let w16 = |v: &mut Vec<u8>, n: i64| v.extend((n as u16).to_be_bytes());
        let (mut glyf, mut loca, mut hmtx) = (vec![], vec![0u32, 0], vec![]);
        let (mut most, mut rings, mut all) = (0, 0, [0i16, 0, 0, 0]);
        w16(&mut hmtx, 1024);
        w16(&mut hmtx, 0);
        for p in &kinds {
            let mut shape: Vec<Vec<(i16, i16, bool)>> = vec![];
            for (f, g, dx, dy) in &p.glyphs {
                let face = &faces[*f];
                let mut pen = Pen { z: EM / face.units_per_em() as f64, dx: *dx as f64, dy: *dy as f64, lean: if self.italic && *f > 0 { 0.2 } else { 0. }, at: (0., 0.), out: vec![] };
                face.outline_glyph(ttf_parser::GlyphId(*g), &mut pen);
                shape.extend(pen.out.into_iter().filter(|c| c.len() > 2));
            }
            let pts: Vec<&(i16, i16, bool)> = shape.iter().flatten().collect();
            let b = [pts.iter().map(|p| p.0).min(), pts.iter().map(|p| p.1).min(), pts.iter().map(|p| p.0).max(), pts.iter().map(|p| p.1).max()].map(|x| x.unwrap_or(0));
            if !pts.is_empty() {
                w16(&mut glyf, shape.len() as i64);
                b.iter().for_each(|x| w16(&mut glyf, *x as i64));
                let mut n = 0;
                for c in &shape {
                    n += c.len() as i64;
                    w16(&mut glyf, n - 1);
                }
                w16(&mut glyf, 0);
                glyf.extend(pts.iter().map(|p| p.2 as u8));
                for axis in [0, 1] {
                    let mut last = 0i64;
                    for p in &pts {
                        let v = if axis == 0 { p.0 } else { p.1 } as i64;
                        w16(&mut glyf, v - last);
                        last = v;
                    }
                }
                glyf.resize(glyf.len().next_multiple_of(4), 0);
                (most, rings) = (most.max(pts.len()), rings.max(shape.len()));
                all = [all[0].min(b[0]), all[1].min(b[1]), all[2].max(b[2]), all[3].max(b[3])];
            }
            loca.push(glyf.len() as u32);
            w16(&mut hmtx, p.wide.round().clamp(0., 60000.) as i64);
            w16(&mut hmtx, b[0] as i64);
        }
        let n = kinds.len() as i64 + 1;
        if n > 6000 {
            bail!("That line is too long.");
        }
        let clean: String = self.fonts.last().unwrap().2.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let tag: String = (0..6).map(|_| (b'A' + rand::random::<u8>() % 26) as char).collect();
        let name = format!("{tag}+{}", if clean.is_empty() { "Text" } else { &clean }) + match (self.bold, self.italic) { (true, true) => "-BoldItalic", (true, _) => "-Bold", (_, true) => "-Italic", _ => "" };
        let nums = |v: &[i64]| { let mut o = vec![]; v.iter().for_each(|x| w16(&mut o, *x)); o };
        let a = all.map(|x| x as i64);
        let mut head = nums(&[1, 0, 1, 0, 0, 0, 0x5F0F, 0x3CF5, 3, EM as i64, 0, 0, 0, 0, 0, 0, 0, 0]);
        head.extend(nums(&[a[0], a[1], a[2], a[3], 0, 8, 2, 1, 0]));
        // A plain letter table, which some readers want to see: code n sits at U+E000 + n.
        let cmap = nums(&[0, 1, 3, 1, 0, 12, 4, 32, 0, 4, 4, 1, 0, 0xE000 + n - 1, 0xFFFF, 0, 0xE000, 0xFFFF, -0xE000, 1, 0, 0]);
        let ps: Vec<u8> = name.encode_utf16().flat_map(|c| c.to_be_bytes()).collect();
        let mut names = nums(&[0, 3, 42]);
        for id in [1, 4, 6] {
            names.extend(nums(&[3, 1, 0x409, id, ps.len() as i64, 0]));
        }
        names.extend(&ps);
        let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"cmap", { let mut c = cmap; let l = (c.len() - 12) as u16; c[14..16].copy_from_slice(&l.to_be_bytes()); c }),
            (b"glyf", if glyf.is_empty() { vec![0; 4] } else { glyf }),
            (b"head", head),
            (b"hhea", nums(&[1, 0, 1800, -500, 0, 4096, 0, 0, a[2], 1, 0, 0, 0, 0, 0, 0, 0, n])),
            (b"hmtx", hmtx),
            (b"loca", loca.iter().flat_map(|x| x.to_be_bytes()).collect()),
            (b"maxp", nums(&[1, 0, n, most as i64, rings as i64, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0])),
            (b"name", names),
            (b"post", nums(&[3, 0, 0, 0, -150, 100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])),
        ];
        let mut ttf = vec![0, 1, 0, 0];
        ttf.extend(nums(&[9, 128, 3, 16]));
        let (mut at, mut body) = (12 + 16 * tables.len(), vec![]);
        for (t, d) in &tables {
            let mut d = d.clone();
            let len = d.len();
            d.resize(len.next_multiple_of(4), 0);
            let sum = d.chunks(4).fold(0u32, |s, c| s.wrapping_add(u32::from_be_bytes(c.try_into().unwrap())));
            ttf.extend(*t);
            [sum, at as u32, len as u32].iter().for_each(|x| ttf.extend(x.to_be_bytes()));
            at += d.len();
            body.extend(d);
        }
        ttf.extend(body);
        let mut says = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
        for (k, ch) in kinds.chunks(100).enumerate() {
            says += &format!("{} beginbfchar\n", ch.len());
            for (j, p) in ch.iter().enumerate() {
                let t: String = p.text.encode_utf16().map(|u| format!("{u:04X}")).collect();
                says += &format!("<{:04X}> <{t}>\n", k * 100 + j + 1);
            }
            says += "endbfchar\n";
        }
        says += "endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        Ok(Baked { ttf, codes, says, name, widths: kinds.iter().map(|p| p.wide.max(0.) / EM * 1000.).collect() })
    }
}
impl Baked {
    /// The font as objects in a PDF, for drawings written by hand
    pub fn embed(&self, doc: &mut Document) -> Result<ObjectId> {
        let mut s = Stream::new(dictionary! { "Length1" => self.ttf.len() as i64 }, self.ttf.clone());
        s.compress()?;
        let file = doc.add_object(s);
        let name = Object::Name(self.name.clone().into_bytes());
        let d = doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontName" => name.clone(), "Flags" => 4, "FontBBox" => vec![(-1000).into(), (-1000).into(), 3000.into(), 2000.into()], "ItalicAngle" => 0, "Ascent" => 880, "Descent" => -244, "CapHeight" => 700, "StemV" => 80, "FontFile2" => file });
        let w = vec![Object::Integer(1), self.widths.iter().map(|w| Object::Real(*w as f32)).collect::<Vec<_>>().into()];
        let cid = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => name.clone(), "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 }, "FontDescriptor" => d, "DW" => 1000, "W" => w, "CIDToGIDMap" => "Identity" });
        let mut u = Stream::new(dictionary! {}, self.says.clone().into_bytes());
        u.compress()?;
        let u = doc.add_object(u);
        Ok(doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => name, "Encoding" => "Identity-H", "DescendantFonts" => vec![cid.into()], "ToUnicode" => u }))
    }
    pub fn hex(&self) -> String {
        self.codes.iter().map(|c| format!("{c:04X}")).collect()
    }
}

// ---------------------------------------------------------------- color emoji

fn emoji_start(c: char, next: Option<char>) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF) || next == Some('\u{FE0F}') || matches!(c as u32, 0x2705 | 0x274C | 0x2728 | 0x2B50 | 0x2753 | 0x2757 | 0x231A | 0x231B | 0x23F0 | 0x26A1 | 0x2B55)
}
/// Split text into words (false) and emoji (true).
pub fn pieces(t: &str) -> Vec<(bool, String)> {
    let c: Vec<char> = t.chars().collect();
    let mut v: Vec<(bool, String)> = vec![];
    for k in 0..c.len() {
        let after = v.last().is_some_and(|l| l.0) && (matches!(c[k], '\u{FE0F}' | '\u{200D}' | '\u{20E3}') || k > 0 && c[k - 1] == '\u{200D}');
        let e = after || emoji_start(c[k], c.get(k + 1).copied());
        match v.last_mut() {
            Some(l) if l.0 == e => l.1.push(c[k]),
            _ => v.push((e, c[k].to_string())),
        }
    }
    v
}
struct Easel<'a> {
    face: &'a ttf_parser::Face<'a>,
    map: tiny_skia::Pixmap,
    at: Vec<tiny_skia::Transform>,
    shape: Option<tiny_skia::Path>,
    clips: Vec<tiny_skia::Mask>,
}
struct Trace(tiny_skia::PathBuilder);
impl ttf_parser::OutlineBuilder for Trace {
    fn move_to(&mut self, x: f32, y: f32) { self.0.move_to(x, y) }
    fn line_to(&mut self, x: f32, y: f32) { self.0.line_to(x, y) }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.0.quad_to(a, b, x, y) }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.0.cubic_to(a, b, c, d, x, y) }
    fn close(&mut self) { self.0.close() }
}
impl Easel<'_> {
    fn clip(&mut self, p: Option<tiny_skia::Path>) {
        let t = *self.at.last().unwrap();
        let m = match (self.clips.last().cloned(), p) {
            (Some(mut m), Some(p)) => { m.intersect_path(&p, tiny_skia::FillRule::Winding, true, t); m }
            (None, Some(p)) => { let mut m = tiny_skia::Mask::new(self.map.width(), self.map.height()).unwrap(); m.fill_path(&p, tiny_skia::FillRule::Winding, true, t); m }
            (m, None) => m.unwrap_or_else(|| tiny_skia::Mask::new(self.map.width(), self.map.height()).unwrap()),
        };
        self.clips.push(m);
    }
}
impl<'a> ttf_parser::colr::Painter<'a> for Easel<'_> {
    fn outline_glyph(&mut self, g: ttf_parser::GlyphId) {
        let mut t = Trace(tiny_skia::PathBuilder::new());
        self.face.outline_glyph(g, &mut t);
        self.shape = t.0.finish();
    }
    fn paint(&mut self, p: ttf_parser::colr::Paint<'a>) {
        use tiny_skia::*;
        use ttf_parser::colr::Paint as P;
        let Some(shape) = &self.shape else { return };
        let tone = |c: ttf_parser::RgbaColor| Color::from_rgba8(c.red, c.green, c.blue, c.alpha);
        let stops = |v: Vec<(f32, ttf_parser::RgbaColor)>| v.into_iter().map(|s| GradientStop::new(s.0, tone(s.1))).collect::<Vec<_>>();
        let shader = match p {
            P::Solid(c) => Some(Shader::SolidColor(tone(c))),
            P::LinearGradient(g) => LinearGradient::new(Point::from_xy(g.x0, g.y0), Point::from_xy(g.x1, g.y1), stops(g.stops(0, self.face.variation_coordinates()).map(|s| (s.stop_offset, s.color)).collect()), SpreadMode::Pad, Transform::identity()),
            P::RadialGradient(g) => RadialGradient::new(Point::from_xy(g.x0, g.y0), Point::from_xy(g.x1, g.y1), g.r1.max(0.01), stops(g.stops(0, &[]).map(|s| (s.stop_offset, s.color)).collect()), SpreadMode::Pad, Transform::identity()),
            P::SweepGradient(g) => g.stops(0, &[]).next().map(|s| Shader::SolidColor(tone(s.color))),
        };
        if let Some(shader) = shader {
            let paint = Paint { shader, anti_alias: true, ..Default::default() };
            self.map.fill_path(shape, &paint, FillRule::Winding, *self.at.last().unwrap(), self.clips.last());
        }
    }
    fn push_clip(&mut self) {
        let p = self.shape.clone();
        self.clip(p);
    }
    fn push_clip_box(&mut self, b: ttf_parser::colr::ClipBox) {
        let p = tiny_skia::Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).map(tiny_skia::PathBuilder::from_rect);
        self.shape = p.clone();
        self.clip(p);
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn push_layer(&mut self, _: ttf_parser::colr::CompositeMode) {}
    fn pop_layer(&mut self) {}
    fn push_transform(&mut self, t: ttf_parser::Transform) {
        let now = *self.at.last().unwrap();
        self.at.push(now.pre_concat(tiny_skia::Transform::from_row(t.a, t.b, t.c, t.d, t.e, t.f)));
    }
    fn pop_transform(&mut self) {
        self.at.pop();
    }
}
/// Pictures for a run of emoji: image, width and drop below the line, in parts of the font size
pub fn emoji(t: &str) -> Result<Vec<(image::RgbaImage, f64, f64)>> {
    let none = || anyhow!("No color emoji font is installed. {}", if cfg!(windows) { "" } else { "On CachyOS or Arch: sudo pacman -S noto-fonts-emoji" });
    let f = faces().iter().filter(|f| f.name.contains("emoji")).min_by_key(|f| !(f.name.contains("color") || f.name.starts_with("segoe"))).ok_or_else(none)?;
    let data = file(&f.path).ok_or_else(none)?;
    let face = ttf_parser::Face::parse(data, f.index)?;
    let mut b = rustybuzz::UnicodeBuffer::new();
    b.push_str(t);
    b.guess_segment_properties();
    let out = rustybuzz::shape(&rustybuzz::Face::from_slice(data, f.index).ok_or_else(none)?, &[], b);
    let em = face.units_per_em() as f32;
    let mut v = vec![];
    for (g, p) in out.glyph_infos().iter().zip(out.glyph_positions()) {
        let id = ttf_parser::GlyphId(g.glyph_id as u16);
        if p.x_advance <= 0 {
            continue;
        }
        if g.glyph_id == 0 {
            bail!("The emoji font can’t draw “{t}”.");
        }
        let wide = p.x_advance as f64 / em as f64;
        if let Some(r) = face.glyph_raster_image(id, 136).filter(|r| r.format == ttf_parser::RasterImageFormat::PNG) {
            let img = image::load_from_memory(r.data)?.to_rgba8();
            let z = wide / img.width() as f64;
            let drop = -(r.y as f64) * z;
            v.push((img, wide, drop.clamp(0., 0.4)));
            continue;
        }
        const PX: f32 = 160.;
        let z = PX / em;
        let (w, down, up) = ((wide as f32 * PX).ceil() as u32, PX * 0.25, PX * 1.);
        let mut e = Easel { face: &face, map: tiny_skia::Pixmap::new(w.max(1), (up + down) as u32).ok_or_else(none)?, at: vec![tiny_skia::Transform::from_row(z, 0., 0., -z, 0., up)], shape: None, clips: vec![] };
        face.paint_color_glyph(id, 0, ttf_parser::RgbaColor::new(0, 0, 0, 255), &mut e).ok_or_else(|| anyhow!("The emoji font can’t draw “{t}”."))?;
        let img = image::RgbaImage::from_raw(e.map.width(), e.map.height(), e.map.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect()).unwrap();
        v.push((img, wide, 0.25));
    }
    Ok(v)
}
