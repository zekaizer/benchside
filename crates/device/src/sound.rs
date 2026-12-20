//! The target's sound. It runs beside the picture, while somebody listens: when
//! it breaks, the picture goes on and the sound is started again.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub use ms2131::audio::{Frame, RATE};

use crate::{Notify, OnEnd, RETRY_AFTER};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nobody listens, so nothing is received.
    Off,
    Opening,
    Running,
    /// Why there is no sound. Tried again by itself.
    Unavailable(String),
}

/// The sound of one device. Clones are the same sound.
#[derive(Clone)]
pub struct Sound(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    counters: Mutex<Option<Counters>>,
    listeners: Mutex<Vec<(u64, Listener)>>,
    /// The number of the next listener.
    next: AtomicU64,
    events: Sender<Event>,
}

type Counters = Arc<dyn diag::Sample + Send + Sync>;
type Listener = Box<dyn FnMut(&[Frame]) + Send>;
/// Takes the frames of a source.
pub(crate) type Feed = Box<dyn FnMut(&[Frame]) + Send>;

impl Sound {
    /// Pass everything that arrives to `listener`, until the result is dropped.
    /// The first listener starts the sound, and it stops with the last one. The
    /// listener runs on the thread that receives the sound and has to return
    /// within a few milliseconds.
    pub fn listen(&self, listener: impl FnMut(&[Frame]) + Send + 'static) -> Listening {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let mut listeners = self.0.listeners.lock().unwrap();
        listeners.push((id, Box::new(listener)));
        drop(listeners);
        let _ = self.0.events.send(Event::Listeners);
        Listening {
            sound: self.clone(),
            id,
        }
    }

    fn is_heard(&self) -> bool {
        !self.0.listeners.lock().unwrap().is_empty()
    }

    pub fn state(&self) -> State {
        self.0.state.lock().unwrap().clone()
    }

    fn feed(&self) -> Feed {
        let shared = self.0.clone();
        Box::new(move |frames| {
            for (_, listener) in &mut *shared.listeners.lock().unwrap() {
                listener(frames);
            }
        })
    }

    /// Whether `new` was a change.
    fn set(&self, new: State) -> bool {
        let mut state = self.0.state.lock().unwrap();
        let changed = *state != new;
        *state = new;
        changed
    }
}

/// Somebody who listens to a [`Sound`] until this is dropped. Only to be dropped
/// outside of the listener, for which it waits.
#[must_use]
pub struct Listening {
    sound: Sound,
    id: u64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let shared = &self.sound.0;
        let mut listeners = shared.listeners.lock().unwrap();
        listeners.retain(|(id, _)| *id != self.id);
        drop(listeners);
        let _ = shared.events.send(Event::Listeners);
    }
}

/// A running source of sound. Dropping `running` stops it.
pub(crate) struct Source {
    pub counters: Counters,
    pub running: Box<dyn Send>,
}

/// The thread behind a [`Sound`]. Dropping it stops the sound.
pub(crate) struct Running {
    events: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

enum Event {
    /// The source of this number ended by itself.
    Ended(u64, String),
    /// One more or one less.
    Listeners,
    Close,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Close);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Keep a source running that `open` starts, while there is a listener. `open` returns only sources that
/// have not ended when it fails. `notify` runs on every change of [`State`].
pub(crate) fn start(
    mut open: impl FnMut(Feed, OnEnd) -> Result<Source, String> + Send + 'static,
    notify: Notify,
) -> (Running, Sound) {
    let (events, inbox) = mpsc::channel();
    let sound = Sound(Arc::new(Shared {
        state: Mutex::new(State::Off),
        counters: Mutex::default(),
        listeners: Mutex::default(),
        next: AtomicU64::new(0),
        events: events.clone(),
    }));
    let (worker, to_worker) = (sound.clone(), events.clone());
    let tell = move |state: State| {
        if !worker.set(state.clone()) {
            return;
        }
        match state {
            State::Off => tracing::info!(target: "sound", "off"),
            State::Opening => {}
            State::Running => tracing::info!(target: "sound", "running"),
            State::Unavailable(why) => {
                tracing::warn!(target: "sound", error = %why, "no sound");
            }
        }
        notify();
    };
    let source = sound.clone();
    let thread = thread::Builder::new()
        .name("sound".into())
        .spawn(move || {
            for number in 0.. {
                while !source.is_heard() {
                    *source.0.counters.lock().unwrap() = None;
                    tell(State::Off);
                    if let Ok(Event::Close) | Err(_) = inbox.recv() {
                        return;
                    }
                }
                if source.state() == State::Off {
                    tell(State::Opening);
                }
                let ended = to_worker.clone();
                let on_end: OnEnd = Box::new(move |why| {
                    let _ = ended.send(Event::Ended(number, why));
                });
                let why = match open(source.feed(), on_end) {
                    Ok(Source { counters, running }) => {
                        *source.0.counters.lock().unwrap() = Some(counters);
                        tell(State::Running);
                        let why = loop {
                            match inbox.recv() {
                                Ok(Event::Ended(n, why)) if n == number => break Some(why),
                                Ok(Event::Listeners) if !source.is_heard() => break None,
                                Ok(Event::Ended(..) | Event::Listeners) => {}
                                Ok(Event::Close) | Err(_) => return,
                            }
                        };
                        drop(running);
                        why
                    }
                    Err(why) => Some(why),
                };
                let Some(why) = why else { continue };
                tell(State::Unavailable(why));
                if let Ok(Event::Close) | Err(RecvTimeoutError::Disconnected) =
                    inbox.recv_timeout(RETRY_AFTER)
                {
                    return;
                }
            }
        })
        .expect("spawn the sound thread");
    let running = Running {
        events,
        thread: Some(thread),
    };
    (running, sound)
}

impl diag::Sample for Sound {
    fn sample(&self, out: &mut diag::Snapshot) {
        out.text("state", format!("{:?}", self.state()));
        if let Some(counters) = &*self.0.counters.lock().unwrap() {
            counters.sample(out);
        }
    }
}

#[cfg(test)]
mod tests;
