//! One NanoKVM-USB in use, without a UI: choosing it, opening it, taking it
//! again after it was unplugged, its newest picture, its sound and its input.

pub mod bars;
mod choose;
#[cfg(windows)]
pub mod driver;
pub mod input;
mod nanokvm;
pub mod picture;
#[cfg(feature = "pretend")]
mod pretend;
pub mod sound;
pub mod text;

use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use choose::{Unit, Wanted};
pub use ms2131::control::{PictureSettings, Signal};
pub use ms2131::video::Mode;
pub use usb::Location;

use bars::Bars;
use choose::{Choice, choose};
use input::Input;
use picture::{Picture, Shade};
use sound::Sound;

/// How often the attached devices are listed while none is in use.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// The wait after a device could not be opened or its stream failed.
const RETRY_AFTER: Duration = Duration::from_secs(2);
/// The wait before a device that another program has is opened again. macOS opens
/// the video of a device that was just given back, and lets go of it only if this
/// process does not hold the device meanwhile.
const BUSY_AGAIN_AFTER: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 300 });
/// How often that is tried before the device counts as failed.
const BUSY_TRIES: usize = 5;
/// How long a picture has been black, or no longer is, before the signal is read:
/// a signal that comes, goes or changes must not be read, or the device can lose
/// it.
const SETTLED: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 5000 });
/// A picture that was black for so long may be of another signal: changing the
/// resolution of Windows 10 takes 1.1 s.
const BLANKED: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 700 });
/// How often the picture is asked whether it is black.
const WATCH_EVERY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });

#[derive(Clone)]
pub enum State {
    /// No device yet, or not the wanted one.
    Waiting(Wanted),
    /// Several are attached: [`Handle::choose`] has to name one.
    Choose(Vec<Unit>),
    Opening(Unit),
    /// The drivers of Windows have it. Not on other systems.
    NotSetUp(Unit),
    /// Closed for the work that was given to [`Handle::lend`].
    Lent(Unit),
    Live(Box<Live>),
    /// Tried again by itself. `unit` is `None` if the attached devices could not
    /// be listed.
    Failed {
        unit: Option<Unit>,
        why: String,
    },
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            State::Waiting(Wanted::Any) => write!(f, "waiting for a NanoKVM-USB"),
            State::Waiting(Wanted::Serial(serial)) => write!(f, "waiting for {serial}"),
            State::Waiting(Wanted::Unit(unit)) => write!(f, "waiting for {unit}"),
            State::Choose(units) => {
                let names: Vec<String> = units.iter().map(Unit::to_string).collect();
                write!(f, "several are attached: {}", names.join(", "))
            }
            State::Opening(unit) => write!(f, "opening {unit}"),
            State::NotSetUp(unit) => {
                write!(f, "{unit} is not set up: the Benchside window can do it")
            }
            State::Lent(unit) => write!(f, "{unit} is being set up"),
            State::Live(live) => {
                let Mode { width, height, fps } = live.mode;
                write!(f, "in use, {width}x{height} at {fps:.0} fps")
            }
            State::Failed { why, .. } => write!(f, "{why}"),
        }
    }
}

/// The device in use and its running stream.
#[derive(Clone)]
pub struct Live {
    pub unit: Unit,
    pub mode: Mode,
    /// What the device can do; the first is the usual one.
    pub modes: Arc<[Mode]>,
    pub picture: Arc<Picture>,
    pub input: Input,
    pub sound: Sound,
    /// What the target sent when the stream started, at the last
    /// [`Handle::look_at_source`], or when the picture had gone black or had come
    /// back. `None` with a picture that is not black is out of date.
    pub source: Option<Signal>,
    /// Whether the picture settings count for this device. If not, the frames are
    /// as the chip makes them by itself.
    pub adjustable: bool,
    /// Increments with every started stream.
    pub generation: u64,
    counters: Arc<dyn diag::Sample + Send + Sync>,
    parts: Arc<[Part]>,
}

impl Live {
    /// The signal is read rarely, so a picture that is not black knows better.
    pub fn lacks_signal(&self) -> bool {
        self.source.is_none() && self.picture.shade().is_some_and(|s| s.dark)
    }
}

impl diag::Sample for Live {
    fn sample(&self, out: &mut diag::Snapshot) {
        out.text("unit", self.unit.to_string());
        match self.source {
            Some(Signal { width, height }) => out.text("source", format!("{width}x{height}")),
            None => out.text("source", "no signal"),
        }
        out.with("picture", |o| self.picture.sample(o));
        out.with("bars", |o| picture::BarsCheck(&self.picture).sample(o));
        out.with("video", |o| self.counters.sample(o));
        out.with("input", |o| self.input.sample(o));
        out.with("sound", |o| self.sound.sample(o));
        out.with("parts", |o| {
            for Part { name, about } in &*self.parts {
                o.text(name, about);
            }
        });
    }
}

/// Keeps the picture settings of each device while it is not in use. Called
/// from the device's thread.
pub trait Memory: Send {
    /// Those for the streams of `unit`. `None`: it cannot be told from others,
    /// and the settings stay as they are.
    fn recall(&self, unit: &Unit) -> Option<PictureSettings>;
    fn keep(&self, unit: &Unit, settings: &PictureSettings);
}

/// Forgets.
impl Memory for () {
    fn recall(&self, _: &Unit) -> Option<PictureSettings> {
        None
    }

    fn keep(&self, _: &Unit, _: &PictureSettings) {}
}

/// Called on every change of [`State`], [`input::State`] and [`sound::State`],
/// from a thread of the device.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// What a device is made of, as the stream found it.
struct Part {
    name: &'static str,
    /// Its USB ID, its place and its driver.
    about: String,
}

/// A running stream: stops when dropped.
struct Stream {
    parts: Arc<[Part]>,
    mode: Mode,
    modes: Arc<[Mode]>,
    picture: Arc<Picture>,
    input: Input,
    sound: Sound,
    counters: Arc<dyn diag::Sample + Send + Sync>,
    source: Option<Signal>,
    /// As [`Live::adjustable`]. If not, `chip` is never adjusted.
    adjustable: bool,
    chip: Box<dyn CaptureChip>,
    /// The settings that `chip` has; `None` after it failed to take some, or if
    /// it takes none.
    settings: Option<PictureSettings>,
    _running: Box<dyn Send>,
}

/// The capture chip behind a running stream.
trait CaptureChip: Send {
    /// Change the settings from `old`, or from unknown ones, to `new`.
    fn adjust(
        &mut self,
        old: Option<&PictureSettings>,
        new: &PictureSettings,
    ) -> Result<(), String>;

    /// What the target sends now.
    fn signal(&mut self) -> Result<Option<Signal>, String>;
}

/// Why a device that is not [`Live::adjustable`] takes no picture settings.
pub const NOT_ADJUSTABLE: &str = "Benchside cannot change the picture of this model yet";

/// Where devices come from.
trait Bus: Send + 'static {
    fn list(&mut self) -> Result<Vec<Unit>, String>;
    /// Whether `open` can take it from the drivers of the OS.
    fn is_set_up(&mut self, unit: &Unit) -> Result<bool, String>;
    /// Without a `mode`, or if the device does not have it, in the usual one.
    /// `on_end` runs once when the stream ends by itself.
    fn open(
        &mut self,
        unit: &Unit,
        mode: Option<Mode>,
        settings: PictureSettings,
        on_end: OnEnd,
    ) -> Result<Stream, OpenError>;
}

/// Why [`Bus::open`] failed.
enum OpenError {
    /// Another program has the device or a part of it.
    Busy(String),
    Other(String),
}

impl From<String> for OpenError {
    fn from(why: String) -> OpenError {
        OpenError::Other(why)
    }
}

type OnEnd = Box<dyn FnOnce(String) + Send>;

type Work = Box<dyn FnOnce(&Unit) + Send>;

enum Event {
    Choose(Unit),
    LookAround,
    Lend(Work),
    UseMode(Mode),
    Reopen,
    /// [`Handle::set_picture_settings`] was called.
    Adjust(Sender<Result<(), String>>),
    LookAtSource,
    /// The stream of this generation ended.
    Ended(u64, String),
    Close,
}

/// Access to a [`Device`] that does not keep it open.
#[derive(Clone)]
pub struct Handle {
    state: Arc<Mutex<State>>,
    wanted: Arc<Mutex<Wanted>>,
    settings: Arc<Mutex<PictureSettings>>,
    attached: Arc<Mutex<Vec<Unit>>>,
    events: Sender<Event>,
}

impl Handle {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// What it looks for: the unit that was chosen or used last, if there was one. By
    /// its serial number that can lead to another unit than this.
    pub fn wanted(&self) -> Wanted {
        self.wanted.lock().unwrap().clone()
    }

    /// The devices that were attached at the last look. While one is in use,
    /// [`Handle::look_around`] renews them.
    pub fn attached(&self) -> Vec<Unit> {
        self.attached.lock().unwrap().clone()
    }

    /// Renew [`Handle::attached`], and tell when that is done.
    pub fn look_around(&self) {
        let _ = self.events.send(Event::LookAround);
    }

    /// Use this one, whatever is in use now, and wait for it if it is gone.
    /// Answers [`State::Choose`].
    pub fn choose(&self, unit: Unit) {
        let _ = self.events.send(Event::Choose(unit));
    }

    /// Close the device, run `work` on it, and use it again. Nothing happens if
    /// no device would be used now. A [`Device`] that is dropped meanwhile
    /// waits for the work.
    pub fn lend(&self, work: impl FnOnce(&Unit) + Send + 'static) {
        let _ = self.events.send(Event::Lend(Box::new(work)));
    }

    /// Start the stream anew in `mode`, one of [`Live::modes`], which then
    /// stays in use.
    pub fn use_mode(&self, mode: Mode) {
        let _ = self.events.send(Event::UseMode(mode));
    }

    /// Close the device and open it again, or try at once after a failure.
    pub fn reopen(&self) {
        let _ = self.events.send(Event::Reopen);
    }

    /// Renew [`Live::source`]. Not to be called regularly, nor while the target
    /// changes its resolution: reading breaks some packets of the sound, and the
    /// device can lose the signal.
    pub fn look_at_source(&self) {
        let _ = self.events.send(Event::LookAtSource);
    }

    pub fn picture_settings(&self) -> PictureSettings {
        *self.settings.lock().unwrap()
    }

    /// For this stream and all later ones. The answer comes once the frames
    /// have them, and never without a stream: then the sender is dropped. Not
    /// for a device that is not [`Live::adjustable`].
    pub fn set_picture_settings(&self, new: PictureSettings) -> Receiver<Result<(), String>> {
        *self.settings.lock().unwrap() = new;
        let (reply, answer) = mpsc::channel();
        let _ = self.events.send(Event::Adjust(reply));
        answer
    }
}

/// Owns at most one device. Dropping it stops the stream and releases the
/// device.
pub struct Device {
    handle: Handle,
    thread: Option<JoinHandle<()>>,
}

impl Device {
    /// Look for the `wanted` device and use it. Once one is in use it is kept,
    /// whatever is plugged in later.
    pub fn start(wanted: Wanted, memory: impl Memory + 'static, notify: Notify) -> Device {
        #[cfg(feature = "pretend")]
        if let Some(bus) = pretend::Pretended::wanted(&notify) {
            return Device::on(bus, wanted, Box::new(memory), notify);
        }
        let bus = nanokvm::Attached {
            notify: notify.clone(),
            link: input::Link::default(),
        };
        Device::on(bus, wanted, Box::new(memory), notify)
    }

    fn on(bus: impl Bus, wanted: Wanted, memory: Box<dyn Memory>, notify: Notify) -> Device {
        let state = Arc::new(Mutex::new(State::Waiting(wanted.clone())));
        let wanted = Arc::new(Mutex::new(wanted));
        let settings = Arc::new(Mutex::new(PictureSettings::UNCHANGED));
        let attached = Arc::<Mutex<Vec<Unit>>>::default();
        let (events, inbox) = mpsc::channel();
        let worker = Worker {
            bus,
            wanted: wanted.clone(),
            state: state.clone(),
            mode: None,
            settings: settings.clone(),
            attached: attached.clone(),
            beside: Vec::new(),
            memory,
            settings_of: None,
            events: events.clone(),
            notify,
            started: 0,
            looked_for: None,
            noted: (None, None),
            busy: 0,
        };
        let thread = thread::Builder::new()
            .name("device".into())
            .spawn(move || worker.run(&inbox))
            .expect("spawn the device thread");
        Device {
            handle: Handle {
                state,
                wanted,
                settings,
                attached,
                events,
            },
            thread: Some(thread),
        }
    }

    pub fn state(&self) -> State {
        self.handle.state()
    }

    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.handle.events.send(Event::Close);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The device's thread.
struct Worker<B> {
    bus: B,
    /// For [`Handle::wanted`].
    wanted: Arc<Mutex<Wanted>>,
    /// The one to use instead of the usual one.
    mode: Option<Mode>,
    settings: Arc<Mutex<PictureSettings>>,
    /// For [`Handle::attached`].
    attached: Arc<Mutex<Vec<Unit>>>,
    /// All that were attached when the wanted one last was. The others are other
    /// devices, not that one at another port, also with the same serial number.
    beside: Vec<Unit>,
    memory: Box<dyn Memory>,
    /// The one that `settings` are for.
    settings_of: Option<Unit>,
    state: Arc<Mutex<State>>,
    /// For the streams to report their end.
    events: Sender<Event>,
    notify: Notify,
    /// Streams started so far.
    started: u64,
    /// The shade of the picture that the signal was last read for.
    looked_for: Option<Shade>,
    /// What was last told of the stream in use: the bars and the settings.
    noted: (Option<Bars>, Option<PictureSettings>),
    /// How often the device was busy since it was last in use or chosen.
    busy: usize,
}

enum Phase {
    /// No device in use; the attached ones are listed at `next`.
    Looking { next: Instant },
    /// Only an event ends this.
    Streaming { generation: u64, stream: Stream },
}

impl Phase {
    fn adjustable(&self) -> bool {
        matches!(self, Phase::Streaming { stream, .. } if stream.adjustable)
    }

    fn look_after(delay: Duration) -> Phase {
        Phase::Looking {
            next: Instant::now() + delay,
        }
    }
}

impl<B: Bus> Worker<B> {
    fn run(mut self, inbox: &Receiver<Event>) {
        let mut phase = Phase::look_after(Duration::ZERO);
        loop {
            let event = match &phase {
                Phase::Streaming { .. } => inbox.recv_timeout(WATCH_EVERY),
                Phase::Looking { next } => {
                    inbox.recv_timeout(next.saturating_duration_since(Instant::now()))
                }
            };
            phase = match (event, phase) {
                (Ok(Event::Close) | Err(RecvTimeoutError::Disconnected), _) => return,
                (
                    Err(RecvTimeoutError::Timeout),
                    Phase::Streaming {
                        generation,
                        mut stream,
                    },
                ) => {
                    self.watch(&mut stream);
                    Phase::Streaming { generation, stream }
                }
                (Err(RecvTimeoutError::Timeout), _) => self.look(),
                (Ok(Event::Choose(unit)), phase @ Phase::Streaming { .. })
                    if self.wanted() == Wanted::Unit(unit.clone()) =>
                {
                    phase
                }
                (Ok(Event::Choose(unit)), phase) => {
                    *self.wanted.lock().unwrap() = Wanted::Unit(unit.clone());
                    self.busy = 0;
                    self.set(State::Opening(unit));
                    drop(phase);
                    self.look()
                }
                (Ok(Event::LookAround), phase) => {
                    match self.list() {
                        Ok(_) => (self.notify)(),
                        Err(error) => {
                            tracing::warn!(target: "device", %error, "cannot look for others");
                        }
                    }
                    phase
                }
                (Ok(Event::Lend(work)), phase) => {
                    let unit = self.find();
                    drop(phase);
                    if let Ok(unit) = unit {
                        self.set(State::Lent(unit.clone()));
                        work(&unit);
                    }
                    self.look()
                }
                (Ok(Event::Reopen), phase) => {
                    tracing::info!(target: "device", "opening the device again");
                    self.busy = 0;
                    // Renews `beside` while it is attached. The look after it tells an
                    // error.
                    let _ = self.list();
                    // A missing one would be said to be opened until the next look.
                    let unplugged = matches!(*self.state.lock().unwrap(), State::Waiting(_));
                    if !unplugged && let Wanted::Unit(unit) = self.wanted() {
                        self.set(State::Opening(unit));
                    }
                    drop(phase);
                    self.look_again()
                }
                (Ok(Event::UseMode(mode)), Phase::Streaming { stream, .. }) => {
                    self.mode = Some(mode);
                    // As in `Reopen`.
                    let _ = self.list();
                    if let Wanted::Unit(unit) = self.wanted() {
                        self.set(State::Opening(unit));
                    }
                    drop(stream);
                    self.look_again()
                }
                // Another mode may have failed just now.
                (Ok(Event::UseMode(mode)), Phase::Looking { .. }) => {
                    self.mode = Some(mode);
                    self.look_again()
                }
                (Ok(Event::Ended(of, why)), Phase::Streaming { generation, stream })
                    if of == generation =>
                {
                    tracing::warn!(target: "device", generation, error = %why, "stream ended");
                    drop(stream);
                    self.after_end(why)
                }
                (Ok(Event::Adjust(reply)), phase @ Phase::Streaming { .. })
                    if !phase.adjustable() =>
                {
                    let _ = reply.send(Err(NOT_ADJUSTABLE.into()));
                    phase
                }
                (
                    Ok(Event::Adjust(reply)),
                    Phase::Streaming {
                        generation,
                        mut stream,
                    },
                ) => {
                    self.keep_settings();
                    let _ = reply.send(self.adjust(&mut stream));
                    Phase::Streaming { generation, stream }
                }
                (
                    Ok(Event::LookAtSource),
                    Phase::Streaming {
                        generation,
                        mut stream,
                    },
                ) => {
                    self.look_at_source(&mut stream);
                    Phase::Streaming { generation, stream }
                }
                // The next stream starts with a look.
                (Ok(Event::LookAtSource), phase) => phase,
                // The next stream starts with the settings.
                (Ok(Event::Adjust(_)), phase) => {
                    self.keep_settings();
                    phase
                }
                // An end that came too late.
                (Ok(Event::Ended(..)), phase) => phase,
            };
        }
    }

    /// Use the wanted device if it is there.
    fn look(&mut self) -> Phase {
        let found = self.find();
        self.go_on(found)
    }

    /// Like [`Worker::look`], right after the device was given back to the OS. The
    /// state stays if it is missing then, which does not mean that it was unplugged:
    /// macOS attaches it anew.
    fn look_again(&mut self) -> Phase {
        match self.find() {
            Err(State::Waiting(_)) => Phase::look_after(LOOK_EVERY),
            found => self.go_on(found),
        }
    }

    fn go_on(&mut self, found: Result<Unit, State>) -> Phase {
        match found {
            Ok(unit) => self.open(unit),
            Err(state) => {
                self.set(state);
                Phase::look_after(LOOK_EVERY)
            }
        }
    }

    fn list(&mut self) -> Result<Vec<Unit>, String> {
        let attached = self.bus.list()?;
        self.attached.lock().unwrap().clone_from(&attached);
        if self.missing(&attached).is_none() {
            self.beside.clone_from(&attached);
        }
        Ok(attached)
    }

    /// The wanted unit if it is none of `attached`.
    fn missing(&self, attached: &[Unit]) -> Option<Unit> {
        match self.wanted() {
            Wanted::Unit(unit) if !attached.contains(&unit) => Some(unit),
            _ => None,
        }
    }

    fn wanted(&self) -> Wanted {
        self.wanted.lock().unwrap().clone()
    }

    /// The device to use, or the state that the lack of one means.
    fn find(&mut self) -> Result<Unit, State> {
        let mut attached = self
            .list()
            .map_err(|why| State::Failed { unit: None, why })?;
        if let Some(unit) = self.missing(&attached) {
            self.beside.retain(|u| *u != unit);
            attached.retain(|u| !self.beside.contains(u));
        }
        match choose(&attached, &self.wanted()) {
            Choice::One(unit) => Ok(unit),
            Choice::Wait => Err(State::Waiting(self.wanted())),
            Choice::Several(units) => Err(State::Choose(units)),
        }
    }

    fn open(&mut self, unit: Unit) -> Phase {
        match self.bus.is_set_up(&unit) {
            Ok(true) => {}
            Ok(false) => {
                self.set(State::NotSetUp(unit));
                return Phase::look_after(RETRY_AFTER);
            }
            Err(why) => {
                self.set(State::Failed {
                    unit: Some(unit),
                    why,
                });
                return Phase::look_after(RETRY_AFTER);
            }
        }
        // A retry keeps the reason of the last failure on show.
        let retry = matches!(*self.state.lock().unwrap(), State::Failed { .. });
        if !retry {
            self.set(State::Opening(unit.clone()));
        }
        let generation = self.started + 1;
        let events = self.events.clone();
        let on_end: OnEnd = Box::new(move |why| {
            let _ = events.send(Event::Ended(generation, why));
        });
        if self.settings_of.as_ref() != Some(&unit) {
            if let Some(kept) = self.memory.recall(&unit) {
                *self.settings.lock().unwrap() = kept;
            }
            self.settings_of = Some(unit.clone());
        }
        let settings = *self.settings.lock().unwrap();
        let stream = match self.bus.open(&unit, self.mode, settings, on_end) {
            Ok(stream) => stream,
            Err(OpenError::Busy(error)) if self.busy < BUSY_TRIES => {
                self.busy += 1;
                tracing::info!(target: "device", %unit, %error, "busy, opened again soon");
                return Phase::look_after(BUSY_AGAIN_AFTER);
            }
            Err(OpenError::Busy(e) | OpenError::Other(e)) => {
                if self.set(State::Failed {
                    unit: Some(unit.clone()),
                    why: e.clone(),
                }) {
                    tracing::warn!(target: "device", %unit, error = %e, "cannot open");
                }
                return Phase::look_after(RETRY_AFTER);
            }
        };
        let m = &stream.mode;
        let mode = format_args!("{}x{} at {:.0} fps", m.width, m.height, m.fps);
        tracing::info!(target: "device", generation, %unit, %mode, "live");
        self.started = generation;
        self.noted = (None, None);
        self.busy = 0;
        *self.wanted.lock().unwrap() = Wanted::Unit(unit.clone());
        self.set(State::Live(Box::new(Live {
            unit,
            mode: stream.mode,
            modes: stream.modes.clone(),
            picture: stream.picture.clone(),
            input: stream.input.clone(),
            sound: stream.sound.clone(),
            source: stream.source,
            adjustable: stream.adjustable,
            generation,
            counters: stream.counters.clone(),
            parts: stream.parts.clone(),
        })));
        Phase::Streaming { generation, stream }
    }

    fn keep_settings(&self) {
        if let Some(unit) = &self.settings_of {
            let settings = *self.settings.lock().unwrap();
            self.memory.keep(unit, &settings);
        }
    }

    /// Bring the chip to the newest settings. Those in between are left out if
    /// they come faster than the chip takes them.
    fn adjust(&self, stream: &mut Stream) -> Result<(), String> {
        let new = *self.settings.lock().unwrap();
        let old = stream.settings.take();
        if old != Some(new) {
            let change = || stream.chip.adjust(old.as_ref(), &new);
            stream.picture.relevel(&new, change)?;
        }
        stream.settings = Some(new);
        Ok(())
    }

    /// Read the signal once after the picture has gone black, which may be for
    /// want of one, and once after it is back, which may be with another one.
    fn watch(&mut self, stream: &mut Stream) {
        self.note(stream);
        let Some(shade) = stream.picture.shade() else {
            return;
        };
        let asks = shade.dark || stream.source.is_none() || shade.after >= BLANKED;
        if asks && shade.since.elapsed() >= SETTLED && self.looked_for != Some(shade) {
            self.looked_for = Some(shade);
            self.look_at_source(stream);
        }
    }

    /// Tell of the bars and the settings when they changed. Not at the change:
    /// a slider makes many.
    fn note(&mut self, stream: &Stream) {
        let (bars, settings) = &mut self.noted;
        let now = stream.picture.bars();
        if bars.replace(now) != Some(now) {
            tracing::info!(target: "device", bars = %now, "black bars");
        }
        if let Some(now) = stream.settings
            && settings.replace(now) != Some(now)
        {
            let PictureSettings {
                brightness,
                contrast,
                saturation,
                hue,
                sharpness,
                colour_processing,
            } = now;
            let sharpness = sharpness.map_or("off".into(), |s| s.to_string());
            tracing::info!(
                target: "device",
                brightness,
                contrast,
                saturation,
                hue,
                sharpness,
                colour_processing,
                "picture settings"
            );
        }
    }

    fn look_at_source(&self, stream: &mut Stream) {
        match stream.chip.signal() {
            Ok(source) => {
                if source != stream.source {
                    let size = source.map(|s| format!("{}x{}", s.width, s.height));
                    let sends = size.as_deref().unwrap_or("no signal");
                    tracing::info!(target: "device", sends, "the target's signal changed");
                }
                stream.source = source;
                if let State::Live(live) = &mut *self.state.lock().unwrap() {
                    live.source = source;
                }
                (self.notify)();
            }
            Err(error) => {
                tracing::warn!(target: "device", %error, "cannot tell what the target sends");
            }
        }
    }

    /// Unplugged, or failed while the device is still there.
    fn after_end(&mut self, why: String) -> Phase {
        match self.find() {
            Ok(unit) => {
                self.set(State::Failed {
                    unit: Some(unit),
                    why,
                });
                Phase::look_after(RETRY_AFTER)
            }
            Err(state) => {
                self.set(state);
                Phase::look_after(LOOK_EVERY)
            }
        }
    }

    /// Whether `new` was a change; only then it is told.
    fn set(&self, new: State) -> bool {
        let mut now = self.state.lock().unwrap();
        if same(&now, &new) {
            return false;
        }
        *now = new;
        drop(now);
        (self.notify)();
        true
    }
}

/// Whether a change from `a` to `b` is worth telling.
fn same(a: &State, b: &State) -> bool {
    match (a, b) {
        (State::Waiting(a), State::Waiting(b)) => a == b,
        (State::Choose(a), State::Choose(b)) => a == b,
        (State::NotSetUp(a), State::NotSetUp(b)) => a == b,
        (State::Failed { unit: a, why: x }, State::Failed { unit: b, why: y }) => a == b && x == y,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
