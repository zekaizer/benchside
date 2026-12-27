//! What stays from one run to the next, in one JSON file of the user. Several
//! processes share it, so each writes only what it changed.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use device::{PictureSettings, Unit};
use ipc::{PictureChange, Sharpness};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::files;
use crate::owner::{changed, picture_of};

/// Changes are written once none came for this long.
const QUIET: Duration = Duration::from_millis(500);

/// What a setting is for.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    App,
    /// The device with this serial number.
    Device(&'a str),
}

impl Scope<'_> {
    /// Where its settings are in the file, from the outside in.
    fn path(&self) -> Vec<&str> {
        match self {
            Scope::App => vec!["app"],
            Scope::Device(serial) => vec!["devices", serial],
        }
    }
}

/// The settings of this process. Clones are the same ones.
#[derive(Clone)]
pub struct Settings {
    kept: Arc<Mutex<Kept>>,
    notes: Sender<Note>,
}

struct Kept {
    /// With every change of this process.
    now: Value,
    /// The changes that are not in the file yet.
    unsaved: Value,
}

enum Note {
    Changed,
    Close,
}

impl Settings {
    /// The fields of `T` in `scope`, with their default if there is none.
    pub fn get<T: DeserializeOwned + Default>(&self, scope: Scope) -> T {
        let kept = self.kept.lock().unwrap();
        let path = scope.path();
        let found = path.iter().try_fold(&kept.now, |at, name| at.get(name));
        found
            .and_then(|v| T::deserialize(v).ok())
            .unwrap_or_default()
    }

    /// Change the fields of `T` in `scope` that differ, and soon save them.
    pub fn set<T: Serialize + DeserializeOwned + Default>(&self, scope: Scope, new: &T) {
        let fields = |settings: &T| match serde_json::to_value(settings) {
            Ok(Value::Object(fields)) => fields,
            other => panic!("settings are a struct with named fields, not {other:?}"),
        };
        let old = fields(&self.get(scope));
        let mut changed = fields(new);
        changed.retain(|name, value| old.get(name) != Some(value));
        if changed.is_empty() {
            return;
        }
        let path = scope.path().into_iter().rev();
        let changes = path.fold(Value::Object(changed), |inner, name| json!({ name: inner }));
        let mut kept = self.kept.lock().unwrap();
        merge(&mut kept.now, &changes);
        merge(&mut kept.unsaved, &changes);
        drop(kept);
        let _ = self.notes.send(Note::Changed);
    }
}

/// Writes the changes of its [`Settings`]. Dropping it writes the last ones.
pub struct Keeper {
    settings: Settings,
    thread: Option<JoinHandle<()>>,
}

impl Keeper {
    /// The settings of this user.
    pub fn open() -> Keeper {
        let path = path();
        if path.is_none() {
            tracing::warn!(target: "app", "no home directory, so settings are not kept");
        }
        Keeper::at(path)
    }

    /// Without a `path` nothing is read or written.
    pub fn at(path: Option<PathBuf>) -> Keeper {
        let now = path.as_deref().map_or_else(
            || json!({}),
            |path| {
                files::as_user(|| read(path)).unwrap_or_else(|error| {
                    tracing::warn!(target: "app", path = %path.display(), %error, "cannot read the settings");
                    json!({})
                })
            },
        );
        let kept = Arc::new(Mutex::new(Kept {
            now,
            unsaved: json!({}),
        }));
        let (notes, inbox) = mpsc::channel();
        let saved = kept.clone();
        let thread = thread::Builder::new()
            .name("settings".into())
            .spawn(move || keep(&saved, path.as_deref(), &inbox))
            .expect("spawn the settings thread");
        Keeper {
            settings: Settings { kept, notes },
            thread: Some(thread),
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings.clone()
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        let _ = self.settings.notes.send(Note::Close);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn keep(kept: &Mutex<Kept>, path: Option<&Path>, inbox: &Receiver<Note>) {
    let mut open = true;
    while open {
        open = matches!(inbox.recv(), Ok(Note::Changed));
        while open {
            match inbox.recv_timeout(QUIET) {
                Ok(Note::Changed) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Ok(Note::Close) | Err(RecvTimeoutError::Disconnected) => open = false,
            }
        }
        if let Some(path) = path
            && let Err(error) = save(kept, path)
        {
            tracing::warn!(target: "app", path = %path.display(), %error, "cannot save the settings");
        }
    }
}

/// Bring the changes into the file. After a failure they are still unsaved.
fn save(kept: &Mutex<Kept>, path: &Path) -> io::Result<()> {
    // Not under the lock: writing can take long, and the window waits for it.
    let changes = std::mem::replace(&mut kept.lock().unwrap().unsaved, json!({}));
    if changes == json!({}) {
        return Ok(());
    }
    let saved = files::as_user(|| {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        // Or two processes at once would each write without the changes of the
        // other. Not every file system has locks: there it is saved without.
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"));
        let _held = lock.and_then(|file| file.lock().map(|()| file));
        let mut settings = read(path)?;
        merge(&mut settings, &changes);
        write(path, &settings)
    });
    if saved.is_err() {
        let unsaved = &mut kept.lock().unwrap().unsaved;
        let newer = std::mem::replace(unsaved, changes);
        merge(unsaved, &newer);
    }
    saved
}

/// Put `changes` over `into`, object by object.
fn merge(into: &mut Value, changes: &Value) {
    match (into, changes) {
        (Value::Object(into), Value::Object(changes)) => {
            for (name, change) in changes {
                merge(into.entry(name).or_insert(Value::Null), change);
            }
        }
        (into, changes) => *into = changes.clone(),
    }
}

/// Empty if there is no file, or none that can be used: that one is kept
/// under another name.
fn read(path: &Path) -> io::Result<Value> {
    let text = match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        text => text?,
    };
    if let Ok(settings @ Value::Object(_)) = serde_json::from_slice(&text) {
        return Ok(settings);
    }
    let aside = path.with_extension("broken.json");
    fs::rename(path, &aside)?;
    tracing::warn!(target: "app", kept = %aside.display(), "the settings cannot be used");
    Ok(json!({}))
}

/// Replaces the file at once, so that no reader sees half of it.
fn write(path: &Path, settings: &Value) -> io::Result<()> {
    let new = path.with_extension(format!("{}.new", std::process::id()));
    match fs::remove_file(&new) {
        // Left behind by a process that was killed.
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = File::create_new(&new).and_then(|file| {
        let mut file = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut file, settings)?;
        writeln!(file)?;
        // Or after a power failure the file could be empty.
        file.into_inner()?.sync_all()?;
        fs::rename(&new, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

fn path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let directory = files::home()?.join("Library/Application Support/Benchside");
    #[cfg(windows)]
    let directory = PathBuf::from(std::env::var_os("APPDATA")?).join("Benchside");
    #[cfg(not(any(target_os = "macos", windows)))]
    let directory = {
        let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let set = set.filter(|p| p.is_absolute());
        set.or_else(|| Some(files::home()?.join(".config")))?
            .join("benchside")
    };
    Some(directory.join("settings.json"))
}

/// For a field: its default if this version does not know the value, so that
/// the others still count.
pub fn lenient<'de, D, T>(field: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(field)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// Of a device.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct DevicePicture {
    #[serde(deserialize_with = "lenient")]
    picture: Changes,
}

/// What the person changed in the picture. `None`: as in
/// [`PictureSettings::UNCHANGED`].
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Changes {
    #[serde(deserialize_with = "lenient")]
    brightness: Option<i8>,
    #[serde(deserialize_with = "lenient")]
    contrast: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    saturation: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    hue: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    sharpness: Option<Sharpness>,
    #[serde(deserialize_with = "lenient")]
    colour_processing: Option<bool>,
}

impl Changes {
    fn of(settings: PictureSettings) -> Changes {
        fn change<T: PartialEq>(new: T, base: T) -> Option<T> {
            (new != base).then_some(new)
        }
        let new = picture_of(settings);
        let base = picture_of(PictureSettings::UNCHANGED);
        Changes {
            brightness: change(new.brightness, base.brightness),
            contrast: change(new.contrast, base.contrast),
            saturation: change(new.saturation, base.saturation),
            hue: change(new.hue, base.hue),
            sharpness: change(new.sharpness, base.sharpness),
            colour_processing: change(new.colour_processing, base.colour_processing),
        }
    }

    fn applied(self) -> PictureSettings {
        let change = PictureChange {
            reset: true,
            brightness: self.brightness,
            contrast: self.contrast,
            saturation: self.saturation,
            hue: self.hue,
            sharpness: self.sharpness,
            colour_processing: self.colour_processing,
        };
        changed(PictureSettings::UNCHANGED, change)
    }
}

impl device::Memory for Settings {
    fn recall(&self, unit: &Unit) -> Option<PictureSettings> {
        let serial = unit.serial.as_deref()?;
        let DevicePicture { picture } = self.get(Scope::Device(serial));
        Some(picture.applied())
    }

    fn keep(&self, unit: &Unit, settings: &PictureSettings) {
        if let Some(serial) = &unit.serial {
            let picture = Changes::of(*settings);
            self.set(Scope::Device(serial), &DevicePicture { picture });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use device::Memory;

    use super::*;

    /// A directory that is removed with what is in it.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Place {
            let name = format!("benchside-settings-{name}-{}", std::process::id());
            Place(std::env::temp_dir().join(name))
        }

        /// In a directory that is not there yet.
        fn file(&self) -> PathBuf {
            self.0.join("inner/settings.json")
        }

        fn write(&self, text: &str) {
            fs::create_dir_all(self.file().parent().unwrap()).unwrap();
            fs::write(self.file(), text).unwrap();
        }

        fn read(&self) -> Value {
            serde_json::from_slice(&fs::read(self.file()).unwrap()).unwrap()
        }

        fn open(&self) -> Keeper {
            Keeper::at(Some(self.file()))
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.file().parent().unwrap()).unwrap();
            let mut names: Vec<_> = entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Size {
        #[default]
        Fit,
        Double,
    }

    #[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Look {
        #[serde(deserialize_with = "lenient")]
        size: Size,
        #[serde(deserialize_with = "lenient")]
        dark: bool,
    }

    const DARK: Look = Look {
        size: Size::Fit,
        dark: true,
    };
    const DOUBLE: Look = Look {
        size: Size::Double,
        dark: false,
    };

    #[test]
    fn what_was_set_is_there_in_the_next_run() {
        let place = Place::new("next");
        let keeper = place.open();
        let settings = keeper.settings();
        assert_eq!(settings.get::<Look>(Scope::App), Look::default());
        settings.set(Scope::App, &DARK);
        settings.set(Scope::Device("A/1"), &DOUBLE);
        assert_eq!(settings.get::<Look>(Scope::App), DARK);
        drop(keeper);
        let settings = place.open().settings();
        assert_eq!(settings.get::<Look>(Scope::App), DARK);
        assert_eq!(settings.get::<Look>(Scope::Device("A/1")), DOUBLE);
        assert_eq!(settings.get::<Look>(Scope::Device("B")), Look::default());
        assert_eq!(place.names(), ["settings.json", "settings.lock"]);
    }

    #[test]
    fn the_last_changes_are_written_without_a_wait() {
        let place = Place::new("last");
        // A disk can take longer than the wait, but not each time.
        let soon = [&DARK, &DOUBLE].into_iter().cycle().take(10).any(|look| {
            let keeper = place.open();
            keeper.settings().set(Scope::App, look);
            let begun = Instant::now();
            drop(keeper);
            begun.elapsed() < QUIET
        });
        assert!(soon);
    }

    #[test]
    fn a_change_is_written_soon() {
        let place = Place::new("soon");
        let keeper = place.open();
        keeper.settings().set(Scope::App, &DARK);
        // The disk of a busy computer can take many seconds for it.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !place.file().exists() {
            assert!(Instant::now() < deadline, "nothing was written");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(place.read(), json!({"app": {"dark": true}}));
    }

    #[test]
    fn nothing_is_written_without_a_change() {
        let place = Place::new("same");
        let keeper = place.open();
        keeper.settings().set(Scope::App, &Look::default());
        drop(keeper);
        assert!(!place.0.exists());
    }

    #[test]
    fn two_processes_do_not_undo_each_other() {
        let place = Place::new("two");
        let (one, other) = (place.open(), place.open());
        one.settings().set(Scope::App, &DARK);
        one.settings().set(Scope::Device("A"), &DARK);
        drop(one);
        // It still has the app as it was.
        other.settings().set(Scope::App, &DOUBLE);
        other.settings().set(Scope::Device("B"), &DOUBLE);
        drop(other);
        let expected = json!({
            "app": {"dark": true, "size": "double"},
            "devices": {"A": {"dark": true}, "B": {"size": "double"}},
        });
        assert_eq!(place.read(), expected);
    }

    #[test]
    fn what_another_process_saves_meanwhile_stays() {
        let place = Place::new("meanwhile");
        place.write("{}");
        // The other one has read the file and is about to write it.
        let other = File::create(place.file().with_extension("lock")).unwrap();
        other.lock().unwrap();
        let keeper = place.open();
        keeper.settings().set(Scope::App, &DARK);
        let closing = thread::spawn(move || drop(keeper));
        thread::sleep(Duration::from_millis(200));
        place.write(r#"{"devices": {"A": {"dark": true}}}"#);
        drop(other);
        closing.join().unwrap();
        let both = json!({"app": {"dark": true}, "devices": {"A": {"dark": true}}});
        assert_eq!(place.read(), both);
    }

    #[test]
    fn settings_are_saved_where_nothing_can_be_locked() {
        let place = Place::new("lockless");
        fs::create_dir_all(place.file().with_extension("lock")).unwrap();
        let keeper = place.open();
        keeper.settings().set(Scope::App, &DARK);
        drop(keeper);
        assert_eq!(place.read(), json!({"app": {"dark": true}}));
    }

    #[test]
    fn what_this_version_does_not_know_stays_and_hides_nothing() {
        let place = Place::new("newer");
        place.write(r#"{"app": {"size": "triple", "dark": true, "new": 1}, "more": [2]}"#);
        let keeper = place.open();
        assert_eq!(keeper.settings().get::<Look>(Scope::App), DARK);
        let light = Look::default();
        keeper.settings().set(Scope::App, &light);
        drop(keeper);
        let expected = json!({
            "app": {"size": "triple", "dark": false, "new": 1},
            "more": [2],
        });
        assert_eq!(place.read(), expected);
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let place = Place::new("broken");
        for broken in ["{\"app\": {\"da", "[1]", ""] {
            place.write(broken);
            let keeper = place.open();
            assert_eq!(keeper.settings().get::<Look>(Scope::App), Look::default());
            keeper.settings().set(Scope::App, &DARK);
            drop(keeper);
            assert_eq!(place.read(), json!({"app": {"dark": true}}));
            let names = ["settings.broken.json", "settings.json", "settings.lock"];
            assert_eq!(place.names(), names);
            let aside = place.file().with_file_name("settings.broken.json");
            assert_eq!(fs::read_to_string(aside).unwrap(), broken);
        }
    }

    #[test]
    fn a_change_that_could_not_be_saved_is_saved_with_the_next() {
        let place = Place::new("later");
        // Where the directory has to be.
        fs::create_dir_all(&place.0).unwrap();
        let obstacle = place.file().parent().unwrap().to_owned();
        fs::write(&obstacle, "").unwrap();
        let kept = Mutex::new(Kept {
            now: json!({}),
            unsaved: json!({"app": {"dark": true}}),
        });
        assert!(save(&kept, &place.file()).is_err());
        fs::remove_file(&obstacle).unwrap();
        merge(
            &mut kept.lock().unwrap().unsaved,
            &json!({"app": {"size": "double"}}),
        );
        save(&kept, &place.file()).unwrap();
        let expected = json!({"app": {"dark": true, "size": "double"}});
        assert_eq!(place.read(), expected);
        assert_eq!(kept.lock().unwrap().unsaved, json!({}));
    }

    fn unit(serial: Option<&str>) -> Unit {
        Unit {
            serial: serial.map(str::to_string),
            location: device::Location {
                bus: "01".into(),
                ports: vec![2],
            },
        }
    }

    #[test]
    fn the_picture_settings_of_a_device_are_found_by_its_serial_number() {
        let place = Place::new("picture");
        let keeper = place.open();
        let soft = PictureSettings {
            brightness: -5,
            sharpness: None,
            ..Default::default()
        };
        let settings = keeper.settings();
        settings.keep(&unit(Some("A")), &soft);
        settings.keep(&unit(None), &soft);
        drop(keeper);
        let keeper = place.open();
        let settings = keeper.settings();
        assert_eq!(settings.recall(&unit(Some("A"))), Some(soft));
        let unchanged = PictureSettings::UNCHANGED;
        assert_eq!(settings.recall(&unit(Some("B"))), Some(unchanged));
        assert_eq!(settings.recall(&unit(None)), None);
        let own = PictureSettings::default();
        settings.keep(&unit(Some("A")), &own);
        assert_eq!(settings.recall(&unit(Some("A"))), Some(own));
        settings.keep(&unit(Some("A")), &unchanged);
        assert_eq!(settings.recall(&unit(Some("A"))), Some(unchanged));
        drop(keeper);
        let none = json!({
            "brightness": null,
            "contrast": null,
            "saturation": null,
            "hue": null,
            "sharpness": null,
            "colour_processing": null,
        });
        assert_eq!(place.read(), json!({"devices": {"A": {"picture": none}}}));
    }

    #[test]
    fn only_what_was_changed_in_the_picture_is_kept() {
        let place = Place::new("changes");
        place.write(r#"{"devices": {"A": {"picture": {"brightness": 3, "hue": "red"}}}}"#);
        let keeper = place.open();
        let settings = keeper.settings();
        let mut picture = PictureSettings {
            brightness: 3,
            ..PictureSettings::UNCHANGED
        };
        assert_eq!(settings.recall(&unit(Some("A"))), Some(picture));
        picture.brightness = 0;
        picture.sharpness = Some(122);
        settings.keep(&unit(Some("A")), &picture);
        assert_eq!(settings.recall(&unit(Some("A"))), Some(picture));
        drop(keeper);
        let kept = &place.read()["devices"]["A"]["picture"];
        assert_eq!(kept["sharpness"], json!({"strength": 122}));
        assert_eq!(kept["brightness"], Value::Null);
        assert_eq!(kept["contrast"], Value::Null);
    }
}
