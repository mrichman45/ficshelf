// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// On computers this program is Pagewright: the PDF editor and FicShelf's
/// reading library in one executable, each in its own window and process.
/// The editor is the default (no arguments, PDFs, and the arguments it
/// starts itself with); the library opens with --library, --update, or an
/// EPUB, comic or Kindle book. On Android it is FicShelf alone.
fn main() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if !wants_library() {
        if let Ok(exe) = std::env::current_exe() {
            pagewright::embed(pagewright::Host { exe });
        }
        pagewright::main();
    }
    ficshelf_lib::run()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn wants_library() -> bool {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if args.first().is_some_and(|a| pagewright::OWN_ARGS.contains(&a.as_str())) {
        return false;
    }
    args.iter().any(|a| {
        a == "--library" || a == "--update" || {
            let ext = a.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            matches!(ext.as_str(), "epub" | "cbz" | "cbr" | "cb7" | "mobi" | "azw" | "azw3" | "prc")
        }
    })
}
