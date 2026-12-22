//! Start screen and the page for running a batch tool.
use super::{doc::Mode, theme, App, Pick};
use crate::cli::{Job, Msg};
use crate::profiles;
use crate::tools::{self, Opt, Takes, Tool, GROUPS, TOOLS};
use egui::{vec2, Color32, RichText, Sense, Ui};
use egui_phosphor::regular as ic;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};

pub struct Run {
    rx: mpsc::Receiver<Msg>,
    child: Arc<Mutex<std::process::Child>>,
    pub busy: bool,
    frac: f64,
    what: String,
    outputs: Vec<PathBuf>,
    notes: Vec<String>,
    hits: Vec<(PathBuf, usize, String)>,
    error: Option<String>,
}
impl Run {
    pub fn stop(&self) {
        let _ = self.child.lock().unwrap().kill();
    }
}
/// The Page Range Options box.
struct RangeBox {
    /// 0 all, 1 from/to, 2 typed list, 3 the selected page or pages
    kind: u8,
    here: Option<String>,
    from: String,
    to: String,
    list: String,
    subset: &'static str,
    /// Pages in the first file, when it can be read
    count: Option<usize>,
}
impl RangeBox {
    fn new(v: &str, count: Option<usize>, here: Option<String>) -> Self {
        let (r, subset) = tools::split_subset(v);
        let mut b = RangeBox { kind: 0, here, from: "1".into(), to: String::new(), list: String::new(), subset, count };
        let num = |s: &str| s.is_empty() || s.parse::<usize>().is_ok();
        match r.split_once('-') {
            _ if r.is_empty() => {}
            Some((f, t)) if num(f.trim()) && num(t.trim()) => {
                (b.kind, b.to) = (1, t.trim().into());
                if !f.trim().is_empty() { b.from = f.trim().into(); }
            }
            _ => (b.kind, b.list) = (2, r.into()),
        }
        if !r.is_empty() && b.here.as_deref() == Some(r.trim()) { b.kind = 3; }
        b
    }
    fn value(&self) -> String {
        let sub = if self.subset.is_empty() { String::new() } else { format!(" {}", self.subset) };
        let r = match self.kind {
            1 => format!("{}-{}", if self.from.trim().is_empty() { "1" } else { self.from.trim() }, self.to.trim()),
            2 => self.list.trim().to_string(),
            3 => self.here.clone().unwrap_or_default(),
            _ => String::new(),
        };
        format!("{r}{sub}").trim().to_string()
    }
    fn problem(&self) -> Option<String> {
        if self.kind == 2 && self.list.trim().is_empty() { return Some("Type which pages you want.".into()); }
        if self.kind == 1 {
            let (f, t) = (self.from.trim(), self.to.trim());
            if [f, t].iter().any(|x| !x.is_empty() && x.parse::<usize>().is_err()) { return Some("Use whole numbers.".into()); }
            if let (Ok(f), Ok(t)) = (f.parse::<usize>(), t.parse::<usize>()) { if f > t { return Some("“From” should not be after “to”.".into()); } }
        }
        tools::parse_subset(&self.value(), self.count.unwrap_or(99_999)).err().map(|e| e.to_string())
    }
}
fn range_words(v: &str) -> String {
    let b = RangeBox::new(v, None, None);
    let r = match b.kind {
        1 if b.to.is_empty() => format!("Page {} to the end", b.from),
        1 => format!("Pages {} to {}", b.from, b.to),
        2 => format!("{} {}", if b.list.trim().parse::<usize>().is_ok() { "Page" } else { "Pages" }, short(&b.list, 24)),
        _ => "All Pages".into(),
    };
    match b.subset { "" => r, "even" => format!("{r}, even only"), _ => format!("{r}, odd only") }
}

pub struct ToolPage {
    pub tool: &'static Tool,
    pub files: Vec<PathBuf>,
    pub opts: BTreeMap<String, String>,
    pub out: Option<PathBuf>,
    need_password: bool,
    missing: Option<&'static str>,
    profiles: Vec<profiles::Profile>,
    profile: Option<String>,
    /// Name being typed for a new profile
    naming: Option<String>,
    range: Option<RangeBox>,
    /// Pages of the open document, when used beside one
    pub count: Option<usize>,
    /// The page being looked at, or the pages picked in the thumbnails, as a range
    pub here: Option<String>,
    /// Steps of a batch action, with their settings
    pub steps: Vec<ToolPage>,
    pub run: Option<Run>,
}
impl ToolPage {
    pub fn new(tool: &'static Tool) -> Self {
        ToolPage { tool, files: vec![], opts: tools::defaults(tool), out: None, need_password: tool.id == "unlock", missing: tools::missing(tool.id), profiles: profiles::load(tool.id), profile: None, naming: None, range: None, count: None, here: None, steps: vec![], run: None }
    }
    pub fn accepts(&self, p: &std::path::Path) -> bool {
        let e = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        self.tool.takes == Takes::Any || self.exts().contains(&e.as_str())
    }
    pub fn exts(&self) -> &'static [&'static str] {
        match self.tool.takes {
            Takes::Images => tools::IMG_EXT,
            Takes::Office => tools::OFFICE_EXT,
            Takes::Any => &[],
            _ => &["pdf"],
        }
    }
    pub fn add(&mut self, files: Vec<PathBuf>) {
        let ok: Vec<PathBuf> = files.into_iter().filter(|f| self.accepts(f)).collect();
        self.files.extend(ok);
        if self.run.as_ref().is_some_and(|r| !r.busy) {
            self.run = None;
        }
    }
    /// Pick, save, update or delete a named set of this tool's settings.
    pub fn profile_row(&mut self, ui: &mut Ui) -> Result<(), String> {
        let now = profiles::keep(self.tool, &self.opts);
        if now.is_empty() {
            return Ok(());
        }
        let id = self.tool.id;
        let mut result = Ok(());
        let tight = ui.available_width() < 420.;
        ui.horizontal(|ui| {
            ui.label("Profile");
            if let Some(n) = &mut self.naming {
                let r = ui.add(egui::TextEdit::singleline(n).desired_width(200.).margin(vec2(8., 6.)));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !enter && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let name = n.trim().to_string();
                let taken = self.profiles.iter().any(|p| p.0.eq_ignore_ascii_case(&name));
                if (ui.add_enabled(!name.is_empty() && !taken, theme::primary("Save")).clicked() || enter) && !name.is_empty() && !taken {
                    match profiles::change(id, |l| l.push((name.clone(), now.clone()))) {
                        Ok(l) => (self.profiles, self.profile, self.naming) = (l, Some(name.clone()), None),
                        Err(e) => result = Err(e),
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.naming = None;
                }
                if taken {
                    ui.label("That name is taken.");
                }
                return;
            }
            let mut pick = None;
            egui::ComboBox::from_id_salt("profile").selected_text(self.profile.as_deref().unwrap_or(if self.profiles.is_empty() { "None Saved Yet" } else { "Choose a Profile" })).width(if tight { 130. } else { 200. }).truncate().show_ui(ui, |ui| {
                if ui.selectable_label(self.profile.is_none(), "Start Fresh").clicked() {
                    pick = Some(None);
                }
                for p in &self.profiles {
                    if ui.selectable_label(self.profile.as_ref() == Some(&p.0), &p.0).clicked() {
                        pick = Some(Some(p.clone()));
                    }
                }
            });
            if let Some(p) = pick {
                // Passwords already typed stay; everything else follows the profile.
                for (k, v) in profiles::keep(self.tool, &tools::defaults(self.tool)) {
                    self.opts.insert(k, v);
                }
                self.profile = p.map(|(n, o)| {
                    self.opts.extend(o.into_iter().filter(|(k, _)| k != "pages"));
                    n
                });
            }
            let saved = self.profile.as_ref().and_then(|n| self.profiles.iter().find(|p| p.0 == *n)).cloned();
            if let Some((name, old)) = saved {
                if ui.add_enabled(old != now, egui::Button::new("Update")).on_hover_text("Save the settings below into this profile").clicked() {
                    match profiles::change(id, |l| match l.iter_mut().find(|p| p.0 == name) { Some(p) => p.1 = now.clone(), None => l.push((name.clone(), now.clone())) }) {
                        Ok(l) => self.profiles = l,
                        Err(e) => result = Err(e),
                    }
                }
                if ui.button(ic::TRASH).on_hover_text("Delete this profile").clicked() {
                    match profiles::change(id, |l| l.retain(|p| p.0 != name)) {
                        Ok(l) => (self.profiles, self.profile) = (l, None),
                        Err(e) => result = Err(e),
                    }
                }
            }
            if ui.button(if tight { format!("{}  New", ic::PLUS) } else { format!("{}  New Profile", ic::PLUS) }).on_hover_text("Save the settings below under a name").clicked() {
                self.naming = Some(profiles::next_name(&self.profiles));
            }
        });
        result
    }
    /// Every setting of this tool, then whatever `tail` adds to the table.
    pub fn options(&mut self, ui: &mut Ui, narrow: bool, want: &mut Option<Pick>, tail: impl FnOnce(&mut ToolPage, &mut Ui, &mut Option<Pick>)) {
        let t = self;
        let wide = if narrow { 212. } else { 250. };
        let password = t.opts.get("password").filter(|p| !p.is_empty()).cloned();
        let split_by = t.opts.get("mode").cloned();
        egui::Grid::new("opts").num_columns(2).spacing([16., 10.]).show(ui, |ui| {
            for o in t.tool.opts {
                let (k, label) = match o { Opt::Choice(k, l, _) | Opt::Text(k, l, ..) | Opt::Num(k, l, ..) | Opt::Pass(k, l) | Opt::File(k, l, _) | Opt::Font(k, l) | Opt::Color(k, l, _) | Opt::Folder(k, l) => (*k, *l), Opt::Steps(k) => (*k, "Steps") };
                // A picture or a color, not both
                if t.tool.id == "logo" && (if t.opts.get("what").is_some_and(|w| w == "color") { matches!(k, "file" | "place" | "wide" | "edge") } else { k == "color" }) { continue; }
                // Bates settings matter only once the code is used.
                if t.tool.id == "header" && matches!(k, "start" | "digits") && !t.opts.values().any(|v| v.contains("{bates}") || v.to_lowercase().contains("<<bates")) { continue; }
                if k == "owner" && t.opts.get("limit").is_some_and(|l| l == "none") { continue; }
                if t.tool.id == "split" && k != "mode" && split_by.as_deref() != Some(if k == "mb" { "size" } else { k }) { continue; }
                if narrow && k == "title" { continue; }
                // Shown on the font's own row
                if matches!(k, "look" | "size" | "color") && t.tool.opts.iter().any(|o| matches!(o, Opt::Font(..))) { continue; }
                ui.label(label);
                if let Opt::Font(..) = o {
                    let row = |ui: &mut Ui, f: &mut dyn FnMut(&mut Ui)| if narrow { ui.vertical(|ui| { ui.set_max_width(236.); ui.horizontal_wrapped(|ui| f(ui)); }); } else { ui.horizontal(|ui| f(ui)); };
                    row(ui, &mut |ui| {
                        let cur = t.opts.get(k).cloned().unwrap_or_default();
                        if let Some(f) = theme::font_picker(ui, "toolfont", &cur, if narrow { 126. } else { 190. }) { t.opts.insert(k.into(), f); }
                        for o in t.tool.opts {
                            match o {
                                Opt::Choice("look", _, c) => {
                                    let v = t.opts.entry("look".into()).or_default();
                                    let cur = c.iter().find(|x| x.0 == v).map(|x| x.1).unwrap_or("");
                                    egui::ComboBox::from_id_salt("look").selected_text(cur).width(if narrow { 84. } else { 100. }).show_ui(ui, |ui| for x in *c { ui.selectable_value(v, x.0.to_string(), x.1); });
                                }
                                Opt::Num("size", _, _, lo, hi) => {
                                    ui.label("Size");
                                    let v = t.opts.entry("size".into()).or_default();
                                    let mut x: f64 = v.parse().unwrap_or(*lo);
                                    if ui.add_sized([64., 28.], egui::DragValue::new(&mut x).range(*lo..=*hi).speed(0.25).max_decimals(1).suffix(" pt")).on_hover_text("Click to type, or drag sideways").changed() { *v = x.to_string(); }
                                }
                                Opt::Color("color", _, _) => {
                                    ui.label("Color");
                                    let v = t.opts.entry("color".into()).or_default();
                                    let mut c = tools::parse_color(v);
                                    if ui.color_edit_button_srgb(&mut c).changed() { *v = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]); }
                                }
                                _ => {}
                            }
                        }
                    });
                    ui.end_row();
                    continue;
                }
                let v = t.opts.entry(k.into()).or_default();
                match o {
                    Opt::Choice(_, _, c) => {
                        let cur = c.iter().find(|x| x.0 == v).map(|x| x.1).unwrap_or("");
                        egui::ComboBox::from_id_salt(k).selected_text(cur).width(wide).show_ui(ui, |ui| for x in *c { ui.selectable_value(v, x.0.to_string(), x.1); });
                    }
                    _ if *o == tools::PAGES => {
                        if ui.add(egui::Button::new(range_words(v)).min_size(vec2(wide, 0.))).on_hover_text("Choose which pages").clicked() {
                            let pw = password.as_deref();
                            t.range = Some(RangeBox::new(v, t.count.or_else(|| t.files.first().and_then(|f| crate::engine::Pdf::open(f, pw).ok()).map(|p| p.page_count())), t.here.clone()));
                        }
                    }
                    Opt::Text(_, _, _, hint) => { ui.add(egui::TextEdit::singleline(v).hint_text(*hint).desired_width(wide).margin(vec2(8., 6.))); }
                    Opt::Pass(..) => { ui.add(egui::TextEdit::singleline(v).password(true).desired_width(wide).margin(vec2(8., 6.))); }
                    Opt::Font(..) => {}
                    Opt::File(..) => {
                        let s = if v.is_empty() { "Choose File".to_string() } else { short(&std::path::Path::new(v.as_str()).file_name().unwrap_or_default().to_string_lossy(), 36) };
                        if ui.button(format!("{}  {s}", ic::FOLDER_OPEN)).clicked() { *want = Some(Pick::ToolOpt(k)); }
                    }
                    Opt::Folder(..) => {
                        let s = if v.is_empty() { "Choose Folder".to_string() } else { short(v, 34) };
                        if ui.button(format!("{}  {s}", ic::FOLDER_OPEN)).clicked() { *want = Some(Pick::ToolFolder(k)); }
                    }
                    Opt::Steps(_) => { ui.vertical(|ui| t.steps_ui(ui, k, want)); }
                    Opt::Num(_, _, _, lo, hi) => {
                        let mut x: f64 = v.parse().unwrap_or(*lo);
                        if ui.add_sized([72., 28.], egui::DragValue::new(&mut x).range(*lo..=*hi).speed(0.5).max_decimals(0)).on_hover_text("Click to type, or drag sideways").changed() { *v = x.to_string(); }
                    }
                    Opt::Color(..) => {
                        let mut c = tools::parse_color(v);
                        if ui.color_edit_button_srgb(&mut c).changed() { *v = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]); }
                    }
                }
                ui.end_row();
            }
                tail(t, ui, want);
            });
    }
    /// The list of steps in a batch action.
    fn steps_ui(&mut self, ui: &mut Ui, key: &str, want: &mut Option<Pick>) {
        let pack = |v: &[ToolPage]| serde_json::to_string(&v.iter().map(|s| (s.tool.id, &s.opts)).collect::<Vec<_>>()).unwrap_or_default();
        let now = self.opts.get(key).cloned().unwrap_or_default();
        if now != pack(&self.steps) {
            // A profile was chosen.
            let v: Vec<(String, BTreeMap<String, String>)> = serde_json::from_str(&now).unwrap_or_default();
            self.steps = v.into_iter().filter_map(|(id, o)| { let mut p = ToolPage::new(tools::find(&id)?); p.opts.extend(o); Some(p) }).collect();
        }
        ui.set_min_width(430.);
        let (mut up, mut rm) = (None, None);
        let n = self.steps.len();
        for (k, s) in self.steps.iter_mut().enumerate() {
            egui::Frame::new().stroke(ui.visuals().widgets.noninteractive.bg_stroke).corner_radius(8.).inner_margin(10).show(ui, |ui| {
                ui.set_width(410.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}. {}", k + 1, s.tool.name)).font(theme::semibold(14.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(ic::X).on_hover_text("Remove step").clicked() { rm = Some(k); }
                        if ui.add_enabled(k + 1 < n, egui::Button::new(ic::CARET_DOWN)).clicked() { up = Some(k + 1); }
                        if ui.add_enabled(k > 0, egui::Button::new(ic::CARET_UP)).clicked() { up = Some(k); }
                    });
                });
                if let Some(m) = s.missing { ui.add(egui::Label::new(RichText::new(m).color(theme::GROUP[0])).wrap()); }
                let mut w = None;
                ui.push_id(k, |ui| s.options(ui, true, &mut w, |_, _, _| {}));
                if let Some(Pick::ToolOpt(o)) = w { *want = Some(Pick::StepOpt(k, o)); }
            });
            let ctx = ui.ctx().clone();
            s.range_box(&ctx);
        }
        if let Some(k) = up { self.steps.swap(k, k - 1); }
        if let Some(k) = rm { self.steps.remove(k); }
        egui::ComboBox::from_id_salt("addstep").selected_text(format!("{}  Add a Step", ic::PLUS)).width(200.).height(420.).show_ui(ui, |ui| for t in TOOLS.iter().filter(|t| tools::chains(t)) {
            if ui.selectable_label(false, t.name).clicked() { self.steps.push(ToolPage::new(t)); }
        });
        if n == 0 { ui.label(RichText::new("Each file goes through every step, top to bottom. Save the list as a profile to use it again.").color(theme::muted(ui))); }
        self.opts.insert(key.into(), pack(&self.steps));
    }
    pub fn range_box(&mut self, ctx: &egui::Context) {
        let Some(b) = &mut self.range else { return };
        let (mut ok, mut close) = (false, false);
        let r = egui::Modal::new("range".into()).frame(egui::Frame::popup(&ctx.style()).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(360.);
            ui.heading("Page Range Options");
            ui.add_space(4.);
            ui.radio_value(&mut b.kind, 0, "All Pages");
            ui.horizontal(|ui| {
                ui.radio_value(&mut b.kind, 1, "Pages From:");
                let f = ui.add(egui::TextEdit::singleline(&mut b.from).desired_width(50.).margin(vec2(8., 6.)));
                ui.label("to:");
                let last = b.count.map(|c| c.to_string()).unwrap_or("last".into());
                let t = ui.add(egui::TextEdit::singleline(&mut b.to).hint_text(last).desired_width(50.).margin(vec2(8., 6.)));
                if f.gained_focus() || t.gained_focus() { b.kind = 1; }
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut b.kind, 2, "These Pages:");
                if ui.add(egui::TextEdit::singleline(&mut b.list).hint_text("1-3, 7, 10-").desired_width(190.).margin(vec2(8., 6.))).gained_focus() { b.kind = 2; }
            });
            if let Some(h) = b.here.clone() {
                let one = h.parse::<usize>().is_ok();
                ui.radio_value(&mut b.kind, 3, format!("{} Only ({h})", if one { "Selected Page" } else { "Selected Pages" }));
            }
            ui.add_space(4.);
            ui.horizontal(|ui| {
                ui.label("Subset:");
                let names = [("", "All Pages in Range"), ("even", "Even Pages Only"), ("odd", "Odd Pages Only")];
                egui::ComboBox::from_id_salt("subset").selected_text(names.iter().find(|n| n.0 == b.subset).unwrap().1).width(200.).show_ui(ui, |ui| for n in names { ui.selectable_value(&mut b.subset, n.0, n.1); });
            });
            if b.kind == 1 { ui.label(RichText::new("Leave “to” empty to go to the last page.").size(12.).color(theme::muted(ui))); }
            let bad = b.problem();
            if let Some(p) = &bad { ui.label(RichText::new(p).color(theme::GROUP[0])); }
            ui.add_space(4.);
            ui.horizontal(|ui| {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ok = (ui.add_enabled(bad.is_none(), theme::primary("OK").min_size(vec2(80., 0.))).clicked() || enter) && bad.is_none();
                close = ui.button("Cancel").clicked();
            });
        });
        if ok { self.opts.insert("pages".into(), b.value()); }
        if ok || close || r.should_close() { self.range = None; }
    }
    fn start(&mut self, ctx: &egui::Context) -> std::io::Result<()> {
        let mut c = Command::new(this_app()?);
        c.arg("--job").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let mut child = c.spawn()?;
        // Passwords travel over the pipe, never on the command line.
        let job = Job { tool: self.tool.id.into(), files: self.files.clone(), out: self.out.clone(), opts: self.opts.clone() };
        child.stdin.take().unwrap().write_all(&serde_json::to_vec(&job)?)?;
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut ended = false;
            for m in out.lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Msg>(&l).ok()) {
                ended |= matches!(m, Msg::Done | Msg::Error(_));
                let _ = tx.send(m);
                ctx.request_repaint();
            }
            if !ended {
                let _ = tx.send(Msg::Error("Stopped before it finished.".into()));
                ctx.request_repaint();
            }
        });
        self.run = Some(Run { rx, child: Arc::new(Mutex::new(child)), busy: true, frac: 0., what: String::new(), outputs: vec![], notes: vec![], hits: vec![], error: None });
        Ok(())
    }
}

/// Where this program is. After an update while it runs, Linux calls the old file "… (deleted)"; the new one sits in its place.
pub fn this_app() -> std::io::Result<PathBuf> {
    let p = std::env::current_exe()?;
    Ok(match p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) if !p.exists() => s.into(),
        _ => p,
    })
}
/// How far a background job is, and a way to stop it
#[derive(Clone, Default)]
pub struct Tick {
    pub at: Arc<Mutex<(f64, String)>>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    halt: Arc<std::sync::atomic::AtomicBool>,
}
impl Tick {
    pub fn set(&self, frac: f64, what: impl Into<String>) {
        *self.at.lock().unwrap() = (frac, what.into());
    }
    pub fn halted(&self) -> bool {
        self.halt.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn stop(&self) {
        self.halt.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }
}
/// Run a tool in a child process and wait. Returns its files and remarks.
pub fn run_job(job: Job, tick: &Tick) -> anyhow::Result<(Vec<PathBuf>, Vec<String>)> {
    let mut c = Command::new(this_app()?);
    c.arg("--job").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut child = c.spawn()?;
    child.stdin.take().unwrap().write_all(&serde_json::to_vec(&job)?)?;
    let out = child.stdout.take().unwrap();
    *tick.child.lock().unwrap() = Some(child);
    let end = || if let Some(mut c) = tick.child.lock().unwrap().take() { let _ = c.wait(); };
    let (mut files, mut notes) = (vec![], vec![]);
    for m in std::io::BufReader::new(out).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Msg>(&l).ok()) {
        match m {
            Msg::Output(p) => files.push(p),
            Msg::Note(n) => notes.push(n),
            Msg::Progress(f, w) => tick.set(f, w),
            Msg::Error(e) => { end(); anyhow::bail!(e) }
            Msg::Done => { end(); return Ok((files, notes)); }
            _ => {}
        }
    }
    end();
    anyhow::bail!("It stopped before it finished.")
}

pub fn icon(id: &str) -> &'static str {
    match id {
        "merge" => ic::ARROWS_MERGE,
        "split" => ic::SCISSORS,
        "extract" => ic::EXPORT,
        "remove" => ic::FILE_MINUS,
        "rotate" => ic::ARROW_CLOCKWISE,
        "compress" => ic::ARROWS_IN,
        "repair" => ic::WRENCH,
        "ocr" => ic::SCAN,
        "img2pdf" => ic::FILE_IMAGE,
        "office2pdf" => ic::FILES,
        "pdf2img" => ic::FILE_JPG,
        "pdf2word" => ic::FILE_DOC,
        "pdf2excel" => ic::FILE_XLS,
        "pdf2ppt" => ic::FILE_PPT,
        "pdf2text" => ic::FILE_TEXT,
        "protect" => ic::LOCK,
        "unlock" => ic::LOCK_OPEN,
        "watermark" => ic::DROP_HALF,
        "number" => ic::HASH,
        "crop" => ic::CROP,
        "flatten" => ic::STACK,
        "compare" => ic::GIT_DIFF,
        "nup" => ic::GRID_FOUR,
        "resize" => ic::FRAME_CORNERS,
        "header" => ic::NOTE,
        "certsign" => ic::SEAL_CHECK,
        "makeid" => ic::IDENTIFICATION_CARD,
        "pdf2html" => ic::FILE_HTML,
        "pdf2csv" => ic::FILE_CSV,
        "scan" => ic::SCAN,
        "formdata" => ic::TABLE,
        "formfill" => ic::TEXTBOX,
        "poster" => ic::SQUARES_FOUR,
        "portfolio" => ic::BRIEFCASE,
        "findin" => ic::MAGNIFYING_GLASS,
        "action" => ic::LIGHTNING,
        "cleanscan" => ic::SPARKLE,
        "pdfx" => ic::PRINTER,
        "inks" => ic::DROP,
        "logo" => ic::IMAGE,
        "comments" => ic::CHATS,
        "pdfa" => ic::ARCHIVE,
        "checksign" => ic::SEAL_QUESTION,
        "reverse" => ic::ARROWS_DOWN_UP,
        "weave" => ic::SHUFFLE,
        "halves" => ic::SPLIT_HORIZONTAL,
        "tilt" => ic::ANGLE,
        "onepage" => ic::SCROLL,
        "blanks" => ic::FILE_X,
        "contents" => ic::LIST_NUMBERS,
        "gray" => ic::CIRCLE_HALF,
        "invert" => ic::MOON,
        "textcolor" => ic::PALETTE,
        "raster" => ic::IMAGE_SQUARE,
        "outlines" => ic::BEZIER_CURVE,
        "webview" => ic::GLOBE,
        "sizes" => ic::RULER,
        "pics" => ic::IMAGES,
        "pdf2md" => ic::MARKDOWN_LOGO,
        "pdf2json" => ic::BRACKETS_CURLY,
        "zip" => ic::FILE_ZIP,
        "sanitize" => ic::SHIELD_CHECK,
        "unheader" => ic::ERASER,
        "uncomment" => ic::CHAT_SLASH,
        _ => ic::BROOM,
    }
}

/// Every word typed has to be in the tool's name or description.
pub fn matches(t: &Tool, low: &str) -> bool {
    let s = format!("{} {} {}", t.name, t.about, GROUPS.get(t.group).unwrap_or(&"")).to_lowercase();
    low.split_whitespace().all(|w| s.contains(w))
}
fn card(ui: &mut Ui, glyph: &str, color: Color32, name: &str, about: &str, w: f32) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 58.), Sense::click());
    let v = ui.visuals();
    let color = if v.dark_mode { color.lerp_to_gamma(Color32::WHITE, 0.35) } else { color };
    let hot = resp.hovered() || resp.has_focus();
    ui.painter().rect(r, 8., if hot { v.widgets.hovered.bg_fill } else { v.window_fill }, if hot { egui::Stroke::new(1.0_f32, color) } else { v.widgets.noninteractive.bg_stroke }, egui::StrokeKind::Inside);
    ui.painter().text(r.left_center() + vec2(26., 0.), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(25.), color);
    ui.painter().text(r.left_center() + vec2(50., -9.), egui::Align2::LEFT_CENTER, name, theme::semibold(14.), v.text_color());
    let p = ui.painter().with_clip_rect(r.shrink(6.));
    p.text(r.left_center() + vec2(50., 10.), egui::Align2::LEFT_CENTER, about, egui::FontId::proportional(12.), theme::muted(ui));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
fn grid(ui: &mut Ui, cells: Vec<(&str, Color32, &str, &str)>) -> Option<usize> {
    let w = ui.available_width();
    let cols = ((w + 10.) / 214.).floor().max(1.) as usize;
    let cw = (w - 10. * (cols as f32 - 1.)) / cols as f32;
    let mut hit = None;
    ui.spacing_mut().item_spacing = vec2(10., 10.);
    for (r, row) in cells.chunks(cols).enumerate() {
        ui.horizontal(|ui| {
            for (c, x) in row.iter().enumerate() {
                if card(ui, x.0, x.1, x.2, x.3, cw) {
                    hit = Some(r * cols + c);
                }
            }
        });
    }
    hit
}

impl App {
    pub fn home(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let side = ((ui.available_width() - 1080.) / 2.).max(28.);
            let area = ui.available_rect_before_wrap();
            let area = egui::Rect::from_min_max(egui::pos2(area.min.x + side, area.min.y), egui::pos2(area.max.x - side, area.max.y));
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 28, bottom: 28 }).show(ui, |ui| {
                ui.set_max_width(1080.);
                ui.horizontal(|ui| {
                    if ui.add(theme::primary(format!("{}  Open a PDF", ic::FOLDER_OPEN)).min_size(vec2(170., 44.))).clicked() {
                        self.pick(Pick::Open);
                    }
                    if crate::host().is_some() && ui.add(egui::Button::new(format!("{}  Library", ic::BOOKS)).min_size(vec2(130., 44.))).on_hover_text("Your books: EPUBs, comics and PDFs to read").clicked() && !crate::open_library(None, &[]) {
                        self.fail("Could not open the library.");
                    }
                    ui.add_space(6.);
                    ui.label(RichText::new("or drop files anywhere. Everything stays on this computer.").color(theme::muted(ui)));
                });
                let made: Vec<(String, PathBuf)> = self.cfg.history.iter().filter(|h| h.1.exists()).take(5).cloned().collect();
                if !self.cfg.recent.is_empty() {
                    ui.add_space(6.);
                    let (mut open, mut clear) = (None, false);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Recent").color(theme::muted(ui)));
                        for p in self.cfg.recent.iter().take(6) {
                            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            if ui.add(egui::Button::new(format!("{} {}", ic::FILE_PDF, short(&n, 30)))).on_hover_text(p.display().to_string()).clicked() {
                                open = Some(p.clone());
                            }
                        }
                        if ui.add(egui::Button::new(RichText::new(format!("{}  Clear", ic::X)).color(theme::muted(ui))).frame(false)).on_hover_text("Clear the list of recent files. The files themselves stay where they are.").clicked() {
                            clear = true;
                        }
                    });
                    if clear {
                        self.cfg.recent.clear();
                        self.cfg.save();
                    }
                    if let Some(p) = open {
                        self.open_path(p, None);
                    }
                }
                if !made.is_empty() {
                    let mut open = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Made with Tools").color(theme::muted(ui)));
                        for (tool, p) in &made {
                            if ui.add(egui::Button::new(format!("{} {}", ic::CHECK, short(&p.file_name().unwrap_or_default().to_string_lossy(), 26)))).on_hover_text(format!("{tool}\n{}", p.display())).clicked() { open = Some(p.clone()); }
                        }
                        if ui.add(egui::Button::new(ic::X).frame(false)).on_hover_text("Clear this list").clicked() { self.cfg.history.clear(); self.cfg.save(); }
                    });
                    if let Some(p) = open { if p.extension().is_some_and(|e| e == "pdf") { self.open_path(p, None); } else { let _ = open::that_detached(p); } }
                }
                ui.add_space(10.);
                ui.add(egui::TextEdit::singleline(&mut self.find_tool).hint_text(format!("{}  Find a tool", ic::MAGNIFYING_GLASS)).desired_width(320.).margin(vec2(10., 8.)));
                let low = self.find_tool.trim().to_lowercase();
                if !low.is_empty() {
                    let list: Vec<&'static Tool> = TOOLS.iter().filter(|t| t.group < GROUPS.len() && matches(t, &low)).collect();
                    ui.add_space(8.);
                    if list.is_empty() { ui.label("No tool by that name."); }
                    if let Some(i) = grid(ui, list.iter().map(|t| (icon(t.id), theme::GROUP[t.group], t.name, t.about)).collect()) { self.tool = Some(ToolPage::new(list[i])); }
                    return;
                }
                ui.add_space(14.);
                ui.label(RichText::new("Open in the Editor").font(theme::semibold(16.)));
                let quick = [
                    (ic::PENCIL_SIMPLE, "Edit Text and Pictures", "Change what’s there", Mode::Edit, false),
                    (ic::SIGNATURE, "Fill and Sign", "Type or draw a signature", Mode::Sign, false),
                    (ic::HIGHLIGHTER, "Mark Up", "Highlight, draw, add notes", Mode::Highlight, false),
                    (ic::DETECTIVE, "Redact", "Remove details for good", Mode::Redact, false),
                    (ic::SQUARES_FOUR, "Organize Pages", "Drag, rotate, delete", Mode::Select, true),
                ];
                if let Some(i) = grid(ui, quick.iter().map(|q| (q.0, theme::ACCENT, q.1, q.2)).collect()) {
                    self.after_open = Some((quick[i].3, quick[i].4));
                    self.pick(Pick::Open);
                }
                for (g, name) in GROUPS.iter().enumerate() {
                    ui.add_space(14.);
                    ui.label(RichText::new(*name).font(theme::semibold(16.)));
                    let list: Vec<&'static Tool> = TOOLS.iter().filter(|t| t.group == g).collect();
                    if let Some(i) = grid(ui, list.iter().map(|t| (icon(t.id), theme::GROUP[g], t.name, t.about)).collect()) {
                        self.tool = Some(ToolPage::new(list[i]));
                    }
                }
            }));
        });
    }

    pub fn tool_page(&mut self, ui: &mut Ui) {
        // A saved, unlocked open document is the likeliest input.
        let suggestion = self.docs.get(self.last_doc).filter(|d| !d.dirty).and_then(|d| d.path.clone());
        let ctx = ui.ctx().clone();
        let Some(t) = &mut self.tool else { return };
        let mut made: Vec<(String, PathBuf)> = vec![];
        if let Some(r) = &mut t.run {
            while let Ok(m) = r.rx.try_recv() {
                match m {
                    Msg::Progress(f, w) => (r.frac, r.what) = (f, w),
                    Msg::Output(p) => r.outputs.push(p),
                    Msg::Note(n) => r.notes.push(n),
                    Msg::Error(e) => {
                        t.need_password |= e.contains(crate::engine::ERR_PASSWORD) || e.contains(crate::engine::ERR_RESTRICTED);
                        (r.error, r.busy) = (Some(e), false);
                    }
                    Msg::Hit(f, p, t) => r.hits.push((f, p, t)),
                    Msg::Done => {
                        r.busy = false;
                        made.extend(r.outputs.iter().map(|p| (t.tool.name.to_string(), p.clone())));
                    }
                }
            }
        }
        if !made.is_empty() {
            self.cfg.history.retain(|h| made.iter().all(|m| m.1 != h.1));
            self.cfg.history.splice(0..0, made);
            self.cfg.history.truncate(20);
            self.cfg.save();
        }
        let busy = t.run.as_ref().is_some_and(|r| r.busy);
        let mut back = false;
        let mut want = None;
        let mut hit = None;
        let mut open = None;
        let mut fail = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(680.);
                ui.add_space(18.);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(format!("{}  All Tools", ic::ARROW_LEFT)).frame(false)).clicked() {
                        back = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon(t.tool.id)).size(30.).color(theme::GROUP[t.tool.group]));
                        ui.label(RichText::new(t.tool.name).font(theme::semibold(24.)));
                    });
                    ui.label(RichText::new(t.tool.about).color(theme::muted(ui)));
                    if let Some(m) = t.missing {
                        ui.add_space(6.);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(ic::WARNING).size(18.).color(theme::GROUP[2]));
                            ui.add(egui::Label::new(m).selectable(true));
                            if ui.button("Check Again").clicked() {
                                t.missing = tools::missing(t.tool.id);
                            }
                        });
                    }
                    ui.add_space(8.);
                    ui.add_enabled_ui(!busy, |ui| {
                        if t.tool.takes != Takes::Nothing { egui::Frame::new().fill(ui.visuals().window_fill).stroke(ui.visuals().widgets.noninteractive.bg_stroke).corner_radius(8.).inner_margin(12).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let (mut up, mut rm) = (None, None);
                            let n = t.files.len();
                            for (i, f) in t.files.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if n > 1 && t.tool.takes != Takes::EachPdf {
                                        if ui.add_enabled(i > 0, egui::Button::new(ic::CARET_UP)).on_hover_text("Move up").clicked() { up = Some(i); }
                                        if ui.add_enabled(i + 1 < n, egui::Button::new(ic::CARET_DOWN)).on_hover_text("Move down").clicked() { up = Some(i + 1); }
                                    }
                                    ui.label(short(&f.file_name().unwrap_or_default().to_string_lossy(), 60)).on_hover_text(f.display().to_string());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.button(ic::X).on_hover_text("Remove from list").clicked() { rm = Some(i); }
                                        let s = std::fs::metadata(f).map(|m| tools::human(m.len() as usize)).unwrap_or_default();
                                        ui.label(RichText::new(s).color(theme::muted(ui)));
                                    });
                                });
                            }
                            if let Some(i) = up { t.files.swap(i, i - 1); }
                            if let Some(i) = rm { t.files.remove(i); }
                            ui.horizontal(|ui| {
                                let label = match t.tool.takes { Takes::Images => "Add Pictures", Takes::Office => "Add Documents", Takes::Any => "Add Files", Takes::TwoPdfs => "Add the old version, then the new one", _ => "Add PDFs" };
                                if ui.button(format!("{}  {label}", ic::PLUS)).clicked() { want = Some(Pick::ToolFiles); }
                                if let Some(s) = suggestion.filter(|s| t.files.is_empty() && t.accepts(s)) {
                                    if ui.button(format!("Use {}", short(&s.file_name().unwrap_or_default().to_string_lossy(), 34))).clicked() { t.files.push(s); }
                                } else if n == 0 {
                                    ui.label(RichText::new("or drop them here").color(theme::muted(ui)));
                                }
                            });
                        }); }
                        ui.add_space(6.);
                        if let Err(e) = t.profile_row(ui) { fail = Some(e); }
                        if t.tool.id == "header" { ui.label(RichText::new("Type text in any position. Codes: {n} page number, {t} last page number, {date}, {file} file name, {bates} running number across files. Acrobat codes like <<1>> and <<mm/dd/yyyy>> work too.").color(theme::muted(ui))); }
                        t.options(ui, false, &mut want, |t, ui, want| {
                            if t.need_password {
                                ui.label("Current Password");
                                ui.add(egui::TextEdit::singleline(t.opts.entry("password".into()).or_default()).password(true).desired_width(250.).margin(vec2(8., 6.)));
                                ui.end_row();
                            }
                            if matches!(t.tool.id, "checksign" | "findin") { return; }
                            ui.label("Save In");
                            ui.horizontal(|ui| {
                                let s = t.out.as_ref().map(|p| short(&p.display().to_string(), 40)).unwrap_or(if t.tool.takes == Takes::Nothing { "Documents" } else { "Same Folder as the Original" }.into());
                                if ui.button(format!("{}  {s}", ic::FOLDER)).clicked() { *want = Some(Pick::ToolDir); }
                                if t.out.is_some() && ui.button(ic::X).clicked() { t.out = None; }
                            });
                            ui.end_row();
                        });
                    });
                    ui.add_space(10.);
                    ui.horizontal(|ui| {
                        let ready = (!t.files.is_empty() || t.tool.takes == Takes::Nothing) && (t.missing.is_none() || t.tool.id == "office2pdf");
                        if busy {
                            let r = t.run.as_ref().unwrap();
                            ui.add(egui::ProgressBar::new(r.frac as f32).desired_width(380.).text(short(&r.what, 46)).fill(theme::ACCENT));
                            if ui.button("Stop").clicked() { r.stop(); }
                        } else if ui.add_enabled(ready, theme::primary(t.tool.name).min_size(vec2(170., 40.))).clicked() {
                            if let Err(e) = t.start(ui.ctx()) { fail = Some(format!("Could not start: {e}")); }
                        }
                    });
                    if let Some(r) = t.run.as_ref() {
                        ui.add_space(4.);
                        for (f, p, text) in r.hits.iter().take(400) {
                            let b = format!("{}, page {}\n{}", short(&f.file_name().unwrap_or_default().to_string_lossy(), 70), p + 1, short(text, 160));
                            if ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| ui.add(egui::Button::new(b).wrap())).inner.on_hover_text(f.display().to_string()).clicked() { hit = Some((f.clone(), *p, t.opts.get("text").cloned().unwrap_or_default())); }
                        }
                        if r.hits.len() > 400 { ui.label(format!("And {} more. Try more specific words.", r.hits.len() - 400)); }
                    }
                    if let Some(r) = t.run.as_ref().filter(|r| !r.busy) {
                        ui.add_space(10.);
                        if let Some(e) = &r.error {
                            ui.label(RichText::new(format!("{}  {e}", ic::WARNING)).color(theme::GROUP[0]));
                        }
                        for p in &r.outputs {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(ic::CHECK).size(18.).color(theme::GROUP[1]));
                                ui.label(RichText::new(short(&p.file_name().unwrap_or_default().to_string_lossy(), 48)).font(theme::semibold(14.))).on_hover_text(p.display().to_string());
                                if ui.button("Open").clicked() { open = Some((p.clone(), false)); }
                                if ui.button("Show in Folder").clicked() { open = Some((p.clone(), true)); }
                            });
                        }
                        for n in &r.notes { ui.label(RichText::new(n).color(theme::muted(ui))); }
                    }
                });
            });
        });
        t.range_box(&ctx);
        if back { self.tool = None; }
        if let Some(w) = want { self.pick(w); }
        if let Some(f) = fail { self.fail(f); }
        if let Some((f, p, text)) = hit {
            self.open_path(f.clone(), None);
            let f = std::path::absolute(&f).unwrap_or(f);
            if let Some(d) = self.doc().filter(|d| d.path.as_ref() == Some(&f)) {
                d.search.text = text;
                d.search.open = true;
                d.search.start = p;
                d.go(p);
            }
        }
        if let Some((p, folder)) = open {
            if folder { let _ = open::that_detached(p.parent().unwrap_or(&p)); }
            else if p.extension().is_some_and(|e| e == "pdf") { self.open_path(p, None); }
            else if let Err(e) = open::that_detached(&p) { self.fail(format!("Could not open it: {e}")); }
        }
    }
}
pub fn short(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n { return s.into(); }
    let k = n / 2 - 1;
    c[..k].iter().collect::<String>() + "…" + &c[c.len() - k..].iter().collect::<String>()
}
