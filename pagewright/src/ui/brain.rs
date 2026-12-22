//! All work on documents happens on a thread of its own, so the window never freezes: when a step
//! takes long, the last picture stays up with a progress bar over it.
use super::{drops::Drops, theme, App};
use crate::busy;
use eframe::{egui_glow, glow};
use egui::{vec2, ClippedPrimitive, Event, RawInput, RichText, TexturesDelta, ViewportCommand, ViewportEvent, ViewportId};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Wrapped values are only handed over, never used from two threads at once.
struct Hand<T>(T);
unsafe impl<T> Send for Hand<T> {}
unsafe impl<T> Sync for Hand<T> {}
impl<T> Hand<T> {
    fn take(self) -> T {
        self.0
    }
}
/// The bar appears after this long
const SHOW: Duration = Duration::from_millis(300);
pub struct Picture {
    pub prims: Vec<ClippedPrimitive>,
    pub textures: TexturesDelta,
    pub platform: egui::PlatformOutput,
    pub commands: Vec<ViewportCommand>,
    pub ppp: f32,
    pub dark: bool,
    /// Wants to draw again after this long
    pub again: Duration,
}
pub struct Brain {
    tx: Option<mpsc::Sender<RawInput>>,
    rx: mpsc::Receiver<Picture>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Waiting for an answer since then
    since: Option<Instant>,
    /// What happened in the meantime and still matters
    held: Vec<Event>,
    close: bool,
    shown: f64,
    /// A text box has the keyboard
    typing: bool,
}
pub enum Step {
    Ready(Box<Picture>),
    /// Still at it. A wish to close the window has to wait.
    Busy,
    /// The worker is gone
    Gone,
}
impl Brain {
    pub fn new(ctx: egui::Context, files: Vec<PathBuf>, drops: Drops, dark: bool, calm: bool) -> Brain {
        let (tx, inputs) = mpsc::channel::<RawInput>();
        let (out, rx) = mpsc::channel();
        let drops = Hand(drops);
        busy::say(if files.is_empty() { "Starting" } else { "Opening" });
        let thread = std::thread::Builder::new().name("work".into()).stack_size(32 << 20).spawn(move || {
            ctx.options_mut(|o| o.max_passes = 1.try_into().unwrap());
            let mut app = App::new(&ctx, files, drops.take(), dark);
            if calm { ctx.all_styles_mut(|s| s.animation_time = 0.0); }
            while let Ok(i) = inputs.recv() {
                busy::say("");
                let o = ctx.run(i, |ctx| app.frame(ctx));
                let again = o.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(Duration::MAX);
                let p = Picture {
                    again,
                    prims: ctx.tessellate(o.shapes, o.pixels_per_point),
                    textures: o.textures_delta,
                    platform: o.platform_output,
                    commands: o.viewport_output.into_iter().flat_map(|v| v.1.commands).collect(),
                    ppp: o.pixels_per_point,
                    dark: app.dark,
                };
                if out.send(p).is_err() { break; }
            }
            app.exit();
        }).ok();
        Brain { tx: Some(tx), rx, thread, since: None, held: vec![], close: false, shown: 0., typing: false }
    }
    pub fn step(&mut self, mut i: RawInput) -> Step {
        let root = i.viewports.entry(ViewportId::ROOT).or_default();
        if self.since.is_none() {
            if std::mem::take(&mut self.close) && !root.close_requested() { root.events.push(ViewportEvent::Close); }
            i.events.splice(0..0, self.held.drain(..));
            if self.tx.as_ref().is_none_or(|t| t.send(i).is_err()) { return Step::Gone; }
            self.since = Some(Instant::now());
            self.shown = 0.;
        } else {
            self.close |= root.close_requested();
            // Typing is never lost. Clicks made on a window that visibly isn't listening would land somewhere unexpected.
            let (early, typing) = (self.since.is_some_and(|s| s.elapsed() < SHOW), self.typing);
            self.held.extend(i.events.into_iter().filter(|e| early || (typing && matches!(e, Event::Text(_) | Event::Key { .. } | Event::Paste(_) | Event::Ime(_) | Event::Cut | Event::Copy)) || matches!(e, Event::PointerButton { pressed: false, .. } | Event::Key { pressed: false, .. } | Event::PointerMoved(_) | Event::PointerGone | Event::WindowFocused(_))));
            if let Ok(p) = self.rx.try_recv() { return self.done(p); }
            return match self.rx.recv_timeout(Duration::from_millis(15)) { Ok(p) => self.done(p), Err(mpsc::RecvTimeoutError::Timeout) => Step::Busy, Err(_) => Step::Gone };
        }
        match self.rx.recv_timeout(Duration::from_millis(150)) { Ok(p) => self.done(p), Err(mpsc::RecvTimeoutError::Timeout) => Step::Busy, Err(_) => Step::Gone }
    }
    fn done(&mut self, mut p: Picture) -> Step {
        self.since = None;
        self.typing = p.platform.ime.is_some();
        // Those concern the worker's own drawing passes.
        p.platform.request_discard_reasons.clear();
        p.platform.num_completed_passes = 0;
        Step::Ready(Box::new(p))
    }
    /// Anything still to pass on?
    pub fn more(&self) -> bool {
        self.close || !self.held.is_empty()
    }
    pub fn bar(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_millis(40));
        if self.since.is_none_or(|s| s.elapsed() < SHOW) { return; }
        let (what, at) = busy::now();
        let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;
        // Some steps can't say how far they are, so the bar creeps on and never goes back.
        self.shown = at.max(self.shown + (0.95 - self.shown).max(0.) * dt / 4.);
        egui::Area::new("busy".into()).anchor(egui::Align2::CENTER_BOTTOM, vec2(0., -150.)).order(egui::Order::Tooltip).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(14).show(ui, |ui| {
                ui.set_width(340.);
                ui.label(RichText::new(format!("{}…", if what.is_empty() { "Working" } else { &what })).font(theme::semibold(14.)));
                ui.horizontal(|ui| {
                    ui.visuals_mut().extreme_bg_color = ui.visuals().widgets.inactive.bg_fill;
                    ui.add(egui::ProgressBar::new(self.shown as f32).desired_height(5.).desired_width(285.).fill(theme::ACCENT));
                    ui.label(format!("{}%", (self.shown * 100.) as u32));
                });
            });
        });
    }
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}

/// What the graphics card shows: the worker's picture, drawn with its own textures
struct Canvas {
    gl: egui_glow::Painter,
    prims: Vec<ClippedPrimitive>,
    ppp: f32,
    todo: Vec<TexturesDelta>,
}
pub struct Host {
    brain: Brain,
    canvas: Arc<Mutex<Hand<Canvas>>>,
    dark: bool,
    /// The window is allowed to go
    over: bool,
    asked: bool,
    drawn: Instant,
}
impl Host {
    pub fn new(cc: &eframe::CreationContext, files: Vec<PathBuf>) -> Result<Host, String> {
        let gl: Arc<glow::Context> = cc.gl.clone().ok_or("OpenGL is missing.")?;
        // OpenGL without a graphics card redraws the whole window for every movement of the mouse.
        // Our own drawing only touches what changed.
        let card = unsafe { glow::HasContext::get_parameter_string(&*gl, glow::RENDERER) };
        if std::env::var_os("PAGEWRIGHT_GL").is_none() && ["llvmpipe", "softpipe", "swrast", "SwiftShader", "Basic Render", "GDI Generic"].iter().any(|n| card.contains(n)) {
            return Err(format!("No graphics card ({card})."));
        }
        let canvas = Canvas { gl: egui_glow::Painter::new(gl, "", None, true).map_err(|e| e.to_string())?, prims: vec![], ppp: 1., todo: vec![] };
        let (outer, inner) = (cc.egui_ctx.clone(), egui::Context::default());
        let o = outer.clone();
        inner.set_request_repaint_callback(move |r| o.request_repaint_after(r.delay));
        let dark = outer.system_theme() == Some(egui::Theme::Dark);
        theme::fonts(&outer);
        theme::apply(&outer, dark);
        outer.options_mut(|o| { o.zoom_with_keyboard = false; o.max_passes = 1.try_into().unwrap(); });
        let drops = Drops::new(&outer, cc);
        Ok(Host { brain: Brain::new(inner, files, drops, dark, false), canvas: Arc::new(Mutex::new(Hand(canvas))), dark, over: false, asked: false, drawn: Instant::now() })
    }
}
impl eframe::App for Host {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.over { return; }
        // Sixty pictures a second are plenty, also on a 240 Hz screen.
        if let Some(t) = Duration::from_micros(15_500).checked_sub(self.drawn.elapsed()) { std::thread::sleep(t); }
        self.drawn = Instant::now();
        let raw = ctx.input(|i| i.raw.clone());
        let close = raw.viewports.get(&ViewportId::ROOT).is_some_and(|v| v.close_requested());
        self.asked |= close;
        match self.brain.step(raw) {
            Step::Ready(p) => {
                let p = *p;
                if p.again < Duration::MAX { ctx.request_repaint_after(p.again); }
                if p.dark != self.dark { self.dark = p.dark; theme::apply(ctx, p.dark); }
                let mut c = self.canvas.lock().unwrap();
                (c.0.prims, c.0.ppp) = (p.prims, p.ppp);
                c.0.todo.push(p.textures);
                drop(c);
                let stay = p.commands.contains(&ViewportCommand::CancelClose);
                p.commands.into_iter().for_each(|c| ctx.send_viewport_cmd(c));
                ctx.output_mut(|o| o.append(p.platform));
                if self.brain.more() {
                    // That answer was to an earlier question.
                    if close && !stay { ctx.send_viewport_cmd(ViewportCommand::CancelClose); }
                    ctx.request_repaint();
                } else if std::mem::take(&mut self.asked) && !stay {
                    self.over = true;
                    if !close { ctx.send_viewport_cmd(ViewportCommand::Close); }
                }
            }
            Step::Busy => {
                if close { ctx.send_viewport_cmd(ViewportCommand::CancelClose); }
                self.brain.bar(ctx);
            }
            Step::Gone => { self.over = true; ctx.send_viewport_cmd(ViewportCommand::Close); }
        }
        let canvas = self.canvas.clone();
        let paint = egui_glow::CallbackFn::new(move |info, _| {
            let mut c = canvas.lock().unwrap();
            let c = &mut c.0;
            let todo = std::mem::take(&mut c.todo);
            for d in &todo { for (id, t) in &d.set { c.gl.set_texture(*id, t); } }
            c.gl.paint_primitives(info.screen_size_px, c.ppp, &c.prims);
            for d in &todo { for id in &d.free { c.gl.free_texture(*id); } }
        });
        ctx.layer_painter(egui::LayerId::background()).add(egui::PaintCallback { rect: ctx.screen_rect(), callback: Arc::new(paint) });
    }
    fn on_exit(&mut self, _: Option<&glow::Context>) {
        self.brain.finish();
        self.canvas.lock().unwrap().0.gl.destroy();
    }
}
