//! The bar at the top: the device and one status on the left, the controls on
//! the right.

use std::borrow::Cow;
use std::time::Instant;

use device::PictureSettings;
use device::bars::Bars;
use device::input::{self, CAPS_LOCK, Input, NUM_LOCK, SCROLL_LOCK};
use device::{Live, State, Unit};
use eframe::egui::{
    Align, Align2, Atoms, Button, Color32, Label, Layout, Margin, Popup, PopupCloseBehavior, Pos2,
    Response, RichText, Stroke, Style, TextEdit, TextStyle, Theme, Ui, Vec2, ViewportCommand,
};

use super::controls::{GIVE_BACK, Mode};
use super::kept::{name_of, set_name, typed_name};
use super::shots::News;
use super::symbols::{self, SIZE as ICON, symbol};
use super::theme::{BAR_HEIGHT, BUTTON_HEIGHT, GROUP_GAP, MENU_WIDTH, Palette, checkbox, radio};
use super::typing::{self, STOP};
use super::view::{Ratio, Size};
use super::{App, unit};
use crate::client::keys::Chord;
use crate::files;

/// The one thing that the bar tells besides the device.
#[derive(Debug, PartialEq)]
pub enum Status {
    /// No connection to the keyboard chip, and why.
    NoInput(String),
    /// The target does not see the keyboard.
    Unseen,
    Disconnected,
    Script,
    Locked,
    /// The target sends none.
    NoSignal,
    /// What is left to do after a driver change, or why the last one failed. That
    /// is told as [`Status::Shot`] is.
    Driver(Result<String, String>),
    /// Why nothing is heard.
    NoSound(String),
    /// Relative mode, and the mouse is not the target's.
    Unlocked,
    /// It is on at the target.
    CapsLock,
    /// The mode and the frame rate.
    Stream(String),
    /// What was just asked for, so before all others.
    Shot(News),
    /// Of the text for the target, likewise.
    Text(typing::News),
}

impl Status {
    /// `open`: this window controls the target, not a script. `signal`: the
    /// target sends one. `driver`: what is left to do after a change of it.
    pub fn new(
        input: input::State,
        open: bool,
        mouse: Mode,
        signal: bool,
        driver: Option<String>,
        sound: Option<String>,
        stream: String,
    ) -> Status {
        let [(_, _, caps_lock), ..] = locks(&input);
        match (input, mouse) {
            (input::State::Unavailable(why), _) => Status::NoInput(why),
            (input::State::Ready(info), _) if !info.connected => Status::Unseen,
            (input::State::Disconnected, _) => Status::Disconnected,
            (input::State::Ready(_), _) if !open => Status::Script,
            (_, Mode::Relative { locked: true }) => Status::Locked,
            _ if !signal => Status::NoSignal,
            (_, mouse) => match (driver, sound) {
                (Some(rest), _) => Status::Driver(Ok(rest)),
                (None, Some(why)) => Status::NoSound(why),
                (None, None) if mouse != Mode::Absolute => Status::Unlocked,
                (None, None) if caps_lock => Status::CapsLock,
                (None, None) => Status::Stream(stream),
            },
        }
    }

    /// Nothing that the window sends reaches the target.
    pub fn keeps_input_away(&self) -> bool {
        matches!(
            self,
            Status::NoInput(_) | Status::Unseen | Status::Disconnected | Status::Script
        )
    }

    fn text(&self) -> Cow<'_, str> {
        let text = match self {
            Status::NoInput(_) => "No keyboard and mouse",
            Status::Unseen => "The target does not see the keyboard",
            Status::Disconnected => "Keyboard and mouse are disconnected",
            Status::Script => "A script controls the target",
            Status::Locked => GIVE_BACK.hint,
            Status::Driver(Ok(text) | Err(text)) => text,
            Status::NoSignal => "No signal",
            Status::NoSound(_) => "No sound",
            Status::Unlocked => "Click the picture to move the target's mouse",
            Status::CapsLock => "Caps Lock is on",
            Status::Stream(text) => text,
            Status::Shot(News::Copied) => "Picture copied",
            Status::Shot(News::Saved(_)) => "Picture saved",
            Status::Shot(News::NotCopied(_)) => "The picture was not copied",
            Status::Shot(News::NotSaved(_)) => "The picture was not saved",
            Status::Text(typing::News::Typing { typed, total }) => {
                return format!("Typing, {typed} of {total}").into();
            }
            Status::Text(typing::News::Typed) => "Text typed",
            Status::Text(typing::News::Stopped { typed, total }) => {
                return format!("Stopped after {typed} of {total} characters").into();
            }
            Status::Text(typing::News::Failed(_)) => "The text was not typed to its end",
        };
        text.into()
    }

    fn detail(&self) -> &str {
        match self {
            Status::NoInput(why)
            | Status::NoSound(why)
            | Status::Text(typing::News::Failed(why))
            | Status::Shot(News::NotCopied(why) | News::NotSaved(why)) => why,
            Status::Shot(News::Saved(file)) => file.to_str().unwrap_or_default(),
            Status::NoSignal => "The target's HDMI cable is not connected, or it is asleep or off.",
            Status::Unseen => "Its USB cable is not connected, or the target is off or asleep.",
            _ => "",
        }
    }

    fn is_problem(&self) -> bool {
        matches!(
            self,
            Status::NoInput(_)
                | Status::Unseen
                | Status::NoSignal
                | Status::NoSound(_)
                | Status::Driver(Err(_))
                | Status::Text(typing::News::Failed(_))
                | Status::Shot(News::NotCopied(_) | News::NotSaved(_))
        )
    }

    /// The button that ends it, with its tooltip.
    fn way_out(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Status::Disconnected => Some(("Connect", "Use the keyboard and mouse again")),
            Status::Script => Some(("Take over", "Turn the input of this window on again")),
            Status::Text(typing::News::Typing { .. }) => Some(("Stop", STOP)),
            Status::Shot(News::Saved(_)) => Some(("Show", "Show the file in its folder")),
            _ => None,
        }
    }
}

/// A control with its name, if there is room for `names`. `opens` is the icon of
/// what it opens.
fn tool(icon: RichText, name: &'static str, names: bool, opens: Option<&str>) -> Button<'static> {
    let mut content = Atoms::new(icon);
    if names {
        content.push_right(name);
    }
    if let Some(opens) = opens {
        content.push_right(symbol(opens).size(OPENS));
    }
    Button::new(content)
        .gap(GAP)
        .frame_when_inactive(false)
        .min_size(Vec2::splat(BUTTON_HEIGHT))
}

/// The tooltip of a tool that shows no name.
fn named(response: Response, name: &str, names: bool) -> Response {
    match names {
        true => response,
        false => response.on_hover_text(name),
    }
}

fn menu(
    ui: &mut Ui,
    icon: RichText,
    name: &'static str,
    names: bool,
    content: impl FnOnce(&mut Ui),
) {
    let button = tool(icon, name, names, Some(symbols::OPENS_MENU));
    named(drop_down(ui, button, content), name, names);
}

/// At the upper right of the icon of a tool: not as at the first start.
fn mark_changed(ui: &Ui, tool: &Response) {
    let icon = tool.rect.left() + ui.spacing().button_padding.x + ICON;
    let at = Pos2::new(icon, tool.rect.center().y - ICON / 2.0 + 1.0);
    let p = Palette::of(ui);
    ui.painter().circle_filled(at, 3.5, p.text);
}

fn size_icon(size: Size) -> &'static str {
    match size {
        Size::Fit => symbols::VIEW,
        Size::Fill => symbols::FILL,
        Size::Half => symbols::HALF,
        Size::Same => symbols::SAME,
        Size::Double => symbols::DOUBLE,
    }
}

/// `reached`: the target sees the mouse.
fn mouse_icon(mode: Mode, reached: bool) -> &'static str {
    match mode {
        _ if !reached => symbols::MOUSE_OFF,
        Mode::Absolute => symbols::MOUSE,
        Mode::Relative { locked: false } => symbols::STEPS,
        Mode::Relative { locked: true } => symbols::LOCKED,
    }
}

/// `heard`: how loud, unless it is off or cannot be played.
fn sound_icon(heard: Option<f32>) -> &'static str {
    match heard {
        Some(volume) if volume > 0.5 => symbols::SOUND,
        Some(volume) if volume > 0.0 => symbols::SOUND_LOW,
        _ => symbols::SOUND_OFF,
    }
}

fn drop_down(ui: &mut Ui, button: Button, content: impl FnOnce(&mut Ui)) -> Response {
    // The one that `Popup::menu` gives to the menu of this button.
    let menu = ui.next_auto_id().with("popup");
    let open = Popup::is_id_open(ui.ctx(), menu);
    let button = ui.add(button.selected(open).frame_when_inactive(open));
    Popup::menu(&button)
        .gap((BAR_HEIGHT - BUTTON_HEIGHT) / 2.0 + GAP)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .style(|style: &mut Style| style.spacing.item_spacing.y = GAP)
        .show(|ui| {
            ui.set_width(MENU_WIDTH);
            content(ui);
        });
    button
}

/// Names the group of controls below it.
pub fn caption(ui: &mut Ui, text: &str) {
    let muted = Palette::of(ui).muted;
    ui.label(RichText::new(text).small().color(muted));
}

/// As wide as the menu.
pub fn menu_button(ui: &mut Ui, label: &str) -> Response {
    let button = Button::new(label).truncate();
    ui.add(button.min_size(Vec2::new(MENU_WIDTH, BUTTON_HEIGHT)))
}

/// One of `count` that share the width of the menu, [`GAP`] apart.
fn shared_button(label: &str, count: usize) -> Button<'_> {
    let gaps = GAP * (count - 1) as f32;
    let width = (MENU_WIDTH - gaps) / count as f32;
    Button::new(label).min_size(Vec2::new(width, BUTTON_HEIGHT))
}

/// Those that the system of this computer may keep for itself, with their
/// tooltips.
const COMBINATIONS: [[(&str, &str); 2]; 4] = [
    [("Ctrl+Alt+Del", ""), ("Ctrl+Shift+Esc", "")],
    [("Alt+Tab", "Option+Tab on a Mac"), ("Alt+F4", "")],
    [("Win", "Cmd on a Mac"), ("Win+Tab", "Cmd+Tab on a Mac")],
    [
        ("Win+Space", "Cmd+Space on a Mac"),
        ("Win+L", "Cmd+L on a Mac"),
    ],
];

/// The lock keys: their names, usages and whether they are on at the target.
fn locks(state: &input::State) -> [(&'static str, u8, bool); 3] {
    let info = match state {
        // Of a target that does not see the keyboard the chip has only old values.
        input::State::Ready(info) if info.connected => Some(info),
        _ => None,
    };
    [
        ("Caps", CAPS_LOCK, info.is_some_and(|i| i.caps_lock)),
        ("Num", NUM_LOCK, info.is_some_and(|i| i.num_lock)),
        ("Scroll", SCROLL_LOCK, info.is_some_and(|i| i.scroll_lock)),
    ]
}

const TOOLS: [&str; 4] = ["Send", "Mouse", "Sound", "View"];
/// Of a device, in characters, so that the status has room beside it.
const NAME_LENGTH: usize = 32;
/// Between the tools, and between an icon and its name.
const GAP: f32 = 4.0;
/// The size of the icon that says what a tool opens.
const OPENS: f32 = 12.0;

/// The line between two groups of tools.
fn divide(ui: &mut Ui) {
    // The spacing of the tools is on both sides of it.
    let size = Vec2::new(GROUP_GAP - 2.0 * GAP, ICON);
    let (_, at) = ui.allocate_space(size);
    let line = Stroke::new(1.0, Palette::of(ui).divider);
    ui.painter().vline(at.center().x, at.y_range(), line);
}

fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = TextStyle::Body.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
    text.size().x
}

/// With the button that ends it.
fn status_width(ui: &Ui, status: &Status) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    let way_out = status.way_out();
    text_width(ui, &status.text()) + way_out.map_or(0.0, |(b, _)| gap + button_width(ui, b))
}

/// The most that the name of the device takes of `all` the room beside the tools,
/// so that a `status` this wide is still seen.
fn name_room(all: f32, status: f32) -> f32 {
    (all - status).max(all / 2.0).max(0.0)
}

pub fn button_width(ui: &Ui, label: &str) -> f32 {
    text_width(ui, label) + 2.0 * ui.spacing().button_padding.x
}

impl App {
    /// `status`: of the stream, if there is one.
    pub(super) fn bar(&mut self, ui: &mut Ui, state: &State, live: Option<(&Live, &Status)>) {
        let p = Palette::of(ui);
        let now = Instant::now();
        let text = self.typing.news(now).map(Status::Text);
        let shot = self.shots.news(now).map(Status::Shot);
        #[cfg(windows)]
        let driver = live.and_then(|(l, _)| {
            let attached = self.device.attached();
            self.setup.news(&l.unit, &attached, now)
        });
        #[cfg(not(windows))]
        let driver = None;
        let driver = driver.map(|why| Status::Driver(Err(why)));
        let asked = match text {
            // It has the button that stops it.
            Some(Status::Text(typing::News::Typing { .. })) => text,
            _ => shot.or(text).or(driver),
        };
        let live = live.map(|(l, status)| (l, asked.as_ref().unwrap_or(status)));
        let serial = serial(state);
        let given = serial.and_then(|s| name_of(&self.settings, s));
        let colour = serial.map_or(p.muted, |_| p.text);
        let device = given.as_deref().or(serial).unwrap_or("No device");
        let names = live.is_some_and(|(_, status)| {
            let padding = 2.0 * ui.spacing().button_padding.x;
            let left = [text_width(ui, device), status_width(ui, status)];
            let tools = TOOLS.map(|t| ICON + GAP + text_width(ui, t) + GAP + OPENS + padding + GAP);
            let icons = 5.0 * (ICON + padding + GAP) + 2.0 * GROUP_GAP;
            let between = 2.0 * ui.spacing().item_spacing.x;
            left.iter().chain(&tools).sum::<f32>() + between + icons <= ui.available_width()
        });
        ui.horizontal_centered(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    self.window_tools(ui, state, live.map(|(l, _)| l));
                    if let Some((l, _)) = live {
                        divide(ui);
                        self.target_tools(ui, l, names);
                    }
                });
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let status = live.map_or(0.0, |(_, s)| status_width(ui, s) + gap);
                    let name = name_room(ui.available_width(), status);
                    let label = Label::new(RichText::new(device).color(colour)).truncate();
                    let label = ui.scope(|ui| {
                        ui.set_max_width(name);
                        ui.add(label)
                    });
                    if let (Some(_), Some(serial)) = (&given, serial) {
                        label.inner.on_hover_text(serial);
                    }
                    if let Some((l, status)) = live {
                        self.show_status(ui, status, &l.input);
                    }
                });
            });
        });
    }

    pub(super) fn status(&self, live: &Live) -> Status {
        let fps = self.diagnostics.fps();
        let fps = fps.map_or("-".into(), |f| format!("{f:.0}"));
        #[cfg(windows)]
        let driver = self.setup.rest(&live.unit, &self.device.attached());
        #[cfg(not(windows))]
        let driver = None;
        Status::new(
            live.input.state(),
            self.gate.is_open(),
            self.controls.mode(),
            !live.lacks_signal(),
            driver,
            self.speaker.problem(&live.sound),
            format!("{}x{}, {fps} fps", live.mode.width, live.mode.height),
        )
    }

    fn show_status(&self, ui: &mut Ui, status: &Status, input: &Input) {
        let p = Palette::of(ui);
        let way_out = status.way_out();
        let colour = match status.is_problem() {
            true => p.error,
            false => p.muted,
        };
        let text = Label::new(RichText::new(status.text()).color(colour)).truncate();
        let button = way_out.map_or(0.0, |(b, _)| button_width(ui, b));
        let text = ui.scope(|ui| {
            // Or a long text would leave no room for the button.
            let room = ui.available_width() - button - ui.spacing().item_spacing.x;
            ui.set_max_width(room.max(0.0));
            ui.add(text)
        });
        let text = text.inner;
        if !status.detail().is_empty() {
            text.on_hover_text(status.detail());
        }
        let Some((label, detail)) = way_out else {
            return;
        };
        if ui.button(label).on_hover_text(detail).clicked() {
            match status {
                Status::Script => self.gate.open(),
                Status::Text(_) => self.typing.stop(),
                Status::Shot(News::Saved(file)) => {
                    let file = file.clone();
                    // It can take seconds to start.
                    std::thread::spawn(move || {
                        if let Err(error) = files::show(&file) {
                            tracing::warn!(target: "app", %error, "cannot show the file");
                        }
                    });
                }
                _ => drop(input.connect()),
            }
        }
    }

    /// From right to left.
    fn window_tools(&mut self, ui: &mut Ui, state: &State, live: Option<&Live>) {
        let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let (code, name) = match fullscreen {
            true => (symbols::EXIT_FULLSCREEN, "Exit fullscreen"),
            false => (
                symbols::FULLSCREEN,
                "Fullscreen. To get this bar back, rest the pointer at the top edge",
            ),
        };
        let about = "Picture settings and diagnostics";
        let side = tool(symbol(symbols::PANEL), about, false, None)
            .selected(self.panel)
            .frame_when_inactive(self.panel);
        let side = ui.add(side);
        if live.is_some_and(|l| l.adjustable)
            && self.device.picture_settings() != PictureSettings::UNCHANGED
        {
            mark_changed(ui, &side);
        }
        if named(side, about, false).clicked() {
            self.panel = !self.panel;
        }
        let more = tool(symbol(symbols::MORE), "More", false, None);
        let more = drop_down(ui, more, |ui| {
            let mut dark = ui.visuals().dark_mode;
            if checkbox(ui, &mut dark, "Dark colours").changed() {
                ui.ctx().set_theme(match dark {
                    true => Theme::Dark,
                    false => Theme::Light,
                });
            }
            if let Some(serial) = live.and_then(|l| l.unit.serial.as_ref()) {
                ui.separator();
                caption(ui, "Name of this device");
                let mut name = typed_name(&self.settings, serial);
                let field = TextEdit::singleline(&mut name)
                    .hint_text(serial)
                    .char_limit(NAME_LENGTH)
                    .margin(Margin::symmetric(8, 4))
                    .align(Align2::LEFT_CENTER)
                    .desired_width(MENU_WIDTH);
                if ui.add(field).changed() {
                    set_name(&self.settings, serial, name);
                }
            }
            let others = others(self.device.attached(), state);
            if !others.is_empty() {
                ui.separator();
                caption(ui, "Use another device");
                for other in others {
                    if menu_button(ui, &super::name(&other, &self.settings)).clicked() {
                        self.device.choose(other);
                        ui.close();
                    }
                }
            }
            #[cfg(windows)]
            // Setting it up again can help one that cannot be opened.
            if matches!(state, State::Live(_) | State::Failed { unit: Some(_), .. }) {
                ui.separator();
                self.setup.tools(ui, &self.device);
            }
            ui.separator();
            if menu_button(ui, "About Benchside").clicked() {
                self.about.open(ui.ctx());
                ui.close();
            }
        });
        if named(more, "More", false).clicked() {
            self.device.look_around();
        }
        if named(ui.add(tool(symbol(code), name, false, None)), name, false).clicked() {
            ui.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
        }
        if let Some(live) = live {
            divide(ui);
            let name = "Save the picture";
            let save = ui.add(tool(symbol(symbols::SAVE), name, false, None));
            if named(save, name, false).clicked() {
                let serial = live.unit.serial.as_deref();
                self.shots
                    .save(live.picture.clone(), self.area(live), serial);
            }
            let name = "Copy the picture";
            let copy = ui.add(tool(symbol(symbols::COPY), name, false, None));
            if named(copy, name, false).clicked() {
                self.shots.copy(live.picture.clone(), self.area(live));
            }
        }
    }

    /// From right to left.
    fn target_tools(&mut self, ui: &mut Ui, live: &Live, names: bool) {
        let [send, mouse, sound, view] = TOOLS;
        menu(ui, symbol(size_icon(self.size)), view, names, |ui| {
            caption(ui, "Size");
            let by_window = [
                (
                    Size::Fit,
                    "Fit",
                    "All of the picture, as large as the window allows",
                ),
                (
                    Size::Fill,
                    "Fill",
                    "Nothing of the window is left. What does not fit follows the pointer",
                ),
            ];
            let by_pixels = [
                (Size::Half, "0.5x", "Half as many pixels as the target has"),
                (
                    Size::Same,
                    "1x",
                    "One pixel of this screen per pixel of the target",
                ),
                (
                    Size::Double,
                    "2x",
                    "Two by two pixels per pixel of the target",
                ),
            ];
            for sizes in [&by_window[..], &by_pixels] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for &(size, name, about) in sizes {
                        let button = shared_button(name, sizes.len()).selected(self.size == size);
                        if ui.add(button).on_hover_text(about).clicked() {
                            self.size = size;
                        }
                    }
                });
            }
            ui.add_space(GAP);
            caption(ui, "Ratio");
            let target = radio(ui, &mut self.ratio, Ratio::Target, "As on the target")
                .on_hover_text(
                    "The device stretches what it captures, this undoes it. \
                 Choose it again after the target changed its resolution",
                );
            if target.clicked() {
                self.device.look_at_source();
            }
            radio(ui, &mut self.ratio, Ratio::Captured, "As captured")
                .on_hover_text("As the device delivers it");
            ui.separator();
            let bars = matches!(live.picture.bars(), Bars::Picture(_));
            ui.add_enabled_ui(bars, |ui| {
                checkbox(ui, &mut self.crop_bars, "Leave out black bars")
                    .on_hover_text("Those that the target adds at the edges")
                    .on_disabled_hover_text("The picture has none");
            });
            ui.separator();
            let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ui.add_enabled_ui(!fullscreen, |ui| {
                if menu_button(ui, "Fit the window to the picture").clicked() {
                    self.snug = true;
                }
                let about = "A handle at the top of the picture brings it back";
                let hide = checkbox(ui, &mut self.hide_bar, "Hide this bar");
                if hide.on_hover_text(about).changed() {
                    ui.close();
                }
            });
        });
        let silent = self.speaker.problem(&live.sound).is_some();
        let heard = self.speaker.volume().filter(|_| !silent);
        let mut icon = symbol(sound_icon(heard));
        if silent {
            icon = icon.color(Palette::of(ui).error);
        }
        menu(ui, icon, sound, names, |ui| self.speaker.tools(ui));
        let reached = live.input.state().reaches_target();
        let mode = self.controls.mode();
        let icon = symbol(mouse_icon(mode, reached));
        ui.add_enabled_ui(reached, |ui| {
            menu(ui, icon, mouse, names, |ui| {
                let before = self.controls.mode() != Mode::Absolute;
                let mut relative = before;
                radio(ui, &mut relative, false, "Follow the pointer");
                radio(ui, &mut relative, true, "Move by steps")
                    .on_hover_text("For a target that ignores places");
                if relative != before {
                    self.controls.set_relative(ui.ctx(), relative);
                    ui.close();
                }
            });
        });
        let icon = symbol(match reached {
            true => symbols::KEYBOARD,
            false => symbols::KEYBOARD_OFF,
        });
        ui.add_enabled_ui(reached && self.gate.is_open(), |ui| {
            menu(ui, icon, send, names, |ui| {
                for row in COMBINATIONS {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for (keys, about) in row {
                            let mut key = ui.add(shared_button(keys, row.len()));
                            if !about.is_empty() {
                                key = key.on_hover_text(about);
                            }
                            if key.clicked() {
                                let Chord(usages) = keys.parse().expect("a test reads them");
                                self.gate.send(&live.input, input::chord(&usages));
                                ui.close();
                            }
                        }
                    });
                }
                ui.add_space(GAP);
                caption(ui, "Lock keys, as they are on the target");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    let locks = locks(&live.input.state());
                    for (name, usage, on) in locks {
                        let button = shared_button(name, locks.len()).selected(on);
                        if ui.add(button).clicked() {
                            self.gate.send(&live.input, input::chord(&[usage]));
                        }
                    }
                });
                ui.separator();
                self.typing.show(ui, &self.gate, &live.input);
            });
        });
    }
}

/// The `attached` ones that the window is not for, unless it asks for one anyway.
fn others(attached: Vec<Unit>, state: &State) -> Vec<Unit> {
    if let State::Choose(_) = state {
        return Vec::new();
    }
    let used = unit(state);
    attached.into_iter().filter(|u| Some(u) != used).collect()
}

/// Of the device that `state` is about.
fn serial(state: &State) -> Option<&str> {
    let unit = match state {
        State::Opening(u) | State::NotSetUp(u) | State::Lent(u) => u,
        State::Live(l) => &l.unit,
        State::Failed { unit, .. } => unit.as_ref()?,
        State::Waiting(_) | State::Choose(_) => return None,
    };
    Some(unit.serial.as_deref().unwrap_or("NanoKVM-USB"))
}

#[cfg(test)]
mod tests {
    use super::super::{fonts, theme};
    use super::*;
    use device::Wanted;
    use device::input::Info;
    use eframe::egui::{Context, Event, PointerButton, RawInput, Rect, Shape};

    const ABSOLUTE: Mode = Mode::Absolute;
    const LOCKED: Mode = Mode::Relative { locked: true };
    const UNLOCKED: Mode = Mode::Relative { locked: false };

    fn ready(connected: bool) -> input::State {
        input::State::Ready(info(connected, false))
    }

    fn info(connected: bool, caps_lock: bool) -> Info {
        Info {
            version: 0x38,
            connected,
            num_lock: false,
            caps_lock,
            scroll_lock: false,
        }
    }

    /// Without a signal and sound, and with a driver change that needs a restart.
    fn troubled(input: input::State, open: bool, mouse: Mode) -> Status {
        Status::new(
            input,
            open,
            mouse,
            false,
            Some("Restart".into()),
            Some("muted".into()),
            "60".into(),
        )
    }

    #[test]
    fn a_tool_is_marked_while_its_menu_is_open() {
        let ctx = Context::default();
        ctx.set_fonts(fonts::definitions());
        theme::apply(&ctx);
        // Whether something was drawn in the colour of what is open.
        let frame = |event: Event| {
            let mut selected = Color32::PLACEHOLDER;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                events: vec![event],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                selected = Palette::of(ui).selected;
                let more = tool(symbol(symbols::MORE), "More", false, None);
                drop_down(ui, more, |_| {});
            });
            output.textures_delta.clear();
            output.shapes.iter().any(|s| match &s.shape {
                Shape::Rect(r) => r.fill == selected,
                _ => false,
            })
        };
        let click = |x, y| {
            let pos = Pos2::new(x, y);
            frame(Event::PointerMoved(pos));
            for pressed in [true, false] {
                frame(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
        };
        let away = || Event::PointerMoved(Pos2::new(390.0, 290.0));
        assert!(!frame(away()));
        click(14.0, 14.0);
        assert!(frame(away()));
        click(390.0, 290.0);
        frame(away());
        assert!(!frame(away()), "closed again");
    }

    #[test]
    fn what_keeps_input_from_the_target_comes_first() {
        let dead = input::State::Unavailable("no port".into());
        assert_eq!(
            troubled(dead, false, LOCKED),
            Status::NoInput("no port".into())
        );
        assert_eq!(troubled(ready(false), false, LOCKED), Status::Unseen);
        let off = input::State::Disconnected;
        assert_eq!(troubled(off, false, LOCKED), Status::Disconnected);
        assert_eq!(troubled(ready(true), false, LOCKED), Status::Script);
        assert_eq!(troubled(ready(true), true, LOCKED), Status::Locked);
        assert_eq!(troubled(ready(true), true, ABSOLUTE), Status::NoSignal);
    }

    #[test]
    fn then_other_problems_then_hints_then_the_stream() {
        let status = |mouse, driver: Option<&str>, sound: Option<&str>| {
            let [driver, sound] = [driver, sound].map(|s| s.map(String::from));
            Status::new(ready(true), true, mouse, true, driver, sound, "60".into())
        };
        assert_eq!(
            status(UNLOCKED, Some("Restart"), Some("muted")),
            Status::Driver(Ok("Restart".into()))
        );
        assert_eq!(
            status(UNLOCKED, None, Some("muted")),
            Status::NoSound("muted".into())
        );
        assert_eq!(status(UNLOCKED, None, None), Status::Unlocked);
        assert_eq!(status(ABSOLUTE, None, None), Status::Stream("60".into()));
    }

    #[test]
    fn caps_lock_is_told_unless_there_is_more_to_tell() {
        let status = |connected, mouse, sound: Option<&str>| {
            let input = input::State::Ready(info(connected, true));
            let sound = sound.map(String::from);
            Status::new(input, true, mouse, true, None, sound, "60".into())
        };
        assert_eq!(status(true, ABSOLUTE, None), Status::CapsLock);
        assert_eq!(status(true, UNLOCKED, None), Status::Unlocked);
        assert_eq!(
            status(true, ABSOLUTE, Some("muted")),
            Status::NoSound("muted".into())
        );
        assert_eq!(status(false, ABSOLUTE, None), Status::Unseen);
    }

    #[test]
    fn the_lock_keys_are_shown_as_the_target_has_them() {
        let on = |state| locks(&state).map(|(_, _, on)| on);
        assert_eq!(on(ready(true)), [false, false, false]);
        let caps = input::State::Ready(info(true, true));
        assert_eq!(on(caps), [true, false, false]);
        let unseen = input::State::Ready(info(false, true));
        assert_eq!(on(unseen), [false; 3], "what the chip says is old");
        assert_eq!(on(input::State::Disconnected), [false; 3]);
    }

    #[test]
    fn the_menu_offers_the_devices_that_the_window_is_not_for() {
        let [a, b] = [1, 2].map(|port| Unit {
            serial: None,
            location: device::Location {
                bus: "01".into(),
                ports: vec![port],
            },
        });
        let both = || vec![a.clone(), b.clone()];
        let only_b = std::slice::from_ref(&b);
        assert_eq!(others(both(), &State::Opening(a.clone())), only_b);
        let unplugged = State::Waiting(Wanted::Unit(a.clone()));
        assert_eq!(others(vec![b.clone()], &unplugged), only_b);
        assert_eq!(others(vec![a.clone()], &State::Lent(a.clone())), []);
        assert_eq!(
            others(both(), &State::Choose(both())),
            [],
            "asked for anyway"
        );
    }

    #[test]
    fn every_combination_has_its_keys() {
        for (keys, _) in COMBINATIONS.into_iter().flatten() {
            let Chord(usages) = keys.parse().unwrap();
            assert_eq!(usages.len(), keys.split('+').count(), "{keys}");
        }
    }

    #[test]
    fn a_long_name_leaves_room_for_the_status() {
        assert_eq!(name_room(300.0, 100.0), 200.0);
        assert_eq!(name_room(300.0, 0.0), 300.0);
        assert_eq!(name_room(300.0, 250.0), 150.0, "half for each");
        assert_eq!(name_room(-20.0, 100.0), 0.0, "a window that is too narrow");
    }

    #[test]
    fn only_a_target_that_sees_the_keyboard_is_reached() {
        assert!(ready(true).reaches_target());
        assert!(!ready(false).reaches_target());
        assert!(!input::State::Disconnected.reaches_target());
    }

    #[test]
    fn the_icon_of_the_mouse_says_how_it_moves_if_it_does() {
        let icons = [ABSOLUTE, UNLOCKED, LOCKED].map(|m| mouse_icon(m, true));
        assert_eq!(icons, [symbols::MOUSE, symbols::STEPS, symbols::LOCKED]);
        for mode in [ABSOLUTE, UNLOCKED, LOCKED] {
            assert_eq!(mouse_icon(mode, false), symbols::MOUSE_OFF);
        }
    }

    #[test]
    fn the_icon_of_the_sound_says_how_loud_it_is() {
        let icons = [Some(1.0), Some(0.51), Some(0.5), Some(0.0), None].map(sound_icon);
        let [loud, low, off] = [symbols::SOUND, symbols::SOUND_LOW, symbols::SOUND_OFF];
        assert_eq!(icons, [loud, loud, low, off, off]);
    }
}
