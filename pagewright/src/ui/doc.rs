//! One open document: page canvas, selection, editing gestures, undo.
use super::theme;
use crate::engine::*;
use crate::geom::*;
use crate::structure::{Field, TextBox};
use crate::surgery;
use anyhow::Result;
use egui::{pos2, vec2, Color32, CursorIcon, Event, Key, Pos2, Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2};
use image::RgbaImage;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Select,
    Edit,
    AddText,
    Image,
    Highlight,
    Underline,
    Strike,
    Pen,
    Marker,
    Box,
    Ellipse,
    Line,
    Arrow,
    Note,
    Sign,
    Stamp,
    Redact,
    Link,
    Crop,
    Measure,
    Snapshot,
    Field(Field),
    TextBox,
    /// Drag from what it points at to where the words go
    Callout,
    /// Crop the picture held in `DocView::pic`
    PicCrop,
    /// Drag a box for a certificate signature
    Certify,
    Poly,
    Cloud,
    /// Change lines and shapes already in the page
    Shapes,
}
impl Mode {
    /// Drags out a box (or a line, for Measure) that is not itself drawn on the page.
    pub fn marks(self) -> bool {
        matches!(self, Mode::Redact | Mode::Link | Mode::Crop | Mode::Measure | Mode::Snapshot | Mode::Field(_) | Mode::TextBox | Mode::Callout | Mode::PicCrop | Mode::Certify)
    }
    pub fn markup(self) -> Option<i32> {
        match self {
            Mode::Highlight => Some(AN_HIGHLIGHT),
            Mode::Underline => Some(AN_UNDERLINE),
            Mode::Strike => Some(AN_STRIKE),
            _ => None,
        }
    }
    pub fn draws(self) -> bool {
        matches!(self, Mode::Pen | Mode::Marker | Mode::Box | Mode::Ellipse | Mode::Line | Mode::Arrow | Mode::Poly | Mode::Cloud)
    }
}

pub struct Armed {
    pub img: RgbaImage,
    pub jpeg: Option<Vec<u8>>,
    pub tex: TextureHandle,
}
pub struct Pens {
    pub ink: Rgb,
    pub light: Rgb,
    pub width: f64,
    pub fill: bool,
    /// Edit whole paragraphs rather than single lines
    pub paragraphs: bool,
    pub text: Style,
    pub stamp: String,
    /// A picture stamp, when one is chosen
    pub stamp_pic: Option<Armed>,
    /// Measure areas instead of distances
    pub area: bool,
    /// What one inch on paper stands for
    pub scale: f64,
    pub unit: String,
    pub image: Option<Armed>,
    pub signature: Option<Armed>,
}

pub enum Act {
    Say(String),
    Fail(String),
    Note { page: usize, index: Option<usize>, at: Pt, text: String },
    NeedSignature,
    NeedImage,
    Url(String),
    Link(usize, Rect),
    Crop(usize, Rect),
    Field(usize, Rect, Field),
    /// Page, number when it exists already, area, what it points at, words
    Words(usize, Option<usize>, Box<TextBox>),
    Pages(PageJob),
    /// Files pasted from a file manager, to go in before this page
    Files(Vec<std::path::PathBuf>, usize),
    /// Open a video, sound or 3D file in the computer's own player
    Play(String, Vec<u8>),
    Certify(crate::cert::Spot),
    Done,
}
/// What a file manager puts on the clipboard: a path or file:// address on each line
pub fn pasted_files(t: &str) -> Option<Vec<std::path::PathBuf>> {
    let mut out = vec![];
    for l in t.lines().map(str::trim).filter(|l| !l.is_empty() && *l != "copy") {
        let p = match l.strip_prefix("file://") {
            Some(u) => {
                let (b, mut v, mut i) = (u.as_bytes(), vec![], 0);
                while i < b.len() {
                    match u.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        Some(c) => { v.push(c); i += 3; }
                        None => { v.push(b[i]); i += 1; }
                    }
                }
                let s = String::from_utf8(v).ok()?;
                std::path::PathBuf::from(if cfg!(windows) { s.trim_start_matches('/') } else { &s })
            }
            None => l.trim_matches('"').into(),
        };
        let e = p.extension()?.to_string_lossy().to_lowercase();
        let known = e == "pdf" || crate::tools::OFFICE_EXT.contains(&e.as_str()) || crate::tools::IMG_EXT.contains(&e.as_str());
        if !known || !p.is_absolute() || !p.is_file() { return None; }
        out.push(p);
    }
    (!out.is_empty()).then_some(out)
}
/// From the thumbnails' right-click menu, for the picked pages
#[derive(Clone, Copy, PartialEq)]
pub enum PageJob {
    Copy,
    Cut,
    /// Into this position
    Paste(usize),
    Duplicate,
    Delete,
    Turn(i32),
    /// Left to right, or top to bottom
    Flip(bool),
    Print,
    /// Into a PDF of their own
    Save,
}

#[derive(Clone)]
pub enum Sel {
    /// page, page object, box
    Shape(usize, usize, Rect),
    Item(usize, Item),
    Annot(usize, Annot),
}
impl Sel {
    fn rect(&self) -> Rect {
        match self {
            Sel::Shape(_, _, r) => *r,
            Sel::Item(_, i) => i.rect,
            Sel::Annot(_, a) => a.rect,
        }
    }
    fn page(&self) -> usize {
        match self {
            Sel::Item(p, _) | Sel::Annot(p, _) | Sel::Shape(p, ..) => *p,
        }
    }
}
enum Drag {
    Text,
    Shape(usize, Vec<Pt>),
    Move(Pt, Pt),
    /// fixed corner, current corner
    Size(Pt, Pt),
    Form(usize),
}
pub struct Typing {
    pub page: usize,
    pub item: Option<Item>,
    pub para: Option<Para>,
    pub at: Pt,
    pub buf: String,
    pub style: Style,
    pub align: Option<Align>,
    pub spacing: f64,
    fresh: bool,
}
#[derive(PartialEq, Clone, Copy)]
pub enum Fit {
    Width,
    Page,
    Free,
}
#[derive(PartialEq, Clone, Copy)]
pub enum Side {
    None,
    Pages,
    Outline,
    Comments,
}
#[derive(PartialEq, Clone, Copy)]
pub enum Paper {
    White,
    Sepia,
    Night,
}
impl Paper {
    fn tint(self, p: [u8; 3]) -> [u8; 3] {
        match self {
            Paper::White => p,
            Paper::Sepia => [p[0], (p[1] as u32 * 240 / 255) as u8, (p[2] as u32 * 216 / 255) as u8],
            // Softer than pure black on white reversed
            Paper::Night => p.map(|c| 28 + ((255 - c) as u32 * 200 / 255) as u8),
        }
    }
}
#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub focus: bool,
    pub text: String,
    pub with: String,
    ran: String,
    /// Show the first match from this page on
    pub start: usize,
    next_page: usize,
    pub hits: Vec<(usize, usize, usize)>,
    pub at: usize,
}
/// A header, page numbers or a watermark being tried out.
#[derive(Default)]
pub struct Ghost {
    pub labels: Vec<(usize, Label)>,
    /// The document without the layer that is about to be replaced
    pub base: Option<Pdf>,
    pub tex: HashMap<usize, (f64, TextureHandle)>,
    /// Goes under the page's own ink
    pub behind: bool,
}
struct Tex {
    t: TextureHandle,
    scale: f64,
}

pub struct DocView {
    pub id: u64,
    pub pdf: Pdf,
    pub path: Option<PathBuf>,
    pub title: String,
    pub password: Option<String>,
    pub read_only: bool,
    pub dirty: bool,
    /// Kept open so the file can't be deleted while it is being worked on (Windows; Linux can't stop it)
    pub hold: Option<std::fs::File>,
    /// The file was deleted or moved away from its folder
    pub gone: bool,
    pub sizes: Vec<(f64, f64)>,
    /// Pixels per point when last drawn
    drawn_at: f32,
    /// Different for every state of the document
    version: usize,
    past: crate::history::Store,
    undo: Vec<crate::history::Version>,
    redo: Vec<crate::history::Version>,
    cur: Arc<Vec<u8>>,
    purge: bool,
    form_changed: bool,
    pub zoom: f32,
    pub fit: Fit,
    offset: Vec2,
    jump: Option<Vec2>,
    pub page: usize,
    goto: Option<(usize, f64)>,
    tex: HashMap<usize, Tex>,
    stale: BTreeSet<usize>,
    zoomed_at: f64,
    thumbs: HashMap<usize, TextureHandle>,
    chars: HashMap<usize, Rc<Vec<Ch>>>,
    items: HashMap<usize, Rc<Vec<Item>>>,
    annots: HashMap<usize, Rc<Vec<Annot>>>,
    pub text_sel: Option<(usize, usize, usize)>,
    pub sel: Option<Sel>,
    drag: Option<Drag>,
    pub typing: Option<Typing>,
    pub redactions: BTreeMap<usize, Vec<Rect>>,
    pub search: Search,
    pub picked: BTreeSet<usize>,
    pub page_drag: Option<usize>,
    /// The thumbnails were used last, so Delete means the picked pages
    pub on_thumbs: bool,
    /// Pages the last redaction had to turn into pictures
    pub hard: usize,
    /// Longer paragraphs move what is below them
    pub push_down: bool,
    /// Corners of an area being measured, and whether it is finished
    pub poly: Option<(usize, Vec<Pt>, bool)>,
    /// Set when a date field was clicked
    pub ask_date: bool,
    /// Width of a thumbnail in the sidebar
    pub thumb: f32,
    /// What the form's fields held when last worked out
    answers: crate::structure::Values,
    /// A form button's name and script, waiting to run
    press: Option<(String, String)>,
    /// Messages from the form's scripts
    pub said: Vec<String>,
    top: (usize, f64),
    led: (usize, f64),
    /// How many copied pages are waiting to be pasted
    pub pasteable: usize,
    /// The words put on the clipboard along with those pages
    pub paste_tag: String,
    /// Number of pages from another PDF being dragged in
    pub guests: usize,
    pub ghost: Option<Ghost>,
    /// The picture being cropped
    pub pic: Option<(usize, Item)>,
    /// Whether answers need adding up; None until looked at
    calc: Option<bool>,
    /// Where files from another program are being held over the window
    pub file_over: Option<Pos2>,
    /// The thumbnail area, and each visible thumbnail's box, from the last frame
    pub thumb_area: Option<(egui::Rect, bool)>,
    /// A page the page pictures should bring into view, and how they were last scrolled (side, grid).
    thumb_follow: Option<usize>,
    thumb_seen: [(f32, f32); 2],
    grid_cols: usize,
    /// Arrow-key scrolling still to hand to the page view.
    nudge: f32,
    thumb_boxes: Vec<(usize, egui::Rect)>,
    pub side: Side,
    pub outline: Vec<Outline>,
    pub grid: bool,
    /// False while a dialog is open, so keys meant for it never reach the page.
    pub keys_on: bool,
    pub two_up: bool,
    pub paper: Paper,
    pub present: bool,
    pub signed: bool,
    measure: Option<(usize, Pt, Pt)>,
    paras: HashMap<usize, Rc<Vec<Para>>>,
    pub comments: Vec<(usize, Annot)>,
    comments_at: usize,
    form_page: Option<usize>,
}

fn next_version() -> usize {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
const GAP: f32 = 16.0;
const PX: f32 = 96.0 / 72.0;
const UNDO_BYTES: usize = 200 << 20;

impl DocView {
    pub fn new(id: u64, data: Arc<Vec<u8>>, path: Option<PathBuf>, password: Option<String>) -> Result<DocView> {
        let signed = data.windows(10).any(|w| w == b"/ByteRange");
        let first = Pdf::load(data, password.as_deref())?;
        let read_only = first.restricted();
        let encrypted = first.is_encrypted();
        let mut pdf = if encrypted && !read_only { Pdf::load(Arc::new(first.save()?), None)? } else { first };
        pdf.enable_form();
        let cur = pdf.raw().clone();
        let title = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or("Untitled.pdf".into());
        let outline = pdf.outline();
        let mut d = DocView {
            id, pdf, path, title, read_only, dirty: false, hold: None, gone: false, sizes: vec![], drawn_at: 0., version: next_version(), past: Default::default(), undo: vec![], redo: vec![], cur, purge: false, form_changed: false, zoom: 1.0, fit: Fit::Width,
            password: password.filter(|_| encrypted),
            offset: Vec2::ZERO, jump: None, page: 0, goto: None, tex: HashMap::new(), stale: BTreeSet::new(), zoomed_at: 0., thumbs: HashMap::new(), chars: HashMap::new(),
            items: HashMap::new(), annots: HashMap::new(), text_sel: None, sel: None, drag: None, typing: None, redactions: BTreeMap::new(), search: Search::default(),
            paste_tag: String::new(), picked: BTreeSet::new(), page_drag: None, on_thumbs: false, hard: 0, push_down: true, poly: None, ask_date: false, thumb: 128., answers: Default::default(), press: None, said: vec![], top: (0, 0.), led: (0, 0.), pasteable: 0, guests: 0, ghost: None, pic: None, calc: None, file_over: None, thumb_area: None, thumb_follow: None, thumb_seen: [(0., 0.); 2], grid_cols: 1, nudge: 0., thumb_boxes: vec![], side: Side::Pages, outline, grid: false, keys_on: true, form_page: None, two_up: false, paper: Paper::White, present: false, signed, measure: None, paras: HashMap::new(), comments: vec![], comments_at: 0,
        };
        d.measure();
        Ok(d)
    }
    fn measure(&mut self) {
        self.sizes = (0..self.pdf.page_count()).map(|i| self.pdf.page_size(i)).collect();
        self.page = self.page.min(self.sizes.len().saturating_sub(1));
    }
    fn refresh(&mut self, page: Option<usize>) {
        self.measure();
        self.sel = None;
        self.text_sel = None;
        self.search.ran.clear();
        self.measure = None;
        self.poly = None;
        self.comments.clear();
        self.comments_at = 0;
        match page {
            Some(p) => {
                self.stale.insert(p);
                self.thumbs.remove(&p);
                self.chars.remove(&p);
                self.items.remove(&p);
                self.paras.remove(&p);
                self.annots.remove(&p);
            }
            None => {
                self.tex.clear();
                self.thumbs.clear();
                self.chars.clear();
                self.items.clear();
                self.paras.clear();
                self.annots.clear();
                self.picked.retain(|p| *p < self.sizes.len());
            }
        }
    }
    fn push(&mut self, new: Arc<Vec<u8>>) {
        let old = std::mem::replace(&mut self.cur, new);
        self.version = next_version();
        self.redo.clear();
        self.undo.push(self.past.keep(&old));
        while self.undo.len() > 100 || (self.undo.len() > 1 && crate::history::size(self.undo.iter()) > UNDO_BYTES) {
            self.undo.remove(0);
        }
        self.dirty = true;
        if old.len() > 2 << 20 {
            drop(old);
            crate::history::give_back();
        }
    }
    /// Form typing is handled inside PDFium; fold it into our own history.
    pub fn settle(&mut self) {
        self.pdf.form_blur();
        let (c, _) = self.pdf.form_poll();
        if c || self.form_changed {
            self.form_changed = false;
            self.add_up();
            if let Ok(v) = self.pdf.save() {
                self.push(Arc::new(v));
            }
        }
        if let Some(p) = self.form_page.take() {
            self.stale.insert(p);
            self.thumbs.remove(&p);
        }
    }
    /// Bring calculated form fields up to date.
    fn add_up(&mut self) -> bool {
        let has = match self.calc {
            Some(c) => c,
            None => {
                // As it was before the change that led here
                let d = lopdf::Document::load_mem(&self.cur).ok();
                let c = d.as_ref().is_some_and(crate::structure::calculates);
                self.answers = d.filter(|_| c).map(|d| crate::structure::values(&d)).unwrap_or_default();
                self.calc = Some(c);
                c
            }
        };
        if has || self.press.is_some() {
            let press = self.press.take();
            let r = self.pdf.form_recalc(&mut self.answers, press);
            match r {
                Ok((c, said)) => {
                    self.said.extend(said);
                    if !c { return false; }
                }
                Err(e) => {
                    self.said.push(e.to_string());
                    return false;
                }
            }
            self.stale.extend(self.tex.keys());
            self.thumbs.clear();
            return true;
        }
        false
    }
    pub fn version(&self) -> usize {
        self.version
    }
    pub fn data(&self) -> &Arc<Vec<u8>> {
        &self.cur
    }
    pub fn purges(&self) -> bool {
        self.purge
    }
    /// Show a trial header or watermark; None goes back to the real pages.
    pub fn set_ghost(&mut self, g: Option<Ghost>) {
        if self.ghost.as_ref().is_some_and(|g| g.base.is_some()) || g.as_ref().is_some_and(|g| g.base.is_some()) {
            self.stale.extend(self.tex.keys());
        }
        self.ghost = g;
    }
    /// Run an edit as one undoable step. If it fails halfway, the document is put back.
    pub fn op<T>(&mut self, page: Option<usize>, f: impl FnOnce(&mut Pdf) -> Result<T>) -> Result<T> {
        self.run(page, false, f)
    }
    /// For changes that end by swapping in a rewritten file: those bytes are the result, so it
    /// doesn't have to be written once more, which takes a while for long documents.
    pub fn rewrite<T>(&mut self, page: Option<usize>, f: impl FnOnce(&mut Pdf) -> Result<T>) -> Result<T> {
        self.run(page, true, f)
    }
    fn run<T>(&mut self, page: Option<usize>, whole: bool, f: impl FnOnce(&mut Pdf) -> Result<T>) -> Result<T> {
        if self.read_only {
            anyhow::bail!(ERR_RESTRICTED);
        }
        if crate::busy::now().0.is_empty() { crate::busy::say("Updating the PDF"); }
        self.settle();
        self.calc = None;
        let marks = self.outline.len();
        let r = f(&mut self.pdf).and_then(|t| Ok((t, if whole { self.pdf.raw().clone() } else { Arc::new(self.pdf.save()?) })));
        match r {
            Ok((t, v)) => {
                self.push(v);
                self.refresh(page);
                if page.is_none() || marks != 0 {
                    self.outline = self.pdf.outline();
                }
                Ok(t)
            }
            Err(e) => {
                let c = self.cur.clone();
                let _ = self.load(c);
                Err(e)
            }
        }
    }
    fn load(&mut self, data: Arc<Vec<u8>>) -> Result<()> {
        let mut p = Pdf::load(data.clone(), None)?;
        p.enable_form();
        self.form_page = None;
        self.calc = None;
        self.pdf = p;
        if !Arc::ptr_eq(&self.cur, &data) { self.version = next_version(); }
        self.cur = data;
        self.refresh(None);
        self.outline = self.pdf.outline();
        Ok(())
    }
    /// Look at the file's structure without changing it.
    pub fn read_struct<T>(&mut self, f: impl FnOnce(&lopdf::Document) -> T) -> Result<T> {
        self.settle();
        Ok(f(&lopdf::Document::load_mem(&if self.read_only { self.pdf.save()? } else { self.cur.to_vec() })?))
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.form_changed
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn step(&mut self, back: bool) {
        self.typing = None;
        self.settle();
        let Some(d) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return };
        crate::busy::say(if back { "Undoing" } else { "Redoing" });
        let old = self.past.keep(&self.cur);
        if self.load(Arc::new(d.bytes())).is_ok() {
            if back { self.redo.push(old) } else { self.undo.push(old) }
            self.dirty = true;
        }
    }
    /// Bytes ready for disk, password re-applied.
    pub fn bytes(&mut self) -> Result<Vec<u8>> {
        self.pack()(&|_| {})
    }
    /// The same work, to do on another thread
    pub fn pack(&mut self) -> impl FnOnce(&dyn Fn(f64)) -> Result<Vec<u8>> + Send + 'static {
        self.settle();
        let (cur, purge, lock) = (self.cur.clone(), self.purge, self.password.clone().filter(|_| !self.read_only));
        move |step| {
            let mut v = if purge { surgery::purge_deleted(&cur)? } else { (*cur).clone() };
            step(0.5);
            if let Some(p) = lock { v = surgery::encrypt(&v, &p)?; }
            Ok(v)
        }
    }
    pub fn apply_redactions(&mut self) -> Result<()> {
        if self.read_only {
            anyhow::bail!(ERR_RESTRICTED);
        }
        self.settle();
        let areas = std::mem::take(&mut self.redactions);
        match surgery::redact(&mut self.pdf, &areas, false) {
            Ok((v, hard)) => {
                self.hard = hard;
                let v = Arc::new(v);
                self.push(v.clone());
                self.load(v)
            }
            Err(e) => {
                self.redactions = areas;
                Err(e)
            }
        }
    }
    pub fn delete_pages(&mut self, pages: &[usize]) -> Result<()> {
        self.op(None, |p| p.delete_pages(pages))?;
        self.purge = true;
        // keep redaction marks on the pages they were drawn on
        let old = std::mem::take(&mut self.redactions);
        for (p, r) in old {
            if !pages.contains(&p) {
                self.redactions.insert(p - pages.iter().filter(|x| **x < p).count(), r);
            }
        }
        self.picked.clear();
        Ok(())
    }
    /// Structural changes would leave pending marks on the wrong page.
    pub fn pages_op(&mut self, f: impl FnOnce(&mut Pdf) -> Result<()>) -> Result<()> {
        if !self.redactions.is_empty() {
            anyhow::bail!("Apply or clear your redaction marks before rearranging pages.");
        }
        self.op(None, f)
    }
    /// The same, for `rewrite`
    pub fn pages_rewrite(&mut self, f: impl FnOnce(&mut Pdf) -> Result<()>) -> Result<()> {
        if !self.redactions.is_empty() {
            anyhow::bail!("Apply or clear your redaction marks before rearranging pages.");
        }
        self.rewrite(None, f)
    }
    pub fn target_pages(&self) -> Vec<usize> {
        if self.picked.is_empty() { vec![self.page] } else { self.picked.iter().copied().collect() }
    }
    pub fn go(&mut self, p: usize) {
        self.goto = Some((p.min(self.sizes.len().saturating_sub(1)), 0.));
        self.thumb_follow = self.goto.map(|g| g.0);
    }
    pub fn set_zoom(&mut self, z: f32, time: f64) {
        let z = z.clamp(0.1, 6.0);
        let k = z / self.zoom;
        self.jump = Some(vec2(self.offset.x * k, self.offset.y * k));
        self.zoom = z;
        self.fit = Fit::Free;
        self.zoomed_at = time;
    }

    fn get_chars(&mut self, p: usize) -> Rc<Vec<Ch>> {
        self.chars.entry(p).or_insert_with(|| Rc::new(self.pdf.chars(p).unwrap_or_default())).clone()
    }
    fn get_items(&mut self, p: usize) -> Rc<Vec<Item>> {
        self.items.entry(p).or_insert_with(|| Rc::new(self.pdf.items(p).unwrap_or_default())).clone()
    }
    /// What Edit mode offers: paragraphs (or single lines), pictures, and slanted text.
    fn editable(&mut self, p: usize, whole: bool) -> Rc<Vec<Item>> {
        let items = self.get_items(p);
        if !whole {
            return items;
        }
        let paras = self.get_paras(p);
        let mut v: Vec<Item> = items.iter().filter(|i| i.kind == ItemKind::Image || !paras.iter().any(|q| q.contains(i.objs[0]))).cloned().collect();
        v.extend(paras.iter().map(|q| q.as_item()));
        Rc::new(v)
    }
    fn get_paras(&mut self, p: usize) -> Rc<Vec<Para>> {
        self.paras.entry(p).or_insert_with(|| Rc::new(self.pdf.paras(p).unwrap_or_default())).clone()
    }
    pub fn comments_step(&mut self, ctx: &egui::Context) {
        let t = std::time::Instant::now();
        while self.comments_at < self.sizes.len() && t.elapsed().as_millis() < 10 {
            let p = self.comments_at;
            let a = self.pdf.annots(p).unwrap_or_default();
            self.comments.extend(a.into_iter().filter(|a| !matches!(a.subtype, AN_LINK | AN_POPUP | AN_WIDGET)).map(|a| (p, a)));
            self.comments_at += 1;
        }
        if self.comments_at < self.sizes.len() {
            ctx.request_repaint();
        }
    }
    pub fn show(&mut self, p: usize, y: f64) {
        self.goto = Some((p, (y - 80.).max(0.)));
    }
    pub fn set_paper(&mut self, p: Paper) {
        self.paper = p;
        self.tex.clear();
    }
    /// Mark every search hit for redaction.
    pub fn redact_hits(&mut self) -> usize {
        let hits = self.search.hits.clone();
        for (p, a, l) in &hits {
            let r = self.line_rects(*p, *a, a + l.max(&1) - 1);
            self.redactions.entry(*p).or_default().extend(r);
        }
        hits.len()
    }
    /// Mark emails, phone numbers, Social Security numbers and card numbers.
    pub fn redact_private(&mut self) -> usize {
        let re = regex_lite::Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}|\b\d{3}-\d{2}-\d{4}\b|\b(?:\d{4}[ \-]?){3}\d{1,4}\b|(?:\+?\d{1,3}[ .\-]?)?(?:\(\d{3}\) ?|\b\d{3}[ .\-])\d{3}[ .\-]\d{4}\b").unwrap();
        let mut n = 0;
        for p in 0..self.sizes.len() {
            let c = self.pdf.chars(p).unwrap_or_default();
            let (mut s, mut at) = (String::new(), vec![]);
            for (i, ch) in c.iter().enumerate() {
                let x = if ch.c.is_control() { '\n' } else { ch.c };
                at.extend(std::iter::repeat_n(i, x.len_utf8()));
                s.push(x);
            }
            for m in re.find_iter(&s) {
                let r = self.line_rects(p, at[m.start()], at[m.end() - 1]);
                self.redactions.entry(p).or_default().extend(r);
                n += 1;
            }
            self.pdf.trim_pages(24);
        }
        n
    }
    fn get_annots(&mut self, p: usize) -> Rc<Vec<Annot>> {
        self.annots.entry(p).or_insert_with(|| Rc::new(self.pdf.annots(p).unwrap_or_default())).clone()
    }
    pub fn selected_text(&mut self) -> String {
        let Some((p, a, b)) = self.text_sel else { return String::new() };
        let c = self.get_chars(p);
        c.get(a..=b.min(c.len().saturating_sub(1))).map(|s| s.iter().map(|c| c.c).filter(|c| !matches!(c, '\0' | '\r')).collect()).unwrap_or_default()
    }
    /// One box per line for a run of characters.
    fn line_rects(&mut self, p: usize, a: usize, b: usize) -> Vec<Rect> {
        let c = self.get_chars(p);
        let mut v: Vec<Rect> = vec![];
        for ch in c.iter().take(b + 1).skip(a).filter(|c| !c.c.is_control() && c.r.h() > 0.01) {
            match v.last_mut() {
                Some(r) if (ch.r.y1.min(r.y1) - ch.r.y0.max(r.y0)) > 0.4 * ch.r.h().min(r.h()) && ch.r.x0 < r.x1 + ch.r.h() * 3. && ch.r.x0 > r.x0 - 1. => *r = r.union(&ch.r),
                _ => v.push(ch.r),
            }
        }
        v
    }
    fn char_near(&mut self, p: usize, at: Pt, exact: bool) -> Option<usize> {
        let c = self.get_chars(p);
        let d = |r: &Rect| ((r.x0 - at.x).max(at.x - r.x1).max(0.), (r.y0 - at.y).max(at.y - r.y1).max(0.));
        let (i, r) = c.iter().enumerate().filter(|c| !c.1.c.is_control() && c.1.r.h() > 0.01).min_by(|a, b| {
            let (a, b) = (d(&a.1.r), d(&b.1.r));
            (a.0 + a.1 * 8.).total_cmp(&(b.0 + b.1 * 8.))
        })?;
        let (dx, dy) = d(&r.r);
        (!exact || (dx < 4. && dy < 3.)).then_some(i)
    }
    pub fn markup(&mut self, kind: i32, color: Rgb) -> Result<()> {
        let Some((p, a, b)) = self.text_sel else { return Ok(()) };
        let r = self.line_rects(p, a, b);
        self.op(Some(p), |d| d.add_markup(p, kind, &r, color))
    }
    pub fn delete_selected(&mut self) -> Result<()> {
        match self.sel.take() {
            Some(Sel::Shape(p, o, r)) => self.rewrite(Some(p), |d| d.delete_shape(p, o, &r)),
            Some(Sel::Item(p, i)) => self.rewrite(Some(p), |d| d.delete_item(p, &i)),
            Some(Sel::Annot(p, a)) if a.subtype == AN_WIDGET => {
                self.op(Some(p), |d| d.delete_annot(p, a.index))?;
                self.purge = true;
                Ok(())
            }
            Some(Sel::Annot(p, a)) => self.op(Some(p), |d| d.delete_annot(p, a.index)),
            None => Ok(()),
        }
    }
    pub fn finish_typing(&mut self) -> Result<Option<String>> {
        let Some(t) = self.typing.take() else { return Ok(None) };
        if let Some(q) = &t.para {
            if q.text == t.buf && q.style == t.style && t.align.is_none() && t.spacing == 1. {
                return Ok(None);
            }
            if t.buf.trim().is_empty() {
                return self.rewrite(Some(t.page), |d| d.delete_item(t.page, &q.as_item())).map(|_| None);
            }
            let push = self.push_down;
            let mut stuck = false;
            let sub = self.op(Some(t.page), |d| {
                let was = d.spots(t.page)?;
                let sub = d.rewrite(t.page, &[q.rewrite(&t.buf, &t.style).lay_out(t.align, t.spacing)])?;
                let d_ = d.grown;
                if push && d_ > 1. {
                    // Best effort: the edit itself stands either way.
                    let before = d.save()?;
                    match d.make_room(t.page, &q.rect, d_, &was) {
                        Ok(ok) => stuck = !ok,
                        Err(_) => {
                            stuck = true;
                            *d = Pdf::load(Arc::new(before), None)?;
                            d.enable_form();
                        }
                    }
                }
                Ok(sub)
            })?;
            if stuck {
                return Ok(Some("The paragraph got longer, but the things below it couldn’t be moved safely. Check for overlap.".into()));
            }
            return Ok(sub.then(|| "The original font doesn’t include some of those letters, so a similar font was used for those words.".into()));
        }
        match &t.item {
            Some(it) => {
                let ItemKind::Text { text, style, .. } = &it.kind else { return Ok(None) };
                if *text == t.buf && *style == t.style {
                    return Ok(None);
                }
                let sub = self.rewrite(Some(t.page), |d| d.edit_text(t.page, it, &t.buf, &t.style))?;
                Ok(sub.then(|| "The original font doesn’t include some of those letters, so a similar font was used.".into()))
            }
            None if t.buf.trim().is_empty() => Ok(None),
            None => self.op(Some(t.page), |d| d.add_text(t.page, t.at, &t.buf, &t.style)).map(|_| None),
        }
    }

    pub fn search_step(&mut self, ctx: &egui::Context) {
        let s = &mut self.search;
        if s.text != s.ran {
            s.ran = s.text.clone();
            s.hits.clear();
            s.at = 0;
            s.next_page = if s.text.is_empty() { usize::MAX } else { 0 };
        }
        let n = self.sizes.len();
        let t = std::time::Instant::now();
        while self.search.next_page < n && t.elapsed().as_millis() < 12 {
            let p = self.search.next_page;
            let first = self.search.hits.is_empty();
            let found = self.pdf.find(p, &self.search.text).unwrap_or_default();
            self.search.hits.extend(found.into_iter().map(|(a, l)| (p, a, l)));
            self.search.next_page += 1;
            self.pdf.trim_pages(24);
            if first && p >= self.search.start && !self.search.hits.is_empty() || (self.search.start > 0 && p == self.search.start && !self.search.hits.is_empty()) {
                self.search.at = self.search.hits.iter().position(|h| h.0 >= self.search.start).unwrap_or(0);
                self.search.start = 0;
                self.show_hit();
            }
        }
        if self.search.next_page < n {
            ctx.request_repaint();
        }
    }
    pub fn searching(&self) -> bool {
        self.search.next_page < self.sizes.len()
    }
    pub fn next_hit(&mut self, dir: i64) {
        let n = self.search.hits.len() as i64;
        if n > 0 {
            self.search.at = (self.search.at as i64 + dir).rem_euclid(n) as usize;
            self.show_hit();
        }
    }
    fn show_hit(&mut self) {
        if let Some(&(p, a, _)) = self.search.hits.get(self.search.at) {
            let y = self.get_chars(p).get(a).map(|c| c.r.y0).unwrap_or(0.);
            self.goto = Some((p, (y - 120.).max(0.)));
        }
    }

    fn texture(&mut self, ctx: &egui::Context, i: usize, scale: f64, settled: bool, budget: &mut i32) {
        let ok = self.tex.get(&i).is_some_and(|t| (t.scale - scale).abs() < 1e-3) && !self.stale.contains(&i);
        if ok || (self.tex.contains_key(&i) && !settled && !self.stale.contains(&i)) {
            return;
        }
        if *budget <= 0 {
            ctx.request_repaint();
            return;
        }
        *budget -= 1;
        let (w, h) = self.sizes[i];
        let s = scale.min(6000. / w.max(h));
        let pdf = self.ghost.as_ref().and_then(|g| g.base.as_ref()).unwrap_or(&self.pdf);
        if let Ok(mut img) = pdf.render(i, s, true, !self.read_only && !self.present) {
            if let Some(g) = self.ghost.as_ref().filter(|g| g.behind) {
                let l: Vec<&Label> = g.labels.iter().filter(|l| l.0 == i).map(|l| &l.1).collect();
                if let (false, Ok(under)) = (l.is_empty(), Pdf::preview_labels(self.sizes[i], &l, s)) {
                    // Ink darkens what lies under it; white paper lets it through.
                    for (p, u) in img.pixels_mut().zip(under.pixels()) {
                        for c in 0..3 {
                            let below = 255 - (255 - u[c] as u32) * u[3] as u32 / 255;
                            p[c] = (p[c] as u32 * below / 255) as u8;
                        }
                    }
                }
            }
            if self.paper != Paper::White {
                for p in img.pixels_mut() {
                    let [a, b, c] = self.paper.tint([p[0], p[1], p[2]]);
                    *p = image::Rgba([a, b, c, 255]);
                }
            }
            let c = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            let t = ctx.load_texture(format!("p{}-{i}", self.id), c, egui::TextureOptions::LINEAR);
            self.tex.insert(i, Tex { t, scale });
        }
        self.stale.remove(&i);
    }

    pub fn canvas(&mut self, ui: &mut Ui, mode: &mut Mode, pens: &mut Pens, out: &mut Vec<Act>) {
        let avail = ui.available_size();
        let time = ui.input(|i| i.time);
        let cols = if self.two_up && !self.present { 2 } else { 1 };
        // Widest row, in points
        let maxw = self.sizes.chunks(cols).map(|r| r.iter().map(|s| s.0).sum::<f64>()).fold(1., f64::max) as f32;
        let between = if cols == 2 { GAP / 2. } else { 0. };
        match self.fit {
            Fit::Width => self.zoom = ((avail.x - 2. * GAP - 14. - between) / (maxw * PX)).clamp(0.1, 2.0),
            Fit::Page => {
                let row = self.page / cols * cols;
                let r = &self.sizes[row..(row + cols).min(self.sizes.len())];
                let (w, h) = (r.iter().map(|s| s.0).sum::<f64>() as f32, r.iter().map(|s| s.1).fold(0., f64::max) as f32);
                let m = if self.present { 0. } else { 2. * GAP };
                self.zoom = ((avail.x - m - between) / (w * PX)).min((avail.y - m) / (h * PX)).clamp(0.1, 6.0)
            }
            Fit::Free => {}
        }
        let k = self.zoom * PX;
        let mut tops = Vec::with_capacity(self.sizes.len());
        let mut lefts = Vec::with_capacity(self.sizes.len());
        let total_w = (maxw * k + 2. * GAP + between).max(avail.x - if self.present { 0. } else { 14. });
        let mut y = if self.present { 0. } else { GAP };
        for row in self.sizes.chunks(cols) {
            let w = row.iter().map(|s| s.0).sum::<f64>() as f32 * k + between * (row.len() as f32 - 1.);
            let h = row.iter().map(|s| s.1).fold(0., f64::max) as f32 * k;
            let mut x = (total_w - w) / 2.;
            // When presenting, each page gets the screen to itself.
            let slot = if self.present { h.max(avail.y) } else { h };
            for s in row {
                tops.push(y + (slot - h) / 2.);
                lefts.push(x);
                x += s.0 as f32 * k + between;
            }
            y += slot + if self.present { 0. } else { GAP };
        }
        let total = vec2(total_w, y);
        let mut area = egui::ScrollArea::both().id_salt(self.id).auto_shrink(false).scroll_source_fix();
        if self.present {
            area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        }
        // A panel opening or the window changing shape zooms the page: stay at the same spot.
        if self.goto.is_none() && self.jump.is_none() && self.drawn_at > 0. && (self.drawn_at - k).abs() > 1e-4 && !self.present && self.top.0 < self.sizes.len() {
            self.goto = Some((self.top.0, self.top.1 * self.sizes[self.top.0].1));
        }
        self.drawn_at = k;
        if let Some((p, yy)) = self.goto.take() {
            area = area.vertical_scroll_offset(if self.present { (tops[p] + self.sizes[p].1 as f32 * k / 2. - avail.y / 2.).max(0.) } else { (tops[p] - GAP + yy as f32 * k).max(0.) });
        } else if let Some(j) = self.jump.take() {
            area = area.scroll_offset(j.max(Vec2::ZERO));
        }
        let res = area.show_viewport(ui, |ui, view| {
            if self.nudge != 0. {
                ui.scroll_with_delta(vec2(0., -self.nudge));
                self.nudge = 0.;
            }
            let (full, resp) = ui.allocate_exact_size(total, Sense::click_and_drag());
            let origin = full.min;
            let place = |i: usize, sizes: &[(f64, f64)]| {
                let w = sizes[i].0 as f32 * k;
                egui::Rect::from_min_size(origin + vec2(lefts[i], tops[i]), vec2(w, sizes[i].1 as f32 * k))
            };
            let first = tops.partition_point(|t| *t < view.min.y).saturating_sub(cols);
            let last = tops.partition_point(|t| *t < view.max.y).max(first + 1);
            let mid = view.min.y + avail.y * 0.4;
            self.page = tops.partition_point(|t| *t <= mid).saturating_sub(1) / cols * cols;
            let over = tops.partition_point(|t| *t <= view.min.y + GAP).saturating_sub(1);
            self.top = (over, ((view.min.y + GAP - tops[over]) / (self.sizes[over].1 as f32 * k)).clamp(0., 1.) as f64);
            let ppp = ui.ctx().pixels_per_point() as f64;
            let settled = time - self.zoomed_at > 0.15;
            if !settled {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(160));
            }
            let mut budget = 2;
            for i in first..last {
                self.texture(ui.ctx(), i, k as f64 * ppp, settled, &mut budget);
            }
            self.tex.retain(|i, _| *i + 2 >= first && *i <= last + 1);
            if let Some(g) = &mut self.ghost {
                g.tex.retain(|i, _| *i + 2 >= first && *i <= last + 1);
            }
            let paint = ui.painter_at(ui.clip_rect());
            for i in first..last {
                let r = place(i, &self.sizes);
                // The page's shadow: only its edges show.
                for e in [[r.min.x - 1., r.min.y, r.min.x, r.max.y + 2.], [r.max.x, r.min.y, r.max.x + 1., r.max.y + 2.], [r.min.x, r.max.y, r.max.x, r.max.y + 2.]] {
                    paint.rect_filled(egui::Rect::from_min_max(pos2(e[0], e[1]), pos2(e[2], e[3])), 0., Color32::from_black_alpha(40));
                }
                let px = ui.ctx().pixels_per_point();
                // Sharpest and quickest when each pixel of the picture lands on one of the screen.
                let exact = self.tex.get(&i).filter(|t| (t.scale - (k * px) as f64).abs() < 1e-3).map(|t| t.t.size_vec2() / px).filter(|s| (*s - r.size()).length() * px < 2.);
                let spot = match exact {
                    Some(s) => egui::Rect::from_min_size(pos2((r.min.x * px).round() / px, (r.min.y * px).round() / px), s),
                    None => r,
                };
                if exact.is_none() {
                    let [a, b, c] = self.paper.tint([255; 3]);
                    paint.rect_filled(r, 0., Color32::from_rgb(a, b, c));
                }
                if let Some(t) = self.tex.get(&i) {
                    paint.image(t.t.id(), spot, egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                }
                if let Some(g) = self.ghost.as_mut().filter(|g| !g.behind) {
                    let want = (k as f64 * ppp).min(4000. / self.sizes[i].0.max(self.sizes[i].1));
                    if g.tex.get(&i).is_none_or(|t| (t.0 - want).abs() > 1e-3 && settled) {
                        let l: Vec<&Label> = g.labels.iter().filter(|l| l.0 == i).map(|l| &l.1).collect();
                        if l.is_empty() {
                            g.tex.remove(&i);
                        } else if let Ok(img) = Pdf::preview_labels(self.sizes[i], &l, want) {
                            let c = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                            g.tex.insert(i, (want, ui.ctx().load_texture(format!("g{}-{i}", self.id), c, egui::TextureOptions::LINEAR)));
                        }
                    }
                    if let Some(t) = g.tex.get(&i) {
                        paint.image(t.1.id(), r, egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                    }
                }
                if !self.present {
                    self.overlays(&paint, i, r, k, *mode, pens);
                }
            }
            if self.present {
                if resp.clicked() {
                    self.go(self.page + 1);
                }
                return;
            }
            let pos = resp.hover_pos().or(resp.interact_pointer_pos());
            let hit = pos.and_then(|p| (first..last).find(|i| place(*i, &self.sizes).expand(GAP / 2.).contains(p)).map(|i| (i, p)));
            let to_view = |i: usize, p: Pos2, s: &[(f64, f64)]| {
                let q = (p - place(i, s).min) / k;
                pt(q.x as f64, q.y as f64)
            };
            let sizes = self.sizes.clone();
            if resp.clicked() || resp.drag_started() {
                self.on_thumbs = false;
            }
            if let Some((i, p)) = hit {
                let frame = place(i, &sizes);
                self.gestures(ui, &resp, i, p, frame, to_view(i, p, &sizes), k, mode, pens, out, &paint, &|q, pg| to_view(pg, q, &sizes));
            } else if resp.drag_stopped() {
                self.drag = None;
            }
            if let Some(s) = &self.sel {
                let (pg, r) = (s.page(), s.rect());
                let f = place(pg, &sizes);
                let r = match &self.drag {
                    Some(Drag::Move(a, b)) => r.shift(b.x - a.x, b.y - a.y),
                    Some(Drag::Size(a, b)) => Rect::new(a.x, a.y, b.x, b.y),
                    _ => r,
                };
                if self.typing.is_none() {
                    let e = screen(f, &r, k).expand(2.);
                    paint.rect_stroke(e, 0., Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Outside);
                    if self.can_size() {
                        for c in [e.min, e.max, e.right_top(), e.left_bottom()] {
                            paint.rect(egui::Rect::from_center_size(c, vec2(8., 8.)), 1., Color32::WHITE, Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Middle);
                        }
                    }
                }
            }
            if let Some(t) = &self.typing {
                let f = place(t.page, &sizes);
                self.typing_box(ui, f, k, out);
            }
        });
        self.offset = res.state.offset;
        // Clicking elsewhere takes the keyboard away from a form field.
        if self.form_page.is_some() && ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !res.inner_rect.contains(p))) {
            self.settle();
        }
        // Ctrl+wheel and touchpad pinch zoom around the pointer.
        let (z, ptr) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
        if z != 1.0 {
            if let Some(p) = ptr.filter(|p| res.inner_rect.contains(*p)) {
                let new = (self.zoom * z).clamp(0.1, 6.0);
                let f = new / self.zoom;
                let c = p - res.inner_rect.min;
                self.jump = Some((self.offset + c) * f - c);
                self.zoom = new;
                self.fit = Fit::Free;
                self.zoomed_at = time;
                ui.ctx().request_repaint();
            }
        }
        self.keys(ui, out);
    }
    fn arrow(&mut self, ui: &Ui, k: Key) {
        let fwd = matches!(k, Key::ArrowDown | Key::ArrowRight);
        // Page by page in Organize, or over the page pictures at the side after clicking one.
        let over_side = ui.input(|i| i.pointer.hover_pos()).zip(self.thumb_area).is_some_and(|(p, (r, big))| !big && r.contains(p));
        let thumbs = self.grid || (self.on_thumbs && over_side);
        if thumbs || matches!(k, Key::ArrowLeft | Key::ArrowRight) {
            let at = if self.grid { self.picked.last().copied().unwrap_or(self.page) } else { self.page };
            // In Organize, Up and Down go a whole row.
            let step = if self.grid && matches!(k, Key::ArrowUp | Key::ArrowDown) { self.grid_cols } else if self.two_up && !thumbs { 2 } else { 1 };
            if !fwd && at < step { return; }
            let to = if fwd { at + step } else { at - step }.min(self.sizes.len().saturating_sub(1));
            if self.grid { self.picked = [to].into(); }
            self.go(to);
            ui.ctx().request_repaint();
        } else {
            // Smoothly, like the mouse wheel; held down, the key's repeats keep it going.
            self.nudge += if fwd { 50. } else { -50. };
            ui.ctx().request_repaint();
        }
    }
    /// Arrow keys while organizing, where the page view isn't drawn.
    pub fn grid_keys(&mut self, ui: &Ui) {
        if !self.keys_on || self.typing.is_some() || ui.ctx().memory(|m| m.focused().is_some()) { return; }
        let keys: Vec<Key> = ui.input(|i| i.events.iter().filter_map(|e| match e {
            Event::Key { key: k @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight), pressed: true, modifiers, .. } if !modifiers.any() => Some(*k),
            _ => None,
        }).collect());
        for k in keys { self.arrow(ui, k); }
    }
    fn can_size(&self) -> bool {
        match &self.sel {
            Some(Sel::Shape(..)) => true,
            Some(Sel::Item(_, i)) => i.kind == ItemKind::Image,
            Some(Sel::Annot(_, a)) => matches!(a.subtype, AN_STAMP | AN_WIDGET | AN_FREETEXT),
            None => false,
        }
    }

    fn overlays(&mut self, paint: &egui::Painter, i: usize, f: egui::Rect, k: f32, mode: Mode, pens: &Pens) {
        let whole = pens.paragraphs;
        if let Some((p, a, b)) = self.measure {
            if p == i {
                measure(paint, f, k, &a, &b, pens);
            }
        }
        if let Some((p, v, closed)) = &self.poly {
            if *p == i {
                let s: Vec<Pos2> = v.iter().map(|p| f.min + vec2(p.x as f32 * k, p.y as f32 * k)).collect();
                let st = Stroke::new(2.0_f32, theme::ACCENT);
                s.windows(2).for_each(|w| { paint.line_segment([w[0], w[1]], st); });
                if *closed || s.len() > 2 { paint.line_segment([s[s.len() - 1], s[0]], if *closed { st } else { Stroke::new(1.0_f32, theme::ACCENT.gamma_multiply(0.5)) }); }
                s.iter().for_each(|p| { paint.circle_filled(*p, 3.5, theme::ACCENT); });
                if s.len() > 2 && mode == Mode::Measure {
                    let z = pens.scale / 72.;
                    let n = v.len();
                    let area = (0..n).map(|k| v[k].x * v[(k + 1) % n].y - v[(k + 1) % n].x * v[k].y).sum::<f64>().abs() / 2. * z * z;
                    let round = (0..n).map(|k| (v[k].x - v[(k + 1) % n].x).hypot(v[k].y - v[(k + 1) % n].y)).sum::<f64>() * z;
                    let mid = s.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / n as f32;
                    tag(paint, mid.to_pos2(), &format!("{area:.2} sq {0}  ·  {round:.2} {0} around", pens.unit));
                }
            }
        }
        if let Mode::Field(_) = mode {
            for a in self.get_annots(i).iter().filter(|a| a.subtype == AN_WIDGET) {
                paint.rect_stroke(screen(f, &a.rect, k), 0., Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Outside);
            }
        }
        if let (Mode::PicCrop, Some((p, it))) = (mode, &self.pic) {
            if *p == i {
                paint.rect_stroke(screen(f, &it.rect, k), 0., Stroke::new(2.0_f32, theme::ACCENT), StrokeKind::Outside);
            }
        }
        for a in self.get_annots(i).iter().filter(|a| a.subtype == AN_TEXT && a.reply_to.is_none()) {
            let c = f.min + vec2(a.rect.x0 as f32 * k + 10., a.rect.y0 as f32 * k + 10.);
            let r = egui::Rect::from_center_size(c, vec2(20., 20.));
            paint.rect(r, 4., Color32::from_rgb(a.color[0], a.color[1], a.color[2]), Stroke::new(1.0_f32, Color32::from_black_alpha(110)), StrokeKind::Inside);
            for y in [-4., 0., 4.] {
                paint.hline(c.x - 5.0..=c.x + 5.0, c.y + y, Stroke::new(1.2_f32, Color32::from_black_alpha(170)));
            }
        }
        if self.search.open {
            let hits: Vec<_> = self.search.hits.iter().enumerate().filter(|h| h.1 .0 == i).map(|(n, h)| (n, *h)).collect();
            for (n, (_, a, l)) in hits {
                for r in self.line_rects(i, a, a + l.max(1) - 1) {
                    let c = if n == self.search.at { Color32::from_rgba_unmultiplied(255, 120, 0, 120) } else { Color32::from_rgba_unmultiplied(255, 210, 0, 90) };
                    paint.rect_filled(screen(f, &r, k), 2., c);
                }
            }
        }
        if let Some((p, a, b)) = self.text_sel {
            if p == i {
                for r in self.line_rects(i, a, b) {
                    paint.rect_filled(screen(f, &r, k), 0., Color32::from_rgba_unmultiplied(14, 124, 116, 70));
                }
            }
        }
        for r in self.redactions.get(&i).into_iter().flatten() {
            paint.rect(screen(f, r, k), 0., Color32::from_rgba_unmultiplied(200, 30, 30, 60), Stroke::new(1.5_f32, Color32::from_rgb(200, 30, 30)), StrokeKind::Inside);
        }
        if mode == Mode::Edit && !self.read_only {
            for it in self.editable(i, whole).iter() {
                paint.rect_stroke(screen(f, &it.rect, k).expand(1.), 0., Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(14, 124, 116, 70)), StrokeKind::Outside);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn gestures(&mut self, ui: &mut Ui, resp: &egui::Response, i: usize, p: Pos2, f: egui::Rect, at: Pt, k: f32, mode: &mut Mode, pens: &mut Pens, out: &mut Vec<Act>, paint: &egui::Painter, conv: &dyn Fn(Pos2, usize) -> Pt) {
        let m = if self.read_only { Mode::Select } else { *mode };
        let press = ui.input(|x| x.pointer.press_origin()).unwrap_or(p);
        let started = resp.drag_started_by(egui::PointerButton::Primary);
        let report = |out: &mut Vec<Act>, r: Result<()>| {
            if let Err(e) = r {
                out.push(Act::Fail(crate::cli::explain(&e)));
            }
        };
        // Clicking away from a text box commits it.
        if (resp.clicked() || started) && self.typing.is_some() {
            match self.finish_typing() {
                Ok(Some(s)) => out.push(Act::Say(s)),
                Ok(None) => {}
                Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
            }
            if m == Mode::AddText {
                out.push(Act::Done);
            }
            return;
        }
        // Resize handles and moving the current selection come first.
        if started && matches!(m, Mode::Select | Mode::Edit | Mode::Shapes | Mode::Field(_)) {
            if let Some(s) = self.sel.clone().filter(|s| s.page() == i && !self.read_only) {
                let r = s.rect();
                let e = screen(f, &r, k).expand(2.);
                if self.can_size() {
                    let c = r.corners();
                    for (h, opp) in [(e.min, c[2]), (e.right_top(), c[3]), (e.max, c[0]), (e.left_bottom(), c[1])] {
                        if h.distance(press) < 10. {
                            self.drag = Some(Drag::Size(opp, at));
                            return;
                        }
                    }
                }
                let movable = !matches!(&s, Sel::Annot(_, a) if !matches!(a.subtype, AN_STAMP | AN_TEXT | AN_WIDGET | AN_FREETEXT));
                if movable && e.contains(press) {
                    self.drag = Some(Drag::Move(conv(press, i), at));
                    return;
                }
            }
        }
        let mut finished = None;
        if let Some(d) = &mut self.drag {
            match d {
                Drag::Move(_, b) => {
                    *b = self.sel.as_ref().map(|s| conv(p, s.page())).unwrap_or(at);
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Size(a, b) => {
                    // Keep proportions unless Shift is held.
                    let r = self.sel.as_ref().map(|s| s.rect()).unwrap_or_default();
                    *b = at;
                    let free = matches!(&self.sel, Some(Sel::Annot(_, a)) if a.subtype == AN_FREETEXT) || matches!(&self.sel, Some(Sel::Shape(..)));
                    if !free && !ui.input(|x| x.modifiers.shift) && r.w() > 0. && r.h() > 0. {
                        let z = ((at.x - a.x).abs() / r.w()).max((at.y - a.y).abs() / r.h()).max(0.02);
                        *b = pt(a.x + (at.x - a.x).signum() * r.w() * z, a.y + (at.y - a.y).signum() * r.h() * z);
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
                }
                Drag::Shape(pg, v) => {
                    let q = conv(p, *pg);
                    if matches!(m, Mode::Pen | Mode::Marker) {
                        if v.last().is_none_or(|l| (l.x - q.x).hypot(l.y - q.y) * k as f64 > 1.2) {
                            v.push(q);
                        }
                        if m == Mode::Marker && ui.input(|x| x.modifiers.shift) {
                            *v = vec![v[0], pt(q.x, v[0].y)];
                        }
                    } else {
                        v.truncate(1);
                        v.push(q);
                    }
                }
                Drag::Form(pg) => self.pdf.form_mouse(*pg, conv(p, *pg), 0),
                Drag::Text => {}
            }
            if resp.drag_stopped() {
                finished = self.drag.take();
            }
        }
        if let Some(Drag::Text) = self.drag {
            if let Some((pg, a, _)) = self.text_sel {
                if let (Some(b), true) = (self.char_near(i, at, false), pg == i) {
                    let start = self.char_near(pg, conv(press, pg), false).unwrap_or(a);
                    self.text_sel = Some((pg, start.min(b), start.max(b)));
                }
            }
        }
        match finished {
            Some(Drag::Text) => {
                if let Some(kind) = m.markup() {
                    let r = self.markup(kind, if kind == AN_HIGHLIGHT { pens.light } else { pens.ink });
                    report(out, r);
                    self.text_sel = None;
                }
            }
            Some(Drag::Move(a, b)) => {
                let d = (b.x - a.x, b.y - a.y);
                if d.0.hypot(d.1) > 0.5 {
                    self.put_selected(|r| r.shift(d.0, d.1), out);
                }
            }
            Some(Drag::Size(a, b)) => {
                if (a.x - b.x).abs() > 2. && (a.y - b.y).abs() > 2. {
                    self.put_selected(|_| Rect::new(a.x, a.y, b.x, b.y), out);
                }
            }
            Some(Drag::Form(pg)) => {
                self.pdf.form_mouse(pg, conv(p, pg), 2);
                self.after_form(pg);
            }
            Some(Drag::Shape(pg, v)) if v.len() > 1 => {
                let (a, b) = (v[0], v[v.len() - 1]);
                if m == Mode::Redact {
                    let (w, h) = self.sizes[pg];
                    let r = Rect::new(a.x.clamp(0., w), a.y.clamp(0., h), b.x.clamp(0., w), b.y.clamp(0., h));
                    if r.w() > 1. && r.h() > 1. {
                        self.redactions.entry(pg).or_default().push(r);
                    }
                } else if m == Mode::Measure {
                    self.measure = Some((pg, a, b));
                } else if m.marks() {
                    let (w, h) = self.sizes[pg];
                    let r = Rect::new(a.x.clamp(0., w), a.y.clamp(0., h), b.x.clamp(0., w), b.y.clamp(0., h));
                    if (r.w() > 4. && r.h() > 4.) || (m == Mode::Callout && r.w().max(r.h()) > 8.) {
                        match m {
                            Mode::Link => out.push(Act::Link(pg, r)),
                            Mode::Crop => out.push(Act::Crop(pg, r)),
                            Mode::Field(f) => out.push(Act::Field(pg, r, f)),
                            Mode::Certify => out.push(Act::Certify(crate::cert::Spot::Area(pg, r))),
                            Mode::TextBox => out.push(new_box(pg, r, None, pens)),
                            Mode::Callout => {
                                let w = 170f64.min(self.sizes[pg].0);
                                let x = (if b.x >= a.x { b.x } else { b.x - w }).clamp(0., w0(self.sizes[pg].0 - w));
                                let y = (b.y - 12.).clamp(0., w0(self.sizes[pg].1 - 24.));
                                out.push(new_box(pg, Rect::new(x, y, x + w, y + 24.), Some(a), pens));
                            }
                            Mode::PicCrop => {
                                if let Some((p, it)) = self.pic.take().filter(|x| x.0 == pg) {
                                    let done = self.rewrite(Some(p), |d| d.crop_item(p, &it, &r));
                                    report(out, done);
                                    self.sel = self.get_items(p).iter().find(|x| x.objs == it.objs).cloned().map(|x| Sel::Item(p, x));
                                }
                                *mode = Mode::Edit;
                            }
                            _ if !self.pdf.allows(16) => out.push(Act::Fail("The author of this PDF doesn’t allow copying.".into())),
                            _ => match self.pdf.render(pg, 200. / 72., true, false) {
                                Ok(img) => {
                                    let z = 200. / 72.;
                                    let c = image::imageops::crop_imm(&img, (r.x0 * z) as u32, (r.y0 * z) as u32, (r.w() * z) as u32, (r.h() * z) as u32).to_image();
                                    ui.ctx().copy_image(egui::ColorImage::from_rgba_unmultiplied([c.width() as usize, c.height() as usize], c.as_raw()));
                                    out.push(Act::Say("Copied as a picture. Paste it anywhere.".into()));
                                }
                                Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
                            },
                        }
                    }
                } else {
                    let fill = (pens.fill && matches!(m, Mode::Box | Mode::Ellipse)).then_some(pens.light);
                    let (shape, color, width) = match m {
                        Mode::Pen => (Shape::Ink(vec![v]), pens.ink, pens.width),
                        Mode::Marker => (Shape::Marker(v), pens.light, pens.width.max(2.) * 5.),
                        Mode::Ellipse => (Shape::Ellipse, pens.ink, pens.width),
                        Mode::Line => (Shape::Line, pens.ink, pens.width),
                        Mode::Arrow => (Shape::Arrow, pens.ink, pens.width),
                        _ => (Shape::Rect, pens.ink, pens.width),
                    };
                    let r = self.op(Some(pg), |d| d.add_shape(pg, &shape, a, b, color, width, fill));
                    report(out, r);
                }
            }
            _ => {}
        }
        if let Some(Drag::Shape(pg, v)) = &self.drag {
            if *pg == i || v.len() > 1 {
                preview(paint, f, k, v, m, pens);
            }
        }
        if started && self.drag.is_none() {
            let from = conv(press, i);
            self.sel = None;
            if (m == Mode::Measure && pens.area) || matches!(m, Mode::Poly | Mode::Cloud) {
                return;
            }
            if m.draws() || m.marks() {
                self.measure = None;
                self.poly = None;
                self.drag = Some(Drag::Shape(i, vec![from, at]));
            } else if m == Mode::Shapes {
                if let Some((o, r)) = self.shape_at(i, from) {
                    self.sel = Some(Sel::Shape(i, o, r));
                    self.drag = Some(Drag::Move(from, at));
                }
            } else if m == Mode::Edit {
                if let Some(it) = pick(&self.editable(i, pens.paragraphs), from) {
                    self.sel = Some(Sel::Item(i, it));
                    self.drag = Some(Drag::Move(from, at));
                }
            } else if m == Mode::Select && !self.read_only && (self.pdf.field_at(i, from) || self.pdf.over_open_list(i, from)) {
                self.form_page = Some(i);
                self.pdf.form_mouse(i, from, 0);
                self.pdf.form_mouse(i, from, 1);
                self.drag = Some(Drag::Form(i));
            } else if let (Mode::Select, Some(a)) = (m, self.annot_at(i, from).filter(|a| !self.read_only && matches!(a.subtype, AN_STAMP | AN_TEXT | AN_FREETEXT))) {
                self.sel = Some(Sel::Annot(i, a));
                self.drag = Some(Drag::Move(from, at));
            } else if m == Mode::Select || m.markup().is_some() {
                self.text_sel = self.char_near(i, from, false).map(|c| (i, c, c));
                self.drag = Some(Drag::Text);
            }
        }
        // ---- hover feedback
        if self.drag.is_none() && resp.hovered() {
            let icon = match m {
                Mode::Select => {
                    let over_sel = self.sel.as_ref().is_some_and(|s| s.page() == i && s.rect().contains(at));
                    if self.pdf.field_at(i, at) || self.pdf.over_open_list(i, at) {
                        self.pdf.form_mouse(i, at, 0);
                        CursorIcon::PointingHand
                    } else if over_sel {
                        CursorIcon::Grab
                    } else if self.pdf.link_at(i, at).is_some() || self.annot_at(i, at).is_some() {
                        CursorIcon::PointingHand
                    } else if self.char_near(i, at, true).is_some() {
                        CursorIcon::Text
                    } else {
                        CursorIcon::Default
                    }
                }
                Mode::Edit => match pick(&self.editable(i, pens.paragraphs), at) {
                    Some(it) => {
                        paint.rect(screen(f, &it.rect, k).expand(2.), 0., Color32::from_rgba_unmultiplied(14, 124, 116, 25), Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Outside);
                        if it.kind == ItemKind::Image { CursorIcon::Grab } else { CursorIcon::Text }
                    }
                    None => CursorIcon::Default,
                },
                Mode::Shapes => match self.shape_at(i, at) {
                    Some((_, r)) => {
                        paint.rect_stroke(screen(f, &r, k).expand(2.), 0., Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Outside);
                        CursorIcon::Grab
                    }
                    None => CursorIcon::Default,
                },
                Mode::AddText => CursorIcon::Text,
                x if x.markup().is_some() => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
            let armed = match m { Mode::Image => &pens.image, Mode::Sign => &pens.signature, _ => &None };
            if let Some(a) = armed {
                let r = screen(f, &armed_rect(a, at, m, self.sizes[i]), k);
                paint.image(a.tex.id(), r, egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::from_white_alpha(170));
            }
        }
        // ---- clicks
        if resp.double_clicked() && m == Mode::Select {
            let media = self.annot_at(i, at).filter(|a| AN_MEDIA.contains(&a.subtype)).and_then(|a| crate::structure::media_at(&lopdf::Document::load_mem(&self.cur).ok()?, i, a.index));
            if let Some((n, d)) = media {
                out.push(Act::Play(n, d));
            } else if let Some(a) = self.annot_at(i, at).filter(|a| a.subtype == AN_FREETEXT && !self.read_only) {
                self.edit_box(i, a.index, out);
            } else if let Some(a) = self.annot_at(i, at).filter(|a| a.subtype == AN_TEXT && !self.read_only) {
                out.push(Act::Note { page: i, index: Some(a.index), at, text: a.contents });
            } else if let Some(c) = self.char_near(i, at, true) {
                let ch = self.get_chars(i);
                let word = |x: &Ch| x.c.is_alphanumeric() || matches!(x.c, '\'' | '’' | '_');
                let (mut a, mut b) = (c, c);
                while a > 0 && word(&ch[a - 1]) { a -= 1; }
                while b + 1 < ch.len() && word(&ch[b + 1]) { b += 1; }
                self.text_sel = Some((i, a, b));
            }
        } else if resp.clicked() {
            self.text_sel = None;
            match m {
                Mode::Select => {
                    self.sel = None;
                    if !self.read_only && (self.pdf.field_at(i, at) || self.pdf.over_open_list(i, at)) {
                        self.form_page = Some(i);
                        (0..3).for_each(|w| self.pdf.form_mouse(i, at, w));
                        let date = self.get_annots(i).iter().find(|a| a.subtype == AN_WIDGET && a.rect.contains(at)).map(|a| a.index);
                        if let (Some(k), Ok(d)) = (date, lopdf::Document::load_mem(&self.cur)) {
                            self.ask_date = crate::structure::is_date(&d, i, k);
                            self.press = crate::structure::button_js(&d, i, k);
                            if let Some(n) = crate::structure::empty_sign(&d, i, k) { out.push(Act::Certify(crate::cert::Spot::Field(n))); }
                        }
                        self.after_form(i);
                    } else {
                        self.settle();
                        if let Some(a) = self.annot_at(i, at).filter(|_| !self.read_only) {
                            self.sel = Some(Sel::Annot(i, a));
                        } else {
                            match self.pdf.link_at(i, at) {
                                Some(LinkTarget::Page(p)) => self.go(p),
                                Some(LinkTarget::Url(u)) => out.push(Act::Url(u)),
                                None => {}
                            }
                        }
                    }
                }
                Mode::Edit => match pick(&self.editable(i, pens.paragraphs), at) {
                    Some(it) => {
                        if let ItemKind::Text { text, style, .. } = &it.kind {
                            let para = self.get_paras(i).iter().find(|q| pens.paragraphs && q.as_item().objs == it.objs).cloned();
                            self.typing = Some(Typing { para, page: i, at: pt(it.rect.x0, it.rect.y0), buf: text.clone(), style: *style, align: None, spacing: 1., item: Some(it.clone()), fresh: true });
                        }
                        self.sel = Some(Sel::Item(i, it));
                    }
                    None => {
                        self.sel = None;
                        if self.get_items(i).is_empty() && !self.get_chars(i).is_empty() {
                            out.push(Act::Say("The text on this page is a scan or embedded artwork, so it can’t be edited directly. You can still add text on top.".into()));
                        } else if self.get_items(i).iter().all(|x| x.kind == ItemKind::Image) && !self.get_items(i).is_empty() {
                            out.push(Act::Say("This page is a picture. OCR PDF can make it searchable.".into()));
                        }
                    }
                },
                Mode::AddText => {
                    self.typing = Some(Typing { para: None, page: i, item: None, at: pt(at.x, at.y - pens.text.size * 0.6), buf: String::new(), style: pens.text, align: None, spacing: 1., fresh: true });
                }
                Mode::Field(_) => {
                    self.sel = self.get_annots(i).iter().rev().find(|a| a.subtype == AN_WIDGET && a.rect.contains(at)).cloned().map(|a| Sel::Annot(i, a));
                }
                Mode::TextBox => out.push(new_box(i, Rect::new(at.x, at.y - 12., at.x + 170., at.y + 12.), None, pens)),
                Mode::Shapes => self.sel = self.shape_at(i, at).map(|(o, r)| Sel::Shape(i, o, r)),
                Mode::Poly | Mode::Cloud => {
                    // A second click on the last corner, or one back on the first, finishes it, however fast.
                    let done = matches!(&self.poly, Some((p, v, false)) if *p == i && [v.last(), v.first()].into_iter().flatten().any(|q| (q.x - at.x).hypot(q.y - at.y) * (k as f64) < 6.));
                    match &mut self.poly {
                        Some((p, v, false)) if *p == i && done && v.len() > 2 => {
                            let v = std::mem::take(v);
                            self.poly = None;
                            let s = if m == Mode::Poly { Shape::Poly(v) } else { Shape::Cloud(v) };
                            let fill = pens.fill.then_some(pens.light);
                            let r = self.op(Some(i), |d| d.add_shape(i, &s, at, at, pens.ink, pens.width, fill));
                            report(out, r);
                        }
                        Some((p, v, false)) if *p == i => if !done { v.push(at) },
                        _ => self.poly = Some((i, vec![at], false)),
                    }
                }
                Mode::Measure if pens.area => {
                    self.measure = None;
                    // A second click on the last corner, or one back on the first, finishes it, however fast.
                    let done = matches!(&self.poly, Some((p, v, false)) if *p == i && [v.last(), v.first()].into_iter().flatten().any(|q| (q.x - at.x).hypot(q.y - at.y) * (k as f64) < 6.));
                    match &mut self.poly {
                        Some((p, v, closed @ false)) if *p == i => {
                            if done && v.len() > 2 { *closed = true } else if !done { v.push(at) }
                        }
                        _ => self.poly = Some((i, vec![at], false)),
                    }
                }
                Mode::Note => out.push(Act::Note { page: i, index: None, at, text: String::new() }),
                Mode::Stamp => {
                    let r = match &pens.stamp_pic {
                        Some(a) => { let r = armed_rect(a, at, Mode::Sign, self.sizes[i]); self.op(Some(i), |d| d.add_stamp_image(i, &a.img, &r)) }
                        None => { let t = stamp_words(&pens.stamp); self.op(Some(i), |d| d.add_stamp_text(i, at, &t, pens.ink)) }
                    };
                    report(out, r);
                }
                Mode::Sign | Mode::Image => {
                    let armed = if m == Mode::Sign { &pens.signature } else { &pens.image };
                    let Some(a) = armed else {
                        out.push(if m == Mode::Sign { Act::NeedSignature } else { Act::NeedImage });
                        return;
                    };
                    let r = armed_rect(a, at, m, self.sizes[i]);
                    let done = if m == Mode::Sign { self.op(Some(i), |d| d.add_stamp_image(i, &a.img, &r)) } else { self.op(Some(i), |d| d.add_image(i, &a.img, a.jpeg.as_deref(), &r)) };
                    let ok = done.is_ok();
                    report(out, done);
                    if ok {
                        // Leave it selected so it can be nudged straight away.
                        self.sel = if m == Mode::Sign { self.get_annots(i).last().cloned().map(|a| Sel::Annot(i, a)) } else { self.get_items(i).last().cloned().map(|a| Sel::Item(i, a)) };
                        *mode = if m == Mode::Sign { Mode::Select } else { Mode::Edit };
                    }
                }
                _ => {}
            }
        }
    }
    /// The smallest line or shape near a point; page-sized backgrounds don't count.
    fn shape_at(&mut self, i: usize, at: Pt) -> Option<(usize, Rect)> {
        let (w, h) = self.sizes[i];
        self.pdf.shapes(i).unwrap_or_default().into_iter().filter(|s| s.1.grow(3.).contains(at) && s.1.w() * s.1.h() < w * h * 0.9).min_by(|a, b| (a.1.w().max(1.) * a.1.h().max(1.)).total_cmp(&(b.1.w().max(1.) * b.1.h().max(1.))))
    }
    pub fn paint_selected(&mut self, color: Rgb, width: Option<f64>) -> Option<Result<()>> {
        let Some(Sel::Shape(p, o, r)) = self.sel.clone() else { return None };
        let x = self.rewrite(Some(p), |d| d.paint_shape(p, o, &r, color, width));
        self.sel = Some(Sel::Shape(p, o, r));
        Some(x)
    }
    /// Change the selected picture and keep it selected.
    pub fn change_picture(&mut self, f: impl FnOnce(&mut Pdf, usize, &Item) -> Result<()>) -> Option<Result<()>> {
        let Some(Sel::Item(p, it)) = self.sel.clone() else { return None };
        let r = self.op(Some(p), |d| f(d, p, &it));
        self.sel = self.get_items(p).iter().find(|x| x.objs == it.objs && x.kind == ItemKind::Image).cloned().map(|x| Sel::Item(p, x));
        Some(r)
    }
    /// Show newer contents, staying at the same place.
    pub fn follow(&mut self, data: Arc<Vec<u8>>) -> Result<()> {
        let at = self.offset;
        self.load(data)?;
        self.jump = Some(at);
        Ok(())
    }
    /// Page at the top and how far down it, as a share of its height
    pub fn place(&self) -> (usize, f64) {
        self.top
    }
    pub fn follow_place(&mut self, p: (usize, f64)) {
        if self.led != p && p.0 < self.sizes.len() {
            self.led = p;
            self.goto = Some((p.0, p.1 * self.sizes[p.0].1));
        }
    }
    pub fn set_thumb(&mut self, w: f32) {
        if (self.thumb - w).abs() > 0.5 {
            self.thumb = w;
            self.thumbs.clear();
        }
    }
    pub fn repaint_all(&mut self) {
        self.stale.extend(self.tex.keys());
    }
    pub fn edit_box(&mut self, i: usize, index: usize, out: &mut Vec<Act>) {
        self.settle();
        match self.pdf.read_box(i, index) {
            Ok(b) => out.push(Act::Words(i, Some(index), Box::new(b))),
            Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
        }
    }
    /// Put a whole answer into the field that has the keyboard.
    pub fn type_answer(&mut self, t: &str) {
        if let Some(p) = self.form_page {
            self.pdf.form_select_all(p);
            self.pdf.form_paste(p, t);
            self.after_form(p);
            self.stale.insert(p);
        }
    }
    fn after_form(&mut self, p: usize) {
        let (mut c, d) = self.pdf.form_poll();
        if c || self.press.is_some() {
            c |= self.add_up();
        }
        self.form_changed |= c;
        self.dirty |= c;
        if c || d {
            self.stale.insert(p);
        }
    }
    fn annot_at(&mut self, i: usize, at: Pt) -> Option<Annot> {
        self.get_annots(i).iter().rev().find(|a| !matches!(a.subtype, AN_LINK | AN_POPUP | AN_WIDGET) && a.reply_to.is_none() && a.rect.grow(1.).contains(at)).cloned()
    }
    fn put_selected(&mut self, f: impl FnOnce(&Rect) -> Rect, out: &mut Vec<Act>) {
        let Some(s) = self.sel.clone() else { return };
        let (p, to) = (s.page(), f(&s.rect()));
        let r = match &s {
            Sel::Shape(_, o, r) => self.rewrite(Some(p), |d| d.place_shape(p, *o, r, &to)),
            Sel::Item(_, i) => self.rewrite(Some(p), |d| d.place_item(p, i, &to)),
            Sel::Annot(_, a) => self.op(Some(p), |d| d.place_annot(p, a.index, &to)),
        };
        match r {
            Ok(()) => {
                self.sel = match s {
                    Sel::Shape(_, o, _) => self.pdf.shapes(p).unwrap_or_default().into_iter().find(|x| x.0 == o).map(|x| Sel::Shape(p, x.0, x.1)),
                    Sel::Item(_, i) => self.get_items(p).iter().find(|x| x.objs == i.objs).cloned().map(|x| Sel::Item(p, x)),
                    Sel::Annot(_, a) => self.get_annots(p).iter().find(|x| x.index == a.index).cloned().map(|x| Sel::Annot(p, x)),
                }
            }
            Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
        }
    }
    fn typing_box(&mut self, ui: &mut Ui, f: egui::Rect, k: f32, out: &mut Vec<Act>) {
        let Some(t) = &mut self.typing else { return };
        let px = t.style.size as f32 * k;
        let font = theme::page_font(ui.ctx(), &t.style, px.max(4.));
        let color = Color32::from_rgb(t.style.color[0], t.style.color[1], t.style.color[2]);
        let at = f.min + vec2(t.at.x as f32 * k, t.at.y as f32 * k);
        let one_line = t.item.is_some() && t.para.as_ref().is_none_or(|q| q.line_count() == 1);
        let wrap = t.para.as_ref().filter(|q| q.line_count() > 1).map(|q| (q.rect.w() as f32 * k + px * 1.2, t.style.size as f32 * k));
        // White text would vanish on a white box.
        let light = t.style.color.iter().all(|c| *c > 200);
        let bg = if light { Color32::from_rgb(60, 66, 64) } else { Color32::WHITE };
        let mut layout = |ui: &Ui, s: &str, _: f32| {
            let mut job = egui::text::LayoutJob { text: s.into(), ..Default::default() };
            job.wrap.max_width = wrap.map(|w| w.0).unwrap_or(f32::INFINITY);
            job.halign = egui::Align::LEFT;
            let plain = egui::TextFormat::simple(font.clone(), color);
            let mut k = 0;
            for r in crate::spell::wrong(s) {
                job.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: k..r.start, format: plain.clone() });
                job.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: r.clone(), format: egui::TextFormat { underline: Stroke::new(1.5_f32, Color32::from_rgb(220, 40, 40)), ..plain.clone() } });
                k = r.end;
            }
            job.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: k..s.len(), format: plain });
            ui.fonts(|f| f.layout_job(job))
        };
        let galley = layout(ui, &t.buf, 0.);
        let w = if let Some((w, _)) = wrap { w } else { 0. }.max(if wrap.is_some() { 0. } else { galley.size().x + px * 2. }).max(t.item.as_ref().map(|i| i.rect.w() as f32 * k).unwrap_or(120.) + 12.);
        let h = galley.size().y.max(px * 1.2);
        let top = t.item.as_ref().filter(|_| wrap.is_none()).map(|i| f.min.y + (i.rect.y0 + i.rect.y1) as f32 / 2. * k - h / 2.).unwrap_or(at.y);
        let r = egui::Rect::from_min_size(pos2(at.x, top), vec2(w, h));
        ui.painter().rect(r.expand(4.), 3., bg, Stroke::new(2.0_f32, theme::ACCENT), StrokeKind::Outside);
        let id = ui.id().with("typing");
        let edit = if one_line { egui::TextEdit::singleline(&mut t.buf) } else { egui::TextEdit::multiline(&mut t.buf).desired_rows(1) };
        let resp = ui.put(r, edit.id(id).frame(false).margin(egui::Margin::ZERO).layouter(&mut layout).desired_width(w));
        if t.fresh {
            t.fresh = false;
            resp.request_focus();
            let end = t.buf.chars().count();
            let mut st = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
            st.store(ui.ctx(), id);
        }
        let (enter, ctrl, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.events.iter().any(|e| matches!(e, Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.command)), i.key_pressed(Key::Escape)));
        if esc {
            self.typing = None;
            self.sel = None;
        } else if enter && (one_line || ctrl) {
            match self.finish_typing() {
                Ok(Some(s)) => out.push(Act::Say(s)),
                Ok(None) => {}
                Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
            }
            if !one_line && wrap.is_none() {
                out.push(Act::Done);
            }
        }
    }
    fn keys(&mut self, ui: &mut Ui, out: &mut Vec<Act>) {
        // While a form field has the keyboard, a stand-in holds the focus; otherwise Tab would
        // jump to a toolbar button instead of the next field.
        let id = form_keys();
        if self.form_page.is_some() && self.keys_on {
            ui.interact(egui::Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)), id, Sense::focusable_noninteractive());
            ui.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(id);
                }
                m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
            });
        } else {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if !self.keys_on || ui.ctx().memory(|m| m.focused().is_some_and(|f| f != id)) || self.typing.is_some() {
            return;
        }
        let ev = ui.input(|i| i.events.clone());
        for e in ev {
            if let Some(p) = self.form_page {
                match &e {
                    Event::Text(t) => self.pdf.form_text(p, t),
                    Event::Paste(t) => self.pdf.form_paste(p, t),
                    Event::Key { key, pressed: true, modifiers: m, .. } => {
                        let vk = match key {
                            Key::Backspace => 8, Key::Tab => 9, Key::Enter => 13, Key::End => 35, Key::Home => 36, Key::ArrowLeft => 37,
                            Key::ArrowUp => 38, Key::ArrowRight => 39, Key::ArrowDown => 40, Key::Delete => 46,
                            Key::A if m.command => { self.pdf.form_select_all(p); 0 }
                            Key::Escape => { self.settle(); return; }
                            _ => 0,
                        };
                        if vk > 0 {
                            self.pdf.form_key(p, vk, m.shift as i32 | (m.command as i32) << 1);
                        }
                    }
                    _ => continue,
                }
                self.after_form(p);
                // Deselection and caret moves do not always ask for a repaint.
                self.stale.insert(p);
                continue;
            }
            match e {
                Event::Copy => {
                    let t = self.selected_text();
                    if !self.pdf.allows(16) {
                        out.push(Act::Fail("The author of this PDF doesn’t allow copying.".into()));
                    } else if !t.is_empty() {
                        ui.ctx().copy_text(t);
                    }
                }
                Event::Key { key: Key::Delete | Key::Backspace, pressed: true, .. } if self.sel.is_some() => {
                    if let Err(e) = self.delete_selected() {
                        out.push(Act::Fail(crate::cli::explain(&e)));
                    }
                }
                Event::Key { key: Key::ArrowRight | Key::ArrowDown | Key::Space, pressed: true, .. } if self.present => self.go(self.page + 1),
                Event::Key { key: Key::ArrowLeft | Key::ArrowUp, pressed: true, .. } if self.present => self.go(self.page.saturating_sub(1)),
                // Left and Right turn the page. Up and Down scroll, or, after a click on the page
                // pictures at the side or in Organize, move to the page above or below.
                // Left and Right turn the page. Up and Down scroll, or, after a click on the page
                // pictures at the side or in Organize, move to the page above or below.
                Event::Key { key: k @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight), pressed: true, modifiers, .. } if self.sel.is_none() && !modifiers.any() => self.arrow(ui, k),
                Event::Key { key: Key::PageDown, pressed: true, .. } => self.go(self.page + if self.two_up { 2 } else { 1 }),
                Event::Key { key: Key::PageUp, pressed: true, .. } => self.go(self.page.saturating_sub(if self.two_up { 2 } else { 1 })),
                Event::Key { key: Key::Home, pressed: true, .. } => self.go(0),
                Event::Key { key: Key::End, pressed: true, .. } => self.go(usize::MAX),
                Event::Key { key: Key::Escape, pressed: true, .. } => {
                    self.sel = None;
                    self.text_sel = None;
                    self.poly = None;
                    self.search.open = false;
                    out.push(Act::Done);
                }
                _ => {}
            }
        }
    }

    /// Page index that something dropped at `p` should get, if `p` is over the thumbnails.
    pub fn drop_slot(&self, p: Pos2) -> Option<usize> {
        let (area, big) = self.thumb_area.filter(|a| a.0.contains(p) && !self.read_only)?;
        // Nearest thumbnail, so gaps and the empty space after the last page count too.
        let d = |r: &egui::Rect| (r.distance_to_pos(p) * 100.) as i64;
        let (i, r) = self.thumb_boxes.iter().filter(|b| b.1.intersects(area)).min_by_key(|b| d(&b.1))?;
        let after = if p.y > r.max.y { true } else if p.y < r.min.y { false } else if big { p.x > r.center().x } else { p.y > r.center().y };
        Some(i + after as usize)
    }
    /// Thumbnails: one column in the sidebar, a full grid when organizing.
    pub fn thumbnails(&mut self, ui: &mut Ui, big: bool, out: &mut Vec<Act>) {
        let tw = self.thumb * if big { 1.33 } else { 1. };
        let cell = vec2(tw + 20., tw * 1.3 + 34.);
        let cols = if big { ((ui.available_width() - 10.) / cell.x).floor().max(1.) as usize } else { 1 };
        if big { self.grid_cols = cols; }
        let n = self.sizes.len();
        let rows = n.div_ceil(cols);
        let area = ui.available_rect_before_wrap();
        self.thumb_area = Some((area, big));
        self.thumb_boxes.clear();
        let held = self.file_over.or(ui.input(|x| x.pointer.hover_pos()).filter(|_| self.page_drag.is_some())).filter(|p| area.contains(*p));
        let mut budget = 2;
        let mut menu = None;
        let current = self.page;
        let mut sa = egui::ScrollArea::vertical().id_salt((self.id, big)).auto_shrink(false);
        // Keep the page being gone to in view, without moving pictures that are already showing.
        if let Some(p) = self.thumb_follow.take() {
            let (seen, h) = self.thumb_seen[big as usize];
            let row = cell.y + ui.spacing().item_spacing.y;
            let top = (p / cols) as f32 * row;
            if h > 0. && (top < seen || top + row > seen + h) {
                sa = sa.vertical_scroll_offset((top - (h - row) / 2.).max(0.));
            }
        }
        let shown = sa.show_rows(ui, cell.y, rows, |ui, range| {
            // Holding near an edge scrolls, to reach pages out of view.
            if let Some(p) = held {
                let push = if p.y < area.min.y + 45. { 14. } else if p.y > area.max.y - 45. { -14. } else { 0. };
                if push != 0. {
                    ui.scroll_with_delta(vec2(0., push));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
                }
            }
            for row in range {
                ui.horizontal(|ui| {
                    if !big {
                        ui.add_space(((ui.available_width() - cell.x) / 2.).max(0.));
                    }
                    ui.spacing_mut().item_spacing.x = 0.;
                    for i in row * cols..((row + 1) * cols).min(n) {
                        let (r, resp) = ui.allocate_exact_size(cell, Sense::click_and_drag());
                        if !self.thumbs.contains_key(&i) && budget > 0 {
                            budget -= 1;
                            let s = self.sizes[i];
                            if let Ok(img) = self.pdf.render(i, (tw as f64 * 1.5) / s.0.max(s.1 / 1.3), true, false) {
                                let c = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                                self.thumbs.insert(i, ui.ctx().load_texture(format!("t{}-{i}", self.id), c, egui::TextureOptions::LINEAR));
                            }
                            ui.ctx().request_repaint();
                        }
                        let on = self.picked.contains(&i);
                        if on {
                            ui.painter().rect_filled(r.shrink(2.), 6., ui.visuals().selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r.shrink(2.), 6., ui.visuals().widgets.hovered.bg_fill);
                        }
                        let s = self.sizes[i];
                        let z = (tw as f64 / s.0).min(tw as f64 * 1.3 / s.1);
                        let pr = egui::Rect::from_center_size(pos2(r.center().x, r.min.y + 8. + tw * 0.65), vec2((s.0 * z) as f32, (s.1 * z) as f32));
                        ui.painter().rect_filled(pr, 0., Color32::WHITE);
                        if let Some(t) = self.thumbs.get(&i) {
                            ui.painter().image(t.id(), pr, egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                        }
                        let here = i == current && !big;
                        ui.painter().rect_stroke(pr, 0., Stroke::new(if here { 2.0_f32 } else { 1.0 }, if here { theme::ACCENT } else { Color32::from_black_alpha(50) }), StrokeKind::Outside);
                        ui.painter().text(pos2(r.center().x, r.max.y - 13.), egui::Align2::CENTER_CENTER, { let l = self.pdf.page_label(i); if l == (i + 1).to_string() { l } else { format!("{l}  ({})", i + 1) } }, egui::FontId::proportional(12.), ui.visuals().text_color());
                        if resp.clicked() || resp.secondary_clicked() || resp.drag_started() {
                            self.on_thumbs = true;
                            self.sel = None;
                            self.text_sel = None;
                        }
                        if resp.secondary_clicked() && !self.picked.contains(&i) {
                            self.picked = [i].into();
                        }
                        resp.context_menu(|ui| {
                            let n = self.picked.len();
                            let s = |n: usize| if n == 1 { "page".to_string() } else { format!("{n} pages") };
                            let mut b = |ui: &mut Ui, t: String, key: &str, j: PageJob| {
                                if ui.add(egui::Button::new(t).shortcut_text(key)).clicked() {
                                    menu = Some(j);
                                    ui.close_menu();
                                }
                            };
                            ui.set_min_width(200.);
                            if !self.read_only {
                                b(ui, format!("Cut {}", s(n)), "Ctrl+X", PageJob::Cut);
                                b(ui, format!("Copy {}", s(n)), "Ctrl+C", PageJob::Copy);
                                if self.pasteable > 0 {
                                    b(ui, format!("Paste {} before", s(self.pasteable)), "", PageJob::Paste(*self.picked.first().unwrap_or(&i)));
                                    b(ui, format!("Paste {} after", s(self.pasteable)), "Ctrl+V", PageJob::Paste(self.picked.last().unwrap_or(&i) + 1));
                                }
                                b(ui, format!("Duplicate {}", s(n)), "Ctrl+D", PageJob::Duplicate);
                                b(ui, format!("Delete {}", s(n)), "Del", PageJob::Delete);
                                ui.separator();
                                b(ui, "Turn Left".into(), "", PageJob::Turn(-1));
                                b(ui, "Turn Right".into(), "", PageJob::Turn(1));
                                b(ui, "Turn Upside Down".into(), "", PageJob::Turn(2));
                                b(ui, "Flip Left to Right".into(), "", PageJob::Flip(true));
                                b(ui, "Flip Top to Bottom".into(), "", PageJob::Flip(false));
                                ui.separator();
                            }
                            if !self.read_only { b(ui, format!("Save {} as a new PDF…", s(n)), "", PageJob::Save); }
                            b(ui, format!("Print {}", s(n)), "", PageJob::Print);
                        });
                        if resp.clicked() {
                            let m = ui.input(|x| x.modifiers);
                            if m.shift && !self.picked.is_empty() {
                                let a = *self.picked.first().unwrap();
                                self.picked = (a.min(i)..=a.max(i)).collect();
                            } else if m.command {
                                if !self.picked.remove(&i) { self.picked.insert(i); }
                            } else {
                                self.picked = [i].into();
                            }
                            if !big { self.go(i); }
                        }
                        if resp.double_clicked() && big {
                            self.grid = false;
                            self.go(i);
                        }
                        if resp.drag_started() && !self.read_only {
                            self.page_drag = Some(i);
                            if !self.picked.contains(&i) { self.picked = [i].into(); }
                        }
                        self.thumb_boxes.push((i, r));
                    }
                });
            }
        });
        self.thumb_seen[big as usize] = (shown.state.offset.y, shown.inner_rect.height());
        // Small pictures of pages far from view aren't worth their memory.
        if self.thumbs.len() > 120 {
            if let (Some(a), Some(b)) = (self.thumb_boxes.iter().map(|b| b.0).min(), self.thumb_boxes.iter().map(|b| b.0).max()) {
                self.thumbs.retain(|i, _| *i + 30 >= a && *i <= b + 30);
            }
        }
        let free = self.keys_on && self.sel.is_none() && self.typing.is_none() && self.form_page.is_none() && ui.memory(|m| m.focused().is_none());
        if let (true, Some(last)) = (free && !self.read_only && (self.on_thumbs || big), self.picked.last()) {
            let paste = PageJob::Paste(last + 1);
            let ready = self.pasteable > 0;
            menu = menu.or(ui.input(|x| x.events.iter().find_map(|e| match e {
                Event::Key { key: Key::Delete | Key::Backspace, pressed: true, .. } => Some(PageJob::Delete),
                Event::Key { key: Key::D, pressed: true, modifiers, .. } if modifiers.command => Some(PageJob::Duplicate),
                Event::Copy => Some(PageJob::Copy),
                Event::Cut => Some(PageJob::Cut),
                Event::Paste(t) if ready && pasted_files(t).is_none() => Some(paste),
                _ => None,
            })));
        }
        // Copied pages and files can be pasted without picking a thumbnail first.
        if menu.is_none() && free && !self.read_only {
            let at = self.target_pages().last().map_or(0, |p| p + 1);
            match ui.input(|x| x.events.iter().find_map(|e| match e { Event::Paste(t) => Some(t.clone()), _ => None })) {
                Some(t) if self.pasteable > 0 && t.trim() == self.paste_tag => menu = Some(PageJob::Paste(at)),
                Some(t) => if let Some(f) = pasted_files(&t) { out.push(Act::Files(f, at)); },
                None => {}
            }
        }
        if let Some(j) = menu {
            out.push(Act::Pages(j));
            // The boxes above belong to the old pages.
            self.page_drag = None;
            ui.ctx().request_repaint();
            return;
        }
        let drop_at = held.and_then(|p| self.drop_slot(p));
        if let Some(s) = drop_at {
            let st = Stroke::new(3.0_f32, theme::ACCENT);
            let paint = ui.painter_at(area);
            let spot = |k: usize| self.thumb_boxes.iter().find(|b| b.0 == k).map(|b| b.1);
            // Draw on the side of whichever neighbour is nearest to the pointer.
            let p = held.unwrap();
            let before = s.checked_sub(1).and_then(spot).map(|r| (r, true));
            let after = spot(s).map(|r| (r, false));
            if let Some((r, end)) = [before, after].into_iter().flatten().min_by_key(|x| (x.0.distance_to_pos(p) * 100.) as i64) {
                if big { paint.vline(if end { r.max.x } else { r.min.x }, r.y_range(), st); } else { paint.hline(r.x_range(), if end { r.max.y } else { r.min.y }, st); }
            }
            if self.file_over.is_some() {
                let what = match self.guests { 0 => "Insert".to_string(), 1 => "Copy 1 page".into(), n => format!("Copy {n} pages") };
                let t = if s == 0 { format!("{what} before page 1") } else { format!("{what} after page {s}") };
                let g = paint.layout_no_wrap(t, egui::FontId::proportional(13.), Color32::WHITE);
                let at = pos2((area.center().x - g.size().x / 2.).max(area.min.x + 6.), area.min.y + 8.);
                paint.rect_filled(egui::Rect::from_min_size(at, g.size()).expand(6.), 5., theme::ACCENT);
                paint.galley(at, g, Color32::WHITE);
            }
        }
        if self.page_drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if ui.input(|i| i.pointer.any_released()) {
                self.page_drag = None;
                if let Some(d) = drop_at {
                    let pages: Vec<usize> = self.picked.iter().copied().collect();
                    let dest = d - pages.iter().filter(|p| **p < d).count();
                    if pages.iter().enumerate().any(|(k, p)| *p != dest + k) {
                        match self.pages_op(|p| p.move_pages(&pages, dest)) {
                            Ok(()) => self.picked = (dest..dest + pages.len()).collect(),
                            Err(e) => out.push(Act::Fail(crate::cli::explain(&e))),
                        }
                    }
                }
            }
        }
    }
}

/// Fill in {name}, {date} and {time}.
pub fn stamp_words(s: &str) -> String {
    let t = crate::cert::local();
    s.replace("{name}", &author()).replace("{date}", &format!("{:04}-{:02}-{:02}", t.0, t.1, t.2)).replace("{time}", &format!("{:02}:{:02}", t.3, t.4))
}
pub fn form_keys() -> egui::Id {
    egui::Id::new("form keys")
}
trait ScrollFix {
    fn scroll_source_fix(self) -> Self;
}
impl ScrollFix for egui::ScrollArea {
    /// Dragging must draw and select, not scroll.
    fn scroll_source_fix(self) -> Self {
        self.drag_to_scroll(false)
    }
}

fn w0(v: f64) -> f64 {
    v.max(0.)
}
fn new_box(page: usize, area: Rect, tip: Option<Pt>, pens: &Pens) -> Act {
    Act::Words(page, None, Box::new(TextBox { area, tip, text: String::new(), lines: vec![], size: 12., color: pens.ink }))
}
fn screen(f: egui::Rect, r: &Rect, k: f32) -> egui::Rect {
    egui::Rect::from_min_max(f.min + vec2(r.x0 as f32 * k, r.y0 as f32 * k), f.min + vec2(r.x1 as f32 * k, r.y1 as f32 * k))
}
/// Text wins over pictures, and small pictures over page-sized backgrounds.
fn pick(items: &[Item], at: Pt) -> Option<Item> {
    let hits: Vec<&Item> = items.iter().filter(|i| i.rect.grow(2.).contains(at)).collect();
    let area = |i: &&&Item| (i.rect.w() * i.rect.h() * 100.) as i64;
    hits.iter().filter(|i| i.kind != ItemKind::Image).min_by_key(area).or_else(|| hits.iter().min_by_key(area)).map(|i| (*i).clone())
}
fn armed_rect(a: &Armed, at: Pt, m: Mode, page: (f64, f64)) -> Rect {
    let (w, h) = (a.img.width() as f64, a.img.height() as f64);
    let z = if m == Mode::Sign { (page.0 * 0.28 / w).min(60. / h) } else { (0.75f64).min(page.0 * 0.5 / w).min(page.1 * 0.5 / h) };
    Rect::new(at.x - w * z / 2., at.y - h * z / 2., at.x + w * z / 2., at.y + h * z / 2.)
}
fn preview(paint: &egui::Painter, f: egui::Rect, k: f32, v: &[Pt], m: Mode, pens: &Pens) {
    let s = |p: &Pt| f.min + vec2(p.x as f32 * k, p.y as f32 * k);
    let col = |c: Rgb| Color32::from_rgb(c[0], c[1], c[2]);
    let st = Stroke::new(pens.width as f32 * k, col(pens.ink));
    let (a, b) = (s(&v[0]), s(&v[v.len() - 1]));
    let r = egui::Rect::from_two_pos(a, b);
    let fill = if pens.fill { col(pens.light) } else { Color32::TRANSPARENT };
    match m {
        Mode::Pen => { paint.line(v.iter().map(s).collect(), st); }
        Mode::Marker => { paint.line(v.iter().map(s).collect(), Stroke::new(pens.width.max(2.) as f32 * 5. * k, col(pens.light).gamma_multiply(0.5))); }
        Mode::Box => { paint.rect(r, 0., fill, st, StrokeKind::Middle); }
        Mode::Ellipse => { paint.add(egui::epaint::EllipseShape { center: r.center(), radius: r.size() / 2., fill, stroke: st }); }
        Mode::Line => { paint.line_segment([a, b], st); }
        Mode::Arrow => { paint.arrow(a, b - a, st); }
        Mode::Callout => { paint.arrow(b, a - b, Stroke::new(1.5_f32, col(pens.ink))); }
        Mode::Measure => measure(paint, f, k, &v[0], &v[v.len() - 1], pens),
        Mode::Link | Mode::Crop | Mode::Snapshot | Mode::Field(_) | Mode::TextBox | Mode::PicCrop | Mode::Certify => { paint.rect(r, 0., Color32::from_rgba_unmultiplied(14, 124, 116, 40), Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Inside); }
        Mode::Redact => { paint.rect(r, 0., Color32::from_rgba_unmultiplied(200, 30, 30, 60), Stroke::new(1.5_f32, Color32::from_rgb(200, 30, 30)), StrokeKind::Inside); }
        _ => {}
    }
}

fn tag(paint: &egui::Painter, at: Pos2, t: &str) {
    let g = paint.layout_no_wrap(t.into(), egui::FontId::proportional(13.), Color32::WHITE);
    let at = at - g.size() / 2.;
    paint.rect_filled(egui::Rect::from_min_size(at, g.size()).expand(5.), 4., theme::ACCENT);
    paint.galley(at, g, Color32::WHITE);
}
fn measure(paint: &egui::Painter, f: egui::Rect, k: f32, a: &Pt, b: &Pt, pens: &Pens) {
    let s = |p: &Pt| f.min + vec2(p.x as f32 * k, p.y as f32 * k);
    let d = (a.x - b.x).hypot(a.y - b.y) / 72.;
    let st = Stroke::new(2.0_f32, theme::ACCENT);
    paint.line_segment([s(a), s(b)], st);
    for p in [a, b] {
        paint.circle_filled(s(p), 3.5, theme::ACCENT);
    }
    let g = paint.layout_no_wrap(if pens.scale == 1. && pens.unit == "in" { format!("{d:.2} in  ·  {:.1} mm", d * 25.4) } else { format!("{:.2} {}", d * pens.scale, pens.unit) }, egui::FontId::proportional(13.), Color32::WHITE);
    let at = s(a) + (s(b) - s(a)) / 2. + vec2(10., -28.);
    paint.rect_filled(egui::Rect::from_min_size(at, g.size()).expand(5.), 4., theme::ACCENT);
    paint.galley(at, g, Color32::WHITE);
}
impl DocView {
    /// The pages picked in the thumbnails, or else the page on screen, as "3" or "2, 5-7"
    pub fn selected_range(&self) -> String {
        let v: Vec<usize> = if self.picked.len() > 1 { self.picked.iter().copied().collect() } else { vec![self.page] };
        let mut out: Vec<(usize, usize)> = vec![];
        for p in v { match out.last_mut() { Some(l) if l.1 + 1 == p => l.1 = p, _ => out.push((p, p)) } }
        out.iter().map(|(a, b)| if a == b { (a + 1).to_string() } else { format!("{}-{}", a + 1, b + 1) }).collect::<Vec<_>>().join(", ")
    }
}
