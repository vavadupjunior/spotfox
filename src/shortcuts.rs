//! Start menu (app menu on Linux) and desktop shortcuts to the running copy
//! of Spotfox. Windows writes Shell links, Linux `.desktop` files; macOS needs
//! none (the app lives in Applications).

use std::path::{Path, PathBuf};

use anyhow::Result;

/// The app's identity on Windows: links carry it, and the process sets it at
/// startup, so the taskbar, pins and the media overlay treat them as one app.
pub const APP_ID: &str = "app.spotfox.Spotfox";

/// Which shortcuts exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shortcuts {
    pub menu: bool,
    pub desktop: bool,
}

pub fn supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "linux"))
}

/// What the system calls its menu of apps.
pub fn menu_name() -> &'static str {
    if cfg!(target_os = "windows") { "Start menu" } else { "App menu" }
}

/// The file shortcuts launch: on Linux, the AppImage itself rather than the
/// binary inside its temporary mount.
pub fn target() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        if let Some(image) = std::env::var_os("APPIMAGE") {
            return Some(PathBuf::from(image));
        }
    }
    std::env::current_exe().ok()
}

/// Where Spotfox runs from, when shortcuts to it would be a bad idea.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// A folder that may be emptied (Windows runs an app opened inside a zip
    /// from a temporary copy): shortcuts would soon point to nothing.
    Temporary,
    /// The Downloads folder: works, but often cleaned up.
    Downloads,
    Fine,
}

pub fn location() -> Location {
    let Some(exe) = target() else { return Location::Fine };
    let exe = exe.canonicalize().unwrap_or(exe);
    let within = |dir: Option<PathBuf>| {
        dir.and_then(|d| d.canonicalize().ok())
            .is_some_and(|d| exe.starts_with(d))
    };
    if within(Some(std::env::temp_dir())) {
        Location::Temporary
    } else if within(directories::UserDirs::new().and_then(|u| u.download_dir().map(Path::to_path_buf))) {
        Location::Downloads
    } else {
        Location::Fine
    }
}

pub fn status() -> Shortcuts {
    Shortcuts {
        menu: os::menu_file().is_some_and(|p| p.exists()),
        desktop: os::desktop_file().is_some_and(|p| p.exists()),
    }
}

/// Creates or removes each shortcut to match `wanted`.
pub fn apply(wanted: Shortcuts) -> Result<()> {
    let Some(exe) = target() else { anyhow::bail!("can't tell where Spotfox is") };
    for (want, file) in [(wanted.menu, os::menu_file()), (wanted.desktop, os::desktop_file())] {
        let Some(file) = file else { continue };
        if want {
            os::write(&file, &exe)?;
        } else if file.exists() {
            std::fs::remove_file(&file)?;
        }
    }
    Ok(())
}

/// After Spotfox was moved: existing shortcuts are pointed at this copy.
pub fn follow_moves() {
    let Some(exe) = target() else { return };
    if location() == Location::Temporary {
        return;
    }
    for file in [os::menu_file(), os::desktop_file()].into_iter().flatten() {
        if !file.exists() || os::points_to(&file).as_deref() == Some(exe.as_path()) {
            continue;
        }
        match os::write(&file, &exe) {
            Ok(()) => log::info!("shortcut updated: {}", file.display()),
            Err(e) => log::warn!("updating {}: {e:#}", file.display()),
        }
    }
}

#[cfg(target_os = "windows")]
mod os {
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc,
        CoTaskMemFree, IPersistFile, STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath, ShellLink,
    };
    use windows::core::{GUID, HSTRING, Interface, PWSTR};

    fn known_folder(id: &GUID) -> Option<PathBuf> {
        unsafe {
            let raw = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
            let path = raw.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(raw.0 as *const _));
            path
        }
    }

    pub fn menu_file() -> Option<PathBuf> {
        known_folder(&FOLDERID_Programs).map(|d| d.join("Spotfox.lnk"))
    }

    pub fn desktop_file() -> Option<PathBuf> {
        known_folder(&FOLDERID_Desktop).map(|d| d.join("Spotfox.lnk"))
    }

    /// COM for the calling thread; harmless if it is already set up.
    fn com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    /// A string property in the form Shell links expect (VT_LPWSTR, allocated
    /// with CoTaskMemAlloc: PROPVARIANT frees it when dropped).
    fn string_property(value: &str) -> PROPVARIANT {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let buffer = CoTaskMemAlloc(wide.len() * 2) as *mut u16;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len());
            let mut prop = PROPVARIANT::default();
            let inner = &mut *prop.Anonymous.Anonymous;
            inner.vt = VT_LPWSTR;
            inner.Anonymous.pwszVal = PWSTR(buffer);
            prop
        }
    }

    pub fn write(file: &Path, exe: &Path) -> Result<()> {
        com();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).context("Shell link")?;
            link.SetPath(&HSTRING::from(exe.as_os_str()))?;
            if let Some(dir) = exe.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
            link.SetDescription(&HSTRING::from("Your Spotify library, in a light desktop app"))?;
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&PKEY_AppUserModel_ID, &string_property(super::APP_ID))?;
            store.Commit()?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_os_str()), true)?;
        }
        Ok(())
    }

    pub fn points_to(file: &Path) -> Option<PathBuf> {
        com();
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(file.as_os_str()), STGM_READ).ok()?;
            let mut buffer = [0u16; 1024];
            link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
        }
    }

    /// Ties this process to the shortcuts' identity (taskbar grouping, pins).
    pub fn set_process_identity() {
        unsafe {
            let _ = windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(super::APP_ID));
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use anyhow::Result;

    const ICON: &[u8] = include_bytes!("../packaging/linux/spotfox.png");

    fn data_home() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|d| d.data_dir().to_path_buf())
    }

    pub fn menu_file() -> Option<PathBuf> {
        data_home().map(|d| d.join("applications").join("spotfox.desktop"))
    }

    pub fn desktop_file() -> Option<PathBuf> {
        directories::UserDirs::new()
            .and_then(|u| u.desktop_dir().map(Path::to_path_buf))
            .map(|d| d.join("spotfox.desktop"))
    }

    /// The icon, installed where desktops look for app icons.
    fn install_icon() -> Option<PathBuf> {
        let path = data_home()?.join("icons/hicolor/512x512/apps/spotfox.png");
        if std::fs::read(&path).ok().as_deref() != Some(ICON) {
            std::fs::create_dir_all(path.parent()?).ok()?;
            std::fs::write(&path, ICON).ok()?;
        }
        Some(path)
    }

    /// `Exec` arguments are quoted with backslash escapes (Desktop Entry spec).
    pub(super) fn quote(path: &Path) -> String {
        let s = path.to_string_lossy();
        let mut out = String::from("\"");
        for c in s.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    }

    pub fn write(file: &Path, exe: &Path) -> Result<()> {
        let icon = install_icon().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "spotfox".into());
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Spotfox\nGenericName=Music Player\n\
             Comment=Your Spotify library, in a light desktop app\nExec={}\nIcon={icon}\nTerminal=false\n\
             Categories=AudioVideo;Audio;Player;\nKeywords=Spotify;Music;Player;Lyrics;\nStartupWMClass=spotfox\n",
            quote(exe)
        );
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, entry)?;
        // Desktops only launch executable entries from the desktop folder;
        // GNOME also wants them marked trusted.
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))?;
        let _ = std::process::Command::new("gio")
            .args(["set", &file.to_string_lossy(), "metadata::trusted", "true"])
            .stderr(std::process::Stdio::null())
            .status();
        Ok(())
    }

    pub fn points_to(file: &Path) -> Option<PathBuf> {
        let text = std::fs::read_to_string(file).ok()?;
        let exec = text.lines().find_map(|l| l.strip_prefix("Exec="))?.trim();
        let unquoted = exec.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(exec);
        let mut path = String::new();
        let mut chars = unquoted.chars();
        while let Some(c) = chars.next() {
            path.push(if c == '\\' { chars.next().unwrap_or('\\') } else { c });
        }
        Some(PathBuf::from(path))
    }

    pub fn set_process_identity() {}
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod os {
    use std::path::{Path, PathBuf};

    pub fn menu_file() -> Option<PathBuf> {
        None
    }
    pub fn desktop_file() -> Option<PathBuf> {
        None
    }
    pub fn write(_file: &Path, _exe: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    pub fn points_to(_file: &Path) -> Option<PathBuf> {
        None
    }
    pub fn set_process_identity() {}
}

/// Called first thing at startup (Windows: before any window exists).
pub fn set_process_identity() {
    os::set_process_identity();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::os;
    use std::path::Path;

    #[test]
    fn exec_paths_survive_quoting() {
        let dir = std::env::temp_dir().join(format!("spotfox-shortcut-{}", std::process::id()));
        let file = dir.join("spotfox.desktop");
        let exe = Path::new("/home/me/My \"Apps\"/$pot fox/Spotfox.AppImage");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, format!("[Desktop Entry]\nExec={}\n", os::quote(exe))).unwrap();
        assert_eq!(os::points_to(&file).as_deref(), Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::os;

    #[test]
    fn a_link_points_back_to_its_target() {
        let dir = std::env::temp_dir().join(format!("spotfox-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Spotfox.lnk");
        let exe = std::env::current_exe().unwrap();
        os::write(&file, &exe).expect("link written");
        assert_eq!(os::points_to(&file).as_deref(), Some(exe.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
