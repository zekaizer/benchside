//! JSON-RPC 2.0 over a stream, one message per line. The first request is
//! `hello`; nothing else is answered before versions were found to be equal.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    About, Acted, Connection, Gone, Mode, Modes, Owner, Picture, PictureChange, Reading, Region,
    Screenshot, Step, VERSION, Wait, Waited, WantedMode,
};

/// Longest message: a PNG of a 4K frame in base64 stays far below it.
const MAX_LINE: u64 = 64 << 20;

// Error codes of JSON-RPC 2.0.
const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
/// The request was understood and could not be carried out.
const FAILED: i32 = -32000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
enum Request {
    Hello {
        version: String,
    },
    Screenshot {
        region: Option<Region>,
        shrink: u32,
    },
    Input {
        steps: Vec<Step>,
        then: Option<Wait>,
    },
    Type {
        text: String,
        then: Option<Wait>,
    },
    Connect,
    Disconnect,
    Modes,
    UseMode(WantedMode),
    Picture(PictureChange),
    WindowInput {
        on: bool,
    },
    Wait(Wait),
    Reading(Reading),
    State,
}

/// Answer the requests that come over `stream` until it ends.
pub fn serve(stream: impl Connection, owner: &dyn Owner) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut greeted = false;
    while let Some(line) = read_line(&mut stream)? {
        let gone = || stream.get_ref().gone();
        let reply = answer(&line, owner, &gone, &mut greeted);
        write_line(stream.get_mut(), &reply)?;
    }
    Ok(())
}

fn answer(line: &str, owner: &dyn Owner, gone: Gone, greeted: &mut bool) -> Value {
    let failure = |id: &Value, code: i32, message: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(e) => return failure(&Value::Null, PARSE_ERROR, e.to_string()),
    };
    let id = message.get("id").cloned().unwrap_or_default();
    let request = match Request::deserialize(&message) {
        Ok(request) => request,
        Err(e) => return failure(&id, INVALID_REQUEST, e.to_string()),
    };
    match &request {
        Request::Hello { version } => *greeted = version == VERSION,
        _ if !*greeted => {
            let why = format!("say hello with version {VERSION} first");
            return failure(&id, INVALID_REQUEST, why);
        }
        _ => {}
    }
    match carry_out(request, owner, gone) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(why) => failure(&id, FAILED, why),
    }
}

fn carry_out(request: Request, owner: &dyn Owner, gone: Gone) -> Result<Value, String> {
    let done = match request {
        Request::Hello { .. } => serde_json::to_value(owner.about()),
        Request::Screenshot { region, shrink } => {
            serde_json::to_value(owner.screenshot(region, shrink)?)
        }
        Request::Input { steps, then } => serde_json::to_value(owner.input(steps, then, gone)?),
        Request::Type { text, then } => serde_json::to_value(owner.type_text(&text, then, gone)?),
        Request::Connect => serde_json::to_value(owner.connect()?),
        Request::Disconnect => serde_json::to_value(owner.disconnect()?),
        Request::Modes => serde_json::to_value(owner.modes()?),
        Request::UseMode(wanted) => serde_json::to_value(owner.use_mode(wanted)?),
        Request::Picture(change) => serde_json::to_value(owner.picture(change)?),
        Request::WindowInput { on } => serde_json::to_value(owner.window_input(on)?),
        Request::Wait(wait) => serde_json::to_value(owner.wait(wait, gone)?),
        Request::Reading(reading) => serde_json::to_value(owner.reading(reading)?),
        Request::State => Ok(owner.state()?),
    };
    done.map_err(|e| e.to_string())
}

#[derive(Debug)]
pub enum Error {
    /// The owner with this process is another version, this one.
    Version { process: u32, version: String },
    /// The owner with this process does not answer.
    Silent { process: u32 },
    /// The owner could not do it, and why.
    Failed(String),
    /// The connection broke, or what came over it makes no sense.
    Connection(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Version { process, version } => write!(
                f,
                "the running Benchside (process {process}) is version {version}, \
                 this one is {VERSION}: use the program of that version, or end that one \
                 and start this one"
            ),
            Error::Silent { process } => {
                write!(f, "the Benchside with process {process} does not answer")
            }
            Error::Failed(why) => write!(f, "{why}"),
            Error::Connection(e) => write!(f, "lost the running Benchside: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Connection(e)
    }
}

/// Sends requests to an owner.
pub struct Client<S> {
    stream: BufReader<S>,
    about: About,
    /// Requests sent so far.
    sent: u64,
}

impl<S: Read + Write> Client<S> {
    /// Greet the owner at the other end of `stream`.
    pub fn new(stream: S) -> Result<Client<S>, Error> {
        let mut client = Client {
            stream: BufReader::new(stream),
            about: About {
                version: String::new(),
                pid: 0,
                device: None,
                wanted: None,
                state: String::new(),
            },
            sent: 0,
        };
        let version = VERSION.to_string();
        client.about = client.request(Request::Hello { version })?;
        if client.about.version != VERSION {
            return Err(Error::Version {
                process: client.about.pid,
                version: client.about.version,
            });
        }
        Ok(client)
    }

    /// The owner when it was greeted.
    pub fn about(&self) -> &About {
        &self.about
    }

    /// See [`Owner::screenshot`].
    pub fn screenshot(&mut self, region: Option<Region>, shrink: u32) -> Result<Screenshot, Error> {
        self.request(Request::Screenshot { region, shrink })
    }

    /// See [`Owner::input`].
    pub fn input(&mut self, steps: Vec<Step>, then: Option<Wait>) -> Result<Acted, Error> {
        self.request(Request::Input { steps, then })
    }

    /// See [`Owner::type_text`].
    pub fn type_text(&mut self, text: &str, then: Option<Wait>) -> Result<Acted, Error> {
        let text = text.to_string();
        self.request(Request::Type { text, then })
    }

    /// See [`Owner::connect`].
    pub fn connect(&mut self) -> Result<(), Error> {
        self.request(Request::Connect)
    }

    /// See [`Owner::disconnect`].
    pub fn disconnect(&mut self) -> Result<(), Error> {
        self.request(Request::Disconnect)
    }

    /// See [`Owner::modes`].
    pub fn modes(&mut self) -> Result<Modes, Error> {
        self.request(Request::Modes)
    }

    /// See [`Owner::use_mode`].
    pub fn use_mode(&mut self, wanted: WantedMode) -> Result<Mode, Error> {
        self.request(Request::UseMode(wanted))
    }

    /// See [`Owner::picture`].
    pub fn picture(&mut self, change: PictureChange) -> Result<Picture, Error> {
        self.request(Request::Picture(change))
    }

    /// See [`Owner::window_input`].
    pub fn window_input(&mut self, on: bool) -> Result<(), Error> {
        self.request(Request::WindowInput { on })
    }

    /// See [`Owner::wait`].
    pub fn wait(&mut self, wait: Wait) -> Result<Waited, Error> {
        self.request(Request::Wait(wait))
    }

    /// See [`Owner::reading`].
    pub fn reading(&mut self, reading: Reading) -> Result<(), Error> {
        self.request(Request::Reading(reading))
    }

    /// See [`Owner::state`].
    pub fn state(&mut self) -> Result<Value, Error> {
        self.request(Request::State)
    }

    /// Ask for a wait and go away.
    #[cfg(test)]
    pub fn leave(mut self, wait: Wait) {
        let mut message = serde_json::to_value(Request::Wait(wait)).unwrap();
        message["id"] = 0.into();
        write_line(self.stream.get_mut(), &message).unwrap();
    }

    fn request<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, Error> {
        self.sent += 1;
        let mut message = serde_json::to_value(request).map_err(io::Error::from)?;
        message["jsonrpc"] = "2.0".into();
        message["id"] = self.sent.into();
        write_line(self.stream.get_mut(), &message)?;
        let ended = || io::Error::from(io::ErrorKind::UnexpectedEof);
        let line = read_line(&mut self.stream)?.ok_or_else(ended)?;
        let mut reply: Value = serde_json::from_str(&line).map_err(io::Error::from)?;
        if let Some(why) = reply.pointer("/error/message").and_then(Value::as_str) {
            return Err(Error::Failed(why.into()));
        }
        if reply["id"] != self.sent {
            let why = "the reply is to another request";
            return Err(io::Error::new(io::ErrorKind::InvalidData, why).into());
        }
        Ok(serde_json::from_value(reply["result"].take()).map_err(io::Error::from)?)
    }
}

/// The next line; `None` once the stream has ended.
fn read_line(stream: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    let read = stream.take(MAX_LINE).read_line(&mut line)?;
    match line.pop() {
        None => Ok(None),
        Some('\n') => Ok(Some(line)),
        Some(_) if read as u64 == MAX_LINE => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        )),
        // Cut off: the other end is gone.
        Some(_) => Ok(None),
    }
}

fn write_line(stream: &mut impl Write, message: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};

    use super::*;
    use crate::{Button, Condition, DeviceName, Sharpness};
    use crate::{Ended, Keep, Watched};

    /// One end of a connection in memory.
    struct End {
        to: Sender<Vec<u8>>,
        from: Receiver<Vec<u8>>,
        rest: Vec<u8>,
    }

    fn connection() -> (End, End) {
        let ((to_b, from_a), (to_a, from_b)) = (mpsc::channel(), mpsc::channel());
        let end = |to, from| End {
            to,
            from,
            rest: Vec::new(),
        };
        (end(to_b, from_b), end(to_a, from_a))
    }

    impl Read for End {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.rest.is_empty() {
                self.rest = self.from.recv().unwrap_or_default();
            }
            let n = buf.len().min(self.rest.len());
            buf[..n].copy_from_slice(&self.rest[..n]);
            self.rest.drain(..n);
            Ok(n)
        }
    }

    impl Write for End {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let gone = |_| io::Error::from(io::ErrorKind::BrokenPipe);
            self.to.send(buf.to_vec()).map_err(gone)?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Connection for End {
        fn gone(&self) -> bool {
            false
        }
    }

    const PICTURE: Region = Region {
        x: 128,
        y: 0,
        width: 1664,
        height: 1080,
    };

    const MODE: Mode = Mode {
        width: 1920,
        height: 1080,
        fps: 59.94,
    };

    fn over() -> Ended {
        Ended::Over {
            moved: vec![PICTURE],
        }
    }

    /// Gives back what it was asked.
    struct Echo {
        version: &'static str,
    }

    impl Owner for Echo {
        fn about(&self) -> About {
            About {
                version: self.version.into(),
                pid: 7,
                device: Some(DeviceName {
                    serial: Some("1".into()),
                    place: "01-2".into(),
                }),
                wanted: None,
                state: "ready".into(),
            }
        }

        fn screenshot(&self, region: Option<Region>, shrink: u32) -> Result<Screenshot, String> {
            assert_eq!(shrink, 2);
            Ok(Screenshot {
                picture: region.ok_or("no region")?,
                png: vec![0, 255, 10],
            })
        }

        fn input(&self, steps: Vec<Step>, then: Option<Wait>, gone: Gone) -> Result<Acted, String> {
            let expected = [
                Step::MoveTo { x: 1, y: 2 },
                Step::Button {
                    button: Button::Left,
                    down: true,
                },
                Step::Wheel(-3),
                Step::ReleaseAll,
            ];
            assert_eq!(steps, expected);
            Ok(Acted {
                picture: Some(PICTURE),
                waited: then.map(|w| self.wait(w, gone)).transpose()?,
                unseen: true,
            })
        }

        fn type_text(&self, text: &str, then: Option<Wait>, gone: Gone) -> Result<Acted, String> {
            match text {
                "two\nlines" => Ok(Acted {
                    picture: None,
                    waited: then.map(|w| self.wait(w, gone)).transpose()?,
                    unseen: false,
                }),
                other => Err(format!("cannot type {other}")),
            }
        }

        fn connect(&self) -> Result<(), String> {
            Ok(())
        }

        fn disconnect(&self) -> Result<(), String> {
            Err("not connected".into())
        }

        fn modes(&self) -> Result<Modes, String> {
            Ok(Modes {
                current: MODE,
                modes: vec![MODE],
            })
        }

        fn use_mode(&self, wanted: WantedMode) -> Result<Mode, String> {
            let WantedMode { width, height, fps } = wanted;
            Ok(Mode {
                width,
                height,
                fps: fps.unwrap_or(MODE.fps),
            })
        }

        fn picture(&self, change: PictureChange) -> Result<Picture, String> {
            Ok(Picture {
                brightness: change.brightness.unwrap_or_default(),
                contrast: 128,
                saturation: 128,
                hue: 0,
                sharpness: change.sharpness.unwrap_or(Sharpness::Off),
                colour_processing: change.reset,
            })
        }

        fn window_input(&self, on: bool) -> Result<(), String> {
            on.then_some(()).ok_or("no window".into())
        }

        fn wait(&self, wait: Wait, _: Gone) -> Result<Waited, String> {
            let watched = Watched {
                region: PICTURE,
                tolerance: 0.5,
            };
            assert_eq!((wait.regions, wait.ignored), (vec![watched], vec![PICTURE]));
            Ok(Waited {
                ended: match wait.condition == Condition::Matches(vec![1, 2, 3])
                    && wait.tolerance == 0.25
                {
                    true => Ended::Met,
                    false => over(),
                },
                changed: vec![PICTURE],
                last: (wait.keep == Keep::Changed).then(|| Screenshot {
                    picture: PICTURE,
                    png: vec![7],
                }),
            })
        }

        fn reading(&self, reading: Reading) -> Result<(), String> {
            let expected = Reading::Looked {
                first: true,
                ms: 5,
                lines_read: 2,
                lines_kept: 3,
                peak: None,
            };
            (reading == expected).then_some(()).ok_or("another".into())
        }

        fn state(&self) -> Result<Value, String> {
            Ok(json!({"a.b": 1}))
        }
    }

    fn client(version: &'static str) -> Result<Client<End>, Error> {
        let (ours, theirs) = connection();
        std::thread::spawn(move || serve(theirs, &Echo { version }));
        Client::new(ours)
    }

    #[test]
    fn every_request_comes_through_with_its_result() {
        let mut c = client(VERSION).unwrap();
        assert_eq!(c.about().pid, 7);
        let shot = c.screenshot(Some(PICTURE), 2).unwrap();
        assert_eq!((shot.picture, shot.png), (PICTURE, vec![0, 255, 10]));
        let steps = vec![
            Step::MoveTo { x: 1, y: 2 },
            Step::Button {
                button: Button::Left,
                down: true,
            },
            Step::Wheel(-3),
            Step::ReleaseAll,
        ];
        let acted = c.input(steps.clone(), None).unwrap();
        assert_eq!((acted.picture, acted.waited), (Some(PICTURE), None));
        assert!(acted.unseen);
        let typed = c.type_text("two\nlines", None).unwrap();
        assert_eq!((typed.waited, typed.unseen), (None, false));
        c.connect().unwrap();
        let failed = c.disconnect().unwrap_err();
        assert_eq!(failed.to_string(), "not connected");
        assert_eq!(c.modes().unwrap().modes, [MODE]);
        let wanted = |fps| WantedMode {
            width: 1920,
            height: 1080,
            fps,
        };
        assert_eq!(c.use_mode(wanted(None)).unwrap(), MODE);
        assert_eq!(c.use_mode(wanted(Some(30.0))).unwrap().fps, 30.0);
        for sharpness in [Sharpness::Off, Sharpness::Strength(64)] {
            let change = PictureChange {
                reset: true,
                brightness: Some(-3),
                sharpness: Some(sharpness),
                ..Default::default()
            };
            let set = c.picture(change).unwrap();
            assert_eq!((set.brightness, set.sharpness), (-3, sharpness));
            assert!(set.colour_processing);
        }
        c.window_input(true).unwrap();
        assert!(c.window_input(false).is_err());
        let wait = |tolerance, keep: bool| Wait {
            condition: Condition::Matches(vec![1, 2, 3]),
            regions: vec![Watched {
                region: PICTURE,
                tolerance: 0.5,
            }],
            ignored: vec![PICTURE],
            tolerance,
            timeout_ms: 1000,
            keep: if keep { Keep::Changed } else { Keep::Nothing },
            shrink: 1,
        };
        let met = c.wait(wait(0.25, false)).unwrap();
        assert_eq!((met.ended, met.last), (Ended::Met, None));
        let late = c.wait(wait(0.5, true)).unwrap();
        assert_eq!((late.ended, late.last.unwrap().png), (over(), vec![7]));
        let acted = c.input(steps, Some(wait(0.25, true))).unwrap();
        let waited = acted.waited.unwrap();
        assert_eq!(
            (waited.ended, waited.last.unwrap().png),
            (Ended::Met, vec![7])
        );
        let typed = c.type_text("two\nlines", Some(wait(0.5, false))).unwrap();
        let waited = typed.waited.unwrap();
        assert_eq!((waited.ended, waited.changed), (over(), vec![PICTURE]));
        let looked = |first| Reading::Looked {
            first,
            ms: 5,
            lines_read: 2,
            lines_kept: 3,
            peak: None,
        };
        c.reading(looked(true)).unwrap();
        assert!(c.reading(looked(false)).is_err());
        assert_eq!(c.state().unwrap(), json!({"a.b": 1}));
    }

    #[test]
    fn a_failure_has_its_reason_and_the_connection_goes_on() {
        let mut c = client(VERSION).unwrap();
        match c.type_text("x", None) {
            Err(Error::Failed(why)) => assert_eq!(why, "cannot type x"),
            other => panic!("{other:?}"),
        }
        assert!(c.state().is_ok());
    }

    #[test]
    fn another_version_is_refused_and_named_with_its_process() {
        let refused = client("9.9.9").map(|_| ()).unwrap_err();
        assert!(matches!(refused, Error::Version { process: 7, .. }));
        assert_eq!(
            refused.to_string(),
            format!(
                "the running Benchside (process 7) is version 9.9.9, this one is {VERSION}: \
                 use the program of that version, or end that one and start this one"
            )
        );
    }

    /// `(id, error code)` of the replies to `lines`.
    fn replies(lines: &str) -> Vec<(Value, Value)> {
        let (mut ours, theirs) = connection();
        std::thread::spawn(move || serve(theirs, &Echo { version: VERSION }));
        let count = lines.lines().count();
        ours.write_all(lines.as_bytes()).unwrap();
        let mut ours = BufReader::new(ours);
        (0..count)
            .map(|_| {
                let line = read_line(&mut ours).unwrap().unwrap();
                let reply: Value = serde_json::from_str(&line).unwrap();
                (reply["id"].clone(), reply["error"]["code"].clone())
            })
            .collect()
    }

    #[test]
    fn a_stranger_gets_errors_and_no_service() {
        let lines = "{\"id\":1,\"method\":\"state\"}\n\
            no json\n\
            {\"id\":\"a\",\"method\":\"reboot\"}\n\
            {\"id\":2,\"method\":\"hello\",\"params\":{\"version\":\"0\"}}\n\
            {\"id\":3,\"method\":\"state\"}\n";
        let expected = [
            (json!(1), json!(INVALID_REQUEST)),
            (Value::Null, json!(PARSE_ERROR)),
            (json!("a"), json!(INVALID_REQUEST)),
            (json!(2), Value::Null),
            (json!(3), json!(INVALID_REQUEST)),
        ];
        assert_eq!(replies(lines), expected);
    }
}
