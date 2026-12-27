//! What `wait` compares of the target's picture, and until when.

use std::thread;
use std::time::{Duration, Instant};

use device::bars::{Area, can_be};
use ipc::{Condition, Ended, Gone, Region, Wait};

use crate::owner::{Frame, LOOK_EVERY, part};
use crate::screen::{Image, around};

/// The parts of the picture that are compared.
pub struct Watch {
    /// At least one.
    parts: Vec<Part>,
    ignored: Vec<Region>,
}

struct Part {
    /// All of the picture if there is none.
    region: Option<Region>,
    /// Share of the pixels compared that may differ without counting.
    tolerance: f64,
    /// From the corner of the part, and inside it.
    ignored: Vec<Area>,
}

/// What was there at one time.
#[derive(Clone)]
pub struct Seen {
    /// The size of the picture.
    picture: (u32, u32),
    /// One of every part.
    parts: Vec<Image>,
}

/// What to compare with.
pub struct Reference {
    /// The size of the picture, unless only a part of it is known.
    picture: Option<(u32, u32)>,
    /// One of every part.
    parts: Vec<Image>,
}

impl Watch {
    pub fn new(wait: &Wait) -> Result<Watch, String> {
        // Not as long either: the time limit begins before the first picture is there.
        if let Condition::Stable(ms)
        | Condition::Settled { still_ms: ms, .. }
        | Condition::Differs { still_ms: ms, .. } = wait.condition
            && ms > 0
            && ms >= wait.timeout_ms
        {
            return Err("the time to be stable for has to be shorter than --timeout".into());
        }
        let everywhere = || Part {
            region: None,
            tolerance: wait.tolerance,
            ignored: wait.ignored.iter().copied().map(area_of).collect(),
        };
        let parts = wait.regions.iter().map(|watched| Part {
            region: Some(watched.region),
            tolerance: watched.tolerance,
            ignored: wait
                .ignored
                .iter()
                .filter_map(|i| overlap(watched.region, *i))
                .collect(),
        });
        let mut parts: Vec<_> = parts.collect();
        for part in &parts {
            if let Some(r) = part.region
                && !leaves_some((r.width, r.height), &part.ignored)
            {
                let Region {
                    x,
                    y,
                    width,
                    height,
                } = r;
                return Err(format!(
                    "all of the region {x},{y},{width},{height} is ignored"
                ));
            }
        }
        if parts.is_empty() {
            parts.push(everywhere());
        }
        Ok(Watch {
            parts,
            ignored: wait.ignored.clone(),
        })
    }

    /// What was named is inside a picture as large as `picture`.
    pub fn fits(&self, picture: Area) -> bool {
        let named = self.parts.iter().filter_map(|p| p.region);
        let mut named = named.chain(self.ignored.iter().copied());
        named.all(|r| part(picture, Some(r)).is_some())
    }

    /// What is there now; nothing if it does not fit into the picture.
    pub fn see(&self, frame: &Frame, picture: Area) -> Result<Option<Seen>, String> {
        if !self.fits(picture) {
            return Ok(None);
        }
        let size = (picture.width, picture.height);
        if let [
            Part {
                region: None,
                ignored,
                ..
            },
        ] = &self.parts[..]
            && !leaves_some(size, ignored)
        {
            return Err("all of the picture is ignored".into());
        }
        let places = self.parts.iter().filter_map(|p| part(picture, p.region));
        Ok(Some(Seen {
            picture: size,
            parts: places
                .map(|area| Image::cut(&frame.data, frame.width, area))
                .collect(),
        }))
    }

    /// `png`: of the picture, or of the region if there is only one.
    pub fn reference(&self, png: &[u8]) -> Result<Reference, String> {
        let image = Image::from_png(png).map_err(|e| format!("cannot read the PNG: {e}"))?;
        let (width, height) = image.size();
        if let [
            Part {
                region: Some(r), ..
            },
        ] = &self.parts[..]
            && (r.width, r.height) == (width, height)
        {
            return Ok(Reference {
                picture: None,
                parts: vec![image],
            });
        }
        let whole = Area {
            x: 0,
            y: 0,
            width,
            height,
        };
        if !self.fits(whole) {
            return Err(format!(
                "the PNG is {width}x{height}, and a region or an ignored part is outside it"
            ));
        }
        let places = self.parts.iter().filter_map(|p| part(whole, p.region));
        Ok(Reference {
            picture: Some((width, height)),
            parts: places.map(|area| image.crop(area)).collect(),
        })
    }

    fn shows(&self, reference: &Reference, seen: &Seen) -> bool {
        reference.picture.is_none_or(|size| size == seen.picture)
            && self.alike(&reference.parts, &seen.parts)
    }

    /// Where `now` is not like `before`, in pixels of the picture: a few boxes with
    /// a margin, the largest first. All of it if there was nothing before.
    pub fn changed(&self, before: Option<&Seen>, now: &Seen) -> Vec<Area> {
        let same_size = before.filter(|b| b.picture == now.picture);
        self.differences(same_size.map(|b| &b.parts[..]), now)
    }

    /// Where `now` is not like `reference`, as [`Watch::changed`] gives it.
    pub fn unlike(&self, reference: &Reference, now: &Seen) -> Vec<Area> {
        let same_size = reference.picture.is_none_or(|size| size == now.picture);
        self.differences(same_size.then_some(&reference.parts[..]), now)
    }

    /// All of the picture without `before`.
    fn differences(&self, before: Option<&[Image]>, now: &Seen) -> Vec<Area> {
        let (width, height) = now.picture;
        let Some(before) = before else {
            return vec![Area {
                x: 0,
                y: 0,
                width,
                height,
            }];
        };
        let mut boxes = Vec::new();
        for (part, (a, b)) in self.parts.iter().zip(before.iter().zip(&now.parts)) {
            if a.difference(b, &part.ignored) <= part.tolerance {
                continue;
            }
            let (x, y) = part.region.map_or((0, 0), |r| (r.x, r.y));
            let changes = a.changes(b, &part.ignored).into_iter();
            boxes.extend(changes.map(|c| {
                let (left, top) = (c.x + x, c.y + y);
                let (from_x, from_y) = (left.saturating_sub(MARGIN), top.saturating_sub(MARGIN));
                Area {
                    x: from_x,
                    y: from_y,
                    width: (left + c.width + MARGIN).min(width) - from_x,
                    height: (top + c.height + MARGIN).min(height) - from_y,
                }
            }));
        }
        few(boxes)
    }

    /// Not a single pixel that is compared differs, whatever the tolerance.
    fn untouched(&self, before: &Seen, now: &Seen) -> bool {
        let mut images = self.parts.iter().zip(before.parts.iter().zip(&now.parts));
        before.picture == now.picture
            && images.all(|(part, (a, b))| a.difference(b, &part.ignored) == 0.0)
    }

    fn alike(&self, a: &[Image], b: &[Image]) -> bool {
        let mut images = self.parts.iter().zip(a.iter().zip(b));
        images.all(|(part, (a, b))| a.difference(b, &part.ignored) <= part.tolerance)
    }
}

impl Reference {
    /// An error if no picture in a frame of the size `frame` has the size of the PNG:
    /// it is of a part that was not named, was made smaller or is of another mode, and
    /// would differ at once and never match. `picture` is the one that a screenshot now has.
    pub fn check(&self, frame: (u32, u32), picture: Area) -> Result<(), String> {
        match self.picture {
            Some((w, h)) if !can_be((w, h), frame) => Err(format!(
                "the PNG is {w}x{h} and the picture {}x{}: if it shows a part, name that with \
                 --region. If it was made with --shrink or in another mode, take it again",
                picture.width, picture.height
            )),
            _ => Ok(()),
        }
    }
}

/// Around what changed, so that it can be read.
const MARGIN: u32 = 8;
/// Boxes that tell what changed.
const FEW: usize = 8;

/// At most [`FEW`] boxes that hold all of `boxes`, the largest first. If there are
/// more, the last one is around all that are left.
fn few(boxes: Vec<Area>) -> Vec<Area> {
    let mut kept = apart(boxes);
    kept.sort_by_key(|a| std::cmp::Reverse(a.width * a.height));
    if kept.len() > FEW {
        let left = kept.split_off(FEW - 1);
        kept.extend(left.into_iter().reduce(around));
    }
    kept
}

/// Boxes that overlap become one.
fn apart(boxes: Vec<Area>) -> Vec<Area> {
    let overlap = |a: &Area, b: &Area| {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    };
    let mut apart: Vec<Area> = Vec::new();
    for mut new in boxes {
        while let Some(i) = apart.iter().position(|a| overlap(a, &new)) {
            new = around(apart.swap_remove(i), new);
        }
        apart.push(new);
    }
    apart
}

pub fn region_of(area: Area) -> Region {
    Region {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    }
}

fn area_of(region: Region) -> Area {
    Area {
        x: region.x,
        y: region.y,
        width: region.width,
        height: region.height,
    }
}

/// What of `other` is in `region`, from the corner of that.
pub fn overlap(region: Region, other: Region) -> Option<Area> {
    let along = |at: u32, size: u32, other: u32, other_size: u32| {
        let start = other.max(at);
        let end = other
            .saturating_add(other_size)
            .min(at.saturating_add(size));
        (start < end).then(|| (start - at, end - start))
    };
    let (x, width) = along(region.x, region.width, other.x, other.width)?;
    let (y, height) = along(region.y, region.height, other.y, other.height)?;
    Some(Area {
        x,
        y,
        width,
        height,
    })
}

/// Whether a pixel is outside all of `ignored`.
fn leaves_some((width, height): (u32, u32), ignored: &[Area]) -> bool {
    // If there is one, there is one in the corner or at the right or lower edge
    // of something ignored.
    let columns = || ignored.iter().map(|a| a.x + a.width).chain([0]);
    let mut rows = ignored.iter().map(|a| a.y + a.height).chain([0]);
    let covered = |x: u32, y: u32| {
        ignored
            .iter()
            .any(|a| (a.x..a.x + a.width).contains(&x) && (a.y..a.y + a.height).contains(&y))
    };
    rows.any(|y| y < height && columns().any(|x| x < width && !covered(x, y)))
}

/// What the screen has to look like.
pub enum Goal {
    Matches(Reference),
    /// Another picture than this one, the same for this time.
    Differs {
        from: Reference,
        still: Duration,
    },
    Stable(Duration),
    /// Another picture than before, then the same for this time. `before` is `None`
    /// if there was none.
    Settled {
        before: Option<Seen>,
        still: Duration,
        /// It is over if nothing at all has changed for so long.
        within: Option<Duration>,
    },
}

/// How long a picture has been the same, and where it changed before.
#[derive(Default)]
struct Rest {
    since: Option<(Seen, Instant)>,
    /// The boxes of the last [`MOVED`].
    moves: Vec<(Instant, Vec<Area>)>,
}

/// So long ago may be the changes that are told when a picture does not come to
/// rest: longer than between two ticks of a clock.
const MOVED: Duration = Duration::from_secs(2);

impl Rest {
    fn look(&mut self, watch: &Watch, now: &Seen) -> Duration {
        if let Some((first, since)) = &self.since {
            if watch.alike(&first.parts, &now.parts) {
                return since.elapsed();
            }
            self.moves.retain(|(at, _)| at.elapsed() < MOVED);
            let moved = watch.changed(Some(first), now);
            self.moves.push((Instant::now(), moved));
        }
        self.since = Some((now.clone(), Instant::now()));
        Duration::ZERO
    }

    fn moved(self) -> Vec<Region> {
        let boxes = self.moves.into_iter().flat_map(|(_, boxes)| boxes);
        few(boxes.collect()).into_iter().map(region_of).collect()
    }
}

/// Look at the screen until it is as `goal` says or `timeout` is over. `look` gives
/// no image where there is nothing to compare: that is neither like an image nor
/// different, and not stable. A failed look only counts if it is the last. An error
/// once the one who waits is `gone`.
pub fn until(
    goal: &Goal,
    watch: &Watch,
    timeout: Duration,
    gone: Gone,
    mut look: impl FnMut() -> Result<Option<Seen>, String>,
) -> Result<Ended, String> {
    let begun = Instant::now();
    let mut rest = Rest::default();
    let (mut reacted, mut changed) = (false, false);
    loop {
        if gone() {
            return Err("nobody waits for it any more".into());
        }
        let seen = look();
        let now = seen.as_ref().ok().and_then(Option::as_ref);
        if let Goal::Settled { before, .. } = goal {
            let before = before.as_ref();
            reacted = reacted || !before.zip(now).is_some_and(|(b, n)| watch.untouched(b, n));
            changed = changed
                || now.is_some_and(|now| {
                    !before.is_some_and(|b| {
                        b.picture == now.picture && watch.alike(&b.parts, &now.parts)
                    })
                });
        }
        let mut next = LOOK_EVERY;
        // What is there, and how long it has to stay.
        let (there, time) = match (goal, now) {
            (Goal::Settled { still, .. }, _) => (changed, *still),
            (_, None) => (false, Duration::ZERO),
            (Goal::Matches(image), Some(now)) => (watch.shows(image, now), Duration::ZERO),
            (Goal::Differs { from, still }, Some(now)) => (!watch.shows(from, now), *still),
            (Goal::Stable(time), Some(_)) => (true, *time),
        };
        match now {
            Some(_) if there && time.is_zero() => return Ok(Ended::Met),
            Some(now) if !time.is_zero() => {
                let rested = rest.look(watch, now);
                if rested < time {
                    // Not later: a cursor can blink soon after that.
                    next = LOOK_EVERY.min(time - rested);
                } else if there {
                    return Ok(Ended::Met);
                }
            }
            Some(_) => {}
            None => rest = Rest::default(),
        }
        if let Goal::Settled {
            within: Some(within),
            ..
        } = goal
            && !reacted
            && begun.elapsed() >= *within
        {
            return Ok(Ended::Unchanged);
        }
        let left = timeout.saturating_sub(begun.elapsed());
        if left.is_zero() {
            return seen.map(|_| match goal {
                Goal::Settled { .. } if !changed => Ended::Unchanged,
                _ => Ended::Over {
                    moved: match there {
                        true => rest.moved(),
                        false => vec![],
                    },
                },
            });
        }
        thread::sleep(left.min(next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::tests::plain;
    use ipc::{Keep, Watched};

    const SHORT: Duration = Duration::from_millis(200);
    const LONG: Duration = Duration::from_secs(20);

    /// Shows `screens` one by one, the last for good.
    fn show(
        screens: Vec<Result<Option<Seen>, String>>,
    ) -> impl FnMut() -> Result<Option<Seen>, String> {
        let mut next = 0;
        move || {
            next += 1;
            screens[(next - 1).min(screens.len() - 1)].clone()
        }
    }

    fn until(
        goal: &Goal,
        watch: &Watch,
        timeout: Duration,
        look: impl FnMut() -> Result<Option<Seen>, String>,
    ) -> Result<Ended, String> {
        super::until(goal, watch, timeout, &|| false, look)
    }

    #[test]
    fn a_time_to_be_stable_that_is_as_long_as_the_time_limit_is_refused() {
        let made = |condition, timeout_ms| {
            let wait = Wait {
                condition,
                timeout_ms,
                ..wait(vec![], vec![], 0.0)
            };
            Watch::new(&wait).is_ok()
        };
        for (still_ms, timeout_ms, possible) in [
            (999, 1000, true),
            (1000, 1000, false),
            (1001, 1000, false),
            (0, 0, true),
        ] {
            for condition in [
                Condition::Stable(still_ms),
                Condition::Settled {
                    still_ms,
                    within_ms: None,
                },
                Condition::Differs {
                    png: vec![],
                    still_ms,
                    whole: false,
                },
            ] {
                let of = format!("{condition:?} within {timeout_ms}");
                assert_eq!(made(condition, timeout_ms), possible, "{of}");
            }
        }
    }

    #[test]
    fn a_wait_ends_when_nobody_waits_for_it() {
        let goal = differs(0, Duration::ZERO);
        let looks = std::cell::Cell::new(0);
        let look = || {
            looks.set(looks.get() + 1);
            grey(0)
        };
        let ended = super::until(&goal, &all(0.0), 3 * SHORT, &|| looks.get() == 2, look);
        assert!(ended.is_err());
        assert_eq!(looks.get(), 2);
    }

    fn grey(grey: u8) -> Result<Option<Seen>, String> {
        Ok(Some(Seen {
            picture: (10, 10),
            parts: vec![plain(10, 10, grey)],
        }))
    }

    fn image(grey: u8) -> Reference {
        Reference {
            picture: None,
            parts: vec![plain(10, 10, grey)],
        }
    }

    fn differs(grey: u8, still: Duration) -> Goal {
        Goal::Differs {
            from: image(grey),
            still,
        }
    }

    fn over(moved: &[Region]) -> Ended {
        Ended::Over {
            moved: moved.to_vec(),
        }
    }

    /// That of [`grey`].
    fn whole() -> Region {
        region(0, 0, 10, 10)
    }

    /// All of the picture.
    fn all(tolerance: f64) -> Watch {
        Watch::new(&wait(vec![], vec![], tolerance)).unwrap()
    }

    fn wait(regions: Vec<(Region, f64)>, ignored: Vec<Region>, tolerance: f64) -> Wait {
        let watched = |(region, tolerance)| Watched { region, tolerance };
        Wait {
            condition: Condition::Stable(0),
            regions: regions.into_iter().map(watched).collect(),
            ignored,
            tolerance,
            timeout_ms: 0,
            keep: Keep::Nothing,
            shrink: 1,
        }
    }

    fn region(x: u32, y: u32, width: u32, height: u32) -> Region {
        Region {
            x,
            y,
            width,
            height,
        }
    }

    const PICTURE: Area = Area {
        x: 2,
        y: 1,
        width: 20,
        height: 10,
    };

    /// A grey frame with a black [`PICTURE`] that has these white pixels.
    fn frame(white: &[(u32, u32)]) -> Frame {
        let (width, height) = (24, 12);
        let mut data = [100, 128].repeat((width * height) as usize);
        for y in 0..PICTURE.height {
            for x in 0..PICTURE.width {
                let at = (PICTURE.y + y) * width + PICTURE.x + x;
                data[at as usize * 2] = if white.contains(&(x, y)) { 235 } else { 16 };
            }
        }
        Frame {
            data,
            width,
            height,
        }
    }

    fn png(frame: &Frame, area: Area) -> Vec<u8> {
        Image::cut(&frame.data, frame.width, area).png().unwrap()
    }

    /// Whether a picture with these white pixels looks like the black one.
    fn like_black(wait: &Wait, white: &[(u32, u32)]) -> bool {
        let watch = Watch::new(wait).unwrap();
        let reference = watch.reference(&png(&frame(&[]), PICTURE)).unwrap();
        let seen = watch.see(&frame(white), PICTURE).unwrap().unwrap();
        watch.shows(&reference, &seen)
    }

    #[test]
    fn every_region_is_compared_and_nothing_else() {
        let two = [(region(0, 0, 5, 5), 0.0), (region(10, 5, 5, 5), 0.0)];
        let two = wait(two.to_vec(), vec![], 0.0);
        assert!(like_black(&two, &[(5, 0), (9, 5), (15, 5), (10, 4)]));
        assert!(!like_black(&two, &[(4, 4)]));
        assert!(!like_black(&two, &[(10, 5)]));
        assert!(!like_black(&wait(vec![], vec![], 0.0), &[(5, 0)]));
    }

    #[test]
    fn a_region_has_its_own_tolerance() {
        // 4 % and 10 % of the pixels of one.
        let (large, small) = (region(0, 0, 5, 5), region(10, 0, 10, 1));
        let of = |a, b| wait(vec![(large, a), (small, b)], vec![], 0.0);
        let white = [(0, 0), (10, 0)];
        assert!(like_black(&of(0.04, 0.1), &white));
        assert!(!like_black(&of(0.03, 0.1), &white));
        assert!(!like_black(&of(0.04, 0.09), &white));
    }

    #[test]
    fn what_is_ignored_is_left_out_of_every_region() {
        let clock = region(3, 0, 8, 2);
        let white = [(3, 0), (10, 1)];
        assert!(like_black(&wait(vec![], vec![clock], 0.0), &white));
        assert!(!like_black(&wait(vec![], vec![clock], 0.0), &[(11, 1)]));
        let two = vec![(region(1, 0, 5, 5), 0.0), (region(9, 1, 5, 5), 0.0)];
        let two = wait(two, vec![clock], 0.0);
        assert!(like_black(&two, &white));
        assert!(!like_black(&two, &[(2, 0)]));
        assert!(!like_black(&two, &[(11, 1)]));
    }

    #[test]
    fn the_png_is_of_the_picture_or_of_the_only_region() {
        let (a, b) = (region(10, 5, 5, 4), region(0, 0, 2, 2));
        let white = frame(&[(12, 6)]);
        let in_frame = Area {
            x: PICTURE.x + a.x,
            y: PICTURE.y + a.y,
            width: a.width,
            height: a.height,
        };
        let one = Watch::new(&wait(vec![(a, 0.0)], vec![region(0, 0, 11, 6)], 0.0)).unwrap();
        for area in [PICTURE, in_frame] {
            let reference = one.reference(&png(&white, area)).unwrap();
            let shows = |frame| one.shows(&reference, &one.see(frame, PICTURE).unwrap().unwrap());
            assert!(shows(&white));
            assert!(!shows(&frame(&[])));
        }
        let two = Watch::new(&wait(vec![(a, 0.0), (b, 0.0)], vec![], 0.0)).unwrap();
        assert!(two.reference(&png(&white, PICTURE)).is_ok());
        assert!(two.reference(&png(&white, in_frame)).is_err());
        assert!(two.reference(b"no image").is_err());
    }

    #[test]
    fn what_is_named_is_in_the_png_of_the_picture() {
        let picture = png(&frame(&[]), PICTURE);
        let (inside, outside) = (region(0, 0, 5, 5), region(15, 0, 6, 1));
        for (regions, ignored) in [
            (vec![(outside, 0.0)], vec![]),
            (vec![(inside, 0.0)], vec![outside]),
            (vec![], vec![outside]),
        ] {
            let watch = Watch::new(&wait(regions, ignored, 0.0)).unwrap();
            assert!(watch.reference(&picture).is_err());
        }
    }

    #[test]
    fn a_picture_of_another_size_is_another_one() {
        let smaller = Area {
            width: 10,
            ..PICTURE
        };
        for regions in [vec![], vec![(region(0, 0, 5, 5), 0.0)]] {
            let watch = Watch::new(&wait(regions, vec![], 0.0)).unwrap();
            let reference = watch.reference(&png(&frame(&[]), PICTURE)).unwrap();
            let seen = watch.see(&frame(&[]), smaller).unwrap().unwrap();
            assert!(!watch.shows(&reference, &seen));
        }
    }

    #[test]
    fn a_png_of_a_part_that_was_not_named_is_an_error() {
        let check = |picture| {
            let parts = vec![];
            // Between bars at the left and at the right.
            let now = area_of(region(128, 0, 1664, 1080));
            Reference { picture, parts }.check((1920, 1080), now)
        };
        // The whole frame, 4:3 and 2.39:1 between bars, and one whose part was named.
        for size in [(1920, 1080), (1440, 1080), (1351, 1080), (1920, 804)] {
            assert_eq!(check(Some(size)), Ok(()), "{size:?}");
        }
        assert_eq!(check(None), Ok(()));
        let parts = [
            (400, 300),
            (1920, 50),
            (200, 1080),
            (1918, 1080),
            (1920, 1200),
            (2560, 1440),
        ];
        for size in parts {
            let why = check(Some(size)).unwrap_err();
            assert!(why.contains("--region"), "{size:?}: {why}");
        }
        assert_eq!(
            check(Some((832, 540))).unwrap_err(),
            "the PNG is 832x540 and the picture 1664x1080: if it shows a part, name that with \
             --region. If it was made with --shrink or in another mode, take it again"
        );
    }

    #[test]
    fn what_does_not_fit_is_not_seen() {
        let outside = region(15, 0, 6, 1);
        for wait in [
            wait(vec![(region(0, 0, 1, 1), 0.0), (outside, 0.0)], vec![], 0.0),
            wait(vec![], vec![outside], 0.0),
            wait(
                vec![(region(0, 0, 1, 1), 0.0)],
                vec![region(0, u32::MAX, 1, 2)],
                0.0,
            ),
        ] {
            let watch = Watch::new(&wait).unwrap();
            assert!(!watch.fits(PICTURE));
            assert!(watch.see(&frame(&[]), PICTURE).unwrap().is_none());
        }
    }

    #[test]
    fn something_has_to_be_left_to_compare() {
        let r = region(2, 2, 6, 4);
        let halves = [region(0, 0, 5, 9), region(5, 1, 9, 9)];
        assert!(Watch::new(&wait(vec![(r, 0.0)], halves.to_vec(), 0.0)).is_err());
        let gap = [region(0, 0, 5, 9), region(6, 1, 9, 9)];
        assert!(Watch::new(&wait(vec![(r, 0.0)], gap.to_vec(), 0.0)).is_ok());
        let hole = [
            region(0, 0, 9, 4),
            region(0, 4, 4, 9),
            region(5, 4, 9, 9),
            region(4, 5, 1, 9),
        ];
        assert!(Watch::new(&wait(vec![(r, 0.0)], hole.to_vec(), 0.0)).is_ok());
        let all = Watch::new(&wait(vec![], vec![region(0, 0, 20, 10)], 0.0)).unwrap();
        assert!(all.see(&frame(&[]), PICTURE).is_err());
    }

    #[test]
    fn waits_until_the_screen_looks_like_the_image() {
        let goal = Goal::Matches(image(200));
        let dark: Result<_, String> = Err("no video".into());
        let booting = show(vec![grey(0), dark, Ok(None), grey(200)]);
        assert_eq!(until(&goal, &all(0.0), LONG, booting), Ok(Ended::Met));
        assert_eq!(
            until(&goal, &all(0.0), SHORT, show(vec![grey(0)])),
            Ok(over(&[]))
        );
    }

    #[test]
    fn waits_until_the_screen_no_longer_looks_like_the_image() {
        let goal = differs(200, Duration::ZERO);
        let changing = show(vec![grey(200), Ok(None), grey(0)]);
        assert_eq!(until(&goal, &all(0.0), LONG, changing), Ok(Ended::Met));
        // Nothing to see is not a difference.
        let gone = show(vec![grey(200), Ok(None)]);
        assert_eq!(until(&goal, &all(0.0), SHORT, gone), Ok(over(&[])));
        assert_eq!(
            until(&goal, &all(1.0), SHORT, show(vec![grey(0)])),
            Ok(over(&[]))
        );
    }

    #[test]
    fn waits_until_the_screen_stays_the_same() {
        let goal = Goal::Stable(SHORT);
        let begun = Instant::now();
        let settling = show(vec![grey(0), grey(50), grey(100)]);
        assert_eq!(until(&goal, &all(0.0), LONG, settling), Ok(Ended::Met));
        assert!(begun.elapsed() >= SHORT + 2 * LOOK_EVERY);
        let mut n = 0u8;
        let moving = || {
            n = n.wrapping_add(50);
            grey(n)
        };
        assert_eq!(
            until(&goal, &all(0.0), 2 * SHORT, moving),
            Ok(over(&[whole()]))
        );
    }

    #[test]
    fn a_rest_that_is_only_a_bit_longer_than_asked_for_is_long_enough() {
        // As between two changes of the cursor on a Linux text console.
        let (still, every) = (Duration::from_millis(155), 199);
        let begun = Instant::now();
        let blinking = || grey((begun.elapsed().as_millis() / every % 2 * 200) as u8);
        assert_eq!(
            until(&Goal::Stable(still), &all(0.0), LONG, blinking),
            Ok(Ended::Met)
        );
    }

    #[test]
    fn waits_until_the_screen_has_changed_and_stays_the_same() {
        let goal = || Goal::Settled {
            before: grey(0).unwrap(),
            still: SHORT,
            within: None,
        };
        // The old picture is still there for a while.
        let begun = Instant::now();
        let late = show(vec![grey(0), grey(0), Ok(None), grey(50), grey(100)]);
        assert_eq!(until(&goal(), &all(0.0), LONG, late), Ok(Ended::Met));
        assert!(begun.elapsed() >= SHORT + 4 * LOOK_EVERY);
        // It comes back.
        let flash = show(vec![grey(0), grey(50), grey(0)]);
        assert_eq!(until(&goal(), &all(0.0), LONG, flash), Ok(Ended::Met));
        // So early that it is back before it had to have changed.
        let within = Goal::Settled {
            before: grey(0).unwrap(),
            still: 2 * SHORT,
            within: Some(SHORT),
        };
        let early = show(vec![grey(200), grey(0)]);
        assert_eq!(until(&within, &all(0.0), LONG, early), Ok(Ended::Met));
        let nothing = show(vec![grey(0)]);
        assert_eq!(
            until(&goal(), &all(0.0), 3 * SHORT, nothing),
            Ok(Ended::Unchanged)
        );
        // The target was asleep.
        let woken = Goal::Settled {
            before: None,
            still: SHORT,
            within: None,
        };
        let waking = show(vec![Err("no signal".into()), grey(0)]);
        assert_eq!(until(&woken, &all(0.0), LONG, waking), Ok(Ended::Met));
        let too_little = show(vec![grey(0), grey(50)]);
        assert_eq!(
            until(&goal(), &all(1.0), 3 * SHORT, too_little),
            Ok(Ended::Unchanged)
        );
        let other_size = show(vec![Ok(Some(Seen {
            picture: (20, 10),
            parts: vec![plain(10, 10, 0)],
        }))]);
        assert_eq!(until(&goal(), &all(0.0), LONG, other_size), Ok(Ended::Met));
    }

    #[test]
    fn a_difference_has_to_last() {
        let fading = || show(vec![grey(0), grey(50), grey(100), grey(150)]);
        let begun = Instant::now();
        assert_eq!(
            until(&differs(0, SHORT), &all(0.0), LONG, fading()),
            Ok(Ended::Met)
        );
        assert!(begun.elapsed() >= SHORT + 3 * LOOK_EVERY);
        // Back again before the time is over.
        let back = show(vec![grey(50), grey(0)]);
        assert_eq!(
            until(&differs(0, SHORT), &all(0.0), 2 * SHORT, back),
            Ok(over(&[]))
        );
    }

    #[test]
    fn a_wait_for_a_reaction_ends_soon_if_there_is_none() {
        let goal = || Goal::Settled {
            before: grey(0).unwrap(),
            still: SHORT,
            within: Some(SHORT),
        };
        let begun = Instant::now();
        let nothing = show(vec![grey(0)]);
        assert_eq!(
            until(&goal(), &all(0.0), LONG, nothing),
            Ok(Ended::Unchanged)
        );
        assert!(begun.elapsed() < LONG / 2);
        // Less than counts is a reaction all the same.
        let a_little = show(vec![grey(0), grey(50)]);
        assert_eq!(
            until(&goal(), &all(1.0), 3 * SHORT, a_little),
            Ok(Ended::Unchanged)
        );
        let begun = Instant::now();
        let slow = [
            vec![grey(50); 10],
            vec![Ok(Some(Seen {
                picture: (20, 10),
                parts: vec![plain(10, 10, 0)],
            }))],
        ]
        .concat();
        assert_eq!(until(&goal(), &all(1.0), LONG, show(slow)), Ok(Ended::Met));
        assert!(begun.elapsed() >= 2 * SHORT);
    }

    #[test]
    fn what_changed_is_in_a_few_boxes() {
        let area = |x, y, width, height| area_of(region(x, y, width, height));
        let whole = area(0, 0, 400, 300);
        let frame = |white: &[Area]| {
            let mut data = [16, 128].repeat((whole.width * whole.height) as usize);
            for a in white {
                for y in a.y..a.y + a.height {
                    for x in a.x..a.x + a.width {
                        data[(y * whole.width + x) as usize * 2] = 235;
                    }
                }
            }
            Frame {
                data,
                width: whole.width,
                height: whole.height,
            }
        };
        let changed = |wait: &Wait, white: &[Area]| {
            let watch = Watch::new(wait).unwrap();
            let see = |white| watch.see(&frame(white), whole).unwrap().unwrap();
            watch.changed(Some(&see(&[])), &see(white))
        };
        let all = wait(vec![], vec![], 0.0);
        assert_eq!(changed(&all, &[]), []);
        // A line of text and a status bar, which are apart.
        let (text, status) = (area(14, 20, 100, 10), area(300, 250, 40, 10));
        let (around_text, around_status) = (area(6, 12, 116, 26), area(292, 242, 56, 26));
        let both = [status, text];
        assert_eq!(changed(&all, &both), [around_text, around_status]);
        // Two words, and the corner.
        let words = [
            area(20, 120, 10, 10),
            area(60, 120, 10, 10),
            area(0, 0, 5, 5),
        ];
        assert_eq!(
            changed(&all, &words),
            [area(12, 112, 66, 26), area(0, 0, 13, 13)]
        );
        // Only what is compared.
        let right = wait(vec![(region(200, 0, 200, 300), 0.0)], vec![], 0.0);
        assert_eq!(changed(&right, &both), [around_status]);
        let without = wait(vec![], vec![region(290, 240, 60, 40)], 0.0);
        assert_eq!(changed(&without, &both), [around_text]);
        assert_eq!(changed(&wait(vec![], vec![], 0.5), &both), []);
        // Never many, and nothing is left out.
        let spots: Vec<Area> = (0..15)
            .map(|i| area(i % 5 * 80, i / 5 * 100, 6, 6))
            .collect();
        let few = changed(&all, &spots);
        assert!((1..=8).contains(&few.len()), "{few:?}");
        for s in &spots {
            let holds = |b: &Area| {
                (b.x..=b.x + b.width - 6).contains(&s.x)
                    && (b.y..=b.y + b.height - 6).contains(&s.y)
            };
            assert!(few.iter().any(holds), "{s:?} in {few:?}");
        }
        // Also against a PNG, of all of the picture or of the one region.
        let unlike = |wait: &Wait, size: (u32, u32)| {
            let watch = Watch::new(wait).unwrap();
            let png = plain(size.0, size.1, 0).png().unwrap();
            let now = watch.see(&frame(&both), whole).unwrap().unwrap();
            watch.unlike(&watch.reference(&png).unwrap(), &now)
        };
        assert_eq!(unlike(&all, (400, 300)), [around_text, around_status]);
        assert_eq!(unlike(&right, (200, 300)), [around_status]);
        assert_eq!(unlike(&all, (200, 300)), [whole]);
        // The first is one of them, not what lies between small ones far apart.
        let line = area(14, 220, 100, 30);
        let most = [&spots[..10], &[line]].concat();
        assert_eq!(changed(&all, &most)[0], area(6, 212, 116, 46));
        // Another size.
        let seen = |picture| Seen {
            picture,
            parts: vec![plain(10, 10, 0)],
        };
        let watch = Watch::new(&all).unwrap();
        assert_eq!(
            watch.changed(Some(&seen((300, 300))), &seen((400, 300))),
            [whole]
        );
    }

    #[test]
    fn no_picture_at_the_end_is_an_error() {
        let goal = Goal::Matches(image(200));
        let gone = show(vec![grey(0), Err("no video".into())]);
        assert_eq!(until(&goal, &all(0.0), SHORT, gone), Err("no video".into()));
    }
}
