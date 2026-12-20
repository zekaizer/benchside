//! Plays a live stereo stream on the computer's default output. The output
//! may change or vanish while it plays: it is opened again by itself.

mod buffer;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample, SupportedStreamConfig};

use buffer::Buffer;

/// Left and right.
pub type Frame = [i16; 2];
/// Called on every change of [`State`], from the player's thread.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// The wait after an output could not be opened.
const RETRY_AFTER: Duration = Duration::from_secs(2);
/// The wait after an output was lost, for the OS to name the next default.
const SETTLE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Opening,
    /// On this output.
    Playing(String),
    /// Why nothing is heard. Tried again by itself.
    Failed(String),
}

/// Plays one stream. Dropping it ends the playing.
pub struct Player {
    shared: Arc<Shared>,
    events: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    /// Frames a second of the stream.
    rate: u32,
    buffer: Mutex<Buffer>,
    /// An `f32`, as its bits.
    volume: AtomicU32,
    state: Mutex<State>,
    notify: Notify,
}

enum Event {
    /// The output that was opened as this one is gone.
    Lost(u64, String),
    Close,
}

impl Player {
    /// Play a stream of `rate` frames a second at `volume` (0 to 1). Returns
    /// at once; opening an output can take some 300 ms.
    pub fn start(rate: u32, volume: f32, notify: Notify) -> Player {
        let shared = Arc::new(Shared {
            rate,
            buffer: Mutex::new(Buffer::new(rate)),
            volume: AtomicU32::new(volume.to_bits()),
            state: Mutex::new(State::Opening),
            notify,
        });
        let (events, inbox) = mpsc::channel();
        let (worker, to_worker) = (shared.clone(), events.clone());
        let thread = thread::Builder::new()
            .name("playback".into())
            .spawn(move || {
                for number in 0.. {
                    let lost = to_worker.clone();
                    let on_lost = move |why| {
                        let _ = lost.send(Event::Lost(number, why));
                    };
                    let wait = match open(&worker, on_lost) {
                        Ok((stream, name)) => {
                            worker.set(State::Playing(name));
                            let why = loop {
                                match inbox.recv() {
                                    Ok(Event::Lost(n, why)) if n == number => break why,
                                    // Of an output that was given up already.
                                    Ok(Event::Lost(..)) => {}
                                    Ok(Event::Close) | Err(_) => return,
                                }
                            };
                            drop(stream);
                            tracing::info!(target: "playback", %why, "output lost");
                            worker.set(State::Opening);
                            SETTLE
                        }
                        Err(why) => {
                            worker.set(State::Failed(why));
                            RETRY_AFTER
                        }
                    };
                    match inbox.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) | Ok(Event::Lost(..)) => {}
                        Ok(Event::Close) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .expect("spawn the playback thread");
        Player {
            shared,
            events,
            thread: Some(thread),
        }
    }

    /// Takes the stream, from any thread. Does nothing once the player is gone.
    pub fn feed(&self) -> impl FnMut(&[Frame]) + Send + 'static {
        let shared: Weak<Shared> = Arc::downgrade(&self.shared);
        move |frames| {
            if let Some(s) = shared.upgrade() {
                s.buffer.lock().unwrap().push(frames);
            }
        }
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume
            .store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Close);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl diag::Sample for Player {
    fn sample(&self, out: &mut diag::Snapshot) {
        let (stats, waiting) = {
            let mut buffer = self.shared.buffer.lock().unwrap();
            (buffer.take_stats(), buffer.len())
        };
        out.text("state", format!("{:?}", self.state()));
        out.counter("received", stats.received);
        out.counter("played", stats.played);
        out.counter("underruns", stats.underruns);
        out.counter("overruns", stats.overruns);
        out.gauge("waiting", waiting as f64);
        if let Some(lowest) = stats.lowest {
            out.gauge("lowest", lowest as f64);
        }
        out.rate("received_per_s", "received", 1.0);
        out.rate("played_per_s", "played", 1.0);
    }
}

impl Shared {
    fn set(&self, new: State) {
        let mut state = self.state.lock().unwrap();
        if *state == new {
            return;
        }
        match &new {
            State::Playing(output) => tracing::info!(target: "playback", output, "playing"),
            State::Failed(why) => tracing::warn!(target: "playback", error = %why, "no output"),
            State::Opening => {}
        }
        *state = new;
        drop(state);
        (self.notify)();
    }
}

/// Play on the default output. Returns the stream, which ends when dropped,
/// and a description of the output.
fn open(
    shared: &Arc<Shared>,
    on_lost: impl FnMut(String) + Send + 'static,
) -> Result<(cpal::Stream, String), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("this computer has no sound output")?;
    let config = configuration(&device, shared.rate)?;
    shared
        .buffer
        .lock()
        .unwrap()
        .connect(shared.rate, config.sample_rate());
    let name = format!(
        "{device}, {} Hz, {} channels",
        config.sample_rate(),
        config.channels()
    );
    let shared = shared.clone();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, shared, on_lost),
        _ => build::<i16>(&device, &config, shared, on_lost),
    };
    let stream = stream.map_err(|e| format!("cannot open the sound output: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("cannot start the sound output: {e}"))?;
    Ok((stream, name))
}

/// `rate` and stereo if `device` has them, else what it prefers.
fn configuration(device: &cpal::Device, rate: u32) -> Result<SupportedStreamConfig, String> {
    let usable = |f: SampleFormat| matches!(f, SampleFormat::F32 | SampleFormat::I16);
    let same = device.supported_output_configs().ok().and_then(|all| {
        all.filter(|c| usable(c.sample_format()))
            .filter_map(|c| c.try_with_sample_rate(rate))
            .min_by_key(|c| (c.channels() != 2, c.sample_format() != SampleFormat::F32))
    });
    if let Some(config) = same {
        return Ok(config);
    }
    let preferred = device
        .default_output_config()
        .map_err(|e| format!("the sound output names no format: {e}"))?;
    match preferred.sample_format() {
        f if usable(f) => Ok(preferred),
        f => Err(format!("the sound output wants samples as {f:?}")),
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &SupportedStreamConfig,
    shared: Arc<Shared>,
    mut on_lost: impl FnMut(String) + Send + 'static,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels());
    let mut frames = Vec::new();
    device.build_output_stream(
        config.config(),
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            frames.resize(data.len() / channels, [0.0; 2]);
            shared.buffer.lock().unwrap().fill(&mut frames);
            let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed));
            for (out, frame) in data.chunks_exact_mut(channels).zip(&frames) {
                spread(frame.map(|s| s * volume), out);
            }
        },
        move |e| match e.kind() {
            // The stream goes on.
            ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {
                tracing::debug!(target: "playback", "{e}");
            }
            _ => on_lost(e.to_string()),
        },
        None,
    )
}

/// One frame on an output's channels: both on a single one, else on the first
/// two, which are the front ones.
fn spread<T: SizedSample + FromSample<f32>>([left, right]: [f32; 2], out: &mut [T]) {
    match out {
        [mono] => *mono = T::from_sample((left + right) / 2.0),
        [l, r, rest @ ..] => {
            (*l, *r) = (T::from_sample(left), T::from_sample(right));
            rest.fill(T::from_sample(0.0));
        }
        [] => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_goes_to_the_front_channels() {
        let spread = |n: usize| {
            let mut out = vec![9.0f32; n];
            super::spread([0.5, -0.25], &mut out);
            out
        };
        assert_eq!(spread(1), [0.125]);
        assert_eq!(spread(2), [0.5, -0.25]);
        assert_eq!(spread(6), [0.5, -0.25, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn the_feed_can_outlive_the_player() {
        let player = Player::start(48_000, 0.0, Arc::new(|| {}));
        let mut feed = player.feed();
        feed(&[[0; 2]]);
        drop(player);
        feed(&[[0; 2]]);
    }
}
