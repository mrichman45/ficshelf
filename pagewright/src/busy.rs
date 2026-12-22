//! What the program is doing right now, for the progress bar that shows when it takes a moment.
use std::sync::Mutex;
static NOW: Mutex<(String, f64)> = Mutex::new((String::new(), 0.));

pub fn say(what: impl Into<String>) {
    *NOW.lock().unwrap() = (what.into(), 0.);
}
/// From 0 to 1
pub fn at(f: f64) {
    NOW.lock().unwrap().1 = f;
}
pub fn now() -> (String, f64) {
    NOW.lock().unwrap().clone()
}
