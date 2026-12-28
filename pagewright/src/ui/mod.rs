mod brain;
mod doc;
mod drops;
mod home;
pub use home::this_app;
#[cfg(test)]
pub use doc::pasted_files;
mod recover;
mod soft;
pub mod theme;

use crate::engine::*;
use crate::geom::*;
use crate::structure::{self, Field};
use crate::{cli, print, sign, speech, tools};
use anyhow::Result;
use doc::{Act, PageJob, Armed, DocView, Fit, Ghost, Mode, Paper, Pens, Sel, Side};
use egui::{vec2, Color32, Key, KeyboardShortcut, Modifiers, RichText, Ui};
use egui_phosphor::regular as ic;
use home::{short, ToolPage};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub recent: Vec<PathBuf>,
    pub dark: Option<bool>,
    /// Name put on new comments; empty leaves them unsigned
    pub author: String,
    pub spell_lang: String,
    /// Fingerprints of signers the person chose to trust
    pub trusted: Vec<String>,
    pub stamps: Vec<MyStamp>,
    /// Page last looked at, newest last
    pub places: Vec<(PathBuf, usize)>,
    pub tabs: Vec<PathBuf>,
    /// Don't bring back last session's tabs
    pub no_reopen: bool,
    /// Changed shortcuts: action and keys
    pub keys: std::collections::BTreeMap<String, String>,
    pub cert_id: String,
    /// Files made by tools, newest first, with the tool's name
    pub history: Vec<(String, PathBuf)>,
    /// Thumbnail width, 0 for the usual
    pub thumb: f32,
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct MyStamp {
    pub text: String,
    pub color: Rgb,
    /// File name in the settings folder
    pub picture: Option<String>,
}
/// Every action that can have a shortcut: name, words, keys at first
const KEYS: [(&str, &str, &str); 26] = [
    ("palette", "Find a Command", "Ctrl+K"), ("reopen", "Reopen Closed Tab", "Ctrl+Shift+T"),
    ("open", "Open", "Ctrl+O"), ("save", "Save", "Ctrl+S"), ("saveas", "Save As", "Ctrl+Shift+S"), ("print", "Print", "Ctrl+P"), ("close", "Close Tab", "Ctrl+W"), ("undo", "Undo", "Ctrl+Z"), ("redo", "Redo", "Ctrl+Y"), ("find", "Find", "Ctrl+F"),
    ("present", "Present Full Screen", "F5"), ("zoomin", "Zoom In", "Ctrl+Plus"), ("zoomout", "Zoom Out", "Ctrl+Minus"), ("zoom1", "Actual Size", "Ctrl+0"), ("split", "Side by Side", "F6"), ("spell", "Check Spelling", "F7"),
    ("select", "Select Tool", "Ctrl+1"), ("edit", "Edit Text", "Ctrl+2"), ("addtext", "Add Text", "Ctrl+3"), ("highlight", "Highlight", "Ctrl+4"), ("pen", "Draw", "Ctrl+5"), ("note", "Note", "Ctrl+6"), ("textbox", "Text Box", ""), ("sign", "Sign", ""), ("redact", "Redact", ""), ("measure", "Measure", ""),
];
fn parse_keys(s: &str) -> Option<KeyboardShortcut> {
    let mut m = Modifiers::NONE;
    let mut key = None;
    for p in s.split('+').map(str::trim) {
        match p {
            "Ctrl" => m = m | Modifiers::COMMAND,
            "Shift" => m = m | Modifiers::SHIFT,
            "Alt" => m = m | Modifiers::ALT,
            p => key = Key::from_name(p),
        }
    }
    Some(KeyboardShortcut::new(m, key?))
}
fn cfg_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("pagewright")
}
impl Config {
    fn load() -> Config {
        std::fs::read(cfg_dir().join("settings.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }
    fn save(&self) {
        let _ = std::fs::create_dir_all(cfg_dir());
        let _ = std::fs::write(cfg_dir().join("settings.json"), serde_json::to_vec_pretty(self).unwrap_or_default());
    }
}

#[derive(Clone, PartialEq)]
pub enum Pick {
    Open,
    ToolFiles,
    ToolDir,
    ToolOpt(&'static str),
    /// A file for one step of a batch action
    StepOpt(usize, &'static str),
    ToolFolder(&'static str),
    Attach,
    SaveAttachment(u64, usize),
    Image,
    SignImage,
    InsertPdf,
    ReplacePicture,
    StampPicture,
    Media,
    People,
    SavePublic(Vec<u8>),
    SaveLocked,
    CertId,
    SaveSigned,
    SaveAs(u64),
    Extract(u64),
}
#[derive(Clone, Copy, PartialEq)]
enum SignTab {
    Draw,
    Type,
    Photo,
}
enum Modal {
    Password { path: PathBuf, buf: String, wrong: bool, lost: Option<recover::Lost> },
    Resize(Box<Sizer>),
    Close(u64),
    Quit,
    Redact { id: u64, save_as: bool },
    Note { page: usize, index: Option<usize>, at: Pt, text: String },
    Sign { tab: SignTab, strokes: Vec<Vec<(f32, f32)>>, name: String, photo: Option<Armed>, blue: bool },
    #[cfg(not(windows))]
    Print(Box<PrintBox>),
    /// Everything the app can do, by name
    Palette { text: String, at: usize },
    /// Words the OCR was unsure about
    Review { doc: u64, version: usize, words: Vec<crate::more::Word>, doubt: Vec<usize>, at: usize, look: Option<(usize, egui::TextureHandle)> },
    /// A tool run on the open document itself
    Quick(Box<ToolPage>),
    Lock { new: String, again: String },
    /// Lock to certain people: name and certificate of each
    People { list: Vec<(String, Vec<u8>)>, password: String },
    /// Open a file that is locked that way
    UseId { path: PathBuf, password: String },
    Certify { spot: crate::cert::Spot, password: String, reason: String, place: String },
    Stamp { text: String, color: Rgb },
    /// Action waiting for its new keys
    Settings(Option<&'static str>),
    About,
    /// The record of errors on this computer, and whether it was just copied
    Errors(bool),
    /// A newer version to offer
    Update(crate::update::Release),
    /// Installed: restart into this program
    Updated(PathBuf, String),
    Link { page: usize, rect: Rect, url: String, to: usize, web: bool },
    Crop { page: usize, rect: Rect },
    Field { page: usize, rect: Rect, kind: Field, name: String, options: String, required: bool, date: bool, calc: usize, of: Vec<(String, bool)> },
    Words { page: usize, index: Option<usize>, b: Box<structure::TextBox> },
    Reply { page: usize, index: usize, to: String, text: String },
    Signs(Vec<crate::cert::Checked>, &'static str),
    Scan(Box<ToolPage>),
    /// Misspelled words (page, word), the one shown, its suggestions, what to write instead
    Spell { list: Vec<(usize, String)>, at: usize, ideas: Vec<String>, fix: String },
    Layers(Vec<(lopdf::ObjectId, String, bool)>),
    Labels { look: Option<char>, prefix: String, start: i64, pages: Vec<usize> },
    Access(Box<crate::access::Facts>),
    Blanks(Vec<(usize, crate::forms::Blank)>),
    /// Year and month on show
    Calendar(i64, u64),
    Recover(Vec<recover::Lost>),
    Bookmark { index: Option<usize>, title: String },
    Info { v: [String; 4], facts: String },
    Files(Vec<(String, usize)>),
}
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Edit,
    Comment,
    Forms,
    Pages,
    Protect,
    View,
}
#[cfg(not(windows))]
struct PrintBox {
    list: Vec<String>,
    which: usize,
    copies: u32,
    pages: String,
    fit: bool,
    choices: Vec<print::Choice>,
    /// Number in the list of pages being printed
    at: usize,
    look: Option<(String, egui::TextureHandle)>,
}
/// A second, read-only look at a document.
struct Split {
    of: u64,
    version: usize,
    view: Box<DocView>,
    together: bool,
}
struct Toast {
    text: String,
    bad: bool,
    until: f64,
}

const SUMS: [(&str, &str); 6] = [("", "Typed In by Hand"), ("SUM", "Sum"), ("PRD", "Product"), ("AVG", "Average"), ("MIN", "Smallest"), ("MAX", "Largest")];

/// Files on their way to becoming pages.
enum Piece {
    File(PathBuf),
    Sheets(Vec<(PathBuf, f64)>),
    /// A finished PDF, and what the tool had to say
    Done(Vec<u8>, Vec<String>),
}
#[derive(Clone)]
enum Goal {
    /// Look for headers made by other programs
    Found(u64, usize),
    /// This version of this document went to this file
    Save(u64, usize, PathBuf),
    /// These files went into this document (at this version) before this page
    Put(u64, usize, Vec<PathBuf>, usize),
    /// Into this document, before this page
    Insert(u64, usize),
    /// Swap this document's contents, if it is still at this version
    Replace(u64, usize, &'static str),
    /// Recognized words to look over
    Words(u64, usize),
    /// A new document per file
    Open,
    /// Looking for a newer version (None), or installing this one
    Update(Option<crate::update::Release>),
}
/// LibreOffice or a scanner at work.
struct Work {
    rx: mpsc::Receiver<Result<(Vec<(String, Piece)>, tools::Scratch)>>,
    goal: Goal,
    what: String,
    tick: home::Tick,
    shown: f64,
    since: f64,
}
/// Header, page numbers or watermark for the open document, shown live.
struct Panel {
    /// Those Pagewright put there, and the one being worked on
    mine: Vec<(String, std::collections::BTreeMap<String, String>)>,
    slot: String,
    looking: bool,
    /// Already on screen; the preview comes after that
    seen: u8,
    /// Headers and footers from other programs
    found: Vec<crate::engine::margins::Found>,
    /// The one of those being changed
    old: Option<crate::engine::margins::Found>,
    /// Version of the document `found` is about
    looked: usize,
    doc: u64,
    t: ToolPage,
    /// The document has one already
    had: bool,
    /// Document version and settings last shown
    key: (usize, String),
    problem: Option<String>,
    /// Worth knowing, but Add still works
    warn: Option<String>,
}

/// The Resize pages window
struct Sizer {
    custom: bool,
    /// Number in `tools::PAPER`
    paper: usize,
    /// Custom size in points
    wide: f64,
    high: f64,
    way: u8,
    keep: bool,
    /// All, this one, or the list
    which: u8,
    list: String,
    half: usize,
    unit: usize,
    here: usize,
    /// Page in the preview
    at: usize,
    pic: Option<(usize, egui::TextureHandle)>,
}
impl Sizer {
    /// Width, height, and landscape or not (None: as each page is)
    fn target(&self) -> (f64, f64, Option<bool>) {
        if self.custom { return (self.wide, self.high, Some(self.wide > self.high)); }
        let p = tools::PAPER[self.paper];
        (p.2, p.3, match self.way { 1 => Some(false), 2 => Some(true), _ => None })
    }
    fn size(&self, was: (f64, f64)) -> (f64, f64) {
        let (w, h, way) = self.target();
        if way.unwrap_or(was.0 > was.1) { (w.max(h), w.min(h)) } else { (w.min(h), w.max(h)) }
    }
    fn pages(&self, n: usize) -> Result<Vec<usize>> {
        let l = match self.which { 1 => (self.here + 1).to_string(), 2 if self.list.trim().is_empty() => anyhow::bail!("Type the pages to resize, such as 2-8."), 2 => self.list.clone(), _ => String::new() };
        let v: Vec<usize> = tools::parse_subset(&l, n)?.0.into_iter().map(|p| p.1).filter(|p| match self.half { 1 => p % 2 == 0, 2 => p % 2 == 1, _ => true }).collect();
        if v.is_empty() { anyhow::bail!("There are no such pages in that range."); }
        Ok(v)
    }
}
/// One header or footer in the panel's list
#[derive(Clone, Default)]
struct Entry {
    name: String,
    slot: String,
    /// Page range as typed
    range: String,
    from: usize,
    old: Option<crate::engine::margins::Found>,
}
impl Entry {
    fn new(slot: String) -> Entry {
        Entry { slot, ..Default::default() }
    }
}
/// What a header, number or watermark says
fn tag(o: &std::collections::BTreeMap<String, String>) -> Option<String> {
    ["tl", "tc", "tr", "bl", "bc", "br", "text", "format"].iter().filter_map(|k| o.get(*k)).find(|v| !v.trim().is_empty()).map(|v| short(v, 24))
}
impl Panel {
    /// Pagewright's own and those of other programs, in the order of their pages
    fn entries(&self) -> Vec<Entry> {
        let first = |r: &str| r.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<usize>().map_or(0, |n| n.saturating_sub(1));
        let mut v: Vec<Entry> = self.mine.iter().enumerate().map(|(n, (slot, o))| {
            let range = o.get("pages").cloned().unwrap_or_default();
            Entry { name: tag(o).unwrap_or(format!("Number {}", n + 1)), slot: slot.clone(), from: first(&range), range, old: None }
        }).collect();
        v.extend(self.found.iter().map(|f| Entry { name: short(&f.code, 24), slot: String::new(), range: f.range.clone(), from: f.from, old: Some(f.clone()) }));
        v.sort_by_key(|e| e.from);
        v
    }
    /// Show this one's settings; without a name, an empty one that keeps the style.
    fn turn_to(&mut self, e: Entry) {
        let id = self.t.tool.id;
        let boxes = ["tl", "tc", "tr", "bl", "bc", "br", "pages"];
        self.had = false;
        match e.old {
            Some(f) => {
                for k in boxes { self.t.opts.insert(k.into(), String::new()); }
                let mut set = |k: &str, v: String| self.t.opts.insert(k.into(), v);
                set(&format!("{}{}", if f.top { 't' } else { 'b' }, f.side), f.code.clone());
                set("pages", f.range.clone());
                set("first", f.first.to_string());
                if let Some((font, size, c, bold, italic)) = f.style.clone() {
                    set("font", font);
                    set("size", format!("{}", (size * 2.).round() / 2.));
                    set("color", format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
                    set("look", match (bold, italic) { (true, true) => "bolditalic", (true, _) => "bold", (_, true) => "italic", _ => "regular" }.into());
                }
                self.slot = tools::free_slot(id, &self.mine);
                self.old = Some(f);
            }
            None => {
                self.old = None;
                match self.mine.iter().find(|m| m.0 == e.slot) {
                    Some(m) => { self.t.opts.extend(m.1.clone()); self.had = true; }
                    // A new one starts as a copy of what was there, on the pages after it,
                    // so a run of exhibit footers only needs the letter changed.
                    None => {
                        let pages = self.t.opts.get("pages").cloned().unwrap_or_default();
                        if let Some(next) = next_range(&pages, self.t.count) { self.t.opts.insert("pages".into(), next); }
                        if id == "header" { self.t.opts.insert("first".into(), "1".into()); }
                    }
                }
                self.slot = e.slot;
            }
        }
        self.key.0 = 0;
    }
}

pub struct App {
    /// When open files were last checked
    watched: f64,
    work: Vec<Work>,
    panel: Option<Panel>,
    recovery: recover::Recovery,
    lost: Vec<recover::Lost>,
    /// Pages being dragged to another PDF
    carry: Option<(u64, Vec<usize>)>,
    radio: String,
    closed: Vec<PathBuf>,
    has_menu: Option<bool>,
    pub find_tool: String,
    find_mark: String,
    split: Option<Split>,
    signed_bytes: Vec<u8>,
    /// Media files being played, removed on exit
    playing: Vec<tools::Scratch>,
    /// Tabs and pages as last written down
    noted: (f64, Vec<(PathBuf, usize)>),
    leaving: bool,
    filter: (String, &'static str, bool),
    /// Pages copied with Ctrl+C, as a small PDF
    copied: Option<(Pdf, usize)>,
    copied_tag: String,
    /// When the copied pages that all Pagewright windows share were last read or written
    copied_at: Option<std::time::SystemTime>,
    copied_mine: bool,
    ctx: egui::Context,
    cfg: Config,
    dark: bool,
    docs: Vec<DocView>,
    active: Option<u64>,
    last_doc: usize,
    next_id: u64,
    tool: Option<ToolPage>,
    mode: Mode,
    pens: Pens,
    modal: Option<Modal>,
    toasts: Vec<Toast>,
    tx: mpsc::Sender<(Pick, Vec<PathBuf>)>,
    rx: mpsc::Receiver<(Pick, Vec<PathBuf>)>,
    after_open: Option<(Mode, bool)>,
    after_save: Option<u64>,
    /// Asked for while the same document was still being saved
    save_next: Option<(u64, PathBuf)>,
    quitting: bool,
    tab: Tab,
    voice: Option<speech::Voice>,
    match_case: bool,
    drops: drops::Drops,
}

fn ext(p: &Path) -> String {
    p.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}
fn to_tex(ctx: &egui::Context, name: &str, img: &RgbaImage) -> egui::TextureHandle {
    let small = if img.width().max(img.height()) > 1500 { let z = 1500. / img.width().max(img.height()) as f32; image::imageops::thumbnail(img, ((img.width() as f32 * z) as u32).max(1), ((img.height() as f32 * z) as u32).max(1)) } else { img.clone() };
    ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw()), egui::TextureOptions::LINEAR)
}


fn viewport() -> Result<egui::ViewportBuilder, String> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon-256.png")).map_err(|e| e.to_string())?;
    Ok(egui::ViewportBuilder::default().with_title("Pagewright").with_app_id("pagewright").with_inner_size([1240., 840.]).with_min_inner_size([760., 520.]).with_icon(icon).with_drag_and_drop(true))
}

pub fn run(files: Vec<PathBuf>) -> Result<(), String> {
    let opts = eframe::NativeOptions { viewport: viewport()?, ..Default::default() };
    eframe::run_native("pagewright", opts, Box::new(move |cc| Ok(Box::new(brain::Host::new(cc, files)?)))).map_err(|e| format!("Could not open a window: {e}"))
}
/// Same window without any graphics driver.
pub fn run_software(files: Vec<PathBuf>) -> Result<(), String> {
    soft::run(files).map_err(|e| format!("Could not open a window: {e}"))
}

impl App {
    fn new(ctx: &egui::Context, files: Vec<PathBuf>, drops: drops::Drops, dark: bool) -> App {
        theme::fonts(ctx);
        // Ctrl +/- zooms the page, not the whole interface.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let cfg = Config::load();
        let dark = cfg.dark.unwrap_or(dark);
        theme::apply(ctx, dark);
        let (tx, rx) = mpsc::channel();
        let signature = image::open(cfg_dir().join("signature.png")).ok().map(|i| { let img = i.to_rgba8(); Armed { tex: to_tex(ctx, "sig", &img), img, jpeg: None } });
        let c2 = ctx.clone();
        let lang = if cfg.spell_lang.is_empty() { "en_US".to_string() } else { cfg.spell_lang.clone() };
        crate::spell::set(&lang);
        std::thread::spawn(move || {
            crate::fonts::load();
            theme::world(&c2);
            crate::history::give_back();
            c2.request_repaint();
        });
        *AUTHOR.lock().unwrap() = cfg.author.clone();
        let (recovery, lost) = recover::Recovery::start(&cfg_dir().join("recovery"));
        let modal = (!lost.is_empty()).then_some(Modal::Recover(lost));
        let mut a = App {
            watched: 0.,
            work: vec![], panel: None, recovery, lost: vec![], carry: None, radio: String::new(), closed: vec![], has_menu: None, find_tool: String::new(), find_mark: String::new(), split: None, signed_bytes: vec![], playing: vec![], noted: (0., vec![]), leaving: false, filter: (String::new(), "", false), copied: None, copied_tag: String::new(), copied_at: None, copied_mine: false,
            ctx: ctx.clone(), cfg, dark, docs: vec![], active: None, last_doc: 0, next_id: 1, tool: None, mode: Mode::Select,
            pens: Pens { ink: [0xC6, 0x28, 0x28], light: [0xFF, 0xE0, 0x4D], width: 2., fill: false, paragraphs: true, text: Style::default(), stamp: "APPROVED".into(), stamp_pic: None, area: false, scale: 1., unit: "in".into(), image: None, signature },
            modal, toasts: vec![], tx, rx, after_open: None, after_save: None, save_next: None, quitting: false, tab: Tab::Edit, voice: None, match_case: false, drops,
        };
        if let Err(e) = crate::ffi::init() {
            a.fail(e);
        }
        // From the file manager's menu: --tool compress a.pdf b.pdf
        let mut files = files;
        if files.first().is_some_and(|f| f.as_os_str() == "--tool") {
            let id = files.get(1).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some(t) = tools::find(&id) {
                let mut t = ToolPage::new(t);
                t.add(files.drain(..).skip(2).collect());
                a.tool = Some(t);
            }
            return a;
        }
        if files.is_empty() && !a.cfg.no_reopen {
            // Locked ones would each ask for a password; leave those to Recent.
            for f in a.cfg.tabs.clone().into_iter().filter(|f| Pdf::open(f, None).is_ok()).take(20) { a.open_path(f, None); }
            a.toasts.clear();
        }
        files.into_iter().for_each(|f| a.open_path(f, None));
        a
    }
    /// Hand the open PDF to FicShelf, the reading library that ships with
    /// Pagewright. FicShelf reads the file from disk, so unsaved changes have
    /// to be saved first. It opens with "Add To Library" if it isn't there.
    fn open_in_ficshelf(&mut self) {
        let Some(d) = self.doc() else { return };
        let (path, dirty) = (d.path.clone(), d.dirty);
        let lib = if crate::host().is_some() { "the library" } else { "FicShelf" };
        let Some(path) = path else { return self.say(format!("Save this PDF first, then open it in {lib}.")) };
        if dirty { return self.say(format!("Save your changes first, then open it in {lib}.")); }
        if crate::host().is_some() {
            return if crate::open_library(Some(&path), &[]) { self.say("Opened in the library.") } else { self.fail("Could not open the library.") };
        }
        let Some(exe) = ficshelf_exe() else { return };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg(&path);
        // From inside an AppImage, its bundled-library settings would be
        // inherited by FicShelf and could break its own.
        if std::env::var_os("APPIMAGE").is_some() {
            for v in ["LD_LIBRARY_PATH", "GTK_PATH", "GIO_MODULE_DIR", "GDK_PIXBUF_MODULE_FILE", "GSETTINGS_SCHEMA_DIR", "XDG_DATA_DIRS"] { cmd.env_remove(v); }
        }
        match cmd.spawn() {
            Ok(mut child) => {
                // Collected when it exits, so it doesn't linger as a defunct process.
                std::thread::spawn(move || child.wait().ok());
                self.say("Opened in FicShelf.")
            }
            Err(e) => self.fail(format!("Could not start FicShelf: {e}")),
        }
    }
    fn say(&mut self, t: impl Into<String>) {
        let until = self.ctx.input(|i| i.time) + 6.;
        self.toasts.push(Toast { text: t.into(), bad: false, until });
    }
    pub fn fail(&mut self, t: impl Into<String>) {
        let until = self.ctx.input(|i| i.time) + 12.;
        let text = t.into();
        crate::errlog::record("Error", &text);
        self.toasts.push(Toast { text, bad: true, until });
    }
    fn check<T>(&mut self, r: Result<T>) -> Option<T> {
        r.map_err(|e| self.fail(cli::explain(&e))).ok()
    }
    fn doc(&mut self) -> Option<&mut DocView> {
        let a = self.active?;
        self.docs.iter_mut().find(|d| d.id == a)
    }
    fn by_id(&mut self, id: u64) -> Option<&mut DocView> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    /// File dialogs run on their own thread so the window keeps responding.
    pub fn pick(&mut self, what: Pick) {
        let mut d = rfd::FileDialog::new();
        let cur = match &what { Pick::SaveAs(i) | Pick::Extract(i) => self.by_id(*i).map(|d| (d.path.clone(), d.title.clone())), _ => None };
        if let Some(dir) = cur.as_ref().and_then(|c| c.0.as_ref()).or(self.cfg.recent.first()).and_then(|p| p.parent()).filter(|p| p.is_dir()) {
            d = d.set_directory(dir);
        }
        d = match &what {
            Pick::Open | Pick::InsertPdf => {
                let all: Vec<&str> = ["pdf"].iter().chain(tools::OFFICE_EXT).chain(tools::IMG_EXT).copied().collect();
                let both = |v: &[&str]| -> Vec<String> { v.iter().flat_map(|e| [e.to_string(), e.to_uppercase()]).collect() };
                let d = if what == Pick::Open { d.add_filter("PDF", &both(&["pdf"])).add_filter("PDF, Office, pictures", &both(&all)) } else { d.add_filter("PDF, Office, pictures", &both(&all)).add_filter("PDF", &both(&["pdf"])) };
                d.add_filter("Documents and Spreadsheets", &both(tools::OFFICE_EXT)).add_filter("Pictures", &both(tools::IMG_EXT))
            }
            Pick::ToolFiles => { let e = self.tool.as_ref().map(|t| t.exts()).unwrap_or(&["pdf"]); if e.is_empty() { d } else { d.add_filter("Files", e) } }
            Pick::Media => d.add_filter("Video, sound, 3D", &structure::MEDIA),
            Pick::People => d.add_filter("Certificate", &["cer", "crt", "pem", "der"]),
            Pick::SavePublic(_) => d.add_filter("Certificate", &["cer"]).set_file_name("My certificate.cer"),
            Pick::SaveLocked => { let t = self.doc().map(|d| d.title.clone()).unwrap_or_default(); d.add_filter("PDF", &["pdf"]).set_file_name(format!("{} locked.pdf", t.trim_end_matches(".pdf"))) }
            Pick::CertId => d.add_filter("Digital ID", &["p12", "pfx"]),
            Pick::SaveSigned => { let t = self.doc().map(|d| d.title.clone()).unwrap_or_default(); d.add_filter("PDF", &["pdf"]).set_file_name(format!("{} signed.pdf", t.trim_end_matches(".pdf"))) }
            Pick::Image | Pick::SignImage | Pick::ReplacePicture | Pick::StampPicture => d.add_filter("Pictures", tools::IMG_EXT),
            Pick::ToolDir | Pick::ToolFolder(_) | Pick::Attach => d,
            Pick::ToolOpt(k) | Pick::StepOpt(_, k) => {
                let ext = tools::TOOLS.iter().flat_map(|t| t.opts).find_map(|o| match o { tools::Opt::File(x, _, e) if x == k => Some(*e), _ => None }).unwrap_or(&[]);
                d.add_filter("Files", ext)
            }
            Pick::SaveAttachment(id, n) => {
                let name = self.by_id(*id).and_then(|d| d.read_struct(|x| structure::attachments(x)).ok()).and_then(|v| v.into_iter().nth(*n)).map(|f| f.0).unwrap_or_default();
                // A file name from inside a PDF must not choose a folder.
                d.set_file_name(Path::new(&name.replace('\\', "/")).file_name().unwrap_or_default().to_string_lossy())
            }
            Pick::SaveAs(_) | Pick::Extract(_) => {
                let t = cur.map(|c| c.1).unwrap_or_default();
                let t = if matches!(what, Pick::Extract(_)) { format!("{} pages.pdf", t.trim_end_matches(".pdf")) } else { t };
                d.add_filter("PDF", &["pdf"]).set_file_name(t)
            }
        };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = match what {
                Pick::Open | Pick::ToolFiles | Pick::InsertPdf => d.pick_files(),
                Pick::ToolDir | Pick::ToolFolder(_) => d.pick_folder().map(|p| vec![p]),
                Pick::SaveAs(_) | Pick::Extract(_) | Pick::SaveSigned | Pick::SavePublic(_) | Pick::SaveLocked => d.save_file().map(|p| vec![if p.extension().is_none() { p.with_extension("pdf") } else { p }]),
                Pick::SaveAttachment(..) => d.save_file().map(|p| vec![p]),
                _ => d.pick_file().map(|p| vec![p]),
            };
            let _ = tx.send((what, r.unwrap_or_default()));
            ctx.request_repaint();
        });
    }
    fn picked(&mut self, what: Pick, files: Vec<PathBuf>) {
        if files.is_empty() {
            match what {
                Pick::Open => self.after_open = None,
                Pick::SaveAs(_) => (self.after_save, self.quitting) = (None, false),
                _ => {}
            }
            return;
        }
        match what {
            Pick::Open => files.into_iter().for_each(|f| self.open_path(f, None)),
            Pick::ToolFiles => {
                if let Some(t) = &mut self.tool { t.add(files); }
            }
            Pick::ToolDir => {
                if let Some(t) = &mut self.tool { t.out = files.into_iter().next(); }
            }
            Pick::StepOpt(n, k) => {
                if let Some(s) = self.tool.as_mut().and_then(|t| t.steps.get_mut(n)) { s.opts.insert(k.into(), files[0].to_string_lossy().into_owned()); }
            }
            Pick::ToolOpt(k) | Pick::ToolFolder(k) => {
                let t = self.panel.as_mut().map(|p| &mut p.t).or(self.tool.as_mut());
                if let Some(t) = t { t.opts.insert(k.into(), files[0].to_string_lossy().into_owned()); }
            }
            Pick::Attach => {
                let name = files[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
                let r = std::fs::read(&files[0]).map_err(anyhow::Error::from).and_then(|b| self.doc().map_or(Ok(()), |d| d.op(None, |p| p.restructure(|x| structure::attach(x, &name, b)))));
                if self.check(r).is_some() { self.show_files(); }
            }
            Pick::SaveAttachment(id, n) => {
                let r = self.by_id(id).map(|d| d.read_struct(|x| structure::attachments(x)).and_then(|v| match v.into_iter().nth(n) { Some(f) => tools::write_atomic(&files[0], &f.1), None => anyhow::bail!("That attachment is gone.") }));
                if let Some(Some(())) = r.map(|r| self.check(r)) { self.say(format!("Saved {}", files[0].display())); }
            }
            Pick::Image => {
                if let Some((img, jpeg)) = self.check(tools::load_image(&files[0])) {
                    self.pens.image = Some(Armed { tex: to_tex(&self.ctx, "img", &img), img, jpeg });
                    self.mode = Mode::Image;
                    self.say("Click the page where the picture should go.");
                }
            }
            Pick::Media => {
                let name = files[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
                let r = std::fs::metadata(&files[0]).map_err(anyhow::Error::from).and_then(|m| if m.len() > 500 << 20 { anyhow::bail!("That file is over 500 MB, which is too big to put in a PDF.") } else { Ok(std::fs::read(&files[0])?) });
                if let Some(data) = self.check(r) {
                    let done = self.doc().map(|d| {
                        let p = d.page;
                        let (w, h) = d.sizes[p];
                        let bw = (w * 0.6).min(320.);
                        let r = Rect::new((w - bw) / 2., (h - bw * 0.56) / 2., (w + bw) / 2., (h + bw * 0.56) / 2.);
                        d.op(Some(p), |x| { let v = x.view_matrix(p)?; x.restructure(|s| structure::add_media(s, p, &r, &v, &name, data))?; x.enable_form(); Ok(()) })
                    });
                    if done.and_then(|r| self.check(r)).is_some() { self.set_mode(Mode::Select); self.say("Drag it where you want it. Double-click plays it."); }
                }
            }
            Pick::People => {
                let mut new = vec![];
                for f in &files {
                    let r = std::fs::read(f).map_err(anyhow::Error::from).and_then(|d| crate::cert::read_public(&d));
                    new.extend(self.check(r));
                }
                if let Some(Modal::People { list, .. }) = &mut self.modal { new.retain(|n| list.iter().all(|l| l.1 != n.1)); list.extend(new); }
            }
            Pick::SavePublic(v) => { let r = tools::write_atomic(&files[0], &v); if self.check(r).is_some() { self.say("Saved. Send this file to people who want to lock PDFs for you. It holds nothing secret."); } }
            Pick::SaveLocked => { let r = tools::write_atomic(&files[0], &std::mem::take(&mut self.signed_bytes)); if self.check(r).is_some() { self.say("Locked copy saved."); } }
            Pick::CertId => { self.cfg.cert_id = files[0].to_string_lossy().into_owned(); self.cfg.save(); }
            Pick::SaveSigned => {
                let r = tools::write_atomic(&files[0], &std::mem::take(&mut self.signed_bytes));
                if self.check(r).is_some() { self.open_path(files[0].clone(), None); self.say("Signed and saved."); }
            }
            Pick::StampPicture => {
                if let Some((img, _)) = self.check(tools::load_image(&files[0])) {
                    let name = format!("stamp-{:08x}.png", rand::random::<u32>());
                    let z = 1200. / img.width().max(img.height()) as f64;
                    let img = if z < 1. { image::imageops::resize(&img, (img.width() as f64 * z) as u32 + 1, (img.height() as f64 * z) as u32 + 1, image::imageops::FilterType::Lanczos3) } else { img };
                    let _ = std::fs::create_dir_all(cfg_dir());
                    let r = img.save(cfg_dir().join(&name)).map_err(anyhow::Error::from);
                    if self.check(r).is_some() {
                        self.cfg.stamps.push(MyStamp { text: files[0].file_stem().unwrap_or_default().to_string_lossy().into_owned(), color: [0; 3], picture: Some(name) });
                        self.cfg.save();
                        self.modal = None;
                        self.use_stamp(self.cfg.stamps.len() - 1);
                    }
                }
            }
            Pick::ReplacePicture => {
                let new = self.check(tools::load_image(&files[0]));
                let r = new.and_then(|(img, jpg)| self.doc().and_then(|d| d.change_picture(|p, i, it| p.replace_item(i, it, &img, jpg.as_deref()))));
                if let Some(r) = r { self.check(r); }
            }
            Pick::SignImage => {
                if let Some((img, _)) = self.check(tools::load_image(&files[0])) {
                    let img = sign::from_photo(&img);
                    if let Some(Modal::Sign { photo, .. }) = &mut self.modal {
                        *photo = Some(Armed { tex: to_tex(&self.ctx, "sigphoto", &img), img, jpeg: None });
                    }
                }
            }
            Pick::InsertPdf => {
                if let Some(at) = self.doc().map(|d| d.target_pages().last().map(|p| p + 1).unwrap_or(0)) { self.insert_files(&files, at); }
            }
            Pick::SaveAs(id) => {
                self.write(id, files[0].clone());
            }
            Pick::Extract(id) => {
                let r = self.by_id(id).map(|d| {
                    d.settle();
                    if d.read_only { anyhow::bail!(ERR_RESTRICTED); }
                    tools::write_atomic(&files[0], &d.pdf.extract(&d.target_pages())?)
                });
                if let Some(Some(())) = r.map(|r| self.check(r)) { self.say(format!("Saved {}", files[0].display())); }
            }
        }
    }
    fn insert_files(&mut self, files: &[PathBuf], at: usize) {
        let Some(d) = self.doc() else { return };
        d.settle();
        if d.read_only { return self.fail(ERR_RESTRICTED); }
        if !d.redactions.is_empty() { return self.fail("Apply or clear your redaction marks before rearranging pages."); }
        let (id, version, data) = (d.id, d.version(), d.data().clone());
        let list = files.to_vec();
        self.background("Inserting".into(), Goal::Put(id, version, files.to_vec(), at), move |dir, tick| {
            let base = dir.join("This PDF.pdf");
            std::fs::write(&base, &**data)?;
            let (made, notes) = home::run_job(cli::Job { tool: "insert".into(), files: [vec![base], list].concat(), out: Some(dir.join("out")), opts: [("at".to_string(), at.to_string())].into() }, tick)?;
            Ok(vec![(String::new(), Piece::Done(std::fs::read(&made[0])?, notes))])
        });
    }
    /// Turn files into pages, going through LibreOffice in the background where needed.
    fn bring(&mut self, files: Vec<PathBuf>, goal: Goal) {
        let name = |f: &Path| f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let office: Vec<String> = files.iter().filter(|f| tools::OFFICE_EXT.contains(&ext(f).as_str())).map(|f| name(f)).collect();
        if office.is_empty() {
            return self.arrived(goal, files.into_iter().map(|f| (name(&f), Piece::File(f))).collect());
        }
        self.background(format!("Converting {}", if office.len() == 1 { short(&office[0], 40) } else { format!("{} documents", office.len()) }), goal, move |dir, tick| {
            let all = files.len();
            files.into_iter().enumerate().map(|(n, f)| {
                tick.set(n as f64 / all as f64, format!("Converting {}", name(&f)));
                if !tools::OFFICE_EXT.contains(&ext(&f).as_str()) { return Ok((name(&f), Piece::File(f))); }
                let d = dir.join(n.to_string());
                std::fs::create_dir(&d)?;
                Ok((name(&f), Piece::File(tools::office(&f, &d)?)))
            }).collect()
        });
    }
    fn background(&mut self, what: String, goal: Goal, f: impl FnOnce(&Path, &home::Tick) -> Result<Vec<(String, Piece)>> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let tick = home::Tick::default();
        let mine = tick.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(tools::Scratch::new().and_then(|t| Ok((f(&t.0, &mine)?, t))));
            ctx.request_repaint();
        });
        let since = self.ctx.input(|i| i.time);
        self.work.push(Work { rx, goal, what, tick, shown: 0., since });
    }
    fn finish_work(&mut self) {
        let mut k = 0;
        while k < self.work.len() {
            match self.work[k].rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => k += 1,
                r => {
                    let w = self.work.remove(k);
                    crate::history::give_back();
                    let r = r.unwrap_or_else(|_| Err(anyhow::anyhow!("{} stopped unexpectedly.", w.what)));
                    if let (Goal::Found(..), Err(_)) = (&w.goal, &r) { if let Some(p) = &mut self.panel { p.looking = false; } continue; }
                    if let (Goal::Save(..), Err(e)) = (&w.goal, &r) {
                        (self.after_save, self.quitting) = (None, false);
                        if e.to_string() == tools::CANCELED { self.say("Saving canceled. The file on your disk is unchanged."); } else { self.fail(cli::explain(e)); }
                        if let Some((i, p)) = self.save_next.take() { self.write(i, p); }
                        continue;
                    }
                    if let Some((v, _keep)) = self.check(r) { self.arrived(w.goal, v); }
                    // Word files opened here may have had a table fixed on the way in.
                    for n in tools::take_notes() { self.say(n); }
                }
            }
        }
    }
    fn arrived(&mut self, goal: Goal, pieces: Vec<(String, Piece)>) {
        let read = |name: &str, p: &Piece| -> Result<Pdf> {
            match p {
                Piece::Sheets(v) => tools::bind(v),
                Piece::Done(v, _) => Pdf::load(Arc::new(v.clone()), None),
                Piece::File(f) if tools::IMG_EXT.contains(&ext(f).as_str()) => tools::picture_page(f),
                Piece::File(f) => Pdf::open_rw(f, None).map_err(|e| anyhow::anyhow!("{name}: {}{}", cli::explain(&e), if e.to_string() == ERR_PASSWORD { " Use Unlock PDF first." } else { "" })),
            }
        };
        match goal {
            Goal::Found(id, version) => {
                let now = self.by_id(id).map(|d| d.version());
                let Some(p) = self.panel.as_mut().filter(|p| p.doc == id) else { return };
                p.looking = false;
                // Changed meanwhile: have another look.
                if now != Some(version) { p.looking = true; return self.find_margins(id); }
                p.found = pieces.first().and_then(|x| match &x.1 { Piece::Done(_, n) => serde_json::from_str::<Vec<crate::engine::margins::Found>>(n.first()?).ok(), _ => None }).unwrap_or_default();
                p.looked = version;
            }
            Goal::Save(id, version, path) => self.saved(id, version, path),
            Goal::Put(id, version, files, at) => {
                let Some(Piece::Done(v, notes)) = pieces.into_iter().next().map(|p| p.1) else { return };
                let Some(d) = self.by_id(id) else { return };
                d.settle();
                if d.version() != version {
                    // Edited while this ran: do it again on the newer contents.
                    let now = self.active.replace(id);
                    self.insert_files(&files, at);
                    self.active = now;
                    return;
                }
                let n: usize = notes.first().and_then(|n| n.parse().ok()).unwrap_or(1);
                let at = at.min(d.sizes.len());
                let r = d.pages_rewrite(|p| p.replace_with(v));
                if r.is_ok() {
                    d.picked = (at..at + n).collect();
                    d.on_thumbs = true;
                    if !d.grid { d.go(at); }
                }
                if self.check(r).is_some() { self.say(format!("Inserted {n} page{} as page {}.", if n == 1 { "" } else { "s" }, at + 1)); notes.into_iter().skip(1).for_each(|n| self.say(n)); }
            }
            Goal::Words(id, version) => {
                let Some(Piece::Done(v, _)) = pieces.into_iter().next().map(|p| p.1) else { return };
                let words: Vec<crate::more::Word> = serde_json::from_slice(&v).unwrap_or_default();
                if words.is_empty() { return self.say("No scanned pages with words on them were found."); }
                let doubt: Vec<usize> = (0..words.len()).filter(|k| words[*k].sure < 80.).collect();
                self.active = Some(id);
                self.modal = Some(Modal::Review { doc: id, version, words, doubt, at: 0, look: None });
            }
            Goal::Replace(id, version, name) => {
                let Some(Piece::Done(v, notes)) = pieces.into_iter().next().map(|p| p.1) else { return };
                let Some(d) = self.by_id(id) else { return };
                d.settle();
                if d.version() != version { return self.fail(format!("{name}: you changed the PDF while this was running, so the result was dropped. Run it again.")); }
                if !v.is_empty() {
                    let r = d.pages_rewrite(|p| p.replace_with(v));
                    if self.check(r).is_none() { return; }
                }
                let t = notes.join(" ");
                self.say(if t.is_empty() { format!("{name}: done. Ctrl+Z undoes it.") } else { t });
            }
            Goal::Update(None) => match pieces.into_iter().next().map(|p| p.1) {
                Some(Piece::Done(_, n)) if !n.is_empty() => match serde_json::from_str(&n[0]) {
                    Ok(r) => self.modal = Some(Modal::Update(r)),
                    Err(_) => self.fail("Could not read the update information."),
                },
                _ => self.say(format!("Pagewright {} is the newest version.", env!("CARGO_PKG_VERSION"))),
            },
            Goal::Update(Some(r)) => if let Some(Piece::File(exe)) = pieces.into_iter().next().map(|p| p.1) { self.modal = Some(Modal::Updated(exe, r.version)); },
            Goal::Open => for (name, p) in pieces {
                let r = read(&name, &p).and_then(|p| DocView::new(self.next_id, Arc::new(p.save()?), None, None));
                if let Some(mut d) = self.check(r) {
                    d.title = format!("{}.pdf", Path::new(&name).file_stem().unwrap_or_default().to_string_lossy());
                    d.dirty = true;
                    self.next_id += 1;
                    self.active = Some(d.id);
                    self.docs.push(d);
                    self.say(format!("Opened {} as a new PDF. Save to keep it; the original file stays as it is.", short(&name, 50)));
                    if tools::own_word(Path::new(&name)) { self.say(tools::OWN_WORD); }
                }
            },
            Goal::Insert(id, at) => {
                let built = || -> Result<Pdf> {
                    if let [(n, p)] = &pieces[..] { return read(n, p); }
                    let mut all = lopdf::Document::load_mem(&Pdf::new()?.save()?)?;
                    for (n, p) in &pieces { crate::merge::graft_pages(&mut all, lopdf::Document::load_mem(&read(n, p)?.save()?)?, usize::MAX, None)?; }
                    let mut v = vec![];
                    all.save_to(&mut v)?;
                    Pdf::load(Arc::new(v), None)
                };
                let r = built();
                let Some(src) = self.check(r) else { return };
                self.put_pages(id, &src, at, "Inserted");
            }
        }
    }
    fn put_pages(&mut self, id: u64, src: &Pdf, at: usize, did: &str) {
        let n = src.page_count();
        let Some(d) = self.by_id(id) else { return };
        let at = at.min(d.sizes.len());
        let r = d.pages_rewrite(|p| { p.join(src, at, None)?; p.enable_form(); Ok(()) });
        if r.is_ok() {
            d.picked = (at..at + n).collect();
            d.on_thumbs = true;
            if !d.grid { d.go(at); }
        }
        if self.check(r).is_some() { self.say(format!("{did} {n} page{} as page {}.", if n == 1 { "" } else { "s" }, at + 1)); }
    }
    /// Pages dragged from one PDF: rest on another tab to switch to it, then drop on its thumbnails.
    fn carry_step(&mut self) {
        let Some((from, pages)) = self.carry.clone() else { return };
        let (at, up) = self.ctx.input(|i| (i.pointer.interact_pos(), i.pointer.any_released() || !i.pointer.any_down()));
        let n = pages.len();
        self.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let Some(d) = self.doc() else { self.carry = None; return };
        let id = d.id;
        (d.file_over, d.guests) = (at, n);
        if !up { return self.ctx.request_repaint(); }
        let slot = at.and_then(|a| d.drop_slot(a));
        (d.file_over, d.guests) = (None, 0);
        let locked = d.read_only;
        self.carry = None;
        let Some(slot) = slot else { if locked { self.fail(ERR_RESTRICTED); } return };
        let r = self.by_id(from).map(|s| { s.settle(); if s.read_only { anyhow::bail!(ERR_RESTRICTED); } Pdf::load(Arc::new(s.pdf.extract(&pages)?), None) });
        if let Some(src) = r.and_then(|r| self.check(r)) { self.put_pages(id, &src, slot, "Copied"); }
    }
    /// Bring back what an earlier session could not save.
    fn rescue(&mut self, l: recover::Lost, password: Option<String>) {
        let r = std::fs::read(&l.copy).map_err(anyhow::Error::from).and_then(|b| DocView::new(self.next_id, Arc::new(b), l.path.clone(), password.clone()));
        match r {
            Ok(mut d) => {
                // It may already be back from last session's tabs.
                if l.path.is_some() { self.docs.retain(|x| x.dirty || x.path != l.path); }
                (d.title, d.dirty) = (l.title.clone(), true);
                self.next_id += 1;
                self.active = Some(d.id);
                self.docs.push(d);
                // The new session keeps its own copy before the old one goes.
                self.recovery.hurry();
                self.recovery.sync(&self.docs, 0.);
                l.forget();
            }
            Err(e) if e.to_string() == ERR_PASSWORD => self.modal = Some(Modal::Password { path: l.title.clone().into(), buf: String::new(), wrong: password.is_some(), lost: Some(l) }),
            Err(e) => self.fail(format!("{}: {}", l.title, cli::explain(&e))),
        }
    }
    fn open_panel(&mut self, id: &str) {
        let Some(d) = self.doc() else { return };
        let typed = d.finish_typing();
        d.settle();
        d.grid = false;
        let (doc, count, data) = (d.id, d.sizes.len(), d.data().clone());
        self.check(typed);
        let mut t = ToolPage::new(tools::find(id).unwrap());
        t.count = Some(count);
        t.here = self.doc().map(|d| d.selected_range());
        let mine = tools::layers(&data, id);
        let slot = mine.first().map(|m| m.0.clone()).unwrap_or(id.into());
        if let Some(o) = mine.first() { t.opts.extend(o.1.clone()); }
        if self.tab == Tab::Pages { self.tab = Tab::Edit; }
        self.close_panel();
        self.mode = Mode::Select;
        self.panel = Some(Panel { had: !mine.is_empty(), mine, slot, looking: false, seen: 0, found: vec![], old: None, looked: 0, doc, t, key: (0, String::new()), problem: None, warn: None });
    }
    fn close_panel(&mut self) {
        if let Some(p) = self.panel.take() { if let Some(d) = self.by_id(p.doc) { d.set_ghost(None); } }
    }
    fn panel_ui(&mut self, ctx: &egui::Context) {
        if self.panel.as_ref().is_some_and(|p| Some(p.doc) != self.active) { self.close_panel(); }
        let Some(mut p) = self.panel.take() else { return };
        if let Some(d) = self.by_id(p.doc) { p.t.here = Some(d.selected_range()); p.t.count = Some(d.sizes.len()); }
        let id = p.t.tool.id;
        let (mut go, mut off, mut close, mut fail) = (false, false, false, None);
        let mut want = None;
        // Switch to this one, or take it off
        let (mut go_to, mut kill): (Option<Entry>, Option<Entry>) = (None, None);
        let entries = p.entries();
        egui::SidePanel::right("layer").resizable(false).exact_width(390.).show(ctx, |ui| {
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.label(RichText::new(p.t.tool.name).font(theme::semibold(17.)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if ui.add(egui::Button::new(ic::X).frame(false)).on_hover_text("Close").clicked() { close = true; });
            });
            // The buttons stay in view at the bottom however long the list above them gets
            egui::TopBottomPanel::bottom("layer_buttons").show_separator_line(true).frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 10 })).show_inside(ui, |ui| {
                if let Some(e) = &p.problem { ui.label(RichText::new(e).color(theme::muted(ui))); ui.add_space(4.); }
                if let Some(w) = &p.warn { ui.label(RichText::new(w).color(theme::warn(ui))); ui.add_space(4.); }
                ui.horizontal_wrapped(|ui| {
                    go = ui.add_enabled(p.problem.is_none(), theme::primary(if p.had || p.old.is_some() { "Update" } else { "Add to This PDF" })).clicked();
                    off = ui.add_enabled(p.had || p.old.is_some(), egui::Button::new(format!("{}  Remove", ic::TRASH))).clicked();
                    close |= ui.button("Close").clicked();
                });
                ui.add_space(4.);
                ui.label(RichText::new(if p.had || p.old.is_some() { "Update changes the one picked above. Add Another puts in a new one next to it." } else { "The page shows how it will look. This stays open so you can add more." }).size(12.5).color(theme::muted(ui)));
            });
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if !entries.is_empty() {
                    ui.label(RichText::new("In This PDF").font(theme::semibold(14.)));
                    ui.horizontal_wrapped(|ui| {
                        for e in &entries {
                            let on = match &e.old { Some(f) => p.old.as_ref().is_some_and(|o| (o.top, &o.key) == (f.top, &f.key)), None => p.old.is_none() && p.slot == e.slot };
                            let r = ui.selectable_label(on, &e.name).on_hover_text(if e.range.is_empty() { "All pages. Right-click to remove".into() } else { format!("Pages {}. Right-click to remove", e.range) });
                            if r.clicked() && !on { go_to = Some(e.clone()); }
                            r.context_menu(|ui| if ui.button(format!("{}  Remove {}", ic::TRASH, e.name)).clicked() { kill = Some(e.clone()); ui.close_menu(); });
                        }
                        let new = p.old.is_none() && !p.had;
                        if ui.selectable_label(new, format!("{}  Add Another", ic::PLUS)).clicked() { go_to = Some(Entry::new(tools::free_slot(id, &p.mine))); }
                    });
                    ui.add_space(8.);
                }
                if p.looking { ui.horizontal(|ui| { ui.add(egui::Spinner::new().size(14.)); ui.label(RichText::new("Looking for ones made by other programs…").size(12.5).color(theme::muted(ui))); }); }
                ui.horizontal_wrapped(|ui| { if let Err(e) = p.t.profile_row(ui) { fail = Some(e); } });
                ui.add_space(4.);
                if id == "header" { ui.label(RichText::new("Codes: {n} page, {t} last page, {date}, {file}, {bates}. Acrobat’s <<1>> and <<mm/dd/yyyy>> work too.").size(12.5).color(theme::muted(ui))); }
                p.t.options(ui, true, &mut want, |_, _, _| {});
                ui.add_space(8.);
            });
        });
        p.t.range_box(ctx);
        if let Some(e) = go_to {
            // Show a page it is on, so the preview can be seen.
            let r = e.range.trim();
            let span = match &e.old {
                Some(f) => Some((f.from, f.to)),
                None if !r.is_empty() => {
                    let end = if r.ends_with('-') { None } else { r.rsplit(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).and_then(|s| s.parse::<usize>().ok()) };
                    Some((e.from, end.map_or(usize::MAX, |n| n.saturating_sub(1))))
                }
                None => None,
            };
            if let (Some((a, b)), Some(d)) = (span, self.by_id(p.doc)) { if !(a..=b).contains(&d.page) { d.go(a); } }
            p.turn_to(e);
        }
        let mut look = false;
        let opts = p.t.opts.clone();
        if let Some(d) = self.by_id(p.doc) {
            let v = d.version();
            let key = (v, format!("{opts:?}{}", crate::fonts::ready().len()));
            // Boxes are measured first and only then drawn.
            if p.seen < 3 {
                p.seen += 1;
                ctx.request_repaint();
            } else if key != p.key {
                crate::busy::say("Preparing the preview");
                let name = Path::new(&d.title).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let fresh = v != p.key.0;
                let mut g = d.ghost.take().unwrap_or_default();
                if fresh {
                    g.base = None;
                    p.mine = tools::layers(d.data(), id);
                    p.had = p.mine.iter().any(|m| m.0 == p.slot);
                    look = id == "header" && !d.read_only && p.looked != v;
                    if let Some(o) = &p.old {
                        let pages: Vec<usize> = (o.from..o.to + 1).collect();
                        g.base = Pdf::load(d.data().clone(), None).ok().and_then(|mut b| { b.strip_margins(false, Some(&pages), false, &|t, k| (t, k) == (o.top, o.key.as_str()), &mut |_| {}).ok()?; b.enable_form(); Some(b) });
                    } else if p.had {
                        g.base = Pdf::load(d.data().clone(), None).ok().and_then(|mut b| { b.remove_layer(&p.slot).ok()?; b.enable_form(); Some(b) });
                    }
                }
                g.tex.clear();
                let was = g.behind;
                g.behind = opts.get("layer").is_some_and(|l| l == "under");
                let r = tools::labels(id, &d.pdf, &opts, &name, &mut (opts.get("start").and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.) as u64));
                (g.labels, p.problem) = match r { Ok(l) => (l, None), Err(e) => (vec![], Some(cli::explain(&e))) };
                // Show problems with letters or fonts before Add is pressed.
                if let Some((k, l)) = g.labels.first() { if let Err(e) = Pdf::preview_labels(d.sizes[*k], &[l], 0.2) { p.problem = Some(cli::explain(&e)); } }
                // A new one exactly like one already there would only double it up.
                let same_as = |o: &std::collections::BTreeMap<String, String>| ["tl", "tc", "tr", "bl", "bc", "br", "pages"].iter().all(|k| o.get(*k).map(|v| v.trim()).unwrap_or("") == opts.get(*k).map(|v| v.trim()).unwrap_or(""));
                let found_same = p.found.iter().any(|f| {
                    let k = format!("{}{}", if f.top { 't' } else { 'b' }, f.side);
                    ["tl", "tc", "tr", "bl", "bc", "br"].iter().all(|b| opts.get(*b).map(|v| v.trim()).unwrap_or("") == if *b == k { f.code.trim() } else { "" })
                        && opts.get("pages").map(|v| v.trim()).unwrap_or("") == f.range.trim()
                });
                p.warn = (p.problem.is_none() && !p.had && p.old.is_none() && (found_same || p.mine.iter().any(|m| same_as(&m.1))))
                    .then(|| "Same text and pages as one already in this PDF. Change the letter or the pages first, or Add will put a second copy on top.".into());
                if fresh { d.ghost = Some(Ghost { base: None, ..Default::default() }); }
                let stale = fresh || was || g.behind;
                if stale { d.set_ghost(Some(g)); d.repaint_all(); } else { d.ghost = Some(g); }
                p.key = key;
                ctx.request_repaint();
            }
            let here = Entry { slot: p.slot.clone(), old: p.old.clone(), ..Entry::new(String::new()) };
            let job = if let Some(k) = kill { Some((k, true)) } else if go || off { Some((here.clone(), off)) } else { None };
            if let Some((e, off)) = job {
                let word = p.t.tool.name;
                let new = e.old.is_none() && !p.mine.iter().any(|m| m.0 == e.slot);
                crate::busy::say(format!("{} {}", if off { "Removing" } else if new { "Adding" } else { "Updating" }, word.to_lowercase()));
                let name = Path::new(&d.title).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let mut left = 0;
                let r = d.rewrite(None, |x| {
                    if let Some(o) = &e.old {
                        let pages: Vec<usize> = (o.from..o.to + 1).collect();
                        let (n, bad) = x.strip_margins(false, Some(&pages), true, &|t, k| (t, k) == (o.top, o.key.as_str()), &mut crate::busy::at)?;
                        if n == 0 && bad > 0 { anyhow::bail!("{} could not be changed without altering the rest of the page, so {} left as before.", if bad == 1 { "Its page" } else { "Its pages" }, if bad == 1 { "it was" } else { "they were" }); }
                        if n == 0 { anyhow::bail!("It is no longer on pages {}-{} in the same way. Close this panel and open it again to search anew.", o.from + 1, o.to + 1); }
                        left = bad;
                        if off { return Ok(()); }
                    }
                    tools::set_layer(x, &e.slot, &name, if off { None } else { Some(&opts) })
                });
                let v = d.version();
                if self.check(r).is_some() {
                    // The others are still as they were, so there is no need to search again.
                    if let Some(o) = &e.old { p.found.retain(|f| (f.top, &f.key) != (o.top, &o.key)); }
                    if !p.looking { p.looked = v; }
                    let what = if e.name.is_empty() { tag(&opts).unwrap_or(word.into()) } else { e.name.clone() };
                    self.say(format!("{what}: {}.{}", if off { "removed" } else if new { "added" } else { "updated" }, if left > 0 { format!(" {left} page{} could not be changed and kept the old one.", if left == 1 { "" } else { "s" }) } else { String::new() }));
                    let mine = self.by_id(p.doc).map(|d| tools::layers(d.data(), id)).unwrap_or_default();
                    p.mine = mine;
                    let same = (&e.slot, e.old.as_ref().map(|o| &o.key)) == (&here.slot, here.old.as_ref().map(|o| &o.key));
                    if off && same || (new && id == "header") {
                        // Ready for the next one, in the same style.
                        p.turn_to(Entry::new(tools::free_slot(id, &p.mine)));
                        // After a removal, not a copy of what was just taken off
                        if off { for k in ["tl", "tc", "tr", "bl", "bc", "br"] { if p.t.opts.contains_key(k) { p.t.opts.insert(k.into(), String::new()); } } }
                    } else if same {
                        p.old = None;
                        p.had = true;
                    }
                    p.key.0 = 0;
                }
            }
        }
        if look && !p.looking { p.looking = true; self.find_margins(p.doc); }
        if let Some(f) = fail { self.fail(f); }
        self.panel = Some(p);
        if let Some(w) = want { self.pick(w); }
        if close { self.close_panel(); }
    }
    /// In the background: big documents take a moment.
    fn find_margins(&mut self, id: u64) {
        let Some(d) = self.by_id(id) else { return };
        let (version, data) = (d.version(), d.data().clone());
        self.background("Looking for headers".into(), Goal::Found(id, version), move |dir, tick| {
            let f = dir.join("This PDF.pdf");
            std::fs::write(&f, &**data)?;
            let (_, notes) = home::run_job(cli::Job { tool: "findheader".into(), files: vec![f], out: None, opts: Default::default() }, tick)?;
            Ok(vec![(String::new(), Piece::Done(vec![], notes))])
        });
    }
    fn open_resize(&mut self) {
        let Some(d) = self.doc() else { return };
        d.settle();
        // Pages picked in the thumbnails are probably the ones meant.
        let picked: Vec<usize> = d.picked.iter().copied().collect();
        let (here, n) = (picked.first().copied().unwrap_or(d.page), d.sizes.len());
        let some = picked.len() > 1 && picked.len() < n;
        self.modal = Some(Modal::Resize(Box::new(Sizer { custom: false, paper: 0, wide: 612., high: 792., way: 0, keep: false, which: if some { 2 } else { 0 }, list: if some { Self::page_list(&picked) } else { String::new() }, half: 0, unit: 0, here, at: here, pic: None })));
    }
    fn open_spell(&mut self) {
        crate::spell::ready();
        let Some(d) = self.doc() else { return };
        let mut list: Vec<(usize, String)> = vec![];
        for p in 0..d.sizes.len() {
            // Words split over two lines are joined in paragraphs.
            for q in d.pdf.paras(p).unwrap_or_default() {
                for r in crate::spell::wrong(&q.text) {
                    let w = (p, q.text[r].to_string());
                    if !list.contains(&w) { list.push(w); }
                }
            }
            d.pdf.trim_pages(24);
            if list.len() > 3000 { break; }
        }
        if list.is_empty() { return self.say("No misspelled words found. Scanned pages need OCR first."); }
        let ideas = crate::spell::suggest(&list[0].1);
        d.go(list[0].0);
        self.modal = Some(Modal::Spell { fix: ideas.first().cloned().unwrap_or(list[0].1.clone()), list, at: 0, ideas });
    }
    fn open_labels(&mut self) {
        let Some(d) = self.doc() else { return };
        let pages = d.target_pages();
        let cur = d.read_struct(structure::page_labels).ok().and_then(|v| v.get(pages[0]).cloned()).unwrap_or((Some('D'), String::new(), 1));
        self.modal = Some(Modal::Labels { look: cur.0, prefix: cur.1, start: cur.2, pages });
    }
    fn open_layers(&mut self) {
        let Some(d) = self.doc() else { return };
        let v = d.read_struct(structure::layers).unwrap_or_default();
        if v.is_empty() { self.say("This PDF has no layers."); } else { self.modal = Some(Modal::Layers(v)); }
    }
    fn open_access(&mut self) {
        let Some(d) = self.doc() else { return };
        d.settle();
        let r = crate::access::look(&d.pdf);
        if let Some(mut f) = self.check(r) {
            if f.lang.is_empty() { f.lang = "en-US".into(); }
            self.modal = Some(Modal::Access(Box::new(f)));
        }
    }
    fn open_blanks(&mut self) {
        let Some(d) = self.doc() else { return };
        d.settle();
        let mut v = vec![];
        for i in 0..d.sizes.len() { v.extend(crate::forms::blanks(&d.pdf, i).unwrap_or_default().into_iter().map(|b| (i, b))); d.pdf.trim_pages(24); }
        if v.is_empty() { self.say("No blanks found. Add fields by hand with the buttons here."); } else { self.modal = Some(Modal::Blanks(v)); }
    }
    fn use_stamp(&mut self, n: usize) {
        let Some(s) = self.cfg.stamps.get(n).cloned() else { return };
        self.pens.stamp = s.text.clone();
        self.pens.stamp_pic = s.picture.as_ref().and_then(|p| image::open(cfg_dir().join(p)).ok()).map(|i| { let img = i.to_rgba8(); Armed { tex: to_tex(&self.ctx, "stamp", &img), img, jpeg: None } });
        if s.picture.is_none() { self.pens.ink = s.color; }
        self.set_mode(Mode::Stamp);
    }
    /// Run a tool on a copy in the background, then put the result into the open document.
    fn run_here(&mut self, t: &ToolPage) {
        let Some(d) = self.doc() else { return };
        d.settle();
        if d.read_only { return self.fail(ERR_RESTRICTED); }
        let (id, version, data, name) = (d.id, d.version(), d.data().clone(), t.tool.name);
        let (tool, opts) = (t.tool.id.to_string(), t.opts.clone());
        self.background(name.into(), Goal::Replace(id, version, name), move |dir, tick| {
            let (input, out) = (dir.join("This PDF.pdf"), dir.join("out"));
            std::fs::write(&input, &**data)?;
            let (files, notes) = home::run_job(cli::Job { tool, files: vec![input], out: Some(out), opts }, tick)?;
            let notes = notes.into_iter().map(|n| n.trim_start_matches("This PDF: ").to_string()).collect();
            Ok(vec![(String::new(), Piece::Done(files.first().map(std::fs::read).transpose()?.unwrap_or_default(), notes))])
        });
    }
    fn read_words(&mut self, lang: String) {
        let Some(d) = self.doc() else { return };
        d.settle();
        let (id, version, data) = (d.id, d.version(), d.data().clone());
        self.background("Reading the text".into(), Goal::Words(id, version), move |dir, tick| {
            let input = dir.join("This PDF.pdf");
            std::fs::write(&input, &**data)?;
            let (files, _) = home::run_job(cli::Job { tool: "ocrwords".into(), files: vec![input], out: Some(dir.join("out")), opts: [("lang".to_string(), lang)].into() }, tick)?;
            Ok(vec![(String::new(), Piece::Done(std::fs::read(&files[0])?, vec![]))])
        });
    }
    /// Remember the page in every open PDF, and which are open.
    fn note_places(&mut self, now: bool) {
        let t = self.ctx.input(|i| i.time);
        if self.leaving || (!now && t < self.noted.0) { return; }
        let v: Vec<(PathBuf, usize)> = self.docs.iter().filter_map(|d| Some((d.path.clone()?, d.page))).collect();
        if v != self.noted.1 {
            self.cfg.places.retain(|p| !v.iter().any(|x| x.0 == p.0));
            self.cfg.places.extend(v.iter().cloned());
            let extra = self.cfg.places.len().saturating_sub(300);
            self.cfg.places.drain(..extra);
            self.cfg.tabs = v.iter().map(|x| x.0.clone()).collect();
            self.cfg.save();
        }
        self.noted = (t + 5., v);
    }
    fn toggle_split(&mut self, of: Option<u64>) {
        if self.split.is_some() && of.is_none() { self.split = None; return; }
        let Some(id) = of.or(self.active) else { return };
        let Some(d) = self.by_id(id) else { return };
        d.settle();
        let (data, title, page) = (d.data().clone(), d.title.clone(), d.page);
        let version = Arc::as_ptr(&data) as usize;
        let together = self.split.as_ref().is_some_and(|s| s.together);
        let r = DocView::new(u64::MAX - id, data, None, None);
        if let Some(mut v) = self.check(r) {
            (v.title, v.read_only, v.side) = (title, true, Side::None);
            v.go(page);
            self.split = Some(Split { of: id, version, view: Box::new(v), together });
        }
    }
    fn split_ui(&mut self, ctx: &egui::Context) {
        let Some(of) = self.split.as_ref().map(|s| s.of) else { return };
        // Follow changes made on the left.
        match self.docs.iter().find(|d| d.id == of).map(|d| d.data().clone()) {
            None => { self.split = None; return; }
            Some(data) => { let s = self.split.as_mut().unwrap(); let v = Arc::as_ptr(&data) as usize; if v != s.version && s.view.follow(data).is_ok() { s.version = v; } }
        }
        let names: Vec<(u64, String)> = self.docs.iter().map(|d| (d.id, d.title.clone())).collect();
        let lead = self.doc().map(|d| d.place());
        let (mut s, mut pick, mut close) = (self.split.take().unwrap(), None, false);
        let dark = self.dark;
        egui::SidePanel::right("split").resizable(true).default_width(ctx.screen_rect().width() * 0.42).min_width(220.).frame(egui::Frame::new().fill(theme::canvas(dark))).show(ctx, |ui| {
            egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(6).show(ui, |ui| ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("splitof").selected_text(short(&s.view.title, 26)).width(170.).show_ui(ui, |ui| for (id, t) in &names { if ui.selectable_label(*id == s.of, short(t, 40)).clicked() { pick = Some(*id); } });
                ui.checkbox(&mut s.together, "Scroll Together");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if ui.add(egui::Button::new(ic::X).frame(false)).on_hover_text("Close").clicked() { close = true; });
            }));
            if let (true, Some(p)) = (s.together, lead) { s.view.follow_place(p); }
            let mut mode = Mode::Select;
            let mut acts = vec![];
            s.view.keys_on = false;
            s.view.canvas(ui, &mut mode, &mut self.pens, &mut acts);
        });
        if !close { self.split = Some(s); }
        if pick.is_some() { self.toggle_split(pick); }
    }
    fn certify(&mut self, spot: crate::cert::Spot) {
        let Some(d) = self.doc() else { return };
        if d.password.is_some() { return self.fail("Password-protected PDFs can’t be signed. Remove the password first (Protect, Password)."); }
        self.modal = Some(Modal::Certify { spot, password: String::new(), reason: String::new(), place: String::new() });
    }
    fn check_signs(&mut self) {
        let Some(d) = self.doc() else { return };
        let Some(p) = d.path.clone() else { return self.say("This PDF hasn’t been saved yet, so it has no signatures.") };
        let note = if d.dirty { "This checks the file as last saved, not your unsaved changes." } else { "" };
        let r = std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| crate::cert::verify(&b));
        if let Some(v) = self.check(r) { if v.is_empty() { self.say("This PDF has no digital signatures."); } else { self.modal = Some(Modal::Signs(v, note)); } }
    }
    pub fn open_path(&mut self, path: PathBuf, password: Option<String>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        crate::busy::say(format!("Opening {}", short(&path.file_name().unwrap_or_default().to_string_lossy(), 40)));
        if path.is_file() && (tools::OFFICE_EXT.contains(&ext(&path).as_str()) || tools::IMG_EXT.contains(&ext(&path).as_str())) {
            self.after_open = None;
            return self.bring(vec![path], Goal::Open);
        }
        if let Some(d) = self.docs.iter().find(|d| d.path.as_ref() == Some(&path)) {
            self.active = Some(d.id);
        } else {
            let r = std::fs::read(&path).map_err(|e| anyhow::anyhow!("Could not read {}: {e}", path.display())).and_then(|b| DocView::new(self.next_id, Arc::new(b), Some(path.clone()), password.clone()));
            match r {
                Ok(d) => {
                    if d.signed && !d.read_only { self.say("This PDF is digitally signed. Saving changes to it will make the signature show as broken."); }
                    if d.read_only { self.say("The author restricted changes to this PDF, so it opened for reading only."); }
                    let mut d = d;
                    if let Some(p) = self.cfg.places.iter().find(|p| p.0 == path).map(|p| p.1).filter(|p| *p > 0) { d.go(p); }
                    self.active = Some(d.id);
                    self.next_id += 1;
                    self.docs.push(d);
                }
                Err(e) if e.to_string() == ERR_PASSWORD => {
                    self.modal = Some(Modal::Password { path, buf: String::new(), wrong: password.is_some(), lost: None });
                    return;
                }
                Err(_) if std::fs::read(&path).is_ok_and(|v| crate::cert::locked_to_people(&v)) => {
                    self.modal = Some(Modal::UseId { path, password: String::new() });
                    return;
                }
                Err(e) => return self.fail(format!("{}: {}", path.file_name().unwrap_or_default().to_string_lossy(), cli::explain(&e))),
            }
        }
        self.remember(&path);
        self.mode = Mode::Select;
        if let Some((m, grid)) = self.after_open.take() {
            self.tab = match m { _ if grid => Tab::Pages, Mode::Sign => Tab::Forms, Mode::Highlight => Tab::Comment, Mode::Redact => Tab::Protect, _ => Tab::Edit };
            self.set_mode(m);
            if let Some(d) = self.doc() { d.grid = grid; }
        }
    }
    fn remember(&mut self, p: &Path) {
        self.cfg.recent.retain(|r| r != p && r.exists());
        self.cfg.recent.insert(0, p.to_path_buf());
        self.cfg.recent.truncate(12);
        self.cfg.save();
    }
    fn saving(&self, id: Option<u64>) -> bool {
        self.work.iter().any(|w| matches!(&w.goal, Goal::Save(i, ..) if id.is_none_or(|x| x == *i)))
    }
    /// Every two seconds: keep each open file held, and notice one deleted or moved from its folder.
    fn watch_files(&mut self, t: f64) {
        if self.docs.iter().all(|d| d.path.is_none()) { return; }
        self.ctx.request_repaint_after(std::time::Duration::from_secs(2));
        if t - self.watched < 1.9 { return; }
        self.watched = t;
        let busy: Vec<u64> = self.work.iter().filter_map(|w| match &w.goal { Goal::Save(i, ..) => Some(*i), _ => None }).collect();
        let mut lost = vec![];
        for d in self.docs.iter_mut().filter(|d| !busy.contains(&d.id)) {
            let Some(p) = d.path.clone() else { continue };
            if p.exists() {
                d.gone = false;
                if d.hold.is_none() { d.hold = hold(&p); }
            } else if !d.gone {
                d.gone = true;
                d.hold = None;
                d.dirty = true;
                lost.push(d.title.clone());
            }
        }
        for n in lost { self.say(format!("{n} was deleted or moved out of its folder. Your work is safe here: press Save to put it back, or Save As to keep it somewhere else.")); }
    }
    fn write(&mut self, id: u64, path: PathBuf) {
        // Let go of the file so the new version can take its place
        if let Some(d) = self.by_id(id) { d.hold = None; }
        crate::busy::say("Saving");
        if self.saving(Some(id)) { self.save_next = Some((id, path)); return; }
        let Some(d) = self.by_id(id) else { return };
        let pack = d.pack();
        let version = d.version();
        let what = format!("Saving {}", path.file_name().unwrap_or_default().to_string_lossy());
        self.background(what.clone(), Goal::Save(id, version, path.clone()), move |_, tick| {
            let v = pack(&|f| tick.set(f * 0.5, what.clone()))?;
            tools::write_steps(&path, &v, &mut |f| { tick.set(0.5 + f * 0.5, what.clone()); !tick.halted() })?;
            Ok(vec![])
        });
    }
    fn saved(&mut self, id: u64, version: usize, path: PathBuf) {
        crate::busy::say("Saving");
        let mut newer = false;
        if let Some(d) = self.by_id(id) {
            d.title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            d.path = Some(path.clone());
            // Edited while it was being written?
            newer = d.version() != version;
            if !newer { d.dirty = false; }
        }
        let empty = self.by_id(id).filter(|d| d.pdf.has_form()).and_then(|d| d.read_struct(structure::unanswered).ok()).unwrap_or_default();
        self.remember(&path);
        self.say(format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()));
        if !empty.is_empty() { self.say(format!("Still to fill in (required): {}", short(&empty.join(", "), 160))); }
        if let Some((i, p)) = self.save_next.take() { self.write(i, p); if i == id { return; } }
        if self.after_save.take_if(|i| *i == id).is_some() { if newer { self.close(id); } else { self.drop_doc(id); } }
        if !self.saving(None) && std::mem::take(&mut self.quitting) { self.ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
    }
    fn save(&mut self, id: u64, save_as: bool) {
        crate::busy::say("Saving");
        let Some(d) = self.by_id(id) else { return };
        let typed = d.finish_typing();
        if self.check(typed).is_none() { return; }
        let d = self.by_id(id).unwrap();
        if d.redactions.values().any(|r| !r.is_empty()) {
            self.modal = Some(Modal::Redact { id, save_as });
            return;
        }
        match d.path.clone() {
            Some(p) if !save_as => self.write(id, p),
            _ => self.pick(Pick::SaveAs(id)),
        }
    }
    fn drop_doc(&mut self, id: u64) {
        let i = self.docs.iter().position(|d| d.id == id);
        if let Some(p) = i.and_then(|i| self.docs[i].path.clone()) { self.closed.retain(|c| *c != p); self.closed.push(p); }
        self.docs.retain(|d| d.id != id);
        crate::history::give_back();
        if self.active == Some(id) {
            self.active = i.and_then(|i| self.docs.get(i.min(self.docs.len().saturating_sub(1)))).map(|d| d.id);
        }
    }
    fn close(&mut self, id: u64) {
        if self.saving(Some(id)) { self.after_save = Some(id); return; }
        if let Some(d) = self.by_id(id) {
            d.settle();
            if d.dirty || d.typing.is_some() || !d.redactions.is_empty() { self.modal = Some(Modal::Close(id)); } else { self.drop_doc(id); }
        }
    }
    fn set_mode(&mut self, m: Mode) {
        if let Some(d) = self.doc() {
            let t = d.finish_typing();
            d.settle();
            d.sel = None;
            d.poly = None;
            d.grid = false;
            // With text already selected, the markup buttons act on it straight away.
            let act = m.markup().filter(|_| d.text_sel.is_some_and(|s| s.2 > s.1));
            if let Some(Some(s)) = self.check(t) { self.say(s); }
            if let Some(k) = act {
                let c = if k == AN_HIGHLIGHT { self.pens.light } else { self.pens.ink };
                let r = self.doc().unwrap().markup(k, c);
                self.check(r);
                return;
            }
        }
        self.mode = m;
        if m == Mode::Sign && self.pens.signature.is_none() { self.open_sign(); }
        if m == Mode::Image { self.pick(Pick::Image); }
    }
    fn open_sign(&mut self) {
        self.modal = Some(Modal::Sign { tab: SignTab::Draw, strokes: vec![], name: String::new(), photo: None, blue: true });
    }
    /// "1, 3, 5-7" from page indexes
    fn page_list(v: &[usize]) -> String {
        let mut out: Vec<(usize, usize)> = vec![];
        for p in v { match out.last_mut() { Some(l) if l.1 + 1 == *p => l.1 = *p, _ => out.push((*p, *p)) } }
        out.iter().map(|(a, b)| if a == b { (a + 1).to_string() } else { format!("{}-{}", a + 1, b + 1) }).collect::<Vec<_>>().join(", ")
    }
    /// Each PDF opened from a file manager gets its own window, so copied pages pass through a file.
    fn shared() -> PathBuf {
        cfg_dir().join("copied").join("pages.pdf")
    }
    fn share_copied(&mut self, c: &Pdf) {
        let p = Self::shared();
        let dir = p.parent().unwrap();
        let _ = std::fs::create_dir_all(dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let r = std::fs::write(dir.join("tag"), &self.copied_tag).map_err(Into::into).and_then(|_| tools::write_atomic(&p, &c.save()?));
        self.copied_mine = r.is_ok();
        self.copied_at = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
    }
    fn fetch_copied(&mut self) {
        let Ok(t) = std::fs::metadata(Self::shared()).and_then(|m| m.modified()) else { return };
        if self.copied_at == Some(t) { return; }
        self.copied_at = Some(t);
        self.copied_mine = false;
        if let Ok(c) = Pdf::open(&Self::shared(), None) {
            let n = c.page_count();
            self.copied_tag = std::fs::read_to_string(Self::shared().with_file_name("tag")).unwrap_or_default();
            self.copied = Some((c, n));
        }
    }
    fn page_job(&mut self, j: PageJob) {
        let Some(d) = self.doc() else { return };
        let pages = d.target_pages();
        let (id, n, title) = (d.id, pages.len(), d.title.clone());
        let s = |n: usize| if n == 1 { "1 page".to_string() } else { format!("{n} pages") };
        let take = |d: &mut DocView| -> Result<Pdf> { d.settle(); if d.read_only { anyhow::bail!(ERR_RESTRICTED); } Pdf::load(Arc::new(d.pdf.extract(&pages)?), None) };
        match j {
            PageJob::Print => return self.print_pages(&pages),
            PageJob::Save => return self.pick(Pick::Extract(id)),
            PageJob::Copy | PageJob::Cut => {
                if j == PageJob::Cut && n >= d.sizes.len() { return self.fail("A PDF needs at least one page."); }
                let r = take(d);
                let Some(c) = self.check(r) else { return };
                self.copied_tag = format!("{title}, pages {}", Self::page_list(&pages));
                self.share_copied(&c);
                self.copied = Some((c, n));
                // Ctrl+V is only reported when the system clipboard holds something.
                self.ctx.copy_text(self.copied_tag.clone());
                if j == PageJob::Copy { return self.say(format!("Copied {}. Paste with Ctrl+V in this PDF or any other.", s(n))); }
                let r = self.doc().map(|d| d.delete_pages(&pages));
                if r.and_then(|r| self.check(r)).is_some() { self.say(format!("Cut {}. Paste to put {} somewhere else.", s(n), if n == 1 { "it" } else { "them" })); }
            }
            PageJob::Paste(at) => if let Some((c, n)) = self.copied.take() {
                self.put_pages(id, &c, at, "Pasted");
                self.copied = Some((c, n));
            },
            PageJob::Duplicate => {
                let r = take(d);
                if let Some(c) = self.check(r) { self.put_pages(id, &c, pages[n - 1] + 1, "Duplicated"); }
            }
            PageJob::Delete => {
                let r = d.delete_pages(&pages);
                if self.check(r).is_some() { self.say(format!("Deleted {}. Ctrl+Z brings {} back.", s(n), if n == 1 { "it" } else { "them" })); }
            }
            PageJob::Turn(q) => { let r = d.op(None, |p| p.rotate(&pages, q)); self.check(r); }
            PageJob::Flip(side) => { let r = d.pages_op(|p| p.flip(&pages, side)); self.check(r); }
        }
    }
    fn print(&mut self) {
        self.print_pages(&[]);
    }
    /// Empty means all of them.
    fn print_pages(&mut self, only: &[usize]) {
        let Some(d) = self.doc() else { return };
        if !d.pdf.allows(4) { return self.fail("The author of this PDF doesn’t allow printing."); }
        d.settle();
        #[cfg(windows)]
        {
            let t = d.title.clone();
            let r = if only.is_empty() { print::print_dialog(&mut d.pdf, &t) } else { d.pdf.extract(only).and_then(|v| print::print_dialog(&mut Pdf::load(Arc::new(v), None)?, &t)) };
            self.check(r);
        }
        #[cfg(not(windows))]
        {
            let list = print::printers();
            if list.is_empty() { self.fail("No printers found. Add one in your system’s printer settings (this uses CUPS), then try again."); } else { let choices = print::choices(&list[0]); self.modal = Some(Modal::Print(Box::new(PrintBox { list, which: 0, copies: 1, pages: Self::page_list(only), fit: true, choices, at: 0, look: None }))); }
        }
    }

    fn take_drop(&mut self, now: drops::Now) {
        if let Some(d) = self.doc() { d.file_over = now.hover; }
        if now.dropped.is_empty() { return; }
        let pages = |p: &Path| ext(p) == "pdf" || tools::IMG_EXT.contains(&ext(p).as_str()) || tools::OFFICE_EXT.contains(&ext(p).as_str());
        // Onto the page thumbnails: insert there.
        let slot = now.at.and_then(|at| self.doc().and_then(|d| d.drop_slot(at)));
        if let Some(slot) = slot {
            let files: Vec<PathBuf> = now.dropped.into_iter().filter(|p| pages(p)).collect();
            if files.is_empty() { return self.fail("Drop PDFs, Office files, spreadsheets or pictures here to insert them as pages."); }
            return self.insert_files(&files, slot);
        }
        if let (Some(t), None) = (&mut self.tool, self.active) { return t.add(now.dropped); }
        for p in now.dropped {
            if self.active.is_some() && tools::IMG_EXT.contains(&ext(&p).as_str()) { self.picked(Pick::Image, vec![p]); } else { self.open_path(p, None); }
        }
    }
    fn shortcuts(&mut self) {
        // Longest first, or Ctrl+S would also take Ctrl+Shift+S.
        let mut list: Vec<(&'static str, KeyboardShortcut)> = KEYS.iter().filter_map(|(id, _, d)| Some((*id, parse_keys(self.cfg.keys.get(*id).map(String::as_str).unwrap_or(d))?))).collect();
        list.sort_by_key(|(_, k)| std::cmp::Reverse([k.modifiers.command, k.modifiers.shift, k.modifiers.alt].iter().filter(|x| **x).count()));
        let typing = self.ctx.memory(|m| m.focused().is_some_and(|f| f != doc::form_keys()));
        let mut hits: Vec<&str> = vec![];
        for (id, k) in list {
            // Text boxes have an undo of their own.
            if typing && matches!(id, "undo" | "redo") { continue; }
            if self.ctx.input_mut(|i| i.consume_shortcut(&k)) { hits.push(id); }
        }
        let extra = |m: Modifiers, k: Key| self.ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if !typing && extra(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) { hits.push("redo"); }
        if extra(Modifiers::COMMAND, Key::Equals) { hits.push("zoomin"); }
        hits.into_iter().for_each(|h| self.command(h));
    }
    fn command(&mut self, h: &str) {
        let t = self.ctx.input(|i| i.time);
        {
            match h {
                "open" => self.pick(Pick::Open),
                "palette" => self.modal = Some(Modal::Palette { text: String::new(), at: 0 }),
                "reopen" => if let Some(p) = self.closed.pop() { self.open_path(p, None); },
                _ => {}
            }
            if matches!(h, "open" | "palette" | "reopen") { return; }
            let Some(id) = self.active else { return };
            let ro = self.doc().is_some_and(|d| d.read_only);
            let tool = match h { "select" => Some((Mode::Select, self.tab)), "edit" => Some((Mode::Edit, Tab::Edit)), "addtext" => Some((Mode::AddText, Tab::Edit)), "highlight" => Some((Mode::Highlight, Tab::Comment)), "pen" => Some((Mode::Pen, Tab::Comment)), "note" => Some((Mode::Note, Tab::Comment)), "textbox" => Some((Mode::TextBox, Tab::Comment)), "sign" => Some((Mode::Sign, Tab::Forms)), "redact" => Some((Mode::Redact, Tab::Protect)), "measure" => Some((Mode::Measure, Tab::Comment)), _ => None };
            if let Some((m, tab)) = tool { if !ro || matches!(m, Mode::Select | Mode::Measure) { self.tab = tab; self.set_mode(m); } return; }
            match h {
                "present" => { let on = self.doc().is_some_and(|d| d.present); self.present(!on); }
                "save" => self.save(id, false),
                "saveas" => self.save(id, true),
                "print" => self.print(),
                "close" => self.close(id),
                "split" => self.toggle_split(None),
                "spell" => if !ro { self.open_spell(); },
                _ => {}
            }
            let Some(d) = self.doc() else { return };
            match h {
                "undo" => d.step(true),
                "redo" => d.step(false),
                "find" => { d.search.open = true; d.search.focus = true; }
                "zoomin" => d.set_zoom(d.zoom * 1.2, t),
                "zoomout" => d.set_zoom(d.zoom / 1.2, t),
                "zoom1" => d.set_zoom(1., t),
                _ => {}
            }
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            if tab(ui, &format!("{}  Home", ic::HOUSE), self.active.is_none()).clicked() { self.active = None; }
            let mut close = None;
            let mut go = None;
            let mut carry = None;
            let (mut apart, mut again) = (None, false);
            let dragging = self.carry.is_some() || self.active.is_some_and(|a| self.docs.iter().any(|d| d.id == a && d.page_drag.is_some()));
            egui::ScrollArea::horizontal().max_width(ui.available_width() - 90.).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for d in &self.docs {
                        let r = tab(ui, &format!("{}{}", short(&d.title, 30), if d.dirty { " •" } else { "" }), self.active == Some(d.id)).on_hover_text(d.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
                        if r.clicked() { go = Some(d.id); }
                        r.context_menu(|ui| {
                            ui.set_min_width(190.);
                            if ui.add_enabled(d.path.is_some() && !d.dirty, egui::Button::new("Move to Its Own Window")).on_disabled_hover_text("Save it first").clicked() { apart = d.path.clone().map(|p| (d.id, p)); ui.close_menu(); }
                            if ui.add_enabled(!self.closed.is_empty(), egui::Button::new("Reopen Closed Tab")).clicked() { again = true; ui.close_menu(); }
                            if ui.button("Close").clicked() { close = Some(d.id); ui.close_menu(); }
                        });
                        if dragging && Some(d.id) != self.active && ui.input(|i| i.pointer.interact_pos().is_some_and(|p| r.rect.contains(p))) { carry = Some(d.id); }
                        if r.middle_clicked() || ui.add(egui::Button::new(RichText::new(ic::X).size(12.)).frame(false).min_size(vec2(20., 24.))).on_hover_text("Close").clicked() { close = Some(d.id); }
                    }
                });
            });
            if let Some(i) = go { self.active = Some(i); }
            if let Some(i) = carry {
                if let Some(d) = self.doc() {
                    (d.file_over, d.guests) = (None, 0);
                    if let Some(p) = d.page_drag.take() { let v = (d.id, if d.picked.is_empty() { vec![p] } else { d.picked.iter().copied().collect() }); self.carry = Some(v); }
                }
                self.active = Some(i);
                let back = self.carry.as_ref().is_some_and(|c| c.0 == i);
                if let Some(d) = self.doc() {
                    if !d.grid { d.side = Side::Pages; }
                    if back { d.page_drag = d.picked.first().copied(); }
                }
                if back { self.carry = None; }
            }
            if let Some(i) = close { self.close(i); }
            if again { self.command("reopen"); }
            if let Some((id, p)) = apart {
                let mut c = this_app().map(std::process::Command::new);
                if let Ok(c) = &mut c { if std::env::args().any(|a| a == "--software") { c.arg("--software"); } }
                match c.and_then(|mut c| c.arg(p).spawn()) { Ok(_) => { self.drop_doc(id); self.closed.pop(); } Err(e) => self.fail(format!("Could not open a window: {e}")) }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(ic::LIST).frame(false)).on_hover_text("About and shortcuts").clicked() { self.modal = Some(Modal::About); }
                if ui.add(egui::Button::new(if self.dark { ic::SUN } else { ic::MOON }).frame(false)).on_hover_text("Light or dark").clicked() {
                    self.dark = !self.dark;
                    self.cfg.dark = Some(self.dark);
                    self.cfg.save();
                    theme::apply(&self.ctx, self.dark);
                }
            });
        });
    }

    fn show_files(&mut self) {
        let r = self.doc().map(|d| d.read_struct(|x| structure::attachments(x)));
        if let Some(Some(v)) = r.map(|r| self.check(r)) { self.modal = Some(Modal::Files(v.into_iter().map(|f| (f.0, f.1.len())).collect())); }
    }
    fn show_info(&mut self) {
        let Some(d) = self.doc() else { return };
        let (w, h) = d.sizes[d.page];
        let facts = format!("{} pages, this one {:.2} × {:.2} in. {}{}", d.sizes.len(), w / 72., h / 72., tools::human(d.pdf.raw().len()), if d.signed { ". Digitally signed" } else { "" });
        let r = d.read_struct(|x| structure::info(x));
        if let Some(v) = self.check(r) { self.modal = Some(Modal::Info { v, facts }); }
    }
    /// Open a batch tool with the current document already in it.
    fn open_tool(&mut self, id: &str) {
        if tools::in_place(id) {
            let count = self.doc().map(|d| d.sizes.len());
            let mut t = ToolPage::new(tools::find(id).unwrap());
            t.count = count;
            t.here = self.doc().map(|d| d.selected_range());
            self.modal = Some(Modal::Quick(Box::new(t)));
            return;
        }
        let Some(d) = self.doc() else { return };
        if d.dirty || d.path.is_none() { return self.fail("Save your changes first, then run this tool."); }
        let p = d.path.clone().unwrap();
        let mut t = ToolPage::new(tools::find(id).unwrap());
        t.add(vec![p]);
        self.tool = Some(t);
        self.active = None;
    }
    fn present(&mut self, on: bool) {
        let Some(d) = self.doc() else { return };
        let p = d.page;
        d.present = on;
        d.fit = if on { Fit::Page } else { Fit::Width };
        d.set_paper(d.paper);
        d.go(p);
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }
    fn read_aloud(&mut self) {
        if self.voice.take().is_some() { return; }
        let Some(d) = self.doc() else { return };
        let mut t = d.selected_text();
        if t.trim().is_empty() { t = d.pdf.text(d.page).unwrap_or_default(); }
        if t.trim().is_empty() { return self.fail("There is no text on this page to read. If it is a scan, run OCR PDF first."); }
        // Lines break mid-sentence in a PDF; only blank lines are real pauses.
        match speech::start(&t.replace("\n\n", "\u{1}").replace('\n', " ").replace('\u{1}', "\n\n")) { Ok(v) => self.voice = Some(v), Err(e) => self.fail(e) }
    }

    /// File actions and tabs, then the buttons for the chosen tab.
    fn toolbar(&mut self, ui: &mut Ui) {
        let Some(id) = self.active else { return };
        let mode = self.mode;
        if self.voice.as_mut().is_some_and(|v| !v.speaking()) { self.voice = None; }
        if self.voice.is_some() { ui.ctx().request_repaint_after(std::time::Duration::from_millis(500)); }
        let Some(d) = self.doc() else { return };
        let (ro, grid, undo, redo, side, dirty, two, paper, fit) = (d.read_only, d.grid, d.can_undo(), d.can_redo(), d.side, d.dirty, d.two_up, d.paper, d.fit);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let small = |ui: &mut Ui, g: &str, tip: &str, on: bool| ui.add_enabled(on, egui::Button::new(RichText::new(g).size(17.)).frame(false).min_size(vec2(30., 28.))).on_hover_text(tip).clicked();
            if small(ui, ic::FOLDER_OPEN, "Open (Ctrl+O)", true) { self.pick(Pick::Open); }
            if small(ui, ic::FLOPPY_DISK, "Save (Ctrl+S)", dirty) { self.save(id, false); }
            if small(ui, ic::EXPORT, "Save as (Ctrl+Shift+S)", true) { self.save(id, true); }
            if small(ui, ic::PRINTER, "Print (Ctrl+P)", true) { self.print(); }
            if small(ui, ic::ARROW_U_UP_LEFT, "Undo (Ctrl+Z)", undo) { self.doc().unwrap().step(true); }
            if small(ui, ic::ARROW_U_UP_RIGHT, "Redo (Ctrl+Y)", redo) { self.doc().unwrap().step(false); }
            ui.add_space(4.);
            ui.separator();
            ui.add_space(4.);
            for (t, n) in [(Tab::Edit, "Edit"), (Tab::Comment, "Comment"), (Tab::Forms, "Forms and Sign"), (Tab::Pages, "Pages"), (Tab::Protect, "Protect"), (Tab::View, "View")] {
                let on = self.tab == t;
                let r = ui.add(egui::Button::new(RichText::new(n).font(if on { theme::semibold(14.) } else { egui::FontId::proportional(14.) })).fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE));
                if on { ui.painter().hline(r.rect.x_range().shrink(10.), r.rect.max.y, egui::Stroke::new(2.5_f32, theme::ACCENT)); }
                if r.clicked() {
                    self.tab = t;
                    if let Some(d) = self.doc() { d.grid = t == Tab::Pages; }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(format!("{}  Find", ic::MAGNIFYING_GLASS)).frame(false)).clicked() { let d = self.doc().unwrap(); d.search.open = true; d.search.focus = true; }
            });
        });
        let mut set = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2., 4.);
            if big(ui, ic::SIDEBAR_SIMPLE, "Pages", side == Side::Pages && !grid, !grid) { let d = self.doc().unwrap(); d.side = if side == Side::Pages { Side::None } else { Side::Pages }; }
            ui.separator();
            let is = |m: Mode| mode == m && !grid;
            let mut m = |ui: &mut Ui, list: &[(&str, &str, Mode)]| for (g, n, x) in list { if big(ui, g, n, is(*x), !ro || *x == Mode::Select || *x == Mode::Snapshot || *x == Mode::Measure) { set = Some(*x); } };
            match self.tab {
                Tab::Edit => {
                    m(ui, &[(ic::CURSOR, "Select", Mode::Select), (ic::PENCIL_SIMPLE, "Edit Text", Mode::Edit), (ic::TEXT_T, "Add Text", Mode::AddText), (ic::IMAGE, "Picture", Mode::Image), (ic::SHAPES, "Shapes", Mode::Shapes), (ic::LINK, "Link", Mode::Link), (ic::CROP, "Crop", Mode::Crop)]);
                    if big(ui, ic::TEXT_AA, "Spelling", false, !ro) { self.open_spell(); }
                    if big(ui, ic::FILM_STRIP, "Media", false, !ro) { self.pick(Pick::Media); }
                    if big(ui, ic::SWAP, "Replace", false, !ro) { let d = self.doc().unwrap(); d.search.open = true; d.search.focus = true; }
                    ui.separator();
                    for (g, n, t) in [(ic::NOTE, "Headers and Footers", "header"), (ic::HASH, "Numbers", "number"), (ic::DROP_HALF, "Watermark", "watermark"), (ic::IMAGE_SQUARE, "Logo or Background", "logo")] {
                        let on = self.panel.as_ref().is_some_and(|p| p.t.tool.id == t);
                        if big(ui, g, n, on, !ro) { if on { self.close_panel(); } else { self.open_panel(t); } }
                    }
                    if big(ui, ic::SCAN, "OCR", false, !ro) { self.open_tool("ocr"); }
                }
                Tab::Comment => {
                    m(ui, &[(ic::CURSOR, "Select", Mode::Select), (ic::HIGHLIGHTER, "Highlight", Mode::Highlight), (ic::TEXT_UNDERLINE, "Underline", Mode::Underline), (ic::TEXT_STRIKETHROUGH, "Strike Out", Mode::Strike)]);
                    let draw = mode.draws() && !grid;
                    if big(ui, ic::SCRIBBLE, "Draw", draw, !ro) && !draw { set = Some(Mode::Pen); }
                    let mut m = |ui: &mut Ui, list: &[(&str, &str, Mode)]| for (g, n, x) in list { if big(ui, g, n, is(*x), !ro || *x == Mode::Measure) { set = Some(*x); } };
                    m(ui, &[(ic::CHAT_TEXT, "Note", Mode::Note), (ic::TEXTBOX, "Text Box", Mode::TextBox), (ic::CHAT_CENTERED_TEXT, "Callout", Mode::Callout), (ic::STAMP, "Stamp", Mode::Stamp), (ic::RULER, "Measure", Mode::Measure)]);
                    ui.separator();
                    if big(ui, ic::FILE_TEXT, "Summary", false, true) { self.open_tool("comments"); }
                    if big(ui, ic::CHATS, "All Comments", side == Side::Comments, true) { let d = self.doc().unwrap(); d.side = if side == Side::Comments { Side::None } else { Side::Comments }; }
                }
                Tab::Forms => {
                    m(ui, &[(ic::CURSOR, "Fill In", Mode::Select), (ic::SIGNATURE, "Sign", Mode::Sign)]);
                    if big(ui, ic::SEAL_CHECK, "Certificate", mode == Mode::Certify, !ro) { self.set_mode(Mode::Certify); }
                    if big(ui, ic::SEAL_QUESTION, "Check", false, true) { self.check_signs(); }
                    ui.separator();
                    let mut m = |ui: &mut Ui, list: &[(&str, &str, Mode)]| for (g, n, x) in list { if big(ui, g, n, is(*x), !ro) { set = Some(*x); } };
                    m(ui, &[(ic::TEXTBOX, "Text Field", Mode::Field(Field::Text)), (ic::ARTICLE, "Text Area", Mode::Field(Field::Multiline)), (ic::CHECK_SQUARE, "Checkbox", Mode::Field(Field::Check)), (ic::RADIO_BUTTON, "Radio", Mode::Field(Field::Radio)), (ic::CARET_CIRCLE_DOWN, "Dropdown", Mode::Field(Field::Choice)), (ic::SIGNATURE, "Sign Here", Mode::Field(Field::Sign))]);
                    if big(ui, ic::MAGIC_WAND, "Find Blanks", false, !ro) { self.open_blanks(); }
                }
                Tab::Pages => {
                    if big(ui, ic::SQUARES_FOUR, "Organize", grid, true) { let d = self.doc().unwrap(); d.grid = !grid; }
                    if big(ui, ic::FILE_PLUS, "Insert File", false, !ro) { self.pick(Pick::InsertPdf); }
                    if big(ui, ic::TAG, "Page Labels", false, !ro) { self.open_labels(); }
                    if big(ui, ic::SCAN, "From Scanner", false, !ro) { self.modal = Some(Modal::Scan(Box::new(ToolPage::new(tools::find("scan").unwrap())))); }
                    ui.separator();
                    for (g, n, t) in [(ic::SCISSORS, "Split", "split"), (ic::GRID_FOUR, "Per Sheet", "nup"), (ic::FRAME_CORNERS, "Resize Pages", "resize"), (ic::ARROWS_IN, "Compress", "compress")] { if big(ui, g, n, false, !ro) { if t == "resize" { self.open_resize(); } else { self.open_tool(t); } } }
                }
                Tab::Protect => {
                    m(ui, &[(ic::CURSOR, "Select", Mode::Select), (ic::DETECTIVE, "Redact", Mode::Redact)]);
                    ui.separator();
                    if big(ui, ic::LOCK, "Password", false, !ro) { self.modal = Some(Modal::Lock { new: String::new(), again: String::new() }); }
                    if big(ui, ic::INFO, "Properties", false, true) { self.show_info(); }
                    if big(ui, ic::PAPERCLIP, "Attachments", false, true) { self.show_files(); }
                    if big(ui, ic::PERSON_ARMS_SPREAD, "Accessibility", false, !ro) { self.open_access(); }
                }
                Tab::View => {
                    if big(ui, ic::ARROWS_OUT_LINE_HORIZONTAL, "Fit Width", fit == Fit::Width, true) { self.doc().unwrap().fit = Fit::Width; }
                    if big(ui, ic::FRAME_CORNERS, "Fit Page", fit == Fit::Page, true) { let d = self.doc().unwrap(); d.fit = Fit::Page; let p = d.page; d.go(p); }
                    let on = self.split.is_some();
                    if big(ui, ic::COLUMNS, "Side by Side", on, true) { self.toggle_split(None); }
                    if big(ui, ic::BOOK_OPEN, "Two Pages", two, true) { let d = self.doc().unwrap(); d.two_up = !two; let p = d.page; d.go(p); }
                    ui.separator();
                    if big(ui, ic::PALETTE, "Sepia", paper == Paper::Sepia, true) { self.doc().unwrap().set_paper(if paper == Paper::Sepia { Paper::White } else { Paper::Sepia }); }
                    if big(ui, ic::MOON, "Night", paper == Paper::Night, true) { self.doc().unwrap().set_paper(if paper == Paper::Night { Paper::White } else { Paper::Night }); }
                    if big(ui, ic::MONITOR_PLAY, "Present", false, true) { self.present(true); }
                    ui.separator();
                    if big(ui, ic::BOOKMARK_SIMPLE, "Bookmarks", side == Side::Outline, true) { let d = self.doc().unwrap(); d.side = if side == Side::Outline { Side::None } else { Side::Outline }; }
                    if big(ui, if self.voice.is_some() { ic::STOP } else { ic::SPEAKER_HIGH }, if self.voice.is_some() { "Stop" } else { "Read Aloud" }, self.voice.is_some(), true) { self.read_aloud(); }
                    if crate::host().is_some() {
                        if big(ui, ic::BOOKS, "Open In Library", false, true) { self.open_in_ficshelf(); }
                    } else if ficshelf_exe().is_some() && big(ui, ic::BOOKS, "Open In FicShelf", false, true) { self.open_in_ficshelf(); }
                    m(ui, &[(ic::CAMERA, "Snapshot", Mode::Snapshot)]);
                    if big(ui, ic::STACK, "Layers", false, !ro) { self.open_layers(); }
                }
            }
        });
        if let Some(m) = set { self.set_mode(m); }
    }

    /// Options for the current tool, or for whatever is selected.
    fn context_bar(&mut self, ui: &mut Ui) {
        let mode = self.mode;
        let Some(a) = self.active else { return };
        let Some(d) = self.docs.iter_mut().find(|d| d.id == a) else { return };
        let mut msg: Option<Result<()>> = None;
        let mut want = None;
        let mut sign = false;
        let mut redact = false;
        let mut new_mode = None;
        let mut acts = vec![];
        let mut reply = None;
        let mut my_stamp = None;
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(30.);
            let hint = |ui: &mut Ui, s: &str| { ui.add(egui::Label::new(RichText::new(s).color(theme::muted(ui))).truncate()); };
            if d.read_only { hint(ui, "Read only: the author restricted changes. Use Unlock PDF on the Home tab with the owner password to edit it."); return; }
            if d.grid {
                let t = d.target_pages();
                let n = t.len();
                let b = |ui: &mut Ui, g: &str, s: &str| ui.button(format!("{g}  {s}")).clicked();
                if b(ui, ic::ARROW_COUNTER_CLOCKWISE, "Left") { msg = Some(d.op(None, |p| p.rotate(&t, -1))); }
                if b(ui, ic::ARROW_CLOCKWISE, "Right") { msg = Some(d.op(None, |p| p.rotate(&t, 1))); }
                if b(ui, ic::TRASH, "Delete") { msg = Some(d.delete_pages(&t)); }
                if b(ui, ic::EXPORT, "Save as New PDF") { want = Some(Pick::Extract(d.id)); }
                if b(ui, ic::COPY, "Copy") { acts.push(Act::Pages(PageJob::Copy)); }
                if d.pasteable > 0 && b(ui, ic::CLIPBOARD, "Paste") { acts.push(Act::Pages(PageJob::Paste(t[n - 1] + 1))); }
                if b(ui, ic::PLUS, "Blank Page") { let s = d.sizes[t[n - 1]]; let at = t[n - 1] + 1; msg = Some(d.pages_op(|p| p.insert_blank(at, s.0, s.1))); }
                if b(ui, ic::FILE_PLUS, "Insert File") { want = Some(Pick::InsertPdf); }
                hint(ui, &format!("{n} selected. Drag to reorder, or onto another file’s tab to copy there."));
                return;
            }
            let text_style = |ui: &mut Ui, s: &mut Style| {
                if let Some(f) = theme::font_picker(ui, "editfont", crate::fonts::name(s.family), 160.) { s.family = crate::fonts::by_name(&f).unwrap_or(s.family); }
                ui.add(egui::DragValue::new(&mut s.size).range(4.0..=300.0).speed(0.25).max_decimals(1).suffix(" pt"));
                ui.toggle_value(&mut s.bold, ic::TEXT_B);
                ui.toggle_value(&mut s.italic, ic::TEXT_ITALIC);
                ui.color_edit_button_srgb(&mut s.color);
            };
            if let Some(t) = &mut d.typing {
                text_style(ui, &mut t.style);
                if t.item.is_none() { self.pens.text = t.style; }
                if t.para.is_some() {
                    for (g, a, tip) in [(ic::TEXT_ALIGN_LEFT, Align::Left, "Left"), (ic::TEXT_ALIGN_CENTER, Align::Center, "Center"), (ic::TEXT_ALIGN_RIGHT, Align::Right, "Right"), (ic::TEXT_ALIGN_JUSTIFY, Align::Justify, "Justify")] {
                        if ui.selectable_label(t.align == Some(a), g).on_hover_text(tip).clicked() { t.align = if t.align == Some(a) { None } else { Some(a) }; }
                    }
                    ui.add(egui::DragValue::new(&mut t.spacing).range(0.6..=4.0).speed(0.02).max_decimals(2).prefix("Spacing ×")).on_hover_text("Line spacing compared with now");
                    ui.checkbox(&mut d.push_down, "Move Text Below").on_hover_text("When a paragraph gets longer, push down what is under it");
                }
                // Turn each line into a list item, or back.
                for (g, num, tip) in [(ic::LIST_BULLETS, false, "Bullets"), (ic::LIST_NUMBERS, true, "Numbers")] {
                    if ui.button(g).on_hover_text(tip).clicked() {
                        let bare = |l: &str| -> String { let s = l.trim_start_matches("• "); match s.split_once(". ") { Some((n, r)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => r.into(), _ => s.into() } };
                        let has = |l: &str| if num { bare(l) != *l && !l.starts_with('•') } else { l.starts_with("• ") };
                        let on = t.buf.lines().all(has);
                        t.buf = t.buf.lines().enumerate().map(|(n, l)| if on { bare(l) } else if num { format!("{}. {}", n + 1, bare(l)) } else { format!("• {}", bare(l)) }).collect::<Vec<_>>().join("\n");
                    }
                }
                if t.item.is_some() && ui.button(format!("{}  Delete", ic::TRASH)).clicked() { t.buf.clear(); msg = Some(d.finish_typing().map(|_| ())); return; }
                hint(ui, if t.para.as_ref().is_some_and(|q| q.line_count() > 1) { "Click outside or Ctrl+Enter to apply, Esc to cancel" } else if t.item.is_some() { "Enter to apply, Esc to cancel" } else { "Click outside or Ctrl+Enter to place, Esc to cancel" });
                return;
            }
            if d.sel.is_some() {
                let what = match d.sel.as_ref().unwrap() { Sel::Shape(..) => "Shape Selected", Sel::Item(_, i) if i.kind == ItemKind::Image => "Picture Selected", Sel::Item(..) => "Text Selected", Sel::Annot(_, a) if a.subtype == AN_WIDGET => "Field Selected", Sel::Annot(..) => "Markup Selected" };
                ui.label(what);
                if matches!(d.sel, Some(Sel::Shape(..))) {
                    for c in [[0xC6, 0x28, 0x28], [0x1E, 0x55, 0xB3], [0x2E, 0x7D, 0x32], [0xE0, 0x7B, 0x00], [0x11, 0x11, 0x11], [0xFF, 0xFF, 0xFF]] {
                        let (r, resp) = ui.allocate_exact_size(vec2(22., 22.), egui::Sense::click());
                        ui.painter().circle(r.center(), 9., Color32::from_rgb(c[0], c[1], c[2]), egui::Stroke::new(1.0_f32, Color32::from_black_alpha(90)));
                        if resp.clicked() { msg = d.paint_selected(c, None); }
                    }
                    ui.color_edit_button_srgb(&mut self.pens.ink);
                    if ui.button("Use Color").clicked() { msg = d.paint_selected(self.pens.ink, None); }
                    ui.add(egui::DragValue::new(&mut self.pens.width).range(0.25..=30.0).speed(0.1).suffix(" pt"));
                    if ui.button("Use Color and Thickness").clicked() { msg = d.paint_selected(self.pens.ink, Some(self.pens.width)); }
                }
                if let Some(Sel::Item(p, i)) = d.sel.clone().filter(|s| matches!(s, Sel::Item(_, i) if i.kind == ItemKind::Image)) {
                    if ui.button(ic::ARROW_COUNTER_CLOCKWISE).on_hover_text("Turn Left").clicked() { msg = d.change_picture(|x, p, i| x.turn_item(p, i, -1)); }
                    if ui.button(ic::ARROW_CLOCKWISE).on_hover_text("Turn Right").clicked() { msg = d.change_picture(|x, p, i| x.turn_item(p, i, 1)); }
                    if ui.button(format!("{}  Crop", ic::CROP)).clicked() { d.pic = Some((p, i)); d.sel = None; new_mode = Some(Mode::PicCrop); }
                    if ui.button(format!("{}  Replace", ic::IMAGE)).clicked() { want = Some(Pick::ReplacePicture); }
                }
                if let Some(Sel::Annot(p, a)) = d.sel.clone().filter(|s| matches!(s, Sel::Annot(_, a) if a.subtype != AN_WIDGET)) {
                    if a.subtype == AN_FREETEXT && ui.button(format!("{}  Edit", ic::PENCIL_SIMPLE)).clicked() { let mut v = vec![]; d.edit_box(p, a.index, &mut v); acts = v; }
                    if ui.button(format!("{}  Reply", ic::ARROW_BEND_UP_LEFT)).clicked() { reply = Some(Modal::Reply { page: p, index: a.index, to: a.contents.clone(), text: String::new() }); }
                }
                if ui.button(format!("{}  Delete", ic::TRASH)).clicked() { msg = Some(d.delete_selected()); }
                hint(ui, "Drag to move. Pull a corner to resize (Shift stretches).");
                return;
            }
            let swatches = |ui: &mut Ui, c: &mut Rgb, list: &[Rgb]| {
                for s in list {
                    let (r, resp) = ui.allocate_exact_size(vec2(22., 22.), egui::Sense::click());
                    ui.painter().circle(r.center(), 9., Color32::from_rgb(s[0], s[1], s[2]), egui::Stroke::new(if s == c { 2.5_f32 } else { 1.0 }, if s == c { ui.visuals().text_color() } else { Color32::from_black_alpha(60) }));
                    if resp.clicked() { *c = *s; }
                }
                ui.color_edit_button_srgb(c);
            };
            const INK: [Rgb; 5] = [[0xC6, 0x28, 0x28], [0x1E, 0x55, 0xB3], [0x2E, 0x7D, 0x32], [0xE0, 0x7B, 0x00], [0x11, 0x11, 0x11]];
            const LIGHT: [Rgb; 5] = [[0xFF, 0xE0, 0x4D], [0xA5, 0xE8, 0x8B], [0x8F, 0xD6, 0xF5], [0xFF, 0xB0, 0xCB], [0xFF, 0xC3, 0x7A]];
            match mode {
                Mode::Select => hint(ui, "Select text to copy, fill in form fields, or click a mark-up to move it. Double-click a note to read it."),
                Mode::Edit => {
                    if ui.selectable_label(self.pens.paragraphs, "Paragraphs").clicked() { self.pens.paragraphs = true; }
                    if ui.selectable_label(!self.pens.paragraphs, "Single Lines").clicked() { self.pens.paragraphs = false; }
                    hint(ui, "Click text to change it. Drag text or pictures to move them.");
                }
                Mode::Link => hint(ui, "Drag a box over what should be clickable."),
                Mode::Shapes => hint(ui, "Click a line or shape to select it. Drag to move, pull a corner to resize."),
                Mode::Certify => hint(ui, "Drag a box where your digital signature should go, or click a “Sign here” field in Fill In mode."),
                Mode::TextBox => { swatches(ui, &mut self.pens.ink, &INK); hint(ui, "Click the page, or drag out a box."); }
                Mode::Callout => { swatches(ui, &mut self.pens.ink, &INK); hint(ui, "Drag from the thing you mean to where the words should go."); }
                Mode::PicCrop => hint(ui, "Drag a box around the part of the picture to keep. The rest is removed from the file."),
                Mode::Crop => hint(ui, "Drag a box around the part to keep."),
                Mode::Measure => {
                    if ui.selectable_label(!self.pens.area, "Distance").clicked() { self.pens.area = false; }
                    if ui.selectable_label(self.pens.area, "Area").clicked() { self.pens.area = true; }
                    ui.label("1 inch on paper =");
                    ui.add(egui::DragValue::new(&mut self.pens.scale).range(0.001..=1e6).speed(0.1).max_decimals(3));
                    egui::ComboBox::from_id_salt("unit").selected_text(self.pens.unit.clone()).width(54.).show_ui(ui, |ui| for u in ["in", "ft", "yd", "mi", "mm", "cm", "m", "km"] { if ui.selectable_label(self.pens.unit == u, u).clicked() { self.pens.unit = u.into(); } });
                    hint(ui, if self.pens.area { "Click each corner, double-click to finish." } else { "Drag between two points." });
                }
                Mode::Snapshot => hint(ui, "Drag a box to copy that part as a picture."),
                Mode::Field(Field::Radio) => hint(ui, "Drag a small box for each choice. Choices with the same group name belong together."),
                Mode::Field(_) => hint(ui, "Drag a box where the field should go. Click a field to move or delete it. Choose Fill In to try it."),
                Mode::AddText => { text_style(ui, &mut self.pens.text); hint(ui, "Click the page where the text should start."); }
                Mode::Image => { if ui.button("Choose Picture").clicked() { want = Some(Pick::Image); } hint(ui, "Click the page to place it."); }
                Mode::Sign => { if ui.button("New Signature").clicked() { sign = true; } hint(ui, "Click the page to place your signature. This adds a picture of it, not a certificate."); }
                Mode::Highlight | Mode::Underline | Mode::Strike => {
                    for (g, m) in [(ic::HIGHLIGHTER, Mode::Highlight), (ic::TEXT_UNDERLINE, Mode::Underline), (ic::TEXT_STRIKETHROUGH, Mode::Strike)] { if ui.selectable_label(mode == m, g).clicked() { new_mode = Some(m); } }
                    if mode == Mode::Highlight { swatches(ui, &mut self.pens.light, &LIGHT) } else { swatches(ui, &mut self.pens.ink, &INK) }
                    hint(ui, "Drag across text.");
                }
                m if m.draws() => {
                    for (g, t, x) in [(ic::SCRIBBLE, "Pen", Mode::Pen), (ic::MARKER_CIRCLE, "Marker (Shift for straight)", Mode::Marker), (ic::RECTANGLE, "Rectangle", Mode::Box), (ic::CIRCLE, "Ellipse", Mode::Ellipse), (ic::LINE_SEGMENT, "Line", Mode::Line), (ic::ARROW_UP_RIGHT, "Arrow", Mode::Arrow), (ic::POLYGON, "Polygon: click corners, double-click to finish", Mode::Poly), (ic::CLOUD, "Cloud: click corners, double-click to finish", Mode::Cloud)] {
                        if ui.selectable_label(mode == x, RichText::new(g).size(18.)).on_hover_text(t).clicked() { new_mode = Some(x); }
                    }
                    if mode == Mode::Marker { swatches(ui, &mut self.pens.light, &LIGHT) } else { swatches(ui, &mut self.pens.ink, &INK) }
                    ui.add(egui::Slider::new(&mut self.pens.width, 0.5..=12.).show_value(false)).on_hover_text("Thickness");
                    if matches!(mode, Mode::Poly | Mode::Cloud) { ui.label(RichText::new("Click the corners, double-click to finish.").color(theme::muted(ui))); }
                    if matches!(mode, Mode::Box | Mode::Ellipse | Mode::Poly | Mode::Cloud) {
                        ui.checkbox(&mut self.pens.fill, "Fill");
                        if self.pens.fill { ui.color_edit_button_srgb(&mut self.pens.light); }
                    }
                }
                Mode::Note => hint(ui, "Click the page where the note should go."),
                Mode::Stamp => {
                    if self.pens.stamp_pic.is_some() { ui.label("Picture Stamp"); }
                    for s in ["APPROVED", "REJECTED", "DRAFT", "PAID", "RECEIVED", "COPY"] { if ui.selectable_label(self.pens.stamp == s && self.pens.stamp_pic.is_none(), s).clicked() { self.pens.stamp = s.into(); self.pens.stamp_pic = None; } }
                    let mut rm = None;
                    for (n, s) in self.cfg.stamps.iter().enumerate() {
                        let t = s.text.lines().next().unwrap_or("").to_string();
                        let r = ui.selectable_label(self.pens.stamp == s.text, format!("{} {}", if s.picture.is_some() { ic::IMAGE } else { ic::STAMP }, short(&t, 18))).on_hover_text("Right-click to delete");
                        if r.clicked() { my_stamp = Some(n); }
                        r.context_menu(|ui| if ui.button("Delete").clicked() { rm = Some(n); ui.close_menu(); });
                    }
                    if let Some(n) = rm { if let Some(p) = self.cfg.stamps.remove(n).picture { let _ = std::fs::remove_file(cfg_dir().join(p)); } self.cfg.save(); }
                    if ui.button(format!("{}  New Stamp", ic::PLUS)).clicked() { reply = Some(Modal::Stamp { text: "REVIEWED\n{name} {date} {time}".into(), color: self.pens.ink }); }
                    swatches(ui, &mut self.pens.ink, &INK);
                }
                Mode::Redact => {
                    let n: usize = d.redactions.values().map(|r| r.len()).sum();
                    if ui.add_enabled(n > 0, theme::primary(format!("Apply {n} redaction{}", if n == 1 { "" } else { "s" }))).clicked() { redact = true; }
                    if ui.button("Find Private Info").on_hover_text("Marks emails, phone numbers, Social Security numbers and card numbers").clicked() {
                        let k = d.redact_private();
                        self.toasts.push(Toast { text: if k == 0 { "Nothing found. Scanned pages need OCR first.".into() } else { format!("Marked {k}. Check every page yourself: automatic search can miss things.") }, bad: false, until: ui.input(|i| i.time) + 8. });
                    }
                    if ui.add_enabled(n > 0, egui::Button::new("Clear Marks")).clicked() { d.redactions.clear(); }
                    hint(ui, "Drag a box over anything to remove. It is taken out of the file, not just covered.");
                }
                _ => {}
            }
        });
        if let Some(r) = msg { self.check(r); }
        self.act(acts);
        if reply.is_some() { self.modal = reply; }
        if let Some(n) = my_stamp { self.use_stamp(n); }
        if let Some(w) = want { self.pick(w); }
        if sign { self.open_sign(); }
        if let Some(m) = new_mode { self.set_mode(m); }
        if redact {
            let r = self.doc().unwrap().apply_redactions();
            if self.check(r).is_some() {
                let hard = self.doc().map(|d| d.hard).unwrap_or(0);
                self.say(format!("Redacted. Save the file to keep the result. The document title and bookmarks are not changed.{}", match hard { 0 => String::new(), 1 => " One page was too complex to take apart safely, so it became a picture.".into(), n => format!(" {n} pages were too complex to take apart safely, so they became pictures.") }));
            }
        }
    }

    fn status(&mut self, ui: &mut Ui) {
        let t = ui.input(|i| i.time);
        let Some(d) = self.doc() else { return };
        ui.horizontal(|ui| {
            let mut p = d.page + 1;
            let n = d.sizes.len();
            ui.label("Page");
            if ui.add(egui::DragValue::new(&mut p).range(1..=n).speed(0.2)).changed() { d.go(p - 1); }
            ui.label(format!("of {n}"));
            if d.password.is_some() { ui.label(RichText::new(ic::LOCK)).on_hover_text("Password protected. Saving keeps the password."); }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.selectable_label(d.fit == Fit::Page, ic::FRAME_CORNERS).on_hover_text("Fit Page").clicked() { d.fit = Fit::Page; let p = d.page; d.go(p); }
                if ui.selectable_label(d.fit == Fit::Width, ic::ARROWS_OUT_LINE_HORIZONTAL).on_hover_text("Fit Width").clicked() { d.fit = Fit::Width; }
                if ui.button(ic::MAGNIFYING_GLASS_PLUS).clicked() { d.set_zoom(d.zoom * 1.2, t); }
                ui.label(format!("{:.0}%", d.zoom * 100.));
                if ui.button(ic::MAGNIFYING_GLASS_MINUS).clicked() { d.set_zoom(d.zoom / 1.2, t); }
            });
        });
    }
    fn find_bar(&mut self, ui: &mut Ui) {
        let ctx = self.ctx.clone();
        let mut case = self.match_case;
        let Some(d) = self.doc() else { return };
        d.search_step(&ctx);
        let (mut all, mut mark) = (false, false);
        ui.horizontal(|ui| {
            ui.label(ic::MAGNIFYING_GLASS);
            let r = ui.add(egui::TextEdit::singleline(&mut d.search.text).hint_text("Find in this PDF").desired_width(260.).margin(vec2(8., 6.)));
            if std::mem::take(&mut d.search.focus) { r.request_focus(); }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { d.next_hit(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 }); r.request_focus(); }
            if ui.button(ic::CARET_UP).clicked() { d.next_hit(-1); }
            if ui.button(ic::CARET_DOWN).clicked() { d.next_hit(1); }
            let n = d.search.hits.len();
            ui.label(if d.search.text.is_empty() { String::new() } else if n > 0 { format!("{} of {n}{}", d.search.at + 1, if d.searching() { "…" } else { "" }) } else if d.searching() { "Searching…".into() } else { "Not found".into() });
            if ui.button(ic::X).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) { d.search.open = false; }
            if !d.read_only {
                ui.separator();
                ui.add(egui::TextEdit::singleline(&mut d.search.with).hint_text("Replace with").desired_width(180.).margin(vec2(8., 6.)));
                all = ui.add_enabled(n > 0 && !d.searching(), egui::Button::new("Replace All")).clicked();
                ui.checkbox(&mut case, "Match Case");
                mark = ui.add_enabled(n > 0 && !d.searching(), egui::Button::new("Mark to Redact")).clicked();
            }
        });
        if all || mark {
            let t = d.finish_typing();
            if self.check(t).is_none() { return; }
        }
        let d = self.doc().unwrap();
        if all {
            let (a, b, n) = (d.search.text.clone(), d.search.with.clone(), d.sizes.len());
            let r = d.op(None, |p| p.replace_all(0..n, &a, &b, case, false));
            if let Some((k, sub)) = self.check(r) { self.say(format!("Replaced {k}.{}", if sub { " Some words needed a similar font." } else { "" })); }
        } else if mark {
            let k = d.redact_hits();
            self.tab = Tab::Protect;
            self.set_mode(Mode::Redact);
            self.say(format!("Marked {k}. Press Apply to remove them for good."));
        }
        self.match_case = case;
    }

    fn modals(&mut self) {
        let Some(mut m) = self.modal.take() else { return };
        let ctx = self.ctx.clone();
        let mut keep = true;
        let mut again = false;
        let mut more = false;
        let mut run: Option<(&'static str, bool)> = None;
        let mut people = false;
        let mut settings = false;
        let mut update: Option<Option<crate::update::Release>> = None;
        let mut errors = false;
        let mut restart: Option<PathBuf> = None;
        let r = egui::Modal::new("modal".into()).frame(egui::Frame::popup(&ctx.style()).inner_margin(20)).show(&ctx, |ui| {
            ui.set_width(match &m { Modal::Sign { .. } => 520., Modal::Errors(_) => 620., #[cfg(not(windows))] Modal::Print(_) => 590., _ => 400. });
            match &mut m {
                Modal::Password { path, buf, wrong, lost } => {
                    ui.heading("Password Needed");
                    ui.label(format!("{} is locked.", path.file_name().unwrap_or_default().to_string_lossy()));
                    let r = ui.add(egui::TextEdit::singleline(buf).password(true).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    if *wrong { ui.label(RichText::new("That password didn’t work.").color(theme::GROUP[0])); }
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Open")).clicked() || enter { keep = false; match lost.take() { Some(l) => self.rescue(l, Some(buf.clone())), None => self.open_path(path.clone(), Some(buf.clone())) } }
                        if ui.button("Cancel").clicked() { keep = false; self.after_open = None; }
                    });
                }
                Modal::Resize(z) => {
                    ui.set_width(720.);
                    ui.heading("Resize Pages");
                    let n = self.doc().map_or(1, |d| d.sizes.len());
                    let u = ["in", "mm", "pt"][z.unit];
                    let per = [72., 72. / 25.4, 1.][z.unit];
                    let inch = z.unit == 0;
                    let say = |s: (f64, f64)| if inch { format!("{:.2} × {:.2} in", s.0 / per, s.1 / per) } else { format!("{:.0} × {:.0} {u}", s.0 / per, s.1 / per) };
                    let was = self.doc().and_then(|d| d.sizes.get(z.at).copied()).unwrap_or((612., 792.));
                    let now = z.size(was);
                    ui.horizontal(|ui| {
                        ui.label(format!("Now: {}", say(was)));
                        ui.add_space(20.);
                        ui.label(RichText::new(format!("New: {}", say(now))).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("unit").selected_text(["Inches", "Millimeters", "Points"][z.unit]).width(110.).show_ui(ui, |ui| for (k, t) in ["Inches", "Millimeters", "Points"].iter().enumerate() { ui.selectable_value(&mut z.unit, k, *t); });
                            ui.label("Units");
                        });
                    });
                    ui.separator();
                    let mut list = Err(anyhow::anyhow!(""));
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(390.);
                            ui.label(RichText::new("Size").font(theme::semibold(14.)));
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut z.custom, false, "Fixed Size");
                                egui::ComboBox::from_id_salt("paper").selected_text(tools::PAPER[z.paper].1).width(230.).height(400.).show_ui(ui, |ui| for (k, p) in tools::PAPER.iter().enumerate() { if ui.selectable_value(&mut z.paper, k, p.1).clicked() { z.custom = false; } });
                            });
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut z.custom, true, "Custom");
                                let step = [0.05, 1., 1.][z.unit];
                                for (t, v) in [("W", &mut z.wide), ("H", &mut z.high)] {
                                    ui.label(t);
                                    let mut x = *v / per;
                                    if ui.add(egui::DragValue::new(&mut x).speed(step).range(20. / per..=14400. / per).max_decimals(2).suffix(format!(" {u}"))).changed() { *v = x * per; z.custom = true; }
                                }
                            });
                            ui.add_enabled_ui(!z.custom, |ui| ui.horizontal(|ui| {
                                ui.label("Orientation");
                                for (k, t) in [(0, "As Each Page Is"), (1, "Portrait"), (2, "Landscape")] { ui.radio_value(&mut z.way, k, t); }
                            }));
                            ui.horizontal(|ui| {
                                ui.label("Contents");
                                ui.radio_value(&mut z.keep, false, "Scale to Fit");
                                ui.radio_value(&mut z.keep, true, "Keep Their Size").on_hover_text("On smaller paper, the edges are cut off");
                            });
                            ui.add_space(8.);
                            ui.label(RichText::new("Pages").font(theme::semibold(14.)));
                            ui.radio_value(&mut z.which, 0, "All Pages");
                            ui.radio_value(&mut z.which, 1, format!("Current page (page {})", z.here + 1));
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut z.which, 2, "These Pages");
                                if ui.add(egui::TextEdit::singleline(&mut z.list).hint_text("1, 8, 9-12").desired_width(190.).margin(vec2(8., 6.))).gained_focus() { z.which = 2; }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Subset");
                                let names = ["All Pages", "Odd Pages Only", "Even Pages Only"];
                                egui::ComboBox::from_id_salt("half").selected_text(names[z.half]).width(170.).show_ui(ui, |ui| for (k, t) in names.iter().enumerate() { ui.selectable_value(&mut z.half, k, *t); });
                            });
                            list = z.pages(n);
                        });
                        ui.vertical(|ui| {
                            let (area, _) = ui.allocate_exact_size(vec2(300., 320.), egui::Sense::hover());
                            ui.painter().rect_filled(area, 6., ui.visuals().widgets.inactive.bg_fill);
                            if z.pic.as_ref().is_none_or(|p| p.0 != z.at) {
                                if let Some(Ok(img)) = self.doc().map(|d| d.pdf.render(z.at, 420. / was.0.max(was.1), true, false)) { z.pic = Some((z.at, to_tex(&ctx, "resize", &img))); }
                            }
                            let hit = list.as_ref().is_ok_and(|l| l.contains(&z.at));
                            let to = if hit { now } else { was };
                            // Both sizes at one scale, so the change can be seen.
                            let k = (270. / to.0.max(was.0)).min(290. / to.1.max(was.1)) as f32;
                            let paper = egui::Rect::from_center_size(area.center(), vec2(to.0 as f32, to.1 as f32) * k);
                            ui.painter().rect_filled(paper, 0., Color32::WHITE);
                            let f = if z.keep || !hit { 1. } else { (to.0 / was.0).min(to.1 / was.1) as f32 };
                            if let Some(p) = &z.pic { ui.painter().with_clip_rect(paper).image(p.1.id(), egui::Rect::from_center_size(paper.center(), vec2(was.0 as f32, was.1 as f32) * k * f), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), Color32::WHITE); }
                            ui.horizontal(|ui| {
                                for (g, to) in [(ic::CARET_DOUBLE_LEFT, 0), (ic::CARET_LEFT, z.at.saturating_sub(1))] { if ui.add_enabled(z.at > 0, egui::Button::new(g)).clicked() { z.at = to; } }
                                ui.label(format!("Page {} of {n}{}", z.at + 1, if hit { "" } else { " (stays)" }));
                                for (g, to) in [(ic::CARET_RIGHT, z.at + 1), (ic::CARET_DOUBLE_RIGHT, n - 1)] { if ui.add_enabled(z.at + 1 < n, egui::Button::new(g)).clicked() { z.at = to; } }
                            });
                        });
                    });
                    if let Err(e) = &list { ui.label(RichText::new(e.to_string()).color(theme::GROUP[0])); }
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(list.is_ok(), theme::primary("Resize").min_size(vec2(90., 0.))).clicked() {
                            keep = false;
                            let l = list.as_ref().unwrap().clone();
                            let (w, h, way) = z.target();
                            let fit = if z.keep { crate::content::Fit::Keep } else { crate::content::Fit::Scale };
                            crate::busy::say("Resizing pages");
                            if let Some(r) = self.doc().map(|d| d.pages_rewrite(|p| { p.resize_pages(&l, w, h, way, fit)?; p.enable_form(); Ok(()) })) {
                                if self.check(r).is_some() { self.say(format!("Resized {} page{}. Ctrl+Z undoes it.", l.len(), if l.len() == 1 { "" } else { "s" })); }
                            }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Close(id) => {
                    let t = self.by_id(*id).map(|d| d.title.clone()).unwrap_or_default();
                    ui.heading("Save your changes?");
                    ui.label(format!("{t} has changes that aren’t saved."));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Save")).clicked() { keep = false; self.after_save = Some(*id); self.save(*id, false); }
                        if ui.button("Don’t Save").clicked() { keep = false; self.drop_doc(*id); }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Quit => {
                    let v: Vec<String> = self.docs.iter().filter(|d| d.dirty || !d.redactions.is_empty()).map(|d| d.title.clone()).collect();
                    ui.heading("Quit without saving?");
                    ui.label(format!("Not saved: {}", v.join(", ")));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Go Back")).clicked() { keep = false; }
                        if ui.button("Quit Anyway").clicked() { keep = false; self.note_places(true); self.leaving = true; self.docs.clear(); self.active = None; self.recovery.sync(&[], 0.); ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
                    });
                }
                Modal::Redact { id, save_as } => {
                    ui.heading("Redactions Aren’t Applied Yet");
                    ui.label("The marked areas are still readable in the file until you apply them.");
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Apply and Save")).clicked() {
                            keep = false;
                            if let Some(r) = self.by_id(*id).map(|d| d.apply_redactions()) { if self.check(r).is_some() { self.save(*id, *save_as); } }
                        }
                        if ui.button("Save Without Redacting").clicked() { keep = false; if let Some(d) = self.by_id(*id) { d.redactions.clear(); } self.save(*id, *save_as); }
                        if ui.button("Cancel").clicked() { keep = false; self.after_save = None; }
                    });
                }
                Modal::Note { page, index, at, text } => {
                    ui.heading("Note");
                    let r = ui.add(egui::TextEdit::multiline(text).desired_rows(5).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!text.trim().is_empty(), theme::primary("Save Note")).clicked() {
                            keep = false;
                            let c = self.pens.light;
                            let (p, i, a, t) = (*page, *index, *at, text.clone());
                            if let Some(r) = self.doc().map(|d| d.op(Some(p), |x| match i { Some(i) => x.set_note(p, i, &t), None => x.add_note(p, a, &t, c) })) { self.check(r); }
                            self.mode = Mode::Select;
                        }
                        if let Some(i) = *index { if ui.button("Delete").clicked() { keep = false; let p = *page; if let Some(r) = self.doc().map(|d| d.op(Some(p), |x| x.delete_annot(p, i))) { self.check(r); } } }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Sign { tab: t, strokes, name, photo, blue } => {
                    ui.heading("Your Signature");
                    ui.horizontal(|ui| {
                        ui.selectable_value(t, SignTab::Draw, "Draw");
                        ui.selectable_value(t, SignTab::Type, "Type");
                        ui.selectable_value(t, SignTab::Photo, "Use a Photo");
                        if *t != SignTab::Photo { ui.separator(); ui.selectable_value(blue, true, "Blue"); ui.selectable_value(blue, false, "Black"); }
                    });
                    let ink: Rgb = if *blue { [0x14, 0x2F, 0x8C] } else { [0x11, 0x11, 0x11] };
                    let c = Color32::from_rgb(ink[0], ink[1], ink[2]);
                    let (r, resp) = ui.allocate_exact_size(vec2(520., 180.), egui::Sense::drag());
                    ui.painter().rect(r, 8., Color32::WHITE, egui::Stroke::new(1.0_f32, Color32::from_gray(190)), egui::StrokeKind::Inside);
                    let mut ready = false;
                    match t {
                        SignTab::Draw => {
                            ui.painter().hline(r.min.x + 30.0..=r.max.x - 30., r.max.y - 45., egui::Stroke::new(1.0_f32, Color32::from_gray(205)));
                            if resp.drag_started() { strokes.push(vec![]); }
                            if let (Some(p), true, Some(s)) = (resp.interact_pointer_pos(), resp.dragged(), strokes.last_mut()) { s.push(((p.x - r.min.x).clamp(0., 520.), (p.y - r.min.y).clamp(0., 180.))); }
                            for s in strokes.iter() { ui.painter().line(s.iter().map(|p| r.min + vec2(p.0, p.1)).collect(), egui::Stroke::new(2.7_f32, c)); }
                            ready = strokes.iter().any(|s| s.len() > 1);
                        }
                        SignTab::Type => {
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if name.is_empty() { "Your Name" } else { name.as_str() }, egui::FontId::new(54., egui::FontFamily::Name("script".into())), if name.is_empty() { Color32::from_gray(200) } else { c });
                            ui.add(egui::TextEdit::singleline(name).hint_text("Type your name").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                            ready = !name.trim().is_empty();
                        }
                        SignTab::Photo => {
                            if let Some(p) = photo {
                                let s = p.tex.size_vec2();
                                let z = (480. / s.x).min(150. / s.y);
                                ui.painter().image(p.tex.id(), egui::Rect::from_center_size(r.center(), s * z), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), Color32::WHITE);
                                ready = true;
                            }
                            if ui.button("Choose Picture of Your Signature").clicked() { self.pick(Pick::SignImage); }
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(ready, theme::primary("Use Signature")).clicked() {
                            keep = false;
                            let img = match t { SignTab::Draw => sign::from_strokes(strokes, 520, 180, ink), SignTab::Type => sign::from_text(name.trim(), ink), SignTab::Photo => photo.as_ref().unwrap().img.clone() };
                            let _ = std::fs::create_dir_all(cfg_dir());
                            let _ = img.save(cfg_dir().join("signature.png"));
                            self.pens.signature = Some(Armed { tex: to_tex(&ctx, "sig", &img), img, jpeg: None });
                            self.mode = Mode::Sign;
                        }
                        if *t == SignTab::Draw && ui.button("Clear").clicked() { strokes.clear(); }
                        if ui.button("Cancel").clicked() { keep = false; if self.pens.signature.is_none() { self.mode = Mode::Select; } }
                    });
                }
                #[cfg(not(windows))]
                Modal::Print(b) => {
                    ui.heading("Print");
                    let n = self.doc().map(|d| d.sizes.len()).unwrap_or(0);
                    let list = tools::parse_pages(&b.pages, n);
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(320.);
                            let was = b.which;
                            egui::ComboBox::from_label("Printer").selected_text(short(&b.list[b.which], 28)).width(200.).show_ui(ui, |ui| for (i, p) in b.list.iter().enumerate() { ui.selectable_value(&mut b.which, i, p); });
                            if was != b.which { b.choices = print::choices(&b.list[b.which]); }
                            ui.horizontal(|ui| { ui.add(egui::DragValue::new(&mut b.copies).range(1..=999)); ui.label("copies"); });
                            ui.horizontal(|ui| { ui.label("Pages"); ui.add(egui::TextEdit::singleline(&mut b.pages).hint_text("All, or e.g. 1-3, 7").desired_width(190.)); });
                            if let Err(e) = &list { ui.label(RichText::new(e.to_string()).color(theme::GROUP[0])); }
                            for c in b.choices.iter_mut() {
                                let cur = c.values.iter().find(|v| v.0 == c.now).map(|v| v.1.clone()).unwrap_or_default();
                                egui::ComboBox::from_label(c.label).selected_text(short(&cur, 32)).width(200.).show_ui(ui, |ui| for (v, t) in &c.values { ui.selectable_value(&mut c.now, v.clone(), t); });
                            }
                            ui.horizontal(|ui| { ui.radio_value(&mut b.fit, true, "Fit to Paper"); ui.radio_value(&mut b.fit, false, "Actual Size"); });
                        });
                        ui.vertical(|ui| {
                            let Ok(list) = &list else { return };
                            b.at = b.at.min(list.len().saturating_sub(1));
                            let Some(p) = list.get(b.at).copied() else { return };
                            let get = |l: &str| b.choices.iter().find(|c| c.label == l);
                            let gray = get("Color").is_some_and(|c| c.values.iter().any(|v| v.0 == c.now && v.1 == "Black and White"));
                            let key = format!("{p}{gray}");
                            let size = self.doc().map(|d| d.sizes[p]).unwrap_or((612., 792.));
                            if b.look.as_ref().is_none_or(|l| l.0 != key) {
                                if let Some(Ok(mut img)) = self.doc().map(|d| d.pdf.render(p, 420. / size.0.max(size.1), true, false)) {
                                    if gray { img.pixels_mut().for_each(|p| { let g = ((p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) >> 8) as u8; *p = image::Rgba([g, g, g, 255]); }); }
                                    b.look = Some((key, to_tex(&ctx, "print", &img)));
                                }
                            }
                            // The paper as it comes out, turned the way the page lies
                            let sheet = get("Paper").and_then(|c| print::paper(&c.now)).unwrap_or(size);
                            let sheet = if (size.0 > size.1) == (sheet.0 > sheet.1) { sheet } else { (sheet.1, sheet.0) };
                            let z = (230. / sheet.0).min(300. / sheet.1);
                            let (r, _) = ui.allocate_exact_size(vec2(240., 310.), egui::Sense::hover());
                            let paper = egui::Rect::from_center_size(r.center(), vec2((sheet.0 * z) as f32, (sheet.1 * z) as f32));
                            ui.painter().rect(paper, 0., Color32::WHITE, egui::Stroke::new(1.0_f32, Color32::from_gray(150)), egui::StrokeKind::Outside);
                            let k = if b.fit { (sheet.0 / size.0).min(sheet.1 / size.1) } else { 1. } * z;
                            if let Some((_, t)) = &b.look { ui.painter_at(paper).image(t.id(), egui::Rect::from_center_size(paper.center(), vec2((size.0 * k) as f32, (size.1 * k) as f32)), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), Color32::WHITE); }
                            ui.horizontal(|ui| {
                                if ui.add_enabled(b.at > 0, egui::Button::new(ic::CARET_LEFT)).clicked() { b.at -= 1; }
                                ui.label(format!("Page {} ({} of {})", p + 1, b.at + 1, list.len()));
                                if ui.add_enabled(b.at + 1 < list.len(), egui::Button::new(ic::CARET_RIGHT)).clicked() { b.at += 1; }
                            });
                        });
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(list.is_ok(), theme::primary("Print").min_size(vec2(100., 0.))).clicked() {
                            keep = false;
                            let opts: Vec<(String, String)> = b.choices.iter().map(|c| (c.key.clone(), c.now.clone())).collect();
                            // Our page list understands more than the printer's does, so send just those pages.
                            let r = self.doc().map(|d| -> Result<()> { let all = b.pages.trim().is_empty(); let v = if all { d.pdf.save()? } else { d.pdf.extract(list.as_ref().unwrap())? }; print::print(&v, &b.list[b.which], b.copies, "", b.fit, &opts) });
                            if let Some(r) = r { if self.check(r).is_some() { self.say("Sent to the printer."); } }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Palette { text, at } => {
                    let r = ui.add(egui::TextEdit::singleline(text).hint_text("What do you want to do?").desired_width(f32::INFINITY).margin(vec2(10., 10.)));
                    if r.changed() { *at = 0; }
                    let (enter, up, down) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                    if !r.has_focus() && !enter { r.request_focus(); }
                    let low = text.trim().to_lowercase();
                    let open = self.active.is_some();
                    let mut list: Vec<(&'static str, &'static str, String, bool)> = KEYS.iter().filter(|k| k.0 != "palette" && (open || matches!(k.0, "open" | "reopen")) && low.split_whitespace().all(|w| k.1.to_lowercase().contains(w))).map(|k| (k.0, k.1, self.cfg.keys.get(k.0).cloned().unwrap_or_else(|| k.2.to_string()), false)).collect();
                    list.extend(tools::TOOLS.iter().filter(|t| t.group < 9 && home::matches(t, &low)).map(|t| (t.id, t.name, t.about.to_string(), true)));
                    // Names that start with what was typed come first.
                    list.sort_by_key(|x| !x.1.to_lowercase().starts_with(&low));
                    if down { *at = (*at + 1).min(list.len().saturating_sub(1)); }
                    if up { *at = at.saturating_sub(1); }
                    let mut go = enter.then(|| list.get(*at).map(|x| (x.0, x.3))).flatten();
                    egui::ScrollArea::vertical().max_height(360.).auto_shrink([false, true]).show(ui, |ui| for (n, (id, name, side, tool)) in list.iter().enumerate() {
                        let r = ui.add(egui::Button::new(format!("{}  {name}", if *tool { home::icon(id) } else { ic::CARET_RIGHT })).selected(n == *at).min_size(vec2(ui.available_width(), 28.)).shortcut_text(side));
                        if n == *at && (up || down) { r.scroll_to_me(None); }
                        if r.clicked() { go = Some((id, *tool)); }
                    });
                    if list.is_empty() { ui.label("Nothing by that name."); }
                    if let Some(g) = go { keep = false; run = Some(g); }
                }
                Modal::Review { doc, version, words, doubt, at, look } => {
                    ui.heading("Check the Text");
                    let same = self.active == Some(*doc) && self.doc().is_some_and(|d| d.version() == *version);
                    if doubt.is_empty() { ui.label(format!("All {} words look right.", words.len())); } else {
                        let k = doubt[*at];
                        let w = &mut words[k];
                        ui.label(RichText::new(format!("Doubtful word {} of {}, page {}. Fix it if it’s wrong, then press Enter.", *at + 1, doubt.len(), w.page + 1)).color(theme::muted(ui)));
                        if look.as_ref().is_none_or(|l| l.0 != k) {
                            if let Some(d) = self.doc().filter(|_| same) {
                                const Z: f64 = 2.5;
                                if let Ok(img) = d.pdf.render(w.page, Z, false, false) {
                                    let [x0, y0, x1, y1] = w.area;
                                    let (a, b) = (((x0 - 60.).max(0.) * Z) as u32, ((y0 - 12.).max(0.) * Z) as u32);
                                    let (cw, ch) = ((((x1 + 60.) * Z) as u32).min(img.width()).saturating_sub(a).max(1), (((y1 + 12.) * Z) as u32).min(img.height()).saturating_sub(b).max(1));
                                    let mut c = image::imageops::crop_imm(&img, a, b, cw, ch).to_image();
                                    // A line under the word in question
                                    let under = (((y1 + 1.5) * Z) as u32).saturating_sub(b);
                                    for x in ((x0 * Z) as u32).saturating_sub(a)..(((x1 * Z) as u32).saturating_sub(a)).min(cw) { for y in under..(under + 3).min(ch) { c.put_pixel(x, y, image::Rgba([13, 125, 115, 255])); } }
                                    *look = Some((k, to_tex(&ctx, "word", &c)));
                                }
                            }
                        }
                        if let Some((_, t)) = look { let s = t.size_vec2(); let z = (400. / s.x).min(150. / s.y).min(1.); ui.image((t.id(), s * z)); }
                        let r = ui.add(egui::TextEdit::singleline(&mut w.text).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if enter && *at + 1 < doubt.len() { *at += 1; }
                        if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                        ui.horizontal(|ui| {
                            if ui.add_enabled(*at > 0, egui::Button::new("Back")).clicked() { *at -= 1; }
                            if ui.add_enabled(*at + 1 < doubt.len(), egui::Button::new("Next")).clicked() { *at += 1; }
                        });
                    }
                    if !same { ui.label(RichText::new("The PDF was changed meanwhile. Close this and start again.").color(theme::GROUP[0])); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(same, theme::primary("Add the Text")).clicked() {
                            keep = false;
                            let r = self.doc().map(|d| d.op(None, |p| p.add_words(words)));
                            if r.and_then(|r| self.check(r)).is_some() { self.say("The scan is searchable now. Ctrl+Z undoes it."); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Quick(t) => {
                    ui.heading(t.tool.name);
                    let gone = tools::missing(t.tool.id);
                    if let Some(m) = gone { ui.add(egui::Label::new(m).selectable(true).wrap()); }
                    let mut w = None;
                    t.options(ui, true, &mut w, |_, _, _| {});
                    t.range_box(&ctx);
                    ui.label(RichText::new("Changes the open PDF. Ctrl+Z undoes it, and your file changes only when you save.").color(theme::muted(ui)));
                    ui.horizontal(|ui| {
                        if ui.add_enabled(gone.is_none(), theme::primary("Apply")).clicked() { keep = false; self.run_here(t); }
                        if t.tool.id == "ocr" && ui.add_enabled(gone.is_none(), egui::Button::new("Check Doubtful Words First")).clicked() { keep = false; self.read_words(t.opts.get("lang").cloned().unwrap_or_default()); }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Lock { new, again: twice } => {
                    let has = self.doc().is_some_and(|d| d.password.is_some());
                    ui.heading(if has { "Change the Password" } else { "Add a Password" });
                    ui.label(RichText::new("Needed to open the PDF from the next save on. There is no way to recover a forgotten password.").color(theme::muted(ui)));
                    let r = ui.add(egui::TextEdit::singleline(new).password(true).hint_text("New Password").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.add(egui::TextEdit::singleline(twice).password(true).hint_text("Type It Again").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    let same = new == twice;
                    if !twice.is_empty() && !same { ui.label(RichText::new("They don’t match.").color(theme::GROUP[0])); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(same && !new.is_empty(), theme::primary("Set Password")).clicked() { keep = false; let p = new.clone(); if let Some(d) = self.doc() { d.password = Some(p); d.dirty = true; } self.say("Save to lock the file with the new password."); }
                        if has && ui.button("Remove Password").clicked() { keep = false; if let Some(d) = self.doc() { d.password = None; d.dirty = true; } self.say("Save to remove the password."); }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Limit What Others Can Do…").clicked() { keep = false; more = true; }
                        if ui.button("Lock to People…").clicked() { keep = false; people = true; }
                    });
                }
                Modal::People { list, password } => {
                    ui.heading("Lock to Certain People");
                    ui.label(RichText::new("Only the people listed can open the copy, using their digital ID. Ask each for their certificate file, and add your own if you want to open it too.").color(theme::muted(ui)));
                    let mut rm = None;
                    for (n, p) in list.iter().enumerate() { ui.horizontal(|ui| { ui.label(format!("{}  {}", ic::USER, p.0)); if ui.add(egui::Button::new(ic::X).frame(false)).clicked() { rm = Some(n); } }); }
                    if let Some(n) = rm { list.remove(n); }
                    if ui.button(format!("{}  Add Certificates", ic::PLUS)).clicked() { self.pick(Pick::People); }
                    ui.separator();
                    let f = self.cfg.cert_id.clone();
                    ui.horizontal(|ui| {
                        if ui.button(format!("{}  {}", ic::FOLDER_OPEN, if f.is_empty() { "Your digital ID".to_string() } else { short(&Path::new(&f).file_name().unwrap_or_default().to_string_lossy(), 22) })).clicked() { self.pick(Pick::CertId); }
                        ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Its password").desired_width(130.));
                    });
                    ui.horizontal(|ui| {
                        let ready = !f.is_empty() && !password.is_empty();
                        let (add, save) = (ui.add_enabled(ready, egui::Button::new("Add Me")).clicked(), ui.add_enabled(ready, egui::Button::new("Save My Certificate to Share")).clicked());
                        if add || save {
                            let r = std::fs::read(&f).map_err(anyhow::Error::from).and_then(|d| crate::cert::public_part(&d, password));
                            if let Some(p) = self.check(r) { if save { self.pick(Pick::SavePublic(p.1)); } else if list.iter().all(|l| l.1 != p.1) { list.push(p); } }
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!list.is_empty(), theme::primary("Save Locked Copy")).clicked() {
                            let to: Vec<Vec<u8>> = list.iter().map(|p| p.1.clone()).collect();
                            let r = self.doc().map(|d| { d.settle(); if d.purges() { anyhow::bail!("Save first, so that deleted pages are really gone.") } crate::cert::lock_to(d.data(), &to) });
                            if let Some(v) = r.and_then(|r| self.check(r)) { keep = false; self.signed_bytes = v; self.pick(Pick::SaveLocked); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::UseId { path, password } => {
                    ui.heading("Locked to Certain People");
                    ui.label(format!("{} opens with a digital ID.", path.file_name().unwrap_or_default().to_string_lossy()));
                    let f = self.cfg.cert_id.clone();
                    if ui.button(format!("{}  {}", ic::FOLDER_OPEN, if f.is_empty() { "Choose your digital ID".to_string() } else { short(&Path::new(&f).file_name().unwrap_or_default().to_string_lossy(), 34) })).clicked() { self.pick(Pick::CertId); }
                    let r = ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Password of the digital ID").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!f.is_empty(), theme::primary("Open")).clicked() || (enter && !f.is_empty()) {
                            let r = (|| { let v = crate::cert::unlock(&std::fs::read(&*path)?, &std::fs::read(&f)?, password)?; DocView::new(self.next_id, Arc::new(v), None, None) })();
                            if let Some(mut d) = self.check(r) {
                                keep = false;
                                d.title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                                self.active = Some(d.id);
                                self.next_id += 1;
                                self.docs.push(d);
                                self.say("Saving makes a copy without the lock. To keep it locked, use Protect, Password, Lock to people.");
                            }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Certify { spot, password, reason, place } => {
                    ui.heading("Sign with a Digital ID");
                    let f = self.cfg.cert_id.clone();
                    ui.horizontal(|ui| {
                        if ui.button(format!("{}  {}", ic::FOLDER_OPEN, if f.is_empty() { "Choose your digital ID".to_string() } else { short(&Path::new(&f).file_name().unwrap_or_default().to_string_lossy(), 34) })).clicked() { self.pick(Pick::CertId); }
                        if f.is_empty() { ui.label(RichText::new("None yet? Home, Create digital ID").color(theme::muted(ui))); }
                    });
                    let r = ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Password of the digital ID").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.add(egui::TextEdit::singleline(reason).hint_text("Reason (optional)").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    ui.add(egui::TextEdit::singleline(place).hint_text("Location (optional)").desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!f.is_empty(), theme::primary("Sign and Save As")).clicked() || (enter && !f.is_empty()) {
                            let (s, p, r, l) = (spot.clone(), password.clone(), reason.clone(), place.clone());
                            let r = self.doc().map(|d| -> Result<Vec<u8>> { let id = std::fs::read(&f)?; Ok(crate::cert::sign(&d.bytes()?, &id, &p, &r, &l, s)?.0) });
                            if let Some(v) = r.and_then(|r| self.check(r)) { keep = false; self.signed_bytes = v; self.mode = Mode::Select; self.pick(Pick::SaveSigned); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Stamp { text, color } => {
                    ui.heading("New Stamp");
                    ui.label(RichText::new("The first line is large, the rest is small. {name}, {date} and {time} are filled in when you use it.").color(theme::muted(ui)));
                    ui.add(egui::TextEdit::multiline(text).desired_rows(3).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    ui.horizontal(|ui| { ui.label("Color"); ui.color_edit_button_srgb(color); });
                    ui.horizontal(|ui| {
                        ui.label("Your Name");
                        if ui.add(egui::TextEdit::singleline(&mut self.cfg.author).desired_width(200.)).changed() { *crate::engine::AUTHOR.lock().unwrap() = self.cfg.author.clone(); self.cfg.save(); }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!text.trim().is_empty(), theme::primary("Save Stamp")).clicked() {
                            keep = false;
                            self.cfg.stamps.push(MyStamp { text: text.trim().into(), color: *color, picture: None });
                            self.cfg.save();
                            self.use_stamp(self.cfg.stamps.len() - 1);
                        }
                        if ui.button(format!("{}  Use a Picture", ic::IMAGE)).clicked() { self.pick(Pick::StampPicture); }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Settings(wait) => {
                    ui.heading("Settings");
                    let mut back = !self.cfg.no_reopen;
                    let mut has = *self.has_menu.get_or_insert_with(crate::shell::has_menu);
                    if ui.checkbox(&mut has, if cfg!(windows) { "Pagewright in the right-click menu of PDFs" } else { "Pagewright in Dolphin’s right-click menu" }).changed() {
                        let r = this_app().map_err(Into::into).and_then(|a| crate::shell::menu(&a, has));
                        if self.check(r).is_some() { self.has_menu = Some(has); }
                    }
                    if ui.checkbox(&mut back, "Bring Back Last Session’s Tabs").changed() { self.cfg.no_reopen = !back; self.cfg.save(); }
                    ui.separator();
                    ui.label(RichText::new("Shortcuts: click one, then press the new keys. Backspace clears it.").color(theme::muted(ui)));
                    if let Some(id) = *wait {
                        let got = ctx.input(|i| i.events.iter().find_map(|e| match e { egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)), egui::Event::Copy => Some((Key::C, Modifiers::COMMAND)), egui::Event::Cut => Some((Key::X, Modifiers::COMMAND)), egui::Event::Paste(_) => Some((Key::V, Modifiers::COMMAND)), _ => None }));
                        if let Some((k, m)) = got {
                            let keys = if k == Key::Backspace || k == Key::Delete { String::new() } else { format!("{}{}{}{}", if m.command { "Ctrl+" } else { "" }, if m.alt { "Alt+" } else { "" }, if m.shift { "Shift+" } else { "" }, k.name()) };
                            // Plain letters belong to typing.
                            let plain = k != Key::Backspace && k != Key::Delete && !m.command && !m.alt && k.name().len() == 1;
                            if k != Key::Escape && !plain {
                                if !keys.is_empty() { for (o, _, d) in KEYS { if o != id && self.cfg.keys.get(o).map(String::as_str).unwrap_or(d) == keys { self.cfg.keys.insert(o.into(), String::new()); } } }
                                self.cfg.keys.insert(id.into(), keys);
                                self.cfg.save();
                            }
                            if !plain { *wait = None; }
                        }
                    }
                    egui::ScrollArea::vertical().max_height(330.).show(ui, |ui| egui::Grid::new("keyset").num_columns(2).spacing([24., 6.]).show(ui, |ui| for (id, label, d) in KEYS {
                        ui.label(label);
                        let cur = self.cfg.keys.get(id).map(String::as_str).unwrap_or(d);
                        let t = if *wait == Some(id) { "Press keys…" } else if cur.is_empty() { "None" } else { cur };
                        if ui.add(egui::Button::new(t).min_size(vec2(130., 0.))).clicked() { *wait = Some(id); }
                        ui.end_row();
                    }));
                    ui.horizontal(|ui| {
                        if ui.button("Close").clicked() { keep = false; }
                        if ui.button("Reset Shortcuts").clicked() { self.cfg.keys.clear(); self.cfg.save(); }
                    });
                }
                Modal::Link { page, rect, url, to, web } => {
                    ui.heading("Add a Link");
                    ui.horizontal(|ui| { ui.selectable_value(web, true, "Web Address"); ui.selectable_value(web, false, "Page in This PDF"); });
                    let n = self.doc().map(|d| d.sizes.len()).unwrap_or(1);
                    if *web { ui.add(egui::TextEdit::singleline(url).hint_text("https://").desired_width(f32::INFINITY).margin(vec2(8., 8.))); } else { ui.add(egui::DragValue::new(to).range(1..=n)); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!*web || !url.trim().is_empty(), theme::primary("Add Link")).clicked() {
                            keep = false;
                            let u = url.trim();
                            let u = if u.contains("://") || u.starts_with("mailto:") { u.to_string() } else if u.contains('@') { format!("mailto:{u}") } else { format!("https://{u}") };
                            let t = if *web { structure::Target::Url(u) } else { structure::Target::Page(*to - 1) };
                            let (p, r) = (*page, *rect);
                            if let Some(r) = self.doc().map(|d| d.op(Some(p), |x| { let m = x.view_matrix(p)?.inv(); x.restructure(|y| structure::add_link(y, p, &m.rect(&r), &t)) })) { if self.check(r).is_some() { self.say("Link added. Use Select to try it."); } }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Crop { page, rect } => {
                    ui.heading("Crop to this box?");
                    ui.label("Cropping hides what’s outside, but it stays in the file. Use Redact to remove something for good.");
                    ui.horizontal(|ui| {
                        let one = ui.add(theme::primary("This Page")).clicked();
                        let all = ui.button("All Pages").clicked();
                        if one || all {
                            keep = false;
                            let (p, r) = (*page, *rect);
                            if let Some(r) = self.doc().map(|d| { let s = d.sizes.clone(); let (w, h) = s[p]; d.pages_op(|x| { for i in if all { 0..s.len() } else { p..p + 1 } { x.crop(i, r.x0, r.y0, w - r.x1, h - r.y1)?; } x.close_pages(); Ok(()) }) }) { self.check(r); }
                            self.mode = Mode::Select;
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Field { page, rect, kind, name, options, required, date, calc, of } => {
                    ui.heading(if *kind == Field::Radio { "New Choice" } else { "New Field" });
                    let radio = *kind == Field::Radio;
                    let r = ui.add(egui::TextEdit::singleline(name).hint_text(if radio { "Group name, e.g. Payment" } else { "Name (optional)" }).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    if radio { ui.add(egui::TextEdit::singleline(options).hint_text("This choice, e.g. Card").desired_width(f32::INFINITY).margin(vec2(8., 8.))); }
                    if *kind == Field::Choice { ui.add(egui::TextEdit::multiline(options).hint_text("Choices, one per line").desired_rows(4).desired_width(f32::INFINITY).margin(vec2(8., 8.))); }
                    if *kind == Field::Text && !of.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label("Value");
                            egui::ComboBox::from_id_salt("calc").selected_text(SUMS[*calc].1).width(160.).show_ui(ui, |ui| for (n, s) in SUMS.iter().enumerate() { ui.selectable_value(calc, n, s.1); });
                        });
                        if *calc > 0 {
                            ui.label(RichText::new("Of These Fields:").color(theme::muted(ui)));
                            egui::ScrollArea::vertical().max_height(160.).show(ui, |ui| for (n, on) in of.iter_mut() { ui.checkbox(on, short(n, 44)); });
                        }
                    }
                    if *kind == Field::Text && *calc == 0 { ui.checkbox(date, "Date (shows a calendar)"); }
                    if *calc == 0 { ui.checkbox(required, "Required").on_hover_text("Other PDF apps mark it, and Pagewright reminds you when saving"); }
                    let list: Vec<String> = options.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                    let sum: Vec<String> = of.iter().filter(|o| o.1).map(|o| o.0.clone()).collect();
                    let ready = match kind { Field::Choice => !list.is_empty(), Field::Radio => !name.trim().is_empty(), _ => *calc == 0 || !sum.is_empty() };
                    ui.horizontal(|ui| {
                        if ui.add_enabled(ready, theme::primary(if radio { "Add Choice" } else { "Add Field" })).clicked() {
                            keep = false;
                            if radio { self.radio = name.trim().into(); }
                            let (p, r, k, n) = (*page, *rect, *kind, name.clone());
                            let rules = structure::Rules { required: *required && *calc == 0, calc: (*calc > 0).then(|| (SUMS[*calc].0, &sum[..])), date: *date };
                            if let Some(r) = self.doc().map(|d| d.op(Some(p), |x| { let m = x.view_matrix(p)?.inv(); x.restructure(|y| structure::add_field(y, p, &m.rect(&r), k, &n, &list, rules))?; x.enable_form(); x.form_recalc(&mut Default::default(), None)?; Ok(()) })) { self.check(r); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Words { page, index, b } => {
                    ui.heading(if b.tip.is_some() { "Callout" } else { "Text Box" });
                    let r = ui.add(egui::TextEdit::multiline(&mut b.text).desired_rows(4).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.horizontal(|ui| {
                        ui.label("Size");
                        ui.add(egui::DragValue::new(&mut b.size).range(5.0..=96.0).speed(0.25).max_decimals(1).suffix(" pt"));
                        ui.color_edit_button_srgb(&mut b.color);
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!b.text.trim().is_empty(), theme::primary("Save")).clicked() {
                            let (p, i) = (*page, *index);
                            let t = structure::TextBox { area: b.area, tip: b.tip, text: b.text.trim_end().into(), lines: vec![], size: b.size, color: b.color };
                            let r = self.doc().map(|d| d.op(Some(p), |x| x.write_box(p, i, t)));
                            if r.and_then(|r| self.check(r)).is_some() { keep = false; self.mode = Mode::Select; }
                        }
                        if let Some(i) = *index { if ui.button("Delete").clicked() { keep = false; let p = *page; if let Some(r) = self.doc().map(|d| d.op(Some(p), |x| x.delete_annot(p, i))) { self.check(r); } } }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Reply { page, index, to, text } => {
                    ui.heading("Reply");
                    if !to.trim().is_empty() { ui.label(RichText::new(short(to.trim(), 200)).color(theme::muted(ui))); }
                    let r = ui.add(egui::TextEdit::multiline(text).desired_rows(4).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!text.trim().is_empty(), theme::primary("Add Reply")).clicked() {
                            keep = false;
                            let (p, i, t) = (*page, *index, text.trim().to_string());
                            let r = self.doc().map(|d| { d.side = Side::Comments; d.op(Some(p), |x| x.add_reply(p, i, &t)) });
                            if let Some(r) = r { self.check(r); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Signs(list, note) => {
                    ui.heading("Digital Signatures");
                    egui::ScrollArea::vertical().max_height(380.).show(ui, |ui| for s in list.iter() {
                        let (head, more) = s.explain();
                        use crate::cert::Verdict::*;
                        let (g, c) = match s.verdict { Good if !s.later => (ic::SEAL_CHECK, theme::GROUP[1]), Broken => (ic::SEAL_WARNING, theme::GROUP[0]), _ => (ic::SEAL_QUESTION, theme::GROUP[2]) };
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(g).size(24.).color(c));
                            let known = !s.print.is_empty() && self.cfg.trusted.contains(&s.print);
                            ui.vertical(|ui| {
                                if known { ui.label(RichText::new("You trust this signer’s certificate.").color(theme::GROUP[1])); }
                                if !s.print.is_empty() && s.verdict == Good && !s.vouched && ui.button(if known { "Stop Trusting" } else { "Trust This Signer" }).on_hover_text("Do this only if you know this certificate is really theirs").clicked() {
                                    if known { self.cfg.trusted.retain(|t| *t != s.print); } else { self.cfg.trusted.push(s.print.clone()); }
                                    self.cfg.save();
                                }
                                ui.add(egui::Label::new(RichText::new(head).font(theme::semibold(14.))).wrap()); ui.add(egui::Label::new(RichText::new(more).color(theme::muted(ui))).wrap()); });
                        });
                        ui.add_space(8.);
                    });
                    if !note.is_empty() { ui.label(RichText::new(*note).color(theme::muted(ui))); }
                    if ui.button("Close").clicked() { keep = false; }
                }
                Modal::Scan(t) => {
                    ui.heading("Insert from Scanner");
                    if let Some(m) = tools::missing("scan") { ui.add(egui::Label::new(m).selectable(true).wrap()); } else if cfg!(windows) { ui.label("Windows will show its scanning window."); } else {
                        t.options(ui, true, &mut None, |_, _, _| {});
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(tools::missing("scan").is_none(), theme::primary("Scan")).clicked() {
                            keep = false;
                            let o = t.opts.clone();
                            if let Some((id, at)) = self.doc().map(|d| (d.id, d.target_pages().last().map(|p| p + 1).unwrap_or(0))) {
                                self.background("Scanning".into(), Goal::Insert(id, at), move |dir, _| Ok(vec![("Scan".into(), Piece::Sheets(tools::scan(dir, &|k: &str| o.get(k).map(String::as_str).unwrap_or(""))?))]));
                            }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Spell { list, at, ideas, fix } => {
                    ui.heading("Check Spelling");
                    let (page, word) = list[*at].clone();
                    ui.label(RichText::new(format!("Word {} of {}, page {}", *at + 1, list.len(), page + 1)).color(theme::muted(ui)));
                    ui.label(RichText::new(&word).font(theme::semibold(20.)).color(theme::GROUP[0]));
                    ui.horizontal_wrapped(|ui| for i in ideas.iter() { if ui.selectable_label(fix == i, i).clicked() { *fix = i.clone(); } });
                    ui.add(egui::TextEdit::singleline(fix).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    let mut next = false;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!fix.trim().is_empty() && *fix != word, theme::primary("Replace")).on_hover_text("Everywhere on this page").clicked() {
                            let r = self.doc().map(|d| d.op(Some(page), |p| p.replace_all(page..page + 1, &word, fix.trim(), true, true)));
                            next = r.and_then(|r| self.check(r)).is_some();
                        }
                        if ui.button("Skip").clicked() { next = true; }
                        for (t, keep) in [("Ignore All", false), ("Add to Dictionary", true)] {
                            if ui.button(t).clicked() {
                                crate::spell::learn(&word, keep);
                                let low = word.to_lowercase();
                                let mut k = 0;
                                list.retain(|w| { k += 1; k - 1 <= *at || w.1.to_lowercase() != low });
                                next = true;
                            }
                        }
                        if ui.button("Close").clicked() { keep = false; }
                    });
                    let langs = crate::spell::languages();
                    if langs.len() > 1 {
                        let cur = if self.cfg.spell_lang.is_empty() { "en_US".to_string() } else { self.cfg.spell_lang.clone() };
                        egui::ComboBox::from_label("Language").selected_text(&cur).show_ui(ui, |ui| for l in langs { if ui.selectable_label(l == cur, &l).clicked() { crate::spell::load(&l); self.cfg.spell_lang = l; self.cfg.save(); keep = false; again = true; } });
                    }
                    if next {
                        *at += 1;
                        if *at >= list.len() { keep = false; self.say("Spelling check finished."); } else {
                            *ideas = crate::spell::suggest(&list[*at].1);
                            *fix = ideas.first().cloned().unwrap_or(list[*at].1.clone());
                            let p = list[*at].0;
                            if let Some(d) = self.doc() { d.go(p); }
                        }
                    }
                }
                Modal::Layers(list) => {
                    ui.heading("Layers");
                    ui.label(RichText::new("Unticked layers are hidden on screen and in print.").color(theme::muted(ui)));
                    egui::ScrollArea::vertical().max_height(360.).show(ui, |ui| for (id, name, on) in list.iter_mut() {
                        if ui.checkbox(on, short(if name.is_empty() { "Unnamed" } else { name }, 48)).changed() {
                            let (id, on) = (*id, *on);
                            if let Some(r) = self.doc().map(|d| d.op(None, |x| x.restructure(|y| structure::show_layer(y, id, on)))) { self.check(r); }
                        }
                    });
                    // Object numbers can change when the file is rewritten.
                    if let Some(Ok(v)) = self.doc().map(|d| d.read_struct(structure::layers)) { *list = v; }
                    if ui.button("Close").clicked() { keep = false; }
                }
                Modal::Labels { look, prefix, start, pages } => {
                    ui.heading("Page Labels");
                    ui.label(RichText::new(format!("For {}. This changes what PDF apps call the pages, not what is printed on them.", if pages.len() == 1 { format!("page {} and the rest of its section", pages[0] + 1) } else { format!("{} selected pages", pages.len()) })).color(theme::muted(ui)));
                    let looks = [(Some('D'), "1, 2, 3"), (Some('r'), "i, ii, iii"), (Some('R'), "I, II, III"), (Some('a'), "a, b, c"), (Some('A'), "A, B, C"), (None, "No Number")];
                    egui::ComboBox::from_label("Numbers").selected_text(looks.iter().find(|l| l.0 == *look).map(|l| l.1).unwrap_or("")).show_ui(ui, |ui| for (l, t) in looks { ui.selectable_value(look, l, t); });
                    ui.horizontal(|ui| { ui.label("In Front"); ui.add(egui::TextEdit::singleline(prefix).hint_text("e.g. A-").desired_width(120.)); ui.label("Start At"); ui.add(egui::DragValue::new(start).range(1..=99999)); });
                    ui.label(format!("Looks like: {}, {}", structure::spell_label(&(*look, prefix.clone(), *start)), structure::spell_label(&(*look, prefix.clone(), *start + 1))));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Apply")).clicked() {
                            keep = false;
                            let (l, p, s, v) = (*look, prefix.clone(), *start, pages.clone());
                            let r = self.doc().map(|d| d.op(None, |x| x.restructure(|y| {
                                let mut all = structure::page_labels(y);
                                // One page stands for everything up to the next change of style.
                                let v = if v.len() == 1 { let a = v[0]; let mut b = a + 1; while b < all.len() && all[b].0 == all[a].0 && all[b].1 == all[a].1 && all[b].2 == all[b - 1].2 + 1 { b += 1; } (a..b).collect() } else { v };
                                for (n, i) in v.iter().enumerate() { all[*i] = (l, p.clone(), s + n as i64); }
                                structure::set_page_labels(y, &all)
                            })));
                            if let Some(r) = r { self.check(r); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Access(f) => {
                    ui.heading("Accessibility");
                    let row = |ui: &mut Ui, ok: bool, t: String| { ui.horizontal(|ui| { ui.label(RichText::new(if ok { ic::CHECK_CIRCLE } else { ic::WARNING_CIRCLE }).size(18.).color(if ok { theme::GROUP[1] } else { theme::GROUP[2] })); ui.add(egui::Label::new(t).wrap()); }); };
                    row(ui, f.tagged, if f.tagged { "Has tags for screen readers".into() } else { "No tags, so screen readers have to guess".into() });
                    row(ui, f.scans.is_empty(), if f.scans.is_empty() { "Every page has readable text".into() } else { format!("{} page{} only a picture. Run OCR first.", f.scans.len(), if f.scans.len() == 1 { " is" } else { "s are" }) });
                    let blank = f.pictures.iter().filter(|p| p.2.trim().is_empty()).count();
                    row(ui, blank == 0, if blank == 0 { "Every picture has a description".into() } else { format!("{blank} picture{} no description", if blank == 1 { " has" } else { "s have" }) });
                    if f.unnamed_fields > 0 { row(ui, false, format!("{} form fields have no spoken name (fixed when you add tags)", f.unnamed_fields)); }
                    if f.pages > 20 { row(ui, f.bookmarks, if f.bookmarks { "Has bookmarks".into() } else { "Long document without bookmarks".into() }); }
                    ui.horizontal(|ui| { ui.label("Title"); ui.add(egui::TextEdit::singleline(&mut f.title).desired_width(f32::INFINITY)); });
                    ui.horizontal(|ui| { ui.label("Language"); ui.add(egui::TextEdit::singleline(&mut f.lang).hint_text("en-US").desired_width(90.)); });
                    if !f.pictures.is_empty() {
                        ui.label("Describe each picture (leave decoration empty):");
                        let mut go = None;
                        egui::ScrollArea::vertical().max_height(190.).show(ui, |ui| for (p, n, t) in f.pictures.iter_mut() {
                            ui.horizontal(|ui| { if ui.button(format!("Page {}, no. {}", *p + 1, *n + 1)).clicked() { go = Some(*p); } ui.add(egui::TextEdit::singleline(t).desired_width(f32::INFINITY)); });
                        });
                        if let (Some(p), Some(d)) = (go, self.doc()) { d.go(p); }
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!f.title.trim().is_empty() && !f.lang.trim().is_empty(), theme::primary(if f.tagged { "Rebuild Tags" } else { "Add Tags" })).on_disabled_hover_text("Fill in the title and language first").clicked() {
                            keep = false;
                            let alts = f.pictures.iter().map(|(p, n, t)| ((*p, *n), t.trim().to_string())).collect();
                            let r = self.doc().map(|d| d.op(None, |x| crate::access::tag(x, &f.title, &f.lang, &alts)));
                            if let Some(n) = r.and_then(|r| self.check(r)) { self.say(if n == 0 { "Tags added. Tables and links get basic tags only, so have important documents checked by a person.".to_string() } else { format!("Tags added, except on {n} page{} built in an unusual way.", if n == 1 { "" } else { "s" }) }); }
                        }
                        if ui.button("Close").clicked() { keep = false; }
                    });
                }
                Modal::Blanks(v) => {
                    ui.heading(format!("Found {} blank{}", v.len(), if v.len() == 1 { "" } else { "s" }));
                    let pages: std::collections::BTreeSet<usize> = v.iter().map(|b| b.0).collect();
                    let n = |k: &dyn Fn(Field) -> bool| v.iter().filter(|b| k(b.1.kind)).count();
                    ui.label(format!("{} to type in, {} to tick, on {} page{}.", n(&|k| k != Field::Check), n(&|k| k == Field::Check), pages.len(), if pages.len() == 1 { "" } else { "s" }));
                    ui.label(RichText::new("Check the result afterwards. Click any field with a field tool active to move or delete it.").color(theme::muted(ui)));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Make Them Fillable")).clicked() {
                            keep = false;
                            let r = self.doc().map(|d| d.op(None, |x| {
                                let m: Vec<Mat> = v.iter().map(|b| x.view_matrix(b.0).map(|m| m.inv())).collect::<Result<_>>()?;
                                x.restructure(|y| v.iter().zip(&m).try_for_each(|((p, b), m)| structure::add_field(y, *p, &m.rect(&b.area), b.kind, &b.name, &[], structure::Rules { date: b.kind == Field::Text && b.name.to_lowercase().split(' ').any(|w| w == "date"), ..Default::default() })))?;
                                x.enable_form();
                                Ok(())
                            }));
                            if let Some(r) = r { if self.check(r).is_some() { self.mode = Mode::Select; self.say("Fields added. Click one to fill it in."); } }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Calendar(y, m) => {
                    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
                    ui.horizontal(|ui| {
                        if ui.button(ic::CARET_LEFT).clicked() { if *m == 1 { (*y, *m) = (*y - 1, 12); } else { *m -= 1; } }
                        if ui.button(ic::CARET_RIGHT).clicked() { if *m == 12 { (*y, *m) = (*y + 1, 1); } else { *m += 1; } }
                        ui.label(RichText::new(MONTHS[*m as usize - 1]).font(theme::semibold(16.)));
                        ui.add(egui::DragValue::new(y).range(1900..=2200).speed(0.1));
                    });
                    let leap = (*y % 4 == 0 && *y % 100 != 0) || *y % 400 == 0;
                    let days = [31, 28 + leap as u64, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][*m as usize - 1];
                    // Weekday of the first (Zeller's rule, Sunday = 0)
                    let (mm, yy) = if *m < 3 { (*m as i64 + 12, *y - 1) } else { (*m as i64, *y) };
                    let first = ((1 + 13 * (mm + 1) / 5 + yy + yy / 4 - yy / 100 + yy / 400).rem_euclid(7) + 6) % 7;
                    let mut pick = None;
                    egui::Grid::new("cal").spacing([4., 4.]).show(ui, |ui| {
                        for d in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"] { ui.label(RichText::new(d).color(theme::muted(ui))); }
                        ui.end_row();
                        for c in 0..(first as u64 + days) {
                            if c >= first as u64 { let d = c - first as u64 + 1; if ui.add_sized([44., 28.], egui::Button::new(d.to_string())).clicked() { pick = Some(d); } } else { ui.label(""); }
                            if c % 7 == 6 { ui.end_row(); }
                        }
                    });
                    if let Some(x) = pick { keep = false; let t = format!("{y:04}-{m:02}-{x:02}"); if let Some(d) = self.doc() { d.type_answer(&t); } }
                    if ui.button("Type It Instead").clicked() { keep = false; }
                }
                Modal::Recover(list) => {
                    ui.heading("Recover unsaved work?");
                    ui.label("Pagewright closed unexpectedly. These had changes that weren’t saved:");
                    for l in list.iter() { ui.label(RichText::new(short(&l.title, 50)).font(theme::semibold(14.))).on_hover_text(l.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()); }
                    ui.label(RichText::new("Recovering opens them here. Your files change only when you save.").color(theme::muted(ui)));
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Recover")).clicked() { keep = false; self.lost = std::mem::take(list); }
                        if ui.button("Discard").clicked() { keep = false; list.iter().for_each(|l| l.forget()); }
                        if ui.button("Later").clicked() { keep = false; }
                    });
                }
                Modal::Bookmark { index, title } => {
                    ui.heading(if index.is_some() { "Rename Bookmark" } else { "Bookmark This Page" });
                    let r = ui.add(egui::TextEdit::singleline(title).desired_width(f32::INFINITY).margin(vec2(8., 8.)));
                    if ui.memory(|m| m.focused().is_none()) { r.request_focus(); }
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if (ui.add_enabled(!title.trim().is_empty(), theme::primary("Save")).clicked() || enter) && !title.trim().is_empty() {
                            keep = false;
                            let (i, t) = (*index, title.trim().to_string());
                            if let Some(r) = self.doc().map(|d| { let p = d.page; d.op(None, |x| x.restructure(|y| match i { Some(i) => structure::rename_bookmark(y, i, &t), None => structure::add_bookmark(y, None, &t, p) })) }) { self.check(r); }
                        }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Info { v, facts } => {
                    ui.heading("Properties");
                    ui.label(RichText::new(facts.as_str()).color(theme::muted(ui)));
                    let ro = self.doc().is_some_and(|d| d.read_only);
                    egui::Grid::new("info").spacing([12., 8.]).show(ui, |ui| for (n, l) in ["Title", "Author", "Subject", "Keywords"].iter().enumerate() { ui.label(*l); ui.add_enabled(!ro, egui::TextEdit::singleline(&mut v[n]).desired_width(290.).margin(vec2(8., 6.))); ui.end_row(); });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!ro, theme::primary("Save")).clicked() { keep = false; let v = v.clone(); if let Some(r) = self.doc().map(|d| d.op(None, |x| x.restructure(|y| structure::set_info(y, &v)))) { self.check(r); } }
                        if ui.button("Cancel").clicked() { keep = false; }
                    });
                }
                Modal::Files(list) => {
                    ui.heading("Attachments");
                    if list.is_empty() { ui.label("No files are attached to this PDF."); }
                    let (id, ro) = self.doc().map(|d| (d.id, d.read_only)).unwrap_or((0, true));
                    for (n, (name, size)) in list.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(short(name, 30));
                            ui.label(RichText::new(tools::human(*size)).color(theme::muted(ui)));
                            if ui.button("Save a Copy").clicked() { self.pick(Pick::SaveAttachment(id, n)); }
                            if ui.add_enabled(!ro, egui::Button::new(ic::TRASH)).clicked() { keep = false; if let Some(r) = self.doc().map(|d| d.op(None, |x| x.restructure(|y| structure::detach(y, n)))) { self.check(r); } }
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!ro, theme::primary("Attach a File")).clicked() { keep = false; self.pick(Pick::Attach); }
                        if ui.button("Close").clicked() { keep = false; }
                    });
                }
                Modal::Errors(copied) => {
                    let list = crate::errlog::entries();
                    ui.heading("Error Log");
                    ui.label(RichText::new(if list.is_empty() { "No errors recorded on this computer.".to_string() } else { format!("{} recorded on this computer, newest first. Copy leaves out file names and folders.", if list.len() == 1 { "1 error".to_string() } else { format!("{} errors", list.len()) }) }).color(theme::muted(ui)));
                    ui.add_space(6.);
                    if !list.is_empty() {
                        egui::ScrollArea::vertical().max_height(360.).auto_shrink([false, true]).show(ui, |ui| {
                            for e in list.iter().take(200) {
                                ui.label(RichText::new(e).monospace().size(12.));
                                ui.separator();
                            }
                        });
                        ui.add_space(6.);
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!list.is_empty(), theme::primary(if *copied { "Copied" } else { "Copy" })).clicked() {
                            ui.ctx().copy_text(crate::errlog::hide_names(&list.join("\n\n")));
                            *copied = true;
                        }
                        if ui.add_enabled(!list.is_empty(), egui::Button::new("Open File")).clicked() { let _ = open::that_detached(crate::errlog::path()); }
                        if ui.add_enabled(!list.is_empty(), egui::Button::new("Clear")).clicked() { crate::errlog::clear(); *copied = false; }
                        if ui.button("Close").clicked() { keep = false; }
                    });
                }
                Modal::Update(r) => {
                    ui.heading(format!("Pagewright {} is available", r.version));
                    ui.label(format!("You have {}. Your open documents stay open until you restart.", env!("CARGO_PKG_VERSION")));
                    if !r.notes.is_empty() {
                        ui.add_space(6.);
                        egui::ScrollArea::vertical().max_height(180.).show(ui, |ui| { ui.label(RichText::new(&r.notes).color(theme::muted(ui))); });
                    }
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Update Now")).clicked() { keep = false; update = Some(Some(r.clone())); }
                        if ui.button("Later").clicked() { keep = false; }
                    });
                }
                Modal::Updated(exe, v) => {
                    ui.heading(format!("Pagewright {v} is installed"));
                    ui.label("Restart to start using it. You'll be asked to save anything unsaved first.");
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Restart Now")).clicked() { keep = false; restart = Some(exe.clone()); }
                        if ui.button("Later").clicked() { keep = false; }
                    });
                }
                Modal::About => {
                    ui.heading(format!("Pagewright {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Offline PDF editor and toolbox. Built on PDFium.");
                    ui.add_space(6.);
ui.label(RichText::new("Esc goes back to Select, Delete removes what’s selected, Ctrl+wheel zooms.").color(theme::muted(ui)));
                    ui.horizontal(|ui| {
                        if ui.button("Close").clicked() { keep = false; }
                        if ui.button("Settings and Shortcuts").clicked() { keep = false; settings = true; }
                        if ui.button("Check for Updates").clicked() { keep = false; update = Some(None); }
                        if ui.button("Error Log").clicked() { keep = false; errors = true; }
                        if ui.button("Licenses").clicked() {
                            let p = cfg_dir().join("THIRD-PARTY.txt");
                            let _ = std::fs::create_dir_all(cfg_dir());
                            let _ = std::fs::write(&p, include_bytes!("../../THIRD-PARTY.txt"));
                            let _ = open::that_detached(p);
                        }
                    });
                }
            }
        });
        let esc = ctx.input(|i| i.key_pressed(Key::Escape)) && !matches!(m, Modal::Settings(Some(_)));
        if r.should_close() && (esc || !matches!(m, Modal::Sign { .. } | Modal::Note { .. } | Modal::Field { .. } | Modal::Info { .. } | Modal::Words { .. } | Modal::Reply { .. } | Modal::Recover(_) | Modal::Spell { .. } | Modal::Review { .. } | Modal::Access(_) | Modal::Certify { .. } | Modal::People { .. } | Modal::UseId { .. } | Modal::Lock { .. } | Modal::Stamp { .. } | Modal::Settings(_))) { keep = false; self.after_save = None; }
        // A step inside may have opened the next dialog.
        if keep { self.modal = Some(m); }
        if again { self.open_spell(); }
        if settings { self.modal = Some(Modal::Settings(None)); }
        if errors { self.modal = Some(Modal::Errors(false)); }
        match update {
            Some(None) => self.background("Checking for updates".into(), Goal::Update(None), |_, _| {
                let r = crate::update::check()?;
                Ok(vec![(String::new(), Piece::Done(vec![], r.map(|r| serde_json::to_string(&r).unwrap_or_default()).into_iter().collect()))])
            }),
            Some(Some(r)) => {
                let what = format!("Downloading Pagewright {}", r.version);
                let rr = r.clone();
                self.background(what.clone(), Goal::Update(Some(r)), move |dir, tick| {
                    let exe = crate::update::install(&rr, dir, &mut |f| { tick.set(f * 0.95, what.clone()); !tick.halted() })?;
                    Ok(vec![(String::new(), Piece::File(exe))])
                });
            }
            None => {}
        }
        if let Some(exe) = restart {
            crate::update::restart_into(exe);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if people { self.modal = Some(Modal::People { list: vec![], password: String::new() }); }
        if let Some((id, tool)) = run { if !tool { self.command(id); } else if self.active.is_some() && tools::find(id).is_some_and(|t| t.takes == tools::Takes::EachPdf) { self.open_tool(id); } else { self.active = None; self.tool = tools::find(id).map(ToolPage::new); } }
        if more { self.open_tool("protect"); }
    }

    fn show_toasts(&mut self) {
        let now = self.ctx.input(|i| i.time);
        self.toasts.retain(|t| t.until > now);
        let mut close = None;
        for (n, t) in self.toasts.iter().enumerate() {
            egui::Area::new(egui::Id::new(("toast", n))).anchor(egui::Align2::CENTER_BOTTOM, vec2(0., -56. - 52. * n as f32)).order(egui::Order::Tooltip).show(&self.ctx, |ui| {
                egui::Frame::new().fill(if t.bad { Color32::from_rgb(0x8E, 0x2B, 0x1E) } else { Color32::from_rgb(0x24, 0x33, 0x30) }).corner_radius(8.).inner_margin(12).show(ui, |ui| {
                    ui.set_max_width(620.);
                    if ui.add(egui::Label::new(RichText::new(&t.text).color(Color32::WHITE)).sense(egui::Sense::click())).clicked() { close = Some(n); }
                });
            });
        }
        if let Some(n) = close { self.toasts.remove(n); }
        let now = self.ctx.input(|i| i.time);
        let mut stop = None;
        let quiet = |w: &Work| matches!(w.goal, Goal::Found(..)) || now - w.since <= 0.3;
        if self.work.iter().any(|w| !quiet(w)) {
            egui::Area::new("work".into()).anchor(egui::Align2::CENTER_BOTTOM, vec2(0., -150.)).order(egui::Order::Tooltip).show(&self.ctx, |ui| {
                for (n, w) in self.work.iter_mut().enumerate().filter(|w| !quiet(w.1)) {
                    let (at, what) = w.tick.at.lock().unwrap().clone();
                    // Some steps can't say how far they are, so the bar creeps on and never goes back.
                    let dt = ui.input(|i| i.stable_dt).min(0.1) as f64;
                    let aim = at.max(w.shown + (at + (1. - at) * 0.4 - w.shown).max(0.) * dt / 12.);
                    w.shown += (aim - w.shown) * (dt * 8.).min(1.);
                    egui::Frame::popup(ui.style()).inner_margin(14).show(ui, |ui| {
                        ui.set_width(380.);
                        ui.label(RichText::new(short(&if what.is_empty() || what == "This PDF" { format!("{}…", w.what) } else { format!("{what}…") }, 52)).font(theme::semibold(14.)));
                        ui.horizontal(|ui| {
                            ui.visuals_mut().extreme_bg_color = ui.visuals().widgets.inactive.bg_fill;
                            ui.add(egui::ProgressBar::new(w.shown as f32).desired_height(5.).desired_width(260.).fill(theme::ACCENT));
                            ui.add_sized(vec2(36., 20.), egui::Label::new(format!("{}%", (w.shown * 100.) as u32)));
                            if ui.button("Cancel").clicked() { stop = Some(n); }
                        });
                    });
                }
            });
        }
        if !self.work.is_empty() { self.ctx.request_repaint_after(std::time::Duration::from_millis(40)); }
        if let Some(w) = stop.and_then(|n| self.work.get(n)).filter(|w| matches!(w.goal, Goal::Save(..))) { w.tick.stop(); stop = None; }
        if let Some(n) = stop { let w = self.work.remove(n); w.tick.stop(); self.say(format!("{} canceled. Nothing was changed.", w.what)); }
        if !self.toasts.is_empty() { self.ctx.request_repaint_after(std::time::Duration::from_millis(500)); }
    }
}

fn tab(ui: &mut Ui, t: &str, on: bool) -> egui::Response {
    let f = if on { ui.visuals().widgets.active.bg_fill } else { Color32::TRANSPARENT };
    ui.add(egui::Button::new(RichText::new(t).font(if on { theme::semibold(13.5) } else { egui::FontId::proportional(13.5) })).fill(f))
}
fn big(ui: &mut Ui, glyph: &str, label: &str, on: bool, enabled: bool) -> bool {
    let w = ui.painter().layout_no_wrap(label.into(), egui::FontId::proportional(11.5), Color32::WHITE).size().x.max(34.) + 12.;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 48.), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let v = ui.visuals();
    let c = if !enabled { v.weak_text_color().gamma_multiply(0.6) } else if on { Color32::WHITE } else { v.text_color() };
    if on { ui.painter().rect_filled(r, 6., theme::ACCENT); } else if enabled && resp.hovered() { ui.painter().rect_filled(r, 6., v.widgets.hovered.bg_fill); }
    ui.painter().text(r.center() - vec2(0., 8.), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(20.), c);
    ui.painter().text(r.center() + vec2(0., 14.), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.5), c);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    enabled && resp.clicked()
}

impl App {
    fn exit(&mut self) {
        // Don't leave pages of someone's document lying about.
        let now = std::fs::metadata(Self::shared()).and_then(|m| m.modified()).ok();
        if self.copied_mine && now == self.copied_at { let _ = std::fs::remove_dir_all(Self::shared().parent().unwrap()); }
    }
}
impl App {
    /// What the page view asked for
    fn act(&mut self, acts: Vec<Act>) {
        for x in acts {
            match x {
                Act::Link(page, rect) => self.modal = Some(Modal::Link { page, rect, url: String::new(), to: 1, web: true }),
                Act::Crop(page, rect) => self.modal = Some(Modal::Crop { page, rect }),
                Act::Field(page, rect, kind) => {
                    let of = if kind == Field::Text { self.doc().and_then(|d| d.read_struct(structure::fields).ok()).unwrap_or_default().into_iter().filter(|f| f.kind == b"Tx").map(|f| (f.name, false)).collect() } else { vec![] };
                    self.modal = Some(Modal::Field { page, rect, kind, name: if kind == Field::Radio { self.radio.clone() } else { String::new() }, options: String::new(), required: false, date: false, calc: 0, of });
                }
                Act::Words(page, index, b) => self.modal = Some(Modal::Words { page, index, b }),
                Act::Pages(j) => self.page_job(j),
                Act::Files(f, at) => self.insert_files(&f, at),
                Act::Certify(s) => self.certify(s),
                Act::Say(s) => self.say(s),
                Act::Fail(s) => self.fail(s),
                Act::Note { page, index, at, text } => self.modal = Some(Modal::Note { page, index, at, text }),
                Act::NeedSignature => self.open_sign(),
                Act::NeedImage => self.pick(Pick::Image),
                Act::Play(name, data) => {
                    let r = (|| { let s = tools::Scratch::new()?; let f = s.0.join(&name); std::fs::write(&f, &data)?; open::that_detached(&f)?; Ok(s) })();
                    if let Some(s) = self.check(r) { self.playing.push(s); self.say("Opening in your player."); }
                }
                Act::Url(u) => { let _ = open::that_detached(u); }
                Act::Done => self.mode = Mode::Select,
            }
        }
    }
    fn frame(&mut self, ctx: &egui::Context) {
        while let Ok((w, f)) = self.rx.try_recv() { self.picked(w, f); }
        self.finish_work();
        if self.modal.is_none() { if let Some(l) = self.lost.pop() { self.rescue(l, None); } }
        let t = ctx.input(|i| i.time);
        self.recovery.sync(&self.docs, t);
        self.note_places(false);
        if self.docs.iter().any(|d| d.dirty) { ctx.request_repaint_after(std::time::Duration::from_secs(10)); }
        self.watch_files(t);
        let now = self.drops.poll(ctx);
        if self.modal.is_none() { self.take_drop(now); }
        self.carry_step();
        if let Some(d) = self.doc() { d.thumb_area = None; }
        if ctx.input(|i| i.viewport().close_requested()) && self.saving(None) {
            // Finish writing first, then close.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quitting = true;
        } else if ctx.input(|i| i.viewport().close_requested()) {
            self.docs.iter_mut().for_each(|d| d.settle());
            if self.docs.iter().any(|d| d.dirty || d.typing.is_some() || !d.redactions.is_empty()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.modal = Some(Modal::Quit);
            } else { self.note_places(true); self.leaving = true; }
            if let Some(r) = self.tool.as_ref().and_then(|t| t.run.as_ref()).filter(|r| r.busy) { r.stop(); }
        }
        if self.modal.is_none() { self.shortcuts(); }
        if let Some(i) = self.docs.iter().position(|d| Some(d.id) == self.active) { self.last_doc = i; }
        let bar = |m: i8| egui::Frame::new().fill(ctx.style().visuals.panel_fill).inner_margin(egui::Margin::symmetric(8, m));
        if self.doc().is_some_and(|d| d.present) {
            if ctx.input(|i| i.key_pressed(Key::Escape)) { self.present(false); }
            let (a, keys) = (self.active, self.modal.is_none());
            if let Some(d) = self.docs.iter_mut().find(|d| Some(d.id) == a) {
                d.keys_on = keys;
                egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ctx, |ui| d.canvas(ui, &mut self.mode, &mut self.pens, &mut vec![]));
            }
            self.modals();
            return;
        }
        egui::TopBottomPanel::top("tabs").frame(bar(5)).show(ctx, |ui| self.tabs(ui));
        if self.doc().is_none() {
            egui::CentralPanel::default().show(ctx, |ui| if self.tool.is_some() { self.tool_page(ui) } else { self.home(ui) });
        } else {
            egui::TopBottomPanel::top("tools").frame(bar(4)).show(ctx, |ui| self.toolbar(ui));
            egui::TopBottomPanel::top("context").frame(bar(4)).show(ctx, |ui| self.context_bar(ui));
            if self.doc().is_some_and(|d| d.search.open) { egui::TopBottomPanel::top("find").frame(bar(5)).show(ctx, |ui| self.find_bar(ui)); }
            egui::TopBottomPanel::bottom("status").frame(bar(3)).show(ctx, |ui| self.status(ui));
            self.panel_ui(ctx);
            if self.panel.is_none() { self.split_ui(ctx); }
            let roomy = (self.panel.is_none() && self.split.is_none()) || ctx.screen_rect().width() > 1000.;
            let mut name = self.cfg.author.clone();
            if ctx.input(|i| i.focused) { self.fetch_copied(); }
            let tag = self.copied_tag.clone();
            let ready = self.copied.as_ref().map(|c| c.1).unwrap_or(0);
            if let Some(d) = self.doc() { d.pasteable = ready; d.paste_tag = tag; }
            let mut acts = vec![];
            let dark = self.dark;
            let a = self.active;
            let keys_on = self.modal.is_none();
            let mut mark = None;
            let mut drop = None;
            let mut settle = None;
            if let Some(d) = self.docs.iter_mut().find(|d| Some(d.id) == a) {
                d.keys_on = keys_on;
                d.set_thumb(if self.cfg.thumb > 0. { self.cfg.thumb } else { 128. });
                if !d.grid && d.side != Side::None && roomy {
                    egui::SidePanel::left("side").frame(bar(6)).resizable(false).exact_width(if d.side == Side::Pages { d.thumb.max(110.) + 56. } else { 260. }).show(ctx, |ui| {
                        match d.side {
                            Side::Pages => {
                                let mut w = d.thumb;
                                ui.spacing_mut().slider_width = ui.available_width() - 14.;
                                let r = ui.add(egui::Slider::new(&mut w, 64.0..=300.).show_value(false)).on_hover_text("Thumbnail size");
                                if r.changed() { self.cfg.thumb = w; }
                                if r.drag_stopped() || (r.changed() && !r.dragged()) { self.cfg.save(); }
                                d.thumbnails(ui, false, &mut acts)
                            }
                            Side::Comments => {
                                d.comments_step(ctx);
                                ui.label(RichText::new("Comments and Markups").font(theme::semibold(14.)));
                                ui.horizontal(|ui| { ui.label("Your Name"); ui.add(egui::TextEdit::singleline(&mut name).hint_text("On new comments").desired_width(f32::INFINITY)); });
                                ui.add_space(4.);
                                let f = &mut self.filter;
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(&mut f.0).hint_text("Search comments").desired_width(118.));
                                    egui::ComboBox::from_id_salt("kinds").selected_text(if f.1.is_empty() { "All" } else { f.1 }).width(70.).show_ui(ui, |ui| for k in ["", "Note", "Text Box", "Highlight", "Underline", "Strikeout", "Drawing or Stamp"] { ui.selectable_value(&mut f.1, k, if k.is_empty() { "All" } else { k }); });
                                });
                                ui.checkbox(&mut f.2, "Hide Resolved");
                                let mut go = None;
                                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                                    if d.comments.is_empty() { ui.label(RichText::new("None yet.").color(theme::muted(ui))); }
                                    // A comment, then its replies, then replies to those
                                    let mut order: Vec<(usize, usize)> = vec![];
                                    fn add(all: &[(usize, Annot)], n: usize, depth: usize, out: &mut Vec<(usize, usize)>) {
                                        if out.iter().any(|o| o.0 == n) { return; }
                                        out.push((n, depth));
                                        for (k, c) in all.iter().enumerate() { if c.0 == all[n].0 && c.1.reply_to == Some(all[n].1.index) { add(all, k, depth + 1, out); } }
                                    }
                                    for (n, c) in d.comments.iter().enumerate() { if c.1.reply_to.is_none_or(|r| !d.comments.iter().any(|x| x.0 == c.0 && x.1.index == r)) { add(&d.comments, n, 0, &mut order); } }
                                    // A thread shows if anything in it matches.
                                    let low = f.0.to_lowercase();
                                    let hit = |n: usize| { let a = &d.comments[n].1; low.is_empty() || a.contents.to_lowercase().contains(&low) || a.author.to_lowercase().contains(&low) };
                                    let mut show = vec![false; order.len()];
                                    let mut k = 0;
                                    while k < order.len() {
                                        let end = (k + 1..order.len()).find(|j| order[*j].1 == 0).unwrap_or(order.len());
                                        let top = &d.comments[order[k].0].1;
                                        let ok = (f.1.is_empty() || crate::extra::kind(top) == f.1) && !(f.2 && top.resolved) && (k..end).any(|j| hit(order[j].0));
                                        (k..end).for_each(|j| show[j] = ok);
                                        k = end;
                                    }
                                    for (n, depth) in order.into_iter().zip(show).filter(|x| x.1).map(|x| x.0) {
                                        let (p, a) = &d.comments[n];
                                        let kind = match a.subtype { _ if depth > 0 => "Reply", AN_TEXT => "Note", AN_FREETEXT => "Text Box", AN_HIGHLIGHT => "Highlight", AN_UNDERLINE => "Underline", AN_STRIKE => "Strikeout", AN_STAMP => "Drawing or Stamp", _ => "Markup" };
                                        let first = if depth > 0 { kind.to_string() } else { format!("Page {}  ·  {kind}", p + 1) };
                                        let who: Vec<&str> = [if a.resolved { "✓ Resolved" } else { "" }, a.author.as_str(), a.date.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
                                        let t = format!("{first}{}{}{}", if a.contents.is_empty() { "" } else { "\n" }, short(a.contents.trim(), 300), if who.is_empty() { String::new() } else { format!("\n{}", who.join(", ")) });
                                        ui.horizontal(|ui| {
                                            ui.add_space(depth.min(4) as f32 * 14.);
                                            let b = ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| ui.add(egui::Button::new(t).wrap())).inner;
                                            if b.clicked() { go = Some((*p, a.rect.y0)); }
                                            if !d.read_only { b.on_hover_text("Right-click to reply, resolve or delete").context_menu(|ui| {
                                                if ui.button("Reply").clicked() { mark = Some(Modal::Reply { page: *p, index: a.index, to: a.contents.clone(), text: String::new() }); ui.close_menu(); }
                                                if depth == 0 && ui.button(if a.resolved { "Open Again" } else { "Mark Resolved" }).clicked() { settle = Some((*p, a.index, !a.resolved)); ui.close_menu(); }
                                                if ui.button("Delete").clicked() { drop = Some((*p, a.index)); ui.close_menu(); }
                                            }); }
                                        });
                                    }
                                });
                                if let Some((p, i, on)) = settle { if let Err(e) = d.op(Some(p), |x| x.resolve(p, i, on)) { acts.push(Act::Fail(cli::explain(&e))); } }
                                if let Some((p, i)) = drop { if let Err(e) = d.op(Some(p), |x| x.delete_annot(p, i)) { acts.push(Act::Fail(cli::explain(&e))); } }
                                if let Some((p, y)) = go { d.show(p, y); }
                            }
                            _ => {
                                if ui.add_enabled(!d.read_only, egui::Button::new(format!("{}  Bookmark This Page", ic::PLUS))).clicked() { mark = Some(Modal::Bookmark { index: None, title: format!("Page {}", d.page + 1) }); }
                                let (mut go, mut del, mut shift, mut aim) = (None, None, None, None);
                                if d.outline.len() > 5 { ui.add(egui::TextEdit::singleline(&mut self.find_mark).hint_text("Search bookmarks").desired_width(f32::INFINITY)); } else { self.find_mark.clear(); }
                                let low = self.find_mark.trim().to_lowercase();
                                let depths: Vec<usize> = d.outline.iter().map(|o| o.depth).collect();
                                // Dragging reorders; only the whole list, so a search hides no gaps.
                                let can_drag = !d.read_only && low.is_empty();
                                if can_drag && d.outline.len() > 1 { ui.label(RichText::new("Drag to reorder; drop onto one to put it inside.").color(theme::muted(ui)).small()); }
                                let here = d.page;
                                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| for (n, o) in d.outline.iter().enumerate().filter(|o| low.is_empty() || o.1.title.to_lowercase().contains(&low)) {
                                    let row = ui.horizontal(|ui| {
                                        ui.add_space(o.depth as f32 * 14.);
                                        let mut r = ui.add(egui::Button::new(short(&o.title, 60)).frame(false).wrap_mode(egui::TextWrapMode::Extend));
                                        if can_drag {
                                            r = r.interact(egui::Sense::click_and_drag());
                                            r.dnd_set_drag_payload(n);
                                            if r.dragged() { ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing); }
                                        }
                                        if r.clicked() { go = o.page; }
                                        if !d.read_only { r.context_menu(|ui| {
                                            if ui.button("Rename").clicked() { mark = Some(Modal::Bookmark { index: Some(n), title: o.title.clone() }); ui.close_menu(); }
                                            if ui.button(format!("Point to This Page ({})", here + 1)).on_hover_text("Make this bookmark go to the page you are on").clicked() { aim = Some(n); ui.close_menu(); }
                                            ui.separator();
                                            let (prev, next, parent) = (bookmark_prev(&depths, n), bookmark_next(&depths, n), bookmark_parent(&depths, n));
                                            if ui.add_enabled(prev.is_some(), egui::Button::new("Move Up")).clicked() { shift = prev.map(|p| (n, p, structure::Place::Before)); ui.close_menu(); }
                                            if ui.add_enabled(next.is_some(), egui::Button::new("Move Down")).clicked() { shift = next.map(|x| (n, x, structure::Place::After)); ui.close_menu(); }
                                            if ui.add_enabled(prev.is_some(), egui::Button::new("Indent")).on_hover_text("Put it inside the bookmark above").clicked() { shift = prev.map(|p| (n, p, structure::Place::Inside)); ui.close_menu(); }
                                            if ui.add_enabled(parent.is_some(), egui::Button::new("Outdent")).on_hover_text("Take it out of the bookmark it is in").clicked() { shift = parent.map(|p| (n, p, structure::Place::After)); ui.close_menu(); }
                                            ui.separator();
                                            if ui.button("Delete").clicked() { del = Some(n); ui.close_menu(); }
                                        }); }
                                    });
                                    if can_drag {
                                        // The whole row takes drops: its top and bottom quarters place before or
                                        // after it, the middle puts the dragged one inside.
                                        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), row.response.rect.y_range());
                                        let zone = ui.interact(rect, ui.id().with(("bookmark-drop", n)), egui::Sense::hover());
                                        let place = |y: f32| if y < rect.top() + rect.height() * 0.25 { structure::Place::Before } else if y > rect.bottom() - rect.height() * 0.25 { structure::Place::After } else { structure::Place::Inside };
                                        if let (Some(from), Some(pos)) = (zone.dnd_hover_payload::<usize>(), ui.ctx().pointer_hover_pos()) {
                                            if *from != n {
                                                let stroke = egui::Stroke::new(2., theme::ACCENT);
                                                let left = rect.left() + o.depth as f32 * 14.;
                                                match place(pos.y) {
                                                    structure::Place::Before => { ui.painter().hline(left..=rect.right(), rect.top(), stroke); }
                                                    structure::Place::After => { ui.painter().hline(left..=rect.right(), rect.bottom(), stroke); }
                                                    structure::Place::Inside => { ui.painter().rect_stroke(rect.shrink2(vec2(2., 0.)), 4., stroke, egui::StrokeKind::Inside); }
                                                }
                                            }
                                        }
                                        if let (Some(from), Some(pos)) = (zone.dnd_release_payload::<usize>(), ui.ctx().pointer_interact_pos()) {
                                            if *from != n { shift = Some((*from, n, place(pos.y))); }
                                        }
                                    }
                                });
                                if d.outline.is_empty() { ui.label(RichText::new("No bookmarks yet.").color(theme::muted(ui))); }
                                if let Some(p) = go { d.go(p); }
                                if let Some(n) = del { if let Err(e) = d.op(None, |x| x.restructure(|y| structure::delete_bookmark(y, n))) { acts.push(Act::Fail(cli::explain(&e))); } }
                                if let Some((n, to, place)) = shift { if let Err(e) = d.op(None, |x| x.restructure(|y| structure::move_bookmark(y, n, to, place))) { acts.push(Act::Fail(cli::explain(&e))); } }
                                if let Some(n) = aim { if let Err(e) = d.op(None, |x| x.restructure(|y| structure::set_bookmark_page(y, n, here))) { acts.push(Act::Fail(cli::explain(&e))); } }
                            }
                        }
                    });
                }
                egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::canvas(dark))).show(ctx, |ui| {
                    if d.grid { d.thumbnails(ui, true, &mut acts); d.grid_keys(ui); } else { d.canvas(ui, &mut self.mode, &mut self.pens, &mut acts); }
                });
            }
            if mark.is_some() { self.modal = mark; }
            if name != self.cfg.author {
                *AUTHOR.lock().unwrap() = name.trim().into();
                self.cfg.author = name;
                self.cfg.save();
            }
            self.act(acts);
            for s in self.doc().map(|d| std::mem::take(&mut d.said)).unwrap_or_default() { self.say(s); }
            if self.doc().is_some_and(|d| std::mem::take(&mut d.ask_date)) { let t = crate::cert::local(); self.modal = Some(Modal::Calendar(t.0, t.1)); }
        }
        self.modals();
        self.show_toasts();
    }
}

/// Opens the file so that, on Windows, other programs can read it but not delete or change it.
fn hold(p: &Path) -> Option<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(1); // FILE_SHARE_READ
    }
    o.open(p).ok()
}

/// "1-10" gives "11-", "3" gives "4-": the pages after a range. None for all pages or a list.
fn next_range(r: &str, count: Option<usize>) -> Option<String> {
    let r = r.trim();
    let last = r.rsplit('-').next()?.trim();
    if r.is_empty() || r.contains(',') || r.ends_with('-') { return None; }
    let n: usize = last.parse().ok()?;
    // Already at the end: keep the same pages
    if count.is_some_and(|c| n >= c) { return None; }
    Some(format!("{}-", n + 1))
}

/// FicShelf, when it is installed: the path the combined AppImage gives in
/// FICSHELF, beside Pagewright (the combined Windows install), then where
/// FicShelf's own installers put it. Looked up once.
fn ficshelf_exe() -> Option<&'static std::path::Path> {
    static EXE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    EXE.get_or_init(|| {
        use std::path::PathBuf;
        if let Some(p) = std::env::var_os("FICSHELF").map(PathBuf::from).filter(|p| p.is_file()) { return Some(p); }
        let name = if cfg!(windows) { "FicShelf.exe" } else { "ficshelf" };
        let mut places: Vec<PathBuf> = Vec::new();
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) { places.push(dir.join(name)); }
        if cfg!(windows) {
            if let Some(l) = std::env::var_os("LOCALAPPDATA") { places.push(PathBuf::from(l).join("FicShelf").join(name)); }
            if let Some(p) = std::env::var_os("ProgramFiles") { places.push(PathBuf::from(p).join("FicShelf").join(name)); }
        } else if let Some(path) = std::env::var_os("PATH") {
            places.extend(std::env::split_paths(&path).map(|d| d.join(name)));
        }
        places.into_iter().find(|p| p.is_file())
    }).as_deref()
}

/// In a bookmark list given by depths (top to bottom, nested ones included): the one just
/// above `n` at its own level, inside the same bookmark.
pub(crate) fn bookmark_prev(depths: &[usize], n: usize) -> Option<usize> {
    let d = *depths.get(n)?;
    (0..n).rev().take_while(|k| depths[*k] >= d).find(|k| depths[*k] == d)
}
/// The one just below `n` at its own level, inside the same bookmark.
pub(crate) fn bookmark_next(depths: &[usize], n: usize) -> Option<usize> {
    let d = *depths.get(n)?;
    (n + 1..depths.len()).take_while(|k| depths[*k] >= d).find(|k| depths[*k] == d)
}
/// The bookmark `n` is inside, if any.
pub(crate) fn bookmark_parent(depths: &[usize], n: usize) -> Option<usize> {
    let d = *depths.get(n)?;
    (0..n).rev().find(|k| depths[*k] + 1 == d).filter(|_| d > 0)
}
