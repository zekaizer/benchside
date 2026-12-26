//! Saves the target's picture as a file, or copies it to the clipboard.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use arboard::{Clipboard, ImageData};
use device::Notify;
use device::bars::Area;
use device::picture::Picture;

use crate::files;
use crate::owner::newest;
use crate::screen::Image;

/// How long the bar tells about it.
const SHOWN: Duration = Duration::from_secs(6);

/// How the last one went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Copied,
    Saved(PathBuf),
    /// Why not.
    NotCopied(String),
    /// Why not.
    NotSaved(String),
}

pub struct Shots {
    directory: Option<PathBuf>,
    /// On Linux what was copied is gone once this is dropped.
    clipboard: Arc<Mutex<Option<Clipboard>>>,
    /// The one that is being kept.
    work: Option<Receiver<News>>,
    last: Option<(Instant, News)>,
    repaint: Notify,
}

impl Shots {
    /// They go to `directory`, which is made if it is missing.
    pub fn new(directory: Option<PathBuf>, repaint: Notify) -> Shots {
        Shots {
            directory,
            clipboard: Arc::default(),
            work: None,
            last: None,
            repaint,
        }
    }

    /// Save `area` of the newest frame of the device with this serial number.
    /// Does nothing while another one is being kept.
    pub fn save(&mut self, picture: Arc<Picture>, area: Area, serial: Option<&str>) {
        let directory = self.directory.clone();
        let name = stem(serial, local_time());
        self.start(move || {
            let file = save(&picture, area, directory.as_deref(), &name);
            file.map_or_else(News::NotSaved, News::Saved)
        });
    }

    /// Copy `area` of the newest frame to the clipboard. Does nothing while
    /// another one is being kept.
    pub fn copy(&mut self, picture: Arc<Picture>, area: Area) {
        let clipboard = self.clipboard.clone();
        self.start(move || {
            let copied = copy(&picture, area, &mut clipboard.lock().unwrap());
            copied.map_or_else(News::NotCopied, |()| News::Copied)
        });
    }

    /// Copy `text` to the clipboard, or say why not, which `copy_text` of egui
    /// does not.
    pub fn copy_text(&self, text: String) -> Result<(), String> {
        let mut clipboard = self.clipboard.lock().unwrap();
        let copied = opened(&mut clipboard)?.set_text(text);
        copied.map_err(|e| e.to_string())
    }

    /// The window would stand still for the PNG and the disk.
    fn start(&mut self, keep: impl FnOnce() -> News + Send + 'static) {
        if self.work.is_some() {
            return;
        }
        let repaint = self.repaint.clone();
        let (done, work) = mpsc::channel();
        self.work = Some(work);
        thread::spawn(move || {
            let _ = done.send(keep());
            repaint();
        });
    }

    /// For a few seconds after it came.
    pub fn news(&mut self, now: Instant) -> Option<News> {
        match self.work.as_ref().map(Receiver::try_recv) {
            Some(Ok(news)) => {
                self.last = Some((now, news));
                self.work = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.work = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let (came, news) = self.last.as_ref()?;
        (now.duration_since(*came) < SHOWN).then(|| news.clone())
    }
}

fn cut(picture: &Picture, area: Area) -> Result<Image, String> {
    let frame = newest(picture, None)?;
    Ok(Image::cut(&frame.data, frame.width, area))
}

fn copy(picture: &Picture, area: Area, clipboard: &mut Option<Clipboard>) -> Result<(), String> {
    let image = cut(picture, area)?;
    let (width, height) = image.size();
    let data = ImageData {
        width: width as usize,
        height: height as usize,
        bytes: image.rgba().into(),
    };
    let copied = opened(clipboard)?.set_image(data);
    copied.map_err(|e| e.to_string())
}

fn opened(clipboard: &mut Option<Clipboard>) -> Result<&mut Clipboard, String> {
    match clipboard {
        Some(open) => Ok(open),
        None => Ok(clipboard.insert(Clipboard::new().map_err(|e| e.to_string())?)),
    }
}

fn save(
    picture: &Picture,
    area: Area,
    directory: Option<&Path>,
    name: &str,
) -> Result<PathBuf, String> {
    let directory = directory.ok_or("there is no folder for pictures")?;
    let png = cut(picture, area)?.png();
    let png = png.map_err(|e| e.to_string())?;
    files::as_user(|| write(directory, name, &png))
        .map_err(|e| format!("cannot write to {}: {e}", directory.display()))
}

/// To `name`, or with a number behind it if that is there.
fn write(directory: &Path, name: &str, png: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let mut number = 1;
    loop {
        let path = directory.join(match number {
            1 => format!("{name}.png"),
            n => format!("{name}-{n}.png"),
        });
        match File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            file => {
                let written = file?.write_all(png);
                if written.is_err() {
                    let _ = fs::remove_file(&path);
                }
                return written.map(|()| path);
            }
        }
    }
}

/// `time`: year, month, day, hour, minute, second.
fn stem(serial: Option<&str>, [year, month, day, hour, minute, second]: [u16; 6]) -> String {
    let safe = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let device = serial.map_or(String::new(), |s| {
        s.chars().map(safe).chain(['-']).collect()
    });
    format!("benchside-{device}{year}-{month:02}-{day:02}-{hour:02}{minute:02}{second:02}")
}

/// As [`stem`] takes it.
#[cfg(windows)]
fn local_time() -> [u16; 6] {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond]
}

/// As [`stem`] takes it.
#[cfg(unix)]
fn local_time() -> [u16; 6] {
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut t) };
    [
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec,
    ]
    .map(|n| n as u16)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::screen::Image;

    fn wait(shots: &mut Shots) -> News {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(news) = shots.news(Instant::now()) {
                return news;
            }
            assert!(Instant::now() < deadline, "no news");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn every_picture_gets_a_file_of_its_own() {
        let name = format!("benchside-shots-{}", std::process::id());
        let place = std::env::temp_dir().join(name);
        let directory = place.join("Benchside");
        let (mut publisher, picture) = device::picture::channel(16, 8);
        let area = Area {
            x: 4,
            y: 0,
            width: 8,
            height: 8,
        };
        let mut files = Vec::new();
        for _ in 0..2 {
            // One that is a second old is not saved.
            publisher.publish(&mut vec![128; 16 * 8 * 2]);
            let mut shots = Shots::new(Some(directory.clone()), Arc::new(|| {}));
            shots.save(picture.clone(), area, Some("A1"));
            let News::Saved(file) = wait(&mut shots) else {
                panic!("not saved");
            };
            let image = Image::from_png(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(image.size(), (8, 8));
            assert_eq!(file.parent(), Some(&*directory));
            files.push(file);
            let later = Instant::now() + Duration::from_secs(60);
            assert_eq!(shots.news(later), None, "it goes by itself");
        }
        assert_ne!(files[0], files[1]);
        fs::remove_dir_all(place).unwrap();
    }

    #[test]
    #[ignore = "replaces what is on the clipboard"]
    fn a_copy_is_on_the_clipboard() {
        let (mut publisher, picture) = device::picture::channel(16, 8);
        publisher.publish(&mut vec![128; 16 * 8 * 2]);
        let mut shots = Shots::new(None, Arc::new(|| {}));
        shots.copy(picture.clone(), picture.whole());
        assert_eq!(wait(&mut shots), News::Copied);
        let found = arboard::Clipboard::new().unwrap().get_image().unwrap();
        assert_eq!((found.width, found.height), (16, 8));
        assert_eq!(found.bytes[..4], [130, 130, 130, 255]);
    }

    #[test]
    fn it_says_why_nothing_was_saved() {
        let (mut publisher, picture) = device::picture::channel(16, 8);
        publisher.publish(&mut vec![128; 16 * 8 * 2]);
        let mut shots = Shots::new(None, Arc::new(|| {}));
        shots.save(picture.clone(), picture.whole(), None);
        assert!(matches!(wait(&mut shots), News::NotSaved(why) if !why.is_empty()));
    }

    #[test]
    fn a_file_is_named_after_the_device_and_the_time() {
        let time = [2026, 3, 7, 9, 5, 1];
        assert_eq!(
            stem(Some("12345678"), time),
            "benchside-12345678-2026-03-07-090501"
        );
        assert_eq!(stem(None, time), "benchside-2026-03-07-090501");
        // A serial number can have any character.
        assert_eq!(
            stem(Some("A/..\\1"), time),
            "benchside-A____1-2026-03-07-090501"
        );
    }
}
