//! A record of errors on this computer: every error message shown, and crashes.
//! Kept in errors.log in the settings folder, trimmed to the newest 1 MB.

use std::io::Write;
use std::path::PathBuf;

const MAX: u64 = 1 << 20;

pub fn path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("pagewright").join("errors.log")
}

fn stamp() -> String {
    let t = crate::cert::local();
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.0, t.1, t.2, t.3, t.4, t.5)
}

/// Adds one entry. `what` is the kind, `text` the message.
pub fn record(what: &str, text: &str) {
    let p = path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    // Keep the newest half when it gets too big.
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX) {
        if let Ok(v) = std::fs::read(&p) {
            let cut = v.len() / 2;
            let from = memchr::memmem::find(&v[cut..], b"\n\n").map_or(cut, |i| cut + i + 2);
            let _ = std::fs::write(&p, &v[from..]);
        }
    }
    let during = crate::busy::now().0;
    let mut e = format!("{}  {what}  Pagewright {} on {}\n", stamp(), env!("CARGO_PKG_VERSION"), std::env::consts::OS);
    if !during.trim().is_empty() {
        e += &format!("While: {during}\n");
    }
    e += text.trim_end();
    e += "\n\n";
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(e.as_bytes());
    }
}

/// Crashes are written down before the program stops.
pub fn catch_crashes() {
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown".into());
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("worker").to_string();
        record("Crash", &format!("{msg}{place} (thread {thread})"));
        old(info);
    }));
}

pub fn read() -> String {
    std::fs::read_to_string(path()).unwrap_or_default()
}

pub fn clear() {
    let _ = std::fs::remove_file(path());
}

/// Entries, newest first
pub fn entries() -> Vec<String> {
    let mut v: Vec<String> = read().split("\n\n").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
    v.reverse();
    v
}

/// The same text with file names and folder paths replaced, so it can be shared.
pub fn hide_names(s: &str) -> String {
    use regex_lite::Regex;
    // Windows and Linux paths, quoted or not
    let paths = Regex::new(r#"(?:[A-Za-z]:\\|\\\\|/(?:home|Users|tmp|mnt|media|run|var|root)/)[^\n"'<>|*?]*?([^\\/\n"'<>|*?]*\.[A-Za-z0-9]{1,5})\b"#).unwrap();
    let s = paths.replace_all(s, |c: &regex_lite::Captures| { let ext = c[1].rsplit('.').next().unwrap_or(""); format!("[path]/[file].{ext}") });
    let dirs = Regex::new(r#"(?:[A-Za-z]:\\|/(?:home|Users|tmp|mnt|media|run|var|root)/)[^\s"'<>|*?:]*"#).unwrap();
    let s = dirs.replace_all(&s, "[folder]");
    // Bare file names such as "123456 Name.pdf" (spaces allowed inside)
    // Words before the name count as part of it when they start with a capital or a digit, as names do.
    let names = Regex::new(r"(?:[A-Z0-9][\w’'()&,.-]* )*[\w’'()&,-]+\.((?i:pdf|docx?|xlsx?|pptx?|odt|ods|odp|rtf|txt|csv|jpe?g|png|tiff?|heic|psd|eml|msg|epub|zip|html?|md))\b").unwrap();
    names.replace_all(&s, |c: &regex_lite::Captures| format!("[file].{}", c[1].to_lowercase())).into_owned()
}

#[cfg(test)]
mod t {
    #[test]
    fn hides() {
        let s = super::hide_names("Could not read /home/m/Documents/123456 Jane Q Sample Disclosure.pdf: gone\nC:\\Users\\M\\Desk\\a b.docx failed\nDoe John Example compressed.pdf: bad\nWhile: Saving 999999 TEST XY compressed.pdf");
        assert!(!s.contains("Jane") && !s.contains("Doe") && !s.contains("999999") && !s.contains("Users"), "{s}");
        assert!(s.contains("[file].pdf") && s.contains("[file].docx"), "{s}");
        assert_eq!(super::hide_names("Could not save the report.pdf"), "Could not save the [file].pdf");
        assert_eq!(super::hide_names("Page 3 of 12: Fill in at least one of the six positions."), "Page 3 of 12: Fill in at least one of the six positions.");
    }
}
