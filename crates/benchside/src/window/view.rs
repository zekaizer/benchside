//! How large the picture is, and where it is when it is larger than its room.

use device::bars::Area;
use eframe::egui::emath::GUI_ROUNDING;
use eframe::egui::{Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// Pixels of the screen per pixel of the target.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    /// As large as the room allows.
    #[default]
    Fit,
    /// As small as it can be with nothing of the room left beside it.
    Fill,
    Half,
    Same,
    Double,
}

impl Size {
    fn factor(self) -> Option<f32> {
        match self {
            Size::Fit | Size::Fill => None,
            Size::Half => Some(0.5),
            Size::Same => Some(1.0),
            Size::Double => Some(2.0),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ratio {
    /// That of the target's screen. The device stretches it to the capture mode.
    #[default]
    Target,
    Captured,
}

/// The size of `area` of a `captured` frame as `ratio` wants it: in pixels of
/// the target's `source`, or of the frame if that is unknown.
pub fn proportions(area: Area, captured: Vec2, source: Option<Vec2>, ratio: Ratio) -> Vec2 {
    let size = Vec2::new(area.width as f32, area.height as f32);
    match (ratio, source) {
        (Ratio::Target, Some(source)) => size * source / captured,
        _ => size,
    }
}

/// This near to an edge of the room, in points, is the edge of the picture. At
/// most a quarter of the room.
const MARGIN: f32 = 40.0;

/// A picture in its room. If it is larger, the pointer decides what shows: near
/// an edge of the room is that edge of the picture.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    room: Rect,
    /// In points.
    size: Vec2,
    /// At [`Size::Same`].
    pixels: Vec2,
    pixels_per_point: f32,
    fits: bool,
}

impl Placed {
    /// `pixels`: from [`proportions`].
    pub fn new(room: Rect, pixels: Vec2, size: Size, pixels_per_point: f32) -> Placed {
        // egui rounds to this, so a room that ends with a pixel can seem to end
        // a little before.
        let room = room.expand(GUI_ROUNDING);
        // Between pixels, the picture would blend with what is beside it.
        let room = Rect::from_min_max(
            (room.min * pixels_per_point).ceil() / pixels_per_point,
            (room.max * pixels_per_point).floor() / pixels_per_point,
        );
        let points = match size.factor() {
            Some(f) => (pixels * f).round() / pixels_per_point,
            None => {
                let scales = room.size() / pixels;
                pixels
                    * match size {
                        Size::Fill => scales.max_elem(),
                        _ => scales.min_elem(),
                    }
            }
        };
        Placed {
            room,
            size: points,
            pixels,
            pixels_per_point,
            fits: size == Size::Fit,
        }
    }

    /// Where the whole picture is, also outside the room. `focus`: which part
    /// shows, from 0 at the left and top edge to 1 at the others.
    pub fn rect(&self, focus: Vec2) -> Rect {
        if self.fits {
            return Rect::from_center_size(self.room.center(), self.size);
        }
        let spare = self.room.size() - self.size;
        let before = Vec2::new(
            spare.x * if spare.x < 0.0 { focus.x } else { 0.5 },
            spare.y * if spare.y < 0.0 { focus.y } else { 0.5 },
        );
        // On a pixel boundary, or every pixel would blend with its neighbours.
        let min = ((self.room.min + before) * self.pixels_per_point).round();
        Rect::from_min_size(min / self.pixels_per_point, self.size)
    }

    /// The part of [`Placed::rect`] that is in the room.
    pub fn shown(&self, focus: Vec2) -> Rect {
        self.rect(focus).intersect(self.room)
    }

    pub fn contains(&self, at: Pos2) -> bool {
        self.room.contains(at)
    }

    /// The focus for a pointer at `at`.
    pub fn focus(&self, at: Pos2) -> Vec2 {
        let size = self.room.size();
        let margin = (size / 4.0).min(Vec2::splat(MARGIN));
        ((at - self.room.min - margin) / (size - 2.0 * margin)).clamp(Vec2::ZERO, Vec2::splat(1.0))
    }

    /// The focus after the target's pointer moved by `pixels` of its own.
    pub fn moved(&self, focus: Vec2, pixels: Vec2) -> Vec2 {
        (focus + pixels / self.pixels).clamp(Vec2::ZERO, Vec2::splat(1.0))
    }

    /// Whether every pixel of `area`, which is the whole picture, covers the
    /// same whole number of pixels on the screen.
    pub fn is_whole(&self, area: Area) -> bool {
        let frame = Vec2::new(area.width as f32, area.height as f32);
        let scale = self.size * self.pixels_per_point / frame;
        [scale.x, scale.y]
            .iter()
            .all(|s| s.round() >= 1.0 && (s - s.round()).abs() < 1e-3)
    }

    /// The room that leaves nothing beside the picture, at most `limit`.
    pub fn snug(&self, limit: Vec2) -> Vec2 {
        self.size.min(limit)
    }
}

/// `part` of `area`, as `shown` is of `whole`, in pixels of the frame: left,
/// top, width and height.
pub fn visible(area: Area, whole: Rect, shown: Rect) -> [f32; 4] {
    let scale = Vec2::new(area.width as f32, area.height as f32) / whole.size();
    let from = (shown.min - whole.min) * scale;
    let size = shown.size() * scale;
    [
        area.x as f32 + from.x,
        area.y as f32 + from.y,
        size.x,
        size.y,
    ]
}

/// Where `inner` is when `outer`, which contains it, is at `at`.
pub fn part(at: Rect, outer: Area, inner: Area) -> Rect {
    let scale = at.size() / Vec2::new(outer.width as f32, outer.height as f32);
    let offset = Vec2::new((inner.x - outer.x) as f32, (inner.y - outer.y) as f32);
    let size = Vec2::new(inner.width as f32, inner.height as f32);
    Rect::from_min_size(at.min + offset * scale, size * scale)
}

#[cfg(test)]
mod tests {
    use eframe::egui::emath::GuiRounding;

    use super::*;

    const MIDDLE: Vec2 = Vec2::splat(0.5);

    fn room(w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(w, h))
    }

    fn area(x: u32, width: u32) -> Area {
        Area {
            x,
            y: 0,
            width,
            height: 1080,
        }
    }

    #[test]
    fn a_picture_fills_the_room_without_distortion() {
        let fit = |r, w, h| Placed::new(r, Vec2::new(w, h), Size::Fit, 1.0).rect(MIDDLE);
        let wide = fit(room(1600.0, 500.0), 1600.0, 900.0);
        assert!((wide.aspect_ratio() - 16.0 / 9.0).abs() < 0.01);
        assert_eq!(wide.height(), 500.0);
        assert_eq!(wide.center(), room(1600.0, 500.0).center());
        let tall = fit(room(800.0, 900.0), 1600.0, 900.0);
        assert_eq!((tall.width(), tall.height()), (800.0, 450.0));
    }

    #[test]
    fn a_picture_that_fills_the_room_leaves_nothing_beside_it() {
        for (room, expected) in [
            (room(1600.0, 500.0), Vec2::new(1600.0, 900.0)),
            (room(800.0, 900.0), Vec2::new(1600.0, 900.0)),
            (room(1600.0, 900.0), Vec2::new(1600.0, 900.0)),
        ] {
            let p = Placed::new(room, Vec2::new(800.0, 450.0), Size::Fill, 1.0);
            for at in [room.min, room.center(), room.max] {
                let whole = p.rect(p.focus(at));
                assert_eq!(whole.size(), expected);
                assert!(whole.contains_rect(room), "{whole} in {room}");
            }
            assert_eq!(p.rect(p.focus(room.min)).min, room.min);
            assert_eq!(p.rect(p.focus(room.max)).max, room.max);
        }
    }

    #[test]
    fn at_a_fixed_size_pixels_match_the_screen() {
        // 1.25 screen pixels per point.
        let room = room(1001.0, 900.0);
        for (size, factor) in [(Size::Half, 0.5), (Size::Same, 1.0), (Size::Double, 2.0)] {
            let r = Placed::new(room, Vec2::new(1000.0, 500.0), size, 1.25).rect(MIDDLE);
            let pixels = r.size() * 1.25;
            assert!((pixels - Vec2::new(1000.0, 500.0) * factor).length() < 0.01);
            for edge in [r.min.x * 1.25, r.min.y * 1.25] {
                assert!(
                    (edge - edge.round()).abs() < 1e-3,
                    "{edge} is between pixels"
                );
            }
        }
    }

    #[test]
    fn a_room_as_large_as_the_picture_has_all_of_its_pixels() {
        let picture = Vec2::new(1920.0, 1080.0);
        for hundredths in 100..=400 {
            let scale = hundredths as f32 / 100.0;
            // 40 as below the bar.
            for top in [0.0, 40.0] {
                let min = Pos2::new(0.0, (top * scale).round());
                let room = Rect::from_min_size(min / scale, picture / scale);
                for room in [room, room.round_ui()] {
                    for size in [Size::Fit, Size::Fill, Size::Same] {
                        let placed = Placed::new(room, picture, size, scale);
                        let shown = placed.shown(MIDDLE);
                        let at = (shown.min * scale, shown.size() * scale);
                        let off = (at.0 - min).length().max((at.1 - picture).length());
                        assert!(off < 0.01, "{size:?} at {scale}: {at:?}");
                        assert!(placed.is_whole(area(0, 1920)), "{size:?} at {scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_stretched_picture_gets_the_ratio_of_the_target_back() {
        let frame = Vec2::new(1920.0, 1080.0);
        let target = Vec2::new(1600.0, 1200.0);
        let whole = |source, ratio| proportions(area(0, 1920), frame, source, ratio);
        assert_eq!(whole(Some(target), Ratio::Target), target);
        assert_eq!(whole(Some(target), Ratio::Captured), frame);
        assert_eq!(whole(None, Ratio::Target), frame);
        let half = proportions(area(480, 960), frame, Some(target), Ratio::Target);
        assert_eq!(half, Vec2::new(800.0, 1200.0));
    }

    #[test]
    fn a_larger_picture_shows_the_side_where_the_pointer_is() {
        let room = room(400.0, 600.0);
        let p = Placed::new(room, Vec2::new(1000.0, 500.0), Size::Same, 1.0);
        let left = p.rect(p.focus(room.left_center()));
        let right = p.rect(p.focus(room.right_center()));
        assert_eq!((left.left(), right.right()), (room.left(), room.right()));
        // It fits from top to bottom, so it stays in the middle.
        assert_eq!(left.center().y, room.center().y);
        assert_eq!(p.rect(p.focus(room.left_top())).center().y, left.center().y);
        assert_eq!(p.shown(MIDDLE).width(), room.width());
    }

    #[test]
    fn near_an_edge_of_the_room_is_the_edge_of_the_picture() {
        for (width, margin) in [(400.0, 40.0), (100.0, 25.0)] {
            let room = room(width, width);
            let p = Placed::new(room, Vec2::new(1000.0, 800.0), Size::Double, 1.0);
            let inner = room.shrink(margin);
            assert_eq!(p.rect(p.focus(inner.min)).min, room.min);
            assert_eq!(p.rect(p.focus(inner.max)).max, room.max);
            assert_eq!(p.rect(p.focus(room.center())).center(), room.center());
            let just_inside = p.rect(p.focus(inner.min + Vec2::splat(1.0)));
            assert!(just_inside.min.x < room.min.x && just_inside.min.y < room.min.y);
        }
    }

    #[test]
    fn steps_of_the_target_move_the_focus_to_its_edges() {
        let p = Placed::new(
            room(400.0, 300.0),
            Vec2::new(1000.0, 800.0),
            Size::Double,
            1.0,
        );
        assert_eq!(
            p.moved(MIDDLE, Vec2::new(250.0, -80.0)),
            Vec2::new(0.75, 0.4)
        );
        assert_eq!(p.moved(MIDDLE, Vec2::splat(9999.0)), Vec2::splat(1.0));
    }

    #[test]
    fn only_whole_steps_are_whole() {
        let whole = |pixels, size| {
            Placed::new(room(800.0, 600.0), pixels, size, 1.0).is_whole(area(0, 1920))
        };
        let frame = Vec2::new(1920.0, 1080.0);
        assert!(whole(frame, Size::Same) && whole(frame, Size::Double));
        assert!(!whole(frame, Size::Half) && !whole(frame, Size::Fit));
        assert!(!whole(Vec2::new(1600.0, 1200.0), Size::Double));
    }

    #[test]
    fn what_is_visible_is_found_in_the_frame() {
        let whole = Rect::from_min_size(Pos2::new(-100.0, 0.0), Vec2::new(1664.0, 1080.0) / 2.0);
        let shown = whole.intersect(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0)));
        assert_eq!(
            visible(area(128, 1664), whole, shown),
            [328.0, 0.0, 800.0, 800.0]
        );
    }

    #[test]
    fn the_picture_is_found_between_the_bars() {
        let shown = room(960.0, 540.0);
        let picture = part(shown, area(0, 1920), area(128, 1664));
        assert_eq!(picture.min, shown.min + Vec2::new(64.0, 0.0));
        assert_eq!(picture.size(), Vec2::new(832.0, 540.0));
        assert_eq!(part(shown, area(128, 1664), area(128, 1664)).min, shown.min);
    }
}
