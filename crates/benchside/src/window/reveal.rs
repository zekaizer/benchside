//! The bar where it is over the picture: out of sight until the pointer asks for it.

use std::time::{Duration, Instant};

use eframe::egui::{Pos2, Rect};

/// How long the pointer has to rest at the edge. The target uses that edge
/// too, so passing it must not be enough.
pub const REST: Duration = Duration::from_millis(500);

/// How long something is said over the picture.
const TOLD: Duration = Duration::from_secs(4);

/// What the pointer does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pointer {
    /// At the top edge of the window, with no button held.
    AtEdge,
    /// Over the bar, if that is shown.
    OverBar,
    Elsewhere,
}

#[derive(Default)]
pub struct Reveal {
    shown: bool,
    /// When the pointer came to the edge.
    since: Option<Instant>,
}

impl Reveal {
    /// Show the bar until the pointer is no longer over it.
    pub fn open(&mut self) {
        self.shown = true;
    }

    /// Whether to show the bar. `held`: it is in use even without the pointer.
    pub fn update(&mut self, pointer: Pointer, held: bool, now: Instant) -> bool {
        self.shown = match pointer {
            _ if held => true,
            Pointer::AtEdge => self.shown || now - *self.since.get_or_insert(now) >= REST,
            Pointer::OverBar => self.shown,
            Pointer::Elsewhere => false,
        };
        if pointer != Pointer::AtEdge {
            self.since = None;
        }
        self.shown
    }
}

/// Where the pointer was last, for a system that does not stop it at the top of a
/// window in fullscreen. On a Mac the place of the menu bar is above that.
#[derive(Default)]
pub struct Trail {
    last: Option<Pos2>,
}

impl Trail {
    /// Whether the pointer left `window` at its top. To be asked for every frame.
    /// `at`: where it is in the window.
    pub fn left_at_top(&mut self, at: Option<Pos2>, window: Rect) -> bool {
        if at.is_some() {
            self.last = at;
            return false;
        }
        self.last.is_some_and(|last| {
            let others = [
                last.x - window.left(),
                window.right() - last.x,
                window.bottom() - last.y,
            ];
            others.iter().all(|far| last.y - window.top() < *far)
        })
    }
}

/// What is said once when something starts, and not for as long as it lasts.
#[derive(Default)]
pub struct Brief {
    /// When it started.
    since: Option<Instant>,
}

impl Brief {
    /// How much longer to say it. To be asked for every frame. `on`: it lasts.
    pub fn left(&mut self, on: bool, now: Instant) -> Option<Duration> {
        if !on {
            self.since = None;
            return None;
        }
        let shown = now - *self.since.get_or_insert(now);
        TOLD.checked_sub(shown).filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::Pointer::{AtEdge, Elsewhere, OverBar};
    use super::*;
    use eframe::egui::{pos2, vec2};

    #[test]
    fn the_bar_comes_when_the_pointer_rests_at_the_edge() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut r = Reveal::default();
        assert!(!r.update(AtEdge, false, t));
        assert!(!r.update(AtEdge, false, t + ms(499)));
        assert!(r.update(AtEdge, false, t + ms(500)));
    }

    #[test]
    fn passing_the_edge_is_not_enough() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut r = Reveal::default();
        r.update(AtEdge, false, t);
        assert!(
            !r.update(OverBar, false, t + ms(300)),
            "it is not there yet"
        );
        assert!(!r.update(AtEdge, false, t + ms(600)));
        assert!(r.update(AtEdge, false, t + ms(1100)));
    }

    #[test]
    fn a_bar_that_was_opened_stays_while_the_pointer_is_over_it() {
        let t = Instant::now();
        let mut r = Reveal::default();
        assert!(!r.update(OverBar, false, t));
        r.open();
        assert!(r.update(OverBar, false, t));
        assert!(!r.update(Elsewhere, false, t));
    }

    #[test]
    fn a_pointer_that_leaves_at_the_top_is_still_known() {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 950.0));
        let left = |last: Pos2| {
            let mut trail = Trail::default();
            assert!(!trail.left_at_top(None, window), "it was never here");
            assert!(!trail.left_at_top(Some(last), window), "it is here");
            trail.left_at_top(None, window)
        };
        assert!(left(pos2(700.0, 1.0)));
        assert!(
            left(pos2(700.0, 90.0)),
            "a fast one was last seen further down"
        );
        assert!(left(pos2(60.0, 20.0)));
        for elsewhere in [pos2(5.0, 400.0), pos2(1490.0, 60.0), pos2(700.0, 940.0)] {
            assert!(!left(elsewhere), "{elsewhere}");
        }
    }

    #[test]
    fn what_starts_is_said_for_a_while() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let mut hint = Brief::default();
        assert_eq!(hint.left(false, t), None);
        assert_eq!(hint.left(true, t + s(1)), Some(s(4)));
        assert_eq!(hint.left(true, t + s(4)), Some(s(1)));
        assert_eq!(hint.left(true, t + s(5)), None);
        assert_eq!(hint.left(true, t + s(9)), None);
        hint.left(false, t + s(10));
        assert_eq!(hint.left(true, t + s(11)), Some(s(4)), "every time");
    }

    #[test]
    fn the_bar_goes_when_it_is_no_longer_used() {
        let t = Instant::now();
        let mut r = Reveal::default();
        assert!(r.update(Elsewhere, true, t));
        assert!(r.update(OverBar, false, t));
        assert!(r.update(AtEdge, false, t));
        assert!(!r.update(Elsewhere, false, t));
        assert!(!r.update(OverBar, false, t));
    }
}
