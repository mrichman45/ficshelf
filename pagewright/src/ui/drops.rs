//! Where files from other programs are being dragged or dropped. The window library
//! reports drops without a position, and nothing at all on Wayland, so the gaps are filled here.
use egui::{pos2, Pos2};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::path::PathBuf;
use std::sync::mpsc;

pub struct Drops {
    window: Option<RawWindowHandle>,
    wayland: Option<mpsc::Receiver<Wl>>,
    hover: Option<Pos2>,
    #[cfg(target_os = "linux")]
    x11: Option<(x11rb::rust_connection::RustConnection, u32)>,
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Wl {
    Hover(Pos2),
    Leave,
    Drop(Vec<PathBuf>, Pos2),
}
pub struct Now {
    /// Files are being held over the window here
    pub hover: Option<Pos2>,
    pub dropped: Vec<PathBuf>,
    pub at: Option<Pos2>,
}

impl Drops {
    pub fn new(ctx: &egui::Context, h: &(impl HasWindowHandle + HasDisplayHandle)) -> Drops {
        let window = h.window_handle().ok().map(|w| w.as_raw());
        #[allow(unused_mut)]
        let mut d = Drops { window, wayland: None, hover: None, #[cfg(target_os = "linux")] x11: None };
        #[cfg(target_os = "linux")]
        match h.display_handle().map(|d| d.as_raw()) {
            Ok(RawDisplayHandle::Wayland(_)) => {
                let (tx, rx) = mpsc::channel();
                let ctx = ctx.clone();
                smithay_clipboard::dnd::listen(move |e| {
                    use smithay_clipboard::dnd::Event;
                    let p = |x: f64, y: f64| pos2(x as f32, y as f32);
                    let _ = tx.send(match e {
                        Event::Hover(x, y) => Wl::Hover(p(x, y)),
                        Event::Leave => Wl::Leave,
                        Event::Drop(f, x, y) => Wl::Drop(f, p(x, y)),
                    });
                    ctx.request_repaint();
                });
                d.wayland = Some(rx);
            }
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => {
                let id = match window { Some(RawWindowHandle::Xlib(w)) => w.window as u32, Some(RawWindowHandle::Xcb(w)) => w.window.get(), _ => 0 };
                d.x11 = x11rb::connect(None).ok().map(|c| (c.0, id));
            }
            _ => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (ctx, RawDisplayHandle::Windows as fn(_) -> _);
        d
    }
    /// Ask the system where the pointer is; no mouse events arrive during a drag.
    fn pointer(&self, ppp: f32) -> Option<Pos2> {
        #[cfg(target_os = "linux")]
        if let Some((c, w)) = &self.x11 {
            use x11rb::protocol::xproto::ConnectionExt;
            let r = c.query_pointer(*w).ok()?.reply().ok()?;
            return Some(pos2(r.win_x as f32 / ppp, r.win_y as f32 / ppp));
        }
        #[cfg(windows)]
        if let Some(RawWindowHandle::Win32(w)) = self.window {
            use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ScreenToClient, UI::WindowsAndMessaging::GetCursorPos};
            let mut p = POINT { x: 0, y: 0 };
            let ok = unsafe { GetCursorPos(&mut p) != 0 && ScreenToClient(w.hwnd.get() as _, &mut p) != 0 };
            return ok.then(|| pos2(p.x as f32 / ppp, p.y as f32 / ppp));
        }
        let _ = (ppp, &self.window);
        None
    }
    pub fn poll(&mut self, ctx: &egui::Context) -> Now {
        let (over, mut dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()));
        let ppp = ctx.pixels_per_point();
        let mut at = None;
        if let Some(rx) = &self.wayland {
            let zoom = ctx.zoom_factor();
            while let Ok(e) = rx.try_recv() {
                match e {
                    Wl::Hover(p) => self.hover = Some(p / zoom),
                    Wl::Leave => self.hover = None,
                    Wl::Drop(f, p) => (self.hover, at, dropped) = (None, Some(p / zoom), f),
                }
            }
        } else {
            self.hover = if over { self.pointer(ppp) } else { None };
            if over {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }
            if !dropped.is_empty() {
                at = self.pointer(ppp);
                self.hover = None;
            }
        }
        Now { hover: self.hover, dropped, at }
    }
}
