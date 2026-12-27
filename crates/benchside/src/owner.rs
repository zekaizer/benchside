//! Carries out the requests of other processes (ADR 0003) on the device of
//! this one, with or without a window.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use device::bars::Area;
use device::input::{self, Action, Button, Input, POSITION_MAX};
use device::{Handle, Live, Mode, PictureSettings, State, Unit, Wanted, text};
use diag::{Sample, Snapshot};
use ipc::{
    About, Acted, Condition, DeviceName, Gone, Keep, Modes, Picture, PictureChange, Region,
    Screenshot, Sharpness, Step, Wait, Waited, WantedDevice, WantedMode,
};

use crate::gate::Gate;
use crate::screen::Image;
use crate::values::Values;
use crate::watch::{Goal, Reference, Watch, region_of, until};

/// The longest wait for the first frame of a stream.
const FIRST_FRAME: Duration = Duration::from_secs(2);
/// A frame older than this means that no video arrives.
const STALE: Duration = Duration::from_secs(1);
/// After the chip took an input, the picture shows what a quick program did: it took
/// about 96 ms on Windows 10.
const SHOWN: Duration = Duration::from_millis(150);
/// The longest wait for the stream to run in another mode.
const NEW_MODE: Duration = Duration::from_secs(10);
/// How often a waiting request looks at the screen or the device.
pub const LOOK_EVERY: Duration = Duration::from_millis(50);

pub struct Owner {
    device: Handle,
    /// Of the window, if there is one.
    gate: Option<Gate>,
    values: Arc<Values>,
}

impl Owner {
    pub fn new(device: Handle, gate: Option<Gate>, values: Arc<Values>) -> Owner {
        Owner {
            device,
            gate,
            values,
        }
    }

    fn live(&self) -> Result<Box<Live>, String> {
        match self.device.state() {
            State::Live(live) => Ok(live),
            state => Err(format!("no device in use: {state}")),
        }
    }

    /// Nothing is waited for yet, but a mistake in `wait` is told, and what the
    /// picture was before is kept: one of `from` or later.
    fn prepare(&self, wait: &Wait, from: Option<Instant>) -> Result<Prepared, String> {
        let timeout = Duration::from_millis(wait.timeout_ms);
        let watch = Watch::new(wait)?;
        // The target can change its mode while the one who waits reads the picture.
        let goes_on = matches!(wait.condition, Condition::Differs { whole: true, .. });
        if !goes_on
            && let Ok(live) = self.live()
            && !watch.fits(live.picture.whole())
        {
            return Err(outside(live.picture.area()));
        }
        if let Ok(live) = self.live()
            && let Keep::Part(r) = wait.keep
            && part(live.picture.whole(), Some(r)).is_none()
        {
            return Err(outside(live.picture.area()));
        }
        let goal = match &wait.condition {
            Condition::Matches(png) => Goal::Matches(self.reference(&watch, png)?),
            Condition::Differs {
                png,
                still_ms,
                whole,
            } => Goal::Differs {
                from: match whole {
                    true => watch.reference(png)?,
                    false => self.reference(&watch, png)?,
                },
                still: Duration::from_millis(*still_ms),
            },
            Condition::Stable(ms) => Goal::Stable(Duration::from_millis(*ms)),
            Condition::Settled {
                still_ms,
                within_ms,
            } => Goal::Settled {
                before: match self.live()?.lacks_signal() {
                    // The input may wake the target.
                    true => None,
                    false => {
                        let (frame, picture) = self.look_from(from)?;
                        let before = watch.see(&frame, picture)?;
                        Some(before.ok_or_else(|| outside(picture))?)
                    }
                },
                still: Duration::from_millis(*still_ms),
                within: within_ms.map(Duration::from_millis),
            },
        };
        Ok(Prepared {
            watch,
            goal,
            timeout,
            keep: wait.keep,
            shrink: wait.shrink.max(1),
        })
    }

    fn reference(&self, watch: &Watch, png: &[u8]) -> Result<Reference, String> {
        let reference = watch.reference(png)?;
        if let Ok(live) = self.live() {
            reference.check(live.picture.size(), live.picture.area())?;
        }
        Ok(reference)
    }

    fn finish(&self, prepared: Prepared, gone: Gone) -> Result<Waited, String> {
        let Prepared {
            watch,
            goal,
            timeout,
            keep,
            shrink,
        } = prepared;
        let mut last = None;
        let look = || {
            let (frame, picture) = self.look()?;
            let whole = Area {
                x: 0,
                y: 0,
                width: frame.width,
                height: frame.height,
            };
            // It may fit again once the target changes its mode.
            if !watch.fits(whole) {
                return Err(outside(picture));
            }
            let seen = watch.see(&frame, picture)?;
            if seen.is_some() {
                last = Some((frame, picture));
            }
            Ok(seen)
        };
        let ended = until(&goal, &watch, timeout, gone, look)?;
        let (mut changed, mut kept) = (Vec::new(), None);
        if let Some((frame, picture)) = last {
            if let Some(now) = watch.see(&frame, picture)? {
                changed = match &goal {
                    Goal::Settled { before, .. } => watch.changed(before.as_ref(), &now),
                    Goal::Differs { from, .. } => watch.unlike(from, &now),
                    Goal::Matches(_) | Goal::Stable(_) => vec![],
                };
            }
            kept = area_to_keep(keep, picture, &changed)?
                .map(|area| shot(&frame, picture, area, shrink))
                .transpose()?;
        }
        Ok(Waited {
            ended,
            last: kept,
            changed: changed.into_iter().map(region_of).collect(),
        })
    }

    /// What came of an input that the chip just took, once the wait behind it has ended.
    fn acted(
        &self,
        input: &Input,
        picture: Option<Region>,
        then: Option<Prepared>,
        gone: Gone,
    ) -> Result<Acted, String> {
        // Now: later it may restart because of the input, or have woken without it.
        let unseen = unseen(&input.state());
        let waited = then.map(|prepared| self.finish(prepared, gone)).transpose();
        Ok(Acted {
            picture,
            waited: waited.map_err(|e| not_waited(&e, unseen))?,
            unseen,
        })
    }

    /// The target's picture now, and where it is in the frame.
    fn look(&self) -> Result<(Frame, Area), String> {
        self.look_from(None)
    }

    /// Like [`Owner::look`], of `from` or later.
    fn look_from(&self, from: Option<Instant>) -> Result<(Frame, Area), String> {
        let live = self.live()?;
        if live.lacks_signal() {
            return Err(
                "no signal: the target is off or asleep, or its HDMI is not connected".into(),
            );
        }
        let picture = live.picture;
        Ok((newest(&picture, from)?, picture.area()))
    }
}

/// Of an input, instead of that the target has it.
pub const UNSEEN: &str = "the target did not see the keyboard and mouse: \
                          check its USB cable, unless it was off, asleep or restarting";

/// The chip is there, but the target does not see the keyboard and mouse.
fn unseen(input: &input::State) -> bool {
    matches!(input, input::State::Ready(info) if !info.connected)
}

/// Why the wait behind an input that the chip took has no result.
fn not_waited(why: &str, unseen: bool) -> String {
    match unseen {
        true => format!("the wait failed: {why}; {UNSEEN}"),
        false => format!("the target has the input, but the wait failed: {why}"),
    }
}

/// When the picture shows what the last input did.
fn shown(input: &Input) -> Option<Instant> {
    input.taken_at().map(|at| at + SHOWN)
}

/// A wait that can begin.
struct Prepared {
    watch: Watch,
    goal: Goal,
    timeout: Duration,
    keep: Keep,
    shrink: u32,
}

/// Packed YUY2.
pub struct Frame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A copy of the newest frame, unless the video has stopped. Waits for the
/// first one, and for one that arrived at `from` or later.
pub fn newest(picture: &device::picture::Picture, from: Option<Instant>) -> Result<Frame, String> {
    let mut frame = picture.wait_newer(0, FIRST_FRAME);
    while let (Some(old), Some(from)) = (&frame, from)
        && old.done_at < from
    {
        let seq = old.seq;
        drop(frame);
        frame = picture.wait_newer(seq, STALE);
    }
    let frame = frame.filter(|f| f.done_at.elapsed() < STALE);
    let data = frame
        .ok_or("no video arrives from the device")?
        .data
        .clone();
    let (width, height) = picture.size();
    Ok(Frame {
        data,
        width,
        height,
    })
}

impl ipc::Owner for Owner {
    fn about(&self) -> About {
        let state = self.device.state();
        let unit = match &state {
            State::Live(live) => Some(&live.unit),
            _ => None,
        };
        About {
            version: ipc::VERSION.into(),
            pid: std::process::id(),
            device: unit.map(name_of),
            wanted: wanted(&state, &self.device.wanted()),
            state: state.to_string(),
        }
    }

    fn screenshot(&self, region: Option<Region>, shrink: u32) -> Result<Screenshot, String> {
        let (frame, picture) = self.look_from(shown(&self.live()?.input))?;
        let area = part(picture, region).ok_or_else(|| outside(picture))?;
        shot(&frame, picture, area, shrink.max(1))
    }

    fn input(&self, steps: Vec<Step>, then: Option<Wait>, gone: Gone) -> Result<Acted, String> {
        let live = self.live()?;
        if steps == [Step::ReleaseAll] {
            live.input.stop().wait().map_err(|e| e.to_string())?;
            return self.acted(&live.input, None, None, gone);
        }
        let picture = live.picture.area();
        let actions = steps
            .iter()
            .map(|step| action(*step, picture).ok_or_else(|| outside(picture)))
            .collect::<Result<Vec<_>, _>>()?;
        let then = then
            .map(|wait| self.prepare(&wait, shown(&live.input)))
            .transpose()?;
        let sent = live.input.send(actions).wait_unless(gone);
        sent.map_err(|e| e.to_string())?;
        let placed = steps.iter().any(|s| matches!(s, Step::MoveTo { .. }));
        let picture = placed.then(|| region_of(picture));
        self.acted(&live.input, picture, then, gone)
    }

    fn type_text(&self, text: &str, then: Option<Wait>, gone: Gone) -> Result<Acted, String> {
        let strokes = text::keystrokes(text)
            .map_err(|c| format!("nothing typed: a US keyboard has no key for {c:?}"))?;
        let input = self.live()?.input;
        let then = then
            .map(|wait| self.prepare(&wait, shown(&input)))
            .transpose()?;
        let typed = input.send(strokes).wait_unless(gone);
        typed.map_err(|e| e.to_string())?;
        self.acted(&input, None, then, gone)
    }

    fn connect(&self) -> Result<(), String> {
        let connected = self.live()?.input.connect().wait();
        connected.map_err(|e| e.to_string())
    }

    fn disconnect(&self) -> Result<(), String> {
        let disconnected = self.live()?.input.disconnect().wait();
        disconnected.map_err(|e| e.to_string())
    }

    fn modes(&self) -> Result<Modes, String> {
        let live = self.live()?;
        Ok(Modes {
            current: mode_of(live.mode),
            modes: live.modes.iter().copied().map(mode_of).collect(),
        })
    }

    fn use_mode(&self, wanted: WantedMode) -> Result<ipc::Mode, String> {
        let before = self.live()?;
        let mode = nearest(&before.modes, wanted)
            .ok_or("the device does not have this mode; `benchside mode` lists those it has")?;
        if mode == before.mode {
            return Ok(mode_of(mode));
        }
        self.device.use_mode(mode);
        let deadline = Instant::now() + NEW_MODE;
        let why = loop {
            match self.device.state() {
                State::Live(now) if now.generation != before.generation => {
                    if now.mode == mode {
                        return Ok(mode_of(mode));
                    }
                    break "the device streams in another mode".into();
                }
                State::Failed { why, .. } => break why,
                state if Instant::now() >= deadline => break state.to_string(),
                _ => thread::sleep(LOOK_EVERY),
            }
        };
        // It would be tried again and again in the mode that failed.
        self.device.use_mode(before.mode);
        let deadline = Instant::now() + NEW_MODE;
        while self.live().is_err() && Instant::now() < deadline {
            thread::sleep(LOOK_EVERY);
        }
        Err(format!("cannot use the mode: {why}"))
    }

    fn picture(&self, change: PictureChange) -> Result<Picture, String> {
        if !self.live()?.adjustable {
            return Err(device::NOT_ADJUSTABLE.into());
        }
        let before = self.device.picture_settings();
        let new = changed(before, change);
        // Also what is set already: the chip may have refused it.
        if change != PictureChange::default() {
            let set = self.device.set_picture_settings(new).recv();
            set.map_err(|_| "the device is no longer in use")??;
        }
        Ok(picture_of(new))
    }

    fn window_input(&self, on: bool) -> Result<(), String> {
        let gate = self.gate.as_ref().ok_or("this Benchside has no window")?;
        if on {
            gate.open();
            return Ok(());
        }
        let live = self.live().ok();
        let closed = gate.close(live.as_ref().map(|l| &l.input));
        closed.map_err(|e| format!("off, but what the window held may still be down: {e}"))
    }

    fn wait(&self, wait: Wait, gone: Gone) -> Result<Waited, String> {
        self.finish(self.prepare(&wait, None)?, gone)
    }

    fn reading(&self, reading: ipc::Reading) -> Result<(), String> {
        self.values.readings.take(reading);
        Ok(())
    }

    fn state(&self) -> Result<serde_json::Value, String> {
        let mut now = Snapshot::default();
        self.values.sample(&mut now);
        serde_json::to_value(now.values).map_err(|e| e.to_string())
    }
}

/// The device to use as soon as that is possible. Without its place if the one that was
/// chosen or in use `before` was at another: this may be its twin.
fn wanted(state: &State, before: &Wanted) -> Option<WantedDevice> {
    let unit = match state {
        State::Waiting(Wanted::Serial(serial)) => {
            return Some(WantedDevice {
                serial: Some(serial.clone()),
                place: None,
            });
        }
        State::Waiting(Wanted::Unit(unit))
        | State::Opening(unit)
        | State::NotSetUp(unit)
        | State::Lent(unit) => unit,
        State::Failed { unit, .. } => unit.as_ref()?,
        State::Waiting(Wanted::Any) | State::Choose(_) | State::Live(_) => return None,
    };
    let moved = matches!(before, Wanted::Unit(before) if before != unit);
    let DeviceName { serial, place } = name_of(unit);
    Some(WantedDevice {
        serial,
        place: (!moved).then_some(place),
    })
}

pub fn name_of(unit: &Unit) -> DeviceName {
    DeviceName {
        serial: unit.serial.clone(),
        place: unit.location.to_string(),
    }
}

fn mode_of(mode: Mode) -> ipc::Mode {
    let Mode { width, height, fps } = mode;
    ipc::Mode { width, height, fps }
}

pub fn picture_of(settings: PictureSettings) -> Picture {
    Picture {
        brightness: settings.brightness,
        contrast: settings.contrast,
        saturation: settings.saturation,
        hue: settings.hue,
        sharpness: settings
            .sharpness
            .map_or(Sharpness::Off, Sharpness::Strength),
        colour_processing: settings.colour_processing,
    }
}

pub fn changed(before: PictureSettings, change: PictureChange) -> PictureSettings {
    let base = if change.reset {
        PictureSettings::UNCHANGED
    } else {
        before
    };
    PictureSettings {
        brightness: change.brightness.unwrap_or(base.brightness),
        contrast: change.contrast.unwrap_or(base.contrast),
        saturation: change.saturation.unwrap_or(base.saturation),
        hue: change.hue.unwrap_or(base.hue),
        sharpness: match change.sharpness {
            None => base.sharpness,
            Some(Sharpness::Off) => None,
            Some(Sharpness::Strength(n)) => Some(n),
        },
        colour_processing: change.colour_processing.unwrap_or(base.colour_processing),
    }
}

/// The mode of the `wanted` size with the nearest rate, which rounds to the
/// same number; the first of that size if no rate is wanted.
fn nearest(modes: &[Mode], wanted: WantedMode) -> Option<Mode> {
    let size = (wanted.width, wanted.height);
    let mut sized = modes.iter().filter(|m| (m.width, m.height) == size);
    let Some(fps) = wanted.fps else {
        return sized.next().copied();
    };
    let off = |m: &Mode| (m.fps - fps).abs();
    sized
        .filter(|m| off(m) < 0.5)
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .copied()
}

/// `area` of `frame`, where `picture` is the target's, `shrink` times smaller.
fn shot(frame: &Frame, picture: Area, area: Area, shrink: u32) -> Result<Screenshot, String> {
    let image = Image::cut(&frame.data, frame.width, area);
    let png = match shrink {
        1 => image.png(),
        by => image.shrink(by).png(),
    };
    Ok(Screenshot {
        picture: region_of(picture),
        png: png.map_err(|e| e.to_string())?,
    })
}

/// What `keep` asks for of `picture`, in the frame.
fn area_to_keep(keep: Keep, picture: Area, changed: &[Area]) -> Result<Option<Area>, String> {
    let region = match keep {
        Keep::Nothing => return Ok(None),
        Keep::Picture => None,
        Keep::Part(region) => Some(region),
        Keep::Changed => changed.first().copied().map(region_of),
    };
    let area = part(picture, region).ok_or_else(|| outside(picture))?;
    Ok(Some(area))
}

/// `region` of `picture`, in the frame; nothing if it does not fit.
pub fn part(picture: Area, region: Option<Region>) -> Option<Area> {
    let Some(r) = region else {
        return Some(picture);
    };
    let fits = |at: u32, size: u32, all: u32| {
        size > 0 && at.checked_add(size).is_some_and(|end| end <= all)
    };
    let inside = fits(r.x, r.width, picture.width) && fits(r.y, r.height, picture.height);
    inside.then(|| Area {
        x: picture.x + r.x,
        y: picture.y + r.y,
        width: r.width,
        height: r.height,
    })
}

fn outside(picture: Area) -> String {
    let Area { width, height, .. } = picture;
    format!("outside the picture, which is {width}x{height}")
}

/// What carries out `step`; nothing if it is to a pixel outside `picture`.
fn action(step: Step, picture: Area) -> Option<Action> {
    Some(match step {
        Step::Key { usage, down } => Action::Key { usage, down },
        Step::Button { button, down } => Action::Button {
            button: match button {
                ipc::Button::Left => Button::Left,
                ipc::Button::Right => Button::Right,
                ipc::Button::Middle => Button::Middle,
                ipc::Button::Back => Button::Back,
                ipc::Button::Forward => Button::Forward,
            },
            down,
        },
        Step::MoveTo { x, y } => {
            // The middle of the pixel.
            let scale = |at: u32, size: u32| {
                let part = (f64::from(at) + 0.5) / f64::from(size);
                (at < size).then(|| (part * f64::from(POSITION_MAX)).round() as u16)
            };
            Action::MoveTo {
                x: scale(x, picture.width)?,
                y: scale(y, picture.height)?,
            }
        }
        Step::MoveBy { dx, dy } => Action::MoveBy { dx, dy },
        Step::Wheel(notches) => Action::Wheel(notches),
        Step::ReleaseAll => Action::ReleaseAll,
    })
}

#[cfg(test)]
mod tests {
    use device::Location;

    use super::*;

    const PICTURE: Area = Area {
        x: 128,
        y: 0,
        width: 1664,
        height: 1080,
    };

    fn region(x: u32, y: u32, width: u32, height: u32) -> Region {
        Region {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_target_that_does_not_see_the_keyboard_is_told_apart() {
        let ready = |connected| {
            input::State::Ready(input::Info {
                version: 0x38,
                connected,
                num_lock: false,
                caps_lock: false,
                scroll_lock: false,
            })
        };
        assert!(unseen(&ready(false)));
        assert!(!unseen(&ready(true)));
        // Not known.
        assert!(!unseen(&input::State::Unavailable("no port".into())));
        assert!(!unseen(&input::State::Disconnected));
    }

    #[test]
    fn a_wait_that_failed_does_not_say_that_an_unseen_input_arrived() {
        assert_eq!(
            not_waited("no signal", false),
            "the target has the input, but the wait failed: no signal"
        );
        assert_eq!(
            not_waited("no signal", true),
            "the wait failed: no signal; the target did not see the keyboard and mouse: \
             check its USB cable, unless it was off, asleep or restarting"
        );
    }

    #[test]
    fn a_connection_checks_the_version_of_the_program() {
        assert_eq!(ipc::VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn an_owner_without_a_device_tells_which_one_it_wants() {
        let unit = |serial: Option<&str>| Unit {
            serial: serial.map(str::to_string),
            location: Location {
                bus: "01".into(),
                ports: vec![2],
            },
        };
        let a = || unit(Some("A1"));
        let failed = |unit| State::Failed {
            unit,
            why: "busy".into(),
        };
        let wants = |serial: Option<&str>, place: Option<&str>| {
            Some(WantedDevice {
                serial: serial.map(str::to_string),
                place: place.map(str::to_string),
            })
        };
        let named = State::Waiting(Wanted::Serial("A1".into()));
        assert_eq!(wanted(&named, &Wanted::Any), wants(Some("A1"), None));
        let opening = State::Opening(unit(None));
        assert_eq!(wanted(&opening, &Wanted::Any), wants(None, Some("01-2")));
        // The one that was in use was at another place: this may be its twin.
        let mut before = a();
        before.location.ports = vec![3];
        let twin = wanted(&failed(Some(a())), &Wanted::Unit(before));
        assert_eq!(twin, wants(Some("A1"), None));
        for state in [
            State::Waiting(Wanted::Unit(a())),
            State::Opening(a()),
            State::NotSetUp(a()),
            State::Lent(a()),
            failed(Some(a())),
        ] {
            let expected = wants(Some("A1"), Some("01-2"));
            for before in [Wanted::Any, Wanted::Unit(a())] {
                assert_eq!(wanted(&state, &before), expected, "{state}");
            }
        }
        for state in [
            State::Waiting(Wanted::Any),
            State::Choose(vec![a(), unit(Some("B2"))]),
            failed(None),
        ] {
            assert_eq!(wanted(&state, &Wanted::Any), None, "{state}");
        }
    }

    #[test]
    fn a_frame_from_before_an_input_is_not_taken_for_one_behind_it() {
        let (mut publisher, picture) = device::picture::channel(2, 2);
        publisher.publish(&mut vec![16; 8]);
        assert_eq!(newest(&picture, None).unwrap().data[0], 16);
        let from = Instant::now() + Duration::from_millis(50);
        let seen = picture.clone();
        // Ends with the first frame behind `from`.
        let later = thread::spawn(move || {
            let mut luma = 16;
            while seen.wait_newer(0, STALE).unwrap().done_at < from {
                thread::sleep(Duration::from_millis(10));
                luma += 1;
                publisher.publish(&mut vec![luma; 8]);
            }
            (publisher, luma)
        });
        let behind = newest(&picture, Some(from)).unwrap().data[0];
        let (_publisher, last) = later.join().unwrap();
        assert_eq!(behind, last);
        // The video has stopped.
        let never = Instant::now() + Duration::from_millis(10);
        assert!(newest(&picture, Some(never)).is_err());
    }

    #[test]
    fn a_region_counts_from_the_picture_and_has_to_fit() {
        assert_eq!(part(PICTURE, None), Some(PICTURE));
        let inside = Area {
            x: 138,
            y: 20,
            width: 30,
            height: 40,
        };
        assert_eq!(part(PICTURE, Some(region(10, 20, 30, 40))), Some(inside));
        let all = region(0, 0, 1664, 1080);
        assert_eq!(part(PICTURE, Some(all)), Some(PICTURE));
        for bad in [
            region(1, 0, 1664, 1080),
            region(0, 1, 1664, 1080),
            region(0, 0, 0, 5),
            region(u32::MAX, 0, 2, 2),
        ] {
            assert_eq!(part(PICTURE, Some(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn the_whole_picture_is_kept_if_nothing_changed() {
        let kept = |changed: &[Area]| area_to_keep(Keep::Changed, PICTURE, changed).unwrap();
        let changed = Area {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        };
        assert_eq!(kept(&[changed]), Some(Area { x: 138, ..changed }));
        assert_eq!(kept(&[]), Some(PICTURE));
    }

    #[test]
    fn a_pixel_becomes_a_place_on_the_screen() {
        let at = |x, y| action(Step::MoveTo { x, y }, PICTURE);
        assert_eq!(at(0, 0), Some(Action::MoveTo { x: 1, y: 2 }));
        assert_eq!(at(1663, 1079), Some(Action::MoveTo { x: 4094, y: 4093 }));
        assert_eq!(at(832, 540), Some(Action::MoveTo { x: 2049, y: 2049 }));
        assert_eq!(at(1664, 0), None);
        assert_eq!(at(0, 1080), None);
    }

    #[test]
    fn a_mode_is_found_by_its_size_and_about_its_rate() {
        let mode = |width, height, fps| Mode { width, height, fps };
        let modes = [
            mode(1920, 1080, 60.000_24),
            mode(1920, 1080, 59.94),
            mode(1920, 1080, 30.0),
            mode(1280, 720, 60.0),
        ];
        let found = |width, height, fps| nearest(&modes, WantedMode { width, height, fps });
        assert_eq!(found(1920, 1080, None), Some(modes[0]));
        assert_eq!(found(1280, 720, None), Some(modes[3]));
        assert_eq!(found(1920, 1080, Some(60.0)), Some(modes[0]));
        assert_eq!(found(1920, 1080, Some(59.94)), Some(modes[1]));
        assert_eq!(found(1920, 1080, Some(30.0)), Some(modes[2]));
        assert_eq!(found(1920, 1080, Some(50.0)), None);
        assert_eq!(found(640, 480, None), None);
    }

    #[test]
    fn a_change_of_the_picture_keeps_what_it_does_not_name() {
        let before = PictureSettings {
            brightness: 5,
            hue: 9,
            ..Default::default()
        };
        let none = PictureChange::default();
        assert_eq!(changed(before, none), before);
        let some = PictureChange {
            contrast: Some(100),
            sharpness: Some(Sharpness::Off),
            colour_processing: Some(false),
            ..none
        };
        let expected = PictureSettings {
            contrast: 100,
            sharpness: None,
            colour_processing: false,
            ..before
        };
        assert_eq!(changed(before, some), expected);
        let reset = PictureChange {
            reset: true,
            saturation: Some(0),
            ..none
        };
        let expected = PictureSettings {
            saturation: 0,
            ..PictureSettings::UNCHANGED
        };
        assert_eq!(changed(before, reset), expected);
    }
}
