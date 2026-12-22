//! Check for updates, only when asked. Uses the curl program that comes with Linux and with
//! Windows 10 and 11, so Pagewright carries no networking code of its own.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const REPO: &str = "mrichman45/pagewright";
/// How this copy was installed
#[derive(PartialEq, Clone, Copy, Debug)]
enum Kind {
    /// Pagewright.exe on Windows, alone or put there by Pagewright-Setup.exe
    Exe,
    /// A pacman package, in /usr
    Pacman,
    /// An AppImage file
    AppImage,
    /// The tarball's install.sh, in ~/.local
    Tarball,
}
fn kind() -> Kind {
    if cfg!(windows) {
        return Kind::Exe;
    }
    if std::env::var_os("APPIMAGE").is_some() {
        return Kind::AppImage;
    }
    let exe = std::env::current_exe().and_then(|e| e.canonicalize()).unwrap_or_default();
    if exe.starts_with("/usr/") { Kind::Pacman } else { Kind::Tarball }
}
fn asset() -> &'static str {
    match kind() {
        Kind::Exe => "Pagewright.exe",
        Kind::Pacman => "pagewright-linux-x64.pkg.tar.zst",
        Kind::AppImage => "Pagewright-x86_64.AppImage",
        Kind::Tarball => "pagewright-linux-x64.tar.gz",
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub size: u64,
}

/// Program to start once the window has closed
static RESTART: Mutex<Option<PathBuf>> = Mutex::new(None);
pub fn restart_into(exe: PathBuf) {
    *RESTART.lock().unwrap() = Some(exe);
}
/// Called after the window closes
pub fn restart() {
    if let Some(exe) = RESTART.lock().unwrap().take() {
        let _ = crate::tools::quiet(&mut Command::new(exe)).spawn();
    }
}
/// On Windows the replaced program is kept as Pagewright.old.exe until the next start.
pub fn clean_up() {
    #[cfg(windows)]
    if let Ok(e) = std::env::current_exe() {
        let _ = std::fs::remove_file(e.with_file_name("Pagewright.old.exe"));
    }
}

fn curl() -> Command {
    let mut c = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    crate::tools::quiet(&mut c);
    c.args(["-fsSL", "--proto", "=https", "--connect-timeout", "20", "-A", concat!("Pagewright/", env!("CARGO_PKG_VERSION"))]);
    c
}

fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn newer(a: &str, b: &str) -> bool {
    parse(a) > parse(b)
}

/// The Readwright version, when this Pagewright came with Readwright
/// (Pagewright and FicShelf in one package). Readwright's AppImage says so in
/// READWRIGHT; its other installs put a `readwright` file holding the version
/// beside the program. Such a copy is updated by updating Readwright, never
/// by Pagewright's own files, which would split the two apart.
fn readwright_version() -> Option<String> {
    if let Some(v) = std::env::var("READWRIGHT").ok().filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let v = std::fs::read_to_string(exe.parent()?.join("readwright")).ok()?;
    Some(v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The newest release, if it is newer than this one
pub fn check() -> Result<Option<Release>> {
    if crate::host().is_some() {
        // One program: the library's updater installs the new version of both.
        if crate::open_library(None, &["--update"]) {
            bail!("Pagewright's library window is checking for updates; it updates the PDF editor too.");
        }
        bail!("Updates are checked in the library: open it and choose Check for updates.");
    }
    let suite = readwright_version();
    let repo = if suite.is_some() { "mrichman45/readwright" } else { REPO };
    let out = curl()
        .args(["-H", "Accept: application/vnd.github+json", &format!("https://api.github.com/repos/{repo}/releases/latest")])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| anyhow!("Checking for updates needs the curl program, which comes with Windows 10 and 11 and with Linux."))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        if e.contains("404") {
            bail!("No releases were found. The pagewright repository on GitHub must be public, with at least one release.");
        }
        bail!("Could not reach GitHub. Check the internet connection and try again.");
    }
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).context("GitHub sent an answer Pagewright could not read.")?;
    let tag = j["tag_name"].as_str().unwrap_or_default();
    if let Some(mine) = suite {
        if !newer(tag, &mine) {
            return Ok(None);
        }
        bail!(
            "Readwright {} is available (you have {mine}). Download it from github.com/mrichman45/readwright/releases; it updates Pagewright and FicShelf together.",
            tag.trim_start_matches(['v', 'V'])
        );
    }
    // For testing the whole path: pretend to be an older version
    let mine = std::env::var("PAGEWRIGHT_AS_VERSION").unwrap_or(env!("CARGO_PKG_VERSION").into());
    if !newer(tag, &mine) {
        return Ok(None);
    }
    let a = j["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == asset())).ok_or_else(|| anyhow!("Version {} has no {} to download yet.", tag.trim_start_matches('v'), asset()))?;
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes: j["body"].as_str().unwrap_or_default().trim().to_string(),
        url: a["url"].as_str().unwrap_or_default().to_string(),
        size: a["size"].as_u64().unwrap_or(0),
    }))
}

/// Downloads with progress; `step` returns false to stop.
fn download(r: &Release, to: &Path, step: &mut dyn FnMut(f64) -> bool) -> Result<()> {
    let _ = std::fs::remove_file(to);
    let mut child = curl().args(["-H", "Accept: application/octet-stream"]).arg("-o").arg(to).arg(&r.url).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| anyhow!("Downloading needs the curl program."))?;
    loop {
        if let Some(s) = child.try_wait()? {
            if !s.success() {
                bail!("The download did not finish. Check the internet connection and try again.");
            }
            break;
        }
        let got = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
        if !step(got as f64 / r.size.max(1) as f64) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(to);
            bail!(crate::tools::CANCELED);
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let got = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
    if r.size > 0 && got != r.size {
        let _ = std::fs::remove_file(to);
        bail!("The download was incomplete ({got} of {} bytes). Try again.", r.size);
    }
    Ok(())
}

/// Makes sure a downloaded program starts and is the version expected
fn runs(exe: &Path, version: &str) -> Result<()> {
    let out = crate::tools::quiet(&mut Command::new(exe)).arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).output()?;
    let said = String::from_utf8_lossy(&out.stdout);
    if !said.contains(version) {
        bail!("The downloaded program did not start properly, so nothing was changed.");
    }
    Ok(())
}

/// Downloads and puts the new version in place. Returns the program to start afterwards.
pub fn install(r: &Release, dir: &Path, step: &mut dyn FnMut(f64) -> bool) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let _ = dir;
        let exe = std::env::current_exe()?;
        let new = exe.with_file_name("Pagewright.new.exe");
        let old = exe.with_file_name("Pagewright.old.exe");
        if download(r, &new, step).is_err() {
            // The folder may not be writable: leave the new version in Downloads instead.
            let d = dirs::download_dir().ok_or_else(|| anyhow!("Could not save the update."))?.join(asset());
            download(r, &d, step)?;
            bail!("Pagewright can't change its own folder, so the new version was saved to {}. Close Pagewright and use that one instead.", d.display());
        }
        runs(&new, &r.version).inspect_err(|_| { let _ = std::fs::remove_file(&new); })?;
        let _ = std::fs::remove_file(&old);
        // A running program can be renamed on Windows, though not deleted.
        std::fs::rename(&exe, &old).context("Could not move the old version aside.")?;
        if let Err(e) = std::fs::rename(&new, &exe) {
            let _ = std::fs::rename(&old, &exe);
            return Err(e).context("Could not put the new version in place.");
        }
        // Installed with Pagewright-Setup.exe: keep Settings > Apps showing the right version.
        if exe.with_file_name("uninstall.exe").is_file() {
            let _ = crate::tools::quiet(&mut Command::new("reg"))
                .args(["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Pagewright", "/v", "DisplayVersion", "/d", &r.version, "/f"])
                .stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        step(1.);
        Ok(exe)
    }
    #[cfg(not(windows))]
    match kind() {
        Kind::Pacman => {
            let pkg = dir.join(asset());
            download(r, &pkg, step)?;
            // pacman needs the administrator password; pkexec asks for it in a window.
            let ok = crate::tools::quiet(&mut Command::new("pkexec")).args(["pacman", "-U", "--noconfirm"]).arg(&pkg).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            if !ok {
                let keep = dirs::download_dir().unwrap_or_else(std::env::temp_dir).join(asset());
                let _ = std::fs::copy(&pkg, &keep);
                bail!("The update wasn't installed (the password was not given, or pkexec is missing). It was saved to {}. To install it, run: sudo pacman -U \"{}\"", keep.display(), keep.display());
            }
            let exe = PathBuf::from("/usr/lib/pagewright/pagewright");
            runs(&exe, &r.version)?;
            step(1.);
            Ok(exe)
        }
        Kind::AppImage => {
            let app = PathBuf::from(std::env::var_os("APPIMAGE").unwrap());
            let new = app.with_extension("new");
            download(r, &new, step)?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&new, &app).context("Could not replace the AppImage. Is its folder read-only?")?;
            step(1.);
            Ok(app)
        }
        _ => tarball(r, dir, step),
    }
}

#[cfg(not(windows))]
fn tarball(r: &Release, dir: &Path, step: &mut dyn FnMut(f64) -> bool) -> Result<PathBuf> {
    {
        let tgz = dir.join(asset());
        download(r, &tgz, step)?;
        let st = crate::tools::quiet(&mut Command::new("tar")).arg("xzf").arg(&tgz).arg("-C").arg(dir).status()?;
        let pkg = dir.join("pagewright-linux");
        if !st.success() || !pkg.join("install.sh").is_file() {
            bail!("The download could not be unpacked.");
        }
        runs(&pkg.join("pagewright"), &r.version)?;
        let out = crate::tools::quiet(&mut Command::new("sh")).arg(pkg.join("install.sh")).current_dir(&pkg).stdout(Stdio::null()).stderr(Stdio::piped()).output()?;
        if !out.status.success() {
            bail!("Installing the update failed: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""));
        }
        step(1.);
        Ok(dirs::home_dir().ok_or_else(|| anyhow!("No home folder."))?.join(".local/lib/pagewright/pagewright"))
    }
}

#[cfg(test)]
mod t {
    #[test]
    fn versions() {
        assert!(super::newer("v0.8.10", "0.8.2"));
        assert!(super::newer("v1.0.0", "0.9.9"));
        assert!(!super::newer("v0.8.2", "0.8.2"));
        assert!(!super::newer("v0.8.1", "0.8.2"));
    }
}
