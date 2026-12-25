//! Reads the text in pictures of the target (ADR 0006). The owner gives the pictures and
//! tells when they change.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use device::bars::Area;
use ipc::{Condition, Ended, Reading, Region, Wait, Waited};
use ocr::{Error, Eyes, Looked, Models, Page, Piece, Script, Wanted};
use serde_json::json;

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
    /// In this nothing is read.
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
    /// The last picture that was read.
    pub png: Vec<u8>,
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

    /// Read what `changed` in the target's picture.
    fn look(&mut self, eyes: &impl Eyes, png: &[u8], changed: &[Region]) -> Result<(), String> {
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
        Ok(())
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

    /// With their places in the target's picture.
    fn pieces(&self) -> impl Iterator<Item = Vec<Piece>> {
        let ignored = |piece: &Piece| {
            let middle = piece.area.middle();
            self.ignored.iter().any(|i| area_of(i).holds(middle))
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

    fn find(&self, wanted: &Wanted) -> Vec<Found> {
        let found = self.pieces().flat_map(|pieces| wanted.find(&pieces));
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
/// does not count. `tell` gets what is for the diagnostic values.
pub fn until(
    eyes: &impl Eyes,
    wanted: &Wanted,
    new: bool,
    first: Wait,
    mut see: impl FnMut(Wait) -> Result<Waited, String>,
    mut tell: impl FnMut(Reading),
) -> Result<Seen, String> {
    let begun = Instant::now();
    let timeout = Duration::from_millis(first.timeout_ms);
    let regions: Vec<Region> = first.regions.iter().map(|r| r.region).collect();
    let mut pages = Pages::new(&regions, &first.ignored);
    // What was read last, and which of what was found there is old.
    let (mut pieces, mut before) = (Vec::new(), None::<Vec<Found>>);
    let mut wait = first;
    let mut pictures = 0;
    let waited_for = |found: bool, pictures| Reading::Waited {
        found,
        ms: begun.elapsed().as_millis() as u64,
        pictures,
    };
    loop {
        let waited = see(wait.clone())?;
        let last = waited.last.ok_or("the owner gave no picture")?;
        if waited.ended != Ended::Met {
            tell(waited_for(false, pictures));
            return Ok(Seen {
                found: vec![],
                before: before.unwrap_or_default(),
                nearest: wanted.nearest(&pieces),
                png: last.png,
            });
        }
        // The first time everything is new, whatever it says.
        pages.look(eyes, &last.png, &waited.changed)?;
        tell(pages.told(pictures == 0));
        pictures += 1;
        let now: Vec<Piece> = pages.pieces().flatten().collect();
        let mut found = pages.find(wanted);
        if new {
            let old = |f: &mut Found| {
                let up = scrolled(&pieces, &now, &f.region);
                let was =
                    |b: &Found| near(b.region.y, f.region.y, up) && near(b.region.x, f.region.x, 0);
                before.as_ref().is_none_or(|b| b.iter().any(was))
            };
            before = Some(found.extract_if(.., old).collect());
        }
        pieces = now;
        let left = timeout.saturating_sub(begun.elapsed());
        if !found.is_empty() || left.is_zero() {
            tell(waited_for(!found.is_empty(), pictures));
            let nearest = match found[..] {
                [] => wanted.nearest(&pieces),
                _ => None,
            };
            return Ok(Seen {
                found,
                before: before.unwrap_or_default(),
                nearest,
                png: last.png,
            });
        }
        wait.timeout_ms = left.as_millis() as u64;
        wait.condition = Condition::Differs {
            png: last.png,
            still_ms: 0,
        };
    }
}

/// Whether `before` is `up` pixels below `now`, as exactly as a place is read.
fn near(before: u32, now: u32, up: i64) -> bool {
    (i64::from(before) - i64::from(now) - up).abs() <= 4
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

/// How far the text at `place` in `now` has moved up since `before`, by the lines that
/// begin where its line begins: those of the same window.
fn scrolled(before: &[Piece], now: &[Piece], place: &Region) -> i64 {
    let middle = area_of(place).middle();
    let Some(line) = now.iter().find(|p| p.area.holds(middle)) else {
        return 0;
    };
    // Their middles and heights, from the top to the bottom.
    let column = |pieces: &[Piece]| -> Vec<(i64, i64, String)> {
        let beside = pieces.iter().filter(|p| near(p.area.x, line.area.x, 0));
        let line = |p: &Piece| (p.area.middle().1.into(), p.area.height.into(), p.text());
        let mut lines: Vec<_> = beside.map(line).collect();
        lines.sort();
        lines
    };
    let (before, now) = (column(before), column(now));
    let (from, to) = (
        before.first().map_or(0, |b| b.0),
        before.last().map_or(0, |b| b.0),
    );
    let judge = |up: i64| {
        let (mut agree, mut against) = (0, 0);
        for (y, high, text) in &now {
            let there = |(was, h, _): &&(i64, i64, String)| (was - y - up).abs() * 2 < *h.min(high);
            match before.iter().find(there) {
                Some((.., was)) if was == text => agree += 1,
                // Above the first line and below the last one there is room for more.
                None if !(from..=to).contains(&(y + up)) => {}
                _ => against += 1,
            }
        }
        Move { up, agree, against }
    };
    let mut distances = BTreeSet::from([0]);
    for (y, _, text) in &now {
        let same = before.iter().filter(|(.., was)| was == text);
        distances.extend(same.map(|(was, ..)| was - y));
    }
    let moves: Vec<Move> = distances.into_iter().map(judge).collect();
    // Output that repeats itself agrees with several: it is the one that the least speaks
    // against, and rather up than down, as new lines come at the lower end.
    let sure = moves
        .iter()
        .filter(|m| m.agree >= ENOUGH && m.agree > m.against);
    let sure = sure.min_by_key(|m| (m.against, m.up < 0, Reverse(m.agree), m.up.abs()));
    let likely = |m: &&Move| (m.agree as i64 - m.against as i64, m.up >= 0, -m.up.abs());
    sure.or(moves.iter().max_by_key(likely)).map_or(0, |m| m.up)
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
    use ocr::{Letter, Read, RgbImage};

    use super::*;

    /// Reads the rows of [`screen`] by how high they are.
    struct Reads;

    const LOGIN: u32 = 10;
    const RUN: u32 = 20;
    const PROMPT: u32 = 24;

    impl Eyes for Reads {
        fn find(&self, _: &RgbImage) -> Result<Vec<ocr::Area>, Error> {
            unreachable!("one colour")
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
        let (width, height) = (320, 240);
        let yuy2 = (0..height).flat_map(|y| {
            (0..width).flat_map(move |x| {
                let ink = blocks.iter().any(|&(left, top, high)| {
                    (left..left + 30).contains(&x) && (top..top + high).contains(&y)
                });
                [if ink { 235 } else { 16 }, 128]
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
        assert_eq!(seen.png, screens[1]);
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
        assert_eq!((seen.found, seen.png), (vec![], png.clone()));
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
