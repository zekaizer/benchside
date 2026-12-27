//! Unix sockets in a directory that only its user can enter. It lies in `/tmp`
//! because the owner may be root and its clients are not, so that their
//! temporary directories differ.

use std::fs::{self, DirBuilder, File, Metadata};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, lchown};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use crate::Connection;

pub type Stream = UnixStream;

impl Connection for UnixStream {
    fn gone(&self) -> bool {
        let (mut byte, flags) = (0_u8, libc::MSG_PEEK | libc::MSG_DONTWAIT);
        let read = unsafe { libc::recv(self.as_raw_fd(), (&raw mut byte).cast(), 1, flags) };
        let waits = || {
            let kind = io::Error::last_os_error().kind();
            matches!(kind, io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
        };
        read == 0 || (read < 0 && !waits())
    }
}

/// The user whose processes may connect: under `sudo` the one who ran it.
pub fn user() -> u32 {
    let effective = unsafe { libc::geteuid() };
    let sudo = std::env::var("SUDO_UID").ok().and_then(|v| v.parse().ok());
    match (effective, sudo) {
        (0, Some(user)) => user,
        (user, _) => user,
    }
}

/// Where the owners of one user are found.
pub struct Place {
    directory: PathBuf,
    user: u32,
}

impl Place {
    pub fn of_user() -> io::Result<Place> {
        let user = user();
        Ok(Place {
            directory: PathBuf::from(format!("/tmp/benchside-{user}")),
            user,
        })
    }

    #[cfg(test)]
    pub fn for_test(name: &str) -> Place {
        let directory = format!("benchside-test-{name}-{}", std::process::id());
        Place {
            directory: std::env::temp_dir().join(directory),
            user: unsafe { libc::geteuid() },
        }
    }

    pub fn listen(&self) -> io::Result<Listener> {
        match DirBuilder::new().mode(0o700).create(&self.directory) {
            Ok(()) => lchown(&self.directory, Some(self.user), None)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        self.check()?;
        // Or another one that starts would remove the same socket, or ours before
        // it listens. Not every file system has locks: there it goes without.
        let directory = File::open(&self.directory)?;
        let _ = directory.lock();
        for path in self.sockets()? {
            // Left behind by an owner that was killed.
            if let Err(e) = UnixStream::connect(&path)
                && e.kind() == io::ErrorKind::ConnectionRefused
            {
                fs::remove_file(&path)?;
            }
        }
        let name = format!("{}.sock", std::process::id());
        let path = self.directory.join(name);
        let socket = UnixListener::bind(&path)?;
        // Connecting needs the right to write.
        lchown(&path, Some(self.user), None)?;
        Ok(Listener { socket, path })
    }

    /// Also what owners left behind that were killed: those refuse.
    pub fn owners(&self) -> io::Result<Vec<Address>> {
        match self.check() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            checked => checked?,
        }
        let address = |path: PathBuf| {
            let process = path.file_stem()?.to_str()?.parse().ok()?;
            Some(Address { process, path })
        };
        Ok(self.sockets()?.into_iter().filter_map(address).collect())
    }

    fn sockets(&self) -> io::Result<Vec<PathBuf>> {
        let mut paths = fs::read_dir(&self.directory)?
            .map(|entry| Ok(entry?.path()))
            .collect::<io::Result<Vec<_>>>()?;
        paths.retain(|p| p.extension().is_some_and(|e| e == "sock"));
        paths.sort();
        Ok(paths)
    }

    /// Anyone can make a directory in `/tmp`: one of somebody else could hold
    /// sockets that only pretend to be owners.
    fn check(&self) -> io::Result<()> {
        if private(&fs::symlink_metadata(&self.directory)?, self.user) {
            return Ok(());
        }
        let why = format!(
            "{} does not belong to this user alone",
            self.directory.display()
        );
        Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
    }
}

/// Whether it is a directory that only `user` can use.
fn private(directory: &Metadata, user: u32) -> bool {
    directory.is_dir() && directory.uid() == user && directory.permissions().mode() & 0o077 == 0
}

/// Where the owner with this process listens.
#[derive(Debug)]
pub struct Address {
    pub process: u32,
    path: PathBuf,
}

impl Address {
    /// Waits as long as the owner is there and takes nobody.
    pub fn connect(&self) -> io::Result<Stream> {
        UnixStream::connect(&self.path)
    }
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    pub fn accept(&self) -> io::Result<Stream> {
        self.socket.accept().map(|(stream, _)| stream)
    }

    pub fn connect(&self) -> io::Result<Stream> {
        UnixStream::connect(&self.path)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Removes the directory of a test once it is empty.
#[cfg(test)]
impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::Error;
    use crate::local::tests::Numbered;
    use crate::local::{Server, greet};

    #[test]
    fn a_directory_open_to_others_is_not_used() {
        let place = Place::for_test("open");
        DirBuilder::new().create(&place.directory).unwrap();
        fs::set_permissions(&place.directory, fs::Permissions::from_mode(0o755)).unwrap();
        let refused = io::ErrorKind::PermissionDenied;
        assert_eq!(place.owners().unwrap_err().kind(), refused);
        assert_eq!(place.listen().map(|_| ()).unwrap_err().kind(), refused);
    }

    #[test]
    fn a_link_to_a_directory_is_not_used() {
        let (real, place) = (Place::for_test("real"), Place::for_test("link"));
        DirBuilder::new()
            .mode(0o700)
            .create(&real.directory)
            .unwrap();
        std::os::unix::fs::symlink(&real.directory, &place.directory).unwrap();
        let result = place.listen().map(|_| ());
        fs::remove_file(&place.directory).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_socket_without_an_owner_is_cleared_away() {
        let place = Place::for_test("stale");
        DirBuilder::new()
            .mode(0o700)
            .create(&place.directory)
            .unwrap();
        let stale = place.directory.join("1.sock");
        drop(UnixListener::bind(&stale).unwrap());
        assert!(place.owners().unwrap()[0].connect().is_err());
        let listener = place.listen().unwrap();
        assert!(!stale.exists());
        let owners = place.owners().unwrap();
        assert_eq!(owners[0].process, std::process::id());
        assert!(owners.len() == 1 && owners[0].connect().is_ok());
        drop(listener);
        assert_eq!(place.sockets().unwrap(), [] as [PathBuf; 0]);
    }

    #[test]
    fn owners_that_start_at_once_clear_away_the_same_sockets() {
        let place = Place::for_test("at-once");
        drop(place.listen().unwrap());
        for _ in 0..20 {
            for process in 1..=30 {
                let stale = place.directory.join(format!("{process}.sock"));
                drop(UnixListener::bind(stale).unwrap());
            }
            let start = Barrier::new(2);
            let listen = || {
                start.wait();
                place.listen().map(drop).map_err(|e| e.kind())
            };
            let ended = thread::scope(|s| {
                let both = [s.spawn(listen), s.spawn(listen)];
                both.map(|t| t.join().unwrap())
            });
            // In one process both have the same name.
            let fine = [Ok(()), Err(io::ErrorKind::AddrInUse)];
            assert!(ended.iter().all(|e| fine.contains(e)), "{ended:?}");
        }
    }

    #[test]
    fn once_the_owner_looked_for_has_answered_the_others_get_little_time() {
        let place = Place::for_test("others");
        let _server = Server::at(&place, Arc::new(Numbered(5))).unwrap();
        // As if of another process, which hangs.
        let path = place.directory.join("1.sock");
        let _hangs = UnixListener::bind(&path).unwrap();
        let begun = Instant::now();
        let answers = greet(&place, Duration::from_secs(3), |a| a.pid == 5).unwrap();
        let answers: Vec<_> = answers.map(|a| a.map(|c| c.about().pid)).collect();
        let took = begun.elapsed();
        fs::remove_file(&path).unwrap();
        assert!(
            matches!(answers[..], [Ok(5), Err(Error::Silent { process: 1 })]),
            "{answers:?}"
        );
        assert!(took < Duration::from_secs(2), "{took:?}");
    }
}
