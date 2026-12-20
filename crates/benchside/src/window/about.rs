//! The card that names the program, its version and its licence.

use eframe::egui::{
    Align, Align2, Button, Color32, ColorImage, Context, Frame, Id, Image, Layout, Modal, RichText,
    TextureHandle, TextureOptions, Ui, Vec2,
};

use super::symbols::{self, symbol};
use super::theme::{BUTTON_HEIGHT, Palette};
use super::{NAME, icon};
use crate::BUILD;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const LICENSE: &str = env!("CARGO_PKG_LICENSE");
/// As in the file `LICENSE`.
const COPYRIGHT: &str = "2026 Luke Lee";

const WIDTH: f32 = 312.0;
const MARGIN: i8 = 24;
const ICON: f32 = 72.0;

#[derive(Default)]
pub struct About {
    open: Option<Card>,
}

struct Card {
    icon: TextureHandle,
    /// How copying the version went.
    copied: Option<Result<(), String>>,
}

impl About {
    pub fn open(&mut self, ctx: &Context) {
        let app = icon::app();
        let size = [app.width as usize, app.height as usize];
        let icon = ColorImage::from_rgba_unmultiplied(size, &app.rgba);
        let icon = halved(icon, (ICON * ctx.pixels_per_point()) as usize);
        self.open = Some(Card {
            icon: ctx.load_texture("app icon", icon, TextureOptions::LINEAR),
            copied: None,
        });
    }

    /// Over the window, and keeps keys and clicks from the target until it is
    /// closed. `copy` puts a text on the clipboard.
    pub fn show(&mut self, ctx: &Context, copy: impl FnOnce(String) -> Result<(), String>) {
        let Some(card) = &mut self.open else {
            return;
        };
        let frame = Frame::popup(&ctx.global_style())
            .corner_radius(8)
            .inner_margin(MARGIN);
        let modal = Modal::new(Id::unique("about"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(WIDTH);
                card.content(ui, copy)
            });
        if modal.inner || modal.should_close() {
            self.open = None;
        }
    }
}

impl Card {
    /// Returns whether it is to be closed.
    fn content(&mut self, ui: &mut Ui, copy: impl FnOnce(String) -> Result<(), String>) -> bool {
        let muted = Palette::of(ui).muted;
        ui.vertical_centered(|ui| {
            ui.add(Image::new(&self.icon).fit_to_exact_size(Vec2::splat(ICON)));
            ui.label(RichText::new(NAME).heading());
            ui.label(RichText::new("See and drive the machine on your bench.").color(muted));
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        let license = format!("{LICENSE}, © {COPYRIGHT}");
        let space = ui.spacing().clone();
        ui.spacing_mut().interact_size.y = 18.0;
        ui.spacing_mut().item_spacing.y = 4.0;
        for (name, value) in [
            ("Version", VERSION),
            ("Build", BUILD),
            ("License", &license),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).color(muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
            });
        }
        *ui.spacing_mut() = space;
        ui.add_space(8.0);
        let label = match self.copied {
            Some(Ok(())) => "Copied",
            Some(Err(_)) => "Not copied",
            None => "Copy version",
        };
        let button = ui.vertical_centered_justified(|ui| ui.button(label));
        let mut button = button.inner;
        if let Some(Err(why)) = &self.copied {
            button = button.on_hover_text(why);
        }
        if button.clicked() {
            self.copied = Some(copy(format!("{NAME} {VERSION} ({BUILD})")));
        }
        // In the margin, 8 from the corner of the card.
        let margin = f32::from(MARGIN);
        let corner = ui.max_rect().right_top() + Vec2::new(margin - 8.0, 8.0 - margin);
        let square = Vec2::splat(BUTTON_HEIGHT);
        let place = Align2::RIGHT_TOP.anchor_size(corner, square);
        let close = Button::new(symbol(symbols::CLOSE)).frame_when_inactive(false);
        let close = ui.place(place, close).on_hover_text("Close");
        close.clicked()
    }
}

/// Half as large until it is less than twice `wanted`: the GPU looks at four
/// pixels only, so more of them would leave jagged edges.
fn halved(mut image: ColorImage, wanted: usize) -> ColorImage {
    while image.width() >= 2 * wanted.max(1) {
        let [width, height] = image.resolution().map(|side| side / 2);
        let pixel = |x: usize, y: usize| image.pixels()[y * image.width() + x].to_array();
        let half = (0..width * height).flat_map(|i| {
            let (x, y) = (2 * (i % width), 2 * (i / width));
            let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| pixel(x + dx, y + dy));
            (0..4).map(move |c| (four.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8)
        });
        let half: Vec<u8> = half.collect();
        image = ColorImage::from_rgba_premultiplied([width, height], &half);
    }
    image
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Key, Modifiers, Order, PointerButton, Pos2, RawInput, Rect, Shape};

    use super::super::{fonts, theme};
    use super::*;

    const SCREEN: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(1280.0, 780.0),
    };

    struct Window {
        ctx: Context,
        about: About,
        copied: Vec<String>,
        answer: Result<(), String>,
    }

    impl Window {
        fn new() -> Window {
            let ctx = Context::default();
            ctx.set_fonts(fonts::definitions());
            theme::apply(&ctx);
            let mut w = Window {
                ctx,
                about: About::default(),
                copied: Vec::new(),
                answer: Ok(()),
            };
            w.about.open(&w.ctx);
            // The first frame only finds the size of the card.
            w.frame([]);
            w.frame([]);
            w
        }

        /// Returns the texts that were drawn and where.
        fn frame(&mut self, events: impl Into<Vec<Event>>) -> Vec<(String, Pos2)> {
            let input = RawInput {
                screen_rect: Some(SCREEN),
                events: events.into(),
                ..Default::default()
            };
            let (about, copied) = (&mut self.about, &mut self.copied);
            let answer = self.answer.clone();
            let mut output = self.ctx.run_ui(input, |ui| {
                about.show(ui.ctx(), |text| {
                    copied.push(text);
                    answer.clone()
                });
            });
            output.textures_delta.clear();
            let texts = output.shapes.iter().filter_map(|s| match &s.shape {
                Shape::Text(t) => Some((t.galley.text().into(), t.visual_bounding_rect().center())),
                _ => None,
            });
            texts.collect()
        }

        fn click(&mut self, at: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame([Event::PointerMoved(at)]);
            self.frame([button(true)]);
            self.frame([button(false)]);
        }

        #[track_caller]
        fn find(&mut self, text: &str) -> Pos2 {
            let texts = self.frame([]);
            let found = texts.iter().find(|(t, _)| t == text);
            found
                .unwrap_or_else(|| panic!("no {text:?} in {texts:?}"))
                .1
        }
    }

    #[test]
    fn it_names_the_version_the_build_and_the_licence() {
        let mut w = Window::new();
        for text in [NAME, VERSION, BUILD, "MIT, © 2026 Luke Lee"] {
            w.find(text);
        }
        let file = include_str!("../../../../LICENSE");
        assert!(file.contains(&format!("Copyright (c) {COPYRIGHT}")));
    }

    #[test]
    fn it_is_closed_with_its_button_with_esc_and_with_a_click_beside_it() {
        let mut w = Window::new();
        let close = w.find(symbols::CLOSE);
        w.click(close);
        assert!(w.about.open.is_none(), "the button");

        let mut w = Window::new();
        w.frame([Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(w.about.open.is_none(), "Esc");

        let mut w = Window::new();
        let name = w.find(NAME);
        w.click(name);
        assert!(w.about.open.is_some(), "a click on it");
        w.click(Pos2::new(40.0, 700.0));
        assert!(w.about.open.is_none(), "a click beside it");
    }

    #[test]
    fn the_whole_window_is_covered_so_that_the_target_gets_nothing() {
        let w = Window::new();
        for at in [Pos2::new(5.0, 5.0), Pos2::new(1200.0, 700.0)] {
            let layer = w.ctx.layer_id_at(at);
            assert!(layer.is_some_and(|l| l.order != Order::Background), "{at}");
        }
    }

    #[test]
    fn the_version_is_copied_and_the_button_says_how_that_went() {
        let mut w = Window::new();
        let copy = w.find("Copy version");
        w.click(copy);
        assert_eq!(w.copied, [format!("Benchside {VERSION} ({BUILD})")]);
        w.find("Copied");
        w.answer = Err("no clipboard".into());
        w.click(copy);
        w.find("Not copied");
    }

    #[test]
    fn the_icon_is_halved_to_less_than_twice_its_size() {
        let image = |side| ColorImage::filled([side, side], Color32::WHITE);
        for (side, wanted, got) in [
            (256, 72, 128),
            (256, 90, 128),
            (512, 72, 128),
            (256, 144, 256),
        ] {
            assert_eq!(
                halved(image(side), wanted).resolution(),
                [got, got],
                "{side} {wanted}"
            );
        }
        let mut corner = ColorImage::filled([2, 2], Color32::TRANSPARENT);
        corner.pixels_mut()[3] = Color32::WHITE;
        assert_eq!(halved(corner, 1).pixels(), [Color32::from_white_alpha(63)]);
    }
}
