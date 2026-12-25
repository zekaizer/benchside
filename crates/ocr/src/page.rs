//! The text of a picture that changes: only what is new is read again.

use image::RgbImage;
use image::imageops;

use crate::{Area, Error, find};

/// A letter that was read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letter {
    pub letter: char,
    /// About its middle, in pixels from the left edge of its piece.
    pub at: f32,
}

/// A line of text, or a part of one with a wide gap beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub area: Area,
    /// Spaces too.
    pub letters: Vec<Letter>,
    /// Of the letter that is the least sure, 0 to 1.
    pub confidence: f32,
    pub steps: Steps,
}

impl Piece {
    pub fn text(&self) -> String {
        self.letters.iter().map(|l| l.letter).collect()
    }
}

/// What was read in one picture of a line.
#[derive(Debug, Clone)]
pub struct Read {
    pub letters: Vec<Letter>,
    pub confidence: f32,
    pub steps: Steps,
}

/// What a line can be, step by step from its left end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Steps {
    /// Pixels from one to the next.
    pub wide: f32,
    /// At each step the letters that are possible at all, or none, with the natural
    /// logarithm of how likely that is. A letter can go on for several steps.
    pub likely: Vec<Vec<(Option<char>, f32)>>,
}

/// How much of a picture had to be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Looked {
    pub lines_read: u64,
    /// Those that look as they did before.
    pub lines_kept: u64,
}

/// What finds and reads text.
pub trait Eyes {
    fn find(&self, picture: &RgbImage) -> Result<Vec<Area>, Error>;
    /// One of every line.
    fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error>;
}

/// Steps per channel that a pixel may change by itself.
pub const ALIKE: u8 = 8;
/// Around a part in which text is looked for, so that its edges are seen.
const MARGIN: u32 = 16;

#[derive(Default)]
pub struct Page {
    /// What `pieces` are of.
    picture: RgbImage,
    plain: bool,
    pieces: Vec<Piece>,
}

impl Page {
    /// Read `picture`. `changed`: all the parts in which it is not like the one before.
    pub fn look(
        &mut self,
        eyes: &impl Eyes,
        picture: RgbImage,
        changed: &[Area],
    ) -> Result<Looked, Error> {
        let plain = find::plain(&picture);
        let comparable = !plain && !self.plain && self.picture.dimensions() == picture.dimensions();
        let consoles = match plain {
            true => vec![Area::between((0, 0), picture.dimensions())],
            false => find::consoles(&picture),
        };
        let in_console = |a: &Area| consoles.iter().any(|c| c.holds(a.middle()));
        let others = match comparable {
            _ if plain => vec![],
            true => self.find_again(eyes, &picture, changed, &consoles)?,
            false => eyes.find(&picture)?,
        };
        let others = others.into_iter().filter(|a| !in_console(a));
        let lines = consoles.iter().flat_map(|c| {
            let part = imageops::crop_imm(&picture, c.x, c.y, c.width, c.height).to_image();
            let placed = |a: Area| Area {
                x: a.x + c.x,
                y: a.y + c.y,
                ..a
            };
            find::lines(&part).into_iter().map(placed)
        });
        let areas: Vec<Area> = others.chain(lines).collect();
        let areas = areas.into_iter().filter(|a| a.width > 0 && a.height > 0);
        let (mut pieces, mut new) = (Vec::new(), Vec::new());
        for area in areas {
            let before = self
                .pieces
                .iter()
                .find(|p| self.shows(&p.area, &picture, &area));
            match before {
                Some(piece) => pieces.push(Piece {
                    area,
                    ..piece.clone()
                }),
                None => new.push(area),
            }
        }
        let looked = Looked {
            lines_read: new.len() as u64,
            lines_kept: pieces.len() as u64,
        };
        let cut = |a: &Area| imageops::crop_imm(&picture, a.x, a.y, a.width, a.height).to_image();
        let lines: Vec<RgbImage> = new.iter().map(cut).collect();
        let read = new.into_iter().zip(eyes.read(&lines)?);
        pieces.extend(read.map(|(area, read)| Piece {
            area,
            letters: read.letters,
            confidence: read.confidence,
            steps: read.steps,
        }));
        *self = Page {
            picture,
            plain,
            pieces,
        };
        Ok(looked)
    }

    /// The lines of `picture`, looked for only around what `changed` outside of `consoles`.
    fn find_again(
        &self,
        eyes: &impl Eyes,
        picture: &RgbImage,
        changed: &[Area],
        consoles: &[Area],
    ) -> Result<Vec<Area>, Error> {
        let changed = changed
            .iter()
            .filter(|a| !consoles.iter().any(|c| c.with(a) == *c));
        let before = || self.pieces.iter().map(|p| p.area);
        // With all of the lines that they touch, and apart from each other.
        let mut parts: Vec<Area> = Vec::new();
        for part in changed {
            let mut part = *part;
            loop {
                let line = || before().find(|a| a.touches(&part) && part.with(a) != part);
                let other = parts.iter().position(|p| p.touches(&part));
                let more = other.map(|i| parts.swap_remove(i)).or_else(line);
                let Some(more) = more else { break };
                part = part.with(&more);
            }
            parts.push(part);
        }
        let kept = before().filter(|a| !parts.iter().any(|p| p.touches(a)));
        let mut areas: Vec<Area> = kept.collect();
        for part in &parts {
            let (x, width) = widened(part.x, part.width, picture.width());
            let (y, height) = widened(part.y, part.height, picture.height());
            let around = imageops::crop_imm(picture, x, y, width, height).to_image();
            let found = eyes.find(&around)?.into_iter().map(|a| Area {
                x: a.x + x,
                y: a.y + y,
                ..a
            });
            areas.extend(found.filter(|a| part.holds(a.middle())));
        }
        Ok(areas)
    }

    /// Whether the line at `before` looks like the one at `now` in `picture`.
    fn shows(&self, before: &Area, picture: &RgbImage, now: &Area) -> bool {
        (before.width, before.height) == (now.width, now.height)
            && (0..now.height).all(|y| {
                let row = |picture: &RgbImage, area: &Area| {
                    let start = ((area.y + y) * picture.width() + area.x) as usize * 3;
                    start..start + area.width as usize * 3
                };
                let a = &self.picture.as_raw()[row(&self.picture, before)];
                let b = &picture.as_raw()[row(picture, now)];
                a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= ALIKE)
            })
    }

    /// Some may have no letter.
    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }
}

/// `size` pixels from `start` with [`MARGIN`] around, and a multiple of 32 of them if
/// there are so many in `all`.
fn widened(start: u32, size: u32, all: u32) -> (u32, u32) {
    let wide = (size + 2 * MARGIN).next_multiple_of(32).min(all);
    let start = start.saturating_sub((wide - size) / 2);
    (start.min(all - wide), wide)
}

/// The pieces that are beside each other, from the top to the bottom, each row from left
/// to right.
pub fn rows(pieces: &[Piece]) -> Vec<Vec<&Piece>> {
    let mut sorted: Vec<&Piece> = pieces.iter().filter(|p| !p.letters.is_empty()).collect();
    sorted.sort_by_key(|p| p.area.middle().1);
    let mut rows: Vec<Vec<&Piece>> = Vec::new();
    for piece in sorted {
        let beside = |first: &Piece| {
            let apart = piece.area.middle().1.abs_diff(first.area.middle().1);
            apart * 2 < piece.area.height.min(first.area.height)
        };
        match rows.last_mut() {
            Some(row) if beside(row[0]) => row.push(piece),
            _ => rows.push(vec![piece]),
        }
    }
    for row in &mut rows {
        row.sort_by_key(|p| p.area.x);
    }
    rows
}

/// The text of a row.
pub fn text(row: &[&Piece]) -> String {
    let texts: Vec<String> = row.iter().map(|piece| piece.text()).collect();
    texts.join(" ")
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::find::tests::write;

    /// Reads the number of letters that [`write`] made, and notes what it was given.
    #[derive(Default)]
    struct Counting {
        found: RefCell<Vec<(u32, u32)>>,
        read: RefCell<usize>,
    }

    impl Eyes for Counting {
        fn find(&self, picture: &RgbImage) -> Result<Vec<Area>, Error> {
            self.found.borrow_mut().push(picture.dimensions());
            Ok(find::lines(picture))
        }

        fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error> {
            *self.read.borrow_mut() += lines.len();
            let count = |line: &RgbImage| {
                let middle = line.height() / 2;
                (0..line.width())
                    .filter(|&x| line.get_pixel(x, middle)[0] > 200)
                    .count()
            };
            Ok(lines
                .iter()
                .map(|line| read_as(&count(line).to_string()))
                .collect())
        }
    }

    fn read_as(text: &str) -> Read {
        let letters = (0..).zip(text.chars());
        Read {
            letters: letters
                .map(|(i, letter)| Letter {
                    letter,
                    at: i as f32 * 10.0 + 5.0,
                })
                .collect(),
            confidence: 1.0,
            steps: Steps::default(),
        }
    }

    /// Its letters are 10 pixels apart.
    pub fn piece(text: &str, (x, y): (u32, u32)) -> Piece {
        let Read {
            letters,
            confidence,
            steps,
        } = read_as(text);
        Piece {
            area: Area {
                x,
                y,
                width: letters.len() as u32 * 10,
                height: 20,
            },
            letters,
            confidence,
            steps,
        }
    }

    fn texts(page: &Page) -> Vec<String> {
        rows(page.pieces()).iter().map(|row| text(row)).collect()
    }

    fn console(lines: &[u32]) -> RgbImage {
        let mut picture = RgbImage::new(600, 400);
        for (i, letters) in (0..).zip(lines) {
            write(&mut picture, (4, 10 + i * 20), 12, *letters);
        }
        picture
    }

    #[test]
    fn a_line_that_was_there_is_not_read_again() {
        let (eyes, mut page) = (Counting::default(), Page::default());
        let first = page.look(&eyes, console(&[3, 4, 5]), &[]).unwrap();
        assert_eq!((first.lines_read, first.lines_kept), (3, 0));
        assert_eq!(texts(&page), ["3", "4", "5"]);
        assert_eq!(*eyes.read.borrow(), 3);
        let all = [Area::between((0, 0), (600, 400))];
        // Scrolled by a line, with a new one at the end.
        let again = page.look(&eyes, console(&[4, 5, 6]), &all).unwrap();
        assert_eq!((again.lines_read, again.lines_kept), (1, 2));
        assert_eq!(texts(&page), ["4", "5", "6"]);
        assert_eq!(*eyes.read.borrow(), 4);
        assert!(eyes.found.borrow().is_empty(), "no model for one colour");
    }

    /// Two colours, so that it is not plain.
    fn desktop(left: u32, right: u32) -> RgbImage {
        let mut picture = RgbImage::new(960, 640);
        for (_, y, pixel) in picture.enumerate_pixels_mut() {
            *pixel = if y >= 400 {
                image::Rgb([90, 20, 20])
            } else {
                *pixel
            };
        }
        write(&mut picture, (10, 100), 12, left);
        write(&mut picture, (500, 100), 12, right);
        picture
    }

    #[test]
    fn text_is_looked_for_only_where_something_changed() {
        let (eyes, mut page) = (Counting::default(), Page::default());
        page.look(&eyes, desktop(3, 9), &[]).unwrap();
        assert_eq!(texts(&page), ["3 9"]);
        // Two letters more, so that only these are in the part that changed.
        let changed = [Area::between((34, 100), (50, 112))];
        page.look(&eyes, desktop(5, 9), &changed).unwrap();
        assert_eq!(texts(&page), ["5 9"], "with the letters that were there");
        assert_eq!(*eyes.read.borrow(), 3);
        let looked = eyes.found.borrow()[1..].to_vec();
        assert_eq!(looked.len(), 1);
        assert!(looked[0].0 <= 128 && looked[0].1 <= 64, "{looked:?}");
        assert!(looked[0].0 % 32 == 0 && looked[0].1 % 32 == 0, "{looked:?}");
        let gone = [Area::between((10, 100), (50, 112))];
        page.look(&eyes, desktop(0, 9), &gone).unwrap();
        assert_eq!(texts(&page), ["9"]);
    }

    #[test]
    fn a_line_between_parts_that_changed_is_not_lost() {
        let (eyes, mut page) = (Counting::default(), Page::default());
        page.look(&eyes, desktop(9, 0), &[]).unwrap();
        assert_eq!(texts(&page), ["9"]);
        // It is beside each of them, but in the part that they make together.
        let changed = [
            Area::between((0, 60), (20, 98)),
            Area::between((2, 90), (6, 130)),
        ];
        page.look(&eyes, desktop(9, 0), &changed).unwrap();
        assert_eq!(texts(&page), ["9"]);
    }

    #[test]
    fn a_console_in_a_window_is_read_without_the_finder() {
        let (eyes, mut page) = (Counting::default(), Page::default());
        let screen = |lines: &[u32]| {
            let mut picture = desktop(0, 9);
            let window = imageops::crop_imm(&console(lines), 0, 0, 400, 220).to_image();
            imageops::replace(&mut picture, &window, 40, 410);
            picture
        };
        let lines = [30, 12, 25, 18, 31, 22, 15, 28, 19];
        page.look(&eyes, screen(&lines), &[]).unwrap();
        let read = |lines: &[u32]| lines.iter().map(u32::to_string).collect::<Vec<_>>();
        assert_eq!(texts(&page)[1..], read(&lines));
        let more = [&lines[..], &[11]].concat();
        let changed = [Area::between((44, 600), (140, 612))];
        page.look(&eyes, screen(&more), &changed).unwrap();
        assert_eq!(texts(&page)[1..], read(&more));
        assert_eq!(eyes.found.borrow().len(), 1, "only for the first picture");
        assert_eq!(*eyes.read.borrow(), 11, "a line is read once");
    }

    #[test]
    fn a_picture_of_another_size_is_read_anew() {
        let (eyes, mut page) = (Counting::default(), Page::default());
        page.look(&eyes, desktop(3, 9), &[]).unwrap();
        let smaller = imageops::crop_imm(&desktop(4, 0), 0, 0, 400, 600).to_image();
        page.look(&eyes, smaller, &[]).unwrap();
        assert_eq!(texts(&page), ["4"]);
    }

    #[test]
    fn what_is_beside_each_other_is_one_row() {
        let pieces = [
            piece("below", (0, 40)),
            piece("right", (200, 3)),
            piece("left", (0, 0)),
        ];
        let rows = rows(&pieces);
        let texts: Vec<_> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(texts, ["left right", "below"]);
    }
}
