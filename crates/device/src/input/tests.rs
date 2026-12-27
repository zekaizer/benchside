use std::io;

use super::*;

fn key(usage: u8, down: bool) -> Action {
    Action::Key { usage, down }
}

fn left(down: bool) -> Action {
    Action::Button {
        button: Button::Left,
        down,
    }
}

/// `(command, data)` of the frames that `actions` lead to.
fn reports(held: &mut Held, actions: &[Action]) -> Vec<Report> {
    let reports = |a: &Action| {
        let left = held.leave(*a).into_iter();
        left.chain(held.apply(*a).unwrap()).collect::<Vec<_>>()
    };
    actions.iter().flat_map(reports).collect()
}

fn pressed(buttons: &[Button]) -> Buttons {
    let mut b = Buttons::NONE;
    for button in buttons {
        b.set(*button, true);
    }
    b
}

fn at(buttons: Buttons, x: u16, y: u16, wheel: i8) -> Report {
    Report::Absolute {
        buttons,
        x,
        y,
        wheel,
    }
}

fn by(buttons: Buttons, dx: i8, dy: i8, wheel: i8) -> Report {
    Report::Relative {
        buttons,
        dx,
        dy,
        wheel,
    }
}

#[test]
fn clicks_and_the_wheel_happen_where_the_pointer_is() {
    let l = pressed(&[Button::Left]);
    let mut held = Held::default();
    assert_eq!(
        reports(&mut held, &[left(true), left(false)]),
        [by(l, 0, 0, 0), by(Buttons::NONE, 0, 0, 0)],
        "the pointer stays where it is while its place is not known"
    );
    let place = Action::MoveTo { x: 10, y: 20 };
    assert_eq!(
        reports(&mut held, &[place, left(true), Action::Wheel(-2)]),
        [
            at(Buttons::NONE, 10, 20, 0),
            at(l, 10, 20, 0),
            at(l, 10, 20, -2)
        ]
    );
}

#[test]
fn long_steps_are_split() {
    let mut held = Held::default();
    let none = Buttons::NONE;
    assert_eq!(
        reports(&mut held, &[Action::MoveBy { dx: 300, dy: -130 }]),
        [
            by(none, 127, -127, 0),
            by(none, 127, -3, 0),
            by(none, 46, 0, 0)
        ]
    );
    assert!(reports(&mut held, &[Action::MoveBy { dx: 0, dy: 0 }]).is_empty());
}

#[test]
fn a_button_is_let_go_of_on_the_mouse_that_pressed_it() {
    let l = pressed(&[Button::Left]);
    let mut held = Held::default();
    let drag = [
        Action::MoveTo { x: 5, y: 5 },
        left(true),
        Action::MoveBy { dx: 1, dy: 0 },
    ];
    assert_eq!(
        reports(&mut held, &drag)[2..],
        [at(Buttons::NONE, 5, 5, 0), by(l, 1, 0, 0)]
    );
}

#[test]
fn what_is_already_so_is_not_sent_again() {
    let mut held = Held::default();
    let again = [key(4, true), key(4, true), key(5, false), left(false)];
    assert_eq!(reports(&mut held, &again).len(), 1);
    assert!(reports(&mut Held::default(), &[Action::ReleaseAll]).is_empty());
}

#[test]
fn release_all_lets_go_of_keys_and_buttons() {
    let mut held = Held::default();
    reports(
        &mut held,
        &[key(4, true), key(LEFT_SHIFT, true), left(true)],
    );
    assert_eq!(
        reports(&mut held, &[Action::ReleaseAll]),
        [
            Report::Keyboard(Keyboard::default()),
            by(Buttons::NONE, 0, 0, 0)
        ]
    );
}

#[test]
fn a_chord_is_let_go_of_in_reverse() {
    let (ctrl, delete) = (0xE0, 0x4C);
    assert_eq!(
        chord(&[ctrl, delete]),
        [
            key(ctrl, true),
            key(delete, true),
            key(delete, false),
            key(ctrl, false)
        ]
    );
}

#[test]
fn a_seventh_key_is_an_error() {
    let mut held = Held::default();
    reports(
        &mut held,
        &(4..10).map(|u| key(u, true)).collect::<Vec<_>>(),
    );
    assert_eq!(held.apply(key(10, true)), Err(Error::TooManyKeys));
}

#[test]
fn only_motions_that_follow_each_other_are_merged() {
    let to = |x| Action::MoveTo { x, y: 0 };
    let step = |dx| Action::MoveBy { dx, dy: 1 };
    let queue = [
        vec![to(1)],
        vec![to(2)],
        vec![left(true)],
        vec![to(3)],
        vec![to(4)],
        vec![step(1)],
        vec![step(2)],
        vec![to(5), left(false)],
        vec![to(6)],
        vec![Action::Wheel(1)],
        vec![Action::Wheel(1)],
    ];
    let merged = merge(queue.into_iter().map(|actions| Request {
        actions,
        senders: vec![Asked {
            answer: mpsc::channel().0,
            unwanted: Arc::default(),
        }],
        stops: 0,
    }));
    let actions: Vec<_> = merged.iter().map(|r| r.actions.clone()).collect();
    let expected = [
        vec![to(2)],
        vec![left(true)],
        vec![to(4)],
        vec![Action::MoveBy { dx: 3, dy: 2 }],
        vec![to(5), left(false)],
        vec![to(6)],
        vec![Action::Wheel(1)],
        vec![Action::Wheel(1)],
    ];
    assert_eq!(actions, expected);
    assert_eq!(merged[0].senders.len(), 2, "both senders get the result");
}

/// The line to a chip that takes everything, and what it was sent.
#[derive(Clone, Default)]
struct Line(Arc<Mutex<Wire>>);

#[derive(Default)]
struct Wire {
    /// `(command, data)`, without questions for the info.
    sent: Vec<(u8, Vec<u8>)>,
    arriving: Vec<u8>,
    unplugged: bool,
    /// So many of the next looks for it do not find it.
    away: u32,
    silent: bool,
    connections: u32,
    /// The target's Caps Lock.
    caps_lock: bool,
    /// When it changed: the light follows a little later.
    turned: Option<Instant>,
    /// The target does not change it.
    caps_lock_stays: bool,
    /// The target does not see the keyboard.
    unseen: bool,
    /// By the command and its data. Asked once for each.
    loses: Option<Loses>,
}

type Loses = Box<dyn FnMut(u8, &[u8]) -> Lost + Send>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lost {
    Nothing,
    /// The chip does not get it.
    Command,
    /// The chip carries it out.
    Answer,
    /// The chip refuses it.
    Refused,
}

impl Wire {
    /// Lose `what` of the first command that `is` so.
    fn lose_once(&mut self, what: Lost, is: impl Fn(u8, &[u8]) -> bool + Send + 'static) {
        let mut what = Some(what);
        self.loses = Some(Box::new(move |command, data| {
            let lost = is(command, data).then(|| what.take()).flatten();
            lost.unwrap_or(Lost::Nothing)
        }));
    }

    /// The last report of the keyboard.
    fn keys(&self) -> &[u8] {
        let last = self.sent.iter().rfind(|(command, _)| *command == 2);
        last.map_or(&[], |(_, data)| data)
    }
}

impl Transport for Line {
    fn send(&mut self, frame: &[u8]) -> io::Result<()> {
        let mut w = self.0.lock().unwrap();
        if w.unplugged {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if frame[0] != 0x57 {
            return Ok(()); // no command
        }
        let command = frame[3];
        let lost = match &mut w.loses {
            Some(loses) => loses(command, &frame[5..frame.len() - 1]),
            None => Lost::Nothing,
        };
        if lost == Lost::Command {
            return Ok(());
        }
        let late = |at: Instant| at.elapsed() < LOCK_SHOWS / 2;
        let light = w.caps_lock != w.turned.is_some_and(late);
        let info = [0x30, u8::from(!w.unseen), u8::from(light) << 1];
        let data: &[u8] = match command {
            _ if lost == Lost::Refused => &[0xE5],
            1 => &info,
            _ => &[0],
        };
        if command != 1 && lost != Lost::Refused {
            let sent = frame[5..frame.len() - 1].to_vec();
            if command == 2 && sent.contains(&CAPS_LOCK) && !w.caps_lock_stays {
                w.caps_lock = !w.caps_lock;
                w.turned = Some(Instant::now());
            }
            w.sent.push((command, sent));
        }
        if !w.silent && lost != Lost::Answer {
            let mut answer = [&[0x57, 0xAB, 0, command | 0x80, data.len() as u8], data].concat();
            answer.push(answer.iter().fold(0, |s, b| s.wrapping_add(*b)));
            w.arriving.extend(answer);
        }
        Ok(())
    }

    fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()> {
        let arrived = std::mem::take(&mut self.0.lock().unwrap().arriving);
        if arrived.is_empty() {
            thread::sleep(timeout);
        }
        received.extend(arrived);
        Ok(())
    }
}

struct Bench {
    line: Line,
    input: Input,
    running: Running,
    changed: Receiver<()>,
}

impl Bench {
    fn new() -> Bench {
        Bench::with(Link::default())
    }

    fn with(link: Link) -> Bench {
        let line = Line::default();
        let plug = line.clone();
        let (tx, changed) = mpsc::channel();
        let tx = Mutex::new(tx);
        let notify: Notify = Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        });
        let connect = move || {
            let mut w = plug.0.lock().unwrap();
            if w.unplugged {
                return Err("not attached".into());
            }
            if w.away > 0 {
                w.away -= 1;
                return Err("away".into());
            }
            w.connections += 1;
            drop(w);
            Ok(Chip::new(plug.clone()))
        };
        let (running, input) = start(connect, link, notify);
        Bench {
            line,
            input,
            running,
            changed,
        }
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !is(&self.input.state()) {
            let left = deadline.saturating_duration_since(Instant::now());
            if self.changed.recv_timeout(left).is_err() {
                panic!("not {what} but {:?}", self.input.state());
            }
        }
    }

    #[track_caller]
    fn until_ready(&self) {
        self.until("ready", |s| matches!(s, State::Ready(_)));
    }
}

#[test]
fn input_returns_once_the_chip_took_it() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.taken_at(), None);
    let begun = Instant::now();
    assert_eq!(b.input.send([key(4, true), key(4, false)]).wait(), Ok(()));
    assert!(b.input.taken_at().is_some_and(|at| at >= begun));
    let sent = b.line.0.lock().unwrap().sent.clone();
    assert_eq!(
        sent[sent.len() - 2..],
        [
            (2, vec![0, 0, 4, 0, 0, 0, 0, 0]),
            (2, vec![0, 0, 0, 0, 0, 0, 0, 0])
        ]
    );
}

#[test]
fn closing_lets_go_of_what_is_down() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let line = b.line.clone();
    let input = b.input.clone();
    drop(b.running);
    let last = line.0.lock().unwrap().sent.last().cloned();
    assert_eq!(last, Some((2, vec![0; 8])));
    assert_eq!(input.send([key(4, true)]).wait(), Err(Error::Closed));
}

#[test]
fn closing_does_not_wait_for_a_long_text() {
    let b = Bench::new();
    b.until_ready();
    let text = [key(4, true), key(4, false)].repeat(100_000);
    let reply = b.input.send(text);
    let started = Instant::now();
    drop(b.running);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(reply.wait(), Err(Error::Closed));
}

#[test]
fn a_lost_chip_is_found_again_with_nothing_held() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    b.line.0.lock().unwrap().unplugged = true;
    let lost = b.input.send([key(5, true)]).wait();
    assert!(matches!(lost, Err(Error::NotTaken(_))), "{lost:?}");
    b.until("unavailable", |s| matches!(s, State::Unavailable(_)));
    let refused = b.input.send([key(5, true)]).wait();
    assert!(matches!(refused, Err(Error::Unavailable(_))), "{refused:?}");
    b.line.0.lock().unwrap().unplugged = false;
    b.until_ready();
    assert_eq!(b.input.send([key(6, true)]).wait(), Ok(()));
    let last = b.line.0.lock().unwrap().sent.last().cloned();
    assert_eq!(last, Some((2, vec![0, 0, 6, 0, 0, 0, 0, 0])));
}

#[test]
fn an_adapter_that_does_not_answer_is_not_used() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().silent = true;
    b.until("unavailable", |s| matches!(s, State::Unavailable(_)));
    let connections = b.line.0.lock().unwrap().connections;
    let deadline = Instant::now() + Duration::from_secs(5);
    while b.line.0.lock().unwrap().connections == connections {
        assert!(Instant::now() < deadline, "not tried again");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(b.input.state(), State::Unavailable(_)));
}

#[test]
fn disconnecting_lets_go_of_the_keys_and_of_the_chip() {
    let b = Bench::new();
    b.until_ready();
    let before = Arc::strong_count(&b.line.0);
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let last_key = b.input.send([key(5, true)]);
    assert_eq!(b.input.disconnect().wait(), Ok(()));
    assert_eq!(last_key.wait(), Ok(()), "sent before");
    assert_eq!(b.input.state(), State::Disconnected);
    let last = b.line.0.lock().unwrap().sent.last().cloned();
    assert_eq!(last, Some((2, vec![0; 8])));
    assert_eq!(Arc::strong_count(&b.line.0), before - 1, "the chip is free");
    let refused = b.input.send([key(6, true)]).wait();
    assert_eq!(refused, Err(Error::Disconnected));
    assert_eq!(b.input.disconnect().wait(), Ok(()), "again");

    assert_eq!(b.input.connect().wait(), Ok(()));
    assert!(matches!(b.input.state(), State::Ready(_)));
    assert_eq!(b.input.send([key(6, true)]).wait(), Ok(()));
    assert_eq!(b.input.connect().wait(), Ok(()), "again");
    assert_eq!(b.line.0.lock().unwrap().connections, 2);
}

/// Long enough that more is sent before it ends.
#[track_caller]
fn begin_a_long_text(b: &Bench) -> Reply {
    b.until_ready();
    let long = b.input.send(chord(&[4]).repeat(100_000));
    while b.line.0.lock().unwrap().sent.is_empty() {
        thread::yield_now();
    }
    long
}

#[test]
fn what_was_sent_before_disconnecting_is_carried_out() {
    let b = Bench::new();
    let long = begin_a_long_text(&b);
    let last_key = b.input.send(chord(&[5]));
    let disconnected = b.input.disconnect();
    assert_eq!(long.wait(), Ok(()));
    assert_eq!(last_key.wait(), Ok(()));
    assert_eq!(disconnected.wait(), Ok(()));
    assert_eq!(b.input.state(), State::Disconnected);
}

#[test]
fn connecting_soon_after_disconnecting_lets_go_of_the_keys_too() {
    let b = Bench::new();
    let long = begin_a_long_text(&b);
    let held = b.input.send([key(5, true)]);
    let disconnected = b.input.disconnect();
    let connected = b.input.connect();
    let next = b.input.send([key(6, true)]);
    for reply in [long, held, disconnected, connected, next] {
        assert_eq!(reply.wait(), Ok(()));
    }
    let last = b.line.0.lock().unwrap().sent.last().cloned();
    assert_eq!(last, Some((2, vec![0, 0, 6, 0, 0, 0, 0, 0])));
}

#[test]
fn reconnecting_lets_go_of_the_keys_and_takes_the_chip_anew() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    assert_eq!(b.input.reconnect().wait(), Ok(()));
    let last = b
        .line
        .0
        .lock()
        .unwrap()
        .sent
        .iter()
        .rfind(|s| s.0 == 2)
        .cloned();
    assert_eq!(last, Some((2, vec![0; 8])));
    assert_eq!(b.line.0.lock().unwrap().connections, 2);
    assert!(matches!(b.input.state(), State::Ready(_)));
    assert_eq!(b.input.send([key(6, true)]).wait(), Ok(()));
    // Also one that was left to others, or is not there.
    assert_eq!(b.input.disconnect().wait(), Ok(()));
    assert_eq!(b.input.reconnect().wait(), Ok(()));
    assert_eq!(b.line.0.lock().unwrap().connections, 3);
    b.line.0.lock().unwrap().unplugged = true;
    let failed = b.input.reconnect().wait();
    assert!(matches!(failed, Err(Error::Unavailable(_))), "{failed:?}");
}

#[test]
fn a_chip_that_is_away_after_it_was_let_go_is_waited_for() {
    let b = Bench::new();
    b.until_ready();
    while b.changed.try_recv().is_ok() {}
    b.line.0.lock().unwrap().away = 3;
    let asked = Instant::now();
    let reconnected = b.input.reconnect();
    let meanwhile = b.input.send([key(4, true)]);
    assert_eq!(reconnected.wait(), Ok(()));
    assert_eq!(meanwhile.wait(), Ok(()), "carried out afterwards");
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
    assert!(b.changed.try_recv().is_err(), "nobody is alarmed");
    // The same when it is wanted again soon after it was left to others.
    b.line.0.lock().unwrap().away = 3;
    let asked = Instant::now();
    assert_eq!(b.input.disconnect().wait(), Ok(()));
    assert_eq!(b.input.connect().wait(), Ok(()));
    assert!(asked.elapsed() < RETRY_AFTER / 2, "{:?}", asked.elapsed());
}

#[test]
fn closing_does_not_wait_for_a_chip_that_is_away() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().away = u32::MAX;
    let reconnected = b.input.reconnect();
    while b.line.0.lock().unwrap().away == u32::MAX {
        thread::sleep(Duration::from_millis(1));
    }
    let closed = Instant::now();
    drop(b.running);
    assert!(closed.elapsed() < RETRY_AFTER / 4, "{:?}", closed.elapsed());
    assert!(reconnected.wait().is_err());
}

#[test]
fn a_chip_that_is_not_there_can_be_connected_to_later() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.disconnect().wait(), Ok(()));
    b.line.0.lock().unwrap().unplugged = true;
    let failed = b.input.connect().wait();
    assert!(matches!(failed, Err(Error::Unavailable(_))), "{failed:?}");
    b.line.0.lock().unwrap().unplugged = false;
    b.until_ready();
}

#[test]
fn a_disconnected_chip_stays_so_in_the_next_stream() {
    let link = Link::default();
    let first = Bench::with(link.clone());
    first.until_ready();
    assert_eq!(first.input.disconnect().wait(), Ok(()));
    drop(first.running);
    let next = Bench::with(link);
    next.until("disconnected", |s| *s == State::Disconnected);
    assert_eq!(next.line.0.lock().unwrap().connections, 0);
    assert_eq!(next.input.connect().wait(), Ok(()));
}

#[test]
fn a_long_text_ends_when_nobody_wants_it_or_it_is_stopped() {
    let bench = Bench::new();
    bench.until_ready();
    let long = || [key(4, true), key(4, false)].repeat(500_000);
    let sent = || bench.line.0.lock().unwrap().sent.len();
    let begun = |from| move || sent() > from + 10;

    assert_eq!(
        bench.input.send(long()).wait_unless(&begun(0)),
        Err(Error::Stopped)
    );
    let first = sent();
    assert!(first < 1_000_000, "{first}");

    let (second, third) = (bench.input.send(long()), bench.input.send(long()));
    while !begun(first)() {
        thread::yield_now();
    }
    assert_eq!(bench.input.stop().wait(), Ok(()));
    assert_eq!(second.wait(), Err(Error::Stopped));
    assert_eq!(third.wait(), Err(Error::Stopped));
    let all = sent();
    assert!(all < first + 1_000_000, "{all}");
    let last = bench.line.0.lock().unwrap().sent.last().unwrap().1.clone();
    assert!(last.iter().all(|b| *b == 0), "nothing is down: {last:?}");

    // What comes after is carried out.
    assert_eq!(bench.input.send(chord(&[4])).wait(), Ok(()));
}

#[test]
fn a_long_way_of_the_pointer_can_be_stopped() {
    let b = Bench::new();
    b.until_ready();
    let sent = || b.line.0.lock().unwrap().sent.len();
    let far = Action::MoveBy {
        dx: 127 * 1_000_000,
        dy: 0,
    };
    let moved = b.input.send([far]);
    while sent() < 10 {
        thread::yield_now();
    }
    assert_eq!(b.input.stop().wait(), Ok(()));
    assert_eq!(moved.wait(), Err(Error::Stopped));
    assert!(sent() < 1_000_000, "{}", sent());
    let moved = b.input.send([far]);
    drop(b.running);
    assert_eq!(moved.wait(), Err(Error::Closed));
}

const NO_KEYS: [u8; 8] = [0; 8];

#[test]
fn a_key_whose_release_was_lost_can_be_let_go_of() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let mut w = b.line.0.lock().unwrap();
    w.lose_once(Lost::Command, |command, data| {
        command == 2 && data == NO_KEYS
    });
    drop(w);
    let lost = b.input.send([key(4, false)]).wait();
    assert!(matches!(lost, Err(Error::NotTaken(_))), "{lost:?}");
    assert_eq!(b.input.stop().wait(), Ok(()));
    assert_eq!(b.line.0.lock().unwrap().keys(), NO_KEYS);
}

#[test]
fn a_key_whose_release_was_lost_does_not_stay_down() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let mut w = b.line.0.lock().unwrap();
    w.lose_once(Lost::Command, |command, data| {
        command == 2 && data == NO_KEYS
    });
    drop(w);
    let asked = Instant::now();
    assert!(b.input.send([key(4, false)]).wait().is_err());
    while b.line.0.lock().unwrap().keys() != NO_KEYS {
        assert!(asked.elapsed() < INFO_EVERY / 2, "it is still down");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn closing_lets_go_also_if_a_release_is_lost() {
    let b = Bench::new();
    b.until_ready();
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let mut w = b.line.0.lock().unwrap();
    w.lose_once(Lost::Command, |command, data| {
        command == 2 && data == NO_KEYS
    });
    drop(w);
    let line = b.line.clone();
    drop(b.running);
    assert_eq!(line.0.lock().unwrap().keys(), NO_KEYS);
}

#[test]
fn a_button_stays_on_its_mouse_until_that_let_go_of_it() {
    let b = Bench::new();
    b.until_ready();
    let pressed = [Action::MoveTo { x: 5, y: 5 }, left(true)];
    assert_eq!(b.input.send(pressed).wait(), Ok(()));
    let mut w = b.line.0.lock().unwrap();
    w.lose_once(Lost::Command, |command, _| command == 4);
    drop(w);
    let step = Action::MoveBy { dx: 1, dy: 0 };
    assert!(b.input.send([step]).wait().is_err());
    assert_eq!(b.input.stop().wait(), Ok(()));
    let sent = b.line.0.lock().unwrap().sent.clone();
    let absolute = sent.iter().rfind(|(command, _)| *command == 4).unwrap();
    assert_eq!(absolute.1[1], 0, "no button is down");
}

#[test]
fn a_request_that_failed_holds_nothing_down_when_the_next_one_begins() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().sent.clear();
    let ctrl = 0xE0;
    // What another request holds stays down.
    assert_eq!(b.input.send([key(LEFT_SHIFT, true)]).wait(), Ok(()));
    let mut w = b.line.0.lock().unwrap();
    w.lose_once(Lost::Answer, |command, data| command == 2 && data[2] == 4);
    drop(w);
    // Also what it was to hold.
    let failed = b.input.send([key(ctrl, true), key(4, true)]);
    let next = b.input.send([key(5, true)]);
    assert!(matches!(failed.wait(), Err(Error::NotTaken(_))));
    assert_eq!(next.wait(), Ok(()));
    let sent = b.line.0.lock().unwrap().sent.clone();
    let keys = |r: &(u8, Vec<u8>)| (r.0 == 2).then(|| (r.1[0], r.1[2]));
    let (shift, both) = (0x02, 0x03);
    assert_eq!(
        sent.iter().filter_map(keys).collect::<Vec<_>>(),
        [(shift, 0), (both, 0), (both, 4), (shift, 0), (shift, 5)]
    );
}

#[test]
fn a_request_that_nobody_wants_any_more_holds_nothing_down() {
    let b = Bench::new();
    b.until_ready();
    let far = Action::MoveBy {
        dx: 127 * 1_000_000,
        dy: 0,
    };
    let sent = || b.line.0.lock().unwrap().sent.len();
    let drag = b.input.send([left(true), far, left(false)]);
    assert_eq!(drag.wait_unless(&|| sent() > 10), Err(Error::Stopped));
    let sent = b.line.0.lock().unwrap().sent.clone();
    let mouse = sent.iter().rfind(|(command, _)| *command == 5).unwrap();
    assert_eq!(mouse.1[1], 0, "no button is down");
}

#[test]
fn a_request_that_did_not_begin_lets_go_of_nothing() {
    let b = Bench::new();
    let long = begin_a_long_text(&b);
    let hold = b.input.send([key(5, true)]);
    let text = b
        .input
        .send([Action::ReleaseAll, key(6, true), key(6, false)]);
    assert_eq!(text.wait_unless(&|| true), Err(Error::Stopped));
    assert_eq!((long.wait(), hold.wait()), (Ok(()), Ok(())));
    assert_eq!(b.line.0.lock().unwrap().keys()[2], 5);
}

/// The buttons that are down on the mouse of `command`.
fn buttons(b: &Bench, command: u8) -> Option<u8> {
    let sent = &b.line.0.lock().unwrap().sent;
    let last = sent.iter().rfind(|(c, _)| *c == command);
    last.map(|(_, data)| data[1])
}

#[test]
fn a_new_connection_lets_go_of_what_is_down_on_the_chip() {
    let b = Bench::new();
    b.until_ready();
    // From a program that was killed.
    assert_eq!(b.line.0.lock().unwrap().keys(), NO_KEYS);
    assert_eq!(buttons(&b, 5), Some(0));

    // From before the line to the chip was lost.
    let drag = [key(4, true), Action::MoveTo { x: 5, y: 6 }, left(true)];
    assert_eq!(b.input.send(drag).wait(), Ok(()));
    b.line.0.lock().unwrap().unplugged = true;
    b.until("unavailable", |s| matches!(s, State::Unavailable(_)));
    let mut w = b.line.0.lock().unwrap();
    assert_eq!(w.keys()[2], 4);
    w.unplugged = false;
    drop(w);
    b.until_ready();
    assert_eq!(b.line.0.lock().unwrap().keys(), NO_KEYS);
    assert_eq!(buttons(&b, 4), Some(0), "on the mouse that pressed it");
}

#[test]
fn a_target_that_sleeps_is_not_told_anything_before_there_is_input() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().unseen = true;
    assert_eq!(b.input.reconnect().wait(), Ok(()));
    b.line.0.lock().unwrap().sent.clear();
    // Neither when this ends nor when it begins.
    assert_eq!(b.input.reconnect().wait(), Ok(()));
    assert_eq!(b.line.0.lock().unwrap().sent, []);
    assert_eq!(b.input.send([key(4, true)]).wait(), Ok(()));
    let sent = b.line.0.lock().unwrap().sent.clone();
    let commands: Vec<_> = sent.iter().map(|(command, _)| *command).collect();
    assert_eq!(commands, [5, 2, 2], "all up, then the key");
}

/// The keys that were pressed, one by one, without those that were let go of.
fn typed(bench: &Bench) -> Vec<u8> {
    let sent = &bench.line.0.lock().unwrap().sent;
    sent.iter().map(|(_, r)| r[2]).filter(|k| *k != 0).collect()
}

#[test]
fn a_text_is_typed_with_caps_lock_off_and_then_it_is_on_again() {
    let b = Bench::new();
    b.until_ready();
    // The chip was asked before this, so its last answer is out of date.
    b.line.0.lock().unwrap().caps_lock = true;
    let text = crate::text::keystrokes("ab").unwrap();
    assert_eq!(b.input.send(text.clone()).wait(), Ok(()));
    assert_eq!(typed(&b), [CAPS_LOCK, 4, 5, CAPS_LOCK]);
    assert!(b.line.0.lock().unwrap().caps_lock);

    let mut w = b.line.0.lock().unwrap();
    (w.caps_lock, w.sent) = (false, Vec::new());
    drop(w);
    assert_eq!(b.input.send(text).wait(), Ok(()));
    assert_eq!(typed(&b), [4, 5], "it was off");
}

#[test]
fn nothing_is_typed_if_caps_lock_stays_on() {
    let b = Bench::new();
    b.until_ready();
    let mut w = b.line.0.lock().unwrap();
    (w.caps_lock, w.caps_lock_stays) = (true, true);
    drop(w);
    let text = crate::text::keystrokes("ab").unwrap();
    assert_eq!(b.input.send(text).wait(), Err(Error::CapsLock));
    assert_eq!(b.input.send([Action::CapsLockBack]).wait(), Ok(()));
    assert_eq!(typed(&b), [CAPS_LOCK], "not pressed again: it is still on");
}

#[test]
fn the_locks_of_a_target_that_does_not_see_the_keyboard_do_not_count() {
    let b = Bench::new();
    b.until_ready();
    let mut w = b.line.0.lock().unwrap();
    (w.caps_lock, w.unseen) = (true, true);
    drop(w);
    let text = crate::text::keystrokes("a").unwrap();
    assert_eq!(b.input.send(text).wait(), Ok(()));
    assert_eq!(typed(&b), [4]);
}

/// Whether Caps Lock is on soon, without more input.
fn caps_lock_comes_back(b: &Bench) -> bool {
    let deadline = Instant::now() + INFO_EVERY / 2;
    while !b.line.0.lock().unwrap().caps_lock {
        if Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    true
}

#[test]
fn caps_lock_goes_on_again_although_an_answer_is_lost() {
    let b = Bench::new();
    b.until_ready();
    let mut w = b.line.0.lock().unwrap();
    w.caps_lock = true;
    // The question behind the text.
    let mut texts = 0;
    w.loses = Some(Box::new(move |command, data| {
        texts += u32::from(command == 2 && data[2] == 4);
        match command == 1 && texts == 1 {
            true => {
                texts += 1;
                Lost::Answer
            }
            false => Lost::Nothing,
        }
    }));
    drop(w);
    let text = crate::text::keystrokes("a").unwrap();
    assert_eq!(b.input.send(text).wait(), Ok(()), "it is typed");
    assert!(caps_lock_comes_back(&b));
}

#[test]
fn a_caps_lock_key_that_worked_although_it_failed_is_made_up_for() {
    let b = Bench::new();
    b.until_ready();
    let mut w = b.line.0.lock().unwrap();
    w.caps_lock = true;
    // Refused at once, so the light does not show it yet.
    w.lose_once(Lost::Refused, |command, data| {
        command == 2 && data == NO_KEYS
    });
    drop(w);
    let failed = b.input.send([Action::CapsLockOff]).wait();
    assert!(matches!(failed, Err(Error::NotTaken(_))), "{failed:?}");
    assert!(caps_lock_comes_back(&b));
    assert_eq!(b.line.0.lock().unwrap().keys(), NO_KEYS);
}

#[test]
fn a_text_within_another_one_leaves_caps_lock_off() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().caps_lock = true;
    // The window sends a text in strokes.
    let [first, last] = <[_; 2]>::try_from(crate::text::strokes("ab").unwrap()).unwrap();
    assert_eq!(b.input.send(first).wait(), Ok(()));
    let script = crate::text::keystrokes("c").unwrap();
    assert_eq!(b.input.send(script).wait(), Ok(()));
    assert!(!b.line.0.lock().unwrap().caps_lock);
    assert_eq!(b.input.send(last).wait(), Ok(()));
    assert_eq!(typed(&b), [CAPS_LOCK, 4, 6, 5, CAPS_LOCK]);
    assert!(b.line.0.lock().unwrap().caps_lock);
}

#[test]
fn caps_lock_goes_on_again_after_a_text_that_failed() {
    let strokes = crate::text::strokes("ab").unwrap();
    let whole = vec![strokes.concat()];
    // The keystroke that is lost: of a text in one, and the first and the last
    // of one in strokes.
    for (requests, lost) in [(whole, 5), (strokes[..1].to_vec(), 4), (strokes, 5)] {
        let b = Bench::new();
        b.until_ready();
        let mut w = b.line.0.lock().unwrap();
        w.caps_lock = true;
        w.lose_once(Lost::Command, move |c, data| c == 2 && data[2] == lost);
        drop(w);
        let results = requests.into_iter().map(|r| b.input.send(r).wait());
        let results: Vec<_> = results.collect();
        assert!(results.last().unwrap().is_err());
        assert!(caps_lock_comes_back(&b), "{lost}");
        assert_eq!(b.line.0.lock().unwrap().keys(), NO_KEYS);
    }
}

#[test]
fn closing_turns_caps_lock_on_again() {
    let b = Bench::new();
    b.until_ready();
    b.line.0.lock().unwrap().caps_lock = true;
    assert_eq!(b.input.send([Action::CapsLockOff]).wait(), Ok(()));
    assert!(!b.line.0.lock().unwrap().caps_lock);
    let line = b.line.clone();
    drop(b.running);
    assert!(line.0.lock().unwrap().caps_lock);
}

#[test]
fn a_lock_key_is_seen_soon() {
    let b = Bench::new();
    b.until_ready();
    let pressed = Instant::now();
    assert_eq!(b.input.send(chord(&[CAPS_LOCK])).wait(), Ok(()));
    b.until("on", |s| matches!(s, State::Ready(i) if i.caps_lock));
    assert!(pressed.elapsed() < INFO_EVERY / 2);
}

#[test]
fn a_text_right_after_a_caps_lock_key_is_typed_with_it_off_too() {
    let b = Bench::new();
    b.until_ready();
    let text = crate::text::keystrokes("a").unwrap();
    // The light still shows the state before the key.
    for on in [true, false] {
        b.line.0.lock().unwrap().sent.clear();
        assert_eq!(b.input.send(chord(&[CAPS_LOCK])).wait(), Ok(()));
        assert_eq!(b.input.send(text.clone()).wait(), Ok(()), "{on}");
        let expected: &[u8] = match on {
            true => &[CAPS_LOCK, CAPS_LOCK, 4, CAPS_LOCK],
            false => &[CAPS_LOCK, 4],
        };
        assert_eq!(typed(&b), expected, "{on}");
        assert_eq!(b.line.0.lock().unwrap().caps_lock, on);
    }
}

#[test]
fn the_locks_are_known_once_a_lock_key_is_taken() {
    let b = Bench::new();
    b.until_ready();
    for on in [true, false] {
        assert_eq!(b.input.send(chord(&[CAPS_LOCK])).wait(), Ok(()));
        let state = b.input.state();
        assert!(
            matches!(state, State::Ready(i) if i.caps_lock == on),
            "{on}: {state:?}"
        );
    }
}
