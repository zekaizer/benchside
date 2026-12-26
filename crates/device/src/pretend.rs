//! A NanoKVM-USB that is not there, to look at the window and to try commands
//! without one. Only with the feature `pretend`, which no released program has.

use super::*;

/// Words of [`WORDS`] with commas between them, or nothing for a device without
/// trouble. Unless it is set, real devices are used.
const VARIABLE: &str = "BENCHSIDE_PRETEND";
/// A file with the target's screen: YUY2 of [`SCREEN`].
const SCREEN_FILE: &str = "BENCHSIDE_PRETEND_SCREEN";
const SCREEN: (usize, usize) = (1920, 1080);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum But {
    /// No device is attached.
    None,
    /// Two are attached.
    Two,
    /// The drivers of the OS have it.
    NotSetUp,
    /// Another program has it.
    Busy,
    /// It cannot be opened.
    Broken,
    NoSignal,
    NoSound,
    /// The target does not see the keyboard and mouse.
    Unseen,
}

const WORDS: [(&str, But); 8] = [
    ("none", But::None),
    ("two", But::Two),
    ("not-set-up", But::NotSetUp),
    ("busy", But::Busy),
    ("broken", But::Broken),
    ("no-signal", But::NoSignal),
    ("no-sound", But::NoSound),
    ("unseen", But::Unseen),
];

pub(crate) struct Pretended {
    but: Vec<But>,
    screen: Arc<[u8]>,
    notify: Notify,
    link: input::Link,
}

impl Pretended {
    /// `None` if real devices are to be used. Panics if the variables make no
    /// sense.
    pub fn wanted(notify: &Notify) -> Option<Pretended> {
        let words = std::env::var(VARIABLE).ok()?;
        let screen = match std::env::var_os(SCREEN_FILE) {
            Some(file) => std::fs::read(&file).unwrap_or_else(|e| panic!("{SCREEN_FILE}: {e}")),
            None => bars(),
        };
        let size = SCREEN.0 * SCREEN.1 * 2;
        assert_eq!(screen.len(), size, "{SCREEN_FILE}: the size of the file");
        let pretended = Pretended::new(&words, screen.into(), notify.clone());
        Some(pretended.unwrap_or_else(|e| panic!("{VARIABLE}: {e}")))
    }

    fn new(words: &str, screen: Arc<[u8]>, notify: Notify) -> Result<Pretended, String> {
        let but = words
            .split(',')
            .filter(|word| !word.is_empty())
            .map(|word| {
                let known = WORDS.iter().find(|(name, _)| *name == word);
                known.map(|(_, but)| *but).ok_or_else(|| {
                    let names = WORDS.map(|(name, _)| name).join(", ");
                    format!("there is no `{word}`, only {names}")
                })
            });
        Ok(Pretended {
            but: but.collect::<Result<_, _>>()?,
            screen,
            notify,
            link: input::Link::default(),
        })
    }

    fn is(&self, but: But) -> bool {
        self.but.contains(&but)
    }

    /// The target's screen, as the device stretches it to `mode`.
    fn frame(&self, mode: Mode) -> Vec<u8> {
        let (width, height) = (mode.width as usize, mode.height as usize);
        if self.is(But::NoSignal) {
            return [16, 128].repeat(width * height);
        }
        let mut frame = Vec::with_capacity(width * height * 2);
        for y in 0..height {
            let row = &self.screen[y * SCREEN.1 / height * SCREEN.0 * 2..][..SCREEN.0 * 2];
            for pair in 0..width / 2 {
                frame.extend_from_slice(&row[pair * SCREEN.0 / width * 4..][..4]);
            }
        }
        frame
    }
}

impl Bus for Pretended {
    fn list(&mut self) -> Result<Vec<Unit>, String> {
        let units = [("12345678", 1), ("87654321", 2)].map(|(serial, port)| Unit {
            serial: Some(serial.into()),
            location: Location {
                bus: "01".into(),
                ports: vec![port],
            },
        });
        let attached = match (self.is(But::None), self.is(But::Two)) {
            (true, _) => 0,
            (_, true) => 2,
            _ => 1,
        };
        Ok(units.into_iter().take(attached).collect())
    }

    fn is_set_up(&mut self, _: &Unit) -> Result<bool, String> {
        Ok(!self.is(But::NotSetUp))
    }

    fn open(
        &mut self,
        _: &Unit,
        mode: Option<Mode>,
        settings: PictureSettings,
        _: OnEnd,
    ) -> Result<Stream, OpenError> {
        if self.is(But::Busy) {
            let why = "cannot take the video interface: another program has it";
            return Err(OpenError::Busy(why.into()));
        }
        if self.is(But::Broken) {
            return Err("cannot open the device: it is only pretended"
                .to_string()
                .into());
        }
        let mode = mode.unwrap_or(MODES[0]);
        let frame = self.frame(mode);
        let (mut publisher, picture) = picture::channel(mode.width, mode.height);
        let video = every(Duration::from_secs_f64(1.0 / mode.fps), move || {
            publisher.publish(&mut frame.clone());
        });
        picture.relevel(&settings, || Ok::<_, String>(()))?;
        let seen = !self.is(But::Unseen);
        let (keyboard, input) = input::start(
            move || Ok(ch9329::Chip::new(Keyboard::new(seen))),
            self.link.clone(),
            self.notify.clone(),
        );
        let silent = self.is(But::NoSound);
        let (speaker, sound) = sound::start(
            move |mut feed, _| match silent {
                true => Err("cannot take the sound interface: it is only pretended".into()),
                false => Ok(sound::Source {
                    counters: Arc::new(Counters),
                    running: Box::new(every(Duration::from_millis(10), move || {
                        feed(&[[0; 2]; sound::RATE as usize / 100]);
                    })),
                }),
            },
            self.notify.clone(),
        );
        let source = (!self.is(But::NoSignal)).then_some(Signal {
            width: SCREEN.0 as u32,
            height: SCREEN.1 as u32,
        });
        Ok(Stream {
            parts: Arc::new([Part {
                name: "video",
                about: "pretended".into(),
            }]),
            mode,
            modes: MODES.into(),
            picture,
            input,
            sound,
            counters: Arc::new(Counters),
            source,
            adjustable: true,
            chip: Box::new(Capture(source)),
            settings: Some(settings),
            _running: Box::new((keyboard, speaker, video)),
        })
    }
}

const MODES: [Mode; 3] = [
    mode(1920, 1080, 60.0),
    mode(1920, 1080, 30.0),
    mode(1280, 720, 60.0),
];

const fn mode(width: u32, height: u32, fps: f64) -> Mode {
    Mode { width, height, fps }
}

/// Upright bars of colours, none of them dark.
fn bars() -> Vec<u8> {
    let row = (0..SCREEN.0 / 2).flat_map(|pair| {
        let bar = (pair * 16 / SCREEN.0) as u8;
        let y = 100 + bar * 18;
        [y, 80 + bar % 3 * 48, y, 80 + bar % 4 * 32]
    });
    row.collect::<Vec<u8>>().repeat(SCREEN.1)
}

/// Do `work` at every `period` until the result is dropped.
fn every(period: Duration, mut work: impl FnMut() + Send + 'static) -> Sender<()> {
    let (running, dropped) = mpsc::channel::<()>();
    thread::spawn(move || {
        while dropped.recv_timeout(period) == Err(RecvTimeoutError::Timeout) {
            work();
        }
    });
    running
}

/// The capture chip, with what the target sends.
struct Capture(Option<Signal>);

impl CaptureChip for Capture {
    fn adjust(&mut self, _: Option<&PictureSettings>, _: &PictureSettings) -> Result<(), String> {
        Ok(())
    }

    fn signal(&mut self) -> Result<Option<Signal>, String> {
        Ok(self.0)
    }
}

/// Of a connection without any trouble.
struct Counters;

impl diag::Sample for Counters {
    fn sample(&self, out: &mut diag::Snapshot) {
        out.text("bus", "Super");
        out.counter("dropped", 0);
    }
}

/// The keyboard chip, behind its serial line. It takes every command.
struct Keyboard {
    /// The target sees it.
    seen: bool,
    down: Vec<u8>,
    /// A bit each for Num Lock, Caps Lock and Scroll Lock.
    lights: u8,
    answers: Vec<u8>,
}

impl Keyboard {
    fn new(seen: bool) -> Keyboard {
        Keyboard {
            seen,
            down: Vec::new(),
            lights: 0,
            answers: Vec::new(),
        }
    }
}

impl ch9329::Transport for Keyboard {
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        // Two bytes of head, the address, the command, the length, the data and the sum.
        let (command, data) = (bytes[3], &bytes[5..bytes.len() - 1]);
        let answer = match command {
            0x01 => vec![0x38, u8::from(self.seen), self.lights, 0, 0, 0, 0, 0],
            0x02 => {
                let locks = [input::NUM_LOCK, input::CAPS_LOCK, input::SCROLL_LOCK];
                for (light, lock) in locks.iter().enumerate() {
                    if data[2..].contains(lock) && !self.down.contains(lock) {
                        self.lights ^= 1 << light;
                    }
                }
                self.down = data[2..].to_vec();
                vec![0]
            }
            _ => vec![0],
        };
        let mut frame = vec![0x57, 0xAB, 0, command | 0x80, answer.len() as u8];
        frame.extend(answer);
        frame.push(
            frame
                .iter()
                .fold(0, |sum: u8, byte| sum.wrapping_add(*byte)),
        );
        self.answers.extend(frame);
        Ok(())
    }

    fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> std::io::Result<()> {
        if self.answers.is_empty() {
            thread::sleep(timeout);
        }
        received.append(&mut self.answers);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use input::{CAPS_LOCK, chord};

    fn device(words: &str) -> Device {
        let notify: Notify = Arc::new(|| {});
        let bus = Pretended::new(words, bars().into(), notify.clone()).unwrap();
        Device::on(bus, Wanted::Any, Box::new(()), notify)
    }

    /// What `found` gives, within 5 seconds.
    #[track_caller]
    fn soon<T>(found: impl Fn() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(it) = found() {
                return it;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("not within 5 seconds");
    }

    fn live(device: &Device) -> Box<Live> {
        soon(|| match device.state() {
            State::Live(live) => Some(live),
            _ => None,
        })
    }

    fn info(live: &Live) -> Option<input::Info> {
        match live.input.state() {
            input::State::Ready(info) => Some(info),
            input::State::Unavailable(_) | input::State::Disconnected => None,
        }
    }

    #[test]
    fn it_is_in_use_with_a_picture_and_a_keyboard() {
        let device = device("");
        let live = live(&device);
        let seen = live.picture.wait_newer(0, Duration::from_secs(5)).unwrap();
        assert_eq!(seen.data, bars());
        drop(seen);
        assert!(soon(|| info(&live)).connected);
    }

    #[test]
    fn another_mode_has_another_size() {
        let device = device("");
        let first = live(&device);
        let small = *first.modes.iter().find(|m| m.width == 1280).unwrap();
        device.handle().use_mode(small);
        let live = soon(|| match device.state() {
            State::Live(live) if live.mode.width == 1280 => Some(live),
            _ => None,
        });
        let seen = live.picture.wait_newer(0, Duration::from_secs(5)).unwrap();
        assert_eq!(seen.data.len(), 1280 * 720 * 2);
        // The colours at the right edge.
        assert_eq!(seen.data[1280 * 2 - 4..][..4], bars()[1920 * 2 - 4..][..4]);
    }

    #[test]
    fn a_lock_key_turns_its_light_on_and_off() {
        let device = device("");
        let live = live(&device);
        assert!(!soon(|| info(&live)).caps_lock);
        for on in [true, false] {
            live.input.send(chord(&[CAPS_LOCK]));
            soon(|| info(&live).filter(|i| i.caps_lock == on));
        }
    }

    #[test]
    fn the_words_are_what_the_device_says() {
        let said = |words: &str, part: &str| {
            let device = device(words);
            soon(|| device.state().to_string().contains(part).then_some(()));
        };
        said("none", "waiting for a NanoKVM-USB");
        said("two", "several are attached");
        said("not-set-up", "is not set up");
        said("busy", "another program has it");
        said("broken", "cannot open the device");
    }

    #[test]
    fn several_words_count_at_once() {
        let device = device("no-signal,unseen");
        let live = live(&device);
        soon(|| live.lacks_signal().then_some(()));
        assert!(!soon(|| info(&live)).connected);
    }

    #[test]
    fn a_word_that_is_none_is_told_with_those_that_are() {
        let told = Pretended::new("nosignal", bars().into(), Arc::new(|| {})).err();
        let told = told.unwrap();
        assert!(
            told.contains("nosignal") && told.contains("no-signal"),
            "{told}"
        );
    }
}
