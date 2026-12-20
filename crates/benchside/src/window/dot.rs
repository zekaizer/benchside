//! The pointer while it moves the target's: a dot. The target's own pointer is
//! in the picture, a little behind, and a second arrow beside it would confuse.

use eframe::egui::{self, Context, CustomCursorImage};

/// In points.
const DIAMETER: f32 = 6.0;
/// The line around it, in points.
const EDGE: f32 = 1.0;
/// The colour of text in `docs/branding.md`.
const DARK: [u8; 3] = [0x1A, 0x1E, 0x21];

#[derive(Default)]
pub struct Dot {
    /// With the pixels per point it was drawn for. The same image again is not
    /// given to the OS again.
    drawn: Option<(f32, CustomCursorImage)>,
}

impl Dot {
    /// Show the dot, or the pointer that egui wants. For every frame: egui
    /// keeps the one of the frame before.
    pub fn show(&mut self, ctx: &Context, on: bool) {
        let image = on.then(|| {
            // macOS takes the size of the image in points.
            let scale = match cfg!(target_os = "macos") {
                true => 1.0,
                false => ctx.pixels_per_point(),
            };
            match &self.drawn {
                Some((of, image)) if *of == scale => image.clone(),
                _ => self.drawn.insert((scale, draw(scale))).1.clone(),
            }
        });
        ctx.set_cursor_image(image);
    }
}

/// Light with a dark edge, to be seen on everything.
fn draw(scale: f32) -> CustomCursorImage {
    // Whole pixels around one in the middle, or the edge would be blurred.
    let light = (DIAMETER / 2.0 * scale).floor() + 0.5;
    let whole = light + (EDGE * scale).round().max(1.0);
    let middle = whole as u16;
    let width = 2 * middle + 1;
    // How much of the pixel `away` from the middle a circle covers.
    let covers = |radius: f32, away: f32| (radius + 0.5 - away).clamp(0.0, 1.0);
    let pixel = |i: u32| {
        let off = |at: u32| at as f32 - f32::from(middle);
        let away = off(i % u32::from(width)).hypot(off(i / u32::from(width)));
        let part = covers(light, away);
        let [r, g, b] = DARK.map(|c| egui::lerp(f32::from(c)..=255.0, part).round() as u8);
        [r, g, b, (covers(whole, away) * 255.0).round() as u8]
    };
    CustomCursorImage {
        rgba: (0..u32::from(width).pow(2)).flat_map(pixel).collect(),
        size: [width; 2],
        hotspot: [middle; 2],
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn frame(dot: &mut Dot, ctx: &Context, on: bool) -> Option<CustomCursorImage> {
        let mut out = ctx.run_ui(Default::default(), |ui| dot.show(ui.ctx(), on));
        out.textures_delta.clear();
        out.platform_output.cursor_image
    }

    #[test]
    fn the_dot_is_there_only_while_it_is_wanted() {
        let (mut dot, ctx) = (Dot::default(), Context::default());
        assert!(frame(&mut dot, &ctx, false).is_none());
        let first = frame(&mut dot, &ctx, true).expect("a dot");
        let second = frame(&mut dot, &ctx, true).expect("a dot");
        assert!(Arc::ptr_eq(&first.rgba, &second.rgba), "drawn once");
        assert!(frame(&mut dot, &ctx, false).is_none());
    }

    #[test]
    fn the_dot_is_light_with_a_dark_edge_around_the_place_it_points_at() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let dot = draw(scale);
            let [width, height] = dot.size.map(usize::from);
            assert_eq!(dot.rgba.len(), width * height * 4);
            let [x, y] = dot.hotspot.map(usize::from);
            assert_eq!((2 * x + 1, 2 * y + 1), (width, height), "in the middle");
            let at = |x: usize| <[u8; 4]>::try_from(&dot.rgba[(y * width + x) * 4..][..4]).unwrap();
            let row: Vec<[u8; 4]> = (0..width).map(at).collect();
            assert_eq!(row[x], [255; 4], "{scale}: {row:?}");
            let dark = |p: &&[u8; 4]| p[0] < 100 && p[3] > 150;
            assert!(row[..x].iter().find(dark).is_some(), "{scale}: {row:?}");
            assert_eq!(dot.rgba[3], 0, "the corner");
            let light = row.iter().filter(|p| p[0] > 200 && p[3] == 255).count() as f32;
            assert!(
                (light / scale - DIAMETER).abs() <= 1.5,
                "{scale}: {light} wide"
            );
        }
    }
}
