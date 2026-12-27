//! Installs the models for reading text (ADR 0006).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use ocr::{FILES, File};
use sha2::{Digest, Sha256};

use crate::args::Ocr;
use crate::files;

pub fn folder() -> Result<PathBuf, String> {
    let found = || {
        #[cfg(target_os = "macos")]
        let directory = files::home()?.join("Library/Application Support/Benchside");
        // Not the folder that goes with the user to other computers.
        #[cfg(windows)]
        let directory = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Benchside");
        #[cfg(not(any(target_os = "macos", windows)))]
        let directory = {
            let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
            let set = set.filter(|p| p.is_absolute());
            set.or_else(|| Some(files::home()?.join(".local/share")))?
                .join("benchside")
        };
        Some(directory.join("models"))
    };
    found().ok_or_else(|| "cannot tell where the files of the user are".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Yes,
    /// Some are missing, or have another size.
    Partly,
    No,
}

/// By the sizes of the files: only `ocr install` and [`ocr`] read them.
pub fn installed(folder: &Path) -> Installed {
    let sizes = FILES.map(|f| {
        fs::metadata(folder.join(f.name))
            .map(|about| about.len())
            .ok()
    });
    let right = |(size, file): (&Option<u64>, &File)| *size == Some(file.size);
    match sizes.iter().flatten().count() {
        0 => Installed::No,
        _ if sizes.iter().zip(&FILES).all(right) => Installed::Yes,
        _ => Installed::Partly,
    }
}

/// Bytes of all models.
pub fn bytes() -> u64 {
    FILES.iter().map(|f| f.size).sum()
}

/// For the help.
pub fn addresses() -> String {
    let line = |f: &File| format!("  {}", f.address);
    let lines: Vec<_> = FILES.iter().map(line).collect();
    format!(
        "It downloads {} from these addresses:\n{}",
        size(bytes()),
        lines.join("\n")
    )
}

fn size(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

pub fn carry_out(change: Ocr) -> Result<(), String> {
    let folder = folder()?;
    match change {
        Ocr::Install { from: None } => {
            install(&FILES, &folder, |file| {
                eprintln!("downloading {} ({})", file.name, size(file.size));
                download(file)
            })?;
        }
        Ocr::Install { from: Some(from) } => {
            let given = given(&from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
            install(&FILES, &folder, |file| pick(file, &given))?;
        }
        Ocr::Remove => return remove(&FILES, &folder),
    }
    println!("{}", folder.display());
    Ok(())
}

/// Put those of `files` into `folder` that are not there, as `get` gives them. One that
/// is not what it should be is never there.
fn install(
    files: &[File],
    folder: &Path,
    mut get: impl FnMut(&File) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    for file in files {
        let path = folder.join(file.name);
        if files::as_user(|| fs::read(&path)).is_ok_and(|bytes| is(&bytes, file)) {
            continue;
        }
        let bytes = get(file)?;
        if !is(&bytes, file) {
            return Err(format!(
                "what came for {} is something else, and was not installed",
                file.name
            ));
        }
        let written = files::as_user(|| write(&path, &bytes));
        written.map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// All of it or nothing.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_added_extension(format!("{}.new", std::process::id()));
    let written = fs::File::create_new(&new)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&new, path));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

fn is(bytes: &[u8], file: &File) -> bool {
    let digest = Sha256::digest(bytes);
    let digits: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    digits == file.sha256
}

/// The file at `path`, or all in that folder.
fn given(path: &Path) -> io::Result<Vec<PathBuf>> {
    if !path.is_dir() {
        return Ok(vec![path.to_owned()]);
    }
    let entries = fs::read_dir(path)?.map(|entry| Ok(entry?.path()));
    entries.collect()
}

/// The one of `given` with the content of `file`, whatever its name is.
fn pick(file: &File, given: &[PathBuf]) -> Result<Vec<u8>, String> {
    let as_large = |path: &&PathBuf| {
        fs::metadata(path).is_ok_and(|about| about.is_file() && about.len() == file.size)
    };
    let mut contents = given.iter().filter(as_large).map(fs::read);
    let found = contents.find_map(|content| content.ok().filter(|bytes| is(bytes, file)));
    found.ok_or_else(|| format!("{} is missing: it is at {}", file.name, file.address))
}

/// With the `curl` of the system, which knows its proxies and certificates.
fn download(file: &File) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()))
        .join("System32\\curl.exe");
    #[cfg(not(windows))]
    let program = "curl";
    let mut curl = Command::new(program);
    curl.args(["--fail", "--location", "--silent", "--show-error"])
        // Or what the user's .curlrc has for the end of an answer comes with the file.
        .args(["--write-out", ""])
        .args(["--proto", "=https", "--connect-timeout", "30"])
        // Gives up after a minute in which next to nothing came.
        .args(["--speed-limit", "100", "--speed-time", "60"])
        .arg(file.address);
    let failed = |why: &str| {
        format!(
            "cannot download {}: {why}. Without a network, take the files with --from; \
             `benchside ocr install --help` has the addresses",
            file.address
        )
    };
    let done = curl.output().map_err(|e| failed(&format!("curl: {e}")))?;
    match done.status.success() {
        true => Ok(done.stdout),
        false => Err(failed(String::from_utf8_lossy(&done.stderr).trim())),
    }
}

/// Delete those of `files` that are in `folder`, and the folder if nothing else is in it.
fn remove(files: &[File], folder: &Path) -> Result<(), String> {
    for file in files {
        let path = folder.join(file.name);
        match files::as_user(|| fs::remove_file(&path)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(format!("cannot delete {}: {e}", path.display()));
            }
            _ => {}
        }
    }
    // It stays if something else is in it.
    let _ = files::as_user(|| fs::remove_dir(folder));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: File = File {
        name: "a.onnx",
        address: "https://example.com/a",
        size: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    const B: File = File {
        name: "b.yml",
        address: "https://example.com/b",
        size: 1,
        sha256: "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d",
    };

    /// A folder of its own for every test, deleted at its end.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Place {
            let name = format!("benchside-models-{name}-{}", std::process::id());
            let place = Place(std::env::temp_dir().join(name));
            fs::create_dir(&place.0).unwrap();
            place
        }

        fn models(&self) -> PathBuf {
            self.0.join("data/models")
        }

        fn content(&self, name: &str) -> Option<Vec<u8>> {
            fs::read(self.models().join(name)).ok()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn right(file: &File) -> Result<Vec<u8>, String> {
        Ok(if *file == A {
            b"abc".into()
        } else {
            b"b".into()
        })
    }

    #[test]
    fn what_is_installed_is_not_fetched_again() {
        let place = Place::new("again");
        install(&[A, B], &place.models(), right).unwrap();
        assert_eq!(place.content(A.name), Some(b"abc".into()));
        assert_eq!(place.content(B.name), Some(b"b".into()));
        fs::write(place.models().join(B.name), "x").unwrap();
        let mut fetched = Vec::new();
        let get = |file: &File| {
            fetched.push(file.name);
            right(file)
        };
        install(&[A, B], &place.models(), get).unwrap();
        assert_eq!(fetched, [B.name], "which was broken");
        assert_eq!(place.content(B.name), Some(b"b".into()));
        assert_eq!(fs::read_dir(place.models()).unwrap().count(), 2);
    }

    #[test]
    fn other_content_is_never_installed() {
        let place = Place::new("other");
        let error = install(&[A], &place.models(), |_| Ok(b"abd".into())).unwrap_err();
        assert!(error.contains(A.name), "{error}");
        assert_eq!(place.content(A.name), None);
        assert!(install(&[A], &place.models(), |_| Err("no network".into())).is_err());
    }

    #[test]
    fn a_given_file_is_known_by_its_content() {
        let place = Place::new("given");
        for (name, content) in [
            ("inference.onnx", "abc"),
            ("inference (1).yml", "b"),
            ("c", "c"),
        ] {
            fs::write(place.0.join(name), content).unwrap();
        }
        fs::create_dir(place.0.join("folder")).unwrap();
        let all = given(&place.0).unwrap();
        assert_eq!(pick(&A, &all), Ok(b"abc".into()));
        assert_eq!(pick(&B, &all), Ok(b"b".into()));
        let one = given(&place.0.join("inference.onnx")).unwrap();
        assert_eq!(pick(&A, &one), Ok(b"abc".into()));
        let error = pick(&B, &one).unwrap_err();
        assert!(error.contains(B.address), "{error}");
    }

    #[test]
    fn only_the_models_are_removed() {
        let place = Place::new("remove");
        remove(&[A, B], &place.models()).expect("nothing is there");
        install(&[A, B], &place.models(), right).unwrap();
        let other = place.models().join("note.txt");
        fs::write(&other, "mine").unwrap();
        remove(&[A, B], &place.models()).unwrap();
        assert_eq!(place.content(A.name), None);
        assert!(other.exists());
        fs::remove_file(&other).unwrap();
        install(&[A], &place.models(), right).unwrap();
        remove(&[A, B], &place.models()).unwrap();
        assert!(!place.models().exists());
    }

    #[test]
    fn what_is_installed_is_told_by_the_sizes() {
        let place = Place::new("sizes");
        let folder = place.models();
        assert_eq!(installed(&folder), Installed::No);
        fs::create_dir_all(&folder).unwrap();
        for file in FILES {
            assert_ne!(installed(&folder), Installed::Yes);
            // No bytes are written, so it takes no room.
            let made = fs::File::create(folder.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        assert_eq!(installed(&folder), Installed::Yes);
        fs::write(folder.join(FILES[0].name), "cut off").unwrap();
        assert_eq!(installed(&folder), Installed::Partly);
        fs::remove_file(folder.join(FILES[1].name)).unwrap();
        assert_eq!(installed(&folder), Installed::Partly);
    }

    #[test]
    fn the_help_has_every_address() {
        let help = addresses();
        assert!(FILES.iter().all(|f| help.contains(f.address)), "{help}");
        assert!(help.contains("50.2 MB"), "{help}");
    }
}
