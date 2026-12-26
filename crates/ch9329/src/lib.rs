//! The CH9329 of a NanoKVM-USB: a keyboard and mouse to the target, driven
//! over a serial line. Every report is answered, and [`Chip::send`] returns
//! that answer.

mod ch343;
mod frame;
mod report;
mod transport;

use std::io;
use std::time::{Duration, Instant};

pub use ch343::Ch343;
use frame::{Frame, Taken};
pub use report::{Button, Buttons, Full, Keyboard, POSITION_MAX, Report};
pub use transport::Transport;

const GET_INFO: u8 = 0x01;
/// In the command of an answer.
const ANSWER: u8 = 0x80;
/// In the command of an answer that reports an error.
const FAILED: u8 = 0x40;

/// The chip answers within about 4 ms, but takes 30 to 60 ms for a report
/// while the target has not enumerated it.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(100);
/// How long leftovers are waited for before the next command, so that they are
/// not taken for its answer.
const LEFTOVERS: Duration = Duration::from_millis(20);
/// As long as the longest command. The chip waits for the rest of a command
/// that was cut off for good and takes the next ones for it; this ends such a
/// command with a wrong sum. Without one the chip ignores it.
const END_OF_ANY: [u8; 14] = [0; 14];
/// Stands for the status of an answer without one.
const NO_STATUS: u8 = 0xFF;

#[derive(Debug)]
pub enum Error {
    /// The way to the chip failed; it cannot be used any more.
    Transport(io::Error),
    /// The chip may or may not have taken the command.
    NoAnswer,
    /// The chip did not take the command, with its status code.
    Refused(u8),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Transport(e) => write!(f, "the line to the keyboard chip failed: {e}"),
            Error::NoAnswer => write!(f, "the keyboard chip did not answer"),
            Error::Refused(status) => write!(f, "the keyboard chip refused: status {status:#04x}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Transport(e)
    }
}

/// What the chip knows about the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// 0x30 is V1.0.
    pub version: u8,
    /// The target has enumerated the keyboard and mouse.
    pub connected: bool,
    pub num_lock: bool,
    pub caps_lock: bool,
    pub scroll_lock: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub commands: u64,
    pub answers: u64,
    pub refused: u64,
    pub unanswered: u64,
    /// Sum over the answers, each from before its command was written.
    pub answer_us: u64,
    /// Received frames with a wrong sum.
    pub damaged: u64,
}

/// The chip behind the transport `T`. It has one command at a time.
pub struct Chip<T> {
    transport: T,
    received: Vec<u8>,
    /// The line may hold a part of a command or an answer: from its last user,
    /// or from the last command if that was not answered.
    leftovers: bool,
    counters: Counters,
}

impl<T: Transport> Chip<T> {
    pub fn new(transport: T) -> Chip<T> {
        Chip {
            transport,
            received: Vec::new(),
            leftovers: true,
            counters: Counters::default(),
        }
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Returns once the chip has taken `report`. That is no proof that the
    /// target acted on it.
    pub fn send(&mut self, report: Report) -> Result<(), Error> {
        let (command, data) = report.command();
        match *self.exchange(command, &data)? {
            [0, ..] => Ok(()),
            [status, ..] => Err(self.refused(status)),
            [] => Err(self.refused(NO_STATUS)),
        }
    }

    pub fn info(&mut self) -> Result<Info, Error> {
        match *self.exchange(GET_INFO, &[])? {
            [version, connected, lights, ..] => Ok(Info {
                version,
                connected: connected != 0,
                num_lock: lights & 1 != 0,
                caps_lock: lights & 2 != 0,
                scroll_lock: lights & 4 != 0,
            }),
            _ => Err(self.refused(NO_STATUS)),
        }
    }

    fn answered(&mut self, started: Instant) {
        self.counters.answers += 1;
        self.counters.answer_us += started.elapsed().as_micros() as u64;
    }

    fn refused(&mut self, status: u8) -> Error {
        self.counters.refused += 1;
        Error::Refused(status)
    }

    /// Send a command and wait for the data of its answer.
    fn exchange(&mut self, command: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        if std::mem::take(&mut self.leftovers) {
            self.transport.send(&END_OF_ANY)?;
            let over = Instant::now() + LEFTOVERS;
            while Instant::now() < over {
                self.transport.receive(&mut self.received, LEFTOVERS)?;
            }
        }
        // Nothing that came before the command answers it.
        self.received.clear();
        let started = Instant::now();
        self.transport.send(&frame::encode(command, data))?;
        self.counters.commands += 1;
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            match frame::take(&mut self.received) {
                Taken::Frame(Frame { command: c, data }) if c == command | ANSWER => {
                    self.answered(started);
                    return Ok(data);
                }
                Taken::Frame(Frame { command: c, data }) if c == command | ANSWER | FAILED => {
                    self.answered(started);
                    return Err(self.refused(data.first().copied().unwrap_or(NO_STATUS)));
                }
                Taken::Frame(_) => {}
                Taken::Damaged => self.counters.damaged += 1,
                Taken::Incomplete => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    let before = self.received.len();
                    // Also with no time left: the answer can have come while the
                    // program did not run.
                    self.transport.receive(&mut self.received, left)?;
                    if left.is_zero() && self.received.len() == before {
                        self.counters.unanswered += 1;
                        self.leftovers = true;
                        return Err(Error::NoAnswer);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// What the line does with one written command.
    enum Does {
        Answer(&'static [u8]),
        /// An error answer with this status.
        Fail(u8),
        Nothing,
        /// Answers only when the next command is written.
        AnswerLate(&'static [u8]),
        Unplug,
    }

    struct Line {
        script: VecDeque<Does>,
        arriving: VecDeque<u8>,
        late: Vec<u8>,
    }

    impl Line {
        fn chip(script: impl IntoIterator<Item = Does>) -> Chip<Line> {
            Chip::new(Line {
                script: script.into_iter().collect(),
                arriving: VecDeque::new(),
                late: Vec::new(),
            })
        }
    }

    impl Transport for Line {
        fn send(&mut self, sent: &[u8]) -> io::Result<()> {
            if sent == END_OF_ANY {
                return Ok(());
            }
            let command = sent[3];
            match self.script.pop_front().expect("no more commands") {
                Does::Answer(data) => {
                    self.arriving.push_back(0xEE); // noise
                    self.arriving.extend(frame::encode(command | ANSWER, data));
                }
                Does::Fail(status) => {
                    let answer = frame::encode(command | ANSWER | FAILED, &[status]);
                    self.arriving.extend(answer);
                }
                Does::Nothing => {}
                Does::AnswerLate(data) => self.late = frame::encode(command | ANSWER, data),
                Does::Unplug => return Err(io::ErrorKind::BrokenPipe.into()),
            }
            Ok(())
        }

        /// Three bytes at a time, so answers arrive in pieces.
        fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()> {
            if self.arriving.is_empty() {
                std::thread::sleep(timeout);
            }
            let n = self.arriving.len().min(3);
            received.extend(self.arriving.drain(..n));
            Ok(())
        }
    }

    fn key() -> Report {
        Report::Keyboard(Keyboard::default())
    }

    #[test]
    fn a_report_returns_the_chips_answer() {
        let mut chip = Line::chip([Does::Answer(&[0]), Does::Answer(&[0xE6]), Does::Fail(0xE5)]);
        assert!(chip.send(key()).is_ok());
        assert!(matches!(chip.send(key()), Err(Error::Refused(0xE6))));
        assert!(matches!(chip.send(key()), Err(Error::Refused(0xE5))));
        let counters = Counters {
            commands: 3,
            answers: 3,
            refused: 2,
            answer_us: chip.counters().answer_us,
            ..Counters::default()
        };
        assert_eq!(chip.counters(), counters);
    }

    #[test]
    fn a_silent_chip_is_given_up_after_the_timeout() {
        let mut chip = Line::chip([Does::Nothing, Does::Answer(&[0])]);
        let started = Instant::now();
        assert!(matches!(chip.send(key()), Err(Error::NoAnswer)));
        assert!(started.elapsed() >= ANSWER_TIMEOUT);
        assert!(chip.send(key()).is_ok(), "the next one is not affected");
        assert_eq!(chip.counters().unanswered, 1);
    }

    #[test]
    fn an_answer_that_came_while_the_program_was_held_up_counts() {
        /// Gives an answer in two parts and holds the program up between them.
        struct HeldUp(Vec<u8>);
        impl Transport for HeldUp {
            fn send(&mut self, sent: &[u8]) -> io::Result<()> {
                if sent != END_OF_ANY {
                    self.0 = frame::encode(sent[3] | ANSWER, &[0]);
                }
                Ok(())
            }
            fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()> {
                let first_part = received.is_empty() && !self.0.is_empty();
                received.extend(self.0.drain(..self.0.len().min(4)));
                std::thread::sleep(if first_part { ANSWER_TIMEOUT } else { timeout });
                Ok(())
            }
        }
        let mut chip = Chip::new(HeldUp(Vec::new()));
        let sent = chip.send(key());
        assert!(sent.is_ok(), "{sent:?}");
    }

    #[test]
    fn the_time_of_every_answer_is_counted() {
        struct Slow(Vec<u8>);
        impl Transport for Slow {
            fn send(&mut self, sent: &[u8]) -> io::Result<()> {
                if sent != END_OF_ANY {
                    self.0 = frame::encode(sent[3] | ANSWER, &[0]);
                }
                Ok(())
            }
            fn receive(&mut self, received: &mut Vec<u8>, _: Duration) -> io::Result<()> {
                std::thread::sleep(Duration::from_millis(3));
                received.append(&mut self.0);
                Ok(())
            }
        }
        let mut chip = Chip::new(Slow(Vec::new()));
        chip.send(key()).unwrap();
        chip.send(key()).unwrap();
        assert!(chip.counters().answer_us >= 6000);
    }

    #[test]
    fn a_late_answer_is_not_taken_for_the_next_one() {
        let mut chip = Line::chip([Does::AnswerLate(&[0]), Does::Fail(0xE5)]);
        assert!(matches!(chip.send(key()), Err(Error::NoAnswer)));
        let late = std::mem::take(&mut chip.transport.late);
        chip.transport.arriving.extend(late);
        assert!(matches!(chip.send(key()), Err(Error::Refused(0xE5))));
    }

    #[test]
    fn what_the_line_holds_from_before_does_not_spoil_the_first_answer() {
        let old = frame::encode(GET_INFO | ANSWER, &[0x30, 0, 0, 0, 0, 0, 0, 0]);
        for kept in [6, old.len()] {
            let mut chip = Line::chip([Does::Answer(&[0x30, 1, 0, 0, 0, 0, 0, 0])]);
            chip.transport.arriving.extend(&old[..kept]);
            let connected = chip.info().map(|i| i.connected);
            assert!(matches!(connected, Ok(true)), "{kept} bytes: {connected:?}");
        }
    }

    /// The chip's end of the line, as measured: it waits for the rest of a
    /// command for good, and refuses one with a wrong sum.
    #[derive(Default)]
    struct Waiting {
        taken: Vec<u8>,
        arriving: Vec<u8>,
    }

    impl Transport for Waiting {
        fn send(&mut self, sent: &[u8]) -> io::Result<()> {
            self.taken.extend(sent);
            loop {
                let answer = match frame::take(&mut self.taken) {
                    Taken::Frame(f) => frame::encode(f.command | ANSWER, &[0x30, 1, 0]),
                    Taken::Damaged => frame::encode(GET_INFO | ANSWER | FAILED, &[0xE4]),
                    Taken::Incomplete => return Ok(()),
                };
                self.arriving.extend(answer);
            }
        }

        fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()> {
            if self.arriving.is_empty() {
                std::thread::sleep(timeout);
            }
            received.append(&mut self.arriving);
            Ok(())
        }
    }

    #[test]
    fn a_command_that_was_cut_off_before_does_not_swallow_the_first_one() {
        let (command, data) = key().command();
        let longest = frame::encode(command, &data);
        for kept in 0..longest.len() {
            let mut line = Waiting::default();
            line.send(&longest[..kept]).unwrap();
            let mut chip = Chip::new(line);
            let connected = chip.info().map(|i| i.connected);
            assert!(matches!(connected, Ok(true)), "{kept} bytes: {connected:?}");
        }
    }

    #[test]
    fn a_failed_line_is_an_error_of_its_own() {
        let mut chip = Line::chip([Does::Unplug]);
        assert!(matches!(chip.send(key()), Err(Error::Transport(_))));
    }

    #[test]
    fn info_tells_the_connection_and_the_lights() {
        let mut chip = Line::chip([Does::Answer(&[0x30, 1, 0b011, 0, 0, 0, 0, 0])]);
        let info = Info {
            version: 0x30,
            connected: true,
            num_lock: true,
            caps_lock: true,
            scroll_lock: false,
        };
        assert_eq!(chip.info().unwrap(), info);
    }
}
