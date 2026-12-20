//! The handle that brings back a bar that is hidden in the window.

use eframe::egui::{
    Align2, Area, Color32, Context, CornerRadius, CursorIcon, FontFamily, FontId, Id, Order, Pos2,
    Rect, Sense, Shadow, Vec2,
};

use super::symbols;
use super::theme::{BAR_HEIGHT, Palette};

const SIZE: Vec2 = Vec2::new(52.0, 16.0);
const ICON: f32 = 12.0;
/// Also sets it off from a white picture.
const SHADOW: Shadow = Shadow {
    offset: [0, 3],
    blur: 14,
    spread: 0,
    color: Color32::from_black_alpha(80),
};

/// At the top of the picture while the pointer is near. It can be moved to the
/// side, off what the target has there.
pub struct Grip {
    /// Of the way it can go, from the left: 0 to 1.
    part: f32,
    visible: bool,
    /// Where it is held, from its left, while it is moved.
    held: Option<f32>,
}

impl Grip {
    pub fn at(part: f32) -> Grip {
        Grip {
            part,
            visible: false,
            held: None,
        }
    }

    pub fn part(&self) -> f32 {
        self.part
    }

    /// Show it if the pointer is near the top of `room`. Returns whether it was
    /// clicked. Not to be called while the pointer is locked, because its place
    /// then says nothing.
    pub fn show(&mut self, ctx: &Context, room: Rect) -> bool {
        let (at, down) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.any_down()));
        let near = room.with_max_y(room.top() + BAR_HEIGHT);
        self.visible = match down {
            // Or it would come under a drag on the target, or go with its own.
            true => self.visible,
            false => at.is_some_and(|at| near.contains(at)),
        };
        if !self.visible {
            self.held = None;
            return false;
        }
        let way = (room.width() - SIZE.x).max(1.0);
        let corner = Pos2::new(room.left() + self.part * way, room.top());
        let area = Area::new(Id::unique("grip"))
            .order(Order::Middle)
            .fixed_pos(corner);
        let grip = area.show(ctx, |ui| {
            let (rect, grip) = ui.allocate_exact_size(SIZE, Sense::click_and_drag());
            let p = Palette::of(ui);
            let (fill, colour) = match grip.hovered() || grip.dragged() {
                true => (p.hover, p.text),
                false => (p.panel, p.muted),
            };
            let corners = CornerRadius {
                sw: 9,
                se: 9,
                ..CornerRadius::ZERO
            };
            let painter = ui.painter();
            painter.add(SHADOW.as_shape(rect, corners));
            painter.rect_filled(rect, corners, fill);
            let font = FontId::new(ICON, FontFamily::Name(symbols::FAMILY.into()));
            let icon = symbols::OPENS_MENU;
            painter.text(rect.center(), Align2::CENTER_CENTER, icon, font, colour);
            grip
        });
        let grip = grip.inner;
        if grip.drag_started() {
            let from = ctx.input(|i| i.pointer.press_origin());
            self.held = from.map(|from| from.x - corner.x);
        }
        if let (Some(held), Some(at)) = (self.held, grip.interact_pointer_pos()) {
            self.part = ((at.x - held - room.left()) / way).clamp(0.0, 1.0);
        }
        if !grip.dragged() {
            self.held = None;
        }
        let clicked = grip.clicked();
        match grip.dragged() {
            true => drop(grip.on_hover_cursor(CursorIcon::Grabbing)),
            false => drop(grip.on_hover_text("Show the bar. Drag to move this handle")),
        }
        clicked
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::RectShape;
    use eframe::egui::{Event, PointerButton, RawInput, Shape};

    use super::super::{fonts, theme};
    use super::*;

    struct Window {
        ctx: Context,
        grip: Grip,
    }

    const ROOM: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(852.0, 500.0),
    };

    impl Window {
        fn new() -> Window {
            let ctx = Context::default();
            ctx.set_fonts(fonts::definitions());
            theme::apply(&ctx);
            let grip = Grip::at(0.5);
            Window { ctx, grip }
        }

        /// Returns whether the grip was clicked.
        fn frame(&mut self, event: Event) -> bool {
            self.draw(event).0
        }

        fn draw(&mut self, event: Event) -> (bool, Vec<RectShape>) {
            let input = RawInput {
                screen_rect: Some(ROOM),
                events: vec![event],
                ..Default::default()
            };
            let mut clicked = false;
            let mut output = self
                .ctx
                .run_ui(input, |ui| clicked = self.grip.show(ui.ctx(), ROOM));
            output.textures_delta.clear();
            let shapes = output.shapes.into_iter();
            let rects = shapes.filter_map(|s| match s.shape {
                Shape::Rect(rect) => Some(rect),
                _ => None,
            });
            (clicked, rects.collect())
        }

        fn go(&mut self, x: f32, y: f32) {
            // The first frame of an area only finds its size.
            for _ in 0..2 {
                self.frame(Event::PointerMoved(Pos2::new(x, y)));
            }
        }

        fn button(&mut self, x: f32, y: f32, pressed: bool) -> bool {
            self.frame(Event::PointerButton {
                pos: Pos2::new(x, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            })
        }

        fn covers(&self, x: f32) -> bool {
            let layer = self.ctx.layer_id_at(Pos2::new(x, 7.0));
            self.grip.visible && layer.is_some_and(|l| l.order == Order::Middle)
        }
    }

    #[test]
    fn it_comes_when_the_pointer_is_near_the_top() {
        let mut w = Window::new();
        w.go(100.0, 300.0);
        assert!(!w.covers(428.0));
        w.go(100.0, 30.0);
        assert!(w.covers(428.0), "in the middle at first");
        assert!(!w.covers(380.0));
        w.go(100.0, 300.0);
        assert!(!w.covers(428.0));
    }

    #[test]
    fn it_does_not_come_under_a_drag_on_the_target() {
        let mut w = Window::new();
        w.go(428.0, 300.0);
        w.button(428.0, 300.0, true);
        w.go(428.0, 7.0);
        assert!(!w.covers(428.0));
        w.button(428.0, 7.0, false);
        w.go(428.0, 8.0);
        assert!(w.covers(428.0));
    }

    #[test]
    fn a_shadow_sets_it_off_and_no_line() {
        let mut w = Window::new();
        w.go(100.0, 20.0);
        let (_, drawn) = w.draw(Event::PointerMoved(Pos2::new(100.0, 21.0)));
        assert!(drawn.iter().all(|r| r.stroke.is_empty()), "{drawn:?}");
        let [shadow, grip] = drawn.as_slice() else {
            panic!("{drawn:?}");
        };
        assert!(shadow.blur_width > 0.0 && grip.blur_width == 0.0);
        assert_eq!(grip.rect, Rect::from_min_size(Pos2::new(400.0, 0.0), SIZE));
    }

    #[test]
    fn a_click_asks_for_the_bar() {
        let mut w = Window::new();
        w.go(428.0, 7.0);
        assert!(!w.button(428.0, 7.0, true));
        assert!(w.button(428.0, 7.0, false));
        assert_eq!(w.grip.part(), 0.5);
    }

    #[test]
    fn a_drag_moves_it_and_does_not_ask_for_the_bar() {
        let mut w = Window::new();
        w.go(420.0, 7.0);
        w.button(420.0, 7.0, true);
        w.go(220.0, 7.0);
        assert_eq!(w.grip.part(), 0.25, "the way is 800 long");
        // Also when the pointer leaves the top, and not out of the room.
        w.go(840.0, 200.0);
        assert_eq!(w.grip.part(), 1.0);
        w.go(20.0, 200.0);
        assert_eq!(w.grip.part(), 0.0);
        w.go(120.0, 7.0);
        assert!(!w.button(120.0, 7.0, false));
        assert_eq!(w.grip.part(), 0.125);
        w.go(700.0, 7.0);
        assert_eq!(w.grip.part(), 0.125);
        assert!(w.covers(128.0));
    }
}
