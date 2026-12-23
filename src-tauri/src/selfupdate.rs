//! Updating FicShelf itself on computers, from the app or from its icon's
//! right-click menu ("Check for updates now"), and keeping the version
//! before so "Open previous version" can start it.
//!
//! The new version comes from FicShelf's own GitHub releases, over HTTPS,
//! and is installed the way FicShelf was installed:
//! - Linux, installed with install-local.sh (/usr/local/bin/ficshelf): the
//!   new package's install-local.sh runs through pkexec, which asks for her
//!   password; it keeps the old program as /usr/local/bin/ficshelf-previous.
//! - Linux AppImage: the AppImage file is swapped for the new one, the old
//!   kept beside it as .previous.
//! - Windows: the old FicShelf.exe is copied aside, then the new installer
//!   runs (its usual window).
//! Anything else (the .deb, say) gets the release page instead.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

pub const PREVIOUS_LINUX: &str = "/usr/local/bin/pagewright-previous";
const LOCAL_LINUX: &str = "/usr/local/bin/pagewright";
/// Where the pacman package puts it (packaging/arch).
const PACMAN_LINUX: &str = "/usr/bin/pagewright";

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    LinuxLocal,
    /// Installed by pacman (/usr/bin/pagewright): updated by installing the
    /// new package, which brings what it needs (WebKitGTK) along.
    Pacman,
    AppImage(PathBuf),
    Windows,
    Manual,
}

/// The Readwright version, when this FicShelf came with Readwright (FicShelf
/// and Pagewright in one package). Readwright's AppImage says so in
/// READWRIGHT; its other installs put a `readwright` file holding the
/// version beside the program. Such a copy is updated by updating Readwright,
/// never by FicShelf's own installers, which would replace or duplicate it.
pub fn readwright_version() -> Option<String> {
    if let Some(v) = std::env::var("READWRIGHT").ok().filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let v = std::fs::read_to_string(exe.parent()?.join("readwright")).ok()?;
    Some(v.trim().to_string()).filter(|v| !v.is_empty())
}

pub fn kind() -> Kind {
    if readwright_version().is_some() {
        return Kind::Manual;
    }
    if cfg!(target_os = "windows") {
        return Kind::Windows;
    }
    if cfg!(target_os = "linux") {
        if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
            return Kind::AppImage(p);
        }
        let exe = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok());
        if exe.as_deref() == Some(Path::new(LOCAL_LINUX)) {
            return Kind::LinuxLocal;
        }
        if exe.as_deref() == Some(Path::new(PACMAN_LINUX)) && Path::new("/usr/bin/pacman").is_file() {
            return Kind::Pacman;
        }
    }
    Kind::Manual
}

pub fn kind_name(k: &Kind) -> &'static str {
    match k {
        Kind::LinuxLocal => "linux",
        Kind::Pacman => "pacman",
        Kind::AppImage(_) => "appimage",
        Kind::Windows => "windows",
        Kind::Manual => "manual",
    }
}

/// The release file this kind of install wants.
pub fn asset_suffix(k: &Kind) -> Option<&'static str> {
    match k {
        Kind::LinuxLocal => Some("_linux-arch-cachyos.tar.gz"),
        Kind::Pacman => Some("-x86_64.pkg.tar.zst"),
        Kind::AppImage(_) => Some("_amd64.AppImage"),
        Kind::Windows => Some("-setup.exe"),
        Kind::Manual => None,
    }
}

/// Where the version before is kept on Windows.
pub fn previous_windows(local_data: &Path) -> PathBuf {
    local_data.join("previous").join("Pagewright.exe")
}

/// The previous version's program, if one was kept.
pub fn previous_program(k: &Kind, local_data: &Path) -> Option<PathBuf> {
    let p = match k {
        Kind::LinuxLocal => PathBuf::from(PREVIOUS_LINUX),
        Kind::AppImage(img) => {
            let mut s = img.clone().into_os_string();
            s.push(".previous");
            PathBuf::from(s)
        }
        Kind::Windows => previous_windows(local_data),
        // pacman keeps earlier packages in its cache: pacman -U one of those.
        Kind::Pacman | Kind::Manual => return None,
    };
    p.is_file().then_some(p)
}

/// Install a downloaded update. On success the caller restarts FicShelf
/// with `restart_program`.
pub fn install(k: &Kind, file: &Path, local_data: &Path) -> Result<()> {
    match k {
        Kind::LinuxLocal => {
            let dir = file.with_extension("").with_extension("unpacked");
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir)?;
            let gz = flate2::read::GzDecoder::new(std::fs::File::open(file)?);
            let mut ar = tar::Archive::new(gz);
            ar.set_preserve_permissions(true);
            ar.unpack(&dir).context("could not unpack the update")?;
            let script = dir.join("install-local.sh");
            if !script.is_file() {
                return Err(anyhow!("the update has no install script"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).ok();
                let bin = dir.join("src-tauri/target/release/ficshelf");
                std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).ok();
            }
            // pkexec shows the desktop's own password prompt.
            let status = std::process::Command::new("pkexec")
                .arg(&script)
                .status()
                .map_err(|e| anyhow!("could not ask for your password (pkexec: {e})"))?;
            match status.code() {
                Some(0) => Ok(()),
                Some(126) | Some(127) => Err(anyhow!("the update was cancelled at the password prompt")),
                _ => Err(anyhow!("installing the update failed ({status})")),
            }
        }
        Kind::Pacman => {
            // pkexec shows the desktop's own password prompt.
            let status = std::process::Command::new("pkexec")
                .args(["/usr/bin/pacman", "-U", "--noconfirm", "--needed"])
                .arg(file)
                .status()
                .map_err(|e| anyhow!("could not ask for your password (pkexec: {e})"))?;
            match status.code() {
                Some(0) => Ok(()),
                Some(126) | Some(127) => Err(anyhow!("the update was cancelled at the password prompt")),
                _ => Err(anyhow!("pacman could not install the update ({status})")),
            }
        }
        Kind::AppImage(img) => {
            let mut prev = img.clone().into_os_string();
            prev.push(".previous");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))?;
            }
            std::fs::copy(img, PathBuf::from(&prev)).context("could not keep the current AppImage")?;
            // Replacing a running AppImage's file is fine on Linux.
            let staged = img.with_extension("AppImage.new");
            std::fs::copy(file, &staged).context("could not place the new AppImage")?;
            std::fs::rename(&staged, img).context("could not place the new AppImage")?;
            Ok(())
        }
        Kind::Windows => {
            let prev = previous_windows(local_data);
            if let Some(dir) = prev.parent() {
                std::fs::create_dir_all(dir)?;
            }
            if let Ok(me) = std::env::current_exe() {
                std::fs::copy(me, &prev).ok();
            }
            // The installer replaces FicShelf, so FicShelf must be closed:
            // start it, and the caller exits.
            std::process::Command::new(file).spawn().context("could not start the installer")?;
            Ok(())
        }
        Kind::Manual => Err(anyhow!("this copy of FicShelf can't update itself")),
    }
}

/// The program to start after an update (None on Windows: the installer
/// offers to start it when done).
pub fn restart_program(k: &Kind) -> Option<PathBuf> {
    match k {
        Kind::LinuxLocal => Some(PathBuf::from(LOCAL_LINUX)),
        Kind::Pacman => Some(PathBuf::from(PACMAN_LINUX)),
        Kind::AppImage(img) => Some(img.clone()),
        _ => None,
    }
}

// -------------------------------------------------- Windows jump list

/// The taskbar/Start menu right-click list on Windows: "Check for updates
/// now", and "Open previous version" when one was kept.
#[cfg(target_os = "windows")]
pub fn set_jump_list(local_data: &Path) -> Result<()> {
    use windows::core::{Interface, GUID, HSTRING};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink};

    // System.Title
    const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9), pid: 2 };

    let me = std::env::current_exe()?;
    let previous = previous_windows(local_data);
    unsafe {
        // Already initialised on the app's main thread; harmless if so.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link = |program: &Path, args: &str, title: &str, icon: &Path| -> Result<IShellLinkW> {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(program.as_os_str()))?;
            l.SetArguments(&HSTRING::from(args))?;
            l.SetDescription(&HSTRING::from(title))?;
            l.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
            let store: IPropertyStore = l.cast()?;
            store.SetValue(&PKEY_TITLE, &PROPVARIANT::from(title))?;
            store.Commit()?;
            Ok(l)
        };
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        let tasks: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        tasks.AddObject(&link(&me, "--update", "Check for updates now", &me)?)?;
        if previous.is_file() {
            tasks.AddObject(&link(&previous, "", "Open previous version", &previous)?)?;
        }
        list.AddUserTasks(&tasks)?;
        list.CommitList()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes() {
        assert_eq!(asset_suffix(&Kind::LinuxLocal), Some("_linux-arch-cachyos.tar.gz"));
        assert_eq!(asset_suffix(&Kind::Pacman), Some("-x86_64.pkg.tar.zst"));
        assert_eq!(asset_suffix(&Kind::Manual), None);
        assert_eq!(kind_name(&Kind::Windows), "windows");
    }
}
