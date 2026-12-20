//! Where the window is on the screens, and how large.

use eframe::CreationContext;
use eframe::egui::{Pos2, Rect, Vec2};

use super::kept::Spot;

/// A screen without what the system keeps for itself, like a taskbar. In pixels
/// of the whole desktop.
struct Room {
    area: Rect,
    /// Pixels per point.
    scale: f32,
}

/// What the system puts around a window, in pixels.
struct Edges {
    top: f32,
    /// At the left, the right and the bottom. Windows counts it as a part of the
    /// window but does not draw it, so it may be outside of the screen.
    side: f32,
}

/// The corner and the size without its edges, both in pixels, of a window that is
/// wanted `at` a corner with a `size` in points: all of it in the room that its
/// middle is nearest to. `None` without a room.
fn fitted(at: Pos2, size: Vec2, edges: &Edges, rooms: &[Room]) -> Option<(Pos2, Vec2)> {
    let away = |room: &Room| {
        let middle = at + size * room.scale / 2.0;
        room.area.distance_to_pos(middle)
    };
    let room = rooms.iter().min_by(|a, b| away(a).total_cmp(&away(b)))?;
    let around = Vec2::new(2.0 * edges.side, edges.top + edges.side);
    let mut area = room.area.expand2(Vec2::new(edges.side, 0.0));
    area.max.y += edges.side;
    let whole = (size * room.scale + around).min(area.size());
    Some((at.clamp(area.min, area.max - whole), whole - around))
}

/// Bring the new window, which is not shown yet, to where `kept` says, or into
/// its screen if that is no place.
pub fn settle(cc: &CreationContext<'_>, kept: &Spot) {
    let Some(window) = cc.winit_window() else {
        return;
    };
    // Wayland does not tell, and places windows by itself.
    let Ok(mut corner) = window.outer_position() else {
        return;
    };
    let (outer, mut inner) = (window.outer_size(), window.inner_size());
    let side = outer.width.saturating_sub(inner.width) as f32 / 2.0;
    let edges = Edges {
        top: outer.height.saturating_sub(inner.height) as f32 - side,
        side,
    };
    let rooms: Vec<Room> = window
        .available_monitors()
        .map(|m| {
            let (at, size) = (m.position(), m.size());
            let screen = Rect::from_min_size(
                Pos2::new(at.x as f32, at.y as f32),
                Vec2::new(size.width as f32, size.height as f32),
            );
            Room {
                area: without_taskbar(screen),
                scale: m.scale_factor() as f32,
            }
        })
        .collect();
    let (x, y) = kept.at.unwrap_or((corner.x, corner.y));
    let size = Vec2::new(kept.size.0.into(), kept.size.1.into());
    let Some((at, size)) = fitted(Pos2::new(x as f32, y as f32), size, &edges, &rooms) else {
        return;
    };
    let now = (corner.x, corner.y);
    (corner.x, corner.y) = (at.x.round() as i32, at.y.round() as i32);
    // Where nothing is to be changed, the system goes on to choose the place.
    if kept.at.is_some() || now != (corner.x, corner.y) {
        window.set_outer_position(corner);
    }
    (inner.width, inner.height) = (size.x.round() as u32, size.y.round() as u32);
    if inner != window.inner_size() {
        let _ = window.request_inner_size(inner);
    }
}

#[cfg(not(windows))]
fn without_taskbar(screen: Rect) -> Rect {
    screen
}

#[cfg(windows)]
fn without_taskbar(screen: Rect) -> Rect {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };

    let middle = screen.center();
    let middle = POINT {
        x: middle.x as i32,
        y: middle.y as i32,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is valid and says how large it is.
    let known = unsafe {
        let monitor = MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info)
    };
    if known == 0 {
        return screen;
    }
    let r = info.rcWork;
    Rect::from_min_max(
        Pos2::new(r.left as f32, r.top as f32),
        Pos2::new(r.right as f32, r.bottom as f32),
    )
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2};

    use super::*;

    const EDGES: Edges = Edges {
        top: 40.0,
        side: 10.0,
    };

    /// 1920x1080 at 125% with a taskbar of 50, and to the right of it a larger one.
    fn rooms() -> [Room; 2] {
        let left = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1030.0));
        let right = Rect::from_min_size(pos2(1920.0, -200.0), vec2(2560.0, 1390.0));
        [(left, 1.25), (right, 1.0)].map(|(area, scale)| Room { area, scale })
    }

    fn fit(at: Pos2, size: Vec2) -> (Pos2, Vec2) {
        fitted(at, size, &EDGES, &rooms()).unwrap()
    }

    #[test]
    fn a_window_that_fits_stays_where_it_is() {
        let (at, size) = (pos2(100.0, 50.0), vec2(800.0, 600.0));
        assert_eq!(fit(at, size), (at, vec2(1000.0, 750.0)));
        let at = pos2(2500.0, -150.0);
        assert_eq!(fit(at, size), (at, size));
    }

    #[test]
    fn a_window_that_reaches_below_its_screen_is_moved_up() {
        // As the first start on such a screen: 975 and the edges, from 80 on.
        let (at, size) = fit(pos2(80.0, 80.0), vec2(1280.0, 780.0));
        assert_eq!(size, vec2(1600.0, 975.0));
        assert_eq!(at, pos2(80.0, 1030.0 - 975.0 - 40.0));
    }

    #[test]
    fn a_window_that_is_too_large_gets_the_size_of_its_screen() {
        let (at, size) = fit(pos2(0.0, 0.0), vec2(2000.0, 2000.0));
        assert_eq!((at, size), (pos2(-10.0, 0.0), vec2(1920.0, 990.0)));
    }

    #[test]
    fn the_part_that_is_not_drawn_may_be_outside() {
        let at = pos2(-10.0, 0.0);
        assert_eq!(fit(at, vec2(800.0, 600.0)).0, at);
    }

    #[test]
    fn a_window_of_a_screen_that_is_gone_comes_to_the_nearest() {
        let (at, size) = fit(pos2(6000.0, 300.0), vec2(800.0, 600.0));
        assert_eq!(size, vec2(800.0, 600.0));
        assert_eq!(at, pos2(4480.0 - 800.0 - 10.0, 300.0));
        assert!(fitted(at, size, &EDGES, &[]).is_none());
    }
}
