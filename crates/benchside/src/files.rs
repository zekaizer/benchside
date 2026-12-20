//! Files of the user. Under `sudo` that is the one who ran it, not root.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub use unix::{create_directory, create_new, home, pictures, show};
#[cfg(windows)]
pub use windows::{create_directory, create_new, home, pictures, show};

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::ptr;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath};

    use super::*;

    /// The folder for pictures, which can be on another drive or in the cloud.
    pub fn pictures() -> Option<PathBuf> {
        let mut text = ptr::null_mut();
        // SAFETY: after a success `text` ends with a zero. It is to be freed
        // after a failure too.
        unsafe {
            let found = SHGetKnownFolderPath(&FOLDERID_Pictures, 0, ptr::null_mut(), &mut text);
            let path = (found >= 0).then(|| {
                let length = (0..).take_while(|&i| *text.add(i) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(text, length)).into()
            });
            CoTaskMemFree(text.cast());
            path
        }
    }

    /// Select `file` in the file manager. Returns once that has started.
    pub fn show(file: &Path) -> io::Result<()> {
        // It wants the quotes inside its argument, and its exit code says nothing.
        let select = format!("/select,\"{}\"", file.display());
        Command::new("explorer").raw_arg(select).status().map(drop)
    }

    pub fn home() -> Option<PathBuf> {
        std::env::home_dir()
    }

    /// Never opens a file that is there.
    pub fn create_new(path: &Path) -> io::Result<File> {
        File::create_new(path)
    }

    /// With those above it, as far as they are missing.
    pub fn create_directory(path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{fchown, lchown};
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::ptr;

    use super::*;

    /// Who ran `sudo`, if this process is root because of it.
    fn behind_sudo() -> Option<u32> {
        let user = ipc::local::user();
        (user != unsafe { libc::geteuid() }).then_some(user)
    }

    pub fn home() -> Option<PathBuf> {
        match behind_sudo() {
            // `sudo` may have set HOME to that of root.
            Some(user) => home_of(user),
            None => std::env::home_dir(),
        }
    }

    pub fn home_of(user: u32) -> Option<PathBuf> {
        Some(entry_of(user)?.0)
    }

    /// The home and the group.
    fn entry_of(user: u32) -> Option<(PathBuf, u32)> {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut text = vec![0; 16 * 1024];
        let mut found = ptr::null_mut();
        // SAFETY: the strings of `entry` point into `text`, which outlives it.
        let directory = unsafe {
            libc::getpwuid_r(user, &mut entry, text.as_mut_ptr(), text.len(), &mut found);
            if found.is_null() {
                return None;
            }
            CStr::from_ptr(entry.pw_dir)
        };
        let home = PathBuf::from(OsStr::from_bytes(directory.to_bytes()));
        Some((home, entry.pw_gid))
    }

    /// The folder for pictures.
    pub fn pictures() -> Option<PathBuf> {
        let home = home()?;
        #[cfg(not(target_os = "macos"))]
        if let Ok(text) = std::fs::read_to_string(home.join(".config/user-dirs.dirs"))
            && let Some(named) = pictures_in(&text, &home)
        {
            return Some(named);
        }
        Some(home.join("Pictures"))
    }

    /// Show `file` in the file manager, as the user. Returns once that has
    /// started.
    pub fn show(file: &Path) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut open = Command::new("/usr/bin/open");
            open.arg("-R").arg(file);
            open
        };
        #[cfg(not(target_os = "macos"))]
        let mut command = {
            let mut open = Command::new("xdg-open");
            open.arg(file.parent().unwrap_or(file));
            open
        };
        if let Some((user, (home, group))) = behind_sudo().and_then(|u| Some((u, entry_of(u)?))) {
            command.uid(user).gid(group).env("HOME", home);
        }
        let status = command.status()?;
        match status.success() {
            true => Ok(()),
            false => Err(io::Error::other(status.to_string())),
        }
    }

    /// Never opens a file that is there, nor what a link points to.
    pub fn create_new(path: &Path) -> io::Result<File> {
        let file = File::create_new(path)?;
        if let Some(user) = behind_sudo() {
            fchown(&file, Some(user), None)?;
        }
        Ok(file)
    }

    /// With those above it, as far as they are missing.
    pub fn create_directory(path: &Path) -> io::Result<()> {
        if path.is_dir() {
            return Ok(());
        }
        if let Some(above) = path.parent() {
            create_directory(above)?;
        }
        match std::fs::create_dir(path) {
            // By another process just now.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => return Ok(()),
            created => created?,
        }
        match behind_sudo() {
            Some(user) => lchown(path, Some(user), None),
            None => Ok(()),
        }
    }
}

/// As the settings of the desktop say, where the folder can have a name in any
/// language. `text`: that of `user-dirs.dirs`.
#[cfg(not(any(target_os = "macos", windows)))]
fn pictures_in(text: &str, home: &Path) -> Option<PathBuf> {
    let mut lines = text.lines().map(str::trim);
    let value = lines.find_map(|l| l.strip_prefix("XDG_PICTURES_DIR=\""))?;
    let value = value.strip_suffix('"')?;
    match value.strip_prefix("$HOME/") {
        Some(inside) => Some(home.join(inside)),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_folder_for_pictures_can_have_any_name() {
        let home = Path::new("/home/me");
        let find = |text| pictures_in(text, home);
        let text = "# A comment\nXDG_MUSIC_DIR=\"$HOME/음악\"\nXDG_PICTURES_DIR=\"$HOME/사진\"\n";
        assert_eq!(find(text), Some("/home/me/사진".into()));
        let absolute = "XDG_PICTURES_DIR=\"/data/pictures\"";
        assert_eq!(find(absolute), Some("/data/pictures".into()));
        assert_eq!(find("XDG_MUSIC_DIR=\"$HOME/Music\""), None);
        assert_eq!(find("XDG_PICTURES_DIR=\"pictures\""), None);
    }

    #[test]
    fn the_home_of_a_user_is_found_without_the_environment() {
        let root = unix::home_of(0).expect("root has a home");
        assert!(root.is_absolute() && root.is_dir(), "{}", root.display());
        assert_eq!(unix::home_of(u32::MAX - 7), None);
    }
}
