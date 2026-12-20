//! Embedded UI font: Pretendard 1.3.9 Regular (SIL OFL 1.1, see
//! `assets/fonts/Pretendard-OFL.txt`), unmodified. It draws Hangul, which
//! egui's default fonts lack, and its Latin is close to the macOS system font.
//! Monospace text is drawn with Hack, the one of those fonts that is kept.
//! The icons are a subset of Tabler Icons (MIT, see
//! `assets/fonts/Tabler-Icons-MIT.txt`).

use eframe::egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use epaint_default_fonts::HACK_REGULAR;
use std::sync::Arc;

use super::symbols;

const PRETENDARD: &[u8] = include_bytes!("../../../../assets/fonts/Pretendard-Regular.otf");
const SYMBOLS: &[u8] = include_bytes!("../../../../assets/fonts/tabler-icons-subset.ttf");

/// Pretendard for proportional text; Hack for monospace text, with Pretendard
/// for what it lacks. The icons have a family of their own.
pub fn definitions() -> FontDefinitions {
    let mut d = FontDefinitions::empty();
    for (name, font) in [("Pretendard", PRETENDARD), ("Hack", HACK_REGULAR)] {
        d.font_data
            .insert(name.into(), Arc::new(FontData::from_static(font)));
    }
    d.families
        .insert(FontFamily::Proportional, vec!["Pretendard".into()]);
    d.families.insert(
        FontFamily::Monospace,
        vec!["Hack".into(), "Pretendard".into()],
    );
    let family = symbols::FAMILY;
    // Level with the capitals of Pretendard in the same line.
    let level = FontTweak {
        y_offset_factor: 0.05,
        ..Default::default()
    };
    d.font_data.insert(
        family.into(),
        Arc::new(FontData::from_static(SYMBOLS).tweak(level)),
    );
    d.families
        .insert(FontFamily::Name(family.into()), vec![family.into()]);
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, Context, FontId, Shape};

    use super::super::theme;

    fn draws(family: FontFamily, s: &str) -> bool {
        let ctx = Context::default();
        ctx.set_fonts(definitions());
        ctx.run_pass(Default::default(), |_| {})
            .textures_delta
            .clear();
        ctx.fonts_mut(|f| f.has_glyphs(&FontId::new(14.0, family), s))
    }

    #[test]
    fn hangul_is_drawn_in_both_families() {
        // Any of the 11,172 syllables can arrive from the OS or the target.
        let s = "가똠힣 스피커 카메라";
        assert!(draws(FontFamily::Proportional, s));
        assert!(draws(FontFamily::Monospace, s));
    }

    const ALL: [&str; 22] = [
        symbols::KEYBOARD,
        symbols::KEYBOARD_OFF,
        symbols::MOUSE,
        symbols::MOUSE_OFF,
        symbols::STEPS,
        symbols::LOCKED,
        symbols::SOUND,
        symbols::SOUND_LOW,
        symbols::SOUND_OFF,
        symbols::VIEW,
        symbols::FILL,
        symbols::HALF,
        symbols::SAME,
        symbols::DOUBLE,
        symbols::COPY,
        symbols::SAVE,
        symbols::MORE,
        symbols::FULLSCREEN,
        symbols::EXIT_FULLSCREEN,
        symbols::OPENS_MENU,
        symbols::CLOSE,
        symbols::PANEL,
    ];

    #[test]
    fn every_icon_is_in_the_font() {
        let family = || FontFamily::Name(symbols::FAMILY.into());
        for code in ALL {
            assert!(draws(family(), code), "{}", code.escape_unicode());
        }
    }

    #[test]
    fn every_icon_is_in_the_middle_of_its_square() {
        let ctx = Context::default();
        ctx.set_fonts(definitions());
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        for code in ALL {
            let font = FontId::new(symbols::SIZE, FontFamily::Name(symbols::FAMILY.into()));
            let icon = ctx.fonts_mut(|f| f.layout_no_wrap(code.into(), font, Color32::BLACK));
            assert_eq!(icon.rect.width(), symbols::SIZE);
            let off = icon.mesh_bounds.center().x - icon.rect.center().x;
            // The sound with fewer waves is 1.5 off: its speaker stays in place.
            assert!(off.abs() < 2.0, "{} is {off} off", code.escape_unicode());
        }
    }

    /// The middle of the ink of an icon and of a capital in one button.
    fn middles_in_a_button(pixels_per_point: f32) -> Vec<f32> {
        let ctx = Context::default();
        ctx.set_fonts(definitions());
        theme::apply(&ctx);
        ctx.set_pixels_per_point(pixels_per_point);
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let _ = ui.button((symbols::symbol(symbols::FULLSCREEN), "H"));
        });
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.pos.y + t.galley.mesh_bounds.center().y),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn icons_are_level_with_the_capitals_beside_them() {
        let apart = [1.0, 1.25, 1.5, 2.0].map(|scale| {
            let [icon, capital] = middles_in_a_button(scale)[..] else {
                panic!("not an icon and a name");
            };
            (icon - capital) * scale
        });
        assert!(
            apart.iter().all(|pixels| pixels.abs() <= 1.0),
            "{apart:?} pixels apart"
        );
    }

    #[test]
    fn only_fonts_that_are_used_are_built_in() {
        let d = definitions();
        let names: Vec<_> = d.font_data.keys().map(String::as_str).collect();
        assert_eq!(names, ["Hack", "Pretendard", symbols::FAMILY]);
    }

    #[test]
    fn pretendard_leads_proportional_and_backs_monospace() {
        let d = definitions();
        assert_eq!(d.families[&FontFamily::Proportional][0], "Pretendard");
        assert_eq!(d.families[&FontFamily::Monospace], ["Hack", "Pretendard"]);
    }
}
