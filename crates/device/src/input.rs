//! Keyboard and mouse to the target. One thread owns the chip, so the window
//! and scripts share one order of input and one state of the keys.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use ch9329::{Button, Ch343, Chip, Info, POSITION_MAX};
use ch9329::{Buttons, Counters, Full, Keyboard, Report, Transport};

use crate::Notify;

/// Usages of the HID keyboard page.
pub const LEFT_SHIFT: u8 = 0xE1;
pub const CAPS_LOCK: u8 = 0x39;
pub const SCROLL_LOCK: u8 = 0x47;
pub const NUM_LOCK: u8 = 0x53;

/// How often the chip is asked about the target.
const INFO_EVERY: Duration = Duration::from_secs(1);
/// How long after a lock key it is asked: the target sets the light first.
const LOCK_SHOWS: Duration = Duration::from_millis(50);
/// The longest wait for the target to turn Caps Lock on or off.
const LOCK_WAIT: Duration = Duration::from_secs(1);
/// How soon [`Worker::settle`] is tried again.
const TELL_AGAIN: Duration = Duration::from_millis(50);
/// Unanswered questions in a row that end the connection.
const MAX_SILENCE: u32 = 3;
/// The wait after the chip was not found or lost.
const RETRY_AFTER: Duration = Duration::from_secs(1);
/// So long after it was let go of, the chip may be away: macOS attaches a
/// device anew when its own drivers get it back.
const AWAY: Duration = Duration::from_secs(1);
/// Between two looks for it meanwhile, and for whether a request is still wanted.
const LOOK_EVERY: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `usage` is of the HID keyboard page.
    Key {
        usage: u8,
        down: bool,
    },
    Button {
        button: Button,
        down: bool,
    },
    /// To a place on the target's screen, `0..=POSITION_MAX` on both axes.
    MoveTo {
        x: u16,
        y: u16,
    },
    MoveBy {
        dx: i32,
        dy: i32,
    },
    /// Notches; positive is up.
    Wheel(i8),
    /// Let go of every key and button.
    ReleaseAll,
    /// If the target's Caps Lock is on, turn it off until [`Action::CapsLockBack`].
    /// [`Error::CapsLock`] if the target does not do so. A request that fails
    /// takes this back.
    CapsLockOff,
    /// Turn Caps Lock on again if [`Action::CapsLockOff`] turned it off and no
    /// other text needs it off. Done also by a request that fails before this.
    CapsLockBack,
}

/// Press `usages` together, then let go of them in reverse.
pub fn chord(usages: &[u8]) -> Vec<Action> {
    let down = usages
        .iter()
        .map(|&usage| Action::Key { usage, down: true });
    let up = usages.iter().rev();
    down.chain(up.map(|&usage| Action::Key { usage, down: false }))
        .collect()
}

/// Why input did not reach the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// There is no connection to the keyboard chip, and why.
    Unavailable(String),
    /// Six other keys are already down.
    TooManyKeys,
    /// [`Input::disconnect`] was called.
    Disconnected,
    /// The chip did not answer, or refused.
    NotTaken(String),
    /// The target's Caps Lock is on, and stays on.
    CapsLock,
    /// The device was closed.
    Closed,
    /// By [`Input::stop`], or because nobody wants it any more.
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unavailable(why) => write!(f, "no keyboard and mouse: {why}"),
            Error::TooManyKeys => write!(f, "six other keys are already down"),
            Error::Disconnected => write!(f, "keyboard and mouse are disconnected"),
            Error::NotTaken(why) => write!(f, "input not taken: {why}"),
            Error::CapsLock => write!(f, "the target's Caps Lock is on and does not go off"),
            Error::Closed => write!(f, "the device was closed"),
            Error::Stopped => write!(f, "stopped: the target has only a part of the input"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No connection to the keyboard chip, and why. Tried again by itself.
    Unavailable(String),
    /// Until [`Input::connect`] is called.
    Disconnected,
    Ready(Info),
}

impl State {
    /// Whether the target gets what is sent. One that sleeps may wake from it
    /// although this is false.
    pub fn reaches_target(&self) -> bool {
        matches!(self, State::Ready(info) if info.connected)
    }
}

/// Whether the keyboard chip is to be in use. Clones are the same switch, so
/// it outlasts the streams of a device.
#[derive(Clone)]
pub struct Link(Arc<AtomicBool>);

impl Default for Link {
    fn default() -> Link {
        Link(Arc::new(AtomicBool::new(true)))
    }
}

impl Link {
    /// Once this is false, what was sent before it was switched is in the queue.
    fn is_on(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Sends input. Clones share one queue.
#[derive(Clone)]
pub struct Input {
    queue: Sender<Message>,
    shared: Arc<Shared>,
}

struct Shared {
    link: Link,
    state: Mutex<State>,
    counters: Mutex<Counters>,
    /// Motions that a newer one replaced before they were sent.
    merged: AtomicU64,
    closing: AtomicBool,
    /// When the chip took the last report.
    taken: Mutex<Option<Instant>>,
    /// Calls of [`Input::stop`]. Requests from before the last one are left out.
    stops: AtomicU64,
}

/// The result of a request, once there is one.
pub struct Reply {
    result: Receiver<Result<(), Error>>,
    unwanted: Arc<AtomicBool>,
}

impl Reply {
    /// Returns once the chip has taken the last report of the request.
    pub fn wait(self) -> Result<(), Error> {
        self.result.recv().unwrap_or(Err(Error::Closed))
    }

    /// Like [`Reply::wait`]; once it is `unwanted`, the rest of the request is
    /// left out, as [`Error::Stopped`].
    pub fn wait_unless(self, unwanted: &dyn Fn() -> bool) -> Result<(), Error> {
        loop {
            match self.result.recv_timeout(LOOK_EVERY) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Closed),
                Err(RecvTimeoutError::Timeout) if unwanted() => {
                    self.unwanted.store(true, Ordering::Relaxed);
                    return self.wait();
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

enum Message {
    Request(Request),
    Switched(Switch),
    /// `closing` was set.
    Wake,
}

type Answer = Sender<Result<(), Error>>;

/// The [`Link`] was switched, or is to be made anew.
struct Switch {
    /// The connection there is now ends.
    ends: bool,
    /// Once that is done.
    answer: Answer,
}

struct Request {
    actions: Vec<Action>,
    /// More than one once requests were merged.
    senders: Vec<Asked>,
    /// [`Shared::stops`] when it was sent.
    stops: u64,
}

/// Where a request came from.
struct Asked {
    answer: Answer,
    /// Set by [`Reply::wait_unless`].
    unwanted: Arc<AtomicBool>,
}

/// The thread behind an [`Input`]. Dropping it lets go of every key and
/// button, then releases the chip.
pub struct Running {
    input: Input,
    thread: Option<JoinHandle<()>>,
}

impl Input {
    /// Carry out `actions` in order, with no other input between them, up to
    /// the first that fails. What they press is let go of then, also before any
    /// other input. Waiting for the reply is optional.
    pub fn send(&self, actions: impl Into<Vec<Action>>) -> Reply {
        let (answer, result) = mpsc::channel();
        let unwanted = Arc::new(AtomicBool::new(false));
        let asked = Asked {
            answer,
            unwanted: unwanted.clone(),
        };
        let _ = self.queue.send(Message::Request(Request {
            actions: actions.into(),
            senders: vec![asked],
            stops: self.shared.stops.load(Ordering::Relaxed),
        }));
        Reply { result, unwanted }
    }

    /// Let go of every key and button at once: what was sent before is not carried
    /// out to its end.
    pub fn stop(&self) -> Reply {
        self.shared.stops.fetch_add(1, Ordering::Relaxed);
        self.send([Action::ReleaseAll])
    }

    /// Use the keyboard chip again. The reply is an error if that fails now; it
    /// is tried again by itself.
    pub fn connect(&self) -> Reply {
        self.switch(true, false)
    }

    /// Let go of every key and button, and leave the keyboard chip to other
    /// programs until [`Input::connect`].
    pub fn disconnect(&self) -> Reply {
        self.switch(false, false)
    }

    /// Let go of every key and button, and make a new connection to the keyboard
    /// chip, also if it was disconnected. The reply is as for
    /// [`Input::connect`].
    pub fn reconnect(&self) -> Reply {
        tracing::info!(target: "input", "connecting the keyboard and mouse again");
        self.switch(true, true)
    }

    fn switch(&self, on: bool, anew: bool) -> Reply {
        self.shared.link.0.store(on, Ordering::Release);
        let (answer, result) = mpsc::channel();
        let ends = anew || !on;
        let _ = self.queue.send(Message::Switched(Switch { ends, answer }));
        Reply {
            result,
            unwanted: Arc::default(),
        }
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }

    /// When the chip took the last input, also of a request that failed later.
    pub fn taken_at(&self) -> Option<Instant> {
        *self.shared.taken.lock().unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.input.shared.closing.store(true, Ordering::Relaxed);
        let _ = self.input.queue.send(Message::Wake);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Keep a connection to the chip that `connect` returns, and make a new one
/// when it is lost, as long as `link` is on. `notify` runs on every change of
/// [`State`].
pub fn start<T: Transport + 'static>(
    connect: impl FnMut() -> Result<Chip<T>, String> + Send + 'static,
    link: Link,
    notify: Notify,
) -> (Running, Input) {
    let (queue, inbox) = mpsc::channel();
    let shared = Arc::new(Shared {
        link,
        state: Mutex::new(State::Unavailable("not found yet".into())),
        counters: Mutex::default(),
        merged: AtomicU64::new(0),
        closing: AtomicBool::new(false),
        taken: Mutex::new(None),
        stops: AtomicU64::new(0),
    });
    let worker = Worker {
        inbox,
        shared: shared.clone(),
        notify,
    };
    let thread = thread::Builder::new()
        .name("input".into())
        .spawn(move || worker.run(connect))
        .expect("spawn the input thread");
    let input = Input { queue, shared };
    let running = Running {
        input: input.clone(),
        thread: Some(thread),
    };
    (running, input)
}

struct Worker {
    inbox: Receiver<Message>,
    shared: Arc<Shared>,
    notify: Notify,
}

/// What the input thread does next.
enum Next {
    /// The device was closed.
    End,
    /// Do as the [`Link`] says, and answer once that is done.
    Follow(Option<Answer>),
}

impl Worker {
    fn run<T: Transport>(self, mut connect: impl FnMut() -> Result<Chip<T>, String>) {
        let mut asked = None;
        let mut let_go: Option<Instant> = None;
        let mut held = Held::default();
        loop {
            let next = if self.shared.link.is_on() {
                let served = connect().and_then(|mut chip| {
                    held = held.anew();
                    self.serve(&mut chip, &mut asked, &mut held)
                });
                match served {
                    Ok(next) => {
                        let_go = Some(Instant::now());
                        next
                    }
                    // Requests wait in the queue.
                    Err(_) if let_go.is_some_and(|at| at.elapsed() < AWAY) => {
                        if self.closing() {
                            return;
                        }
                        thread::sleep(LOOK_EVERY);
                        continue;
                    }
                    Err(why) => {
                        self.set(State::Unavailable(why.clone()));
                        let error = Error::Unavailable(why);
                        answer(asked.take(), Err(error.clone()));
                        self.refuse(&error, Some(RETRY_AFTER))
                    }
                }
            } else {
                self.set(State::Disconnected);
                answer(asked.take(), Ok(()));
                self.refuse(&Error::Disconnected, None)
            };
            match next {
                Next::End => return,
                Next::Follow(answer) => asked = answer,
            }
        }
    }

    /// Carry out requests until the device is closed, the chip is not wanted
    /// any more or, as an error, it is lost. `asked` is answered once the chip
    /// is there.
    fn serve<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        asked: &mut Option<Answer>,
        held: &mut Held,
    ) -> Result<Next, String> {
        let info = self.info(chip).map_err(|e| e.to_string())?;
        self.settle_awake(chip, held, info)?;
        self.set(State::Ready(info));
        answer(asked.take(), Ok(()));
        let mut ask_at = Instant::now() + INFO_EVERY;
        let mut silence = 0;
        loop {
            let left = ask_at.saturating_duration_since(Instant::now());
            let mut switch = None;
            // The message for it comes in its turn, but not if it was switched
            // through the input of an earlier stream.
            let mut off = !self.shared.link.is_on();
            match self.inbox.recv_timeout(left) {
                Ok(first) => {
                    off = false;
                    let requests;
                    (requests, switch) = self.queued(first);
                    for request in requests {
                        let (result, lost) = self.perform(chip, held, &request);
                        if request.actions.iter().any(is_lock) && lost.is_none() {
                            // Answered with the new light known: a text or a
                            // question for the state that comes next needs it.
                            thread::sleep(LOCK_SHOWS);
                            if self.ask(chip).is_err() {
                                ask_at = Instant::now();
                            }
                        }
                        request.answer(&result);
                        if held.unsure || held.owes_caps_lock() {
                            ask_at = ask_at.min(Instant::now() + TELL_AGAIN);
                        }
                        if let Some(why) = lost {
                            let asked = switch.map(|s| s.answer);
                            answer(asked, Err(Error::Unavailable(why.clone())));
                            return Err(why);
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(Next::End),
            }
            let (ends, switched) = switch.map_or((off, None), |s| (s.ends, Some(s.answer)));
            if self.closing() || ends {
                let awake = self.shared.state.lock().unwrap().reaches_target();
                if awake || held.is_anything_down() {
                    held.apply_later(Action::ReleaseAll);
                    held.texts = 0;
                    let _ = (0..MAX_SILENCE).any(|_| self.settle(chip, held).is_ok());
                }
                return Ok(match self.closing() {
                    true => Next::End,
                    false => Next::Follow(switched),
                });
            }
            answer(switched, Ok(()));
            if Instant::now() >= ask_at {
                ask_at = Instant::now() + INFO_EVERY;
                match self.ask(chip) {
                    Ok(info) => {
                        silence = 0;
                        self.settle_awake(chip, held, info)?;
                    }
                    Err(e @ ch9329::Error::Transport(_)) => return Err(e.to_string()),
                    Err(e) => {
                        silence += 1;
                        if silence == MAX_SILENCE {
                            return Err(e.to_string());
                        }
                    }
                }
            }
        }
    }

    /// Ask the chip about the target.
    fn ask<T: Transport>(&self, chip: &mut Chip<T>) -> Result<Info, ch9329::Error> {
        let info = self.info(chip)?;
        self.set(State::Ready(info));
        Ok(info)
    }

    fn info<T: Transport>(&self, chip: &mut Chip<T>) -> Result<Info, ch9329::Error> {
        let info = chip.info();
        self.count(chip);
        info
    }

    /// `first` and the requests queued behind it, with motions merged, up to a
    /// switch of the link.
    fn queued(&self, first: Message) -> (Vec<Request>, Option<Switch>) {
        let mut messages = std::iter::once(first).chain(self.inbox.try_iter());
        let (mut arrived, mut switch) = (0, None);
        let requests = merge(std::iter::from_fn(|| {
            loop {
                match messages.next()? {
                    Message::Request(request) => {
                        arrived += 1;
                        return Some(request);
                    }
                    Message::Switched(s) => {
                        switch = Some(s);
                        return None;
                    }
                    Message::Wake => {}
                }
            }
        }));
        let merged = arrived - requests.len() as u64;
        self.shared.merged.fetch_add(merged, Ordering::Relaxed);
        (requests, switch)
    }

    /// The result of `request`, and why the chip is lost if it is.
    fn perform<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        held: &mut Held,
        request: &Request,
    ) -> (Result<(), Error>, Option<String>) {
        if self.closing() {
            return (Err(Error::Closed), None);
        }
        let texts = held.texts;
        let mut begun = false;
        let mut actions = request.actions.iter().flat_map(|a| pieces(*a));
        let settled = self.settle(chip, held);
        let done = settled.and_then(|()| {
            actions.try_for_each(|action| {
                if self.closing() {
                    return Err(Error::Closed.into());
                }
                if request.stops < self.shared.stops.load(Ordering::Relaxed) || request.unwanted() {
                    return Err(Error::Stopped.into());
                }
                begun = true;
                self.carry_out(chip, held, action)
            })
        });
        let Err(Failure { error, mut lost }) = done else {
            return (Ok(()), None);
        };
        if begun {
            request.actions.iter().for_each(|a| held.let_go(*a));
        }
        held.texts = texts.saturating_sub(request.ends_texts());
        if lost.is_none() {
            // Tried again before the next request if this fails.
            let settled = self.settle(chip, held);
            lost = settled.err().and_then(|failure| failure.lost);
        }
        (Err(error), lost)
    }

    fn carry_out<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        held: &mut Held,
        action: Action,
    ) -> Result<(), Failure> {
        match action {
            Action::CapsLockOff => {
                held.texts += 1;
                if self.caps_lock(chip)? {
                    held.caps_lock_was_on = true;
                    if !self.turn_caps_lock(chip, held, false)? {
                        return Err(Error::CapsLock.into());
                    }
                }
                Ok(())
            }
            Action::CapsLockBack => {
                held.texts = held.texts.saturating_sub(1);
                match self.settle(chip, held) {
                    // Tried again soon: the text is typed.
                    Err(Failure { lost: None, .. }) => Ok(()),
                    settled => settled,
                }
            }
            _ => {
                if let Some(report) = held.leave(action) {
                    self.report(chip, held, report)?;
                }
                for report in held.apply(action)? {
                    self.report(chip, held, report)?;
                    *self.shared.taken.lock().unwrap() = Some(Instant::now());
                }
                Ok(())
            }
        }
    }

    /// Returns once the chip has taken `report`, which `held` agrees with.
    fn report<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        held: &mut Held,
        report: Report,
    ) -> Result<(), Failure> {
        let sent = chip.send(report);
        self.count(chip);
        held.unsure |= sent.is_err();
        Ok(sent?)
    }

    /// Like [`Worker::settle`], but not while the target sleeps, which that could
    /// end. The error is why the chip is lost; another one is left for later.
    fn settle_awake<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        held: &mut Held,
        info: Info,
    ) -> Result<(), String> {
        if !info.connected {
            return Ok(());
        }
        let failure = self.settle(chip, held).err();
        failure.and_then(|f| f.lost).map_or(Ok(()), Err)
    }

    /// Tell the chip what is down, unless it is known to have that, and turn Caps
    /// Lock on again if no text needs it off any more.
    fn settle<T: Transport>(&self, chip: &mut Chip<T>, held: &mut Held) -> Result<(), Failure> {
        if held.unsure {
            self.report(chip, held, held.mouse(0))?;
            self.report(chip, held, Report::Keyboard(held.keyboard))?;
            held.unsure = false;
        }
        if held.owes_caps_lock() {
            if !self.caps_lock(chip)? && !self.turn_caps_lock(chip, held, true)? {
                tracing::warn!(target: "input", "the target's Caps Lock did not go on again");
            }
            held.caps_lock_was_on = false;
        }
        Ok(())
    }

    /// Whether it is on, as far as the target sees the keyboard.
    fn caps_lock<T: Transport>(&self, chip: &mut Chip<T>) -> Result<bool, Failure> {
        let info = self.ask(chip)?;
        Ok(info.connected && info.caps_lock)
    }

    /// Press the key; whether the target's Caps Lock is as wanted then.
    fn turn_caps_lock<T: Transport>(
        &self,
        chip: &mut Chip<T>,
        held: &mut Held,
        on: bool,
    ) -> Result<bool, Failure> {
        let mut key = chord(&[CAPS_LOCK]).into_iter();
        let pressed = key.try_for_each(|action| self.carry_out(chip, held, action));
        let turned = pressed.and_then(|()| {
            let until = Instant::now() + LOCK_WAIT;
            while self.caps_lock(chip)? != on {
                if self.closing() || Instant::now() >= until {
                    return Ok(false);
                }
                thread::sleep(LOOK_EVERY);
            }
            Ok(true)
        });
        if turned.is_err() {
            held.let_go(Action::Key {
                usage: CAPS_LOCK,
                down: false,
            });
            // The key may have worked, and whoever asks next has to see that.
            thread::sleep(LOCK_SHOWS);
        }
        turned
    }

    /// Answer requests with `error` until the link is switched or `time` is over.
    fn refuse(&self, error: &Error, time: Option<Duration>) -> Next {
        let until = time.map(|t| Instant::now() + t);
        while !self.closing() {
            let message = match until {
                Some(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    self.inbox.recv_timeout(left)
                }
                None => self.inbox.recv().map_err(RecvTimeoutError::from),
            };
            match message {
                Ok(Message::Request(request)) => request.answer(&Err(error.clone())),
                Ok(Message::Switched(switch)) => return Next::Follow(Some(switch.answer)),
                Ok(Message::Wake) => {}
                Err(RecvTimeoutError::Timeout) => return Next::Follow(None),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Next::End
    }

    fn closing(&self) -> bool {
        self.shared.closing.load(Ordering::Relaxed)
    }

    fn count<T: Transport>(&self, chip: &Chip<T>) {
        *self.shared.counters.lock().unwrap() = chip.counters();
    }

    fn set(&self, new: State) {
        let mut state = self.shared.state.lock().unwrap();
        if *state == new {
            return;
        }
        match (&*state, &new) {
            (State::Ready(before), State::Ready(now)) => {
                if before.connected != now.connected {
                    let connected = now.connected;
                    tracing::info!(target: "input", connected, "the target's side changed");
                }
            }
            (_, State::Ready(info)) => {
                let (target_connected, version) = (info.connected, info.version);
                tracing::info!(target: "input", target_connected, version, "keyboard and mouse ready");
            }
            (_, State::Unavailable(why)) => {
                tracing::warn!(target: "input", error = %why, "no keyboard and mouse");
            }
            (_, State::Disconnected) => {
                tracing::info!(target: "input", "keyboard and mouse disconnected");
            }
        }
        *state = new;
        drop(state);
        (self.notify)();
    }
}

/// Why an action was not carried out.
struct Failure {
    error: Error,
    /// Why the chip is lost, if it is.
    lost: Option<String>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure { error, lost: None }
    }
}

impl From<ch9329::Error> for Failure {
    fn from(e: ch9329::Error) -> Failure {
        let why = e.to_string();
        let lost = matches!(e, ch9329::Error::Transport(_)).then(|| why.clone());
        Failure {
            error: Error::NotTaken(why),
            lost,
        }
    }
}

/// Whether it presses a lock key.
fn is_lock(action: &Action) -> bool {
    let Action::Key { usage, down: true } = *action else {
        return false;
    };
    [CAPS_LOCK, NUM_LOCK, SCROLL_LOCK].contains(&usage)
}

fn answer(to: Option<Answer>, result: Result<(), Error>) {
    if let Some(to) = to {
        // Fails when the sender does not wait.
        let _ = to.send(result);
    }
}

impl Request {
    /// By all who sent it.
    fn unwanted(&self) -> bool {
        let unwanted = |s: &Asked| s.unwanted.load(Ordering::Relaxed);
        self.senders.iter().all(unwanted)
    }

    /// How many texts of earlier requests it ends.
    fn ends_texts(&self) -> u32 {
        let count = |of| self.actions.iter().filter(|a| **a == of).count() as u32;
        count(Action::CapsLockBack).saturating_sub(count(Action::CapsLockOff))
    }

    fn answer(&self, result: &Result<(), Error>) {
        for sender in &self.senders {
            // Fails when the sender does not wait.
            let _ = sender.answer.send(result.clone());
        }
    }
}

/// Join motions that follow each other: only the last place counts, and steps
/// add up. Nothing else is joined, so no click or key is lost or moved.
fn merge(requests: impl IntoIterator<Item = Request>) -> Vec<Request> {
    let mut merged: Vec<Request> = Vec::new();
    for mut next in requests {
        if let Some(last) = merged.last_mut()
            && let Some(joined) = join(&last.actions, &next.actions)
        {
            last.actions = vec![joined];
            last.senders.append(&mut next.senders);
            last.stops = next.stops;
        } else {
            merged.push(next);
        }
    }
    merged
}

/// The one motion that does what `first` and `then` do, if both are motions.
fn join(first: &[Action], then: &[Action]) -> Option<Action> {
    match (first, then) {
        ([Action::MoveTo { .. }], [to @ Action::MoveTo { .. }]) => Some(*to),
        ([Action::MoveBy { dx: x0, dy: y0 }], [Action::MoveBy { dx: x1, dy: y1 }]) => {
            Some(Action::MoveBy {
                dx: x0.saturating_add(*x1),
                dy: y0.saturating_add(*y1),
            })
        }
        _ => None,
    }
}

/// What is to be down on the target. It outlasts a connection to the chip.
#[derive(Default)]
struct Held {
    keyboard: Keyboard,
    buttons: Buttons,
    pointer: Pointer,
    /// The chip may have something else down: it did not take a report, or was
    /// not told yet.
    unsure: bool,
    /// Those that are between their [`Action::CapsLockOff`] and
    /// [`Action::CapsLockBack`]. A command can type between two strokes of the
    /// window.
    texts: u32,
    /// Before the first of them, and it has not been turned on again.
    caps_lock_was_on: bool,
}

/// The chip is two mice to the target, each with buttons of its own.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Pointer {
    #[default]
    Relative,
    At {
        x: u16,
        y: u16,
    },
}

impl Held {
    /// Nothing, on a chip that was connected to anew and may have anything down.
    fn anew(&self) -> Held {
        // A button is let go of on the mouse that may still have it, at its place.
        let pointer = match self.unsure || self.buttons != Buttons::NONE {
            true => self.pointer,
            false => Pointer::default(),
        };
        Held {
            pointer,
            unsure: true,
            ..Held::default()
        }
    }

    fn owes_caps_lock(&self) -> bool {
        self.caps_lock_was_on && self.texts == 0
    }

    fn is_anything_down(&self) -> bool {
        self.keyboard != Keyboard::default() || self.buttons != Buttons::NONE
    }

    /// What `action` presses is up again, once [`Worker::settle`] told the chip.
    fn let_go(&mut self, action: Action) {
        match action {
            Action::Key { usage, .. } => self.apply_later(Action::Key { usage, down: false }),
            Action::Button { button, .. } => self.apply_later(Action::Button {
                button,
                down: false,
            }),
            Action::ReleaseAll => self.apply_later(action),
            _ => {}
        }
    }

    /// Like [`Held::apply`], but [`Worker::settle`] tells the chip.
    fn apply_later(&mut self, action: Action) {
        let reports = self.apply(action);
        self.unsure |= reports.is_ok_and(|r| !r.is_empty());
    }

    /// The reports that carry out `action`, behind that of [`Held::leave`]; none
    /// if it changes nothing.
    fn apply(&mut self, action: Action) -> Result<Vec<Report>, Error> {
        let changed = match action {
            Action::Key { usage, down: true } => {
                let pressed = self.keyboard.press(usage);
                return match pressed.map_err(|Full| Error::TooManyKeys)? {
                    true => Ok(vec![Report::Keyboard(self.keyboard)]),
                    false => Ok(Vec::new()),
                };
            }
            Action::Key { usage, down: false } => {
                let released = self.keyboard.release(usage);
                released.then_some(Report::Keyboard(self.keyboard))
            }
            Action::Button { button, down } => {
                let changed = self.buttons.set(button, down);
                changed.then(|| self.mouse(0))
            }
            Action::Wheel(notches) => (notches != 0).then(|| self.mouse(notches)),
            Action::MoveTo { x, y } => {
                self.pointer = Pointer::At { x, y };
                Some(self.mouse(0))
            }
            Action::MoveBy { dx: 0, dy: 0 } => None,
            Action::MoveBy { dx, dy } => {
                self.pointer = Pointer::Relative;
                let step = |(dx, dy)| Report::Relative {
                    buttons: self.buttons,
                    dx,
                    dy,
                    wheel: 0,
                };
                return Ok(steps(dx, dy).map(step).collect());
            }
            Action::ReleaseAll => {
                let keys = std::mem::take(&mut self.keyboard) != Keyboard::default();
                let buttons = std::mem::take(&mut self.buttons) != Buttons::NONE;
                let keyboard = keys.then_some(Report::Keyboard(self.keyboard));
                let mouse = buttons.then(|| self.mouse(0));
                return Ok(keyboard.into_iter().chain(mouse).collect());
            }
            // Up to the target's Caps Lock, which is not known here.
            Action::CapsLockOff | Action::CapsLockBack => None,
        };
        Ok(changed.into_iter().collect())
    }

    /// The mouse in use, where it is.
    fn mouse(&self, wheel: i8) -> Report {
        let buttons = self.buttons;
        match self.pointer {
            Pointer::At { x, y } => Report::Absolute {
                buttons,
                x,
                y,
                wheel,
            },
            Pointer::Relative => Report::Relative {
                buttons,
                dx: 0,
                dy: 0,
                wheel,
            },
        }
    }

    /// Lets go of the buttons on the mouse in use if `action` moves the other
    /// one, which gets them with its next report. The chip has to have taken this
    /// before that: only the mouse in use is told again.
    fn leave(&self, action: Action) -> Option<Report> {
        let stays = match action {
            Action::MoveTo { .. } => self.pointer != Pointer::Relative,
            Action::MoveBy { dx, dy } => self.pointer == Pointer::Relative || (dx, dy) == (0, 0),
            _ => true,
        };
        let released = Held {
            buttons: Buttons::NONE,
            ..*self
        };
        (!stays && self.buttons != Buttons::NONE).then(|| released.mouse(0))
    }
}

/// `action` in parts of one step each, so that a long way can be stopped.
fn pieces(action: Action) -> impl Iterator<Item = Action> {
    let (whole, way) = match action {
        Action::MoveBy { dx, dy } => (None, (dx, dy)),
        _ => (Some(action), (0, 0)),
    };
    let step = |(dx, dy): (i8, i8)| Action::MoveBy {
        dx: dx.into(),
        dy: dy.into(),
    };
    whole.into_iter().chain(steps(way.0, way.1).map(step))
}

/// A motion in steps that fit a report.
fn steps(mut dx: i32, mut dy: i32) -> impl Iterator<Item = (i8, i8)> {
    std::iter::from_fn(move || {
        if (dx, dy) == (0, 0) {
            return None;
        }
        let step = |d: i32| d.clamp(-127, 127);
        let (x, y) = (step(dx), step(dy));
        (dx, dy) = (dx - x, dy - y);
        Some((x as i8, y as i8))
    })
}

impl diag::Sample for Input {
    fn sample(&self, out: &mut diag::Snapshot) {
        match self.state() {
            State::Unavailable(why) => {
                out.flag("ready", false);
                out.text("error", why);
            }
            State::Disconnected => {
                out.flag("ready", false);
                out.text("error", "disconnected on request");
            }
            State::Ready(info) => {
                out.flag("ready", true);
                out.text("chip_version", format!("{:#04x}", info.version));
                out.flag("target_connected", info.connected);
                out.flag("num_lock", info.num_lock);
                out.flag("caps_lock", info.caps_lock);
                out.flag("scroll_lock", info.scroll_lock);
            }
        }
        let c = *self.shared.counters.lock().unwrap();
        out.counter("commands", c.commands);
        out.counter("answers", c.answers);
        out.counter("answer_us", c.answer_us);
        out.ratio("answer_ms", "answer_us", "answers", 1e-3);
        out.counter("refused", c.refused);
        out.counter("unanswered", c.unanswered);
        out.counter("damaged", c.damaged);
        out.counter("merged", self.shared.merged.load(Ordering::Relaxed));
    }
}

#[cfg(test)]
mod tests;
