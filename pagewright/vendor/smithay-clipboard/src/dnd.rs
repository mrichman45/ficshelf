//! Files dragged onto the window from other programs.
use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;

use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::client::Connection;
use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;

/// Positions are in logical pixels from the window's top left.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Hover(f64, f64),
    Leave,
    Drop(Vec<PathBuf>, f64, f64),
}
type Sink = Box<dyn Fn(Event) + Send>;
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
const FILES: &str = "text/uri-list";

/// Called from the clipboard thread.
pub fn listen(f: impl Fn(Event) + Send + 'static) {
    *SINK.lock().unwrap() = Some(Box::new(f));
}
fn send(e: Event) {
    if let Some(f) = SINK.lock().unwrap().as_ref() {
        f(e);
    }
}
fn has_files(o: &DragOffer) -> bool {
    o.with_mime_types(|m| m.iter().any(|m| m == FILES))
}
pub(crate) fn enter(o: &DragOffer) {
    if has_files(o) {
        o.accept_mime_type(o.serial, Some(FILES.into()));
        o.set_actions(DndAction::Copy, DndAction::Copy);
        send(Event::Hover(o.x, o.y));
    } else {
        o.accept_mime_type(o.serial, None);
    }
}
pub(crate) fn motion(o: &DragOffer, x: f64, y: f64) {
    if has_files(o) {
        send(Event::Hover(x, y));
    }
}
pub(crate) fn leave() {
    send(Event::Leave);
}
pub(crate) fn dropped(o: DragOffer, conn: Connection) {
    if !has_files(&o) {
        return;
    }
    let pipe = o.receive(FILES.into());
    let _ = conn.flush();
    // The other program may be slow to answer, so never wait for it on the event thread.
    std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Ok(p) = pipe {
            let _ = p.take(1 << 20).read_to_end(&mut s);
        }
        o.finish();
        o.destroy();
        let _ = conn.flush();
        send(Event::Drop(paths(&String::from_utf8_lossy(&s)), o.x, o.y));
    });
}
/// Local files in a uri-list; percent signs are undone byte by byte.
pub fn paths(list: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    list.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("file://")?;
            let b = rest[rest.find('/')?..].as_bytes();
            let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
            while i < b.len() {
                let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                match (b[i], hex) {
                    (b'%', Some(v)) => {
                        out.push(v);
                        i += 3;
                    }
                    (c, _) => {
                        out.push(c);
                        i += 1;
                    }
                }
            }
            Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
        })
        .collect()
}
