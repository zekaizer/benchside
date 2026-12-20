//! Colours, text and sizes of `docs/branding.md` and `docs/design.md`.

use std::ops::RangeInclusive;

use eframe::egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Slider, Stroke,
    Style, TextStyle, Theme, Ui, Vec2, Visuals, emath::Numeric, style::HandleShape,
};

pub const BAR_HEIGHT: f32 = 40.0;
pub const BUTTON_HEIGHT: f32 = 28.0;
pub const PANEL_WIDTH: f32 = 280.0;
pub const PANEL_TITLE: f32 = 14.0;
pub const MENU_WIDTH: f32 = 220.0;
/// Between groups of controls.
pub const GROUP_GAP: f32 = 16.0;

pub struct Palette {
    /// Behind the picture and the messages.
    pub background: Color32,
    pub panel: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub ok: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub divider: Color32,
    /// The line between the title bar of the system and the bar. On Windows both
    /// are white.
    pub title_edge: Color32,
    /// The line around the picture, so that a white one does not blend into
    /// the window.
    pub video_edge: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub on_accent: Color32,
}

const LIGHT: Palette = Palette {
    background: Color32::from_rgb(0xF6, 0xF7, 0xF8),
    panel: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    text: Color32::from_rgb(0x1A, 0x1E, 0x21),
    muted: Color32::from_rgb(0x5A, 0x64, 0x6B),
    accent: Color32::from_rgb(0x64, 0x47, 0xC2),
    ok: Color32::from_rgb(0x1F, 0x7A, 0x3F),
    warning: Color32::from_rgb(0x8A, 0x5A, 0x00),
    error: Color32::from_rgb(0xB3, 0x32, 0x2B),
    divider: Color32::from_rgb(0xD5, 0xDA, 0xDD),
    title_edge: Color32::from_rgb(0xC3, 0xCA, 0xCF),
    video_edge: Color32::from_rgb(0x7C, 0x86, 0x8D),
    hover: Color32::from_rgb(0xEB, 0xEE, 0xF0),
    selected: Color32::from_rgb(0xEC, 0xE8, 0xF8),
    on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
};

const DARK: Palette = Palette {
    background: Color32::from_rgb(0x14, 0x17, 0x1A),
    panel: Color32::from_rgb(0x1D, 0x22, 0x26),
    text: Color32::from_rgb(0xE6, 0xE9, 0xEB),
    muted: Color32::from_rgb(0x9A, 0xA4, 0xAB),
    accent: Color32::from_rgb(0xA9, 0x9A, 0xF2),
    ok: Color32::from_rgb(0x5B, 0xBF, 0x7A),
    warning: Color32::from_rgb(0xE0, 0xA8, 0x3A),
    error: Color32::from_rgb(0xF0, 0x7A, 0x72),
    divider: Color32::from_rgb(0x34, 0x3B, 0x41),
    title_edge: Color32::from_rgb(0x48, 0x51, 0x58),
    video_edge: Color32::from_rgb(0x76, 0x81, 0x8A),
    hover: Color32::from_rgb(0x2A, 0x31, 0x36),
    selected: Color32::from_rgb(0x2F, 0x2B, 0x47),
    on_accent: Color32::from_rgb(0x14, 0x17, 0x1A),
};

impl Palette {
    /// For what is on a black picture, in both themes.
    pub const ON_BLACK: &Palette = &DARK;

    pub fn of(ui: &Ui) -> &'static Palette {
        match ui.visuals().dark_mode {
            true => &DARK,
            false => &LIGHT,
        }
    }
}

/// Light until [`Context::set_theme`] says otherwise.
pub fn apply(ctx: &Context) {
    ctx.set_visuals_of(Theme::Light, visuals(Visuals::light(), &LIGHT));
    ctx.set_visuals_of(Theme::Dark, visuals(Visuals::dark(), &DARK));
    ctx.all_styles_mut(measures);
    ctx.set_theme(Theme::Light);
}

fn visuals(mut v: Visuals, p: &Palette) -> Visuals {
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.divider);
    v.menu_corner_radius = CornerRadius::same(6);
    v.extreme_bg_color = p.background;
    v.faint_bg_color = p.background;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.error;
    v.handle_shape = HandleShape::Circle;
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    let w = &mut v.widgets;
    for (state, fill, text) in [
        (&mut w.noninteractive, p.panel, p.text),
        (&mut w.inactive, p.background, p.text),
        (&mut w.hovered, p.hover, p.text),
        (&mut w.active, p.selected, p.accent),
        (&mut w.open, p.selected, p.accent),
    ] {
        // The rails of sliders.
        state.bg_fill = p.divider;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, p.divider);
        state.fg_stroke = Stroke::new(1.0, text);
        state.corner_radius = CornerRadius::same(4);
        state.expansion = 0.0;
    }
    v
}

/// As wide as `width`, with the handle in the accent colour.
pub fn slider<N: Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: RangeInclusive<N>,
    width: f32,
) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = width;
        // The handle is 0.8 of this, and its edge is around it.
        ui.spacing_mut().interact_size.y = 18.0;
        let stroke = Stroke::new(2.0, Palette::of(ui).accent);
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered] {
            state.fg_stroke = stroke;
        }
        ui.add(Slider::new(value, range).show_value(false))
    })
    .inner
}

/// A box that is the accent colour when checked.
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let was_on = *on;
    mark(ui, was_on, text, |ui, text| ui.checkbox(on, text))
}

/// Like [`checkbox`], for one of several values.
pub fn radio<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> Response {
    let was_on = *current == value;
    mark(ui, was_on, text, |ui, text| {
        ui.radio_value(current, value, text)
    })
}

fn mark(
    ui: &mut Ui,
    on: bool,
    text: &str,
    add: impl FnOnce(&mut Ui, RichText) -> Response,
) -> Response {
    ui.scope(|ui| {
        let p = Palette::of(ui);
        let (fill, edge) = match on {
            true => (p.accent, p.accent),
            false => (p.background, p.video_edge),
        };
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            state.bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, edge);
            state.fg_stroke = Stroke::new(2.0, p.on_accent);
        }
        add(ui, RichText::new(text).color(p.text))
    })
    .inner
}

fn measures(style: &mut Style) {
    let pretendard = |size| FontId::new(size, FontFamily::Proportional);
    style.text_styles = [
        (TextStyle::Heading, pretendard(20.0)),
        (TextStyle::Body, pretendard(13.0)),
        (TextStyle::Button, pretendard(13.0)),
        (TextStyle::Small, pretendard(12.0)),
        (
            TextStyle::Monospace,
            FontId::new(12.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.interact_size.y = BUTTON_HEIGHT;
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 10.0;
    style.spacing.icon_spacing = 8.0;
    style.spacing.slider_rail_height = 4.0;
    style.spacing.menu_margin = Margin::same(8);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f64 {
        let part = |v: u8| {
            let v = f64::from(v) / 255.0;
            match v <= 0.03928 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            }
        };
        0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
    }

    /// As WCAG 2 defines it.
    fn contrast(a: Color32, b: Color32) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_is_readable_on_what_is_behind_it() {
        for (theme, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for (text, behind) in [
                (p.text, p.background),
                (p.text, p.panel),
                (p.text, p.hover),
                (p.muted, p.background),
                (p.muted, p.panel),
                (p.muted, p.hover),
                (p.accent, p.background),
                (p.accent, p.panel),
                (p.accent, p.selected),
                (p.ok, p.background),
                (p.ok, p.panel),
                (p.warning, p.background),
                (p.warning, p.panel),
                (p.error, p.background),
                (p.error, p.panel),
                (p.on_accent, p.accent),
            ] {
                let c = contrast(text, behind);
                assert!(c >= 5.0, "{theme}: {text:?} on {behind:?} has {c:.2}:1");
            }
        }
    }
}
