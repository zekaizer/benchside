//! A lost graphics device, as after a crash or an update of its driver. eframe
//! cannot go on with another one, and egui panics when it paints with a lost
//! one, so the program starts again.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, io, panic, thread};

use eframe::egui_wgpu::wgpu;

/// So soon after the start, it would be lost again and again.
const SOON: Duration = Duration::from_secs(10);

/// When `device` is lost, close `session` and start the program again. Without
/// a session the process ends already.
pub fn watch<T: Send + 'static>(
    device: &wgpu::Device,
    started: Instant,
    session: Arc<Mutex<Option<T>>>,
) {
    // Runs on the thread that noticed the loss.
    device.set_device_lost_callback(move |_, why| {
        // To the end: who closes the window now has to wait.
        let mut held = session.lock().unwrap();
        let Some(open) = held.take() else {
            return;
        };
        hold_main_thread();
        tracing::error!(target: "window", why, "the graphics device was lost");
        drop(open);
        let failed = match started.elapsed() < SOON {
            true => "it was lost right after the start".into(),
            false => again().to_string(),
        };
        eprintln!("benchside: cannot go on without the graphics device: {failed}");
        std::process::exit(crate::ERROR.into());
    });
}

/// From now on, a panic of the main thread does not end the process.
fn hold_main_thread() {
    let print = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        print(info);
        while thread::current().name() == Some("main") {
            thread::park();
        }
    }));
}

/// Start this program with the same arguments in the place of this process.
/// Returns only if that failed.
fn again() -> io::Error {
    let mut program = match env::current_exe() {
        Ok(file) => Command::new(file),
        Err(e) => return e,
    };
    program.args(env::args_os().skip(1));
    #[cfg(unix)]
    return program.exec();
    #[cfg(windows)]
    match program.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Output;

    use super::super::gpu::{RGB, Renderer, tests as gpu};
    use super::*;

    const PLACE: &str = "BENCHSIDE_TEST_LOST";

    /// Notes in a file that it was closed, which takes a while.
    struct Session(PathBuf);

    impl Drop for Session {
        fn drop(&mut self) {
            thread::sleep(Duration::from_millis(300));
            fs::write(self.0.join("closed"), "").unwrap();
        }
    }

    /// Not a test: the program that loses its device.
    #[test]
    #[ignore = "ends the process"]
    fn program() {
        let place = PathBuf::from(env::var_os(PLACE).expect("started by a test"));
        if place.join("closed").exists() {
            fs::write(place.join("again"), "").unwrap();
            return;
        }
        let soon = place.join("soon").exists();
        let started = Instant::now() - if soon { Duration::ZERO } else { SOON };
        let (device, queue) = gpu::device();
        let (_, mut uploader) = Renderer::new(&device, RGB, (16, 8));
        let session = Arc::new(Mutex::new(Some(Session(place.clone()))));
        watch(&device, started, session);
        thread::scope(|s| {
            s.spawn(|| {
                device.destroy();
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            });
            thread::sleep(Duration::from_millis(100));
            // The video goes on until it is closed.
            for _ in 0..4 {
                if let Some(written) = uploader.write(&[128; 16 * 8 * 2], 0, 8) {
                    uploader.submit(&queue, written);
                }
            }
            fs::write(place.join("uploaded"), "").unwrap();
            panic!("as egui does, while the session is closed");
        });
    }

    /// A folder of one test.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Place {
            let name = format!("benchside-lost-{name}-{}", std::process::id());
            let place = env::temp_dir().join(name);
            fs::create_dir(&place).unwrap();
            Place(place)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Runs until the last process has ended: on Windows, the next one is another.
    fn lose(Place(place): &Place) -> Output {
        Command::new(env::current_exe().unwrap())
            // Else the test would not run on the main thread.
            .args(["--ignored", "--exact", "--test-threads=1"])
            .arg("window::lost::tests::program")
            .env(PLACE, place)
            .output()
            .unwrap()
    }

    #[test]
    fn the_program_closes_what_is_open_and_starts_again() {
        let place = Place::new("again");
        let ran = lose(&place);
        assert!(place.0.join("uploaded").exists(), "{ran:?}");
        assert!(place.0.join("closed").exists(), "{ran:?}");
        assert!(place.0.join("again").exists(), "{ran:?}");
        assert!(ran.status.success(), "{ran:?}");
    }

    #[test]
    fn a_device_lost_right_after_the_start_ends_the_program() {
        let place = Place::new("soon");
        fs::write(place.0.join("soon"), "").unwrap();
        let ran = lose(&place);
        assert!(place.0.join("closed").exists(), "{ran:?}");
        assert_eq!(ran.status.code(), Some(crate::ERROR.into()), "{ran:?}");
        assert!(!place.0.join("again").exists(), "{ran:?}");
    }
}
