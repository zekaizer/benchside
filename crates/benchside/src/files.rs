//! Files of the user. Under `sudo` that is the one who ran it, not root.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub use unix::{as_user, home, pictures, show};
#[cfg(windows)]
pub use windows::{as_user, home, pictures, show};

/// Write `data` to a new file in `directory`: to `name`, or with a number behind
/// it if that is there. A failure leaves no file.
pub fn add(directory: &Path, name: &str, extension: &str, data: &[u8]) -> io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let path = directory.join(match number {
            1 => format!("{name}.{extension}"),
            n => format!("{name}-{n}.{extension}"),
        });
        match File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            file => {
                let written = file?.write_all(data);
                if written.is_err() {
                    let _ = fs::remove_file(&path);
                }
                return written.map(|()| path);
            }
        }
    }
}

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

    /// There is no `sudo`: this process has the rights of the user.
    pub fn as_user<T>(work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        work()
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::{CStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::CommandExt;
    use std::panic::resume_unwind;
    use std::process::Command;
    use std::{ptr, thread};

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
        Some(entry_of(user)?.home)
    }

    /// A user as the system knows it.
    struct Entry {
        #[cfg(target_os = "linux")]
        name: std::ffi::CString,
        group: u32,
        home: PathBuf,
    }

    fn entry_of(user: u32) -> Option<Entry> {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut text = vec![0; 16 * 1024];
        let mut found = ptr::null_mut();
        unsafe { libc::getpwuid_r(user, &mut entry, text.as_mut_ptr(), text.len(), &mut found) };
        if found.is_null() {
            return None;
        }
        // SAFETY: the strings of `entry` point into `text`, which is still there.
        let copy = |string| unsafe { CStr::from_ptr(string) }.to_owned();
        Some(Entry {
            #[cfg(target_os = "linux")]
            name: copy(entry.pw_name),
            group: entry.pw_gid,
            home: OsString::from_vec(copy(entry.pw_dir).into_bytes()).into(),
        })
    }

    /// The folder for pictures.
    pub fn pictures() -> Option<PathBuf> {
        let home = home()?;
        #[cfg(not(target_os = "macos"))]
        if let Ok(text) = as_user(|| std::fs::read_to_string(home.join(".config/user-dirs.dirs")))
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
        if let Some((user, entry)) = behind_sudo().and_then(|u| Some((u, entry_of(u)?))) {
            command.uid(user).gid(entry.group).env("HOME", entry.home);
        }
        let status = command.status()?;
        match status.success() {
            true => Ok(()),
            false => Err(io::Error::other(status.to_string())),
        }
    }

    /// Do `work` with the rights of the user. In folders that the user can
    /// change, root would follow a link to where the user can not write.
    pub fn as_user<T: Send>(work: impl FnOnce() -> io::Result<T> + Send) -> io::Result<T> {
        let Some(user) = behind_sudo() else {
            return work();
        };
        let entry = entry_of(user).ok_or_else(|| io::Error::other("unknown user"))?;
        // These are rights of a thread, so they end with this one.
        let done = thread::scope(|scope| {
            let work = scope.spawn(|| {
                take_rights(user, &entry)?;
                work()
            });
            work.join()
        });
        done.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// Give the calling thread the rights of `user` over files, for good.
    #[cfg(target_os = "linux")]
    fn take_rights(user: u32, entry: &Entry) -> io::Result<()> {
        let mut groups = vec![0; 1 << 16];
        let mut count = groups.len() as i32;
        let (name, group) = (entry.name.as_ptr(), entry.group);
        // SAFETY: `count` is the length of `groups`.
        let set = unsafe {
            libc::getgrouplist(name, group, groups.as_mut_ptr(), &mut count);
            // `libc::setgroups` would change all threads.
            libc::syscall(libc::SYS_setgroups, count as usize, groups.as_ptr())
        };
        if set != 0 {
            return Err(io::Error::last_os_error());
        }
        // They tell what was before, also if they fail: that is always so for -1.
        let now = unsafe {
            libc::setfsgid(group);
            libc::setfsuid(user);
            (libc::setfsuid(u32::MAX), libc::setfsgid(u32::MAX))
        };
        match now == (user as i32, group as i32) {
            true => Ok(()),
            false => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    /// Give the calling thread the rights of `user`, for good.
    #[cfg(target_os = "macos")]
    fn take_rights(user: u32, entry: &Entry) -> io::Result<()> {
        unsafe extern "C" {
            fn pthread_setugid_np(user: libc::uid_t, group: libc::gid_t) -> libc::c_int;
        }
        match unsafe { pthread_setugid_np(user, entry.group) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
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

    /// `sudo` tells who ran it: without it there is no user behind root.
    #[test]
    #[ignore = "needs sudo"]
    fn work_as_the_user_reaches_only_what_the_user_can() {
        use std::fs;
        use std::os::unix::fs::{MetadataExt, PermissionsExt, lchown, symlink};

        let user = ipc::local::user();
        assert_ne!(user, 0, "run with sudo");
        let place = PathBuf::from(format!("/tmp/benchside-rights-{}", std::process::id()));
        let (roots, own) = (place.join("root"), place.join("user"));
        fs::create_dir_all(&roots).unwrap();
        fs::create_dir(&own).unwrap();
        lchown(&own, Some(user), None).unwrap();
        symlink(&roots, own.join("link")).unwrap();
        let secret = place.join("secret");
        fs::write(&secret, "x").unwrap();
        // For the group of root too.
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o640)).unwrap();

        let through_link = unix::as_user(|| fs::write(own.join("link/file"), "x"));
        let read = unix::as_user(|| fs::read(&secret));
        let inside = own.join("a/b");
        let made = unix::as_user(|| {
            fs::create_dir_all(&inside)?;
            fs::write(inside.join("file"), "x")
        });
        let owners = ["a", "a/b", "a/b/file"].map(|p| fs::metadata(own.join(p)).unwrap().uid());
        let still_root = fs::write(roots.join("file"), "x");
        fs::remove_dir_all(&place).unwrap();
        let refused = Err(io::ErrorKind::PermissionDenied);
        assert_eq!(through_link.map_err(|e| e.kind()), refused);
        assert_eq!(read.map(drop).map_err(|e| e.kind()), refused);
        made.unwrap();
        assert_eq!(owners, [user; 3]);
        still_root.unwrap();
    }

    #[test]
    fn the_home_of_a_user_is_found_without_the_environment() {
        let root = unix::home_of(0).expect("root has a home");
        assert!(root.is_absolute() && root.is_dir(), "{}", root.display());
        assert_eq!(unix::home_of(u32::MAX - 7), None);
    }
}
