//! The detailed diagnostics: every value and event, in a window of its own, and
//! the report with the same content.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use device::{Handle, State};
use diag::events::{Event, Log};
use diag::{History, Per, Value};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Button, CentralPanel, Color32, Context, CornerRadius, Frame, Label, Layout, Margin,
    Panel, Response, RichText, ScrollArea, Stroke, TextFormat, TextStyle, TextWrapMode, Ui, Vec2,
    ViewportBuilder, ViewportId,
};

use super::icon;
use super::theme::{BAR_HEIGHT, PANEL_TITLE, Palette};
use crate::{BUILD, files};

/// The first parts of the names, with what they are about. Others follow. In
/// this order three columns are about equally high.
const GROUPS: [(&str, &str); 10] = [
    ("", "App"),
    ("video", "Video"),
    ("input", "Keyboard and mouse"),
    ("picture", "Picture"),
    ("bars", "Black bars"),
    ("process", "Process"),
    ("sound", "Sound"),
    ("parts", "Parts of the device"),
    ("playback", "Playback"),
    ("reading", "Reading text"),
];
/// The least of a card.
const CARD_WIDTH: f32 = 320.0;
const CARD_GAP: f32 = 12.0;
const CARD_MARGIN: f32 = 12.0;
const ROW_GAP: f32 = 4.0;
const REMEDY_WIDTH: f32 = 230.0;

/// Clones are the same window.
#[derive(Clone)]
pub struct Details {
    history: Arc<Mutex<History>>,
    /// Of the last stream that ended, for the report.
    before: Arc<Mutex<Option<History>>>,
    events: Log,
    window: Arc<Mutex<Window>>,
}

#[derive(Default)]
struct Window {
    open: bool,
    /// What it shows instead of the newest, while it is paused.
    paused: Option<Arc<View>>,
    saved: Option<Result<PathBuf, String>>,
}

/// What the window shows at one time.
struct View {
    groups: Vec<Group>,
    events: Vec<Event>,
}

/// What one card shows.
#[derive(Debug, PartialEq)]
struct Group {
    /// The first part of the names.
    name: String,
    values: Vec<(String, String)>,
    counters: Vec<Counter>,
}

#[derive(Debug, PartialEq)]
struct Counter {
    name: String,
    total: String,
    /// Per second.
    change: String,
}

impl Details {
    pub fn new(history: Arc<Mutex<History>>, events: Log) -> Details {
        Details {
            history,
            before: Arc::default(),
            events,
            window: Arc::default(),
        }
    }

    /// The history of a stream that has `ended`.
    pub fn keep_before(&self, ended: History) {
        *self.before.lock().unwrap() = Some(ended);
    }

    fn window(&self) -> MutexGuard<'_, Window> {
        self.window.lock().unwrap()
    }

    /// The buttons to more than the basic diagnostics.
    pub fn buttons(&self, ui: &mut Ui) {
        ui.columns_const(|[left, right]| {
            let button = |ui: &mut Ui, name| {
                let button = ui.vertical_centered_justified(|ui| ui.button(name));
                button.inner
            };
            if button(left, "All details").clicked() {
                let mut window = self.window();
                if window.open {
                    left.ctx()
                        .send_viewport_cmd_to(id(), eframe::egui::ViewportCommand::Focus);
                }
                window.open = true;
            }
            if button(right, "Save report").on_hover_text(REPORT).clicked() {
                self.save();
            }
        });
        self.saved(ui);
    }

    fn save(&self) {
        let directory = files::home().map(|home| {
            let downloads = home.join("Downloads");
            if downloads.is_dir() { downloads } else { home }
        });
        let saved = match directory {
            Some(directory) => self.save_in(&directory).map_err(|e| e.to_string()),
            None => Err("no home directory".into()),
        };
        self.window().saved = Some(saved);
    }

    /// Never writes over another file.
    pub(super) fn save_in(&self, directory: &Path) -> io::Result<PathBuf> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let seconds = time.map_or(0, |t| t.as_secs());
        let name = format!("benchside-report-{seconds}");
        let report = serde_json::json!({
            "build": BUILD,
            "system": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
            "history": &*self.history.lock().unwrap(),
            "before": &*self.before.lock().unwrap(),
            "events": self.events.events(),
        });
        let report = serde_json::to_vec(&report)?;
        files::as_user(|| files::add(directory, &name, "json", &report))
    }

    /// How the last saving went.
    fn saved(&self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let (text, colour) = match &self.window().saved {
            None => return,
            Some(Ok(path)) => (format!("Saved as {}", path.display()), p.muted),
            Some(Err(e)) => (format!("Not saved: {e}"), p.error),
        };
        ui.label(RichText::new(text).small().color(colour));
    }

    /// The window, if it is open. To be called in every pass of the main one.
    pub fn show(&self, ctx: &Context, device: &Handle) {
        if !self.window().open {
            return;
        }
        let builder = ViewportBuilder::default()
            .with_title("Benchside diagnostics")
            .with_icon(icon::window())
            .with_inner_size([1080.0, 800.0])
            .with_min_inner_size([CARD_WIDTH + 2.0 * CARD_GAP, 320.0]);
        let (details, device) = (self.clone(), device.clone());
        ctx.show_viewport_deferred(id(), builder, move |ui, _| details.content(ui, &device));
    }

    fn view(&self) -> Arc<View> {
        if let Some(paused) = &self.window().paused {
            return paused.clone();
        }
        Arc::new(View {
            groups: groups(&self.history.lock().unwrap()),
            events: self.events.events(),
        })
    }

    fn content(&self, ui: &mut Ui, device: &Handle) {
        // Its first pass may come before one of the main window.
        #[cfg(windows)]
        super::taskbar::apply();
        if ui.input(|i| i.viewport().close_requested()) {
            *self.window() = Window::default();
            ui.ctx().request_repaint_of(ViewportId::ROOT);
        }
        let view = self.view();
        let p = Palette::of(ui);
        Panel::top("tools")
            .exact_size(BAR_HEIGHT)
            .show(ui, |ui| ui.horizontal_centered(|ui| self.tools(ui, &view)));
        Panel::bottom("events")
            .resizable(true)
            .default_size(200.0)
            .min_size(80.0)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(p.background).inner_margin(CARD_GAP))
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                card(ui, "Events", "", |ui| events(ui, &view.events));
            });
        CentralPanel::default()
            .frame(Frame::NONE.fill(p.background).inner_margin(CARD_GAP))
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = CARD_GAP;
                    recovery(ui, device);
                    columns(ui, &view.groups);
                });
            });
    }

    fn tools(&self, ui: &mut Ui, view: &Arc<View>) {
        let paused = self.window().paused.is_some();
        let pause = Button::new("Pause").selected(paused);
        let pause = ui.add(pause);
        if pause
            .on_hover_text("Keep these values and events on show")
            .clicked()
        {
            self.window().paused = (!paused).then(|| view.clone());
        }
        if ui.button("Save report").on_hover_text(REPORT).clicked() {
            self.save();
        }
        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
        self.saved(ui);
    }
}

const REPORT: &str = "The values of the last minute and the events, as a JSON file. \
                      It has the serial number of the device in it";

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("details")
}

/// Minutes, seconds and milliseconds.
pub fn clock(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn groups(h: &History) -> Vec<Group> {
    let Some((_, now)) = h.latest() else {
        return Vec::new();
    };
    let mut groups: Vec<Group> = GROUPS.map(|(name, _)| Group::new(name)).into();
    let mut group = |key: &str| {
        let (name, rest) = key.split_once('.').unwrap_or(("", key));
        let found = groups.iter().position(|g| g.name == name);
        let at = found.unwrap_or_else(|| {
            groups.push(Group::new(name));
            groups.len() - 1
        });
        (at, rest.to_owned())
    };
    let mut values = Vec::new();
    let mut counters = Vec::new();
    for (key, value) in now.iter() {
        let (at, name) = group(key);
        let text = match value {
            Value::Counter(total) => {
                let step = h.last_step(key);
                let counter = Counter {
                    name,
                    total: grouped(*total),
                    change: step.map_or("-".into(), |s| decimal(s.per_second())),
                };
                counters.push((at, counter));
                continue;
            }
            Value::Gauge(v) => decimal(*v),
            Value::Bool(v) => if *v { "yes" } else { "no" }.into(),
            Value::Text(v) => v.clone(),
        };
        values.push((at, (name, text)));
    }
    for (key, value) in h.derived() {
        // The change of a counter is beside it already.
        let plain = now
            .ratio_of(&key)
            .is_some_and(|r| r.per == Per::Second && r.scale == 1.0);
        if !plain {
            let (at, name) = group(&key);
            values.push((at, (name, value.map_or("-".into(), decimal))));
        }
    }
    values.sort();
    for (at, value) in values {
        groups[at].values.push(value);
    }
    for (at, counter) in counters {
        groups[at].counters.push(counter);
    }
    groups.retain(|g| !g.values.is_empty() || !g.counters.is_empty());
    groups
}

impl Group {
    fn new(name: &str) -> Group {
        Group {
            name: name.into(),
            values: Vec::new(),
            counters: Vec::new(),
        }
    }

    fn title(&self) -> &str {
        let known = GROUPS.iter().find(|(name, _)| *name == self.name);
        known.map_or(&self.name, |(_, title)| title)
    }

    /// About how many rows high its card is.
    fn rows(&self) -> usize {
        let table = if self.counters.is_empty() { 0 } else { 2 };
        let lines = |(name, text): &(String, String)| match name.len() + text.len() {
            0..=40 => 1,
            long => 1 + long.div_ceil(40),
        };
        let values: usize = self.values.iter().map(lines).sum();
        3 + values + table + self.counters.len()
    }

    fn show(&self, ui: &mut Ui) {
        card(ui, self.title(), &self.name, |ui| {
            for (name, text) in &self.values {
                value(ui, name, text);
            }
            if self.counters.is_empty() {
                return;
            }
            if !self.values.is_empty() {
                ui.add_space(ROW_GAP);
                ui.separator();
                ui.add_space(ROW_GAP);
            }
            let longest = |text: fn(&Counter) -> &str| {
                let lengths = self.counters.iter().map(|c| text(c).len());
                lengths.max().unwrap_or(0)
            };
            let widths = (
                longest(|c| &c.total).max("total".len()),
                longest(|c| &c.change).max("per s".len()),
            );
            let muted = Palette::of(ui).muted;
            row(ui, "", numbers(ui, widths, ("total", "per s"), |_| muted));
            for c in &self.counters {
                let p = Palette::of(ui);
                let colour = |text: &str| if text == "0" { p.muted } else { p.text };
                let numbers = numbers(ui, widths, (&c.total, &c.change), colour);
                row(ui, &c.name, numbers);
            }
        });
    }
}

/// A part of the window with a title of its own, and `name` at its right.
fn card<R>(ui: &mut Ui, title: &str, name: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let p = Palette::of(ui);
    let radius = ui.visuals().menu_corner_radius;
    let frame = Frame::NONE
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.divider))
        .corner_radius(radius);
    let card = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = CornerRadius {
            sw: 0,
            se: 0,
            ..radius
        };
        let head = Frame::NONE
            .fill(p.hover)
            .corner_radius(top)
            .inner_margin(Margin::symmetric(CARD_MARGIN as i8, 6));
        head.show(ui, |ui| {
            row_of(
                ui,
                |ui| ui.label(RichText::new(title).size(PANEL_TITLE).color(p.text)),
                |ui| ui.label(RichText::new(name).monospace().color(p.muted)),
            );
        });
        let body = Frame::NONE.inner_margin(Margin::same(CARD_MARGIN as i8));
        body.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            content(ui)
        })
        .inner
    });
    card.inner
}

/// One thing at the left and one at the right.
fn row_of(
    ui: &mut Ui,
    left: impl FnOnce(&mut Ui) -> Response,
    right: impl FnOnce(&mut Ui) -> Response,
) {
    ui.horizontal(|ui| {
        left(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn row(ui: &mut Ui, name: &str, right: LayoutJob) {
    let muted = Palette::of(ui).muted;
    row_of(
        ui,
        |ui| ui.label(RichText::new(name).monospace().color(muted)),
        |ui| ui.label(right),
    );
}

/// A long one is below its name.
fn value(ui: &mut Ui, name: &str, text: &str) {
    let p = Palette::of(ui);
    let font = TextStyle::Monospace.resolve(ui.style());
    let whole = format!("{name}  {text}");
    let line = ui.painter().layout_no_wrap(whole, font.clone(), p.text);
    if line.size().x <= ui.available_width() {
        let text = LayoutJob::simple_singleline(text.into(), font, p.text);
        row(ui, name, text);
    } else {
        ui.label(RichText::new(name).monospace().color(p.muted));
        ui.label(RichText::new(text).monospace().color(p.text));
    }
}

/// Aligned to the right in columns of `widths` characters.
fn numbers(
    ui: &Ui,
    widths: (usize, usize),
    (total, change): (&str, &str),
    colour: impl Fn(&str) -> Color32,
) -> LayoutJob {
    let font = TextStyle::Monospace.resolve(ui.style());
    let format = |text| TextFormat::simple(font.clone(), colour(text));
    let mut job = LayoutJob::default();
    let (first, second) = (widths.0, widths.1 + 2);
    job.append(&format!("{total:>first$}"), 0.0, format(total));
    job.append(&format!("{change:>second$}"), 0.0, format(change));
    job
}

/// A button that starts a part anew.
struct Remedy {
    name: &'static str,
    /// When it helps, and what it costs.
    about: &'static str,
    run: fn(&Handle, &State),
}

const REMEDIES: [Remedy; 4] = [
    Remedy {
        name: "Open the device again",
        about: "For a picture that is frozen or wrong. There is none for about a second.",
        run: |device, _| device.reopen(),
    },
    Remedy {
        name: "Reconnect keyboard and mouse",
        about: "For keys that stay down, or input that does not arrive. Lets go of all keys first.",
        run: |_, state| {
            if let State::Live(live) = state {
                live.input.reconnect();
            }
        },
    },
    Remedy {
        name: "Find black bars again",
        about: "For black bars that stay, or a picture that is cut off at its edges.",
        run: |_, state| {
            if let State::Live(live) = state {
                live.picture.find_bars_again();
            }
        },
    },
    Remedy {
        name: "Read the signal again",
        about: "For a wrong ratio after the target changed its resolution. Disturbs the sound \
                for a moment, and the device can lose the signal.",
        run: |device, _| {
            tracing::info!(target: "device", "reading the signal again");
            device.look_at_source();
        },
    },
];

/// Only the device can be opened again while there is no stream.
fn recovery(ui: &mut Ui, device: &Handle) {
    let state = device.state();
    let muted = Palette::of(ui).muted;
    let height = std::mem::take(&mut ui.spacing_mut().interact_size.y);
    card(ui, "Recovery", "", |ui| {
        for (n, remedy) in REMEDIES.iter().enumerate() {
            ui.horizontal(|ui| {
                let button = Button::new(remedy.name).min_size(Vec2::new(REMEDY_WIDTH, height));
                let possible = n == 0 || matches!(state, State::Live(_));
                if ui.add_enabled(possible, button).clicked() {
                    (remedy.run)(device, &state);
                }
                ui.add(Label::new(RichText::new(remedy.about).color(muted)).wrap());
            });
        }
    });
}

/// As many columns as there is room for, each group in the shortest so far.
fn columns(ui: &mut Ui, groups: &[Group]) {
    let room = ui.available_width() + CARD_GAP;
    let count = ((room / (CARD_WIDTH + CARD_GAP)) as usize).max(1);
    let width = (room / count as f32).floor() - CARD_GAP;
    let mut columns: Vec<(usize, Vec<&Group>)> = vec![(0, Vec::new()); count];
    for group in groups {
        let shortest = columns.iter_mut().min_by_key(|(rows, _)| *rows);
        let (rows, column) = shortest.expect("there is a column");
        *rows += group.rows();
        column.push(group);
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(CARD_GAP);
        ui.spacing_mut().interact_size.y = 0.0;
        for (_, column) in &columns {
            let top = Layout::top_down(Align::Min);
            ui.allocate_ui_with_layout(Vec2::new(width, 0.0), top, |ui| {
                ui.set_width(width);
                for group in column {
                    group.show(ui);
                }
            });
        }
    });
}

/// The newest at the bottom, which stays in view unless it is scrolled away.
fn events(ui: &mut Ui, events: &[Event]) {
    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
    ui.spacing_mut().item_spacing.y = 4.0;
    let height = ui.text_style_height(&TextStyle::Monospace);
    ScrollArea::both()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show_rows(ui, height, events.len(), |ui, rows| {
            for event in &events[rows] {
                ui.label(line(ui, event));
            }
        });
}

fn line(ui: &Ui, event: &Event) -> LayoutJob {
    let p = Palette::of(ui);
    let font = TextStyle::Monospace.resolve(ui.style());
    let mut job = LayoutJob::default();
    let mut add =
        |text: &str, colour| job.append(text, 0.0, TextFormat::simple(font.clone(), colour));
    // Of a library it is the path of a module.
    let (target, _) = event.target.split_once("::").unwrap_or((&event.target, ""));
    add(&format!("{} {target:<8} ", clock(event.t_ms)), p.muted);
    match &*event.level {
        "INFO" => {}
        "WARN" => add("WARN ", p.warning),
        level => add(&format!("{level} "), p.error),
    }
    add(&event.message, p.text);
    for (name, value) in &event.fields {
        add(&format!("  {name}={value}"), p.muted);
    }
    job
}

/// With separators for thousands.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// With one decimal below 1,000, unless it is a whole number.
fn decimal(v: f64) -> String {
    let tenths = (v * 10.0).round() as i64;
    if v >= 1000.0 || tenths % 10 == 0 {
        let whole = v.round();
        let sign = if whole < 0.0 { "-" } else { "" };
        return format!("{sign}{}", grouped(whole.abs() as u64));
    }
    format!("{:.1}", tenths as f64 / 10.0)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, Instant};

    use diag::Snapshot;
    use diag::events::Recorder;

    use super::*;

    fn history() -> History {
        let mut h = History::new(10);
        for n in 1..=2u64 {
            let mut s = Snapshot::default();
            s.text("state", "in use");
            s.with("playback", |s| s.gauge("waiting", 12.34));
            s.with("video", |s| {
                s.counter("frames", n * 1060);
                s.rate("fps", "frames", 1.0);
                s.counter("ticks", n * 500);
                s.ratio("ticks_per_frame", "ticks", "frames", 2.0);
                s.flag("steady", true);
            });
            s.with("extra", |s| s.counter("once", n / 2));
            h.push(Duration::from_secs(n), s);
        }
        h
    }

    #[test]
    fn every_value_is_in_its_group_once() {
        let group = |name: &str, values: &[(&str, &str)], counters: &[[&str; 3]]| Group {
            name: name.into(),
            values: values.iter().map(|&(n, v)| (n.into(), v.into())).collect(),
            counters: counters
                .iter()
                .map(|c| c.map(String::from))
                .map(|[name, total, change]| Counter {
                    name,
                    total,
                    change,
                })
                .collect(),
        };
        let video = [["frames", "2,120", "1,060"], ["ticks", "1,000", "500"]];
        let expected = [
            group("", &[("state", "in use")], &[]),
            group(
                "video",
                &[("steady", "yes"), ("ticks_per_frame", "0.9")],
                &video,
            ),
            group("playback", &[("waiting", "12.3")], &[]),
            group("extra", &[], &[["once", "1", "1"]]),
        ];
        assert_eq!(groups(&history()), expected);
        assert_eq!(groups(&History::new(2)), []);
    }

    #[test]
    fn numbers_are_easy_to_read() {
        let all = [0, 999, 1000, 16_297, 125_313_990].map(grouped);
        assert_eq!(all, ["0", "999", "1,000", "16,297", "125,313,990"]);
        let all = [0.0, 59.91, 59.97, 4.25, 999.96, 1234.5, -3.5, -2.0].map(decimal);
        assert_eq!(
            all,
            ["0", "59.9", "60", "4.3", "1,000", "1,235", "-3.5", "-2"]
        );
        assert_eq!(clock(3_723_045), "62:03.045");
    }

    #[test]
    fn a_report_has_the_values_and_the_events() {
        let recorder = Recorder::new(Instant::now(), tracing::Level::INFO, 0, 5, None);
        let log = recorder.log();
        tracing::subscriber::with_default(
            recorder,
            || tracing::info!(target: "sound", lost = 3, "packets lost"),
        );
        let details = Details::new(Arc::new(Mutex::new(history())), log);
        let directory = std::env::temp_dir().join(format!("benchside-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = details.save_in(&directory).unwrap();
        let report: serde_json::Value =
            serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(report["build"], BUILD);
        let newest = &report["history"]["snapshots"][1][1];
        assert_eq!(newest["values"]["video.frames"], 2120);
        assert_eq!(report["events"][0]["message"], "packets lost");
        assert!(
            details.save_in(&directory).is_err(),
            "there is no directory"
        );
    }

    #[test]
    fn a_report_that_is_saved_again_at_once_gets_a_file_of_its_own() {
        let recorder = Recorder::new(Instant::now(), tracing::Level::INFO, 0, 5, None);
        let details = Details::new(Arc::new(Mutex::new(history())), recorder.log());
        let name = format!("benchside-reports-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir(&directory).unwrap();
        // As a double click does. Three are never in three different seconds.
        let saved = [(); 3].map(|()| details.save_in(&directory).map_err(|e| e.to_string()));
        let files = std::fs::read_dir(&directory).unwrap().count();
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(saved.iter().all(Result::is_ok), "{saved:?}");
        assert_eq!(files, 3);
    }

    #[test]
    fn a_paused_window_keeps_what_it_shows() {
        let recorder = Recorder::new(Instant::now(), tracing::Level::INFO, 0, 5, None);
        let details = Details::new(Arc::new(Mutex::new(history())), recorder.log());
        let shown = details.view();
        details.window().paused = Some(shown.clone());
        *details.history.lock().unwrap() = History::new(2);
        assert_eq!(details.view().groups, shown.groups);
        details.window().paused = None;
        assert_eq!(details.view().groups, []);
    }
}
