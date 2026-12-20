//! Connections between the processes of one user on one computer: a Unix
//! socket or a named pipe per owner, which no other user can open.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::Owner;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub use platform::Stream;
#[cfg(unix)]
pub use platform::user;
use platform::{Listener, Place};

/// The wait after a client could not be accepted.
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// Connect to every owner that runs for this user.
pub fn owners() -> io::Result<Vec<Stream>> {
    Place::of_user()?.connect_all()
}

/// Answers the requests of other processes. Dropping it takes no more of
/// them; a request that is being carried out is not waited for.
pub struct Server {
    listener: Arc<Listener>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Let the processes of this user send requests to `owner`.
    pub fn start(owner: Arc<dyn Owner>) -> io::Result<Server> {
        Server::at(&Place::of_user()?, owner)
    }

    fn at(place: &Place, owner: Arc<dyn Owner>) -> io::Result<Server> {
        let listener = Arc::new(place.listen()?);
        let closing = Arc::new(AtomicBool::new(false));
        let (accepting, closed) = (listener.clone(), closing.clone());
        let thread = thread::Builder::new().name("ipc".into()).spawn(move || {
            loop {
                let accepted = accepting.accept();
                if closed.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = accepted else {
                    // The OS is out of something, such as file handles.
                    thread::sleep(RETRY_AFTER);
                    continue;
                };
                let owner = owner.clone();
                let served = thread::Builder::new().name("ipc-client".into());
                // The client sees the connection end if this fails.
                let _ = served.spawn(move || crate::serve(stream, &*owner));
            }
        })?;
        Ok(Server {
            listener,
            closing,
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        // Ends the wait for a client.
        if self.listener.connect().is_ok()
            && let Some(t) = self.thread.take()
        {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{
        About, Acted, Client, Condition, Ended, Gone, Keep, Mode, Modes, Picture, PictureChange,
        Region, Screenshot, Step, VERSION, Wait, Waited, WantedMode,
    };

    static GONE: AtomicBool = AtomicBool::new(false);

    struct Numbered(u32);

    impl Owner for Numbered {
        fn about(&self) -> About {
            About {
                version: VERSION.into(),
                pid: self.0,
                device: None,
                state: String::new(),
            }
        }
        fn screenshot(&self, _: Option<Region>, _: u32) -> Result<Screenshot, String> {
            Err("none".into())
        }
        fn input(&self, _: Vec<Step>, _: Option<Wait>, _: Gone) -> Result<Acted, String> {
            Err("none".into())
        }
        fn type_text(&self, _: &str, _: Option<Wait>, _: Gone) -> Result<Acted, String> {
            Ok(Acted {
                picture: None,
                waited: None,
            })
        }
        fn connect(&self) -> Result<(), String> {
            Ok(())
        }
        fn disconnect(&self) -> Result<(), String> {
            Ok(())
        }
        fn modes(&self) -> Result<Modes, String> {
            Err("none".into())
        }
        fn use_mode(&self, _: WantedMode) -> Result<Mode, String> {
            Err("none".into())
        }
        fn picture(&self, _: PictureChange) -> Result<Picture, String> {
            Err("none".into())
        }
        fn window_input(&self, _: bool) -> Result<(), String> {
            Ok(())
        }
        /// Until the caller is gone, which [`GONE`] then tells.
        fn wait(&self, wait: Wait, gone: Gone) -> Result<Waited, String> {
            let over = Instant::now() + Duration::from_millis(wait.timeout_ms);
            while Instant::now() < over && !gone() {
                thread::sleep(Duration::from_millis(1));
            }
            GONE.store(gone(), Ordering::Relaxed);
            Ok(Waited {
                changed: vec![],
                ended: Ended::Met,
                last: None,
            })
        }
        fn reading(&self, _: crate::Reading) -> Result<(), String> {
            unreachable!()
        }

        fn state(&self) -> Result<serde_json::Value, String> {
            Ok(serde_json::Value::Null)
        }
    }

    fn found(place: &Place) -> Vec<u32> {
        let streams = place.connect_all().unwrap();
        let clients = streams.into_iter().map(|s| Client::new(s).unwrap());
        clients.map(|c| c.about().pid).collect()
    }

    #[test]
    fn an_owner_is_found_while_it_runs() {
        let place = Place::for_test("found");
        assert_eq!(found(&place), [] as [u32; 0]);
        let server = Server::at(&place, Arc::new(Numbered(5))).unwrap();
        assert_eq!(found(&place), [5]);
        assert_eq!(found(&place), [5], "again, by another client");
        drop(server);
        assert_eq!(found(&place), [] as [u32; 0]);
    }

    #[test]
    fn a_client_that_went_away_is_noticed_while_its_request_runs() {
        let place = Place::for_test("gone");
        let _server = Server::at(&place, Arc::new(Numbered(1))).unwrap();
        let wait = |timeout_ms| Wait {
            condition: Condition::Stable(0),
            regions: vec![],
            ignored: vec![],
            tolerance: 0.0,
            timeout_ms,
            keep: Keep::Nothing,
            shrink: 1,
        };
        let mut client = Client::new(place.connect_all().unwrap().remove(0)).unwrap();
        client.wait(wait(50)).unwrap();
        assert!(!GONE.load(Ordering::Relaxed), "it still waits");
        // Leaves without its answer.
        client.leave(wait(5000));
        let over = Instant::now() + Duration::from_secs(4);
        while !GONE.load(Ordering::Relaxed) {
            assert!(Instant::now() < over, "not noticed");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn clients_are_served_side_by_side() {
        let place = Place::for_test("side");
        let _server = Server::at(&place, Arc::new(Numbered(1))).unwrap();
        let connect = || Client::new(place.connect_all().unwrap().remove(0)).unwrap();
        let (mut a, mut b) = (connect(), connect());
        b.type_text("b", None).unwrap();
        a.type_text("a", None).unwrap();
        b.type_text("b", None).unwrap();
    }
}
