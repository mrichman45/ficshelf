//! Pagewright, the PDF editor, as a library: the `pagewright` program is a
//! thin wrapper around [`main`], and a host program can carry the editor
//! inside its own executable the same way (see [`embed`]).
mod access;
mod busy;
mod cert;
mod cli;
mod content;
mod engine;
mod errlog;
mod export;
mod extra;
mod ffi;
mod fonts;
mod formjs;
mod forms;
mod geom;
mod history;
mod html;
mod import;
mod linearize;
mod merge;
mod more;
mod print;
mod profiles;
mod script;
mod selftest;
mod shell;
mod sign;
mod structure;
mod speech;
mod spell;
mod tidy;
mod surgery;
#[cfg(test)]
mod tests;
mod tools;
mod update;
mod wordtable;
mod ui;

/// A program that carries Pagewright inside its own executable, with a
/// reading library of its own (FicShelf's, in the Pagewright that includes it).
#[derive(Clone, Debug)]
pub struct Host {
    /// The executable to start for the library; it is given `--library`.
    pub exe: std::path::PathBuf,
}
static HOST: std::sync::OnceLock<Host> = std::sync::OnceLock::new();

/// Called once by a host program before [`main`].
pub fn embed(host: Host) {
    let _ = HOST.set(host);
}
pub(crate) fn host() -> Option<&'static Host> {
    HOST.get()
}

/// First arguments that always belong to Pagewright, including the ones it
/// starts itself with and its right-click menu's `--tool`. A host sends
/// these to [`main`] whatever follows them.
pub const OWN_ARGS: &[&str] = &["tool", "--tool", "--job", "--script", "--help", "-h", "--menu", "--test", "--version", "--software", "--debug"];

/// Open the host's library, with a file if one is given. False when
/// Pagewright runs on its own or the library could not be started.
pub fn open_library(file: Option<&std::path::Path>, extra: &[&str]) -> bool {
    let Some(h) = host() else { return false };
    let mut cmd = std::process::Command::new(&h.exe);
    cmd.arg("--library").args(extra);
    if let Some(f) = file {
        cmd.arg(f);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            // Collected when it exits, so it doesn't linger as a defunct process.
            std::thread::spawn(move || child.wait().ok());
            true
        }
        Err(_) => false,
    }
}

/// Runs Pagewright with the program's arguments and exits.
pub fn main() {
    errlog::catch_crashes();
    shell::terminal();
    let a: Vec<String> = std::env::args_os().skip(1).map(|s| s.to_string_lossy().into_owned()).collect();
    let code = match a.first().map(String::as_str) {
        Some("tool") => cli::tool(&a[1..]),
        Some("--job") => cli::job(),
        Some("--script") => formjs::child(),
        Some("--help" | "-h") => {
            cli::help();
            0
        }
        Some("--menu") => std::env::current_exe().map_err(Into::into).and_then(|e| shell::menu(&e, a.get(1).is_none_or(|x| x != "off"))).map(|_| 0).unwrap_or(1),
        Some("--test") => selftest::main(),
        Some("--version") => {
            println!("pagewright {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => window(),
    };
    std::process::exit(code);
}

pub fn window() -> i32 {
    let mut files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    if let Some(k) = files.iter().position(|f| f.as_os_str() == "--debug") {
        files.remove(k);
        shell::debug();
    }
    let soft = files.first().is_some_and(|f| f.as_os_str() == "--software");
    if soft {
        files.remove(0);
    }
    update::clean_up();
    let r = if soft { ui::run_software(files) } else { ui::run(files) };
    update::restart();
    let Err(e) = r else { return 0 };
    eprintln!("{e}");
    log::warn!("Trying again without a graphics driver");
    if !soft {
        // No usable graphics driver, as in many virtual machines: start again, drawing on the CPU.
        // It has to be a new process because a window system connection can only be made once.
        if let Ok(exe) = std::env::current_exe() {
            if std::process::Command::new(exe).arg("--software").args(std::env::args_os().skip(1)).spawn().is_ok() {
                return 0;
            }
        }
    }
    rfd::MessageDialog::new().set_title("Pagewright").set_description(&e).set_level(rfd::MessageLevel::Error).show();
    1
}
