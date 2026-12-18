//! Everything that touches one open PDF: rendering, text, page objects, annotations, forms.
use crate::content;
use crate::ffi::*;
use crate::geom::*;
use anyhow::{anyhow, bail, Result};
use image::{RgbImage, RgbaImage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_ulong, c_void};
use std::ptr::null_mut;
use std::sync::Arc;

#[path = "para.rs"]
mod para;
#[path = "margins.rs"]
pub mod margins;
#[path = "redact.rs"]
mod redact;
pub use para::{Align, Para};

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    Sans,
    Serif,
    Mono,
    /// Installed on this computer; see `fonts`
    System(u16),
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub size: f64,
    pub color: Rgb,
}
impl Default for Style {
    fn default() -> Self {
        Style { family: Family::Sans, bold: false, italic: false, size: 12.0, color: [20, 20, 20] }
    }
}

pub struct Label {
    pub at: Pt,
    pub text: String,
    pub style: Style,
    /// counter-clockwise
    pub deg: f64,
    pub alpha: u8,
    /// Drawn instead of words
    pub art: Option<Art>,
}
#[derive(Clone)]
pub enum Art {
    Picture(Arc<RgbaImage>, Rect),
    Fill(Rect),
}

#[derive(Clone, Debug)]
pub struct Ch {
    pub c: char,
    pub r: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Text { text: String, style: Style, font: String },
    Image,
}
/// Something on the page that can be edited: a run of text or a picture.
#[derive(Clone, Debug)]
pub struct Item {
    pub rect: Rect,
    pub kind: ItemKind,
    pub objs: Vec<usize>,
    baseline: Pt,
    dir: (f64, f64),
}

#[derive(Clone, Debug)]
pub struct Annot {
    pub index: usize,
    pub subtype: i32,
    pub rect: Rect,
    pub contents: String,
    pub color: Rgb,
    pub author: String,
    pub date: String,
    /// Index of the comment this one answers
    pub reply_to: Option<usize>,
    pub resolved: bool,
}
/// Name put on new comments
pub static AUTHOR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn author() -> String {
    AUTHOR.lock().map(|a| a.clone()).unwrap_or_default()
}
pub const AN_FREETEXT: i32 = 3;
pub const AN_TEXT: i32 = 1;
pub const AN_LINK: i32 = 2;
pub const AN_HIGHLIGHT: i32 = 9;
pub const AN_UNDERLINE: i32 = 10;
pub const AN_STRIKE: i32 = 12;
pub const AN_STAMP: i32 = 13;
/// Attached file, sound, film, screen, 3D, rich media
pub const AN_MEDIA: [i32; 6] = [17, 18, 19, 21, 25, 26];
pub const AN_POPUP: i32 = 16;
pub const AN_WIDGET: i32 = 20;

#[derive(Clone)]
pub enum Shape {
    Rect,
    Ellipse,
    Line,
    Arrow,
    Ink(Vec<Vec<Pt>>),
    Marker(Vec<Pt>),
    /// Closed, straight sides
    Poly(Vec<Pt>),
    /// The same with a scalloped edge
    Cloud(Vec<Pt>),
}

pub struct Outline {
    pub title: String,
    pub page: Option<usize>,
    pub depth: usize,
}

pub enum LinkTarget {
    Page(usize),
    Url(String),
}

struct Runs {
    text: Vec<usize>,
    pics: Vec<usize>,
    at: Vec<Mat>,
    letters: Vec<Vec<String>>,
}
impl Runs {
    fn slots(&self, objs: &[usize]) -> Result<Vec<usize>> {
        let v: Vec<usize> = objs.iter().filter_map(|o| self.text.iter().position(|t| t == o)).collect();
        content::check(!v.is_empty() && v.len() == objs.len())?;
        Ok(v)
    }
    fn pic(&self, obj: usize) -> Result<usize> {
        self.pics.iter().position(|p| *p == obj).ok_or_else(|| anyhow!("That picture is no longer there."))
    }
}
struct Form {
    h: H,
    info: Box<FormFillInfo>,
}

use crate::script;
pub type Also<'a> = &'a mut dyn FnMut(&mut lopdf::Document) -> Result<()>;
pub struct Pdf {
    doc: H,
    data: Arc<Vec<u8>>,
    pages: Box<RefCell<HashMap<usize, H>>>,
    form: Option<Form>,
    /// How much longer the last paragraph edit made the paragraph
    pub grown: f64,
    fonts: RefCell<HashMap<(Family, bool, bool, bool), H>>,
    /// Lines in other writing systems, each with its own font
    lines: RefCell<HashMap<(String, Family, bool, bool), (H, Vec<u32>)>>,
    /// After pages were added, removed or moved: the page count before, and for each page now,
    /// where it was (None for a new page). Saving moves Pagewright's header and footer ranges along.
    order: RefCell<Option<(usize, Vec<Option<usize>>)>>,
}

pub const FONT_DATA: [&[u8]; 12] = [
    include_bytes!("../assets/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../assets/fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../assets/fonts/LiberationSans-Italic.ttf"),
    include_bytes!("../assets/fonts/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/LiberationSerif-Regular.ttf"),
    include_bytes!("../assets/fonts/LiberationSerif-Bold.ttf"),
    include_bytes!("../assets/fonts/LiberationSerif-Italic.ttf"),
    include_bytes!("../assets/fonts/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/LiberationMono-Regular.ttf"),
    include_bytes!("../assets/fonts/LiberationMono-Bold.ttf"),
    include_bytes!("../assets/fonts/LiberationMono-Italic.ttf"),
    include_bytes!("../assets/fonts/LiberationMono-BoldItalic.ttf"),
];
const STD_FONTS: [&str; 12] = [
    "Helvetica", "Helvetica-Bold", "Helvetica-Oblique", "Helvetica-BoldOblique", "Times-Roman", "Times-Bold", "Times-Italic",
    "Times-BoldItalic", "Courier", "Courier-Bold", "Courier-Oblique", "Courier-BoldOblique",
];
fn font_index(f: Family, b: bool, i: bool) -> usize {
    (match f {
        Family::Sans | Family::System(_) => 0,
        Family::Serif => 4,
        Family::Mono => 8,
    }) + b as usize
        + 2 * i as usize
}
/// True when every character is covered by the fonts built into every PDF reader.
pub fn built_in(st: &Style) -> &'static [u8] {
    FONT_DATA[font_index(st.family, st.bold, st.italic)]
}
pub fn is_winansi(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' '..='~' | '\u{a1}'..='\u{ff}') || "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".contains(c))
}

extern "C" fn write_cb(w: *mut FileWrite, d: *const c_void, n: c_ulong) -> c_int {
    unsafe { (*w).out.extend_from_slice(std::slice::from_raw_parts(d as *const u8, n as usize)) };
    1
}
extern "C" fn ff_invalidate(i: *mut FormFillInfo, _: H, _: f64, _: f64, _: f64, _: f64) {
    unsafe { (*i).dirty_view = true }
}
extern "C" fn ff_cursor(_: *mut FormFillInfo, _: c_int) {}
extern "C" fn ff_timer(_: *mut FormFillInfo, _: c_int, _: *const c_void) -> c_int {
    1
}
extern "C" fn ff_kill(_: *mut FormFillInfo, _: c_int) {}
extern "C" fn ff_time(_: *mut FormFillInfo) -> SystemTime {
    SystemTime::default()
}
extern "C" fn ff_change(i: *mut FormFillInfo) {
    unsafe { (*i).changed = true }
}
extern "C" fn ff_page(i: *mut FormFillInfo, _: H, n: c_int) -> H {
    unsafe { (*(*i).pages).try_borrow().ok().and_then(|m| m.get(&(n as usize)).copied()).unwrap_or(null_mut()) }
}
extern "C" fn ff_cur(_: *mut FormFillInfo, _: H) -> H {
    null_mut()
}
extern "C" fn ff_rot(_: *mut FormFillInfo, _: H) -> c_int {
    0
}
extern "C" fn ff_named(_: *mut FormFillInfo, _: *const c_char) {}

pub const ERR_PASSWORD: &str = "This PDF needs a password.";
pub const ERR_RESTRICTED: &str =
    "The author of this PDF restricted changes to it. Enter its owner password (Unlock PDF) to edit or convert it.";

impl Pdf {
    fn wrap(doc: H, data: Arc<Vec<u8>>) -> Pdf {
        Pdf { doc, data, pages: Box::default(), form: None, grown: 0., fonts: Default::default(), lines: Default::default(), order: Default::default() }
    }
    pub fn new() -> Result<Pdf> {
        init().map_err(|e| anyhow!(e))?;
        Ok(Self::wrap(unsafe { FPDF_CreateNewDocument() }, Arc::new(vec![])))
    }
    pub fn load(data: Arc<Vec<u8>>, password: Option<&str>) -> Result<Pdf> {
        let data = crate::surgery::mend(&data).map(Arc::new).unwrap_or(data);
        init().map_err(|e| anyhow!(e))?;
        let pw = CString::new(password.unwrap_or(""))?;
        let doc = unsafe { FPDF_LoadMemDocument64(data.as_ptr() as _, data.len(), pw.as_ptr()) };
        if doc.is_null() {
            let err = unsafe { FPDF_GetLastError() };
            // Damaged structure: rebuild it from the objects in the file and try once more.
            if matches!(err, 2 | 3) {
                if let Some(fixed) = lopdf::Document::load_mem(&data).ok().and_then(|mut d| { let mut v = vec![]; d.save_to(&mut v).ok()?; Some(v) }) {
                    let fixed = Arc::new(fixed);
                    let doc = unsafe { FPDF_LoadMemDocument64(fixed.as_ptr() as _, fixed.len(), pw.as_ptr()) };
                    if !doc.is_null() {
                        return Ok(Self::wrap(doc, fixed));
                    }
                }
            }
            match err {
                4 => bail!(ERR_PASSWORD),
                3 => bail!("This file is not a PDF, or it is too damaged to open. Try Repair PDF."),
                n => bail!("Could not open this PDF (error {n})."),
            }
        }
        Ok(Self::wrap(doc, data))
    }
    pub fn open(path: &std::path::Path, password: Option<&str>) -> Result<Pdf> {
        let d = std::fs::read(path).map_err(|e| anyhow!("Could not read {}: {e}", path.display()))?;
        Self::load(Arc::new(d), password)
    }
    /// Open for changing. Refuses files whose author restricted editing unless the owner password is given.
    pub fn open_rw(path: &std::path::Path, password: Option<&str>) -> Result<Pdf> {
        let p = Self::open(path, password)?;
        if p.restricted() {
            bail!(ERR_RESTRICTED);
        }
        Ok(p)
    }
    pub fn is_encrypted(&self) -> bool {
        unsafe { FPDF_GetSecurityHandlerRevision(self.doc) >= 0 }
    }
    pub fn restricted(&self) -> bool {
        const ALL: c_ulong = 0xF3C;
        self.is_encrypted() && unsafe { FPDF_GetDocPermissions(self.doc) } & ALL != ALL
    }
    /// Permission bit from the PDF: 4 print, 16 copy.
    pub fn allows(&self, bit: c_ulong) -> bool {
        !self.is_encrypted() || unsafe { FPDF_GetDocPermissions(self.doc) } & bit != 0
    }
    pub fn raw(&self) -> &Arc<Vec<u8>> {
        &self.data
    }
    /// Serialise without any password. Callers re-encrypt when needed.
    pub fn save(&self) -> Result<Vec<u8>> {
        let mut w = FileWrite { version: 1, write: write_cb, out: vec![] };
        // NO_INCREMENTAL, or REMOVE_SECURITY (which also rewrites in full)
        let flags = if self.is_encrypted() { 3 } else { 2 };
        if unsafe { FPDF_SaveAsCopy(self.doc, &mut w, flags) } == 0 {
            bail!("Could not write the PDF.");
        }
        if let Some((n, now)) = &*self.order.borrow() {
            let moved = *n != now.len() || now.iter().enumerate().any(|(i, o)| *o != Some(i));
            if moved && memchr::memmem::find(&w.out, b"PagewrightLayers").is_some() && !self.is_encrypted() {
                let mut doc = lopdf::Document::load_mem(&w.out)?;
                crate::tools::move_layer_pages(&mut doc, *n, now)?;
                let mut v = vec![];
                doc.save_to(&mut v)?;
                return Ok(v);
            }
        }
        Ok(w.out)
    }
    fn reorder(&self, f: impl FnOnce(&mut Vec<Option<usize>>)) {
        let mut o = self.order.borrow_mut();
        let n = self.page_count();
        let (_, now) = o.get_or_insert_with(|| (n, (0..n).map(Some).collect()));
        f(now);
    }
    pub fn page_count(&self) -> usize {
        unsafe { FPDF_GetPageCount(self.doc).max(0) as usize }
    }
    /// Displayed size in points, rotation included.
    pub fn page_size(&self, i: usize) -> (f64, f64) {
        let mut s = PointF::default();
        unsafe { FPDF_GetPageSizeByIndexF(self.doc, i as c_int, &mut s) };
        if s.x < 1.0 || s.y < 1.0 {
            return (612.0, 792.0);
        }
        (s.x as f64, s.y as f64)
    }

    fn page(&self, i: usize) -> Result<H> {
        if let Some(p) = self.pages.borrow().get(&i) {
            return Ok(*p);
        }
        let p = unsafe { FPDF_LoadPage(self.doc, i as c_int) };
        if p.is_null() {
            bail!("Page {} could not be read.", i + 1);
        }
        self.pages.borrow_mut().insert(i, p);
        if let Some(f) = &self.form {
            unsafe { FORM_OnAfterLoadPage(p, f.h) };
        }
        Ok(p)
    }
    /// Drop cached page handles, e.g. before pages are moved or after a content change.
    pub fn close_pages(&self) {
        if let Some(f) = &self.form {
            unsafe { FORM_ForceToKillFocus(f.h) };
        }
        let all: Vec<H> = self.pages.borrow_mut().drain().map(|x| x.1).collect();
        for p in all {
            unsafe {
                if let Some(f) = &self.form {
                    FORM_OnBeforeClosePage(p, f.h);
                }
                FPDF_ClosePage(p)
            }
        }
    }
    /// Keep memory bounded while scanning long documents.
    pub fn trim_pages(&self, keep: usize) {
        if self.form.is_none() && self.pages.borrow().len() > keep {
            self.close_pages();
        }
    }

    /// Page space -> view space.
    pub fn view_matrix(&self, i: usize) -> Result<Mat> {
        let p = self.page(i)?;
        const S: f64 = 100.0;
        const L: f64 = 1000.0;
        let (w, h) = unsafe { (FPDF_GetPageWidthF(p) as f64, FPDF_GetPageHeightF(p) as f64) };
        let at = |x: f64, y: f64| {
            let (mut dx, mut dy) = (0, 0);
            unsafe { FPDF_PageToDevice(p, 0, 0, (w * S).round() as c_int, (h * S).round() as c_int, 0, x, y, &mut dx, &mut dy) };
            pt(dx as f64 / S, dy as f64 / S)
        };
        let (o, x, y) = (at(0.0, 0.0), at(L, 0.0), at(0.0, L));
        // Page transforms are right-angle rotations at unit scale, so the linear part is exact.
        let r = |v: f64| (v / L).round();
        Ok(Mat::new(r(x.x - o.x), r(x.y - o.y), r(y.x - o.x), r(y.y - o.y), o.x, o.y))
    }

    pub fn render(&self, i: usize, scale: f64, annots: bool, form_hint: bool) -> Result<RgbaImage> {
        self.render_on(i, scale, annots, form_hint, 0xFFFF_FFFF)
    }
    fn render_on(&self, i: usize, scale: f64, annots: bool, form_hint: bool, paper: u32) -> Result<RgbaImage> {
        let p = self.page(i)?;
        let (w, h) = self.page_size(i);
        let (pw, ph) = (((w * scale).round() as i32).max(1), ((h * scale).round() as i32).max(1));
        if pw as i64 * ph as i64 > 300_000_000 {
            bail!("Page {} is too large to render at this size.", i + 1);
        }
        let mut buf = vec![255u8; pw as usize * ph as usize * 4];
        unsafe {
            let b = FPDFBitmap_CreateEx(pw, ph, 4, buf.as_mut_ptr() as _, pw * 4);
            if b.is_null() {
                bail!("Not enough memory to render page {}.", i + 1);
            }
            FPDFBitmap_FillRect(b, 0, 0, pw, ph, paper as _);
            let flags = if annots { 0x01 } else { 0 };
            FPDF_RenderPageBitmap(b, p, 0, 0, pw, ph, 0, flags);
            if let (Some(f), true) = (&self.form, annots) {
                FPDF_SetFormFieldHighlightAlpha(f.h, if form_hint { 45 } else { 0 });
                FPDF_FFLDraw(f.h, b, p, 0, 0, pw, ph, 0, flags);
            }
            FPDFBitmap_Destroy(b);
        }
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(RgbaImage::from_raw(pw as u32, ph as u32, buf).unwrap())
    }
    pub fn render_rgb(&self, i: usize, dpi: f64) -> Result<RgbImage> {
        Ok(image::DynamicImage::ImageRgba8(self.render(i, dpi / 72.0, true, false)?).to_rgb8())
    }

    // ---------------------------------------------------------------- text

    fn with_text<T>(&self, i: usize, f: impl FnOnce(H, H) -> T) -> Result<T> {
        let p = self.page(i)?;
        unsafe {
            let tp = FPDFText_LoadPage(p);
            if tp.is_null() {
                bail!("Could not read the text on page {}.", i + 1);
            }
            let r = f(p, tp);
            FPDFText_ClosePage(tp);
            Ok(r)
        }
    }
    pub fn chars(&self, i: usize) -> Result<Vec<Ch>> {
        let m = self.view_matrix(i)?;
        self.with_text(i, |_, tp| unsafe {
            (0..FPDFText_CountChars(tp))
                .map(|k| {
                    let mut r = RectF::default();
                    FPDFText_GetLooseCharBox(tp, k, &mut r);
                    let c = char::from_u32(FPDFText_GetUnicode(tp, k)).unwrap_or('\u{fffd}');
                    Ch { c, r: m.rect(&Rect::new(r.left as f64, r.bottom as f64, r.right as f64, r.top as f64)) }
                })
                .collect()
        })
    }
    /// Each character with the text object that draws it (null when PDFium can't tell)
    pub fn chars_with_owner(&self, i: usize) -> Result<Vec<(Ch, H)>> {
        let m = self.view_matrix(i)?;
        self.with_text(i, |_, tp| unsafe {
            (0..FPDFText_CountChars(tp))
                .map(|k| {
                    let mut r = RectF::default();
                    FPDFText_GetLooseCharBox(tp, k, &mut r);
                    let c = char::from_u32(FPDFText_GetUnicode(tp, k)).unwrap_or('\u{fffd}');
                    (Ch { c, r: m.rect(&Rect::new(r.left as f64, r.bottom as f64, r.right as f64, r.top as f64)) }, FPDFText_GetTextObject(tp, k))
                })
                .collect()
        })
    }
    pub fn text(&self, i: usize) -> Result<String> {
        Ok(self.chars(i)?.iter().map(|c| c.c).filter(|c| *c != '\0' && *c != '\r').collect())
    }
    /// Character ranges (start, len) matching `what`, ignoring case and line breaks.
    pub fn find(&self, i: usize, what: &str) -> Result<Vec<(usize, usize)>> {
        Ok(find_in(&self.chars(i)?, what))
    }

    // ---------------------------------------------------------------- page objects

    /// Editable text runs and pictures, in drawing order.
    pub fn items(&self, i: usize) -> Result<Vec<Item>> {
        let m = self.view_matrix(i)?;
        self.with_text(i, |p, tp| unsafe {
            let mut out: Vec<Item> = vec![];
            for k in 0..FPDFPage_CountObjects(p) {
                let o = FPDFPage_GetObject(p, k);
                let ty = FPDFPageObj_GetType(o);
                let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
                if (ty != 1 && ty != 3) || FPDFPageObj_GetBounds(o, &mut l, &mut b, &mut r, &mut t) == 0 {
                    continue;
                }
                let rect = m.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64));
                if ty == 3 {
                    out.push(Item { rect, kind: ItemKind::Image, objs: vec![k as usize], baseline: pt(0., 0.), dir: (1., 0.) });
                    continue;
                }
                if FPDFTextObj_GetTextRenderMode(o) == 3 {
                    continue; // invisible OCR layer
                }
                let text = obj_text(o, tp);
                if text.trim().is_empty() {
                    continue;
                }
                let om = obj_matrix(o).then(&m);
                let (style, font) = obj_style(o, &om);
                let len = om.a.hypot(om.b).max(1e-6);
                let item = Item {
                    rect,
                    kind: ItemKind::Text { text, style, font },
                    objs: vec![k as usize],
                    baseline: pt(om.e, om.f),
                    dir: (om.a / len, om.b / len),
                };
                if let Some(prev) = out.last_mut() {
                    if joins(prev, &item, true) {
                        merge_into(prev, item);
                        continue;
                    }
                }
                out.push(item);
            }
            out
        })
    }

    /// Every drawn line and shape: page object and box
    pub fn shapes(&self, i: usize) -> Result<Vec<(usize, Rect)>> {
        let (m, p) = (self.view_matrix(i)?, self.page(i)?);
        Ok(unsafe { (0..FPDFPage_CountObjects(p)).filter(|k| FPDFPageObj_GetType(FPDFPage_GetObject(p, *k)) == 2).map(|k| {
            let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
            FPDFPageObj_GetBounds(FPDFPage_GetObject(p, k), &mut l, &mut b, &mut r, &mut t);
            (k as usize, m.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64)))
        }).collect() })
    }
    fn edit_shape(&mut self, i: usize, obj: usize, touched: &[Rect], line: content::Line) -> Result<()> {
        let all = self.shapes(i)?;
        let n = all.iter().position(|s| s.0 == obj).ok_or_else(|| anyhow!("That shape is gone."))?;
        self.surgery(i, touched, |_, _, page, _| {
            if page.paths.len() != all.len() {
                bail!("The drawing on this page is built in an unusual way, so it can’t be changed safely.");
            }
            Ok(content::Changes { paths: vec![(n, line)], ..Default::default() })
        })
    }
    pub fn place_shape(&mut self, i: usize, obj: usize, from: &Rect, to: &Rect) -> Result<()> {
        let m = self.view_matrix(i)?;
        let t = m.then(&Mat::fit(from, to)).then(&m.inv());
        // The change has to happen inside whatever scaling is in force where it is drawn.
        let c = self.shape_space(i, obj)?;
        self.edit_shape(i, obj, &[from.grow(3.), to.grow(3.)], content::Line::Move(c.then(&t).then(&c.inv())))
    }
    fn shape_space(&self, i: usize, obj: usize) -> Result<Mat> {
        Ok(obj_matrix(unsafe { FPDFPage_GetObject(self.page(i)?, obj as c_int) }))
    }
    pub fn paint_shape(&mut self, i: usize, obj: usize, area: &Rect, color: Rgb, width: Option<f64>) -> Result<()> {
        // Thickness is measured on the page, whatever scaling the drawing sits in.
        let c = self.shape_space(i, obj)?;
        let z = (c.a * c.d - c.b * c.c).abs().sqrt().max(1e-6);
        self.edit_shape(i, obj, &[area.grow(width.unwrap_or(0.) + 3.)], content::Line::Look(color, width.map(|w| w / z)))
    }
    pub fn delete_shape(&mut self, i: usize, obj: usize, area: &Rect) -> Result<()> {
        self.edit_shape(i, obj, &[area.grow(3.)], content::Line::Delete)
    }
    /// Boxes of simple drawn shapes: rules, frames, checkboxes
    pub fn plain_shapes(&self, i: usize) -> Result<Vec<Rect>> {
        let (m, p) = (self.view_matrix(i)?, self.page(i)?);
        Ok(unsafe { (0..FPDFPage_CountObjects(p)).map(|k| FPDFPage_GetObject(p, k)).filter(|o| FPDFPageObj_GetType(*o) == 2 && FPDFPath_CountSegments(*o) <= 6).map(|o| {
            let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
            FPDFPageObj_GetBounds(o, &mut l, &mut b, &mut r, &mut t);
            m.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64))
        }).collect() })
    }
    /// Boxes of everything that is neither text nor a picture
    pub fn other_shapes(&self, i: usize) -> Result<Vec<Rect>> {
        let (m, p) = (self.view_matrix(i)?, self.page(i)?);
        Ok(unsafe { (0..FPDFPage_CountObjects(p)).map(|k| FPDFPage_GetObject(p, k)).filter(|o| !matches!(FPDFPageObj_GetType(*o), 1 | 3)).map(|o| {
            let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
            FPDFPageObj_GetBounds(o, &mut l, &mut b, &mut r, &mut t);
            m.rect(&Rect::new(l as f64, b as f64, r as f64, t as f64))
        }).collect() })
    }
    /// The page's own label, such as iv or A-2
    pub fn page_label(&self, i: usize) -> String {
        let mut b = [0u16; 64];
        unsafe { FPDF_GetPageLabel(self.doc, i as c_int, b.as_mut_ptr() as _, 128) };
        b[63] = 0;
        let s = from_wide(&b);
        if s.is_empty() { (i + 1).to_string() } else { s }
    }
    /// Which page objects are text and which are pictures, in drawing order
    pub fn object_kinds(&self, i: usize) -> Result<(Vec<usize>, Vec<usize>)> {
        let p = self.page(i)?;
        let of = |t| unsafe { (0..FPDFPage_CountObjects(p)).filter(|k| FPDFPageObj_GetType(FPDFPage_GetObject(p, *k)) == t).map(|k| k as usize).collect() };
        Ok((of(1), of(3)))
    }
    /// The page with these objects left out
    pub fn render_without(&self, i: usize, objs: &[usize], dpi: f64) -> Result<RgbImage> {
        let p = self.page(i)?;
        let set = |on| objs.iter().for_each(|k| unsafe { FPDFPageObj_SetIsActive(FPDFPage_GetObject(p, *k as c_int), on); });
        set(0);
        let r = self.render_rgb(i, dpi);
        set(1);
        r
    }
    fn font(&self, st: &Style, embed: bool) -> Result<H> {
        let key = (st.family, st.bold, st.italic, embed);
        if let Some(f) = self.fonts.borrow().get(&key) {
            return Ok(*f);
        }
        let n = font_index(st.family, st.bold, st.italic);
        let f = unsafe {
            if let Family::System(_) = st.family {
                let d = crate::fonts::data(st)?;
                FPDFText_LoadFont(self.doc, d.as_ptr(), d.len() as _, 2, 1)
            } else if embed {
                FPDFText_LoadFont(self.doc, FONT_DATA[n].as_ptr(), FONT_DATA[n].len() as _, 2, 1)
            } else {
                let c = CString::new(STD_FONTS[n]).unwrap();
                FPDFText_LoadStandardFont(self.doc, c.as_ptr())
            }
        };
        if f.is_null() {
            bail!("Could not load a font.");
        }
        self.fonts.borrow_mut().insert(key, f);
        Ok(f)
    }
    fn new_text(&self, text: &str, st: &Style, m: &Mat) -> Result<H> {
        if text.chars().any(script::complex) {
            let key = (text.to_string(), st.family, st.bold, st.italic);
            let known = self.lines.borrow().get(&key).cloned();
            let (f, codes) = match known {
                Some(k) => k,
                None => {
                    let b = script::shape(text, st)?.bake()?;
                    let map: Vec<u8> = (0..=b.codes.iter().max().copied().unwrap_or(0) as u16).flat_map(u16::to_be_bytes).collect();
                    let says = CString::new(b.says)?;
                    let f = unsafe { FPDFText_LoadCidType2Font(self.doc, b.ttf.as_ptr(), b.ttf.len() as _, says.as_ptr(), map.as_ptr(), map.len() as _) };
                    if f.is_null() {
                        bail!("Could not prepare that text.");
                    }
                    self.lines.borrow_mut().insert(key, (f, b.codes.clone()));
                    (f, b.codes)
                }
            };
            unsafe {
                let o = FPDFPageObj_CreateTextObj(self.doc, f, 1.0);
                if FPDFText_SetCharcodes(o, codes.as_ptr(), codes.len()) == 0 {
                    FPDFPageObj_Destroy(o);
                    bail!("That text could not be written.");
                }
                FPDFPageObj_SetFillColor(o, st.color[0] as _, st.color[1] as _, st.color[2] as _, 255);
                set_matrix(o, m);
                return Ok(o);
            }
        }
        if let Some(c) = crate::fonts::lacks(st, text) {
            bail!("The font {} has no “{c}”. Choose another font.", crate::fonts::name(st.family));
        }
        let f = self.font(st, !is_winansi(text))?;
        unsafe {
            let o = FPDFPageObj_CreateTextObj(self.doc, f, 1.0);
            let w = wide(text);
            if FPDFText_SetText(o, w.as_ptr()) == 0 {
                FPDFPageObj_Destroy(o);
                bail!("That text could not be written.");
            }
            FPDFPageObj_SetFillColor(o, st.color[0] as _, st.color[1] as _, st.color[2] as _, 255);
            set_matrix(o, m);
            Ok(o)
        }
    }
    pub fn text_width(&self, text: &str, st: &Style) -> f64 {
        if text.chars().any(script::complex) {
            return script::shape(text, st).map(|l| l.width() * st.size).unwrap_or(text.chars().count() as f64 * st.size);
        }
        match self.font(st, !is_winansi(text)) {
            Ok(f) => font_width(f, text) * st.size,
            Err(_) => text.len() as f64 * st.size * 0.5,
        }
    }
    /// Draw on a scratch document, then lay the result onto page(s) without touching what is there.
    fn layered(&mut self, pages: &[usize], behind: bool, f: impl FnMut(&Pdf, &Pdf, usize, usize, &Mat) -> Result<()>) -> Result<()> {
        self.layered_as(None, pages, behind, &mut |_| Ok(()), f)
    }
    fn layered_as(&mut self, kind: Option<&str>, pages: &[usize], behind: bool, also: Also, mut f: impl FnMut(&Pdf, &Pdf, usize, usize, &Mat) -> Result<()>) -> Result<()> {
        let layer = Pdf::new()?;
        for (k, i) in pages.iter().enumerate() {
            let (w, h) = self.page_size(*i);
            layer.insert_blank(k, w, h)?;
            f(self, &layer, k, *i, &self.view_matrix(*i)?.inv())?;
            layer.close_pages();
            self.trim_pages(16);
            crate::busy::at(0.5 * k as f64 / pages.len() as f64);
        }
        let mut doc = lopdf::Document::load_mem(&self.save()?)?;
        let pairs: Vec<(usize, usize)> = pages.iter().copied().zip(0..).collect();
        content::graft(&mut doc, lopdf::Document::load_mem(&layer.save()?)?, &pairs, behind, kind)?;
        also(&mut doc)?;
        let mut v = vec![];
        doc.save_to(&mut v)?;
        self.swap(v)
    }
    fn insert(&self, i: usize, o: H) -> Result<()> {
        let p = self.page(i)?;
        unsafe { FPDFPage_InsertObject(p, o) };
        self.commit(p)
    }
    /// Upright (as displayed) text with its top-left corner at `at`, one object per line.
    pub fn add_text(&mut self, i: usize, at: Pt, text: &str, st: &Style) -> Result<()> {
        check_chars(&script::pieces(text).into_iter().filter(|p| !p.0).map(|p| p.1).collect::<Vec<_>>().join(" "))?;
        // Right-to-left lines end at a shared right-hand edge.
        let back = script::rtl(text);
        let widest = if back { text.lines().map(|l| self.text_width(l, st)).fold(0., f64::max) } else { 0. };
        self.layered(&[i], false, |_, l, k, _, inv| {
            for (n, line) in text.lines().enumerate().filter(|l| !l.1.trim().is_empty()) {
                let y = at.y + st.size * (0.92 + 1.2 * n as f64);
                let parts = script::pieces(line);
                if parts.iter().any(|p| p.0) {
                    // Color emoji go in as small pictures between the words.
                    let mut x = at.x;
                    for (emoji, t) in parts {
                        if emoji {
                            for (img, wide, up) in script::emoji(&t)? {
                                let (w, h) = (wide * st.size, wide * st.size * img.height() as f64 / img.width() as f64);
                                l.insert(k, l.image_obj(&img, None, &Mat::new(w, 0., 0., -h, x, y + up * st.size).then(inv))?)?;
                                x += w;
                            }
                        } else {
                            if !t.trim().is_empty() { l.insert(k, l.new_text(&t, st, &Mat::new(st.size, 0., 0., -st.size, x, y).then(inv))?)?; }
                            x += l.text_width(&t, st);
                        }
                    }
                    continue;
                }
                l.insert(k, l.new_text(line, st, &Mat::new(st.size, 0.0, 0.0, -st.size, if back { at.x + widest - l.text_width(line, st) } else { at.x }, y).then(inv))?)?;
            }
            Ok(())
        })
    }
    /// One line of text per page, rotated and centred on a point; see `Label`.
    /// `kind` names the layer so that it can be taken off again.
    /// `also` gets to change the file's structure in the same go.
    pub fn add_labels(&mut self, labels: &[(usize, Label)], behind: bool, kind: Option<&str>, also: Also) -> Result<()> {
        for l in labels {
            check_chars(&l.1.text)?;
        }
        let pages: Vec<usize> = labels.iter().map(|l| l.0).collect();
        if labels.iter().all(|l| l.1.art.is_some()) {
            return self.add_art(labels, behind, kind, also);
        }
        self.layered_as(kind, &pages, behind, also, |_, layer, k, _, inv| layer.draw_label(k, &labels[k].1, inv))
    }
    /// The same picture on many pages is stored once.
    fn add_art(&mut self, labels: &[(usize, Label)], behind: bool, kind: Option<&str>, also: Also) -> Result<()> {
        let layer = Pdf::new()?;
        let mut made: Vec<((i64, i64, [i64; 6]), usize)> = vec![];
        let mut pairs = vec![];
        for (i, l) in labels {
            let (w, h) = self.page_size(*i);
            let v = self.view_matrix(*i)?;
            let r = |x: f64| (x * 100.).round() as i64;
            let key = (r(w), r(h), [v.a, v.b, v.c, v.d, v.e, v.f].map(r));
            let k = match made.iter().find(|m| m.0 == key) {
                Some(m) => m.1,
                None => {
                    let k = made.len();
                    layer.insert_blank(k, w, h)?;
                    layer.draw_label(k, l, &v.inv())?;
                    layer.close_pages();
                    made.push((key, k));
                    k
                }
            };
            pairs.push((*i, k));
            self.trim_pages(16);
            crate::busy::at(0.6 * pairs.len() as f64 / self.page_count().max(1) as f64);
        }
        let mut doc = lopdf::Document::load_mem(&self.save()?)?;
        content::graft(&mut doc, lopdf::Document::load_mem(&layer.save()?)?, &pairs, behind, kind)?;
        also(&mut doc)?;
        let mut v = vec![];
        doc.save_to(&mut v)?;
        self.swap(v)
    }
    fn draw_label(&self, k: usize, l: &Label, inv: &Mat) -> Result<()> {
        match &l.art {
            Some(Art::Picture(img, to)) => {
                let m = Mat::new(to.w(), 0., 0., -to.h(), to.x0, to.y1).then(inv);
                let mut img = (**img).clone();
                if l.alpha < 255 {
                    img.pixels_mut().for_each(|p| p[3] = (p[3] as u32 * l.alpha as u32 / 255) as u8);
                }
                return self.insert(k, self.image_obj(&img, None, &m)?);
            }
            Some(Art::Fill(r)) => unsafe {
                let c = r.corners().map(|p| inv.apply(p));
                let o = FPDFPageObj_CreateNewPath(c[0].x as f32, c[0].y as f32);
                c[1..].iter().for_each(|p| {
                    FPDFPath_LineTo(o, p.x as f32, p.y as f32);
                });
                FPDFPath_Close(o);
                let s = l.style.color;
                FPDFPageObj_SetFillColor(o, s[0] as _, s[1] as _, s[2] as _, l.alpha as _);
                FPDFPath_SetDrawMode(o, 2, 0);
                return self.insert(k, o);
            },
            None => {}
        }
        let st = &l.style;
        let w = self.text_width(&l.text, st);
        let (s, c) = (-l.deg.to_radians()).sin_cos();
        let m = Mat::new(st.size, 0.0, 0.0, -st.size, -w / 2.0, st.size * 0.35).then(&Mat::new(c, s, -s, c, l.at.x, l.at.y)).then(inv);
        let o = self.new_text(&l.text, st, &m)?;
        unsafe { FPDFPageObj_SetFillColor(o, st.color[0] as _, st.color[1] as _, st.color[2] as _, l.alpha as _) };
        self.insert(k, o)
    }
    /// What these labels would look like on a page of this size, on a clear background.
    pub fn preview_labels(size: (f64, f64), labels: &[&Label], scale: f64) -> Result<RgbaImage> {
        let d = Pdf::new()?;
        d.insert_blank(0, size.0, size.1)?;
        let inv = d.view_matrix(0)?.inv();
        for l in labels {
            check_chars(&l.text)?;
            d.draw_label(0, l, &inv)?;
        }
        // Once on white and once on black gives exact transparency.
        let (a, b) = (d.render_on(0, scale, false, false, 0xFFFF_FFFF)?, d.render_on(0, scale, false, false, 0xFF00_0000)?);
        let mut out = a.clone();
        for ((o, w), k) in out.pixels_mut().zip(a.pixels()).zip(b.pixels()) {
            let al = 255 - (0..3).map(|c| w[c].saturating_sub(k[c])).min().unwrap();
            let un = |c: usize| if al == 0 { 0 } else { (k[c] as u32 * 255 / al as u32).min(255) as u8 };
            *o = image::Rgba([un(0), un(1), un(2), al]);
        }
        Ok(out)
    }
    /// Take off a named layer. Returns whether there was one.
    pub fn remove_layer(&mut self, kind: &str) -> Result<bool> {
        let mut had = false;
        self.restructure(|d| {
            had = content::strip(d, kind)?;
            d.prune_objects();
            Ok(())
        })?;
        Ok(had)
    }
    /// Let PDFium write a page's drawing out again in its own plain form; it looks the same.
    pub(crate) fn tidy_page(&self, i: usize) -> Result<()> {
        let p = self.page(i)?;
        self.commit(p)?;
        self.close_pages();
        Ok(())
    }
    fn commit(&self, p: H) -> Result<()> {
        if unsafe { FPDFPage_GenerateContent(p) } == 0 {
            bail!("The page could not be updated.");
        }
        Ok(())
    }

    /// Swap in rewritten file contents, keeping form support on.
    fn swap(&mut self, data: Vec<u8>) -> Result<()> {
        let mut p = Pdf::load(Arc::new(data), None)?;
        if self.form.is_some() {
            p.enable_form();
        }
        *self = p;
        Ok(())
    }
    /// Take over the result of a tool that worked on a copy.
    pub fn replace_with(&mut self, data: Vec<u8>) -> Result<()> {
        self.swap(data)?;
        self.enable_form();
        Ok(())
    }
    /// Change the file's structure directly.
    pub fn restructure(&mut self, f: impl FnOnce(&mut lopdf::Document) -> Result<()>) -> Result<()> {
        let mut doc = lopdf::Document::load_mem(&self.save()?)?;
        f(&mut doc)?;
        let mut v = vec![];
        doc.save_to(&mut v)?;
        self.swap(v)
    }
    /// For each text run: PDFium's matrix, and its letters when they pair one-to-one with codes.
    fn runs(&self, i: usize) -> Result<(Vec<usize>, Vec<usize>, Vec<Mat>, Vec<Vec<String>>)> {
        self.with_text(i, |p, tp| unsafe {
            let (mut text, mut pics, mut at) = (vec![], vec![], vec![]);
            let mut slot = HashMap::new();
            for k in 0..FPDFPage_CountObjects(p) {
                let o = FPDFPage_GetObject(p, k);
                match FPDFPageObj_GetType(o) {
                    1 => {
                        slot.insert(o, text.len());
                        text.push(k as usize);
                        at.push(obj_matrix(o));
                    }
                    3 => pics.push(k as usize),
                    _ => {}
                }
            }
            let mut letters: Vec<Vec<String>> = vec![vec![]; text.len()];
            let mut last = (null_mut(), 0f64, 0f64);
            for k in 0..FPDFText_CountChars(tp) {
                let o = FPDFText_GetTextObject(tp, k);
                if let (Some(s), Some(c)) = (slot.get(&o), char::from_u32(FPDFText_GetUnicode(tp, k))) {
                    if FPDFText_IsGenerated(tp, k) != 1 {
                        let (mut x, mut y) = (0., 0.);
                        FPDFText_GetCharOrigin(tp, k, &mut x, &mut y);
                        // One glyph such as "ffi" is reported as several letters in one spot.
                        match letters[*s].last_mut() {
                            Some(l) if last == (o, x, y) => l.push(c),
                            _ => letters[*s].push(c.to_string()),
                        }
                        last = (o, x, y);
                    }
                }
            }
            (text, pics, at, letters)
        })
    }
    /// Rewrite page `i`, then compare it with how it looked: nothing outside `touched` may change.
    fn surgery(&mut self, i: usize, touched: &[Rect], f: impl FnOnce(&Pdf, &mut lopdf::Document, &content::Page, &Runs) -> Result<content::Changes>) -> Result<()> {
        // Save first so that both libraries look at the same bytes.
        let data = self.save()?;
        self.swap(data)?;
        let before = self.render(i, 1.0, false, false)?;
        let mut doc = lopdf::Document::load_mem(&self.data)?;
        let id = *doc.get_pages().get(&(i as u32 + 1)).ok_or_else(|| anyhow!("Page {} is missing.", i + 1))?;
        let page = content::Page::read(&doc, id)?;
        let (text, pics, at, letters) = self.runs(i)?;
        content::check(page.shows.len() == text.len() && page.images.len() == pics.len())?;
        let runs = Runs { text, pics, at, letters };
        let ch = f(self, &mut doc, &page, &runs)?;
        page.rewrite(&mut doc, &runs.at, &ch)?;
        doc.prune_objects();
        let mut v = vec![];
        doc.save_to(&mut v)?;
        let new = Pdf::load(Arc::new(v), None)?;
        content::check(new.page_count() == self.page_count())?;
        let after = new.render(i, 1.0, false, false)?;
        let moved = before.enumerate_pixels().filter(|(x, y, a)| {
            let b = after.get_pixel(*x, *y);
            (0..3).any(|c| a[c].abs_diff(b[c]) > 48) && !touched.iter().chain(&ch.touched).any(|r| r.grow(3.).contains(pt(*x as f64, *y as f64)))
        });
        content::check(moved.count() < 12)?;
        let data = new.data.to_vec();
        drop(new);
        self.swap(data)
    }

    /// Replace the text of a run. Keeps the document's own font when it has every letter
    /// needed, otherwise switches to a matching one. Returns true if the font was substituted.
    pub fn edit_text(&mut self, i: usize, item: &Item, new: &str, style: &Style) -> Result<bool> {
        let ItemKind::Text { style: old, text, .. } = item.kind.clone() else { bail!("Not a text item.") };
        let new = new.replace(['\n', '\r', '\t'], " ");
        if new.trim().is_empty() {
            self.delete_item(i, item)?;
            return Ok(false);
        }
        let view = self.view_matrix(i)?;
        let same_face = (old.family, old.bold, old.italic) == (style.family, style.bold, style.italic);
        let scale = if old.size > 0.0 { style.size / old.size } else { 1.0 };
        let color = (style.color != old.color).then_some(style.color);
        let (pw, _) = self.page_size(i);
        // The new text may run anywhere to the right of where the old text started.
        let reach = item.rect.h() * scale.max(1.) * 1.3;
        let touched = if item.dir.0 > 0.99 { Rect::new(item.rect.x0 - 2., item.rect.y1 - reach - 2., pw + 1e4, item.rect.y1 + 2. + reach * 0.3) } else { Rect::new(-1e5, -1e5, 1e5, 1e5) };
        let followers = if item.dir.0 > 0.99 && (text != new || !same_face) { self.followers(i, item)? } else { vec![] };
        let anchor = view.inv().apply(item.baseline);
        let z = Mat::new(scale, 0., 0., scale, anchor.x * (1. - scale), anchor.y * (1. - scale));
        let mut written = false;
        let mut start = Mat::new(1., 0., 0., 1., 0., 0.);
        let mut units = 1.0;
        self.surgery(i, &[item.rect, touched], |pdf, doc, page, runs| {
            let picked = runs.slots(&item.objs)?;
            start = runs.at[picked[0]].then(&z);
            let mut s = 0f32;
            unsafe { FPDFTextObj_GetFontSize(FPDFPage_GetObject(pdf.page(i)?, item.objs[0] as c_int), &mut s) };
            units = s as f64;
            let mut ch = content::Changes { blank: picked.iter().copied().collect(), ..Default::default() };
            if text == new && same_face {
                written = true;
                ch.draw = picked.iter().map(|n| content::Draw { like: *n, at: runs.at[*n].then(&z), body: None, color, plain: false }).collect();
            } else if same_face && !new.chars().any(script::shaped) {
                let map = pdf.letters(doc, i, page, runs, picked[0], &new);
                if let Some(body) = content::spell(&new, &map) {
                    written = true;
                    ch.draw.push(content::Draw { like: picked[0], at: start, body: Some(body), color, plain: false });
                }
            }
            if !written {
                check_chars(&new)?;
            }
            Ok(ch)
        })?;
        if !written {
            self.layered(&[i], false, |_, l, k, _, _| l.insert(k, l.new_text(&new, style, &Mat::new(units, 0., 0., units, 0., 0.).then(&start))?))?;
        }
        // Slide the rest of the line so it neither overlaps nor leaves a hole.
        if !followers.is_empty() {
            let items = self.items(i)?;
            let now = items.iter().rev().find(|x| (x.baseline.x - item.baseline.x).abs() < 0.5 && (x.baseline.y - item.baseline.y).abs() < 0.5);
            let dx = now.map(|n| n.rect.x1 - item.rect.x1).unwrap_or(0.);
            if dx.abs() > 0.2 {
                let same = |a: &Item, b: &Item| (a.rect.x0 - b.rect.x0).abs() < 0.3 && (a.rect.y0 - b.rect.y0).abs() < 0.3 && a.kind == b.kind;
                let all: Vec<usize> = items.iter().filter(|x| followers.iter().any(|f| same(f, x))).flat_map(|x| x.objs.clone()).collect();
                if !all.is_empty() {
                    // Cosmetic: if it can't be done cleanly, the edit itself still stands.
                    let t = view.then(&Mat::new(1., 0., 0., 1., dx, 0.)).then(&view.inv());
                    let _ = self.shift_text(i, &all, &[touched], &t);
                }
            }
        }
        Ok(same_face && !written)
    }
    fn shift_text(&mut self, i: usize, objs: &[usize], touched: &[Rect], t: &Mat) -> Result<()> {
        self.surgery(i, touched, |_, _, _, runs| {
            let n = runs.slots(objs)?;
            Ok(content::Changes { draw: n.iter().map(|k| content::Draw { like: *k, at: runs.at[*k].then(t), body: None, color: None, plain: false }).collect(), blank: n.into_iter().collect(), ..Default::default() })
        })
    }
    /// Letter to code, learned from text already drawn in the same font. An embedded font
    /// usually carries only the letters its document used, so nothing else is safe.
    fn letters(&self, doc: &lopdf::Document, i: usize, page: &content::Page, runs: &Runs, n: usize, need: &str) -> HashMap<char, Vec<u8>> {
        let mut map = HashMap::new();
        let Some(len) = page.code_len(doc, n) else { return map };
        let font = page.font_id(n);
        let learn = |map: &mut HashMap<char, Vec<u8>>, page: &content::Page, runs: &Runs| {
            for k in 0..page.shows.len() {
                let same = if font.is_some() { page.font_id(k) == font } else { k == n };
                let codes: Vec<&[u8]> = page.codes(k).chunks(len).collect();
                if same && codes.len() == runs.letters[k].len() {
                    for (c, code) in runs.letters[k].iter().zip(codes) {
                        let mut one = c.chars();
                        if let (Some(c), None) = (one.next(), one.next()) {
                            map.entry(c).or_insert_with(|| code.to_vec());
                        }
                    }
                }
            }
        };
        learn(&mut map, page, runs);
        if let Some(win) = page.built_in(doc, n) {
            (b' '..=b'~').filter(|c| !matches!(c, b'\'' | b'`') || win).for_each(|c| {
                map.entry(c as char).or_insert_with(|| vec![c]);
            });
            if win {
                let high = ('\u{a1}'..='\u{ff}').map(|c| (c, c as u8));
                let extra = crate::structure::WIN_EXTRA;
                for (c, b) in high.chain(extra) {
                    map.entry(c).or_insert_with(|| vec![b]);
                }
            }
        }
        let ids = doc.get_pages();
        for d in 1..12usize {
            if need.chars().all(|c| c == ' ' || map.contains_key(&c)) || font.is_none() {
                break;
            }
            for k in [i.checked_sub(d), Some(i + d)].into_iter().flatten().filter(|k| *k < self.page_count()) {
                let Some(Ok(p)) = ids.get(&(k as u32 + 1)).map(|id| content::Page::read(doc, *id)) else { continue };
                if let Ok((text, pics, at, letters)) = self.runs(k) {
                    if p.shows.len() == text.len() {
                        learn(&mut map, &p, &Runs { text, pics, at, letters });
                    }
                }
            }
        }
        map
    }
    /// Text directly continuing the same line after `item` (different font or colour).
    fn followers(&self, i: usize, item: &Item) -> Result<Vec<Item>> {
        let mut items: Vec<Item> = self.items(i)?.into_iter().filter(|x| x.objs != item.objs && matches!(x.kind, ItemKind::Text { .. })).collect();
        items.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
        let mut tail = item.clone();
        let mut out = vec![];
        for it in items {
            if it.rect.x0 >= tail.rect.x0 && joins(&tail, &it, false) {
                out.push(it.clone());
                tail = it;
            }
        }
        Ok(out)
    }
    pub fn delete_item(&mut self, i: usize, item: &Item) -> Result<()> {
        self.surgery(i, &[item.rect], |_, _, _, runs| {
            if item.kind == ItemKind::Image {
                return Ok(content::Changes { images: vec![(runs.pic(item.objs[0])?, content::Pic::Delete)], ..Default::default() });
            }
            Ok(content::Changes { blank: runs.slots(&item.objs)?.into_iter().collect(), ..Default::default() })
        })
    }
    /// Move and/or scale a run or picture so that its box becomes `to`.
    pub fn place_item(&mut self, i: usize, item: &Item, to: &Rect) -> Result<()> {
        let m = self.view_matrix(i)?;
        let t = m.then(&Mat::fit(&item.rect, to)).then(&m.inv());
        let touched = [item.rect, *to];
        if item.kind != ItemKind::Image {
            return self.shift_text(i, &item.objs, &touched, &t);
        }
        self.surgery(i, &touched, |pdf, _, _, runs| {
            let c = obj_matrix(unsafe { FPDFPage_GetObject(pdf.page(i)?, item.objs[0] as c_int) });
            Ok(content::Changes { images: vec![(runs.pic(item.objs[0])?, content::Pic::Move(c.then(&t).then(&c.inv())))], ..Default::default() })
        })
    }
    /// Quarter turns clockwise around its centre.
    pub fn turn_item(&mut self, i: usize, item: &Item, quarters: i32) -> Result<()> {
        let m = self.view_matrix(i)?;
        let (cx, cy) = ((item.rect.x0 + item.rect.x1) / 2., (item.rect.y0 + item.rect.y1) / 2.);
        let (c, s) = [(1., 0.), (0., 1.), (-1., 0.), (0., -1.)][quarters.rem_euclid(4) as usize];
        let t = m.then(&Mat::new(1., 0., 0., 1., -cx, -cy)).then(&Mat::new(c, s, -s, c, cx, cy)).then(&m.inv());
        let r = item.rect.w().max(item.rect.h()) / 2.;
        self.surgery(i, &[item.rect, Rect::new(cx - r, cy - r, cx + r, cy + r)], |pdf, _, _, runs| {
            let c = obj_matrix(unsafe { FPDFPage_GetObject(pdf.page(i)?, item.objs[0] as c_int) });
            Ok(content::Changes { images: vec![(runs.pic(item.objs[0])?, content::Pic::Move(c.then(&t).then(&c.inv())))], ..Default::default() })
        })
    }
    /// Put another picture in the same place, as large as fits without stretching.
    pub fn replace_item(&mut self, i: usize, item: &Item, img: &RgbaImage, jpeg: Option<&[u8]>) -> Result<()> {
        let o = obj_matrix(unsafe { FPDFPage_GetObject(self.page(i)?, item.objs[0] as c_int) }).then(&self.view_matrix(i)?);
        let shape = o.a.hypot(o.b) / o.c.hypot(o.d).max(1e-6);
        let new = img.width() as f64 / img.height().max(1) as f64;
        let (x, y) = if new > shape { (1., shape / new) } else { (new / shape, 1.) };
        self.swap_item(i, item, img, jpeg, &Mat::new(x, 0., 0., y, (1. - x) / 2., (1. - y) / 2.))
    }
    /// Keep only the part inside `keep` (as displayed). What is cut off is really gone.
    pub fn crop_item(&mut self, i: usize, item: &Item, keep: &Rect) -> Result<()> {
        let o = obj_matrix(unsafe { FPDFPage_GetObject(self.page(i)?, item.objs[0] as c_int) }).then(&self.view_matrix(i)?);
        let u = o.inv().rect(keep);
        let img = self.picture(i, item, true)?;
        let (w, h) = (img.width() as f64, img.height() as f64);
        let x = ((u.x0.clamp(0., 1.) * w).floor(), (u.x1.clamp(0., 1.) * w).ceil());
        let y = (((1. - u.y1.clamp(0., 1.)) * h).floor(), ((1. - u.y0.clamp(0., 1.)) * h).ceil());
        if x.1 - x.0 < 1. || y.1 - y.0 < 1. {
            bail!("Draw the box over the part of the picture you want to keep.");
        }
        let cut = image::imageops::crop_imm(&img, x.0 as u32, y.0 as u32, (x.1 - x.0) as u32, (y.1 - y.0) as u32).to_image();
        self.swap_item(i, item, &cut, None, &Mat::new((x.1 - x.0) / w, 0., 0., (y.1 - y.0) / h, x.0 / w, 1. - y.1 / h))
    }
    fn swap_item(&mut self, i: usize, item: &Item, img: &RgbaImage, jpeg: Option<&[u8]>, m: &Mat) -> Result<()> {
        self.surgery(i, &[item.rect], |_, doc, page, runs| {
            let id = crate::surgery::picture(doc, img, jpeg)?;
            let name = format!("PwP{}", id.0);
            content::own_resource(doc, page.id, "XObject", &name, id)?;
            Ok(content::Changes { images: vec![(runs.pic(item.objs[0])?, content::Pic::Swap(name, *m))], ..Default::default() })
        })
    }
    fn image_obj(&self, img: &RgbaImage, jpeg: Option<&[u8]>, m: &Mat) -> Result<H> {
        unsafe {
            let o = FPDFPageObj_NewImageObj(self.doc);
            let ok = if let Some(j) = jpeg {
                extern "C" fn get(p: *mut c_void, pos: c_ulong, b: *mut u8, n: c_ulong) -> c_int {
                    let s = unsafe { &*(p as *const &[u8]) };
                    match s.get(pos as usize..pos as usize + n as usize) {
                        Some(x) => {
                            unsafe { std::ptr::copy_nonoverlapping(x.as_ptr(), b, x.len()) };
                            1
                        }
                        None => 0,
                    }
                }
                let mut fa = FileAccess { len: j.len() as _, get, param: &j as *const &[u8] as *mut c_void };
                FPDFImageObj_LoadJpegFileInline(null_mut(), 0, o, &mut fa)
            } else {
                let (w, h) = (img.width() as c_int, img.height() as c_int);
                let alpha = img.pixels().any(|p| p[3] < 255);
                let mut buf = img.as_raw().clone();
                buf.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
                if !alpha {
                    buf = buf.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                }
                let (fmt, bpp) = if alpha { (4, 4) } else { (2, 3) };
                // PDFium expects 4-byte aligned rows.
                let stride = (w * bpp + 3) & !3;
                let mut al = vec![0u8; stride as usize * h as usize];
                for (d, s) in al.chunks_exact_mut(stride as usize).zip(buf.chunks_exact((w * bpp) as usize)) {
                    d[..s.len()].copy_from_slice(s);
                }
                let b = FPDFBitmap_CreateEx(w, h, fmt, al.as_mut_ptr() as _, stride);
                let ok = FPDFImageObj_SetBitmap(null_mut(), 0, o, b);
                FPDFBitmap_Destroy(b);
                ok
            };
            if ok == 0 {
                FPDFPageObj_Destroy(o);
                bail!("That picture could not be added.");
            }
            set_matrix(o, m);
            Ok(o)
        }
    }
    pub fn add_image(&mut self, i: usize, img: &RgbaImage, jpeg: Option<&[u8]>, to: &Rect) -> Result<()> {
        self.layered(&[i], false, |_, l, k, _, inv| l.insert(k, l.image_obj(img, jpeg, &Mat::new(to.w(), 0., 0., -to.h(), to.x0, to.y1).then(inv))?))
    }
    /// Faster, and fine for a page this app has just created.
    pub fn add_image_new_page(&self, i: usize, img: &RgbaImage, jpeg: Option<&[u8]>, to: &Rect) -> Result<()> {
        self.insert(i, self.image_obj(img, jpeg, &Mat::new(to.w(), 0., 0., -to.h(), to.x0, to.y1).then(&self.view_matrix(i)?.inv()))?)
    }
    /// Picture behind an item, as displayed.
    pub fn item_image(&self, i: usize, item: &Item) -> Result<RgbaImage> {
        self.picture(i, item, false)
    }
    /// `native`: as stored, ignoring how the page turns or flips it.
    fn picture(&self, i: usize, item: &Item, native: bool) -> Result<RgbaImage> {
        let p = self.page(i)?;
        unsafe {
            let o = FPDFPage_GetObject(p, item.objs[0] as c_int);
            let old = obj_matrix(o);
            let (mut w, mut h) = (0, 0);
            // Every pixel it has, not just what the page shows.
            let native = native || (FPDFImageObj_GetImagePixelSize(o, &mut w, &mut h) != 0 && old.b.abs() < 1e-3 && old.c.abs() < 1e-3 && old.a > 0. && old.d > 0.);
            FPDFImageObj_GetImagePixelSize(o, &mut w, &mut h);
            if native && w > 0 && h > 0 {
                let z = (60e6 / (w as f64 * h as f64)).sqrt().min(1.);
                set_matrix(o, &Mat::new(w as f64 * z, 0., 0., h as f64 * z, 0., 0.));
            }
            let b = FPDFImageObj_GetRenderedBitmap(self.doc, p, o);
            set_matrix(o, &old);
            if b.is_null() {
                bail!("That picture could not be read.");
            }
            let r = bitmap_rgba(b);
            FPDFBitmap_Destroy(b);
            r
        }
    }

    // ---------------------------------------------------------------- annotations

    pub fn annots(&self, i: usize) -> Result<Vec<Annot>> {
        let m = self.view_matrix(i)?;
        let p = self.page(i)?;
        let string = |a: H, k: &str| unsafe {
            let key = CString::new(k).unwrap();
            let n = FPDFAnnot_GetStringValue(a, key.as_ptr(), null_mut(), 0) as usize;
            let mut b = vec![0u16; n / 2 + 1];
            FPDFAnnot_GetStringValue(a, key.as_ptr(), b.as_mut_ptr(), n as _);
            from_wide(&b)
        };
        let irt = CString::new("IRT").unwrap();
        unsafe {
            let (mut v, mut states): (Vec<Annot>, Vec<(usize, usize, bool)>) = (vec![], vec![]);
            for k in 0..FPDFPage_GetAnnotCount(p) {
                let a = FPDFPage_GetAnnot(p, k);
                if a.is_null() {
                    continue;
                }
                let mut r = RectF::default();
                FPDFAnnot_GetRect(a, &mut r);
                let up = FPDFAnnot_GetLinkedAnnot(a, irt.as_ptr());
                let mut reply_to = None;
                if !up.is_null() {
                    reply_to = usize::try_from(FPDFPage_GetAnnotIndex(p, up)).ok();
                    FPDFPage_CloseAnnot(up);
                }
                let (mut cr, mut cg, mut cb, mut ca) = (0, 0, 0, 0);
                FPDFAnnot_GetColor(a, 0, &mut cr, &mut cg, &mut cb, &mut ca);
                v.push(Annot {
                    index: k as usize,
                    subtype: FPDFAnnot_GetSubtype(a),
                    rect: m.rect(&Rect::new(r.left as f64, r.bottom as f64, r.right as f64, r.top as f64)),
                    contents: string(a, "Contents"),
                    author: string(a, "T"),
                    date: crate::cert::nice_date(&string(a, "M")),
                    reply_to,
                    resolved: false,
                    color: [cr as u8, cg as u8, cb as u8],
                });
                if let (Some(to), "Review" | "Marked") = (reply_to, string(a, "StateModel").as_str()) {
                    states.push((k as usize, to, matches!(string(a, "State").as_str(), "Completed" | "Accepted" | "Marked")));
                }
                FPDFPage_CloseAnnot(a);
            }
            // A state is stored as an invisible reply; the last one counts.
            for (k, to, done) in states {
                if let Some(a) = v.iter_mut().find(|a| a.index == to) {
                    a.resolved = done;
                }
                v.retain(|a| a.index != k);
            }
            Ok(v)
        }
    }
    fn new_annot(&self, i: usize, sub: i32, view: &Rect, f: impl FnOnce(H) -> Result<()>) -> Result<()> {
        let inv = self.view_matrix(i)?.inv();
        let p = self.page(i)?;
        unsafe {
            let a = FPDFPage_CreateAnnot(p, sub);
            if a.is_null() {
                bail!("Could not add that here.");
            }
            set_rect(a, &inv.rect(view));
            FPDFAnnot_SetFlags(a, 4); // print
            if !author().is_empty() {
                set_string(a, "T", &author());
            }
            set_string(a, "M", &crate::structure::stamp());
            let r = f(a);
            FPDFPage_CloseAnnot(a);
            r
        }
    }
    /// Highlight, underline or strike out the given text boxes.
    pub fn add_markup(&self, i: usize, sub: i32, rects: &[Rect], color: Rgb) -> Result<()> {
        if rects.is_empty() {
            return Ok(());
        }
        let inv = self.view_matrix(i)?.inv();
        let all = rects.iter().skip(1).fold(rects[0], |a, r| a.union(r));
        self.new_annot(i, sub, &all, |a| unsafe {
            FPDFAnnot_SetColor(a, 0, color[0] as _, color[1] as _, color[2] as _, 255);
            for r in rects {
                let c = [pt(r.x0, r.y0), pt(r.x1, r.y0), pt(r.x0, r.y1), pt(r.x1, r.y1)].map(|p| inv.apply(p));
                let q = Quad {
                    x1: c[0].x as f32, y1: c[0].y as f32, x2: c[1].x as f32, y2: c[1].y as f32,
                    x3: c[2].x as f32, y3: c[2].y as f32, x4: c[3].x as f32, y4: c[3].y as f32,
                };
                FPDFAnnot_AppendAttachmentPoints(a, &q);
            }
            Ok(())
        })?;
        self.reload(i)
    }
    pub fn add_note(&self, i: usize, at: Pt, text: &str, color: Rgb) -> Result<()> {
        self.new_annot(i, AN_TEXT, &Rect::new(at.x, at.y, at.x + 20., at.y + 20.), |a| unsafe {
            FPDFAnnot_SetColor(a, 0, color[0] as _, color[1] as _, color[2] as _, 255);
            set_string(a, "Contents", text);
            Ok(())
        })
    }
    pub fn set_note(&self, i: usize, index: usize, text: &str) -> Result<()> {
        self.with_annot(i, index, |a| set_string(a, "Contents", text))
    }
    fn with_annot(&self, i: usize, index: usize, f: impl FnOnce(H)) -> Result<()> {
        let p = self.page(i)?;
        unsafe {
            let a = FPDFPage_GetAnnot(p, index as c_int);
            if a.is_null() {
                bail!("That item is no longer on the page.");
            }
            f(a);
            FPDFPage_CloseAnnot(a);
        }
        Ok(())
    }
    pub fn add_shape(&self, i: usize, shape: &Shape, a: Pt, b: Pt, color: Rgb, width: f64, fill: Option<Rgb>) -> Result<()> {
        let inv = self.view_matrix(i)?.inv();
        let pts: Vec<Pt> = match shape {
            Shape::Ink(s) => s.concat(),
            Shape::Marker(s) | Shape::Poly(s) | Shape::Cloud(s) => s.clone(),
            _ => vec![a, b],
        };
        if pts.is_empty() {
            return Ok(());
        }
        let head = if matches!(shape, Shape::Arrow | Shape::Cloud(_)) { (width * 4.0).max(9.0) } else { 0.0 };
        let bounds = Rect::from_pts(&pts).grow(width / 2.0 + 1.0 + head * 0.6);
        self.new_annot(i, AN_STAMP, &bounds, |an| unsafe {
            let path = |p: Pt| {
                let q = inv.apply(p);
                FPDFPageObj_CreateNewPath(q.x as f32, q.y as f32)
            };
            let line = |o: H, p: Pt| {
                let q = inv.apply(p);
                FPDFPath_LineTo(o, q.x as f32, q.y as f32);
            };
            let stroke = |o: H, alpha: u32| {
                FPDFPageObj_SetStrokeColor(o, color[0] as _, color[1] as _, color[2] as _, alpha);
                FPDFPageObj_SetStrokeWidth(o, width as f32);
                FPDFPageObj_SetLineJoin(o, 1);
                FPDFPageObj_SetLineCap(o, 1);
                if let Some(f) = fill {
                    FPDFPageObj_SetFillColor(o, f[0] as _, f[1] as _, f[2] as _, 255);
                }
                FPDFPath_SetDrawMode(o, if fill.is_some() { 2 } else { 0 }, 1);
            };
            let mut objs = vec![];
            match shape {
                Shape::Rect => {
                    let r = Rect::from_pts(&pts).corners();
                    let o = path(r[0]);
                    r[1..].iter().for_each(|p| line(o, *p));
                    FPDFPath_Close(o);
                    stroke(o, 255);
                    objs.push(o);
                }
                Shape::Ellipse => {
                    let r = Rect::from_pts(&pts);
                    let (cx, cy, rx, ry) = ((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2., r.w() / 2., r.h() / 2.);
                    const K: f64 = 0.5523;
                    let o = path(pt(cx + rx, cy));
                    for q in [[1., K, K, 1., 0., 1.], [-K, 1., -1., K, -1., 0.], [-1., -K, -K, -1., 0., -1.], [K, -1., 1., -K, 1., 0.]] {
                        let c = [0, 2, 4].map(|n| inv.apply(pt(cx + q[n] * rx, cy + q[n + 1] * ry)));
                        FPDFPath_BezierTo(o, c[0].x as f32, c[0].y as f32, c[1].x as f32, c[1].y as f32, c[2].x as f32, c[2].y as f32);
                    }
                    FPDFPath_Close(o);
                    stroke(o, 255);
                    objs.push(o);
                }
                Shape::Line | Shape::Arrow => {
                    let o = path(a);
                    let len = (b.x - a.x).hypot(b.y - a.y).max(0.01);
                    let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
                    let base = pt(b.x - ux * head, b.y - uy * head);
                    line(o, if head > 0. { base } else { b });
                    stroke(o, 255);
                    objs.push(o);
                    if head > 0. {
                        let h = path(b);
                        line(h, pt(base.x - uy * head * 0.45, base.y + ux * head * 0.45));
                        line(h, pt(base.x + uy * head * 0.45, base.y - ux * head * 0.45));
                        FPDFPath_Close(h);
                        FPDFPageObj_SetFillColor(h, color[0] as _, color[1] as _, color[2] as _, 255);
                        FPDFPath_SetDrawMode(h, 2, 0);
                        objs.push(h);
                    }
                }
                Shape::Ink(strokes) => {
                    for s in strokes.iter().filter(|s| !s.is_empty()) {
                        let o = path(s[0]);
                        if s.len() == 1 {
                            line(o, pt(s[0].x + 0.1, s[0].y));
                        }
                        s[1..].iter().for_each(|p| line(o, *p));
                        stroke(o, 255);
                        objs.push(o);
                    }
                }
                Shape::Poly(s) => {
                    let o = path(s[0]);
                    s[1..].iter().for_each(|p| line(o, *p));
                    FPDFPath_Close(o);
                    stroke(o, 255);
                    objs.push(o);
                }
                Shape::Cloud(s) => {
                    // Bumps must point outward whichever way round it was drawn.
                    let n = s.len();
                    let turn = (0..n).map(|k| s[k].x * s[(k + 1) % n].y - s[(k + 1) % n].x * s[k].y).sum::<f64>().signum();
                    let o = path(s[0]);
                    for k in 0..n {
                        let (a, b) = (s[k], s[(k + 1) % n]);
                        let len = (b.x - a.x).hypot(b.y - a.y).max(0.01);
                        let bumps = (len / 13.).round().max(1.);
                        let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
                        let (nx, ny) = (uy * turn, -ux * turn);
                        let w = len / bumps;
                        for j in 0..bumps as usize {
                            let at = |t: f64, out: f64| inv.apply(pt(a.x + ux * (j as f64 + t) * w + nx * out, a.y + uy * (j as f64 + t) * w + ny * out));
                            let (p, q, r) = (at(0., w * 0.62), at(1., w * 0.62), at(1., 0.));
                            FPDFPath_BezierTo(o, p.x as f32, p.y as f32, q.x as f32, q.y as f32, r.x as f32, r.y as f32);
                        }
                    }
                    FPDFPath_Close(o);
                    stroke(o, 255);
                    objs.push(o);
                }
                Shape::Marker(s) => {
                    let o = path(s[0]);
                    s[1..].iter().for_each(|p| line(o, *p));
                    stroke(o, 255);
                    let mode = CString::new("Multiply").unwrap();
                    FPDFPageObj_SetBlendMode(o, mode.as_ptr());
                    objs.push(o);
                }
            }
            append_all(an, objs)
        })?;
        self.reload(i)
    }
    /// Movable picture on top of the page (signatures).
    pub fn add_stamp_image(&self, i: usize, img: &RgbaImage, to: &Rect) -> Result<()> {
        let m = Mat::new(to.w(), 0., 0., -to.h(), to.x0, to.y1).then(&self.view_matrix(i)?.inv());
        let o = self.image_obj(img, None, &m)?;
        self.new_annot(i, AN_STAMP, to, |a| append_all(a, vec![o]))?;
        self.reload(i)
    }
    /// Rubber-stamp style label, e.g. APPROVED. Lines after the first are small print.
    pub fn add_stamp_text(&self, i: usize, at: Pt, text: &str, color: Rgb) -> Result<()> {
        check_chars(text)?;
        let st = |n: usize| Style { bold: n == 0, size: if n == 0 { 20. } else { 10. }, color, ..Default::default() };
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let w = lines.iter().enumerate().map(|(n, l)| self.text_width(l, &st(n))).fold(30., f64::max);
        let h = 36. + 13. * lines.len().saturating_sub(1) as f64;
        let r = Rect::new(at.x - w / 2. - 12., at.y - h / 2., at.x + w / 2. + 12., at.y + h / 2.);
        let inv = self.view_matrix(i)?.inv();
        let mut words = vec![];
        for (n, l) in lines.iter().enumerate() {
            let s = st(n);
            let x = at.x - self.text_width(l, &s) / 2.;
            words.push(self.new_text(l, &s, &Mat::new(s.size, 0., 0., -s.size, x, r.y0 + 25. + 13. * n as f64).then(&inv))?);
        }
        self.new_annot(i, AN_STAMP, &r, |a| unsafe {
            let c = r.grow(-2.0).corners().map(|p| inv.apply(p));
            let o = FPDFPageObj_CreateNewPath(c[0].x as f32, c[0].y as f32);
            c[1..].iter().for_each(|p| {
                FPDFPath_LineTo(o, p.x as f32, p.y as f32);
            });
            FPDFPath_Close(o);
            FPDFPageObj_SetStrokeColor(o, color[0] as _, color[1] as _, color[2] as _, 255);
            FPDFPageObj_SetStrokeWidth(o, 2.5);
            FPDFPageObj_SetLineJoin(o, 1);
            FPDFPath_SetDrawMode(o, 0, 1);
            append_all(a, [vec![o], words].concat())
        })?;
        self.reload(i)
    }
    /// Moving works by changing the annotation's rectangle; its drawing scales to fit.
    pub fn place_annot(&mut self, i: usize, index: usize, to: &Rect) -> Result<()> {
        if let Some(a) = self.annots(i)?.into_iter().find(|a| a.index == index && a.subtype == AN_FREETEXT) {
            // Words keep their size; the box itself grows, and a pointer moves along.
            let mut t = self.read_box(i, index)?;
            let m = Mat::fit(&a.rect, to);
            t.area = m.rect(&t.area);
            t.tip = t.tip.map(|p| m.apply(p));
            return self.write_box(i, Some(index), t);
        }
        let inv = self.view_matrix(i)?.inv();
        self.with_annot(i, index, |a| set_rect(a, &inv.rect(to)))?;
        self.reload(i)
    }
    /// Answers to a comment go with it.
    pub fn delete_annot(&self, i: usize, index: usize) -> Result<()> {
        let all = self.annots(i)?;
        let mut gone = vec![index];
        let mut k = 0;
        while k < gone.len() {
            let more: Vec<usize> = all.iter().filter(|a| a.reply_to == Some(gone[k]) && !gone.contains(&a.index)).map(|a| a.index).collect();
            gone.extend(more);
            k += 1;
        }
        gone.sort_unstable();
        let p = self.page(i)?;
        for k in gone.iter().rev() {
            if unsafe { FPDFPage_RemoveAnnot(p, *k as c_int) } == 0 {
                bail!("That item could not be removed.");
            }
        }
        self.reload(i)
    }
    pub fn resolve(&mut self, i: usize, index: usize, done: bool) -> Result<()> {
        self.restructure(|d| crate::structure::set_state(d, i, index, done, &author()))
    }
    pub fn add_reply(&mut self, i: usize, index: usize, text: &str) -> Result<()> {
        self.restructure(|d| crate::structure::reply(d, i, index, text, &author()))
    }
    pub fn read_box(&self, i: usize, index: usize) -> Result<crate::structure::TextBox> {
        let mut d = lopdf::Document::load_mem(&self.save()?)?;
        crate::structure::read_box(&mut d, i, index, &self.view_matrix(i)?)
    }
    /// Draw a text box (index None: a new one), wrapping its words and growing it to fit them.
    pub fn write_box(&mut self, i: usize, index: Option<usize>, mut t: crate::structure::TextBox) -> Result<()> {
        let st = Style { size: t.size, ..Default::default() };
        let room = (t.area.w() - 8.).max(t.size);
        t.lines = self.wrap_text(&t.text, &st, room);
        t.area.y1 = t.area.y1.max(t.area.y0 + t.lines.len().max(1) as f64 * t.size * 1.2 + 8.);
        let view = self.view_matrix(i)?;
        self.restructure(|d| crate::structure::text_box(d, i, index, &t, &view, &author()))
    }
    /// One line of text straight onto a page this app created, starting at a baseline point.
    pub fn write_line(&self, i: usize, at: Pt, text: &str, st: &Style) -> Result<()> {
        let m = Mat::new(st.size, 0., 0., -st.size, at.x, at.y).then(&self.view_matrix(i)?.inv());
        self.insert(i, self.new_text(text, st, &m)?)
    }
    /// Break text into lines no wider than `room`.
    pub fn wrap_text(&self, text: &str, st: &Style, room: f64) -> Vec<String> {
        let mut lines = vec![];
        for para in text.replace('\t', " ").lines() {
            let mut line = String::new();
            // Chinese and Japanese may also break between letters.
            let mut words: Vec<(&str, &str)> = vec![];
            for word in para.split(' ') {
                let (mut a, mut gap, mut prev) = (0, " ", None);
                for (k, c) in word.char_indices() {
                    if prev.is_some_and(|p| script::breaks(p, c)) {
                        words.push((gap, &word[a..k]));
                        (a, gap) = (k, "");
                    }
                    prev = Some(c);
                }
                words.push((gap, &word[a..]));
            }
            for (gap, word) in words {
                let more = if line.is_empty() { word.to_string() } else { format!("{line}{gap}{word}") };
                if self.text_width(&more, st) <= room || line.is_empty() {
                    line = more;
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_string()));
                }
                // A single word wider than the box breaks anywhere.
                while self.text_width(&line, st) > room && line.chars().count() > 1 {
                    let n = (1..line.chars().count()).rev().find(|n| *n == 1 || self.text_width(&line.chars().take(*n).collect::<String>(), st) <= room).unwrap();
                    lines.push(line.chars().take(n).collect());
                    line = line.chars().skip(n).collect();
                }
            }
            lines.push(line);
        }
        lines
    }
    /// Straighten and clean a page that is one scanned picture. None if it isn't one.
    pub fn tidy_scan(&mut self, i: usize, o: &crate::tidy::Clean) -> Result<Option<f64>> {
        let (w, h) = self.page_size(i);
        let items = self.items(i)?;
        let pics: Vec<&Item> = items.iter().filter(|x| x.kind == ItemKind::Image).collect();
        let [it] = pics[..] else { return Ok(None) };
        if it.rect.w() * it.rect.h() < w * h * 0.7 || pics.len() != items.len() {
            return Ok(None);
        }
        // An OCR layer would no longer sit on its words.
        let o = crate::tidy::Clean { straighten: o.straighten && self.chars(i)?.is_empty(), ..*o };
        let mut img = self.picture(i, it, true)?;
        let dpi = img.width() as f64 / it.rect.w() * 72.;
        let turned = crate::tidy::clean(&mut img, dpi, &o);
        let big = Rect::new(-1e4, -1e4, 1e4, 1e4);
        self.surgery(i, &[big], |_, doc, page, runs| {
            let id = crate::surgery::picture(doc, &img, None)?;
            let name = format!("PwP{}", id.0);
            content::own_resource(doc, page.id, "XObject", &name, id)?;
            Ok(content::Changes { images: vec![(runs.pic(it.objs[0])?, content::Pic::Swap(name, Mat::new(1., 0., 0., 1., 0., 0.)))], ..Default::default() })
        })?;
        Ok(Some(turned))
    }
    fn reload(&self, _i: usize) -> Result<()> {
        self.close_pages();
        Ok(())
    }

    // ---------------------------------------------------------------- pages

    pub fn rotate(&self, pages: &[usize], quarter: i32) -> Result<()> {
        for i in pages {
            let p = self.page(*i)?;
            unsafe { FPDFPage_SetRotation(p, (FPDFPage_GetRotation(p) + quarter).rem_euclid(4)) };
        }
        self.close_pages();
        Ok(())
    }
    /// Mirror pages as displayed: left to right, or top to bottom.
    pub fn flip(&mut self, pages: &[usize], sideways: bool) -> Result<()> {
        let mut jobs = vec![];
        for i in pages {
            let (w, h) = self.page_size(*i);
            let m = self.view_matrix(*i)?;
            jobs.push((*i, m.then(&if sideways { Mat::new(-1., 0., 0., 1., w, 0.) } else { Mat::new(1., 0., 0., -1., 0., h) }).then(&m.inv())));
        }
        self.restructure(|doc| {
            let ids = doc.get_pages();
            for (i, f) in &jobs {
                content::mirror(doc, *ids.get(&(*i as u32 + 1)).ok_or_else(|| anyhow!("Page {} is missing.", i + 1))?, f)?;
            }
            doc.prune_objects();
            Ok(())
        })
    }
    pub fn delete_pages(&self, pages: &[usize]) -> Result<()> {
        let mut v = pages.to_vec();
        v.sort_unstable();
        v.dedup();
        if v.len() >= self.page_count() {
            bail!("A PDF needs at least one page.");
        }
        self.close_pages();
        self.reorder(|now| v.iter().rev().for_each(|i| { if *i < now.len() { now.remove(*i); } }));
        v.iter().rev().for_each(|i| unsafe { FPDFPage_Delete(self.doc, *i as c_int) });
        Ok(())
    }
    /// `dest` is the index the first moved page will have afterwards.
    pub fn move_pages(&self, pages: &[usize], dest: usize) -> Result<()> {
        self.close_pages();
        let v: Vec<c_int> = pages.iter().map(|p| *p as c_int).collect();
        if unsafe { FPDF_MovePages(self.doc, v.as_ptr(), v.len() as _, dest as c_int) } == 0 {
            bail!("Those pages could not be moved.");
        }
        self.reorder(|now| {
            let taken: Vec<_> = pages.iter().filter_map(|p| now.get(*p).copied()).collect();
            let mut gone: Vec<usize> = pages.to_vec();
            gone.sort_unstable();
            gone.dedup();
            gone.iter().rev().for_each(|p| { if *p < now.len() { now.remove(*p); } });
            let at = dest.min(now.len());
            now.splice(at..at, taken);
        });
        Ok(())
    }
    pub fn insert_blank(&self, at: usize, w: f64, h: f64) -> Result<()> {
        self.close_pages();
        let p = unsafe { FPDFPage_New(self.doc, at as c_int, w, h) };
        if p.is_null() {
            bail!("Could not add a page.");
        }
        self.reorder(|now| now.insert(at.min(now.len()), None));
        unsafe {
            FPDFPage_GenerateContent(p);
            FPDF_ClosePage(p)
        };
        Ok(())
    }
    pub fn import(&self, src: &Pdf, pages: &[usize], at: usize) -> Result<()> {
        self.close_pages();
        let v: Vec<c_int> = pages.iter().map(|p| *p as c_int).collect();
        if unsafe { FPDF_ImportPagesByIndex(self.doc, src.doc, v.as_ptr(), v.len() as _, at as c_int) } == 0 {
            bail!("Those pages could not be copied.");
        }
        self.reorder(|now| { let at = at.min(now.len()); now.splice(at..at, std::iter::repeat_n(None, v.len())); });
        Ok(())
    }
    /// Like `import` for all of `src`, but form fields, links, layers and (with a title)
    /// bookmarks survive.
    pub fn join(&mut self, src: &Pdf, at: usize, title: Option<&str>) -> Result<()> {
        src.form_blur();
        let other = lopdf::Document::load_mem(&src.save()?)?;
        let added = other.get_pages().len();
        self.restructure(|doc| {
            // Pagewright's own header and footer ranges move along with the pages after `at`.
            let n = doc.get_pages().len();
            let at = at.min(n);
            let now: Vec<Option<usize>> = (0..at).map(Some).chain(std::iter::repeat_n(None, added)).chain((at..n).map(Some)).collect();
            crate::tools::move_layer_pages(doc, n, &now)?;
            crate::merge::graft_pages(doc, other, at, title)?;
            doc.prune_objects();
            Ok(())
        })
    }
    pub fn extract(&self, pages: &[usize]) -> Result<Vec<u8>> {
        let mut sorted = pages.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        if self.has_form() && sorted.len() == pages.len() && !pages.is_empty() {
            let d = Pdf::load(Arc::new(self.save()?), None)?;
            let rest: Vec<usize> = (0..d.page_count()).filter(|i| sorted.binary_search(i).is_err()).collect();
            if !rest.is_empty() {
                d.delete_pages(&rest)?;
            }
            if sorted != pages {
                let order: Vec<usize> = pages.iter().map(|p| sorted.binary_search(p).unwrap()).collect();
                d.move_pages(&order, 0)?;
            }
            return crate::surgery::purge_deleted(&d.save()?);
        }
        let d = Pdf::new()?;
        if self.has_form() {
            // The same page twice: keep the answers as plain text.
            let mut c = Pdf::load(Arc::new(self.save()?), None)?;
            c.settle_form()?;
            d.import(&c, pages, 0)?;
            return d.save();
        }
        d.import(self, pages, 0)?;
        unsafe { FPDF_CopyViewerPreferences(d.doc, self.doc) };
        d.save()
    }
    /// Crop by margins measured on the displayed page, in points.
    pub fn crop(&self, i: usize, l: f64, t: f64, r: f64, b: f64) -> Result<()> {
        let (w, h) = self.page_size(i);
        if w - l - r < 10. || h - t - b < 10. {
            bail!("Those margins would leave nothing of page {}.", i + 1);
        }
        let c = self.view_matrix(i)?.inv().rect(&Rect::new(l, t, w - r, h - b));
        unsafe { FPDFPage_SetCropBox(self.page(i)?, c.x0 as f32, c.y0 as f32, c.x1 as f32, c.y1 as f32) };
        Ok(())
    }
    /// Burn annotations and form fields into the page.
    pub fn flatten(&mut self) -> Result<()> {
        // With the form layer on, PDFium draws answers that have no picture of their own yet.
        self.enable_form();
        for i in 0..self.page_count() {
            if unsafe { FPDFPage_Flatten(self.page(i)?, 0) } == 0 {
                bail!("Page {} could not be flattened.", i + 1);
            }
            self.close_pages();
        }
        Ok(())
    }
    /// Turn the drawing on pages by any angle, clockwise. `grow`: make the page big enough for all of it.
    pub fn tilt(&mut self, pages: &[usize], deg: f64, grow: bool) -> Result<()> {
        self.flatten()?;
        let mut jobs = vec![];
        for i in pages {
            let (w, h) = self.page_size(*i);
            let (s, c) = deg.to_radians().sin_cos();
            let m = self.view_matrix(*i)?;
            let f = Mat::new(c, s, -s, c, w / 2. - c * w / 2. + s * h / 2., h / 2. - s * w / 2. - c * h / 2.);
            jobs.push((*i, m.then(&f).then(&m.inv()), grow.then(|| m.inv().rect(&f.rect(&Rect::new(0., 0., w, h))))));
        }
        self.restructure(|doc| {
            let ids = doc.get_pages();
            for (i, f, size) in &jobs {
                let id = *ids.get(&(*i as u32 + 1)).ok_or_else(|| anyhow!("Page {} is missing.", i + 1))?;
                content::mirror(doc, id, f)?;
                if let Some(r) = size {
                    let d = doc.get_object_mut(id)?.as_dict_mut()?;
                    let b: Vec<lopdf::Object> = [r.x0, r.y0, r.x1, r.y1].iter().map(|v| lopdf::Object::Real(*v as f32)).collect();
                    [&b"CropBox"[..], b"TrimBox", b"BleedBox", b"ArtBox"].iter().for_each(|k| { d.remove(k); });
                    d.set("MediaBox", b.clone());
                    d.set("CropBox", b);
                }
            }
            Ok(())
        })
    }
    /// All pages on one big page, `across` in each row.
    pub fn one_page(&self, across: usize, gap: f64) -> Result<Vec<u8>> {
        let n = self.page_count();
        let sizes: Vec<(f64, f64)> = (0..n).map(|i| self.page_size(i)).collect();
        let rows: Vec<&[(f64, f64)]> = sizes.chunks(across.max(1)).collect();
        let wide = rows.iter().map(|r| r.iter().map(|s| s.0).sum::<f64>() + gap * (r.len() - 1) as f64).fold(0., f64::max);
        let tall = rows.iter().map(|r| r.iter().map(|s| s.1).fold(0., f64::max)).sum::<f64>() + gap * (rows.len() - 1) as f64;
        // No PDF page may be longer than 200 inches.
        let z = (14400. / wide.max(tall)).min(1.);
        let out = Pdf::new()?;
        out.insert_blank(0, wide * z, tall * z)?;
        let p = out.page(0)?;
        let (mut i, mut y) = (0, 0.);
        for r in rows {
            let high = r.iter().map(|s| s.1).fold(0., f64::max);
            let full = r.iter().map(|s| s.0).sum::<f64>() + gap * (r.len() - 1) as f64;
            let mut x = if across == 1 { (wide - full) / 2. } else { 0. };
            for s in r {
                unsafe {
                    let f = FPDF_NewXObjectFromPage(out.doc, self.doc, i as c_int);
                    if f.is_null() {
                        bail!("Page {} could not be added.", i + 1);
                    }
                    let o = FPDF_NewFormObjectFromXObject(f);
                    FPDFPageObj_Transform(o, z, 0., 0., z, x * z, (tall - y - s.1) * z);
                    FPDFPage_InsertObject(p, o);
                    FPDF_CloseXObject(f);
                }
                x += s.0 + gap;
                i += 1;
            }
            y += high + gap;
        }
        out.commit(p)?;
        out.close_pages();
        out.save()
    }
    /// Put recognized words behind a scan, invisible but searchable.
    pub fn add_words(&mut self, words: &[crate::more::Word]) -> Result<()> {
        let mut pages: Vec<usize> = words.iter().map(|w| w.page).collect();
        pages.dedup();
        self.layered(&pages, false, |_, l, k, i, inv| {
            let p = l.page(k)?;
            for w in words.iter().filter(|w| w.page == i && !w.text.trim().is_empty()) {
                let [x0, y0, x1, y1] = w.area;
                let st = Style { size: (y1 - y0).max(1.), ..Default::default() };
                // A letter no font has must not stop the rest.
                let (Ok(o), wide) = (l.new_text(&w.text, &st, &Mat::new(1., 0., 0., 1., 0., 0.)), l.text_width(&w.text, &st) / st.size) else { continue };
                let m = Mat::new((x1 - x0) / wide.max(0.01), 0., 0., -(y1 - y0), x0, y1 - (y1 - y0) * 0.12).then(inv);
                set_matrix(o, &m);
                unsafe {
                    FPDFTextObj_SetTextRenderMode(o, 3);
                    FPDFPage_InsertObject(p, o);
                }
            }
            l.commit(p)
        })
    }
    /// Several pages per sheet, or a fold-in-half booklet.
    pub fn n_up(&self, across: usize, down: usize, sheet: (f64, f64)) -> Result<Vec<u8>> {
        let d = unsafe { FPDF_ImportNPagesToOne(self.doc, sheet.0 as f32, sheet.1 as f32, across, down) };
        if d.is_null() {
            bail!("Those pages could not be combined.");
        }
        Self::wrap(d, Arc::new(vec![])).save()
    }
    /// Scale every page to fit a new page size, centred.
    /// New paper for these pages. `lie`: Some(true) for landscape, None to keep each page's direction.
    pub fn resize_pages(&mut self, pages: &[usize], w: f64, h: f64, lie: Option<bool>, fit: content::Fit) -> Result<()> {
        if !(20. ..=14400.).contains(&w) || !(20. ..=14400.).contains(&h) {
            bail!("Pages can be between 0.3 and 200 inches (7 mm to 5 m) on a side.");
        }
        let sizes: Vec<(f64, f64)> = pages.iter().map(|i| self.page_size(*i)).collect();
        self.restructure(|doc| {
            let ids = doc.get_pages();
            for (k, (i, s)) in pages.iter().zip(&sizes).enumerate() {
                crate::busy::at(k as f64 / pages.len() as f64);
                let wide = lie.unwrap_or(s.0 > s.1);
                let to = if wide { (w.max(h), w.min(h)) } else { (w.min(h), w.max(h)) };
                content::resize(doc, ids[&(*i as u32 + 1)], to, fit).map_err(|e| anyhow!("Page {}: {e}", i + 1))?;
            }
            Ok(())
        })
    }
    /// Copying pages between files leaves the form machinery behind, so burn answers in first.
    pub fn settle_form(&mut self) -> Result<bool> {
        if !self.has_form() {
            return Ok(false);
        }
        self.flatten()?;
        Ok(true)
    }
    /// Lay the first page of each `src` over the matching page, stretched to fit.
    pub fn overlay(&mut self, list: &[(usize, Pdf)]) -> Result<()> {
        let pages: Vec<usize> = list.iter().map(|l| l.0).collect();
        self.layered(&pages, false, |me, l, k, i, inv| {
            let src = &list[k].1;
            let ((w, h), (sw, sh)) = (me.page_size(i), src.page_size(0));
            unsafe {
                let x = FPDF_NewXObjectFromPage(l.doc, src.doc, 0);
                if x.is_null() {
                    bail!("Could not combine pages.");
                }
                let o = FPDF_NewFormObjectFromXObject(x);
                let m = Mat::new(w / sw, 0., 0., -h / sh, 0., h).then(inv);
                FPDFPageObj_Transform(o, m.a, m.b, m.c, m.d, m.e, m.f);
                let r = l.insert(k, o);
                FPDF_CloseXObject(x);
                r
            }
        })
    }

    // ---------------------------------------------------------------- navigation

    pub fn outline(&self) -> Vec<Outline> {
        fn walk(d: H, b: H, depth: usize, out: &mut Vec<Outline>) {
            let mut c = unsafe { FPDFBookmark_GetFirstChild(d, b) };
            while !c.is_null() && out.len() < 5000 && depth < 12 {
                unsafe {
                    let mut t = vec![0u16; 512];
                    FPDFBookmark_GetTitle(c, t.as_mut_ptr() as _, 1024);
                    let mut dest = FPDFBookmark_GetDest(d, c);
                    if dest.is_null() {
                        let a = FPDFBookmark_GetAction(c);
                        if !a.is_null() {
                            dest = FPDFAction_GetDest(d, a);
                        }
                    }
                    let page = if dest.is_null() { -1 } else { FPDFDest_GetDestPageIndex(d, dest) };
                    out.push(Outline { title: from_wide(&t), page: usize::try_from(page).ok(), depth });
                }
                walk(d, c, depth + 1, out);
                c = unsafe { FPDFBookmark_GetNextSibling(d, c) };
            }
        }
        let mut v = vec![];
        walk(self.doc, null_mut(), 0, &mut v);
        v
    }
    pub fn link_at(&self, i: usize, at: Pt) -> Option<LinkTarget> {
        let q = self.view_matrix(i).ok()?.inv().apply(at);
        let p = self.page(i).ok()?;
        unsafe {
            let l = FPDFLink_GetLinkAtPoint(p, q.x, q.y);
            if l.is_null() {
                return None;
            }
            let a = FPDFLink_GetAction(l);
            let mut dest = FPDFLink_GetDest(self.doc, l);
            if dest.is_null() && !a.is_null() {
                dest = FPDFAction_GetDest(self.doc, a);
            }
            if !dest.is_null() {
                return usize::try_from(FPDFDest_GetDestPageIndex(self.doc, dest)).ok().map(LinkTarget::Page);
            }
            if a.is_null() {
                return None;
            }
            let mut b = vec![0u8; 4096];
            let n = FPDFAction_GetURIPath(self.doc, a, b.as_mut_ptr() as _, 4096) as usize;
            let s = String::from_utf8_lossy(&b[..n.min(4096).saturating_sub(1)]).to_string();
            let ok = ["http://", "https://", "mailto:"].iter().any(|x| s.to_lowercase().starts_with(x));
            ok.then_some(LinkTarget::Url(s))
        }
    }

    // ---------------------------------------------------------------- forms

    pub fn has_form(&self) -> bool {
        unsafe { FPDF_GetFormType(self.doc) > 0 }
    }
    pub fn enable_form(&mut self) {
        if self.form.is_some() || !self.has_form() {
            return;
        }
        self.close_pages();
        let mut info = Box::new(FormFillInfo {
            version: 1,
            release: None,
            invalidate: ff_invalidate,
            output_selected: None,
            set_cursor: ff_cursor,
            set_timer: ff_timer,
            kill_timer: ff_kill,
            local_time: ff_time,
            on_change: Some(ff_change),
            get_page: ff_page,
            get_current_page: ff_cur,
            get_rotation: ff_rot,
            named_action: ff_named,
            text_focus: None,
            uri_action: None,
            goto_action: None,
            js: null_mut(),
            tail: [null_mut(); 24],
            changed: false,
            dirty_view: false,
            pages: &*self.pages,
        });
        let h = unsafe { FPDFDOC_InitFormFillEnvironment(self.doc, &mut *info) };
        if !h.is_null() {
            unsafe { FPDF_SetFormFieldHighlightColor(h, 0, 0xFFB89D) };
            self.form = Some(Form { h, info });
        }
    }
    pub fn field_at(&self, i: usize, at: Pt) -> bool {
        let (Some(f), Ok(m), Ok(p)) = (&self.form, self.view_matrix(i), self.page(i)) else { return false };
        let q = m.inv().apply(at);
        unsafe { FPDFPage_HasFormFieldAtPoint(f.h, p, q.x, q.y) >= 0 }
    }
    /// Over the open list of a dropdown that has the focus, which hangs outside its box.
    pub fn over_open_list(&self, i: usize, at: Pt) -> bool {
        let (Some(f), Ok(m)) = (&self.form, self.view_matrix(i)) else { return false };
        let (mut page, mut a) = (-1, null_mut());
        unsafe {
            if FORM_GetFocusedAnnot(f.h, &mut page, &mut a) == 0 || a.is_null() { return false; }
            let mut r = RectF::default();
            let ok = page as usize == i && FPDFAnnot_GetFormFieldType(f.h, a) == 4 && FPDFAnnot_GetRect(a, &mut r) != 0;
            FPDFPage_CloseAnnot(a);
            if !ok { return false; }
            let q = m.inv().apply(at);
            let (x0, x1) = (r.left.min(r.right) as f64, r.left.max(r.right) as f64);
            q.x >= x0 - 2. && q.x <= x1 + 2.
        }
    }
    /// what: 0 move, 1 press, 2 release
    pub fn form_mouse(&self, i: usize, at: Pt, what: u8) {
        let (Some(f), Ok(m), Ok(p)) = (&self.form, self.view_matrix(i), self.page(i)) else { return };
        let q = m.inv().apply(at);
        unsafe {
            match what {
                0 => FORM_OnMouseMove(f.h, p, 0, q.x, q.y),
                1 => FORM_OnLButtonDown(f.h, p, 0, q.x, q.y),
                _ => FORM_OnLButtonUp(f.h, p, 0, q.x, q.y),
            };
        }
    }
    pub fn form_text(&self, i: usize, t: &str) {
        if let (Some(f), Ok(p)) = (&self.form, self.page(i)) {
            for u in t.encode_utf16() {
                unsafe { FORM_OnChar(f.h, p, u as c_int, 0) };
            }
        }
    }
    /// Windows virtual key code. Modifiers: 1 shift, 2 ctrl.
    pub fn form_key(&self, i: usize, vk: i32, mods: i32) {
        if let (Some(f), Ok(p)) = (&self.form, self.page(i)) {
            unsafe {
                FORM_OnKeyDown(f.h, p, vk, mods);
                if matches!(vk, 8 | 9 | 13 | 27) {
                    FORM_OnChar(f.h, p, vk, mods);
                }
            }
        }
    }
    pub fn form_select_all(&self, i: usize) {
        if let (Some(f), Ok(p)) = (&self.form, self.page(i)) {
            unsafe { FORM_SelectAllText(f.h, p) };
        }
    }
    pub fn form_paste(&self, i: usize, t: &str) {
        if let (Some(f), Ok(p)) = (&self.form, self.page(i)) {
            let w = wide(t);
            unsafe { FORM_ReplaceSelection(f.h, p, w.as_ptr()) };
        }
    }
    pub fn form_blur(&self) {
        if let Some(f) = &self.form {
            unsafe { FORM_ForceToKillFocus(f.h) };
        }
    }
    /// Update calculated fields, keeping the cursor in the box it is in.
    pub fn form_recalc(&mut self, last: &mut crate::structure::Values, press: Option<(String, String)>) -> Result<(bool, Vec<String>)> {
        let Some(f) = &self.form else { return Ok((false, vec![])) };
        let (mut page, mut a) = (-1, null_mut());
        let mut at = None;
        unsafe {
            if FORM_GetFocusedAnnot(f.h, &mut page, &mut a) != 0 && !a.is_null() {
                at = self.page(page as usize).ok().map(|p| (page as usize, FPDFPage_GetAnnotIndex(p, a)));
                FPDFPage_CloseAnnot(a);
            }
        }
        let mut doc = lopdf::Document::load_mem(&self.save()?)?;
        let (changed, said) = crate::structure::recalc(&mut doc, last, press)?;
        if !changed {
            return Ok((false, said));
        }
        let mut v = vec![];
        doc.save_to(&mut v)?;
        self.swap(v)?;
        if let (Some((p, k)), Some(f)) = (at, &self.form) {
            unsafe {
                let a = FPDFPage_GetAnnot(self.page(p)?, k);
                if !a.is_null() {
                    FORM_SetFocusedAnnot(f.h, a);
                    FPDFPage_CloseAnnot(a);
                }
            }
        }
        Ok((true, said))
    }
    /// (value changed, needs repaint) since the last call.
    pub fn form_poll(&mut self) -> (bool, bool) {
        match &mut self.form {
            Some(f) => (std::mem::take(&mut f.info.changed), std::mem::take(&mut f.info.dirty_view)),
            None => (false, false),
        }
    }
}

impl Drop for Pdf {
    fn drop(&mut self) {
        self.close_pages();
        unsafe {
            for f in self.fonts.borrow().values() {
                FPDFFont_Close(*f);
            }
            if let Some(f) = self.form.take() {
                FPDFDOC_ExitFormFillEnvironment(f.h);
            }
            FPDF_CloseDocument(self.doc);
        }
    }
}

pub fn find_in(chars: &[Ch], what: &str) -> Vec<(usize, usize)> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let need: Vec<char> = what.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(low).collect();
    if need.is_empty() {
        return vec![];
    }
    let mut hay: Vec<(char, usize)> = vec![];
    for (i, c) in chars.iter().enumerate() {
        if c.c.is_whitespace() {
            if hay.last().is_some_and(|h| h.0 != ' ') {
                hay.push((' ', i));
            }
        } else if !c.c.is_control() {
            hay.push((low(c.c), i));
        }
    }
    let mut v = vec![];
    let mut k = 0;
    while k + need.len() <= hay.len() {
        if hay[k..k + need.len()].iter().map(|h| h.0).eq(need.iter().copied()) {
            let (a, b) = (hay[k].1, hay[k + need.len() - 1].1);
            v.push((a, b + 1 - a));
            k += need.len();
        } else {
            k += 1;
        }
    }
    v
}

/// Fails early, before anything is changed, if no font can draw this.
fn check_chars(t: &str) -> Result<()> {
    for l in t.lines().filter(|l| l.chars().any(script::complex)) {
        script::shape(l, &Style::default())?;
    }
    Ok(())
}
fn font_width(f: H, t: &str) -> f64 {
    t.chars()
        .map(|c| {
            let mut w = 0f32;
            unsafe { FPDFFont_GetGlyphWidth(f, c as u32, 1.0, &mut w) };
            w as f64
        })
        .sum()
}
fn font_name(f: H) -> String {
    let mut b = [0 as c_char; 256];
    unsafe {
        if f.is_null() || FPDFFont_GetBaseFontName(f, b.as_mut_ptr(), 256) == 0 {
            return String::new();
        }
        b[255] = 0;
        std::ffi::CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    }
}
fn obj_text(o: H, tp: H) -> String {
    unsafe {
        let n = FPDFTextObj_GetText(o, tp, null_mut(), 0) as usize;
        let mut b = vec![0u16; n / 2 + 1];
        FPDFTextObj_GetText(o, tp, b.as_mut_ptr(), n as _);
        from_wide(&b)
    }
}
fn obj_matrix(o: H) -> Mat {
    let mut m = MatrixF::default();
    unsafe { FPDFPageObj_GetMatrix(o, &mut m) };
    Mat::new(m.a as f64, m.b as f64, m.c as f64, m.d as f64, m.e as f64, m.f as f64)
}
fn set_matrix(o: H, m: &Mat) {
    let m = MatrixF { a: m.a as f32, b: m.b as f32, c: m.c as f32, d: m.d as f32, e: m.e as f32, f: m.f as f32 };
    unsafe { FPDFPageObj_SetMatrix(o, &m) };
}
fn set_rect(a: H, r: &Rect) {
    let r = RectF { left: r.x0 as f32, bottom: r.y0 as f32, right: r.x1 as f32, top: r.y1 as f32 };
    unsafe { FPDFAnnot_SetRect(a, &r) };
}
fn set_string(a: H, k: &str, v: &str) {
    let (k, v) = (CString::new(k).unwrap(), wide(v));
    unsafe { FPDFAnnot_SetStringValue(a, k.as_ptr(), v.as_ptr()) };
}
fn append_all(a: H, objs: Vec<H>) -> Result<()> {
    for o in objs {
        if unsafe { FPDFAnnot_AppendObject(a, o) } == 0 {
            bail!("Could not draw that here.");
        }
    }
    Ok(())
}
fn obj_style(o: H, m: &Mat) -> (Style, String) {
    unsafe {
        let f = FPDFTextObj_GetFont(o);
        let name = font_name(f);
        let low = name.to_lowercase();
        let flags = FPDFFont_GetFlags(f).max(0);
        let has = |l: &[&str]| l.iter().any(|x| low.contains(x));
        let family = if flags & 1 != 0 || has(&["mono", "courier", "consol", "code"]) {
            Family::Mono
        } else if !has(&["sans", "arial", "helvet", "calibri", "carlito", "verdana", "inter"])
            && (flags & 2 != 0 || has(&["times", "serif", "georgia", "roman", "garamond", "cambria", "cmr", "cmb", "minion", "palat", "book", "gelasio", "caslon", "baskerville", "didot", "bodoni", "century", "charter", "merriweather", "lora", "playfair", "crimson", "tinos", "termes", "pagella", "bonum", "schola", "sfrm", "nimbusrom", "stix", "constantia", "antiqua", "utopia", "sabon", "bembo", "caladea"]))
        {
            Family::Serif
        } else {
            Family::Sans
        };
        // If the same font is installed, new letters can match exactly.
        let family = if FPDFFont_GetIsEmbedded(f) == 1 { crate::fonts::matching(&name).unwrap_or(family) } else { family };
        let mut size = 0f32;
        FPDFTextObj_GetFontSize(o, &mut size);
        let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
        FPDFPageObj_GetFillColor(o, &mut r, &mut g, &mut b, &mut a);
        let st = Style {
            family,
            bold: has(&["bold", "black", "heavy", "cmbx"]) || FPDFFont_GetWeight(f) >= 600,
            italic: flags & 64 != 0 || has(&["italic", "oblique", "cmti"]),
            size: size as f64 * m.c.hypot(m.d),
            color: [r as u8, g as u8, b as u8],
        };
        (st, name)
    }
}
/// Does `b` continue the line that `a` is on? With `same_style`, only if it also looks the same.
fn joins(a: &Item, b: &Item, same_style: bool) -> bool {
    let (ItemKind::Text { style: s, font: f, text: ta }, ItemKind::Text { style: t, font: g, text: tb }) = (&a.kind, &b.kind) else { return false };
    if same_style && (f != g || s.color != t.color || (s.size - t.size).abs() > 0.1) {
        return false;
    }
    let sz = s.size.max(t.size).max(1.0);
    if a.dir.0 < 0.99 || b.dir.0 < 0.99 {
        return false;
    }
    let gap = b.rect.x0 - a.rect.x1;
    // A trailing or leading space explains part of the gap.
    let slack = if ta.ends_with(' ') || tb.starts_with(' ') { 0.4 } else { 0.0 };
    (a.baseline.y - b.baseline.y).abs() < sz * 0.15 && gap > -0.35 * sz && gap < (0.9 + slack) * sz
}
fn merge_into(a: &mut Item, b: Item) {
    let gap = b.rect.x0 - a.rect.x1;
    let (ItemKind::Text { text, style, .. }, ItemKind::Text { text: t2, .. }) = (&mut a.kind, b.kind) else { return };
    if gap > style.size * 0.14 && !text.ends_with(' ') && !t2.starts_with(' ') {
        text.push(' ');
    }
    text.push_str(&t2);
    a.rect = a.rect.union(&b.rect);
    a.objs.extend(b.objs);
}
unsafe fn bitmap_rgba(b: H) -> Result<RgbaImage> {
    let (w, h, st) = (FPDFBitmap_GetWidth(b) as usize, FPDFBitmap_GetHeight(b) as usize, FPDFBitmap_GetStride(b) as usize);
    let d = std::slice::from_raw_parts(FPDFBitmap_GetBuffer(b) as *const u8, st * h);
    let f = FPDFBitmap_GetFormat(b);
    let n = match f {
        1 => 1,
        2 => 3,
        3..=5 => 4,
        _ => bail!("Unsupported picture format."),
    };
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for px in d[y * st..y * st + w * n].chunks_exact(n) {
            match n {
                1 => out.extend([px[0], px[0], px[0], 255]),
                3 => out.extend([px[2], px[1], px[0], 255]),
                _ => out.extend([px[2], px[1], px[0], if f == 3 { 255 } else { px[3] }]),
            }
        }
    }
    RgbaImage::from_raw(w as u32, h as u32, out).ok_or_else(|| anyhow!("Unreadable picture."))
}
