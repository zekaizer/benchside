//! Keyboard and mouse of the window, forwarded to the target.
//!
//! Events are taken before egui sees them: egui would move the focus on Tab
//! and turn Ctrl+C into a copy. While the window has the focus of the system,
//! keys belong to the target wherever the pointer is, except when a text field
//! has the focus or a menu is open, and the mouse while it is over the picture.
//! What was pressed on the target is let go of there, wherever the pointer is
//! by then.

use std::time::{Duration, Instant};

use device::input::{Action, Button, Input, POSITION_MAX};
use eframe::egui::{
    Areas, Context, Event, Key, MouseWheelUnit, Order, PointerButton, Popup, Pos2, RawInput, Rect,
    Vec2, ViewportCommand, ViewportId, viewport::CursorGrab,
};

use super::keys::usage;
use super::view::Placed;
use crate::gate::Gate;

pub const GIVE_BACK: GiveBack = GiveBack::on(cfg!(target_os = "macos"));
/// A press so soon after the window got the focus is the click that gave it.
const ACTIVATING: Duration = Duration::from_millis(200);
/// A press so soon after a menu closed, where it was, is still for the menu: as the
/// second one of a double click on what closed it.
const CLOSING: Duration = Duration::from_millis(300);
/// Points of smooth scrolling per notch of a wheel.
const POINTS_PER_NOTCH: f32 = 50.0;

/// The keys that give the mouse back to the window in [`Mode::Relative`]. The
/// target does not get them while it is locked.
pub struct GiveBack {
    keys: &'static [Key],
    pub hint: &'static str,
}

impl GiveBack {
    const fn on(mac: bool) -> GiveBack {
        match mac {
            // A MacBook has no right Ctrl, another keyboard may have one.
            true => GiveBack {
                keys: &[Key::AltRight, Key::ControlRight],
                hint: "Right Option gives the mouse back",
            },
            false => GiveBack {
                keys: &[Key::ControlRight],
                hint: "Right Ctrl gives the mouse back",
            },
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The target's pointer follows the one over the picture.
    #[default]
    Absolute,
    /// A click locks the pointer, and its motion moves the target's.
    Relative { locked: bool },
}

pub struct Controls {
    gate: Gate,
    mode: Mode,
    target: Option<Target>,
    /// The window has the focus of the system. Without it nothing is the target's.
    active: bool,
    /// When it got the focus.
    activated: Option<Instant>,
    /// The last menu or card that closed, and when.
    closed: Option<(Instant, Front)>,
    pointer: Option<Pos2>,
    /// How far the pointer is across the room of the picture, 0 to 1.
    focus: Vec2,
    /// Usages and buttons that are down on the target because of this window.
    keys: Vec<u8>,
    buttons: Vec<Button>,
    /// Keys that are down but were not pressed for the target. It gets them when they
    /// are pressed anew, not when the system repeats them.
    aside: Vec<Key>,
    wheel: Wheel,
    /// The part of a motion below one step.
    rest: Vec2,
    front: Front,
    /// A text of the window is typed on the target.
    busy: bool,
    /// The last press was on the picture, and the main window was not drawn since.
    pressed: bool,
    /// How many events of the last input egui did not get, as the window was not
    /// drawn. The next input starts with them.
    left: usize,
}

/// What is in front of the picture. Kept from the last frame of the main window,
/// because egui answers for the window that it drew last.
#[derive(Default)]
struct Front {
    /// A menu or a card is open: a click beside it closes it.
    open: bool,
    areas: Areas,
    /// A text field has the focus.
    typing: bool,
}

impl Front {
    fn of(ctx: &Context) -> Front {
        let open = Popup::is_any_open(ctx);
        let typing = ctx.text_edit_focused();
        ctx.memory(|m| Front {
            open: open || m.top_modal_layer().is_some(),
            areas: m.areas().clone(),
            typing,
        })
    }

    fn covers(&self, at: Pos2) -> bool {
        self.open || self.has(at)
    }

    /// Something of the window is there.
    fn has(&self, at: Pos2) -> bool {
        // No layer of the window is moved by a transformation.
        let layer = self.areas.layer_id_at(at, &Default::default());
        layer.is_some_and(|l| l.order != Order::Background)
    }
}

struct Target {
    placed: Placed,
    /// The part of it without black bars, from 0 to 1.
    picture: Rect,
    /// What drives the target.
    input: Input,
}

/// What becomes of an event.
#[derive(Debug, Default, PartialEq)]
struct Outcome {
    /// For the target.
    actions: Vec<Action>,
    /// egui gets the event too.
    keep: bool,
}

impl Outcome {
    fn egui() -> Outcome {
        Outcome {
            actions: Vec::new(),
            keep: true,
        }
    }

    fn target(actions: impl Into<Vec<Action>>) -> Outcome {
        Outcome {
            actions: actions.into(),
            keep: false,
        }
    }
}

impl Controls {
    pub fn new(gate: Gate) -> Controls {
        Controls {
            gate,
            mode: Mode::default(),
            target: None,
            active: false,
            activated: None,
            closed: None,
            pointer: None,
            focus: Vec2::splat(0.5),
            keys: Vec::new(),
            buttons: Vec::new(),
            aside: Vec::new(),
            wheel: Wheel::default(),
            rest: Vec2::ZERO,
            front: Front::default(),
            busy: false,
            pressed: false,
            left: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_relative(&mut self, ctx: &Context, relative: bool) {
        self.let_go(ctx);
        self.mode = match relative {
            true => Mode::Relative { locked: false },
            false => Mode::Absolute,
        };
    }

    /// The target's picture is `picture` of `placed` from now on, which counts
    /// from 0 to 1, and is driven by `input`.
    pub fn attach(&mut self, placed: Placed, picture: Rect, input: &Input) {
        self.target = Some(Target {
            placed,
            picture,
            input: input.clone(),
        });
    }

    /// To be called when the main window is drawn.
    pub fn look(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.pressed) {
            // egui does so only after a click, not after a drag or a long press.
            ctx.memory_mut(|m| {
                if let Some(field) = m.focused() {
                    m.surrender_focus(field);
                }
            });
        }
        let before = std::mem::replace(&mut self.front, Front::of(ctx));
        if before.open && !self.front.open {
            self.closed = Some((Instant::now(), before));
        }
        self.left = 0;
    }

    /// For [`Placed::rect`].
    pub fn focus(&self) -> Vec2 {
        self.focus
    }

    /// There is no target to control.
    pub fn detach(&mut self, ctx: &Context) {
        if self.target.is_some() {
            self.let_go(ctx);
            self.target = None;
        }
    }

    /// End a lock of the pointer.
    pub fn give_back(&mut self, ctx: &Context) {
        if self.mode == (Mode::Relative { locked: true }) {
            self.let_go(ctx);
        }
    }

    /// Whether the mouse moves the target's pointer now.
    fn drives(&self) -> bool {
        self.drives_at(|at| self.front.covers(at))
    }

    /// Whether the target's pointer is where the one of this computer is.
    pub fn points(&self) -> bool {
        self.mode == Mode::Absolute && self.drives()
    }

    fn drives_at(&self, covered: impl Fn(Pos2) -> bool) -> bool {
        let over = |at| {
            let target = self.target.as_ref();
            target.is_some_and(|t| t.is_at(at, self.focus)) && !covered(at)
        };
        self.active
            && self.is_open()
            && match self.mode {
                Mode::Absolute => self.pointer.is_some_and(over),
                Mode::Relative { locked } => locked,
            }
    }

    /// Whether anything of the window is for the target now.
    fn is_open(&self) -> bool {
        !self.busy && self.gate.is_open()
    }

    /// Release what this window pressed, and the pointer.
    fn let_go(&mut self, ctx: &Context) {
        let actions = self.release();
        self.send(actions);
        if self.mode == (Mode::Relative { locked: true }) {
            self.unlock();
            lock(ctx, false);
        }
    }

    fn release(&mut self) -> Vec<Action> {
        let keys = self
            .keys
            .drain(..)
            .map(|usage| Action::Key { usage, down: false });
        let buttons = self.buttons.drain(..).map(|button| Action::Button {
            button,
            down: false,
        });
        keys.chain(buttons).collect()
    }

    fn send(&self, actions: Vec<Action>) {
        if let Some(target) = &self.target {
            self.gate.send(&target.input, actions);
        }
    }

    /// Take the target's events out of `raw`. Those of another window than the
    /// main one are not the target's. `busy`: a text is typed, and nothing may come
    /// between its characters.
    pub fn take(&mut self, ctx: &Context, raw: &mut RawInput, busy: bool) {
        // eframe gives them to whichever window is drawn next.
        let left = std::mem::take(&mut self.left);
        if raw.viewport_id != ViewportId::ROOT {
            return;
        }
        self.busy = busy;
        if !self.is_open() {
            // Nothing is the target's, and what was is let go of.
            self.let_go(ctx);
            self.active = raw.focused;
            for event in &raw.events[left..] {
                self.set_aside(event, true);
                match event {
                    Event::PointerMoved(at) => self.pointer = Some(*at),
                    Event::PointerGone => self.pointer = None,
                    _ => {}
                }
            }
            if self.target.is_some() && !self.front.typing && !self.front.open {
                // They were meant for the target, not for the buttons of the window.
                raw.events
                    .retain(|e| !matches!(e, Event::Key { pressed: true, .. } | Event::Text(_)));
            }
            self.left = raw.events.len();
            return;
        }
        let front = std::mem::take(&mut self.front);
        let covered = |at: Pos2| front.covers(at);
        let before = self.mode;
        for event in raw.events.split_off(left) {
            let typing = front.typing && !self.pressed;
            let outcome = self.event(&event, typing || front.open, covered);
            self.set_aside(&event, outcome.keep);
            self.send(outcome.actions);
            if outcome.keep {
                raw.events.extend(clipboard(ctx, &event));
                raw.events.push(event);
            }
        }
        self.left = raw.events.len();
        self.front = front;
        if self.mode != before {
            lock(ctx, self.mode == Mode::Relative { locked: true });
        }
    }

    /// Follow which keys are [`Controls::aside`]. `kept`: the target did not get `event`.
    fn set_aside(&mut self, event: &Event, kept: bool) {
        match event {
            Event::WindowFocused(false) => self.aside.clear(),
            Event::Key {
                key,
                physical_key,
                pressed,
                ..
            } => {
                let key = physical_key.unwrap_or(*key);
                if !pressed {
                    self.aside.retain(|k| *k != key);
                } else if kept && !self.aside.contains(&key) {
                    self.aside.push(key);
                }
            }
            _ => {}
        }
    }

    /// `typing`: the keys are for a text field or a menu. `covered`: something
    /// of the window is over the picture there.
    fn event(&mut self, event: &Event, typing: bool, covered: impl Fn(Pos2) -> bool) -> Outcome {
        if let Event::WindowFocused(active) = event {
            self.active = *active;
            self.activated = active.then(Instant::now);
        }
        let Some(target) = &self.target else {
            return Outcome::egui();
        };
        let placed = target.placed;
        let locked = self.mode == Mode::Relative { locked: true };
        // First, because it moves the picture under the pointer.
        if let Event::PointerMoved(at) | Event::PointerButton { pos: at, .. } = event
            && !locked
            && self.active
            && (placed.contains(*at) && !covered(*at) || !self.buttons.is_empty())
        {
            self.focus = placed.focus(*at);
        }
        let picture = target.at(self.focus);
        let active = self.active;
        let over = |at: Pos2| active && placed.contains(at) && picture.contains(at) && !covered(at);
        let scrolls = locked || self.pointer.is_some_and(over);
        let types = locked || (active && !typing);
        match event {
            Event::WindowFocused(false) => {
                self.unlock();
                Outcome {
                    actions: self.release(),
                    keep: true,
                }
            }
            Event::Key {
                key,
                physical_key,
                pressed,
                ..
            } => {
                let key = physical_key.unwrap_or(*key);
                if locked && GIVE_BACK.keys.contains(&key) {
                    if *pressed {
                        return Outcome::target([]);
                    }
                    self.unlock();
                    return Outcome::target(self.release());
                }
                self.key(key, *pressed, types)
            }
            Event::Text(_) | Event::Ime(_) if types => Outcome::target([]),
            Event::PointerGone => {
                self.pointer = None;
                Outcome::egui()
            }
            Event::PointerMoved(at) => {
                self.pointer = Some(*at);
                match self.mode {
                    Mode::Relative { locked: true } => Outcome::target([]),
                    Mode::Absolute if over(*at) || !self.buttons.is_empty() => Outcome {
                        actions: vec![place(picture, *at)],
                        keep: true,
                    },
                    _ => Outcome::egui(),
                }
            }
            Event::PointerButton {
                pos,
                button: b,
                pressed,
                ..
            } => {
                self.pointer = Some(*pos);
                let activates = self.activated.is_some_and(|at| at.elapsed() < ACTIVATING);
                let closed = self.closed.as_ref();
                let late = closed.is_some_and(|(at, f)| at.elapsed() < CLOSING && f.has(*pos));
                let over = over(*pos);
                if *pressed {
                    self.pressed = over;
                }
                let place = place(picture, *pos);
                self.button(button(*b), *pressed, over && !activates && !late, place)
            }
            Event::MouseMoved(by) if locked => {
                self.rest += *by;
                let whole = Vec2::new(self.rest.x.trunc(), self.rest.y.trunc());
                self.rest -= whole;
                self.focus = placed.moved(self.focus, whole);
                let moved = (whole != Vec2::ZERO).then_some(Action::MoveBy {
                    dx: whole.x as i32,
                    dy: whole.y as i32,
                });
                Outcome::target(Vec::from_iter(moved))
            }
            Event::MouseWheel { unit, delta, .. } if scrolls => {
                let notches = self.wheel.add(*unit, delta.y);
                let turned = (notches != 0).then_some(Action::Wheel(notches));
                Outcome::target(Vec::from_iter(turned))
            }
            _ => Outcome::egui(),
        }
    }

    /// `types`: keys pressed now are the target's.
    fn key(&mut self, key: Key, down: bool, types: bool) -> Outcome {
        let usage = usage(key);
        let held = self.keys.iter().position(|k| Some(*k) == usage);
        match (usage, held) {
            (Some(usage), Some(i)) if !down => {
                self.keys.remove(i);
                Outcome::target([Action::Key { usage, down }])
            }
            (Some(usage), None) if down && types && !self.aside.contains(&key) => {
                self.keys.push(usage);
                Outcome::target([Action::Key { usage, down }])
            }
            // A repeat, also of one that is aside, or a key the target cannot get.
            _ if down && types => Outcome::target([]),
            _ => Outcome::egui(),
        }
    }

    /// `over`: the pointer is at `place` of the picture, not beside it.
    fn button(&mut self, button: Button, down: bool, over: bool, place: Action) -> Outcome {
        let locked = match &mut self.mode {
            Mode::Relative { locked } => {
                if !*locked && down && over {
                    *locked = true;
                    // Not the target's, it only locks.
                    return Outcome::egui();
                }
                *locked
            }
            Mode::Absolute => false,
        };
        let held = self.buttons.iter().position(|b| *b == button);
        match held {
            Some(i) if !down => drop(self.buttons.remove(i)),
            None if down && (locked || over) => self.buttons.push(button),
            _ if locked && down => return Outcome::target([]),
            // egui saw this button go down, such as in the click that locks. The
            // bar and its handle stay away as long as one is down.
            _ => return Outcome::egui(),
        }
        let click = Action::Button { button, down };
        if locked {
            return Outcome::target([click]);
        }
        Outcome {
            // Where it was clicked, even if that motion was not seen.
            actions: match self.mode {
                Mode::Absolute => vec![place, click],
                Mode::Relative { .. } => vec![click],
            },
            keep: true,
        }
    }

    fn unlock(&mut self) {
        if let Mode::Relative { locked } = &mut self.mode {
            *locked = false;
        }
    }
}

impl Target {
    fn at(&self, focus: Vec2) -> Rect {
        let rect = self.placed.rect(focus);
        Rect::from_min_size(
            rect.min + self.picture.min.to_vec2() * rect.size(),
            self.picture.size() * rect.size(),
        )
    }

    fn is_at(&self, at: Pos2, focus: Vec2) -> bool {
        self.placed.contains(at) && self.at(focus).contains(at)
    }
}

/// `at` on the target's screen; the nearest place if it is outside `picture`.
fn place(picture: Rect, at: Pos2) -> Action {
    let part = (at - picture.min) / picture.size();
    let scale = |part: f32| (part.clamp(0.0, 1.0) * f32::from(POSITION_MAX)).round() as u16;
    Action::MoveTo {
        x: scale(part.x),
        y: scale(part.y),
    }
}

fn lock(ctx: &Context, on: bool) {
    let grab = match on {
        false => CursorGrab::None,
        // What winit can do: macOS only locks, Windows only confines.
        true if cfg!(target_os = "macos") => CursorGrab::Locked,
        true => CursorGrab::Confined,
    };
    ctx.send_viewport_cmd(ViewportCommand::CursorGrab(grab));
    ctx.send_viewport_cmd(ViewportCommand::CursorVisible(!on));
}

/// Without this egui closes the window on Ctrl+Q and zooms it on Ctrl+Minus. Who
/// presses them means the target, also while a menu is open.
pub fn disable_shortcuts(ctx: &Context) {
    ctx.options_mut(|o| {
        o.quit_shortcuts.clear();
        o.zoom_with_keyboard = false;
    });
}

/// The clipboard event a text field expects for a shortcut. The window gets
/// the plain keys instead, for the target's sake.
fn clipboard(ctx: &Context, event: &Event) -> Option<Event> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    match key {
        Key::C if modifiers.command_only() => Some(Event::Copy),
        Key::X if modifiers.command_only() => Some(Event::Cut),
        Key::V if modifiers.command_only() => {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
            None
        }
        _ => None,
    }
}

fn button(b: PointerButton) -> Button {
    match b {
        PointerButton::Primary => Button::Left,
        PointerButton::Secondary => Button::Right,
        PointerButton::Middle => Button::Middle,
        PointerButton::Extra1 => Button::Back,
        PointerButton::Extra2 => Button::Forward,
    }
}

/// Turns scrolling by lines, points and pages into notches.
#[derive(Default)]
struct Wheel {
    /// The part of a notch that is not sent yet.
    rest: f32,
}

impl Wheel {
    /// Whole notches for a scroll by `dy`; positive is up. Turning around
    /// drops the rest.
    fn add(&mut self, unit: MouseWheelUnit, dy: f32) -> i8 {
        if dy * self.rest < 0.0 {
            self.rest = 0.0;
        }
        self.rest += match unit {
            MouseWheelUnit::Line => dy,
            MouseWheelUnit::Point => dy / POINTS_PER_NOTCH,
            MouseWheelUnit::Page => dy * 3.0,
        };
        let notches = self.rest.trunc().clamp(-127.0, 127.0);
        self.rest -= notches;
        notches as i8
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::Size;
    use super::*;
    use device::input::{Ch343, Chip};
    use eframe::egui::{
        Id, Modifiers, MouseWheelSource, PopupCloseBehavior, TextEdit, TouchPhase, pos2, vec2,
    };

    const PICTURE: Rect = Rect {
        min: pos2(100.0, 50.0),
        max: pos2(300.0, 150.0),
    };
    const INSIDE: Pos2 = pos2(200.0, 100.0);
    const OUTSIDE: Pos2 = pos2(20.0, 100.0);
    const CENTRE: Action = Action::MoveTo { x: 2048, y: 2048 };

    /// Controls over `PICTURE`; nothing covers it and no field has the focus.
    struct Window(Controls);

    impl Window {
        fn new(mode: Mode) -> Window {
            let no_chip = || Err::<Chip<Ch343>, String>("none".into());
            let (_, input) =
                device::input::start(no_chip, Default::default(), std::sync::Arc::new(|| {}));
            let mut controls = Controls::new(Gate::new(std::sync::Arc::new(|| {})));
            controls.mode = mode;
            controls.active = true;
            controls.attach(
                Placed::new(PICTURE, PICTURE.size(), Size::Fit, 1.0),
                Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.0)),
                &input,
            );
            Window(controls)
        }

        fn get(&mut self, event: Event) -> Outcome {
            self.0.event(&event, false, |_| false)
        }

        fn actions(&mut self, events: impl IntoIterator<Item = Event>) -> Vec<Action> {
            events
                .into_iter()
                .flat_map(|e| self.get(e).actions)
                .collect()
        }
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn click(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn wheel(dy: f32) -> Event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, dy),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }
    }

    fn pressed(usage: u8, down: bool) -> Action {
        Action::Key { usage, down }
    }

    fn left(down: bool) -> Action {
        Action::Button {
            button: Button::Left,
            down,
        }
    }

    #[test]
    fn the_corners_of_the_picture_are_those_of_the_target() {
        let max = POSITION_MAX;
        assert_eq!(place(PICTURE, PICTURE.min), Action::MoveTo { x: 0, y: 0 });
        let corner = Action::MoveTo { x: max, y: max };
        assert_eq!(place(PICTURE, PICTURE.max), corner);
        assert_eq!(place(PICTURE, INSIDE), CENTRE);
        let beside = Action::MoveTo { x: 0, y: 2048 };
        assert_eq!(place(PICTURE, OUTSIDE), beside);
    }

    #[test]
    fn keys_are_the_targets_wherever_the_pointer_is() {
        for mode in [Mode::Absolute, Mode::Relative { locked: false }] {
            for event in [
                Event::PointerGone,
                Event::PointerMoved(OUTSIDE),
                Event::PointerMoved(INSIDE),
            ] {
                let mut w = Window::new(mode);
                w.get(event);
                assert_eq!(
                    w.get(key(Key::Tab, true)),
                    Outcome::target([pressed(0x2B, true)]),
                    "egui does not see it"
                );
                assert_eq!(w.get(Event::Text("a".into())), Outcome::target([]));
            }
        }
    }

    #[test]
    fn a_window_without_the_focus_leaves_the_target_alone() {
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(INSIDE));
        w.get(Event::WindowFocused(false));
        for event in [
            Event::PointerMoved(INSIDE),
            click(INSIDE, true),
            click(INSIDE, false),
            wheel(1.0),
            key(Key::A, true),
        ] {
            assert_eq!(w.get(event), Outcome::egui());
        }
        assert!(!w.0.points());
        w.get(Event::WindowFocused(true));
        assert!(w.0.points());
        assert_eq!(w.actions([Event::PointerMoved(INSIDE)]), [CENTRE]);
    }

    #[test]
    fn the_click_that_activates_the_window_is_not_the_targets() {
        for mode in [Mode::Absolute, Mode::Relative { locked: false }] {
            let mut w = Window::new(mode);
            w.get(Event::WindowFocused(false));
            w.get(Event::WindowFocused(true));
            for down in [true, false] {
                assert_eq!(w.get(click(INSIDE, down)), Outcome::egui());
            }
            assert_eq!(w.0.mode(), mode);
            // A while later.
            w.0.activated = Instant::now().checked_sub(ACTIVATING);
            w.get(click(INSIDE, true));
            assert!(w.0.buttons == [Button::Left] || w.0.mode() != mode);
        }
    }

    #[test]
    fn a_macbook_has_a_key_that_gives_the_mouse_back() {
        let mac = GiveBack::on(true);
        assert_eq!(mac.keys, [Key::AltRight, Key::ControlRight]);
        assert_eq!(mac.hint, "Right Option gives the mouse back");
        let other = GiveBack::on(false);
        assert_eq!(other.keys, [Key::ControlRight]);
        assert_eq!(other.hint, "Right Ctrl gives the mouse back");
    }

    #[test]
    fn a_text_field_keeps_the_keys() {
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(INSIDE));
        let outcome = w.0.event(&key(Key::A, true), true, |_| false);
        assert_eq!(outcome, Outcome::egui());
    }

    #[test]
    fn what_covers_the_picture_keeps_the_mouse() {
        let mut w = Window::new(Mode::Absolute);
        for event in [Event::PointerMoved(INSIDE), click(INSIDE, true), wheel(1.0)] {
            assert_eq!(w.0.event(&event, false, |_| true), Outcome::egui());
        }
    }

    #[test]
    fn a_key_is_let_go_of_after_the_pointer_left() {
        let mut w = Window::new(Mode::Absolute);
        w.actions([Event::PointerMoved(INSIDE), key(Key::A, true)]);
        w.get(Event::PointerMoved(OUTSIDE));
        assert_eq!(w.actions([key(Key::A, false)]), [pressed(0x04, false)]);
        assert_eq!(w.get(key(Key::A, false)), Outcome::egui(), "not twice");
    }

    #[test]
    fn a_drag_that_leaves_the_picture_stays_at_its_edge() {
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(INSIDE));
        assert_eq!(w.actions([click(INSIDE, true)]), [CENTRE, left(true)]);
        let edge = Action::MoveTo { x: 0, y: 2048 };
        assert_eq!(w.actions([Event::PointerMoved(OUTSIDE)]), [edge]);
        assert_eq!(w.actions([click(OUTSIDE, false)]), [edge, left(false)]);
        assert_eq!(w.actions([Event::PointerMoved(OUTSIDE)]), []);
    }

    #[test]
    fn a_click_outside_is_not_the_targets() {
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(OUTSIDE));
        for down in [true, false] {
            assert_eq!(w.get(click(OUTSIDE, down)), Outcome::egui());
        }
    }

    #[test]
    fn losing_the_focus_lets_go_of_everything() {
        let mut w = Window::new(Mode::Absolute);
        w.actions([
            Event::PointerMoved(INSIDE),
            key(Key::A, true),
            click(INSIDE, true),
        ]);
        let outcome = w.get(Event::WindowFocused(false));
        assert_eq!(outcome.actions, [pressed(0x04, false), left(false)]);
        assert!(outcome.keep);
    }

    #[test]
    fn a_click_locks_the_pointer_and_right_ctrl_gives_it_back() {
        let mut w = Window::new(Mode::Relative { locked: false });
        assert_eq!(w.actions([Event::PointerMoved(INSIDE)]), []);
        assert_eq!(w.actions([Event::MouseMoved(vec2(5.0, 5.0))]), []);
        assert_eq!(w.actions([click(INSIDE, true), click(INSIDE, false)]), []);
        assert_eq!(w.0.mode(), Mode::Relative { locked: true });
        assert_eq!(
            w.actions([click(OUTSIDE, true), click(OUTSIDE, false)]),
            [left(true), left(false)],
            "the hidden pointer may be anywhere"
        );
        w.actions([key(Key::A, true)]);
        let give_back = Key::ControlRight;
        assert_eq!(w.actions([key(give_back, true)]), []);
        assert_eq!(w.actions([key(give_back, false)]), [pressed(0x04, false)]);
        assert_eq!(w.0.mode(), Mode::Relative { locked: false });
    }

    #[test]
    fn no_button_is_down_for_the_window_after_the_click_that_locks() {
        let ctx = Context::default();
        let mut w = Window::new(Mode::Relative { locked: false });
        let mut down = |event| {
            let mut raw = RawInput {
                events: vec![event],
                ..Default::default()
            };
            w.0.take(&ctx, &mut raw, false);
            let mut output = ctx.run_ui(raw, |ui| w.0.look(ui.ctx()));
            output.textures_delta.clear();
            ctx.input(|i| i.pointer.any_down())
        };
        assert!(!down(Event::PointerMoved(INSIDE)));
        assert!(down(click(INSIDE, true)));
        assert!(!down(click(INSIDE, false)));
        // The target's.
        for pressed in [true, false] {
            assert!(!down(click(INSIDE, pressed)));
        }
        assert_eq!(w.0.mode(), Mode::Relative { locked: true });
    }

    #[test]
    fn the_mouse_drives_the_target_over_the_picture_or_when_locked() {
        let drives = |mode, at| {
            let mut w = Window::new(mode);
            w.get(Event::PointerMoved(at));
            w.0.drives_at(|_| false)
        };
        assert!(drives(Mode::Absolute, INSIDE));
        assert!(!drives(Mode::Absolute, OUTSIDE));
        assert!(!drives(Mode::Relative { locked: false }, INSIDE));
        assert!(drives(Mode::Relative { locked: true }, OUTSIDE));
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(INSIDE));
        assert!(!w.0.drives_at(|_| true), "a menu is over the picture");
        w.0.gate.close(None).unwrap();
        assert!(!w.0.drives_at(|_| false), "a script has the target");
    }

    #[test]
    fn the_pointer_is_the_targets_unless_it_is_locked() {
        let points = |mode, at| {
            let mut w = Window::new(mode);
            w.get(Event::PointerMoved(at));
            w.0.points()
        };
        assert!(points(Mode::Absolute, INSIDE));
        assert!(!points(Mode::Absolute, OUTSIDE));
        assert!(!points(Mode::Relative { locked: false }, INSIDE));
        assert!(!points(Mode::Relative { locked: true }, INSIDE), "hidden");
    }

    #[test]
    fn small_motions_add_up() {
        let mut w = Window::new(Mode::Relative { locked: true });
        let moves = [vec2(0.4, 0.0), vec2(0.4, -1.0), vec2(0.4, 0.0)].map(Event::MouseMoved);
        let by = |dx, dy| Action::MoveBy { dx, dy };
        assert_eq!(w.actions(moves), [by(0, -1), by(1, 0)]);
    }

    #[test]
    fn scrolling_adds_up_to_notches() {
        let mut w = Wheel::default();
        assert_eq!(w.add(MouseWheelUnit::Line, 1.0), 1);
        assert_eq!(w.add(MouseWheelUnit::Line, -3.0), -3);
        assert_eq!(w.add(MouseWheelUnit::Point, 30.0), 0);
        assert_eq!(w.add(MouseWheelUnit::Point, 30.0), 1);
        assert_eq!(w.add(MouseWheelUnit::Page, -1.0), -3);
        let mut w = Window::new(Mode::Absolute);
        w.get(Event::PointerMoved(INSIDE));
        assert_eq!(w.get(wheel(2.0)), Outcome::target([Action::Wheel(2)]));
    }

    /// A window with a menu at its top left, off `PICTURE`.
    struct WithMenu {
        ctx: Context,
        w: Window,
        open: bool,
        /// A field of the main window has the focus.
        typing: bool,
    }

    impl WithMenu {
        fn new() -> WithMenu {
            let ctx = Context::default();
            let w = Window::new(Mode::Absolute);
            let open = true;
            let typing = false;
            let mut menu = WithMenu {
                ctx,
                w,
                open,
                typing,
            };
            Popup::open_id(&menu.ctx, Id::unique("menu"));
            menu.frame(ViewportId::ROOT, vec![]);
            menu
        }

        /// As eframe draws a window. Returns how many events egui got.
        fn frame(&mut self, viewport_id: ViewportId, events: Vec<Event>) -> usize {
            let mut raw = RawInput {
                viewport_id,
                viewports: [(viewport_id, Default::default())].into_iter().collect(),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                events,
                ..Default::default()
            };
            self.w.0.take(&self.ctx, &mut raw, false);
            let left = raw.events.len();
            let mut output = self.ctx.run_ui(raw, |ui| {
                if viewport_id != ViewportId::ROOT {
                    return;
                }
                let id = Id::unique("menu");
                let menu = Popup::new(id, ui.ctx().clone(), Pos2::ZERO, ui.layer_id());
                menu.open_memory(None)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| ui.label("menu"));
                self.open = Popup::is_any_open(ui.ctx());
                if self.typing {
                    ui.text_edit_singleline(&mut String::new()).request_focus();
                }
                self.w.0.look(ui.ctx());
            });
            output.textures_delta.clear();
            left
        }
    }

    #[test]
    fn the_target_gets_nothing_while_a_menu_is_open() {
        let mut menu = WithMenu::new();
        let root = ViewportId::ROOT;
        let moved = || Event::PointerMoved(INSIDE);
        assert_eq!(menu.frame(root, vec![moved()]), 1);
        assert!(!menu.w.0.points(), "the pointer is of this computer");
        assert_eq!(menu.frame(root, vec![key(Key::A, true)]), 1);
        assert_eq!(menu.frame(root, vec![key(Key::A, false)]), 1);
        // The click that closes the menu.
        menu.frame(root, vec![click(INSIDE, true)]);
        assert!(menu.w.0.buttons.is_empty());
        menu.frame(root, vec![click(INSIDE, false)]);
        assert!(!menu.open);
        menu.frame(root, vec![moved()]);
        assert!(menu.w.0.points());
        menu.frame(root, vec![click(INSIDE, true)]);
        assert_eq!(menu.w.0.buttons, [Button::Left]);
        assert_eq!(menu.frame(root, vec![key(Key::A, true)]), 0);
    }

    #[test]
    fn the_key_that_closed_a_menu_is_not_the_targets_while_it_is_held() {
        let mut menu = WithMenu::new();
        let root = ViewportId::ROOT;
        menu.frame(root, vec![key(Key::Escape, true)]);
        assert!(!menu.open);
        // The system repeats it.
        assert_eq!(menu.frame(root, vec![key(Key::Escape, true)]), 0);
        assert!(menu.w.0.keys.is_empty());
        menu.frame(root, vec![key(Key::Escape, false)]);
        menu.frame(root, vec![key(Key::Escape, true)]);
        assert_eq!(menu.w.0.keys, [0x29], "pressed anew");
    }

    #[test]
    fn a_key_that_was_let_go_of_out_of_sight_is_the_targets_the_next_time() {
        let root = ViewportId::ROOT;
        let let_go: [fn(&mut WithMenu); 3] = [
            |menu| {
                menu.w.0.gate.close(None).unwrap();
                menu.frame(ViewportId::ROOT, vec![key(Key::Escape, false)]);
                menu.w.0.gate.open();
            },
            |menu| {
                let target = menu.w.0.target.take();
                menu.frame(ViewportId::ROOT, vec![key(Key::Escape, false)]);
                menu.w.0.target = target;
            },
            |menu| {
                let away = [false, true].map(Event::WindowFocused);
                menu.frame(ViewportId::ROOT, away.to_vec());
            },
        ];
        for (n, let_go) in let_go.iter().enumerate() {
            let mut menu = WithMenu::new();
            menu.frame(root, vec![key(Key::Escape, true)]);
            let_go(&mut menu);
            menu.frame(root, vec![key(Key::Escape, true)]);
            assert_eq!(menu.w.0.keys, [0x29], "{n}");
        }
    }

    #[test]
    fn a_key_that_types_something_else_when_it_is_let_go_of_is_the_targets_later() {
        let mut menu = WithMenu::new();
        let root = ViewportId::ROOT;
        // Shift is let go of first.
        let one = |key, pressed| Event::Key {
            key,
            physical_key: Some(Key::Num1),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        menu.frame(root, vec![one(Key::Exclamationmark, true)]);
        menu.frame(root, vec![one(Key::Num1, false)]);
        for pressed in [true, false] {
            menu.frame(root, vec![click(INSIDE, pressed)]);
        }
        assert!(!menu.open);
        menu.frame(root, vec![one(Key::Exclamationmark, true)]);
        assert_eq!(menu.w.0.keys, [0x1E]);
    }

    #[test]
    fn a_shortcut_that_the_target_did_not_get_leaves_the_window_as_it_is() {
        let ctx = Context::default();
        disable_shortcuts(&ctx);
        for shortcut in [Key::Q, Key::Minus, Key::Plus] {
            let raw = RawInput {
                events: vec![Event::Key {
                    key: shortcut,
                    physical_key: Some(shortcut),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND,
                }],
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |_| {});
            output.textures_delta.clear();
            let sent = &output.viewport_output[&ViewportId::ROOT].commands;
            assert!(!sent.contains(&ViewportCommand::Close), "{shortcut:?}");
            // The zoom changes with the next frame.
            let mut output = ctx.run_ui(RawInput::default(), |_| {});
            output.textures_delta.clear();
            assert_eq!(ctx.zoom_factor(), 1.0, "{shortcut:?}");
        }
    }

    /// A menu over the picture closes in a click on a button of it, and `ago` later
    /// that place is pressed again. Returns what became of the press.
    fn press_after_closing(mode: Mode, ago: Duration) -> (Vec<Button>, Mode) {
        let ctx = Context::default();
        let mut w = Window::new(mode);
        let id = Id::unique("menu");
        Popup::open_id(&ctx, id);
        let mut at = Pos2::ZERO;
        let mut frame = |w: &mut Window, events: Vec<Event>| {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                events,
                ..Default::default()
            };
            w.0.take(&ctx, &mut raw, false);
            let mut output = ctx.run_ui(raw, |ui| {
                Popup::new(id, ui.ctx().clone(), pos2(150.0, 80.0), ui.layer_id())
                    .open_memory(None)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        let button = ui.button("Win");
                        at = button.rect.center();
                        if button.clicked() {
                            ui.close();
                        }
                    });
                w.0.look(ui.ctx());
            });
            output.textures_delta.clear();
            at
        };
        frame(&mut w, vec![]);
        let at = frame(&mut w, vec![]);
        assert!(PICTURE.contains(at));
        for pressed in [true, false] {
            frame(&mut w, vec![click(at, pressed)]);
        }
        // For egui the menu is there until it was not drawn twice.
        for _ in 0..2 {
            frame(&mut w, vec![]);
        }
        let (closed, _) = w.0.closed.as_mut().expect("the menu closed");
        *closed = Instant::now().checked_sub(ago).unwrap();
        frame(&mut w, vec![click(at, true)]);
        (w.0.buttons.clone(), w.0.mode())
    }

    #[test]
    fn the_second_click_on_a_button_that_closed_the_menu_is_not_the_targets() {
        let free = Mode::Relative { locked: false };
        for mode in [Mode::Absolute, free] {
            assert_eq!(press_after_closing(mode, Duration::ZERO), (vec![], mode));
        }
        let pressed = (vec![Button::Left], Mode::Absolute);
        assert_eq!(press_after_closing(Mode::Absolute, CLOSING), pressed);
        let locked = (vec![], Mode::Relative { locked: true });
        assert_eq!(press_after_closing(free, CLOSING), locked);
    }

    #[test]
    fn a_menu_counts_while_another_window_is_drawn_too() {
        let mut menu = WithMenu::new();
        menu.frame(ViewportId::from_hash_of("another"), vec![]);
        menu.frame(ViewportId::ROOT, vec![click(INSIDE, true)]);
        assert!(menu.w.0.buttons.is_empty());
    }

    #[test]
    fn a_text_field_counts_while_another_window_is_drawn_too() {
        let mut menu = WithMenu::new();
        let root = ViewportId::ROOT;
        for pressed in [true, false] {
            menu.frame(root, vec![click(INSIDE, pressed)]);
        }
        menu.typing = true;
        menu.frame(root, vec![Event::PointerMoved(INSIDE)]);
        assert!(!menu.open);
        menu.frame(ViewportId::from_hash_of("another"), vec![]);
        assert_eq!(menu.frame(root, vec![key(Key::A, true)]), 1);
    }

    /// A window with a text field below `PICTURE`, which has the focus.
    struct WithField {
        ctx: Context,
        w: Window,
        text: String,
        /// Where the field is.
        rect: Rect,
        /// It is in a menu.
        menu: bool,
        time: f64,
    }

    impl WithField {
        fn new(mode: Mode, menu: bool) -> WithField {
            let mut field = WithField {
                ctx: Context::default(),
                w: Window::new(mode),
                text: String::new(),
                rect: Rect::from_min_size(pos2(100.0, 200.0), vec2(100.0, 20.0)),
                menu,
                time: 0.0,
            };
            if menu {
                Popup::open_id(&field.ctx, Id::unique("menu"));
            }
            // egui finds out how large the menu is before it shows it.
            field.frame([]);
            field.frame([]);
            for pressed in [true, false] {
                field.frame([click(field.rect.center(), pressed)]);
            }
            assert!(!field.types_on_the_target());
            field
        }

        /// As eframe draws a window, a tenth of a second after the last time.
        fn frame(&mut self, events: impl IntoIterator<Item = Event>) {
            self.time += 0.1;
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                time: Some(self.time),
                events: events.into_iter().collect(),
                ..Default::default()
            };
            self.w.0.take(&self.ctx, &mut raw, false);
            let mut output = self.ctx.run_ui(raw, |ui| {
                let field = TextEdit::singleline(&mut self.text).desired_width(100.0);
                if self.menu {
                    let id = Id::unique("menu");
                    let at = pos2(100.0, 200.0);
                    let menu = Popup::new(id, ui.ctx().clone(), at, ui.layer_id())
                        .open_memory(None)
                        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| ui.add(field));
                    self.rect = menu.expect("it is open").inner.rect;
                } else {
                    ui.put(self.rect, field);
                }
                self.w.0.look(ui.ctx());
            });
            output.textures_delta.clear();
        }

        /// Type a letter. It has to get to one of the two.
        fn types_on_the_target(&mut self) -> bool {
            let before = self.text.len();
            self.frame([key(Key::A, true), Event::Text("a".into())]);
            let target = self.w.0.keys == [0x04];
            self.frame([key(Key::A, false)]);
            assert_eq!(self.text.len() - before, usize::from(!target));
            target
        }
    }

    #[test]
    fn a_click_on_the_target_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([click(INSIDE, true)]);
        field.frame([click(INSIDE, false)]);
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_drag_on_the_target_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([click(INSIDE, true)]);
        field.frame([Event::PointerMoved(PICTURE.min)]);
        field.frame([click(PICTURE.min, false)]);
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_long_press_on_the_target_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([click(INSIDE, true)]);
        field.time += 1.0;
        field.frame([click(INSIDE, false)]);
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_press_on_the_target_takes_the_focus_from_a_field_at_once() {
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([click(INSIDE, true)]);
        assert!(field.types_on_the_target(), "while the button is down");
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([click(INSIDE, true), key(Key::A, true)]);
        assert_eq!(field.w.0.keys, [0x04], "in the same frame");
    }

    #[test]
    fn a_drag_that_activates_the_window_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Absolute, false);
        field.frame([Event::WindowFocused(false)]);
        field.frame([Event::WindowFocused(true), click(INSIDE, true)]);
        assert!(field.w.0.buttons.is_empty());
        field.frame([Event::PointerMoved(PICTURE.min)]);
        field.frame([click(PICTURE.min, false)]);
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_long_press_that_locks_the_mouse_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Relative { locked: false }, false);
        field.frame([click(INSIDE, true)]);
        field.time += 1.0;
        field.frame([click(INSIDE, false)]);
        field.frame([key(Key::ControlRight, true), key(Key::ControlRight, false)]);
        assert_eq!(field.w.0.mode(), Mode::Relative { locked: false });
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_drag_that_moves_the_locked_mouse_takes_the_focus_from_a_field() {
        let mut field = WithField::new(Mode::Relative { locked: false }, false);
        field.frame([click(INSIDE, true)]);
        field.frame([Event::PointerMoved(PICTURE.min)]);
        field.frame([click(PICTURE.min, false)]);
        field.frame([key(Key::ControlRight, true), key(Key::ControlRight, false)]);
        assert!(field.types_on_the_target());
    }

    #[test]
    fn a_field_that_is_pressed_after_the_target_has_the_focus() {
        let mut field = WithField::new(Mode::Absolute, false);
        let at = field.rect.center();
        field.frame([click(INSIDE, true), click(INSIDE, false), click(at, true)]);
        assert!(!field.types_on_the_target());
    }

    #[test]
    fn a_drag_beside_the_target_leaves_a_field_the_focus() {
        for menu in [false, true] {
            // With a menu open, the picture is not the target's.
            let at = if menu { INSIDE } else { OUTSIDE };
            let mut field = WithField::new(Mode::Absolute, menu);
            field.frame([click(at, true)]);
            field.frame([Event::PointerMoved(at + vec2(0.0, 40.0))]);
            field.frame([click(at + vec2(0.0, 40.0), false)]);
            assert!(!field.types_on_the_target());
        }
    }

    /// The main window as eframe runs it. Without a pass of egui, as while the
    /// system shows nothing of the window, the next input starts with the events
    /// that were left of the last.
    struct Hidden {
        ctx: Context,
        w: Window,
        left: RawInput,
    }

    impl Hidden {
        fn new(mode: Mode) -> Hidden {
            Hidden {
                ctx: Context::default(),
                w: Window::new(mode),
                left: RawInput::default(),
            }
        }

        fn take(&mut self, viewport_id: ViewportId, events: Vec<Event>) -> RawInput {
            let mut raw = std::mem::take(&mut self.left);
            raw.append(RawInput {
                viewport_id,
                viewports: [(viewport_id, Default::default())].into_iter().collect(),
                events,
                ..Default::default()
            });
            self.w.0.take(&self.ctx, &mut raw, false);
            raw
        }

        fn hidden(&mut self, events: impl Into<Vec<Event>>) {
            self.left = self.take(ViewportId::ROOT, events.into());
        }

        /// Returns how many events egui got.
        fn shown(&mut self, events: impl Into<Vec<Event>>) -> usize {
            let raw = self.take(ViewportId::ROOT, events.into());
            let got = raw.events.len();
            let mut output = self.ctx.run_ui(raw, |ui| self.w.0.look(ui.ctx()));
            output.textures_delta.clear();
            got
        }
    }

    #[test]
    fn a_click_that_locked_the_mouse_is_not_the_targets_later() {
        let mut window = Hidden::new(Mode::Relative { locked: false });
        window.hidden([click(INSIDE, true)]);
        assert_eq!(window.w.0.mode(), Mode::Relative { locked: true });
        assert_eq!(window.shown([]), 1);
        assert_eq!(window.w.0.buttons, []);
    }

    #[test]
    fn a_click_does_not_lock_the_mouse_again_after_it_was_given_back() {
        let mut window = Hidden::new(Mode::Relative { locked: false });
        window.hidden([click(INSIDE, true), click(INSIDE, false)]);
        window.hidden([key(Key::ControlRight, true), key(Key::ControlRight, false)]);
        assert_eq!(window.shown([]), 2);
        assert_eq!(window.w.0.mode(), Mode::Relative { locked: false });
    }

    #[test]
    fn a_key_stays_down_after_the_window_was_hidden() {
        let mut window = Hidden::new(Mode::Absolute);
        window.hidden([Event::WindowFocused(false), Event::WindowFocused(true)]);
        window.hidden([key(Key::A, true)]);
        assert_eq!(window.shown([]), 2);
        assert_eq!(window.w.0.keys, [0x04]);
    }

    #[test]
    fn a_click_long_after_the_window_was_activated_is_the_targets() {
        let mut window = Hidden::new(Mode::Absolute);
        window.hidden([Event::WindowFocused(true)]);
        window.w.0.activated = Instant::now().checked_sub(ACTIVATING);
        window.shown([click(INSIDE, true)]);
        assert_eq!(window.w.0.buttons, [Button::Left]);
    }

    #[test]
    fn a_click_while_a_script_has_the_target_is_not_the_targets_later() {
        let mut window = Hidden::new(Mode::Absolute);
        window.w.0.gate.close(None).unwrap();
        window.hidden([click(INSIDE, true)]);
        window.w.0.gate.open();
        assert_eq!(window.shown([]), 1);
        assert_eq!(window.w.0.buttons, []);
    }

    #[test]
    fn a_second_click_at_the_same_place_is_the_targets() {
        let clicked = || [click(INSIDE, true), click(INSIDE, false)];
        let mut window = Hidden::new(Mode::Absolute);
        window.hidden(clicked());
        window.hidden([click(INSIDE, true)]);
        assert_eq!(window.w.0.buttons, [Button::Left]);
        window.hidden([click(INSIDE, false)]);
        assert_eq!(window.w.0.buttons, []);
        window.shown([click(INSIDE, true)]);
        assert_eq!(window.w.0.buttons, [Button::Left]);
        // After a pass nothing is left of the last input.
        window.shown([click(INSIDE, false)]);
        assert_eq!(window.w.0.buttons, []);
    }

    #[test]
    fn a_click_is_the_targets_after_another_window_got_what_was_left() {
        let mut window = Hidden::new(Mode::Absolute);
        window.hidden([click(INSIDE, true), click(INSIDE, false)]);
        let another = ViewportId::from_hash_of("another");
        assert_eq!(window.take(another, vec![]).events.len(), 2);
        window.shown([click(INSIDE, true)]);
        assert_eq!(window.w.0.buttons, [Button::Left]);
    }

    /// The main window with a button.
    struct WithButton {
        ctx: Context,
        w: Window,
        clicked: bool,
        /// A text is typed.
        busy: bool,
    }

    impl WithButton {
        fn new() -> WithButton {
            let mut window = WithButton {
                ctx: Context::default(),
                w: Window::new(Mode::Absolute),
                clicked: false,
                busy: false,
            };
            window.frame(vec![]);
            window
        }

        /// As eframe draws a window.
        fn frame(&mut self, events: Vec<Event>) {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                events,
                ..Default::default()
            };
            self.w.0.take(&self.ctx, &mut raw, self.busy);
            let mut output = self.ctx.run_ui(raw, |ui| {
                self.clicked |= ui.button("Panel").clicked();
                self.w.0.look(ui.ctx());
            });
            output.textures_delta.clear();
        }

        fn stroke(&mut self, stroke: Key) {
            for pressed in [true, false] {
                self.frame(vec![key(stroke, pressed)]);
            }
        }
    }

    #[test]
    fn keys_do_not_use_the_window_while_a_script_has_the_target() {
        let mut window = WithButton::new();
        window.w.0.gate.close(None).unwrap();
        window.stroke(Key::Tab);
        window.stroke(Key::Enter);
        assert!(!window.clicked);
    }

    #[test]
    fn nothing_comes_between_the_characters_of_a_text() {
        let mut window = WithButton::new();
        let held = key(Key::ShiftLeft, true);
        window.frame(vec![Event::PointerMoved(INSIDE), held]);
        assert_eq!(window.w.0.keys, [0xE1]);
        assert!(window.w.0.points());
        window.busy = true;
        window.frame(vec![key(Key::A, true), click(INSIDE, true), wheel(1.0)]);
        assert_eq!(
            (&window.w.0.keys[..], &window.w.0.buttons[..]),
            (&[][..], &[][..])
        );
        assert!(!window.w.0.points());
        window.stroke(Key::Tab);
        window.stroke(Key::Enter);
        assert!(!window.clicked);
        window.frame(vec![key(Key::A, false), click(INSIDE, false)]);
        window.busy = false;
        window.frame(vec![key(Key::A, true), click(INSIDE, true)]);
        assert_eq!(window.w.0.keys, [0x04]);
        assert_eq!(window.w.0.buttons, [Button::Left]);
    }

    #[test]
    fn the_target_has_the_pointer_after_a_text_wherever_it_went_meanwhile() {
        let mut window = WithButton::new();
        for (at, over) in [(INSIDE, true), (OUTSIDE, false), (INSIDE, true)] {
            window.busy = true;
            window.frame(vec![Event::PointerMoved(at)]);
            window.busy = false;
            window.frame(vec![]);
            assert_eq!(window.w.0.points(), over);
        }
        window.busy = true;
        window.frame(vec![Event::PointerGone]);
        window.busy = false;
        window.frame(vec![]);
        assert!(!window.w.0.points());
    }

    #[test]
    fn keys_choose_a_device_while_none_is_in_use() {
        let mut window = WithButton::new();
        window.w.0.target = None;
        for closed in [false, true] {
            if closed {
                window.w.0.gate.close(None).unwrap();
            }
            window.stroke(Key::Tab);
            window.stroke(Key::Enter);
            assert!(std::mem::take(&mut window.clicked), "closed: {closed}");
        }
    }

    #[test]
    fn a_button_with_the_focus_does_not_keep_the_keys_from_the_target() {
        let mut window = WithButton::new();
        // The device is away for a moment.
        let target = window.w.0.target.take();
        window.stroke(Key::Tab);
        window.w.0.target = target;
        window.frame(vec![]);
        window.frame(vec![key(Key::A, true)]);
        assert_eq!(window.w.0.keys, [0x04]);
    }

    /// The picture is four times as large as its room, which is `PICTURE`.
    fn large(mode: Mode) -> Window {
        let mut w = Window::new(mode);
        let target = w.0.target.as_mut().unwrap();
        target.placed = Placed::new(PICTURE, PICTURE.size() * 2.0, Size::Double, 1.0);
        w
    }

    #[test]
    fn keys_in_another_window_are_not_the_targets() {
        let ctx = Context::default();
        let key = Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let take = |viewport_id| {
            let mut w = Window::new(Mode::Absolute);
            w.get(Event::PointerMoved(INSIDE));
            let mut raw = RawInput {
                viewport_id,
                events: vec![key.clone()],
                ..Default::default()
            };
            w.0.take(&ctx, &mut raw, false);
            raw.events.len()
        };
        assert_eq!(take(ViewportId::ROOT), 0);
        assert_eq!(take(ViewportId::from_hash_of("another")), 1);
    }

    #[test]
    fn in_a_large_picture_the_pointer_reaches_every_edge() {
        let mut w = large(Mode::Absolute);
        let moved = |at| Event::PointerMoved(at);
        let first = Action::MoveTo { x: 0, y: 0 };
        let last = Action::MoveTo {
            x: POSITION_MAX,
            y: POSITION_MAX,
        };
        // At once, not only after the picture was painted anew.
        assert_eq!(
            w.actions([moved(PICTURE.min), moved(PICTURE.max)]),
            [first, last]
        );
        assert_eq!(w.actions([moved(INSIDE)]), [CENTRE]);
    }

    #[test]
    fn a_large_picture_does_not_take_the_pointer_beside_its_room() {
        let mut w = large(Mode::Absolute);
        assert!(w.actions([Event::PointerMoved(OUTSIDE)]).is_empty());
        assert_eq!(w.0.focus(), Vec2::splat(0.5));
    }

    #[test]
    fn a_locked_mouse_moves_a_large_picture_by_its_steps() {
        let mut w = large(Mode::Relative { locked: true });
        w.get(Event::MouseMoved(vec2(100.0, -50.0)));
        assert_eq!(w.0.focus(), vec2(0.75, 0.25));
    }
}
