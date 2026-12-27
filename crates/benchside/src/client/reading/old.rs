//! Tells which of the texts that were found are new since a wait began, also after they
//! scrolled, or something covered them for a while.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ipc::Region;
use ocr::{Area, Piece, RgbImage};

use super::frames::frames;
use super::{Found, area_of};

/// The texts that were there when a wait began.
pub struct Old {
    /// The last picture.
    last: Rc<Scene>,
    texts: Vec<Text>,
    /// Where a picture was not like the one before it.
    changed: Vec<Area>,
}

/// A picture of the target.
struct Scene {
    picture: RgbImage,
    lines: Vec<Piece>,
    frames: Vec<Area>,
    /// Those of them that came over something since the wait began.
    over: Vec<Area>,
}

struct Text {
    /// Where it was the last time that it was found, in this picture.
    found: Found,
    scene: Rc<Scene>,
    /// Where its line begins.
    left: u32,
    /// Where it has to be now, from the upper edge.
    y: i64,
}

impl Old {
    /// All that was `found` in the first picture is old. `lines`: all that was read.
    pub fn new(picture: RgbImage, lines: Vec<Piece>, found: Vec<Found>) -> Old {
        let last = Rc::new(Scene::new(picture, lines));
        Old {
            texts: found.into_iter().map(|f| Text::new(f, &last)).collect(),
            last,
            changed: vec![],
        }
    }

    /// Those that are in the last picture.
    pub fn seen(self) -> Vec<Found> {
        let seen = self.texts.into_iter();
        let seen = seen.filter(|t| Rc::ptr_eq(&t.scene, &self.last));
        seen.map(|t| t.found).collect()
    }

    /// What of `found` is new in the next picture. `changed`: where that is not like the last.
    pub fn look(
        &mut self,
        picture: RgbImage,
        lines: Vec<Piece>,
        found: Vec<Found>,
        changed: &[Region],
    ) -> Vec<Found> {
        let mut now = Scene::new(picture, lines);
        if now.picture.dimensions() != self.last.picture.dimensions() {
            self.texts.clear();
        }
        let is_over = |frame: &&Area| {
            self.last.over.iter().any(|over| is_same(frame, over)) || self.last.lacks(frame)
        };
        now.over = now.frames.iter().filter(is_over).copied().collect();
        let mut moves = BTreeMap::new();
        for text in &mut self.texts {
            let up = || scrolled(&text.scene, &now, text.left);
            let up = moves
                .entry((Rc::as_ptr(&text.scene), text.left))
                .or_insert_with(up);
            text.y = i64::from(text.found.region.y) - *up;
        }
        for new in changed.iter().map(area_of) {
            let last = (new.right() - 1, new.bottom() - 1);
            let mut known = self.changed.iter();
            if !known.any(|c| c.holds((new.x, new.y)) && c.holds(last)) {
                self.changed.push(new);
            }
        }
        // Where nothing has changed it was missed before, or is read at a bit another place.
        let has_changed = |f: &Found| {
            let place = area_of(&f.region);
            self.changed.iter().any(|c| c.touches(&place))
        };
        let is_old = |f: &Found| !has_changed(f) || self.texts.iter().any(|t| t.is_at(&f.region));
        let (old, new): (Vec<Found>, Vec<Found>) = found.into_iter().partition(is_old);
        self.texts.retain(|t| {
            !old.iter().any(|f| t.is_at(&f.region))
                && (t.is_shown_by(&now) || t.is_covered_in(&now))
        });
        self.last = Rc::new(now);
        self.texts
            .extend(old.into_iter().map(|f| Text::new(f, &self.last)));
        new
    }
}

/// Whether they have the same edges, as exactly as these are found.
fn is_same(a: &Area, b: &Area) -> bool {
    let edges = |a: &Area| [a.x, a.y, a.right(), a.bottom()];
    let mut pairs = edges(a).into_iter().zip(edges(b));
    pairs.all(|(a, b)| a.abs_diff(b) <= 8)
}

impl Scene {
    fn new(picture: RgbImage, lines: Vec<Piece>) -> Scene {
        Scene {
            frames: frames(&picture),
            picture,
            lines,
            over: vec![],
        }
    }

    /// Whether `frame` of a later picture is not in this one, and so covers a part of it.
    /// What fills nearly all of the picture is not over it but instead of it.
    fn lacks(&self, frame: &Area) -> bool {
        let (width, height) = self.picture.dimensions();
        frame.width * frame.height < width * height / 10 * 9
            && !self.frames.iter().any(|f| is_same(f, frame))
    }
}

impl Text {
    fn new(found: Found, scene: &Rc<Scene>) -> Text {
        let region = area_of(&found.region);
        let begin = (region.x, region.middle().1);
        let line = scene.lines.iter().find(|l| l.area.holds(begin));
        Text {
            left: line.map_or(region.x, |l| l.area.x),
            y: region.y.into(),
            scene: scene.clone(),
            found,
        }
    }

    /// Whether `other` is a text at its place: it is read a bit differently each time.
    fn is_at(&self, other: &Region) -> bool {
        let Region {
            x, width, height, ..
        } = self.found.region;
        let apart = |a: i64, b: i64, size: u32| (a - b).abs() * 2 < size.into();
        apart(x.into(), other.x.into(), width.min(other.width))
            && apart(self.y, other.y.into(), height.min(other.height))
    }

    /// Whether most of it looks as it did, whatever was read there: a pointer can be over
    /// a part of it.
    fn is_shown_by(&self, now: &Scene) -> bool {
        let Region {
            x,
            y,
            width,
            height,
        } = self.found.region;
        let (was, now) = (&self.scene.picture, &now.picture);
        let Some(top) = u32::try_from(self.y)
            .ok()
            .filter(|y| y + height <= now.height())
        else {
            return false;
        };
        let same = |x: &u32| {
            (0..height).all(|down| {
                let (a, b) = (
                    was.get_pixel(*x, y + down).0,
                    now.get_pixel(*x, top + down).0,
                );
                a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= ocr::ALIKE)
            })
        };
        (x..x + width).filter(same).count() * 3 >= width as usize * 2
    }

    /// Whether something has come over it, or over a part of it, since it was found.
    fn is_covered_in(&self, now: &Scene) -> bool {
        let Ok(y) = u32::try_from(self.y) else {
            return false;
        };
        let place = ocr::Area {
            y,
            ..area_of(&self.found.region)
        };
        let mut over = now.frames.iter().filter(|frame| frame.touches(&place));
        over.any(|frame| self.scene.lacks(frame))
    }
}

/// Fewer lines at the same distance as before can be so by chance.
const ENOUGH: usize = 3;

/// How far the text of a window may have moved.
#[derive(Clone, Copy)]
struct Move {
    /// In pixels; less than 0 is down.
    up: i64,
    /// The lines that are where they were before it.
    agree: usize,
    /// Those that have come between or in the place of others.
    against: usize,
}

/// The lines of one window: their middles and heights, from the top to the bottom.
type Lines = Vec<(i64, i64, String)>;

/// Whether nothing but digits is different.
fn only_counts(a: &str, b: &str) -> bool {
    let rest = |text: &str| text.replace(|c: char| c.is_ascii_digit(), "");
    rest(a) == rest(b)
}

/// How far the lines that begin at `left` have moved up from `before` to `now`: those of
/// one window.
fn scrolled(before: &Scene, now: &Scene, left: u32) -> i64 {
    // Where something is over the lines, nobody knows all of them.
    let hidden = |scene: &Scene, y: i64| {
        let mut over = scene.over.iter().filter(|over| over.right() > left);
        over.any(|over| (i64::from(over.y) - 16..i64::from(over.bottom()) + 16).contains(&y))
    };
    let column = |scene: &Scene| -> Lines {
        let beside = scene.lines.iter().filter(|p| p.area.x.abs_diff(left) <= 4);
        let line = |p: &Piece| (p.area.middle().1.into(), p.area.height.into(), p.text());
        let mut lines: Lines = beside
            .map(line)
            .filter(|(y, ..)| !hidden(scene, *y))
            .collect();
        lines.sort();
        lines
    };
    let (was, is) = (column(before), column(now));
    let (from, to) = (
        was.first().map_or(0, |b| b.0),
        was.last().map_or(0, |b| b.0),
    );
    let judge = |up: i64| {
        let (mut agree, mut against) = (0, 0);
        for (y, high, text) in &is {
            let there = |(was, h, _): &&(i64, i64, String)| (was - y - up).abs() * 2 < *h.min(high);
            match was.iter().find(there) {
                Some((.., was)) if was == text => agree += 1,
                // A counter goes on in the last line.
                Some((was, _, last)) if *was == to && only_counts(last, text) => {}
                // Above the first line and below the last one there is room for more.
                None if !(from..=to).contains(&(y + up)) || hidden(before, y + up) => {}
                _ => against += 1,
            }
        }
        Move { up, agree, against }
    };
    let mut distances = BTreeSet::from([0]);
    for (y, _, text) in &is {
        let same = was.iter().filter(|(.., was)| was == text);
        distances.extend(same.map(|(was, ..)| was - y));
    }
    let moves: Vec<Move> = distances.into_iter().map(judge).collect();
    // Output that repeats itself agrees with several: it is the one that the least speaks
    // against, and rather up than down, as new lines come at the lower end.
    let sure = moves
        .iter()
        .filter(|m| m.agree >= ENOUGH && m.agree > m.against);
    let sure = sure.min_by_key(|m| (m.against, m.up < 0, Reverse(m.agree), m.up.abs()));
    // With fewer lines it has not moved, unless most of them are not where they were.
    let still = moves.iter().find(|m| m.up == 0);
    let still = still.filter(|m| m.agree >= m.against);
    let likely = |m: &&Move| (m.agree as i64 - m.against as i64, m.up >= 0, -m.up.abs());
    let best = sure.or(still).or(moves.iter().max_by_key(likely));
    best.map_or(0, |m| m.up)
}
