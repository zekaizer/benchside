use std::sync::OnceLock;

use super::*;
use usb::Location;

/// What a test sees and steers of the fake USB.
#[derive(Default)]
struct Plugs {
    attached: Vec<Unit>,
    /// So many more looks without a stream do not find the first of them, as on
    /// macOS after a device was given back.
    away: usize,
    /// Opening fails with this.
    broken: Option<String>,
    /// Another program has it for so many more tries to open it.
    busy: usize,
    /// The drivers of the OS hold every unit.
    not_set_up: bool,
    /// Every unit opened, in order.
    opened: Vec<String>,
    /// Streams running now.
    running: usize,
    /// Ends the newest stream.
    end: Option<OnEnd>,
    signal: Option<Signal>,
    /// How often the signal was read in a stream.
    looks: usize,
    /// Of the newest stream.
    publisher: Option<picture::Publisher>,
    /// Every brightness that the chip got, in order.
    brightness: Vec<i8>,
    /// Whether each change after the start knew what the chip had.
    known: Vec<bool>,
    /// The chip refuses new settings.
    stubborn: bool,
    /// Nobody knows how to change the chip's settings.
    fixed: bool,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Plugs>>);

struct Running(Fake);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().running -= 1;
    }
}

impl CaptureChip for Fake {
    fn adjust(
        &mut self,
        old: Option<&PictureSettings>,
        new: &PictureSettings,
    ) -> Result<(), String> {
        let mut p = self.0.lock().unwrap();
        if p.stubborn {
            return Err("refused".into());
        }
        p.brightness.push(new.brightness);
        p.known.push(old.is_some());
        Ok(())
    }

    fn signal(&mut self) -> Result<Option<Signal>, String> {
        let mut p = self.0.lock().unwrap();
        p.looks += 1;
        match p.stubborn {
            true => Err("refused".into()),
            false => Ok(p.signal),
        }
    }
}

struct Nothing;
impl diag::Sample for Nothing {
    fn sample(&self, _: &mut diag::Snapshot) {}
}

impl Bus for Fake {
    fn list(&mut self) -> Result<Vec<Unit>, String> {
        let mut p = self.0.lock().unwrap();
        if p.away > 0 && p.running == 0 {
            p.away -= 1;
            return Ok(p.attached.iter().skip(1).cloned().collect());
        }
        Ok(p.attached.clone())
    }

    fn is_set_up(&mut self, _: &Unit) -> Result<bool, String> {
        Ok(!self.0.lock().unwrap().not_set_up)
    }

    fn open(
        &mut self,
        unit: &Unit,
        mode: Option<Mode>,
        settings: PictureSettings,
        on_end: OnEnd,
    ) -> Result<Stream, OpenError> {
        let mut p = self.0.lock().unwrap();
        p.opened.push(unit.serial.clone().unwrap_or_default());
        if let Some(e) = &p.broken {
            return Err(OpenError::Other(e.clone()));
        }
        if p.busy > 0 {
            p.busy -= 1;
            return Err(OpenError::Busy("busy".into()));
        }
        p.running += 1;
        p.end = Some(on_end);
        if !p.fixed {
            p.brightness.push(settings.brightness);
        }
        let no_chip = || Err::<ch9329::Chip<ch9329::Ch343>, _>("none".into());
        let (keyboard, input) = input::start(no_chip, input::Link::default(), Arc::new(|| {}));
        let silent = |_: sound::Feed, _: OnEnd| Err("none".into());
        let (speaker, sound) = sound::start(silent, Arc::new(|| {}));
        let (publisher, picture) = picture::channel(16, 16);
        p.publisher = Some(publisher);
        Ok(Stream {
            input,
            sound,
            mode: mode.unwrap_or(MODES[0]),
            modes: MODES.into(),
            picture,
            counters: Arc::new(Nothing),
            parts: Arc::new([]),
            source: p.signal,
            chip: Box::new(self.clone()),
            adjustable: !p.fixed,
            settings: (!p.fixed).then_some(settings),
            _running: Box::new((keyboard, speaker, Running(self.clone()))),
        })
    }
}

const fn mode(fps: f64) -> Mode {
    Mode {
        width: 16,
        height: 16,
        fps,
    }
}

const MODES: [Mode; 2] = [mode(60.0), mode(30.0)];

fn unit(serial: &str, port: u8) -> Unit {
    Unit {
        serial: Some(serial.into()),
        location: Location {
            bus: "01".into(),
            ports: vec![port],
        },
    }
}

struct Bench {
    usb: Fake,
    device: Device,
    /// At every change: the state then, described by [`name`].
    changed: Receiver<String>,
}

impl Bench {
    fn new(attached: &[Unit], wanted: Wanted) -> Bench {
        Bench::with(attached, wanted, ())
    }

    fn with(attached: &[Unit], wanted: Wanted, memory: impl Memory + 'static) -> Bench {
        let usb = Fake::default();
        usb.0.lock().unwrap().attached = attached.to_vec();
        let (tx, changed) = mpsc::channel();
        let tx = Mutex::new(tx);
        let handle = Arc::new(OnceLock::<Handle>::new());
        let started = handle.clone();
        let notify: Notify = Arc::new(move || {
            let state = started.get().map(|h| name(&h.state()));
            let _ = tx.lock().unwrap().send(state.unwrap_or_default());
        });
        let device = Device::on(usb.clone(), wanted, Box::new(memory), notify);
        let _ = handle.set(device.handle());
        Bench {
            usb,
            device,
            changed,
        }
    }

    fn plug(&self, attached: &[Unit]) {
        self.usb.0.lock().unwrap().attached = attached.to_vec();
    }

    fn end_stream(&self, why: &str) {
        let end = self.usb.0.lock().unwrap().end.take().expect("a stream");
        end(why.into());
    }

    /// Wait until the state, described by [`name`], is `want`.
    #[track_caller]
    fn until(&self, want: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let now = name(&self.device.state());
            if now == want {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if self.changed.recv_timeout(left).is_err() {
                panic!("state is {now:?}, not {want:?}");
            }
        }
    }

    /// Wait until the state changes to `want`, and give those before it.
    #[track_caller]
    fn states_until(&self, want: &str) -> Vec<String> {
        let mut seen = Vec::new();
        loop {
            match self.changed.recv_timeout(Duration::from_secs(5)) {
                Ok(state) if state == want => return seen,
                Ok(state) => seen.push(state),
                Err(_) => panic!("never {want:?}, only {seen:?}"),
            }
        }
    }
}

fn name(s: &State) -> String {
    match s {
        State::Waiting(_) => "waiting".into(),
        State::Choose(u) => format!("choose of {}", u.len()),
        State::Opening(_) => "opening".into(),
        State::NotSetUp(_) => "not set up".into(),
        State::Lent(_) => "lent".into(),
        State::Live(l) => format!(
            "live {} #{}",
            l.unit.serial.as_deref().unwrap_or("-"),
            l.generation
        ),
        State::Failed { unit, why } => {
            let serial = unit.as_ref().and_then(|u| u.serial.as_deref());
            format!("failed {}: {why}", serial.unwrap_or("-"))
        }
    }
}

#[test]
fn the_only_device_goes_live_as_soon_as_it_is_attached() {
    let b = Bench::new(&[], Wanted::Any);
    assert_eq!(name(&b.device.state()), "waiting");
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
}

#[test]
fn with_several_devices_none_is_opened_until_one_is_named() {
    let both = [unit("A", 1), unit("B", 2)];
    let b = Bench::new(&both, Wanted::Any);
    b.until("choose of 2");
    assert!(b.usb.0.lock().unwrap().opened.is_empty());
    b.device.handle().choose(both[1].clone());
    b.until("live B #1");
}

#[test]
fn an_unplugged_device_is_taken_again_and_no_other() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    b.plug(&[unit("B", 1)]);
    b.end_stream("unplugged");
    b.until("waiting");
    assert_eq!(b.usb.0.lock().unwrap().running, 0);
    b.plug(&[unit("B", 1), unit("A", 3)]);
    b.until("live A #2");
    assert_eq!(b.usb.0.lock().unwrap().opened, ["A", "A"]);
}

#[test]
fn the_unit_that_was_in_use_stays_the_wanted_one_if_its_twin_is_found() {
    let twins = [unit("A", 1), unit("A", 2)];
    let b = Bench::new(&twins[..1], Wanted::Unit(twins[0].clone()));
    b.until("live A #1");
    b.usb.0.lock().unwrap().broken = Some("busy".into());
    b.plug(&twins[1..]);
    b.end_stream("unplugged");
    b.until("failed A: busy");
    let device = b.device.handle();
    assert!(matches!(device.state(), State::Failed { unit: Some(u), .. } if u == twins[1]));
    assert_eq!(device.wanted(), Wanted::Unit(twins[0].clone()));
}

#[track_caller]
fn in_use(b: &Bench) -> Unit {
    match b.device.state() {
        State::Live(live) => live.unit,
        other => panic!("{other}"),
    }
}

#[test]
fn a_twin_that_was_attached_too_does_not_take_the_place_of_an_unplugged_device() {
    let twins = [unit("A", 1), unit("A", 2)];
    let b = Bench::new(&twins, Wanted::Unit(twins[0].clone()));
    b.until("live A #1");
    b.plug(&twins[1..]);
    b.end_stream("unplugged");
    b.until("waiting");
    // Both can be gone for a while, as when a hub is unplugged.
    for attached in [&[], &twins[1..]] {
        b.plug(attached);
        let device = b.device.handle();
        device.reopen();
        // Answered after the look.
        assert!(device.set_picture_settings(brightness(0)).recv().is_err());
        assert_eq!(name(&device.state()), "waiting");
    }
    // It is still followed to another port, and back.
    b.plug(&[twins[1].clone(), unit("A", 3)]);
    b.until("live A #2");
    assert_eq!(in_use(&b), unit("A", 3));
    b.plug(&twins);
    b.device.handle().reopen();
    b.until("live A #3");
    assert_eq!(in_use(&b), twins[0]);
}

#[test]
fn a_twin_that_was_plugged_in_later_is_not_opened_when_the_device_is_opened_again() {
    let twins = [unit("A", 1), unit("A", 2)];
    let ways: [fn(&Handle); 2] = [|d| d.use_mode(MODES[1]), Handle::reopen];
    for again in ways {
        let b = Bench::new(&twins[..1], Wanted::Any);
        b.until("live A #1");
        never_unplugged(&b, "live A #2", |usb, device| {
            usb.attached = twins.to_vec();
            usb.away = 1;
            again(device);
        });
        assert_eq!(in_use(&b), twins[0]);
    }
}

#[test]
fn another_device_can_be_chosen_while_one_is_in_use() {
    let both = [unit("A", 1), unit("B", 2)];
    let b = Bench::new(&both[..1], Wanted::Any);
    b.until("live A #1");
    b.plug(&both);
    b.device.handle().choose(both[1].clone());
    b.until("live B #2");
    assert_eq!(
        b.usb.0.lock().unwrap().running,
        1,
        "the first one is closed"
    );
    // The one in use goes on.
    b.device.handle().choose(both[1].clone());
    b.device.handle().choose(both[0].clone());
    b.until("live A #3");
}

#[test]
fn another_device_can_be_chosen_after_a_failure() {
    let both = [unit("A", 1), unit("B", 2)];
    let b = Bench::new(&[], Wanted::Serial("A".into()));
    b.usb.0.lock().unwrap().broken = Some("busy".into());
    b.plug(&both);
    b.until("failed A: busy");
    b.device.handle().choose(both[1].clone());
    b.until("failed B: busy");
    b.usb.0.lock().unwrap().broken = None;
    b.until("live B #1");
}

#[test]
fn the_attached_devices_are_known_while_one_is_in_use() {
    let both = [unit("A", 1), unit("B", 2)];
    let b = Bench::new(&both[..1], Wanted::Any);
    b.until("live A #1");
    let device = b.device.handle();
    assert_eq!(device.attached(), both[..1]);
    b.plug(&both);
    while b.changed.try_recv().is_ok() {}
    device.look_around();
    let told = b.changed.recv_timeout(Duration::from_secs(5));
    assert!(told.is_ok(), "nobody is told");
    assert_eq!(device.attached(), both);
}

#[test]
fn a_device_that_cannot_be_opened_says_why_and_is_tried_again() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().broken = Some("busy".into());
    b.plug(&[unit("A", 1)]);
    b.until("failed A: busy");
    b.usb.0.lock().unwrap().broken = None;
    b.until("live A #1");
}

#[test]
fn a_device_that_another_program_lets_go_of_is_opened_soon() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().busy = BUSY_TRIES;
    b.plug(&[unit("A", 1)]);
    let plugged = Instant::now();
    b.until("live A #1");
    assert!(plugged.elapsed() < RETRY_AFTER, "{:?}", plugged.elapsed());
}

#[test]
fn a_device_that_another_program_keeps_is_tried_a_few_times_and_then_says_so() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().busy = usize::MAX;
    b.plug(&[unit("A", 1)]);
    b.until("failed A: busy");
    std::thread::sleep(BUSY_AGAIN_AFTER * 5);
    assert_eq!(b.usb.0.lock().unwrap().opened.len(), 1 + BUSY_TRIES);
    b.usb.0.lock().unwrap().busy = 0;
    b.until("live A #1");
    // It counts anew after it was in use.
    b.usb.0.lock().unwrap().busy = BUSY_TRIES;
    let asked = Instant::now();
    b.device.handle().use_mode(MODES[1]);
    b.until("live A #2");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
}

#[test]
fn another_device_gets_its_own_tries() {
    let both = [unit("A", 1), unit("B", 2)];
    let b = Bench::new(&[], Wanted::Serial("A".into()));
    b.usb.0.lock().unwrap().busy = usize::MAX;
    b.plug(&both);
    b.until("failed A: busy");
    b.usb.0.lock().unwrap().busy = BUSY_TRIES;
    let asked = Instant::now();
    b.device.handle().choose(both[1].clone());
    b.until("live B #1");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
}

#[test]
fn changes_of_the_bars_and_of_the_settings_are_told_once() {
    let mut usb = Fake::default();
    let (events, _inbox) = mpsc::channel();
    let mut worker = Worker {
        bus: usb.clone(),
        wanted: Arc::new(Mutex::new(Wanted::Any)),
        mode: None,
        settings: Arc::default(),
        attached: Arc::default(),
        beside: Vec::new(),
        memory: Box::new(()),
        settings_of: None,
        state: Arc::new(Mutex::new(State::Waiting(Wanted::Any))),
        events,
        notify: Arc::new(|| {}),
        started: 0,
        looked_for: None,
        noted: (None, None),
        busy: 0,
    };
    let opened = usb.open(&unit("A", 1), None, brightness(1), Box::new(|_| {}));
    let mut stream = opened.ok().expect("a stream");
    let levels = stream.picture.relevel(&brightness(0), || Ok::<_, ()>(()));
    levels.unwrap();
    let mut publisher = usb.0.lock().unwrap().publisher.take().unwrap();
    let recorder = diag::events::Recorder::new(Instant::now(), tracing::Level::INFO, 9, 9, None);
    let log = recorder.log();
    tracing::subscriber::with_default(recorder, || {
        worker.watch(&mut stream);
        worker.watch(&mut stream);
        // Four black columns at each side.
        let row = (0..16).flat_map(|x| [if (4..12).contains(&x) { 200 } else { 16 }, 128]);
        publisher.publish(&mut row.collect::<Vec<u8>>().repeat(16));
        stream.settings = Some(brightness(2));
        worker.watch(&mut stream);
        // Not known after a failure.
        stream.settings = None;
        worker.watch(&mut stream);
    });
    let told: Vec<_> = log
        .events()
        .iter()
        .map(|e| format!("{} {}", e.message, e.fields[0].1))
        .collect();
    let wanted = [
        "black bars none",
        "picture settings 1",
        "black bars 8x16 at 4,0",
        "picture settings 2",
    ];
    assert_eq!(told, wanted);
}

#[test]
fn closing_stops_the_stream() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    let usb = b.usb.clone();
    drop(b.device);
    assert_eq!(usb.0.lock().unwrap().running, 0);
}

#[test]
fn a_mode_stays_in_use_once_it_was_asked_for() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    let mode = || match b.device.state() {
        State::Live(live) => live.mode,
        other => panic!("{other}"),
    };
    assert_eq!(mode(), MODES[0]);
    b.device.handle().use_mode(MODES[1]);
    b.until("live A #2");
    assert_eq!(mode(), MODES[1]);
    assert_eq!(b.usb.0.lock().unwrap().running, 1);
    b.plug(&[]);
    b.end_stream("unplugged");
    b.until("waiting");
    b.plug(&[unit("A", 1)]);
    b.until("live A #3");
    assert_eq!(mode(), MODES[1]);
}

#[test]
fn another_mode_is_tried_at_once_after_a_failure() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().broken = Some("busy".into());
    b.plug(&[unit("A", 1)]);
    b.until("failed A: busy");
    b.usb.0.lock().unwrap().broken = None;
    let asked = Instant::now();
    b.device.handle().use_mode(MODES[1]);
    b.until("live A #1");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
}

#[test]
fn a_device_is_opened_again_when_asked() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    b.device.handle().use_mode(MODES[1]);
    b.until("live A #2");
    b.device.handle().reopen();
    b.until("live A #3");
    assert_eq!(b.usb.0.lock().unwrap().running, 1, "the old one is closed");
    match b.device.state() {
        State::Live(live) => assert_eq!(live.mode, MODES[1], "in the same mode"),
        other => panic!("{other}"),
    }
}

/// The device's thread stops at the fake USB until `ask` is done, so that nothing
/// happens between two requests.
#[track_caller]
fn never_unplugged(b: &Bench, want: &str, ask: impl FnOnce(&mut Plugs, &Handle)) {
    let mut plugs = b.usb.0.lock().unwrap();
    ask(&mut plugs, &b.device.handle());
    drop(plugs);
    let states = b.states_until(want);
    assert!(!states.contains(&"waiting".into()), "{states:?}");
    assert_eq!(b.usb.0.lock().unwrap().away, 0, "it was missed");
}

#[test]
fn a_device_that_is_missing_after_its_mode_changed_is_not_unplugged() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    never_unplugged(&b, "live A #2", |usb, device| {
        usb.away = 1;
        device.use_mode(MODES[1]);
    });
}

#[test]
fn a_device_that_is_missing_after_it_failed_in_a_mode_is_not_unplugged() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    b.usb.0.lock().unwrap().broken = Some("no".into());
    b.device.handle().use_mode(MODES[1]);
    b.until("failed A: no");
    never_unplugged(&b, "live A #2", |usb, device| {
        usb.broken = None;
        usb.away = 1;
        device.use_mode(MODES[0]);
    });
}

#[test]
fn a_device_that_is_missing_after_it_was_closed_to_open_it_again_is_not_unplugged() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    never_unplugged(&b, "live A #2", |usb, device| {
        usb.away = 1;
        device.reopen();
    });
    // As with a double click.
    never_unplugged(&b, "live A #3", |usb, device| {
        usb.away = 2;
        device.reopen();
        device.reopen();
    });
}

#[test]
fn a_device_that_is_unplugged_while_its_mode_changes_is_waited_for() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    b.plug(&[]);
    b.device.handle().use_mode(MODES[1]);
    b.until("waiting");
    b.plug(&[unit("A", 1)]);
    b.until("live A #2");
}

#[test]
fn an_unplugged_device_is_not_said_to_be_opened_when_asked() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    b.plug(&[]);
    b.end_stream("unplugged");
    b.until("waiting");
    let device = b.device.handle();
    device.reopen();
    // Answered after the look.
    assert!(device.set_picture_settings(brightness(0)).recv().is_err());
    assert_eq!(name(&device.state()), "waiting");
}

#[test]
fn a_device_that_failed_is_tried_at_once_when_asked() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().busy = usize::MAX;
    b.plug(&[unit("A", 1)]);
    b.until("failed A: busy");
    b.usb.0.lock().unwrap().busy = BUSY_TRIES;
    let asked = Instant::now();
    b.device.handle().reopen();
    b.until("live A #1");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
}

#[test]
fn a_device_that_is_not_set_up_is_not_opened() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().not_set_up = true;
    b.plug(&[unit("A", 1)]);
    b.until("not set up");
    assert!(b.usb.0.lock().unwrap().opened.is_empty());
    // Set up elsewhere.
    b.usb.0.lock().unwrap().not_set_up = false;
    b.until("live A #1");
}

#[test]
fn a_device_is_closed_while_it_is_lent_and_then_used_again() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    let (usb, (tx, seen)) = (b.usb.clone(), mpsc::channel());
    let (go, wait) = mpsc::channel::<()>();
    b.device.handle().lend(move |unit| {
        let mut plugs = usb.0.lock().unwrap();
        plugs.not_set_up = true;
        tx.send((unit.clone(), plugs.running)).unwrap();
        drop(plugs);
        wait.recv().unwrap();
    });
    assert_eq!(seen.recv().unwrap(), (unit("A", 1), 0));
    b.until("lent");
    go.send(()).unwrap();
    b.until("not set up");
    let usb = b.usb.clone();
    let set_up = move |_: &Unit| usb.0.lock().unwrap().not_set_up = false;
    let asked = Instant::now();
    b.device.handle().lend(set_up);
    b.until("live A #2");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "used at once");
}

#[test]
fn nothing_is_lent_without_a_device() {
    let b = Bench::new(&[], Wanted::Any);
    let (tx, called) = mpsc::channel();
    b.device.handle().lend(move |_| tx.send(()).unwrap());
    assert!(called.recv().is_err(), "dropped without a call");
    assert_eq!(name(&b.device.state()), "waiting");
}

fn brightness(brightness: i8) -> PictureSettings {
    PictureSettings {
        brightness,
        ..Default::default()
    }
}

#[test]
fn picture_settings_reach_the_chip_and_every_later_stream() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    let device = b.device.handle();
    let seen = || b.usb.0.lock().unwrap().brightness.clone();
    let set = |value| device.set_picture_settings(brightness(value)).recv();
    assert_eq!(set(5), Ok(Ok(())));
    assert_eq!(seen(), [0, 5]);
    assert_eq!(set(5), Ok(Ok(())));
    assert_eq!(seen(), [0, 5], "nothing changed");
    device.use_mode(MODES[1]);
    b.until("live A #2");
    assert_eq!(seen(), [0, 5, 5]);
    assert_eq!(device.picture_settings(), brightness(5));
}

#[test]
fn the_picture_is_unchanged_until_somebody_changes_it() {
    let b = Bench::new(&[], Wanted::Any);
    let settings = || b.device.handle().picture_settings();
    assert_eq!(settings(), PictureSettings::UNCHANGED);
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    assert_eq!(settings(), PictureSettings::UNCHANGED);
}

#[test]
fn a_chip_that_takes_no_settings_gets_none() {
    let kept = Kept::default();
    let b = Bench::with(&[], Wanted::Any, kept.clone());
    b.usb.0.lock().unwrap().fixed = true;
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    let device = b.device.handle();
    let set = device.set_picture_settings(brightness(5)).recv();
    assert_eq!(set, Ok(Err(NOT_ADJUSTABLE.into())));
    assert!(b.usb.0.lock().unwrap().brightness.is_empty());
    assert!(kept.all().is_empty());
}

#[test]
fn picture_settings_without_a_device_are_for_the_next_stream() {
    let b = Bench::new(&[], Wanted::Any);
    let device = b.device.handle();
    assert!(device.set_picture_settings(brightness(5)).recv().is_err());
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    assert_eq!(b.usb.0.lock().unwrap().brightness, [5]);
}

/// The brightness of each serial number.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<(String, i8)>>>);

impl Kept {
    fn all(&self) -> Vec<(String, i8)> {
        self.0.lock().unwrap().clone()
    }
}

impl Memory for Kept {
    fn recall(&self, unit: &Unit) -> Option<PictureSettings> {
        let serial = unit.serial.as_ref()?;
        let all = self.0.lock().unwrap();
        let newest = all.iter().rev().find(|(s, _)| s == serial);
        Some(brightness(newest.map_or(0, |(_, b)| *b)))
    }

    fn keep(&self, unit: &Unit, settings: &PictureSettings) {
        let serial = unit.serial.clone().unwrap_or_default();
        self.0.lock().unwrap().push((serial, settings.brightness));
    }
}

#[test]
fn a_device_starts_with_the_picture_settings_kept_for_it() {
    let kept = Kept::default();
    kept.0.lock().unwrap().push(("B".into(), 7));
    kept.0.lock().unwrap().push(("A".into(), -3));
    let b = Bench::with(&[unit("A", 1), unit("B", 2)], Wanted::Any, kept);
    b.until("choose of 2");
    let device = b.device.handle();
    b.usb.0.lock().unwrap().broken = Some("no".into());
    device.choose(unit("A", 1));
    b.until("failed A: no");
    assert_eq!(device.picture_settings(), brightness(-3));
    b.usb.0.lock().unwrap().broken = None;
    device.choose(unit("B", 2));
    b.until("live B #1");
    assert_eq!(b.usb.0.lock().unwrap().brightness, [7]);
    assert_eq!(device.picture_settings(), brightness(7));
}

#[test]
fn new_picture_settings_are_kept_for_the_device() {
    let kept = Kept::default();
    let b = Bench::with(&[unit("A", 1)], Wanted::Any, kept.clone());
    b.until("live A #1");
    let device = b.device.handle();
    let set = |value| device.set_picture_settings(brightness(value)).recv();
    assert_eq!(set(5), Ok(Ok(())));
    assert_eq!(kept.all(), [("A".to_string(), 5)]);
    // Also those that this stream could not get: the next one has them.
    b.usb.0.lock().unwrap().stubborn = true;
    assert_eq!(set(6), Ok(Err("refused".into())));
    b.plug(&[]);
    b.end_stream("unplugged");
    b.until("waiting");
    assert!(set(7).is_err());
    assert_eq!(kept.all()[1..], [("A".to_string(), 6), ("A".into(), 7)]);
}

#[test]
fn after_a_refusal_the_chip_gets_all_settings_again() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    b.until("live A #1");
    let device = b.device.handle();
    let set = |value| device.set_picture_settings(brightness(value)).recv();
    b.usb.0.lock().unwrap().stubborn = true;
    assert_eq!(set(5), Ok(Err("refused".into())));
    b.usb.0.lock().unwrap().stubborn = false;
    // What the chip had before, but a part of the others may have arrived.
    assert_eq!(set(0), Ok(Ok(())));
    assert_eq!(set(1), Ok(Ok(())));
    let plugs = b.usb.0.lock().unwrap();
    assert_eq!(plugs.brightness, [0, 0, 1]);
    assert_eq!(plugs.known, [false, true]);
    drop(plugs);
    assert_eq!(name(&b.device.state()), "live A #1", "still in use");
}

#[test]
fn a_stream_tells_what_the_target_sent_when_it_started() {
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().signal = Some(Signal {
        width: 4096,
        height: 2160,
    });
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    let source = || match b.device.state() {
        State::Live(live) => {
            let mut now = diag::Snapshot::default();
            diag::Sample::sample(&*live, &mut now);
            now.values["source"].to_string()
        }
        state => panic!("{state}"),
    };
    assert_eq!(source(), "4096x2160");
    b.usb.0.lock().unwrap().signal = None;
    b.device.handle().use_mode(MODES[1]);
    b.until("live A #2");
    assert_eq!(source(), "no signal");
}

#[test]
fn another_look_tells_what_the_target_sends_now() {
    let b = Bench::new(&[unit("A", 1)], Wanted::Any);
    let vga = Signal {
        width: 640,
        height: 480,
    };
    let source = || match b.device.state() {
        State::Live(live) => live.source,
        state => panic!("{state}"),
    };
    b.until("live A #1");
    assert_eq!(source(), None);
    b.usb.0.lock().unwrap().signal = Some(vga);
    b.device.handle().look_at_source();
    // Answered after the look.
    let done = b
        .device
        .handle()
        .set_picture_settings(PictureSettings::default());
    done.recv().unwrap().unwrap();
    assert_eq!(source(), Some(vga));

    b.usb.0.lock().unwrap().stubborn = true;
    b.device.handle().look_at_source();
    assert!(matches!(b.device.state(), State::Live(_)));
    assert_eq!(source(), Some(vga), "what was known stays");
}

#[test]
fn the_signal_is_read_once_when_the_picture_goes_black_and_when_it_is_back() {
    let vga = Signal {
        width: 640,
        height: 480,
    };
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().signal = Some(vga);
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    let State::Live(live) = b.device.state() else {
        panic!("not live");
    };
    let mut publisher = b.usb.0.lock().unwrap().publisher.take().unwrap();
    let levels = PictureSettings::default();
    live.picture.relevel(&levels, || Ok::<_, ()>(())).unwrap();
    let mut show = |luma: u8| publisher.publish(&mut vec![luma; 16 * 16 * 2]);
    let looks = || b.usb.0.lock().unwrap().looks;
    // More than long enough for a look.
    let wait = || thread::sleep(6 * SETTLED);
    let source = || match b.device.state() {
        State::Live(live) => live.source,
        state => panic!("{state}"),
    };

    let lacks = || match b.device.state() {
        State::Live(live) => live.lacks_signal(),
        state => panic!("{state}"),
    };

    show(128);
    assert!(!lacks());
    b.usb.0.lock().unwrap().signal = None;
    wait();
    assert_eq!((looks(), source()), (0, Some(vga)), "nobody needs it");
    show(16);
    wait();
    assert_eq!((looks(), source()), (1, None));
    assert!(lacks());
    b.usb.0.lock().unwrap().signal = Some(vga);
    wait();
    assert_eq!((looks(), source()), (1, None), "not regularly");
    show(128);
    assert!(!lacks(), "known before the next look");
    wait();
    assert_eq!((looks(), source()), (2, Some(vga)));
}

#[test]
fn the_signal_is_read_after_a_blank_as_of_another_resolution() {
    let [hd, small] = [(1920, 1080), (800, 600)].map(|(width, height)| Signal { width, height });
    let b = Bench::new(&[], Wanted::Any);
    b.usb.0.lock().unwrap().signal = Some(hd);
    b.plug(&[unit("A", 1)]);
    b.until("live A #1");
    let State::Live(live) = b.device.state() else {
        panic!("not live");
    };
    let mut publisher = b.usb.0.lock().unwrap().publisher.take().unwrap();
    let levels = PictureSettings::default();
    live.picture.relevel(&levels, || Ok::<_, ()>(())).unwrap();
    let mut show = |luma: u8| publisher.publish(&mut vec![luma; 16 * 16 * 2]);
    let source = || match b.device.state() {
        State::Live(live) => live.source,
        state => panic!("{state}"),
    };
    show(128);
    b.usb.0.lock().unwrap().signal = Some(small);
    // As between two scenes of a film.
    show(16);
    show(128);
    thread::sleep(6 * SETTLED);
    assert_eq!(source(), Some(hd), "too short");
    show(16);
    thread::sleep(SETTLED / 2);
    show(128);
    thread::sleep(6 * SETTLED);
    assert_eq!(source(), Some(small));
    let looks = b.usb.0.lock().unwrap().looks;
    thread::sleep(6 * SETTLED);
    assert_eq!(b.usb.0.lock().unwrap().looks, looks, "once");
}
