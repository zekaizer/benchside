//! The window: a bar, and under it the target's picture or what keeps it from
//! being shown. `docs/design.md` says how it is laid out.

mod about;
mod bar;
mod controls;
mod details;
mod diagnostics;
mod dot;
mod fonts;
mod gpu;
mod grip;
mod holder;
mod icon;
mod kept;
mod keys;
mod lost;
mod picture;
mod place;
mod reveal;
#[cfg(windows)]
mod setup;
mod shots;
mod speaker;
mod symbols;
#[cfg(windows)]
mod taskbar;
mod theme;
mod typing;
mod video;
mod view;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use device::bars::Area;
use device::{Device, Handle, Live, NOT_ADJUSTABLE, Notify, State, Unit, Wanted};
use diag::events::{Log, Sink};
use diag::{Sample, Snapshot};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, Frame, Id, LayerId, Margin, Order, Popup, Pos2,
    Rect, RichText, ScrollArea, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2, ViewportId,
};
use eframe::egui_wgpu::RenderState;
use ipc::local::Server;

use about::About;
use bar::Status;
use controls::{Controls, GIVE_BACK};
use diagnostics::Diagnostics;
use dot::Dot;
use grip::Grip;
use holder::Holder;
use kept::{Placing, Taste};
use reveal::{Brief, Pointer, Reveal, Trail};
use shots::Shots;
use speaker::Speaker;
use theme::{BAR_HEIGHT, BUTTON_HEIGHT, PANEL_WIDTH, Palette};
use typing::Typing;
use view::{Placed, Ratio, Size};

#[cfg(windows)]
use crate::console::on_stop;
use crate::files;
use crate::gate::Gate;
use crate::owner::Owner;
#[cfg(unix)]
use crate::process::on_stop;
use crate::settings::{Keeper, Scope, Settings};
use crate::values::Values;

const NAME: &str = "Benchside";

/// Open the window and stay until it is closed.
pub fn run(wanted: Wanted, events: Log, sink: Sink) -> eframe::Result {
    let keeper = Keeper::open();
    let spot = keeper.settings().get::<Placing>(Scope::App).window;
    let (width, height) = spot.size;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(NAME)
            .with_icon(icon::window())
            .with_inner_size([f32::from(width), f32::from(height)])
            .with_min_inner_size(MIN_SIZE),
        // Ctrl+C and the like have to reach the target as keys.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "benchside",
        options,
        Box::new(move |cc| {
            place::settle(cc, &spot);
            // Or in fullscreen the menu bar of the system would come over the bar.
            #[cfg(target_os = "macos")]
            if let Some(window) = cc.winit_window() {
                use winit::platform::macos::WindowExtMacOS;
                window.set_borderless_game(true);
            }
            let maximized = egui::ViewportCommand::Maximized(true);
            if spot.maximized {
                cc.egui_ctx.send_viewport_cmd(maximized);
            }
            Ok(Box::new(App::new(cc, keeper, wanted, events, sink)))
        }),
    )
}

/// Closed before the process ends: takes no more requests, then lets go of
/// every key, gives the device back to the OS and writes the last settings and
/// events.
struct Session {
    /// For the requests of scripts.
    _server: Option<Server>,
    _device: Device,
    _keeper: Keeper,
    _sink: Sink,
}

struct App {
    session: Arc<Mutex<Option<Session>>>,
    device: Handle,
    gate: Gate,
    /// Asks for one repaint, from any thread.
    repaint: Notify,
    settings: Settings,
    /// The device that the look of the window is kept for.
    look_of: Option<Unit>,
    /// The stream that the GPU side was set up for.
    shown: Option<u64>,
    values: Arc<Values>,
    diagnostics: Diagnostics,
    size: Size,
    ratio: Ratio,
    /// The window is to lose what is beside the picture.
    snug: bool,
    crop_bars: bool,
    /// Whether the panel is open.
    panel: bool,
    /// That the panel has or had open.
    tab: Tab,
    /// In the window. In fullscreen the bar always is.
    hide_bar: bool,
    reveal: Reveal,
    trail: Trail,
    /// How to get the bar back in fullscreen.
    hint: Brief,
    /// How to get the mouse back.
    locked: Brief,
    /// That nothing reaches the target.
    trouble: Brief,
    grip: Grip,
    /// That the window has.
    title: String,
    holder: Holder,
    controls: Controls,
    dot: Dot,
    shots: Shots,
    typing: Typing,
    about: About,
    speaker: Speaker,
    painted: Arc<video::Painted>,
    #[cfg(windows)]
    setup: setup::Setup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Picture,
    Diagnostics,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        keeper: Keeper,
        wanted: Wanted,
        events: Log,
        sink: Sink,
    ) -> App {
        cc.egui_ctx.set_fonts(fonts::definitions());
        theme::apply(&cc.egui_ctx);
        controls::disable_shortcuts(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let repaint = repaints(ctx);
        let settings = keeper.settings();
        let taste: Taste = settings.get(Scope::App);
        if taste.dark {
            cc.egui_ctx.set_theme(Theme::Dark);
        }
        let device = Device::start(wanted, settings.clone(), repaint.clone());
        let handle = device.handle();
        let gate = Gate::new(repaint.clone());
        let speaker = Speaker::new(taste.volume.part(), repaint.clone());
        let painted = Arc::new(video::Painted::default());
        let values = Arc::new(Values::new(
            handle.clone(),
            Some(gate.clone()),
            vec![Box::new(speaker.playing()), Box::new(painted.clone())],
        ));
        let owner = Owner::new(handle.clone(), Some(gate.clone()), values.clone());
        let server = Server::start(Arc::new(owner))
            .inspect_err(|e| tracing::warn!(target: "app", error = %e, "no requests from scripts"));
        let session = Arc::new(Mutex::new(Some(Session {
            _server: server.ok(),
            _device: device,
            _keeper: keeper,
            _sink: sink,
        })));
        let gpu = cc.wgpu_render_state.as_ref().expect("eframe runs on wgpu");
        lost::watch(&gpu.device, Instant::now(), session.clone());
        let closed = session.clone();
        // Not through the window: a hidden one may not react.
        let handled = on_stop(move || {
            drop(closed.lock().unwrap().take());
            std::process::exit(0);
        });
        if let Err(e) = handled {
            tracing::warn!(target: "app", error = %e, "cannot handle signals");
        }
        let typing = Typing::new(repaint.clone());
        App {
            session,
            device: handle,
            title: NAME.into(),
            holder: Holder::new(repaint.clone()),
            controls: Controls::new(gate.clone()),
            dot: Dot::default(),
            shots: Shots::new(files::pictures().map(|p| p.join(NAME)), repaint.clone()),
            gate,
            speaker,
            painted,
            repaint,
            settings,
            look_of: None,
            shown: None,
            values,
            diagnostics: Diagnostics::new(events),
            size: Size::default(),
            ratio: Ratio::default(),
            snug: false,
            crop_bars: true,
            panel: false,
            tab: Tab::Picture,
            hide_bar: false,
            reveal: Reveal::default(),
            trail: Trail::default(),
            hint: Brief::default(),
            locked: Brief::default(),
            trouble: Brief::default(),
            grip: Grip::at(0.5),
            typing,
            about: About::default(),
            #[cfg(windows)]
            setup: setup::Setup::default(),
        }
    }

    /// Point the GPU side at the running stream, if it is another one.
    fn follow(&mut self, live: Option<&Live>, gpu: &RenderState) {
        let generation = live.map(|l| l.generation);
        if generation == self.shown {
            return;
        }
        self.shown = generation;
        match live {
            Some(l) => video::attach(
                gpu,
                l.picture.clone(),
                self.painted.clone(),
                self.repaint.clone(),
            ),
            None => video::detach(gpu),
        }
    }

    /// Where the bar is over the picture. In the window the pointer does not stop
    /// at the top edge, so there a handle brings the bar.
    /// `held`: it is, whatever the pointer does.
    fn bar_is_wanted(&mut self, ui: &Ui, status: &Status, fullscreen: bool, held: bool) -> bool {
        let top = ui.max_rect().top();
        let (at, down) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.any_down()));
        let above = self.trail.left_at_top(at, ui.max_rect())
            && cfg!(target_os = "macos")
            && ui.input(|i| i.focused);
        let pointer = match at {
            // Where a locked pointer is says nothing.
            _ if *status == Status::Locked => Pointer::Elsewhere,
            None if fullscreen && above && !down => Pointer::AtEdge,
            Some(at) if fullscreen && at.y <= top + 1.0 && !down => Pointer::AtEdge,
            Some(at) if at.y <= top + BAR_HEIGHT => Pointer::OverBar,
            _ => Pointer::Elsewhere,
        };
        if pointer == Pointer::AtEdge {
            ui.ctx().request_repaint_after(reveal::REST);
        }
        let held = held || Popup::is_any_open(ui.ctx());
        let wanted = self.reveal.update(pointer, held, Instant::now());
        if !wanted && !fullscreen && *status != Status::Locked {
            let mut room = ui.max_rect();
            if self.panel {
                room.max.x -= PANEL_WIDTH;
            }
            if self.grip.show(ui.ctx(), room) {
                self.reveal.open();
                ui.ctx().request_repaint();
            }
        }
        wanted
    }

    /// What is shown of every frame.
    fn area(&self, live: &Live) -> Area {
        match self.crop_bars {
            true => live.picture.area(),
            false => live.picture.whole(),
        }
    }

    fn picture(&mut self, ui: &mut Ui, live: &Live, fullscreen: bool) {
        let area = self.area(live);
        let frame = live.picture.whole();
        let captured = Vec2::new(frame.width as f32, frame.height as f32);
        let source = live.source;
        let source = source.map(|s| Vec2::new(s.width as f32, s.height as f32));
        let pixels = view::proportions(area, captured, source, self.ratio);
        let room = ui.available_rect_before_wrap();
        let inside = inside(room, fullscreen, self.panel);
        let placed = Placed::new(inside, pixels, self.size, ui.pixels_per_point());
        if std::mem::take(&mut self.snug) {
            fit_window(ui, room, &placed);
        }
        let whole = Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.0));
        let picture = view::part(whole, area, live.picture.area());
        self.controls.attach(placed, picture, &live.input);
        let focus = self.controls.focus();
        let shown = placed.shown(focus);
        let visible = view::visible(area, placed.rect(focus), shown);
        video::paint(ui.painter(), shown, area, visible, placed.is_whole(area));
        let p = Palette::of(ui);
        let reached = live.input.state().reaches_target();
        if !reached {
            // Or the mouse would be gone from both.
            self.controls.give_back(ui.ctx());
        }
        if live.lacks_signal() {
            no_signal(ui, shown, reached);
        }
        let edge = Stroke::new(1.0, p.video_edge);
        ui.painter()
            .rect_stroke(shown, 0.0, edge, StrokeKind::Outside);
        self.dot.show(ui.ctx(), reached && self.controls.points());
    }

    fn side(&mut self, ui: &mut Ui, state: &State) {
        let why_not = match state {
            State::Live(live) if live.adjustable => None,
            State::Live(_) => Some(NOT_ADJUSTABLE),
            _ => Some("There is no picture"),
        };
        let tab = tabs(ui, &mut self.tab, why_not);
        // The tabs stay while the rest scrolls.
        ScrollArea::vertical()
            .id_salt(tab)
            .show(ui, |ui| match tab {
                Tab::Picture => picture::settings(ui, &self.device),
                Tab::Diagnostics => self.diagnostics.show(ui, state, &self.speaker),
            });
    }

    fn message(&self, ui: &mut Ui, state: &State) {
        let p = Palette::of(ui);
        let (title, detail, colour) = match state {
            State::Waiting(Wanted::Any) => (
                "Connect a NanoKVM-USB",
                "It is used as soon as it is attached.".into(),
                p.muted,
            ),
            State::Waiting(Wanted::Serial(s)) => (
                "Waiting for the device",
                format!("{s} is not attached."),
                p.muted,
            ),
            State::Waiting(Wanted::Unit(u)) => (
                "The device was unplugged",
                format!("Waiting for {}.", name(u, &self.settings)),
                p.muted,
            ),
            State::Choose(_) => ("Which device?", "Several are attached.".into(), p.muted),
            State::Opening(u) => ("Opening the device", name(u, &self.settings), p.muted),
            State::NotSetUp(u) => ("Set up this device", name(u, &self.settings), p.muted),
            State::Lent(u) => (
                "Changing the driver of the device",
                format!(
                    "{}\nWindows asks for your permission first. The rest takes a few seconds.",
                    name(u, &self.settings)
                ),
                p.muted,
            ),
            State::Failed { why, .. } => ("The device cannot be used", why.clone(), p.error),
            State::Live(_) => return,
        };
        let area = ui.available_rect_before_wrap();
        egui::Area::new(egui::Id::unique("message"))
            .fixed_pos(area.center())
            .pivot(Align2::CENTER_CENTER)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(460.0_f32.min(area.width()));
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(title).heading());
                    ui.label(RichText::new(detail).color(colour));
                    if let Some(advice) = self.holder.advice() {
                        ui.label(RichText::new(advice).color(p.muted));
                    }
                    #[cfg(windows)]
                    {
                        if let State::NotSetUp(_) = state {
                            self.setup.offer(ui, &self.device);
                        }
                        ui.add_space(8.0);
                        if let Some(unit) = unit(state) {
                            let attached = self.device.attached();
                            if let Some(why) = self.setup.failure(unit, &attached) {
                                ui.label(RichText::new(why).color(p.error));
                            }
                            if let Some(rest) = self.setup.rest(unit, &attached) {
                                ui.label(RichText::new(rest).color(p.muted));
                            }
                        }
                    }
                    if let State::Choose(units) = state {
                        ui.add_space(8.0);
                        for u in units {
                            if ui.button(name(u, &self.settings)).clicked() {
                                self.device.choose(u.clone());
                            }
                        }
                    }
                });
            });
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.controls.take(ctx, raw, self.typing.is_busy());
    }

    /// Also runs while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        #[cfg(windows)]
        taskbar::apply();
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            self.painted.hidden();
        }
        let state = self.device.state();
        let title = title(&state, &self.settings);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.holder.follow(&state);
        let live = match &state {
            State::Live(l) => Some(&**l),
            _ => None,
        };
        // Not in `ui`: the target is heard while the window is hidden too.
        self.speaker.follow(live);
        let stream = live.map(|l| l.generation);
        let values = &self.values;
        let sample = |now: &mut Snapshot| values.sample(now);
        if self.diagnostics.follow(Instant::now(), stream, sample) {
            ctx.request_repaint_of(details::id());
        }
        ctx.request_repaint_after(diagnostics::EVERY);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.diagnostics.window(ui.ctx(), &self.device);
        let state = self.device.state();
        let live = match &state {
            State::Live(l) => Some(&**l),
            _ => None,
        };
        let gpu = frame.wgpu_render_state().expect("eframe runs on wgpu");
        self.follow(live, gpu);
        self.recall(ui.ctx(), live);
        let status = live.map(|l| self.status(l));
        let live_status = live.zip(status.as_ref());
        let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let now = Instant::now();
        let hint = self.hint.left(fullscreen, now);
        let locked = self.locked.left(status == Some(Status::Locked), now);
        let troubled = status.as_ref().is_some_and(Status::keeps_input_away);
        let trouble = self.trouble.left(troubled, now);
        if let Some(left) = trouble {
            ui.ctx().request_repaint_after(left);
        }
        let in_the_way = live_status.filter(|_| fullscreen || self.hide_bar);
        match in_the_way {
            Some((_, status)) => {
                if self.bar_is_wanted(ui, status, fullscreen, trouble.is_some()) {
                    egui::Area::new(egui::Id::unique("bar"))
                        .order(Order::Middle)
                        .fixed_pos(ui.max_rect().min)
                        .show(ui.ctx(), |ui| {
                            let bar = bar_frame(ui).show(ui, |ui| {
                                ui.set_width(ui.ctx().content_rect().width() - BAR_MARGIN.sum().x);
                                ui.set_height(BAR_HEIGHT);
                                self.bar(ui, &state, live_status);
                            });
                            if !fullscreen {
                                title_edge(ui, bar.response.rect);
                            }
                        });
                } else if let Some(left) = locked {
                    tell(ui, GIVE_BACK.hint);
                    ui.ctx().request_repaint_after(left);
                } else if let Some(left) = hint {
                    tell(ui, "Rest the pointer at the top edge to get the bar back");
                    ui.ctx().request_repaint_after(left);
                }
            }
            None => {
                self.reveal = Reveal::default();
                let bar = egui::Panel::top("bar")
                    .exact_size(BAR_HEIGHT)
                    .frame(bar_frame(ui))
                    .show(ui, |ui| self.bar(ui, &state, live_status));
                title_edge(ui, bar.response.rect);
            }
        }
        if self.panel {
            egui::Panel::right("side")
                .resizable(false)
                .exact_size(PANEL_WIDTH)
                .frame(Frame::side_top_panel(ui.style()).inner_margin(12))
                .show(ui, |ui| self.side(ui, &state));
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(Palette::of(ui).background))
            .show(ui, |ui| match live {
                Some(l) => self.picture(ui, l, fullscreen),
                None => {
                    self.controls.detach(ui.ctx());
                    self.dot.show(ui.ctx(), false);
                    self.message(ui, &state);
                }
            });
        self.about.show(ui.ctx(), |text| self.shots.copy_text(text));
        self.controls.look(ui.ctx());
        self.keep(ui.ctx());
    }

    fn on_exit(&mut self) {
        drop(self.session.lock().unwrap().take());
    }
}

/// What the line around the picture leaves of `room`. In fullscreen it takes
/// nothing at the edges of the screen: there is nothing beside the picture. The
/// `panel` is at the right.
fn inside(room: Rect, fullscreen: bool, panel: bool) -> Rect {
    let line = match fullscreen {
        true => Margin {
            right: panel.into(),
            ..Margin::ZERO
        },
        false => Margin::same(1),
    };
    room - line
}

/// The tabs of the panel, over its whole width. Returns the one to show.
/// `why_not`: there are no settings for the picture.
fn tabs(ui: &mut Ui, chosen: &mut Tab, why_not: Option<&str>) -> Tab {
    let shown = |chosen: &Tab| match why_not {
        None => *chosen,
        Some(_) => Tab::Diagnostics,
    };
    let p = Palette::of(ui);
    Frame::NONE
        .fill(p.hover)
        .corner_radius(6)
        .inner_margin(TABS_MARGIN)
        .show(ui, |ui| {
            let height = BUTTON_HEIGHT - 2.0 * TABS_MARGIN;
            ui.spacing_mut().interact_size.y = height;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.visuals_mut().selection.bg_fill = p.panel;
            let size = Vec2::new(ui.available_width() / 2.0, height);
            ui.horizontal(|ui| {
                for (tab, name) in [(Tab::Picture, "Picture"), (Tab::Diagnostics, "Diagnostics")] {
                    let on = shown(chosen) == tab;
                    let button = Button::new(name)
                        .selected(on)
                        .frame_when_inactive(on)
                        .min_size(size);
                    let there = why_not.is_none() || tab == Tab::Diagnostics;
                    let button = ui.add_enabled(there, button);
                    if button
                        .on_disabled_hover_text(why_not.unwrap_or_default())
                        .clicked()
                    {
                        *chosen = tab;
                    }
                }
            });
        });
    shown(chosen)
}

/// So that the text at the left and the icon at the right, which has a button
/// around it, are 12 from the edges of the window.
const BAR_MARGIN: Margin = Margin {
    left: 12,
    right: 4,
    top: 0,
    bottom: 0,
};

/// Around the tabs, in what is behind them.
const TABS_MARGIN: f32 = 2.0;

/// Of the window, without its title bar. Narrower, the bar has no room for the
/// device and its status.
const MIN_SIZE: Vec2 = Vec2::new(640.0, 400.0);

/// Size the window so that `placed`, now in `room`, has nothing beside it.
fn fit_window(ui: &Ui, room: Rect, placed: &Placed) {
    let window = ui.ctx().content_rect().size();
    let around = window - room.size() + Vec2::splat(2.0);
    let limit = ui.input(|i| {
        let v = i.viewport();
        let title = v.outer_rect.zip(v.inner_rect);
        let title = title.map_or(Vec2::ZERO, |(outer, inner)| outer.size() - inner.size());
        v.monitor_size.map(|screen| screen - title - around)
    });
    let size = placed.snug(limit.unwrap_or(Vec2::INFINITY)).ceil() + around;
    let size = size.max(MIN_SIZE);
    ui.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
}

/// On the black `picture` of a target without a signal. Only painted, so that
/// keys and clicks still go to the target, which can be asleep. `reached`: it
/// sees them.
fn no_signal(ui: &Ui, picture: Rect, reached: bool) {
    let p = Palette::ON_BLACK;
    let detail = match reached {
        true => "Connect its HDMI cable. If it is asleep, a key or a click here may wake it.",
        false => "Connect its HDMI cable, or turn it on.",
    };
    let painter = ui.painter().with_clip_rect(picture);
    let line = |text: &str, style: TextStyle, colour| {
        let font = style.resolve(ui.style());
        let mut job = LayoutJob::simple(text.into(), font, colour, picture.width() - 32.0);
        job.halign = Align::Center;
        painter.layout_job(job)
    };
    let title = line("No signal from the target", TextStyle::Heading, p.text);
    let detail = line(detail, TextStyle::Body, p.muted);
    let gap = 8.0;
    let top = picture.center().y - (title.size().y + gap + detail.size().y) / 2.0;
    let below = top + title.size().y + gap;
    painter.galley(Pos2::new(picture.center().x, top), title, p.text);
    painter.galley(Pos2::new(picture.center().x, below), detail, p.muted);
}

/// Over the picture while there is no bar. Only painted, so it keeps nothing from
/// the target.
fn tell(ui: &Ui, text: &str) {
    let p = Palette::of(ui);
    let font = TextStyle::Body.resolve(ui.style());
    let layer = LayerId::new(Order::Foreground, Id::unique("told"));
    let painter = ui.ctx().layer_painter(layer);
    let text = painter.layout_no_wrap(text.into(), font, p.text);
    let top = ui.max_rect().center_top() + Vec2::new(0.0, 16.0);
    let card = Align2::CENTER_TOP.anchor_size(top, text.size() + Vec2::new(24.0, 16.0));
    let visuals = ui.visuals();
    painter.add(
        visuals
            .popup_shadow
            .as_shape(card, visuals.menu_corner_radius),
    );
    painter.rect_filled(card, visuals.menu_corner_radius, p.panel);
    painter.galley(card.min + Vec2::new(12.0, 8.0), text, p.text);
}

/// The line under the title bar of the system, at the top of `bar`.
fn title_edge(ui: &Ui, bar: Rect) {
    let line = bar.with_max_y(bar.top() + 1.0);
    ui.painter()
        .rect_filled(line, 0.0, Palette::of(ui).title_edge);
}

fn bar_frame(ui: &Ui) -> Frame {
    Frame::side_top_panel(ui.style()).inner_margin(BAR_MARGIN)
}

/// Names the place only if there is no serial number: on Windows it is long.
fn name(unit: &Unit, settings: &Settings) -> String {
    match &unit.serial {
        Some(serial) => match kept::name_of(settings, serial) {
            Some(name) => format!("{name} ({serial})"),
            None => format!("NanoKVM-USB {serial}"),
        },
        None => format!("NanoKVM-USB without a serial number, at {}", unit.location),
    }
}

/// The one that the window is for.
fn unit(state: &State) -> Option<&Unit> {
    match state {
        State::Live(live) => Some(&live.unit),
        State::Opening(unit)
        | State::NotSetUp(unit)
        | State::Lent(unit)
        | State::Waiting(Wanted::Unit(unit)) => Some(unit),
        State::Failed { unit, .. } => unit.as_ref(),
        State::Waiting(Wanted::Any | Wanted::Serial(_)) | State::Choose(_) => None,
    }
}

/// Of the window. The device comes first, where a taskbar has room for it.
fn title(state: &State, settings: &Settings) -> String {
    let serial = match state {
        State::Waiting(Wanted::Serial(serial)) => Some(serial),
        _ => unit(state).and_then(|u| u.serial.as_ref()),
    };
    serial.map_or(NAME.into(), |serial| {
        let device = kept::name_of(settings, serial);
        format!("{} - {NAME}", device.as_ref().unwrap_or(serial))
    })
}

/// Repaints the main window once.
fn repaints(ctx: egui::Context) -> Notify {
    // The shortest delay, but not zero: for zero egui paints twice. Without the ID it
    // would be the window that egui draws at that moment.
    Arc::new(move || ctx.request_repaint_after_for(Duration::from_nanos(1), ViewportId::ROOT))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The room that egui leaves the picture on a `screen` of so many pixels.
    fn room_on(screen: Vec2, pixels_per_point: f32, panel: bool) -> Rect {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen / pixels_per_point)),
            ..Default::default()
        };
        let root = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
        root.native_pixels_per_point = Some(pixels_per_point);
        let mut room = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            assert_eq!(ui.pixels_per_point(), pixels_per_point);
            if panel {
                egui::Panel::right("side")
                    .exact_size(PANEL_WIDTH)
                    .show(ui, |_| {});
            }
            CentralPanel::default()
                .frame(Frame::NONE)
                .show(ui, |ui| room = ui.available_rect_before_wrap());
        });
        output.textures_delta.clear();
        room
    }

    const SCALES: [f32; 9] = [1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];

    #[test]
    fn a_picture_as_large_as_the_screen_is_whole_in_fullscreen() {
        for scale in SCALES {
            for (width, height) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
                let pixels = Vec2::new(width as f32, height as f32);
                let area = Area {
                    x: 0,
                    y: 0,
                    width,
                    height,
                };
                let room = inside(room_on(pixels, scale, false), true, false);
                for size in [Size::Fit, Size::Fill, Size::Same] {
                    let case = format!("{width}x{height}, {size:?} at {scale}");
                    let placed = Placed::new(room, pixels, size, scale);
                    assert!(placed.is_whole(area), "{case}");
                    for focus in [Vec2::ZERO, Vec2::splat(1.0)] {
                        let shown = placed.shown(focus);
                        let shown = [shown.min.x, shown.min.y, shown.max.x, shown.max.y];
                        let shown = shown.map(|at| at * scale);
                        let all = [0.0, 0.0, pixels.x, pixels.y];
                        let off = shown.iter().zip(all).map(|(a, b)| (a - b).abs());
                        assert!(off.fold(0.0, f32::max) < 0.01, "{case}: {shown:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_line_around_the_picture_has_room_beside_the_panel_and_in_the_window() {
        let screen = Vec2::new(1920.0, 1080.0);
        let all = room_on(screen, 1.0, false);
        assert_eq!(inside(all, false, false), all.shrink(1.0));
        let beside = room_on(screen, 1.0, true);
        assert_eq!(beside.right(), 1920.0 - PANEL_WIDTH);
        assert_eq!(inside(beside, false, true), beside.shrink(1.0));
        let expected = beside.with_max_x(beside.right() - 1.0);
        assert_eq!(inside(beside, true, true), expected);
    }

    #[test]
    fn a_tab_is_chosen_with_a_click_and_the_picture_needs_one() {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts::definitions());
        theme::apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(256.0, 100.0));
        let frame = |events: Vec<egui::Event>, chosen: &mut Tab, why_not| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut shown = *chosen;
            let mut output = ctx.run_ui(input, |ui| shown = tabs(ui, chosen, why_not));
            output.textures_delta.clear();
            shown
        };
        let click = |x: f32, chosen: &mut Tab, why_not| {
            let pos = Pos2::new(x, 14.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(pos)], chosen, why_not);
            frame(vec![button(true)], chosen, why_not);
            frame(vec![button(false)], chosen, why_not)
        };
        let mut chosen = Tab::Picture;
        assert_eq!(click(192.0, &mut chosen, None), Tab::Diagnostics);
        assert_eq!(click(64.0, &mut chosen, None), Tab::Picture);
        // It is back when there is a picture again.
        assert_eq!(click(64.0, &mut chosen, Some("")), Tab::Diagnostics);
        assert_eq!(frame(vec![], &mut chosen, None), Tab::Picture);
    }

    #[test]
    fn a_line_is_between_the_title_bar_and_the_bar() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for theme in [Theme::Light, Theme::Dark] {
            ctx.set_theme(theme);
            let bar = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, BAR_HEIGHT));
            let input = egui::RawInput {
                screen_rect: Some(bar),
                ..Default::default()
            };
            let mut colour = None;
            let mut output = ctx.run_ui(input, |ui| {
                title_edge(ui, bar);
                colour = Some(Palette::of(ui).title_edge);
            });
            output.textures_delta.clear();
            let line = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 1.0));
            let drawn = output.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Rect(r) => r.rect == line && Some(r.fill) == colour,
                _ => false,
            });
            assert!(drawn, "{theme:?}");
        }
    }

    #[test]
    fn the_title_names_the_device_that_the_window_is_for() {
        let unit = |serial: Option<&str>| Unit {
            serial: serial.map(str::to_string),
            location: device::Location {
                bus: "01".into(),
                ports: vec![2],
            },
        };
        let a = || unit(Some("A1"));
        let keeper = Keeper::at(None);
        let settings = keeper.settings();
        let title = |state: &State| super::title(state, &settings);
        let failed = |unit| State::Failed {
            unit,
            why: "busy".into(),
        };
        for state in [
            State::Opening(a()),
            State::NotSetUp(a()),
            State::Lent(a()),
            failed(Some(a())),
            State::Waiting(Wanted::Unit(a())),
            State::Waiting(Wanted::Serial("A1".into())),
        ] {
            assert_eq!(title(&state), "A1 - Benchside", "{state}");
        }
        for state in [
            State::Waiting(Wanted::Any),
            State::Choose(vec![a(), unit(Some("B2"))]),
            State::Opening(unit(None)),
            failed(None),
        ] {
            assert_eq!(title(&state), "Benchside", "{state}");
        }
        assert_eq!(name(&a(), &settings), "NanoKVM-USB A1");
        kept::set_name(&settings, "A1", "Mac mini".into());
        for state in [State::Opening(a()), State::Waiting(Wanted::Unit(a()))] {
            assert_eq!(title(&state), "Mac mini - Benchside", "{state}");
        }
        assert_eq!(name(&a(), &settings), "Mac mini (A1)");
    }

    #[test]
    fn a_repaint_comes_at_once_and_once() {
        let ctx = egui::Context::default();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        ctx.set_request_repaint_callback(move |r| seen.lock().unwrap().push(r.delay));
        let pass = || {
            let mut output = ctx.run_ui(Default::default(), |_| {});
            output.textures_delta.clear();
        };
        // egui asks for a few passes after its start.
        while ctx.has_requested_repaint() {
            pass();
        }
        asked.lock().unwrap().clear();
        repaints(ctx.clone())();
        pass();
        assert_eq!(*asked.lock().unwrap(), [Duration::from_nanos(1)]);
    }

    #[test]
    fn the_main_window_is_repainted_while_another_one_is_drawn() {
        let ctx = egui::Context::default();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        ctx.set_request_repaint_callback(move |r| seen.lock().unwrap().push(r.viewport_id));
        let repaint = repaints(ctx.clone());
        let another = ViewportId::from_hash_of("another");
        let input = egui::RawInput {
            viewport_id: another,
            viewports: [(another, Default::default())].into_iter().collect(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            asked.lock().unwrap().clear();
            repaint();
            assert_eq!(*asked.lock().unwrap(), [ViewportId::ROOT]);
        });
        output.textures_delta.clear();
    }
}
