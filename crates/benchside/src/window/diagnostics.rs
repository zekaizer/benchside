//! The basic diagnostics: whether each part works, or what is wrong with it.
//! Counts are of the last minute, so that old trouble is forgotten.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use device::{Handle, Signal, State, input, sound};
use diag::events::Log;
use diag::{History, Snapshot, Step, Value};
use eframe::egui::{Align, Color32, Context, Layout, Pos2, Rect, RichText, Sense, Ui, Vec2, pos2};

use super::details::{Details, clock};
use super::speaker::Speaker;
use super::theme::Palette;

/// Between snapshots.
pub const EVERY: Duration = Duration::from_secs(1);
const LATELY: Duration = Duration::from_secs(60);
/// Enough for [`LATELY`].
const SNAPSHOTS: usize = 62;

/// Below this part of the rate of the capture mode, the video is slow.
const SLOW: f64 = 0.9;
/// Part of the frames of a minute that may be dropped.
const DROPPED: f64 = 0.01;
/// Packets of a minute that may be lost, of 60,000. The start of a stream and
/// every change of the picture settings cost a few.
const LOST: u64 = 60;
/// Times in a minute that the player may run out of sound.
const GAPS: u64 = 2;

pub struct Diagnostics {
    history: Arc<Mutex<History>>,
    started: Instant,
    /// When the last snapshot was taken.
    taken: Option<Instant>,
    /// The stream that the counters are of.
    stream: Option<u64>,
    events: Log,
    details: Details,
}

impl Diagnostics {
    pub fn new(events: Log) -> Diagnostics {
        let history = Arc::new(Mutex::new(History::new(SNAPSHOTS)));
        Diagnostics {
            details: Details::new(history.clone(), events.clone()),
            history,
            started: Instant::now(),
            taken: None,
            stream: None,
            events,
        }
    }

    /// Take a snapshot if the last one is a second old or of another `stream`.
    /// Whether it did.
    pub fn follow(
        &mut self,
        now: Instant,
        stream: Option<u64>,
        sample: impl FnOnce(&mut Snapshot),
    ) -> bool {
        let mut history = self.history.lock().unwrap();
        if self.stream != stream {
            let ended = std::mem::replace(&mut *history, History::new(SNAPSHOTS));
            if self.stream.is_some() {
                self.details.keep_before(ended);
            }
        } else if self.taken.is_some_and(|t| now - t < EVERY) {
            return false;
        }
        (self.stream, self.taken) = (stream, Some(now));
        let mut snapshot = Snapshot::default();
        sample(&mut snapshot);
        history.push(now - self.started, snapshot);
        true
    }

    /// The window with the details, if it is open.
    pub fn window(&self, ctx: &Context, device: &Handle) {
        self.details.show(ctx, device);
    }

    /// Frames received per second, once that is known.
    pub fn fps(&self) -> Option<f64> {
        fps(&self.history.lock().unwrap())
    }

    pub fn show(&self, ui: &mut Ui, state: &State, speaker: &Speaker) {
        for check in self.checks(state, speaker) {
            check.show(ui);
            ui.add_space(4.0);
        }
        let p = Palette::of(ui);
        let small = |ui: &mut Ui, text| ui.label(RichText::new(text).small().color(p.muted));
        if matches!(state, State::Live(_)) {
            small(ui, "Counts are of the last minute.");
        }
        if let Some(event) = self.events.last() {
            ui.separator();
            small(ui, "Last event");
            let text = format!("{} {}", clock(event.t_ms), event.message);
            let fields: Vec<String> = event
                .fields
                .iter()
                .map(|(name, value)| format!("{name} {value}"))
                .collect();
            let label = ui.label(RichText::new(text).monospace());
            if !fields.is_empty() {
                label.on_hover_text(RichText::new(fields.join("\n")).monospace());
            }
        }
        ui.add_space(4.0);
        self.details.buttons(ui);
    }

    fn checks(&self, state: &State, speaker: &Speaker) -> Vec<Check> {
        let State::Live(live) = state else {
            return vec![device(state)];
        };
        let h = &self.history.lock().unwrap();
        let bus = h.latest().and_then(|(_, s)| s.get("video.bus"));
        let silent = match live.sound.state() {
            sound::State::Unavailable(why) => Some(why),
            _ => speaker.problem(&live.sound),
        };
        vec![
            signal(live.source),
            video(h, live.mode.fps),
            sound(h, silent, speaker.volume().is_some()),
            input(h, live.input.state()),
            usb(bus),
        ]
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Fine,
    /// As somebody wanted it, or not known.
    Note(&'static str),
    Problem(&'static str),
}

/// One line about a part, and what it is based on.
#[derive(Debug)]
struct Check {
    part: &'static str,
    verdict: Verdict,
    detail: String,
    /// Only if there is something to see in it.
    graph: Option<Graph>,
}

/// The last minute, a bar for every second.
#[derive(Debug)]
struct Graph {
    bars: Vec<Bar>,
    /// The value of a bar as high as the graph.
    top: f64,
    unit: &'static str,
    note: String,
}

#[derive(Debug)]
struct Bar {
    step: Step,
    wrong: bool,
}

fn fps(h: &History) -> Option<f64> {
    h.steps("picture.received", LATELY)
        .last()
        .map(Step::per_second)
}

/// How much `counter` grew in the last minute.
fn lately(h: &History, counter: &str) -> u64 {
    h.steps(counter, LATELY).iter().map(|s| s.grown).sum()
}

/// Of one that is not in use.
fn device(state: &State) -> Check {
    let verdict = match state {
        State::Failed { .. } => Verdict::Problem("Fails"),
        State::Waiting(_) => Verdict::Note("None"),
        _ => Verdict::Note("Not in use"),
    };
    Check::new("device", verdict, state.to_string())
}

fn signal(source: Option<Signal>) -> Check {
    let (verdict, detail) = match source {
        Some(s) => (
            Verdict::Fine,
            format!("{}x{} when last read", s.width, s.height),
        ),
        None => (Verdict::Problem("None"), "when last read".into()),
    };
    Check::new("signal", verdict, detail)
}

/// `wanted`: the frame rate of the capture mode.
fn video(h: &History, wanted: f64) -> Check {
    let steps = h.steps("picture.received", LATELY);
    let dropped = lately(h, "video.dropped");
    let Some(fps) = steps.last().map(Step::per_second) else {
        return Check::new("video", Verdict::Fine, "starting".into());
    };
    let slow = |s: &Step| s.per_second() < wanted * SLOW;
    let verdict = match () {
        () if fps == 0.0 => Verdict::Problem("No frames"),
        () if steps.last().is_some_and(slow) => Verdict::Problem("Slow"),
        () if dropped as f64 > wanted * LATELY.as_secs_f64() * DROPPED => {
            Verdict::Problem("Loses frames")
        }
        () => Verdict::Fine,
    };
    let mut check = Check::new("video", verdict, format!("{fps:.0} fps, dropped {dropped}"));
    if steps.iter().any(slow) {
        let lowest = steps.iter().map(Step::per_second).fold(wanted, f64::min);
        let bars = steps.into_iter().map(|step| Bar {
            wrong: slow(&step),
            step,
        });
        check.graph = Some(Graph {
            bars: bars.collect(),
            top: wanted,
            unit: "fps",
            note: format!("lowest {lowest:.0} fps"),
        });
    }
    check
}

/// `silent`: why nothing is heard although it should. `on`: it is played.
fn sound(h: &History, silent: Option<String>, on: bool) -> Check {
    if !on {
        return Check::new("sound", Verdict::Note("Off"), "not received".into());
    }
    let (bad, empty) = (h.steps("sound.bad", LATELY), h.steps("sound.empty", LATELY));
    let losses: Vec<Step> = bad
        .into_iter()
        .zip(empty)
        .map(|(bad, empty)| Step {
            grown: bad.grown + empty.grown,
            ..bad
        })
        .collect();
    let lost: u64 = losses.iter().map(|s| s.grown).sum();
    let gaps = lately(h, "playback.underruns");
    let counts = format!("lost {lost}, gaps {gaps}");
    let (verdict, detail) = match silent {
        Some(why) => (Verdict::Problem("None"), why),
        None if lost > LOST || gaps > GAPS => (Verdict::Problem("Breaks up"), counts),
        None => (Verdict::Fine, counts),
    };
    let mut check = Check::new("sound", verdict, detail);
    if lost > 0 {
        let most = losses.iter().map(Step::per_second).fold(0.0, f64::max);
        let bars = losses.into_iter().map(|step| Bar {
            wrong: step.grown > 0,
            step,
        });
        check.graph = Some(Graph {
            bars: bars.collect(),
            // A few lost packets are not to look like many.
            top: most.max(100.0),
            unit: "packets lost per s",
            note: format!("most {most:.0} per s"),
        });
    }
    check
}

fn input(h: &History, state: input::State) -> Check {
    let (asked, answered) = (lately(h, "input.commands"), lately(h, "input.answers"));
    let failed = lately(h, "input.refused") + lately(h, "input.unanswered");
    let counts = format!("answered {answered}/{asked}");
    let (verdict, detail) = match state {
        input::State::Unavailable(why) => (Verdict::Problem("None"), why),
        input::State::Disconnected => (Verdict::Note("Disconnected"), "on request".into()),
        input::State::Ready(info) if !info.connected => (
            Verdict::Problem("Not seen"),
            "by the target: its USB cable, or it is off or asleep".into(),
        ),
        input::State::Ready(_) if failed > 0 => (Verdict::Problem("Fails at times"), counts),
        input::State::Ready(_) => (Verdict::Fine, counts),
    };
    Check::new("input", verdict, detail)
}

/// `bus`: the speed as the component reports it.
fn usb(bus: Option<&Value>) -> Check {
    let speed = match bus {
        Some(Value::Text(speed)) => speed.as_str(),
        _ => "unknown",
    };
    let (verdict, detail) = match speed {
        "Super" | "SuperPlus" => (Verdict::Fine, format!("{speed}Speed")),
        "Low" | "Full" | "High" => (
            Verdict::Problem("Slow"),
            format!("{speed} Speed: the video needs a USB 3 port and cable"),
        ),
        _ => (
            Verdict::Note("Unknown"),
            "no speed from this computer".into(),
        ),
    };
    Check::new("usb", verdict, detail)
}

impl Check {
    fn new(part: &'static str, verdict: Verdict, detail: String) -> Check {
        Check {
            part,
            verdict,
            detail,
            graph: None,
        }
    }

    fn show(&self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let (text, colour) = match self.verdict {
            Verdict::Fine => ("OK", p.ok),
            Verdict::Note(text) => (text, p.muted),
            Verdict::Problem(text) => (text, p.error),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            // Rows as high as their text.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                ui.monospace(self.part);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(text).monospace().color(colour));
                });
            });
            ui.label(RichText::new(&self.detail).monospace().color(p.muted));
            if let Some(graph) = &self.graph {
                graph.show(ui);
            }
        });
    }
}

impl Graph {
    fn show(&self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let size = Vec2::new(ui.available_width(), 28.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, p.background);
        for bar in &self.bars {
            let colour = if bar.wrong { p.error } else { p.muted };
            painter.rect_filled(self.place(bar, rect), 0.0, colour);
        }
        let under = response.hover_pos().and_then(|at| {
            let at_bar = |b: &&Bar| self.column(b, rect).contains(pos2(at.x, rect.center().y));
            self.bars.iter().find(at_bar)
        });
        if let Some(bar) = under {
            let ago = bar.step.ago.as_secs_f64();
            let value = bar.step.per_second();
            let text = format!("{ago:.0} s ago: {value:.0} {}", self.unit);
            response.on_hover_text(RichText::new(text).monospace());
        }
        let text = |ui: &mut Ui, text: &str, colour: Color32| {
            ui.label(RichText::new(text).monospace().color(colour));
        };
        ui.horizontal(|ui| {
            text(ui, "60 s ago", p.muted);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                text(ui, "now", p.muted);
                ui.centered_and_justified(|ui| text(ui, &self.note, p.muted));
            });
        });
    }

    /// The whole height at the time of `bar`.
    fn column(&self, bar: &Bar, rect: Rect) -> Rect {
        let x = |ago: Duration| rect.right() - rect.width() * ago.div_duration_f32(LATELY);
        let (from, to) = (x(bar.step.ago + bar.step.took), x(bar.step.ago));
        Rect::from_x_y_ranges(from.max(rect.left())..=to, rect.y_range())
    }

    fn place(&self, bar: &Bar, rect: Rect) -> Rect {
        let column = self.column(bar, rect);
        let part = (bar.step.per_second() / self.top).min(1.0) as f32;
        // Anything wrong is to be seen, however little.
        let least = if bar.wrong { 2.0 } else { 0.0 };
        let top = rect.bottom() - (rect.height() * part).max(least);
        let gap = (column.width() * 0.25).min(1.0);
        Rect::from_min_max(Pos2::new(column.left() + gap, top), column.max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot per second; `at(n, snapshot)` fills the one at second `n`.
    fn history(seconds: u64, at: impl Fn(u64, &mut Snapshot)) -> History {
        let mut h = History::new(SNAPSHOTS);
        for n in 0..=seconds {
            let mut s = Snapshot::default();
            at(n, &mut s);
            h.push(Duration::from_secs(n), s);
        }
        h
    }

    fn frames(received: u64, dropped: u64) -> impl Fn(&mut Snapshot) {
        move |s| {
            s.counter("picture.received", received);
            s.counter("video.dropped", dropped);
        }
    }

    fn packets(s: &mut Snapshot, bad: u64, empty: u64, underruns: u64) {
        s.counter("sound.bad", bad);
        s.counter("sound.empty", empty);
        s.counter("playback.underruns", underruns);
    }

    fn ready(connected: bool) -> input::State {
        input::State::Ready(input::Info {
            version: 0x38,
            connected,
            num_lock: false,
            caps_lock: false,
            scroll_lock: false,
        })
    }

    #[test]
    fn a_snapshot_is_taken_once_a_second() {
        let recorder =
            diag::events::Recorder::new(Instant::now(), tracing::Level::INFO, 0, 1, None);
        let mut d = Diagnostics::new(recorder.log());
        let t = Instant::now();
        let mut at = |ms, stream, n| {
            let taken = d.follow(t + Duration::from_millis(ms), Some(stream), frames(n, 0));
            (taken, d.fps())
        };
        assert_eq!(at(0, 1, 100), (true, None));
        assert_eq!(at(500, 1, 130), (false, None));
        assert_eq!(at(1000, 1, 160), (true, Some(60.0)));
        assert_eq!(at(1500, 1, 175), (false, Some(60.0)));
        assert_eq!(at(2000, 1, 190), (true, Some(30.0)));
        // Another stream counts from the start.
        assert_eq!(at(2100, 2, 5), (true, None));
        assert_eq!(at(3100, 2, 65), (true, Some(60.0)));
    }

    #[test]
    fn a_report_has_what_was_before_the_device_was_opened_again() {
        let recorder =
            diag::events::Recorder::new(Instant::now(), tracing::Level::INFO, 0, 1, None);
        let mut d = Diagnostics::new(recorder.log());
        let t = Instant::now();
        let mut at = |s, stream, dropped| {
            d.follow(t + Duration::from_secs(s), stream, frames(0, dropped));
        };
        at(0, Some(1), 0);
        at(1, Some(1), 4321);
        // Longer than one snapshot without a stream.
        at(2, None, 0);
        at(3, None, 0);
        at(4, Some(2), 7);
        let name = format!("benchside-before-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir(&directory).unwrap();
        let path = d.details.save_in(&directory).unwrap();
        let report = std::fs::read(path).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&report).unwrap();
        let newest = |of: &str| {
            let snapshots = report[of]["snapshots"].as_array()?;
            snapshots.last()?[1]["values"]["video.dropped"].as_u64()
        };
        assert_eq!([newest("before"), newest("history")], [Some(4321), Some(7)]);
    }

    #[test]
    fn steady_video_is_fine_and_needs_no_graph() {
        let check = video(&history(90, |n, s| frames(n * 60, 1)(s)), 60.0);
        assert_eq!(check.verdict, Verdict::Fine);
        assert_eq!(check.detail, "60 fps, dropped 0");
        assert!(check.graph.is_none());
    }

    #[test]
    fn video_says_what_is_wrong_now() {
        let now = |at: fn(u64) -> (u64, u64)| {
            let h = history(30, |n, s| {
                let (received, dropped) = at(n);
                frames(received, dropped)(s);
            });
            video(&h, 60.0).verdict
        };
        assert_eq!(now(|_| (500, 0)), Verdict::Problem("No frames"));
        assert_eq!(now(|n| (n * 50, 0)), Verdict::Problem("Slow"));
        assert_eq!(now(|n| (n * 58, n * 2)), Verdict::Problem("Loses frames"));
        assert_eq!(now(|n| (n * 59, n)), Verdict::Fine);
    }

    #[test]
    fn a_slow_second_stays_in_the_graph_for_a_minute() {
        // The frames of second 10 are missing.
        let at = |n: u64| if n < 10 { n } else { n - 1 } * 60;
        let check = video(&history(40, |n, s| frames(at(n), 0)(s)), 60.0);
        assert_eq!(check.verdict, Verdict::Fine, "it is over");
        let graph = check.graph.expect("there is something to see");
        assert_eq!(graph.note, "lowest 0 fps");
        let wrong: Vec<u64> = graph
            .bars
            .iter()
            .filter(|b| b.wrong)
            .map(|b| b.step.ago.as_secs())
            .collect();
        assert_eq!(wrong, [30]);
        let later = video(&history(80, |n, s| frames(at(n), 0)(s)), 60.0);
        assert!(later.graph.is_none());
    }

    #[test]
    fn sound_counts_bad_and_empty_packets() {
        let one_burst = |bad| history(30, move |n, s| packets(s, bad * (n / 20), n / 20, 0));
        let few = sound(&one_burst(2), None, true);
        assert_eq!(
            (few.verdict, &*few.detail),
            (Verdict::Fine, "lost 3, gaps 0")
        );
        assert_eq!(few.graph.expect("when they were lost").note, "most 3 per s");
        let many = sound(&one_burst(60), None, true);
        assert_eq!(many.verdict, Verdict::Problem("Breaks up"));
        let none = sound(&one_burst(0), None, true);
        assert_eq!(none.detail, "lost 1, gaps 0");
    }

    #[test]
    fn sound_that_is_not_heard_says_why() {
        let quiet = history(30, |_, s| packets(s, 0, 0, 0));
        let check = sound(&quiet, Some("no speaker found".into()), true);
        assert_eq!(check.verdict, Verdict::Problem("None"));
        assert_eq!(check.detail, "no speaker found");
        assert!(check.graph.is_none());
        let lossy = history(30, |n, s| packets(s, 60 * (n / 20), 0, 0));
        let off = sound(&lossy, None, false);
        assert_eq!(off.verdict, Verdict::Note("Off"));
        assert_eq!(off.detail, "not received");
        assert!(off.graph.is_none());
        let gaps = history(30, |n, s| packets(s, 0, 0, n / 10));
        assert_eq!(
            sound(&gaps, None, true).verdict,
            Verdict::Problem("Breaks up")
        );
    }

    #[test]
    fn input_says_whether_it_arrives() {
        let chip = |failed: u64| {
            history(30, move |n, s| {
                s.counter("input.commands", n);
                s.counter("input.answers", n - failed * (n / 30));
                s.counter("input.refused", 0);
                s.counter("input.unanswered", failed * (n / 30));
            })
        };
        let fine = input(&chip(0), ready(true));
        assert_eq!(
            (fine.verdict, &*fine.detail),
            (Verdict::Fine, "answered 30/30")
        );
        let failing = input(&chip(1), ready(true));
        assert_eq!(failing.verdict, Verdict::Problem("Fails at times"));
        assert_eq!(failing.detail, "answered 29/30");
        let of = |state| input(&chip(0), state).verdict;
        assert_eq!(of(ready(false)), Verdict::Problem("Not seen"));
        assert_eq!(
            of(input::State::Disconnected),
            Verdict::Note("Disconnected")
        );
        let gone = input::State::Unavailable("no chip".into());
        assert_eq!(of(gone), Verdict::Problem("None"));
    }

    #[test]
    fn a_device_that_is_not_in_use_says_why() {
        let waiting = device(&State::Waiting(device::Wanted::Any));
        assert_eq!(waiting.verdict, Verdict::Note("None"));
        let failed = device(&State::Failed {
            unit: None,
            why: "access denied".into(),
        });
        assert_eq!(failed.verdict, Verdict::Problem("Fails"));
        assert_eq!(failed.detail, "access denied");
    }

    #[test]
    fn a_missing_signal_and_a_slow_bus_are_problems() {
        assert_eq!(signal(None).verdict, Verdict::Problem("None"));
        let size = Signal {
            width: 1600,
            height: 1200,
        };
        assert_eq!(signal(Some(size)).detail, "1600x1200 when last read");
        let of = |speed: &str| usb(Some(&Value::Text(speed.into()))).verdict;
        assert_eq!(of("Super"), Verdict::Fine);
        assert_eq!(of("High"), Verdict::Problem("Slow"));
        assert_eq!(of("unknown"), Verdict::Note("Unknown"));
    }

    #[test]
    fn bars_are_where_their_time_is() {
        let step = |ago, grown| Step {
            ago: Duration::from_secs(ago),
            took: Duration::from_secs(1),
            grown,
        };
        let graph = Graph {
            bars: vec![],
            top: 60.0,
            unit: "",
            note: String::new(),
        };
        let rect = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(240.0, 30.0));
        let bar = |ago, grown, wrong| {
            let step = step(ago, grown);
            graph.place(&Bar { step, wrong }, rect)
        };
        let now = bar(0, 60, false);
        assert_eq!((now.right(), now.height()), (rect.right(), 30.0));
        assert_eq!(bar(30, 30, false).right(), rect.center().x);
        assert_eq!(bar(30, 30, false).height(), 15.0);
        assert_eq!(bar(5, 0, true).height(), 2.0);
    }
}
