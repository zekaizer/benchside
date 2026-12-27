//! Reads the text in pictures of the target (ADR 0006). The owner gives the pictures and
//! tells when they change.

mod frames;
mod old;

use std::time::{Duration, Instant};

use device::bars::Area;
use ipc::{Condition, Ended, Reading, Region, Wait, Waited};
use ocr::{Error, Eyes, Looked, Models, Page, Piece, RgbImage, Script, Wanted};
use serde_json::json;

use self::old::Old;
use crate::models;
use crate::owner::part;
use crate::process;
use crate::screen::Image;
use crate::watch::{self, overlap};

pub fn open(script: Script) -> Result<Models, String> {
    let folder = models::folder()?;
    Models::open(&folder, script).map_err(|e| match e {
        Error::Missing(_) => "the models for reading text are not installed: \
                              `benchside ocr install` does it"
            .into(),
        e => e.to_string(),
    })
}

/// The text in some parts of the target's picture.
pub struct Pages {
    /// Each with its part, or with none for all of the picture.
    pages: Vec<(Option<Region>, Page)>,
    /// A text with its middle in one of them does not count.
    ignored: Vec<Region>,
    /// What the last picture took.
    looked: Looked,
    took: Duration,
}

/// A text at its place in the target's picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub region: Region,
    /// As it was read.
    pub text: String,
    /// All of the row that it is in.
    pub line: String,
}

/// How a wait for a text ended.
pub struct Seen {
    /// Nothing if the time was over.
    pub found: Vec<Found>,
    /// Only with `new`: where it was when the wait began, and is still.
    pub before: Vec<Found>,
    /// The line most like it, if nothing was found.
    pub nearest: Option<String>,
    /// The last picture, if there was one.
    pub png: Option<Vec<u8>>,
}

impl Pages {
    fn new(regions: &[Region], ignored: &[Region]) -> Pages {
        let parts = match regions {
            [] => vec![None],
            some => some.iter().copied().map(Some).collect(),
        };
        Pages {
            pages: parts.into_iter().map(|r| (r, Page::default())).collect(),
            ignored: ignored.to_vec(),
            looked: Looked::default(),
            took: Duration::ZERO,
        }
    }

    /// `png`: shows only `region`, if there is one.
    pub fn read(eyes: &impl Eyes, png: &[u8], region: Option<Region>) -> Result<Pages, String> {
        let begun = Instant::now();
        let mut page = Page::default();
        let look = page.look(eyes, picture(png)?.pixels(), &[]);
        let looked = look.map_err(|e| e.to_string())?;
        Ok(Pages {
            pages: vec![(region, page)],
            ignored: vec![],
            looked,
            took: begun.elapsed(),
        })
    }

    /// Read what `changed` in the target's picture, and return this.
    fn look(
        &mut self,
        eyes: &impl Eyes,
        png: &[u8],
        changed: &[Region],
    ) -> Result<RgbImage, String> {
        let begun = Instant::now();
        let picture = picture(png)?;
        let (width, height) = picture.size();
        self.looked = Looked::default();
        for (region, page) in &mut self.pages {
            let area = within((width, height), *region)?;
            let changed = changed.iter();
            let changed = changed.filter_map(|c| overlap(watch::region_of(area), *c));
            let changed: Vec<_> = changed.map(|a| area_of(&watch::region_of(a))).collect();
            let look = page.look(eyes, picture.crop(area).pixels(), &changed);
            let looked = look.map_err(|e| e.to_string())?;
            self.looked.lines_read += looked.lines_read;
            self.looked.lines_kept += looked.lines_kept;
        }
        self.took = begun.elapsed();
        Ok(picture.pixels())
    }

    /// For the diagnostic values.
    pub fn told(&self, first: bool) -> Reading {
        Reading::Looked {
            first,
            ms: self.took.as_millis() as u64,
            lines_read: self.looked.lines_read,
            lines_kept: self.looked.lines_kept,
            peak: process::usage().map(|usage| usage.peak),
        }
    }

    /// With their places in the target's picture. Not those of which all is ignored.
    fn pieces(&self) -> impl Iterator<Item = Vec<Piece>> {
        let ignored = |piece: &Piece| {
            let y = piece.area.middle().1;
            let mut letters = piece.letters.iter();
            letters.all(|l| self.ignores((piece.area.x + l.at as u32, y)))
        };
        self.pages.iter().map(move |(region, page)| {
            let (x, y) = region.map_or((0, 0), |r| (r.x, r.y));
            let placed = page.pieces().iter().cloned().map(|mut piece| {
                piece.area.x += x;
                piece.area.y += y;
                piece
            });
            placed.filter(|piece| !ignored(piece)).collect()
        })
    }

    fn ignores(&self, place: (u32, u32)) -> bool {
        self.ignored.iter().any(|i| area_of(i).holds(place))
    }

    fn find(&self, wanted: &Wanted) -> Vec<Found> {
        let found = self.pieces().flat_map(|pieces| wanted.find(&pieces));
        let found = found.filter(|f| !self.ignores(f.area.middle()));
        let found = found.map(|f| Found {
            region: region_of(f.area),
            text: f.text,
            line: f.line,
        });
        found.collect()
    }

    /// A line of text per line.
    pub fn text(&self) -> String {
        let lines = self.pieces().flat_map(|pieces| {
            let rows = ocr::rows(&pieces);
            rows.iter()
                .map(|row| ocr::text(row) + "\n")
                .collect::<Vec<_>>()
        });
        lines.collect()
    }

    pub fn json(&self) -> String {
        let pieces = self.pieces().flat_map(|pieces| {
            let rows = ocr::rows(&pieces).into_iter().flatten();
            let piece = |p: &Piece| {
                json!({
                    "region": region_of(p.area),
                    "text": p.text(),
                    "confidence": (f64::from(p.confidence) * 100.0).round() / 100.0,
                })
            };
            rows.map(piece).collect::<Vec<_>>()
        });
        json!({"pieces": pieces.collect::<Vec<_>>()}).to_string()
    }
}

fn picture(png: &[u8]) -> Result<Image, String> {
    Image::from_png(png).map_err(|e| format!("cannot read the picture: {e}"))
}

fn region_of(area: ocr::Area) -> Region {
    Region {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    }
}

fn area_of(region: &Region) -> ocr::Area {
    ocr::Area {
        x: region.x,
        y: region.y,
        width: region.width,
        height: region.height,
    }
}

/// `region` of a picture of this size, or all of it.
fn within((width, height): (u32, u32), region: Option<Region>) -> Result<Area, String> {
    let whole = Area {
        x: 0,
        y: 0,
        width,
        height,
    };
    part(whole, region).ok_or_else(|| format!("the picture is only {width}x{height}"))
}

/// Read the target's picture, and again when it changes, until `wanted` is in it or the
/// time of `first` is over. `see` carries out a wait at the owner; `first` is one that
/// ends once there is a picture, and gives all of it. `new`: what is in the first picture
/// does not count. No tolerance counts either, nor `shrink`: the places are those in the
/// target's picture. `tell` gets what is for the diagnostic values.
pub fn until(
    eyes: &impl Eyes,
    wanted: &Wanted,
    new: bool,
    mut first: Wait,
    mut see: impl FnMut(Wait) -> Result<Waited, String>,
    mut tell: impl FnMut(Reading),
) -> Result<Seen, String> {
    let begun = Instant::now();
    let timeout = Duration::from_millis(first.timeout_ms);
    // A text is few of the pixels.
    first.tolerance = 0.0;
    for watched in &mut first.regions {
        watched.tolerance = 0.0;
    }
    first.shrink = 1;
    let regions: Vec<Region> = first.regions.iter().map(|r| r.region).collect();
    let mut pages = Pages::new(&regions, &first.ignored);
    let (mut pieces, mut old) = (Vec::new(), None::<Old>);
    let mut wait = first;
    let mut pictures = 0;
    let mut is_last = false;
    let waited_for = |found: bool, pictures| Reading::Waited {
        found,
        ms: begun.elapsed().as_millis() as u64,
        pictures,
    };
    loop {
        let waited = see(wait.clone())?;
        let is_over = waited.ended != Ended::Met;
        // What came after the first picture was looked at only where it changed.
        let in_parts = pictures > 1;
        if is_over && (!in_parts || waited.last.is_none()) {
            tell(waited_for(false, pictures));
            // Without a signal by now, it is the one that was read last.
            let read = match wait.condition {
                Condition::Differs { png, .. } => Some(png),
                _ => None,
            };
            return Ok(Seen {
                found: vec![],
                before: old.map_or(vec![], |old| old.seen()),
                nearest: wanted.nearest(&pieces),
                png: waited.last.map(|last| last.png).or(read),
            });
        }
        is_last |= is_over;
        let last = waited.last.ok_or("the owner gave no picture")?;
        // The finder can miss in a part of a picture what it finds in all of it.
        let whole = [Region {
            x: 0,
            y: 0,
            ..last.picture
        }];
        let looked_at = if is_last { &whole } else { &waited.changed[..] };
        // The first time everything is new, whatever it says.
        let picture = pages.look(eyes, &last.png, looked_at)?;
        tell(pages.told(pictures == 0));
        pictures += 1;
        pieces = pages.pieces().flatten().collect();
        let mut found = pages.find(wanted);
        if new {
            found = match &mut old {
                Some(old) => old.look(picture, pieces.clone(), found, &waited.changed),
                None => {
                    old = Some(Old::new(picture, pieces.clone(), found));
                    vec![]
                }
            };
        }
        if !found.is_empty() || is_last {
            tell(waited_for(!found.is_empty(), pictures));
            let nearest = match found[..] {
                [] => wanted.nearest(&pieces),
                _ => None,
            };
            return Ok(Seen {
                found,
                before: old.map_or(vec![], |old| old.seen()),
                nearest,
                png: Some(last.png),
            });
        }
        // Once more if the time is over: the picture can have changed while it was read.
        let left = timeout.saturating_sub(begun.elapsed());
        is_last = left.is_zero();
        wait.timeout_ms = left.as_millis() as u64;
        wait.condition = Condition::Differs {
            png: last.png,
            still_ms: 0,
            whole: true,
        };
    }
}

/// A part of `png`, this many times smaller.
pub fn cut(png: &[u8], part: Option<Region>, shrink: u32) -> Result<Vec<u8>, String> {
    if part.is_none() && shrink == 1 {
        return Ok(png.to_vec());
    }
    let picture = picture(png)?;
    let area = within(picture.size(), part)?;
    let cut = picture.crop(area).shrink(shrink).png();
    cut.map_err(|e| format!("cannot write the picture: {e}"))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ipc::Keep;
    use ocr::{Letter, Read};

    use super::*;

    /// Reads the rows of [`screen`] by how high they are.
    struct Reads;

    const LOGIN: u32 = 10;
    const RUN: u32 = 20;
    const PROMPT: u32 = 24;

    impl Eyes for Reads {
        fn find(&self, _: &RgbImage) -> Result<Vec<ocr::Area>, Error> {
            // Only needed for more than one colour.
            Ok(vec![])
        }

        fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error> {
            let read = |line: &RgbImage| {
                // With a pixel above and below.
                let text = match line.height() - 2 {
                    LOGIN => "login:",
                    RUN => "$ ./run",
                    PROMPT => "$",
                    _ => "0k",
                };
                let letters = (0..).zip(text.chars());
                let letter = |(i, letter)| Letter {
                    letter,
                    at: i as f32 * 10.0 + 5.0,
                };
                Read {
                    letters: letters.map(letter).collect(),
                    confidence: 0.987,
                    steps: ocr::Steps::default(),
                }
            };
            Ok(lines.iter().map(read).collect())
        }
    }

    /// Black, with a block of 30 pixels at each of these places, so high.
    fn screen(blocks: &[(u32, u32, u32)]) -> Vec<u8> {
        covered(blocks, None)
    }

    /// The same with an empty window over it, as X, Y, width and height.
    fn covered(blocks: &[(u32, u32, u32)], window: Option<[u32; 4]>) -> Vec<u8> {
        let (width, height) = (320, 240);
        let yuy2 = (0..height).flat_map(|y| {
            (0..width).flat_map(move |x| {
                let ink = blocks.iter().any(|&(left, top, high)| {
                    (left..left + 30).contains(&x) && (top..top + high).contains(&y)
                });
                let window = window.is_some_and(|[left, top, wide, high]| {
                    (left..left + wide).contains(&x) && (top..top + high).contains(&y)
                });
                let brightness = match (window, ink) {
                    (true, _) => 90,
                    (false, true) => 235,
                    (false, false) => 16,
                };
                [brightness, 128]
            })
        });
        let frame: Vec<u8> = yuy2.collect();
        let all = Area {
            x: 0,
            y: 0,
            width,
            height,
        };
        Image::cut(&frame, width, all).png().unwrap()
    }

    fn region(text: &str) -> Region {
        crate::client::region(text).unwrap()
    }

    fn first(regions: &[&str], timeout_ms: u64) -> Wait {
        let watched = |text: &&str| ipc::Watched {
            region: region(text),
            tolerance: 0.0,
        };
        Wait {
            condition: Condition::Stable(0),
            regions: regions.iter().map(watched).collect(),
            ignored: vec![],
            tolerance: 0.0,
            timeout_ms,
            keep: Keep::Picture,
            shrink: 1,
        }
    }

    fn gives(png: &[u8], ended: Ended) -> Waited {
        Waited {
            ended,
            last: Some(ipc::Screenshot {
                picture: region("0,0,320,240"),
                png: png.to_vec(),
            }),
            changed: vec![region("0,0,320,240")],
        }
    }

    fn wanted(text: &str) -> Wanted {
        Wanted::new(text).unwrap()
    }

    #[test]
    fn a_text_is_waited_for_from_change_to_change() {
        let screens = [
            screen(&[(20, 40, 16)]),
            screen(&[(20, 40, 16), (20, 80, 10)]),
        ];
        let asked = RefCell::new(Vec::new());
        let see = |wait: Wait| {
            asked.borrow_mut().push(wait);
            let now = asked.borrow().len() - 1;
            Ok(gives(&screens[now], Ended::Met))
        };
        let seen = until(
            &Reads,
            &wanted("l0gin"),
            false,
            first(&[], 10_000),
            see,
            |_| (),
        )
        .unwrap();
        assert_eq!(seen.png.as_ref(), Some(&screens[1]));
        let [found] = &seen.found[..] else {
            panic!("{:?}", seen.found);
        };
        assert_eq!(found.text, "login");
        assert!((15..=20).contains(&found.region.x), "{found:?}");
        assert!((78..=80).contains(&found.region.y), "{found:?}");
        let asked = asked.into_inner();
        assert_eq!(asked[0].condition, Condition::Stable(0));
        let changed = Condition::Differs {
            png: screens[0].clone(),
            still_ms: 0,
            whole: true,
        };
        assert_eq!(asked[1].condition, changed);
        assert!(asked[1].timeout_ms <= 10_000 && asked[1].keep == Keep::Picture);
        assert_eq!(asked.len(), 2);
    }

    #[test]
    fn what_a_wait_did_is_told() {
        let screens = [
            screen(&[(20, 40, 16)]),
            screen(&[(20, 40, 16), (20, 80, 10)]),
        ];
        let mut left = screens.iter();
        let see = |_| Ok(gives(left.next().unwrap(), Ended::Met));
        let mut told = Vec::new();
        let first = first(&[], 10_000);
        until(&Reads, &wanted("login:"), false, first, see, |r| {
            told.push(r)
        })
        .unwrap();
        let [
            Reading::Looked {
                first: true,
                lines_read: 1,
                lines_kept: 0,
                ..
            },
            Reading::Looked {
                first: false,
                lines_read: 1,
                lines_kept: 1,
                ..
            },
            Reading::Waited {
                found: true,
                pictures: 2,
                ..
            },
        ] = told[..]
        else {
            panic!("{told:?}");
        };
    }

    #[test]
    fn only_the_parts_that_count_are_read() {
        let png = screen(&[(20, 40, 10), (200, 40, 10), (20, 100, 10)]);
        let see = |_| Ok(gives(&png, Ended::Met));
        let mut wait = first(&["180,20,100,60", "0,20,100,200"], 10_000);
        wait.ignored = vec![region("0,90,320,40")];
        let seen = until(&Reads, &wanted("login:"), false, wait, see, |_| ()).unwrap();
        let places: Vec<_> = seen.found.iter().map(|f| f.region.x / 100).collect();
        assert_eq!(places, [1, 0], "{:?}", seen.found);
    }

    #[test]
    fn a_part_of_a_line_can_be_ignored() {
        let png = screen(&[(20, 40, RUN)]);
        let find = |text: &str, ignored: &str| {
            let see = |_| Ok(gives(&png, Ended::Met));
            let mut wait = first(&[], 0);
            wait.ignored = vec![region(ignored)];
            let seen = until(&Reads, &wanted(text), false, wait, see, |_| ()).unwrap();
            seen.found.len()
        };
        // The letters of "$ ./run" are 10 pixels apart, from 17 on.
        assert_eq!(find("run", "50,30,60,40"), 0);
        assert_eq!(find("$", "50,30,60,40"), 1);
        assert_eq!(
            find("$", "30,30,80,40"),
            1,
            "also if it is most of the line"
        );
        assert_eq!(find("$", "10,30,100,40"), 0);
    }

    #[test]
    fn a_text_is_waited_for_without_a_tolerance() {
        let png = screen(&[(20, 40, RUN)]);
        let asked = RefCell::new(Vec::new());
        let see = |wait: Wait| {
            asked.borrow_mut().push(wait);
            let ended = match asked.borrow().len() {
                1 => Ended::Met,
                _ => Ended::Over { moved: vec![] },
            };
            Ok(gives(&png, ended))
        };
        let mut wait = first(&["0,0,100,100"], 10_000);
        (wait.tolerance, wait.regions[0].tolerance) = (0.01, 0.02);
        until(&Reads, &wanted("login:"), false, wait, see, |_| ()).unwrap();
        for wait in asked.borrow().iter() {
            assert_eq!((wait.tolerance, wait.regions[0].tolerance), (0.0, 0.0));
        }
        assert_eq!(asked.borrow().len(), 2);
    }

    #[test]
    fn a_text_is_read_in_the_picture_as_large_as_it_is() {
        let png = screen(&[(20, 40, LOGIN)]);
        let see = |wait: Wait| Ok(gives(&cut(&png, None, wait.shrink)?, Ended::Met));
        let mut wait = first(&[], 0);
        wait.shrink = 2;
        let seen = until(&Reads, &wanted("login:"), false, wait, see, |_| ()).unwrap();
        let places: Vec<_> = seen.found.iter().map(|f| f.region.y / 10).collect();
        assert_eq!(places, [3], "{:?}", seen.found);
        assert_eq!(seen.png, Some(png));
    }

    #[test]
    fn a_wait_without_a_picture_ends_when_the_time_is_over() {
        let none = || Waited {
            ended: Ended::Over { moved: vec![] },
            last: None,
            changed: vec![],
        };
        let wait = |mut given: Vec<Waited>| {
            let see = |_| Ok(given.remove(0));
            until(&Reads, &wanted("0k?"), false, first(&[], 9000), see, |_| ()).unwrap()
        };
        let seen = wait(vec![none()]);
        assert_eq!((seen.found, seen.png, seen.nearest), (vec![], None, None));
        // The one that was read last, if the signal is lost after that.
        let png = screen(&[(20, 40, 16)]);
        let seen = wait(vec![gives(&png, Ended::Met), none()]);
        assert_eq!((seen.png, seen.nearest), (Some(png), Some("0k".into())));
        let more = screen(&[(20, 40, 16), (20, 80, 10)]);
        let seen = wait(vec![
            gives(&screen(&[]), Ended::Met),
            gives(&more, Ended::Met),
            none(),
        ]);
        assert_eq!((seen.png, seen.nearest), (Some(more), Some("0k".into())));
    }

    #[test]
    fn the_time_is_over_also_if_the_picture_always_changes() {
        let png = screen(&[(20, 40, 16)]);
        let see = |_| Ok(gives(&png, Ended::Met));
        let seen = until(
            &Reads,
            &wanted("login:"),
            false,
            first(&[], 30),
            see,
            |_| (),
        )
        .unwrap();
        assert_eq!((seen.found, seen.png), (vec![], Some(png.clone())));
        let mut asked = 0;
        let see = |_| {
            asked += 1;
            let ended = match asked {
                1 => Ended::Met,
                _ => Ended::Over { moved: vec![] },
            };
            Ok(gives(&png, ended))
        };
        let seen = until(
            &Reads,
            &wanted("login:"),
            false,
            first(&[], 10_000),
            see,
            |_| (),
        )
        .unwrap();
        assert_eq!((seen.found.len(), asked), (0, 2));
        assert_eq!(seen.nearest, None, "0k is not like it");
    }

    #[test]
    fn a_text_that_came_while_the_last_picture_was_read_is_found() {
        let without = screen(&[(20, 40, 16)]);
        let with = screen(&[(20, 40, 16), (20, 80, 10)]);
        // The time is over once the first picture is read.
        let wait = |text: &str, new, then: Waited| {
            let mut given = vec![then, gives(&without, Ended::Met)];
            let see = |_| Ok(given.pop().unwrap());
            until(&Reads, &wanted(text), new, first(&[], 0), see, |_| ()).unwrap()
        };
        for new in [false, true] {
            let seen = wait("login:", new, gives(&with, Ended::Met));
            assert_eq!(seen.found.len(), 1, "new: {new}");
            assert!(seen.png.as_ref() == Some(&with));
        }
        // If none came, what was read before counts.
        let same = || gives(&without, Ended::Over { moved: vec![] });
        let none = Waited {
            last: None,
            ..same()
        };
        for then in [same(), none] {
            let seen = wait("0k?", false, then);
            assert_eq!((seen.found, seen.nearest), (vec![], Some("0k".into())));
            assert!(seen.png.as_ref() == Some(&without));
        }
        let seen = wait("0k", true, same());
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
    }

    /// Finds [`Reads`]' `login:` at 20, 180, but only in all of a picture of [`covered`].
    struct FindsInAll;

    impl Eyes for FindsInAll {
        fn find(&self, picture: &RgbImage) -> Result<Vec<ocr::Area>, Error> {
            let all = picture.dimensions() == (320, 240);
            let line = ocr::Area {
                x: 18,
                y: 179,
                width: 34,
                height: LOGIN + 2,
            };
            let is_there = all && picture.get_pixel(25, 185)[0] > 200;
            Ok(is_there.then_some(line).into_iter().collect())
        }

        fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error> {
            Reads.read(lines)
        }
    }

    #[test]
    fn a_text_that_was_missed_where_the_picture_changed_is_found_at_the_end() {
        let window = Some([60, 20, 240, 140]);
        let login = (20, 180, LOGIN);
        let with = covered(&[login], window);
        // The first picture, what changed in the second, and that nothing came after it.
        let wait = |text: &str, new, before: &[u8]| {
            let second = Waited {
                changed: vec![region("12,172,46,26")],
                ..gives(&with, Ended::Met)
            };
            let over = Waited {
                changed: vec![],
                ..gives(&with, Ended::Over { moved: vec![] })
            };
            let mut given = vec![over, second, gives(before, Ended::Met)];
            let see = |_| Ok(given.pop().unwrap());
            let first = first(&[], 10_000);
            until(&FindsInAll, &wanted(text), new, first, see, |_| ()).unwrap()
        };
        let without = covered(&[], window);
        for new in [false, true] {
            let seen = wait("login:", new, &without);
            assert_eq!(seen.found.len(), 1, "new: {new}");
            assert!(seen.png.as_ref() == Some(&with));
        }
        let seen = wait("login?", false, &without);
        assert_eq!((seen.found, seen.nearest), (vec![], Some("login:".into())));
        // One that was there before, with something else beside it.
        let before = covered(&[login, (56, 180, 4)], window);
        let seen = wait("login:", true, &before);
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
    }

    /// Finds [`Reads`]' `login:` at 20, 180 in a picture of [`covered`], but only with a
    /// block at 250, 200: what the finder gives changes a bit with all of the picture.
    struct MissesAtFirst;

    impl Eyes for MissesAtFirst {
        fn find(&self, picture: &RgbImage) -> Result<Vec<ocr::Area>, Error> {
            let all = picture.dimensions() == (320, 240);
            let line = ocr::Area {
                x: 18,
                y: 179,
                width: 34,
                height: LOGIN + 2,
            };
            let is_seen = all && picture.get_pixel(255, 205)[0] > 200;
            Ok(is_seen.then_some(line).into_iter().collect())
        }

        fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error> {
            Reads.read(lines)
        }
    }

    #[test]
    fn a_text_that_was_missed_at_first_is_not_new_where_nothing_changed() {
        let window = Some([60, 20, 240, 140]);
        let login = (20, 180, LOGIN);
        let with = covered(&[login, (250, 200, 16)], window);
        let wait = |new| {
            let second = Waited {
                changed: vec![region("242,192,46,32")],
                ..gives(&with, Ended::Met)
            };
            let over = Waited {
                changed: vec![],
                ..gives(&with, Ended::Over { moved: vec![] })
            };
            let mut given = vec![over, second, gives(&covered(&[login], window), Ended::Met)];
            let see = |_| Ok(given.pop().unwrap());
            let first = first(&[], 10_000);
            until(&MissesAtFirst, &wanted("login:"), new, first, see, |_| ()).unwrap()
        };
        assert_eq!(wait(false).found.len(), 1);
        let seen = wait(true);
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
    }

    /// What a wait for a new `login:` sees in these screens, one after the other.
    fn new_in(screens: &[Vec<u8>]) -> Seen {
        let mut left = screens.iter();
        let see = |_| {
            Ok(match left.next() {
                Some(png) => gives(png, Ended::Met),
                None => gives(&screens[screens.len() - 1], Ended::Over { moved: vec![] }),
            })
        };
        until(
            &Reads,
            &wanted("login:"),
            true,
            first(&[], 10_000),
            see,
            |_| (),
        )
        .unwrap()
    }

    #[test]
    fn a_new_text_is_not_one_that_was_there() {
        let old = [(20, 100, 10), (20, 130, 16)];
        let seen = new_in(&[screen(&old), screen(&[old[0], old[1], (20, 160, 10)])]);
        let places: Vec<_> = seen.found.iter().map(|f| f.region.y / 10).collect();
        assert_eq!(places, [15], "{:?}", seen.found);
        assert_eq!(seen.before.len(), 1);
    }

    #[test]
    fn a_text_that_only_scrolled_is_not_new() {
        let before = screen(&[(20, 40, 16), (20, 100, 10), (20, 130, 16), (20, 160, 18)]);
        let scrolled = screen(&[(20, 70, 10), (20, 100, 16), (20, 130, 18), (20, 160, 16)]);
        let seen = new_in(&[before.clone(), scrolled.clone()]);
        assert_eq!(seen.found, []);
        assert_eq!(seen.before[0].region.y / 10, 6, "where it is now");
        // Where the old one was, after what is beside it scrolled away.
        let again = screen(&[(20, 40, 10), (20, 70, 16), (20, 100, 10), (20, 130, 18)]);
        let seen = new_in(&[before, scrolled, again]);
        let places: Vec<_> = seen.found.iter().map(|f| f.region.y / 10).collect();
        assert_eq!(places, [9], "{:?}", seen.found);
    }

    /// A console with these lines, the first at the top.
    fn console(lines: &[u32]) -> Vec<u8> {
        let places = (0..).zip(lines).map(|(i, high)| (20, 2 + i * 30, *high));
        screen(&places.collect::<Vec<_>>())
    }

    #[test]
    fn a_new_text_is_found_in_a_full_console_that_repeats_itself() {
        let output = [
            LOGIN, RUN, 16, LOGIN, RUN, 16, LOGIN, RUN, 16, LOGIN, PROMPT,
        ];
        let seen = new_in(&[console(&output[..8]), console(&output[3..])]);
        let places: Vec<_> = seen.found.iter().map(|f| f.region.y / 30).collect();
        assert_eq!(places, [6], "{:?}", seen.before);
    }

    #[test]
    fn an_old_text_is_not_new_in_a_full_console_that_repeats_itself() {
        let run = [RUN, 16, 16, 16, 16, 16, LOGIN];
        // All of the last run but its end.
        let output = [run, run].concat();
        let seen = new_in(&[console(&output[..8]), console(&output[5..13])]);
        assert_eq!(seen.found, []);
        assert_eq!(seen.before.len(), 1);
    }

    #[test]
    fn a_text_that_moves_down_is_not_new() {
        let log = [PROMPT, RUN, 16, LOGIN, 16, RUN];
        let seen = new_in(&[console(&log[1..]), console(&log)]);
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
    }

    #[test]
    fn a_text_that_was_covered_is_not_new() {
        let text = [(20, 100, 10), (20, 130, 16), (20, 160, 16), (20, 190, 16)];
        let window = covered(&text, Some([10, 80, 200, 60]));
        let seen = new_in(&[screen(&text), window.clone(), screen(&text)]);
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
        // Also if there is a new one below it after that.
        let more = [&text[..], &[(20, 220, 10)]].concat();
        let seen = new_in(&[screen(&text), window, screen(&more)]);
        let places: Vec<_> = seen.found.iter().map(|f| f.region.y / 10).collect();
        assert_eq!(places, [21], "{:?}", seen.found);
    }

    #[test]
    fn a_text_that_only_the_reader_lost_is_not_new() {
        // What is beside it makes the line higher, which reads as something else.
        let text = [(20, 100, 10), (20, 130, 16)];
        let beside = [text[0], (60, 98, 16), text[1]];
        let seen = new_in(&[screen(&text), screen(&beside), screen(&text)]);
        assert_eq!((seen.found.len(), seen.before.len()), (0, 1));
    }

    #[test]
    fn a_text_that_went_away_can_come_again() {
        let with = screen(&[(20, 100, 10), (20, 130, 16)]);
        let seen = new_in(&[with.clone(), screen(&[(20, 130, 16)]), with]);
        assert_eq!((seen.found.len(), seen.before.len()), (1, 0));
    }

    #[test]
    fn a_text_is_printed_by_lines_or_with_its_places() {
        let png = screen(&[(20, 40, 16), (200, 40, 16), (20, 80, 10)]);
        let pages = Pages::read(&Reads, &png, Some(region("1000,500,320,240"))).unwrap();
        assert_eq!(pages.text(), "0k 0k\nlogin:\n");
        let json: serde_json::Value = serde_json::from_str(&pages.json()).unwrap();
        let last = &json["pieces"][2];
        assert_eq!(
            (&last["text"], &last["confidence"]),
            (&json!("login:"), &json!(0.99))
        );
        assert_eq!(last["region"]["y"].as_u64().unwrap() / 10, 57);
    }

    #[test]
    fn a_part_of_the_last_picture_can_be_saved() {
        let png = screen(&[(20, 40, 16)]);
        assert_eq!(cut(&png, None, 1), Ok(png.clone()));
        let part = cut(&png, Some(region("20,40,30,16")), 2).unwrap();
        assert_eq!(Image::from_png(&part).unwrap().size(), (15, 8));
        assert!(
            cut(&png, Some(region("300,0,30,10")), 1).is_err(),
            "outside"
        );
    }
}
