//! Pagewright in the file manager's right-click menu, and its log in the terminal.
use std::path::Path;

const ITEMS: [(&str, &str); 7] = [
    ("compress", "Compress"), ("merge", "Merge"), ("pdf2word", "Convert to Word"), ("pdf2img", "Convert to Pictures"), ("split", "Split"), ("ocr", "Make Searchable (OCR)"), ("protect", "Add a Password"),
];
#[cfg(not(windows))]
fn place() -> std::path::PathBuf {
    dirs::data_dir().unwrap_or_default().join("kio/servicemenus/pagewright.desktop")
}
#[cfg(not(windows))]
pub fn has_menu() -> bool {
    place().exists()
}
/// Dolphin (KDE) reads this file.
#[cfg(not(windows))]
pub fn menu(app: &Path, on: bool) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let p = place();
    if !on {
        let _ = std::fs::remove_file(p);
        return Ok(());
    }
    let exe = app.display().to_string().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    let mut s = format!("[Desktop Entry]\nType=Service\nMimeType=application/pdf;\nX-KDE-Submenu=Pagewright\nIcon=pagewright\nActions={}\n", ITEMS.map(|i| format!("{};", i.0)).concat());
    for (id, words) in ITEMS {
        s += &format!("\n[Desktop Action {id}]\nName={words}\nIcon=pagewright\nExec=\"{exe}\" --tool {id} %F\n");
    }
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, s)?;
    // KDE ignores it unless it is marked as runnable.
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}
#[cfg(windows)]
const ROOT: &str = r"HKCU\Software\Classes\SystemFileAssociations\.pdf\shell\Pagewright";
#[cfg(windows)]
fn reg(a: &[&str]) -> bool {
    crate::tools::quiet(std::process::Command::new("reg").args(a)).output().is_ok_and(|r| r.status.success())
}
#[cfg(windows)]
pub fn has_menu() -> bool {
    reg(&["query", ROOT])
}
#[cfg(windows)]
pub fn menu(app: &Path, on: bool) -> anyhow::Result<()> {
    if !on {
        reg(&["delete", ROOT, "/f"]);
        return Ok(());
    }
    let exe = app.display().to_string();
    let mut ok = reg(&["add", ROOT, "/v", "MUIVerb", "/d", "Pagewright", "/f"]) && reg(&["add", ROOT, "/v", "SubCommands", "/d", "", "/f"]) && reg(&["add", ROOT, "/v", "Icon", "/d", &exe, "/f"]);
    // Windows starts one copy per file, so merging from here would not work.
    for (k, (id, words)) in ITEMS.iter().filter(|i| i.0 != "merge").enumerate() {
        let key = format!(r"{ROOT}\shell\{k}{id}");
        ok &= reg(&["add", &key, "/v", "MUIVerb", "/d", words, "/f"]) && reg(&["add", &format!(r"{key}\command"), "/ve", "/d", &format!("\"{exe}\" --tool {id} \"%1\""), "/f"]);
    }
    anyhow::ensure!(ok, "Windows did not accept the menu entry.");
    Ok(())
}
/// Started from a terminal, a Windows program with a window has to ask for the terminal back.
pub fn terminal() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::*;
        // Leave pipes and files alone.
        if GetStdHandle(STD_ERROR_HANDLE).is_null() && GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
struct Log(std::time::Instant);
impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{:8.3} {:5} {}: {}", self.0.elapsed().as_secs_f64(), r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}
pub fn debug() {
    let _ = log::set_boxed_logger(Box::new(Log(std::time::Instant::now())));
    log::set_max_level(log::LevelFilter::Info);
    log::info!("Pagewright {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
}
