//! Looks for a text in what was read, or in what could be there as well. Letters that look
//! alike are taken as the same, as the models mix them up.

use std::ops::Range;

use crate::Area;
use crate::models::{UNLIKELY, hangul};
use crate::page::{Letter, Piece, rows, text};

/// A text to look for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Without its spaces.
    text: String,
    signs: Vec<Sign>,
}

/// A letter to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sign {
    /// As [`fold`] gives it.
    folded: char,
    is_digit: bool,
    /// A space is before it.
    apart: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub area: Area,
    /// As it was read, without the spaces.
    pub text: String,
    /// All of the row that it is in.
    pub line: String,
}

/// What `letter` is compared as: nothing for a space, the same for letters that look
/// alike, in upper or lower case.
fn fold(letter: char) -> Vec<char> {
    let same = match letter {
        c if c.is_whitespace() => "",
        'O' | 'o' => "0",
        'I' | 'i' | 'L' | 'l' | '|' | '!' => "1",
        '₩' => "\\",
        '’' | '‘' | '`' => "'",
        '“' | '”' => "\"",
        '–' | '—' | '−' => "-",
        '…' => "...",
        c => return c.to_lowercase().collect(),
    };
    same.chars().collect()
}

/// Whether `read` can be `wanted`, both as [`fold`] gives them. Korean Windows draws a
/// backslash as ₩, which the models do not know.
fn alike(wanted: char, read: char) -> bool {
    wanted == read || (wanted == '\\' && matches!(read, 'w' | '#'))
}

/// A text is there if it is at least this likely, as the natural logarithm against what
/// was read in its place: here 1 to 150.
const LIKELY: f32 = -5.0;

impl Wanted {
    /// An error in words if it has no letter, or one that is never read.
    pub fn new(text: &str) -> Result<Wanted, String> {
        let mut signs = Vec::new();
        let mut apart = false;
        for letter in text.chars() {
            signs.extend(fold(letter).into_iter().map(|folded| Sign {
                folded,
                is_digit: letter.is_ascii_digit(),
                apart,
            }));
            apart = letter.is_whitespace();
        }
        if signs.is_empty() {
            return Err("write the text to look for".into());
        }
        let mut folded = signs.iter().map(|s| s.folded);
        if let Some(never) = folded.find(|c| !crate::models::known(*c)) {
            return Err(format!(
                "{never} is never read: only ASCII, Korean, ₩, ° and …"
            ));
        }
        Ok(Wanted {
            text: text.split_whitespace().collect(),
            signs,
        })
    }

    /// Whether [`crate::Script::Korean`] is needed to find it.
    pub fn korean(&self) -> bool {
        self.text.chars().any(hangul)
    }

    /// Whether `read` is the same letter by letter, without the spaces.
    pub fn exactly(&self, read: &str) -> bool {
        read == self.text
    }

    /// Where it is in a row, from the top to the bottom.
    pub fn find(&self, pieces: &[Piece]) -> Vec<Found> {
        // Korean only beside Korean: an icon or a Latin letter is a bit like a syllable.
        let can_be_in =
            |piece: &Piece| !self.korean() || piece.letters.iter().any(|l| hangul(l.letter));
        let mut found = Vec::new();
        for row in rows(pieces) {
            let line = text(&row);
            let read = self.find_in(&row, &line);
            for piece in row {
                if can_be_in(piece)
                    && !read.iter().any(|f| f.area.touches(&piece.area))
                    && let Some(place) = self.likely_in(piece)
                {
                    let likely = piece.between(place, &line);
                    // Where no letter was read is an icon or an edge, not a text.
                    if !likely.text.is_empty() {
                        found.push(likely);
                    }
                }
            }
            found.extend(read);
        }
        found
    }

    /// The row that has the most of it, if that is at least half of its letters.
    pub fn nearest(&self, pieces: &[Piece]) -> Option<String> {
        let lines = rows(pieces).into_iter().map(|row| text(&row));
        let lines = lines.map(|line| (self.letters_off(&line), line));
        let (off, line) = lines.min_by_key(|(off, _)| *off)?;
        (off * 2 <= self.signs.len()).then_some(line)
    }

    /// How many letters have to be put in, left out or changed for this text to be in
    /// `line`.
    fn letters_off(&self, line: &str) -> usize {
        // For each number of letters of the text, what it takes to end with them here.
        let mut off: Vec<usize> = (0..=self.signs.len()).collect();
        let mut least = self.signs.len();
        for read in line.chars().flat_map(fold) {
            let mut before = off[0];
            for (i, wanted) in (1..).zip(&self.signs) {
                let changed = before + usize::from(!alike(wanted.folded, read));
                before = off[i];
                off[i] = changed.min(off[i] + 1).min(off[i - 1] + 1);
            }
            least = least.min(off[self.signs.len()]);
        }
        least
    }

    /// The part of `piece`, from one pixel to another, that is likely enough this text.
    fn likely_in(&self, piece: &Piece) -> Option<Range<f32>> {
        let is_whole = |place: &Range<f32>| {
            let letter = |l: &Letter| l.letter;
            let mut letters = piece.letters.iter();
            let before = letters.clone().take_while(|l| l.at < place.start).last();
            let behind = letters.find(|l| l.at >= place.end);
            self.is_whole(before.map(letter), behind.map(letter))
        };
        let likely = |in_words| {
            let place = self.likely(piece, in_words);
            place.filter(|(_, likely)| *likely >= LIKELY)
        };
        let whole = || likely(false).filter(|(place, _)| is_whole(place));
        likely(true).or_else(whole).map(|(place, _)| place)
    }

    /// The part of `piece` that is this text with the highest likelihood, from one pixel
    /// to another, and the natural logarithm of it against that of what was read there.
    /// `in_words`: with a space only where the text has one, and digits only for digits.
    fn likely(&self, piece: &Piece, in_words: bool) -> Option<(Range<f32>, f32)> {
        // For each letter of the text the best way to be in it at this step, and the best
        // to be in the gap behind it: how likely, and the step at which the text began.
        let never = (f32::NEG_INFINITY, 0);
        let (mut within, mut behind) =
            (vec![never; self.signs.len()], vec![never; self.signs.len()]);
        let better = |a: (f32, usize), b: (f32, usize)| if b.0 > a.0 { b } else { a };
        let mut best = (never, 0);
        for (step, possible) in piece.steps.likely.iter().enumerate() {
            let of = |fits: &dyn Fn(Option<char>) -> bool| {
                let fitting = possible.iter().filter(|(letter, _)| fits(*letter));
                fitting
                    .map(|(_, likely)| *likely)
                    .fold(f32::NEG_INFINITY, f32::max)
            };
            // Finite, as nothing may be possible here.
            let read = of(&|_| true).max(UNLIKELY.ln());
            let gap = of(&|letter| letter.is_none()) - read;
            let space = of(&|letter| letter.is_none_or(char::is_whitespace)) - read;
            // What was read with a space in it is not one number.
            let in_number = match of(&|letter| letter.is_some_and(char::is_whitespace)) < read {
                true => gap,
                false => f32::NEG_INFINITY,
            };
            // From the last to the first, as each needs what the one before it was.
            for (i, &wanted) in self.signs.iter().enumerate().rev() {
                let begun = match i.checked_sub(1) {
                    None => (0.0, step),
                    Some(before) if self.signs[before].folded == wanted.folded => behind[before],
                    Some(before) => better(behind[before], within[before]),
                };
                let fits = |l: char| match in_words {
                    true => wanted.is(l),
                    false => wanted.is_like(l),
                };
                let letter = of(&|letter| letter.is_some_and(fits)) - read;
                let gone_on = better(behind[i], within[i]);
                let gap = match self.signs.get(i + 1) {
                    Some(next) if next.apart => space,
                    Some(next) if wanted.in_number_with(next) => in_number,
                    Some(_) if !in_words => space,
                    _ => gap,
                };
                behind[i] = (gone_on.0 + gap, gone_on.1);
                let begun = better(within[i], begun);
                within[i] = (begun.0 + letter, begun.1);
            }
            let whole = within[within.len() - 1];
            if whole.0 > best.0.0 {
                best = (whole, step + 1);
            }
        }
        let ((likely, start), end) = best;
        let at = |step: usize| step as f32 * piece.steps.wide;
        likely.is_finite().then(|| (at(start)..at(end), likely))
    }

    /// Whether it does not begin or end within a word, with these letters beside it.
    fn is_whole(&self, before: Option<char>, behind: Option<char>) -> bool {
        let goes_on = |sign: Option<&Sign>, beside: Option<char>| {
            sign.is_some_and(|s| s.folded.is_alphanumeric())
                && beside.is_some_and(char::is_alphanumeric)
        };
        !goes_on(self.signs.first(), before) && !goes_on(self.signs.last(), behind)
    }

    /// The letters that were read at `places` with a space between them where the text has
    /// none.
    fn split(
        &self,
        row: &[&Piece],
        places: &[(usize, usize)],
    ) -> impl Iterator<Item = (&Sign, &Sign)> {
        let apart = |(p, l): (usize, usize), (q, m): (usize, usize)| {
            let mut between = row[p].letters.iter().take(m).skip(l);
            p != q || between.any(|l| l.letter.is_whitespace())
        };
        let pairs = self.signs.windows(2).zip(places.windows(2));
        pairs
            .filter(move |(signs, at)| !signs[1].apart && apart(at[0], at[1]))
            .map(|(signs, _)| (&signs[0], &signs[1]))
    }

    /// Whether what was read at `places` can be a part of a word, or of several: with no
    /// space where the text has none, and digits only for digits.
    fn is_in_words(&self, row: &[&Piece], places: &[(usize, usize)]) -> bool {
        if self.split(row, places).next().is_some() {
            return false;
        }
        let other_kind = places
            .iter()
            .zip(&self.signs)
            .filter_map(|(&(p, l), sign)| {
                let read = row[p].letters[l];
                (read.letter.is_ascii_digit() != sign.is_digit).then(|| row[p].likely(read, sign))
            });
        other_kind.sum::<f32>() >= LIKELY
    }

    fn find_in(&self, row: &[&Piece], line: &str) -> Vec<Found> {
        // Every letter as it is compared, and which one of which piece it is.
        let folded: Vec<(char, usize, usize)> = (0..)
            .zip(row)
            .flat_map(|(p, piece)| {
                (0..)
                    .zip(&piece.letters)
                    .map(move |(l, letter)| (p, l, letter))
            })
            .flat_map(|(p, l, letter)| fold(letter.letter).into_iter().map(move |c| (c, p, l)))
            .collect();
        let mut found = Vec::new();
        let mut at = 0;
        while let Some(part) = folded.get(at..at + self.signs.len()) {
            let same =
                |((read, ..), wanted): (&(char, usize, usize), &Sign)| alike(wanted.folded, *read);
            let (_, first, from) = part[0];
            let (_, last, to) = part[part.len() - 1];
            let places = part.iter().map(|&(_, p, l)| (p, l));
            let letter = |piece: usize, l: usize| row[piece].letters.get(l).map(|l| l.letter);
            let before = from.checked_sub(1).and_then(|l| letter(first, l));
            let behind = letter(last, to + 1);
            let places: Vec<_> = places.collect();
            if !part.iter().zip(&self.signs).all(same)
                || self.split(row, &places).any(|(a, b)| a.in_number_with(b))
                || !(self.is_whole(before, behind) || self.is_in_words(row, &places))
            {
                at += 1;
                continue;
            }
            at += part.len();
            let mut area = row[first].part(from, if first == last { to } else { usize::MAX });
            let mut text = String::new();
            for (p, piece) in (first..).zip(&row[first..=last]) {
                let start = if p == first { from } else { 0 };
                let end = if p == last { to } else { usize::MAX };
                area = area.with(&piece.part(start, end));
                let letters = (0..)
                    .zip(&piece.letters)
                    .filter(|(i, _)| (start..=end).contains(i));
                text.extend(
                    letters
                        .map(|(_, l)| l.letter)
                        .filter(|c| !c.is_whitespace()),
                );
            }
            found.push(Found {
                area,
                text,
                line: line.into(),
            });
        }
        found
    }
}

impl Sign {
    /// Whether they are of one number: what was read with a space between them is of two.
    fn in_number_with(&self, next: &Sign) -> bool {
        self.is_digit && next.is_digit
    }

    fn is_like(&self, letter: char) -> bool {
        matches!(fold(letter)[..], [read] if alike(self.folded, read))
    }

    /// The same, but a digit is not like a letter.
    fn is(&self, letter: char) -> bool {
        letter.is_ascii_digit() == self.is_digit && self.is_like(letter)
    }
}

impl Piece {
    /// The natural logarithm of how likely `sign` is where `read` was read, against that.
    fn likely(&self, read: Letter, sign: &Sign) -> f32 {
        let step = (read.at / self.steps.wide) as usize;
        let near = self
            .steps
            .likely
            .iter()
            .skip(step.saturating_sub(1))
            .take(3);
        let best = |possible: &Vec<(Option<char>, f32)>, fits: &dyn Fn(Option<char>) -> bool| {
            let fitting = possible.iter().filter(|(letter, _)| fits(*letter));
            fitting
                .map(|(_, likely)| *likely)
                .fold(f32::NEG_INFINITY, f32::max)
        };
        let against = near.map(|possible| {
            best(possible, &|letter| letter.is_some_and(|l| sign.is(l))) - best(possible, &|_| true)
        });
        against.fold(f32::NEG_INFINITY, f32::max)
    }

    /// What is there from one pixel to another.
    fn between(&self, place: Range<f32>, line: &str) -> Found {
        let left = (place.start as u32).min(self.area.width - 1);
        let right = (place.end.ceil() as u32).clamp(left + 1, self.area.width);
        let letters = self.letters.iter().filter(|l| place.contains(&l.at));
        Found {
            area: Area {
                x: self.area.x + left,
                width: right - left,
                ..self.area
            },
            text: letters
                .map(|l| l.letter)
                .filter(|c| !c.is_whitespace())
                .collect(),
            line: line.into(),
        }
    }

    /// Where its letters are, from one to another; to the end if there is no such one.
    fn part(&self, from: usize, to: usize) -> Area {
        let at = |i: usize| self.letters.get(i).map(|l| l.at);
        // Half of the way to the letter beside it, but no more than half of a wide letter.
        let half = self.area.height as f32 / 2.0;
        let between = |a: f32, b: f32| ((b - a) / 2.0).min(half);
        let before = from.checked_sub(1).and_then(at).zip(at(from));
        let left = before.map_or(0.0, |(a, b)| b - between(a, b));
        let behind = at(to).zip(to.checked_add(1).and_then(at));
        let right = behind.map_or(self.area.width as f32, |(a, b)| a + between(a, b));
        Area {
            x: self.area.x + left as u32,
            width: (right - left).max(1.0) as u32,
            ..self.area
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Steps, tests::piece};

    fn found(wanted: &str, pieces: &[Piece]) -> Vec<(Area, String)> {
        let found = Wanted::new(wanted).unwrap().find(pieces);
        found.into_iter().map(|f| (f.area, f.text)).collect()
    }

    fn area(x: u32, y: u32, width: u32) -> Area {
        Area {
            x,
            y,
            width,
            height: 20,
        }
    }

    #[test]
    fn a_word_is_found_at_its_place_in_the_line() {
        let pieces = [piece("ubuntu login: ok", (100, 40))];
        assert_eq!(
            found("login:", &pieces),
            [(area(170, 40, 60), "login:".into())]
        );
        assert_eq!(found("logout", &pieces), []);
        assert_eq!(found("ubuntu login: ok", &pieces)[0].0, area(100, 40, 160));
    }

    #[test]
    fn letters_that_look_alike_are_the_same() {
        let pieces = [piece("C0M3 at 1l5200, d0ne! 100%", (0, 0))];
        for wanted in ["COM3", "com3", "115200", "done", "I00%", "at115200"] {
            assert_eq!(found(wanted, &pieces).len(), 1, "{wanted}");
        }
        assert_eq!(found("COM4", &pieces), []);
        assert_eq!(found("₩", &[piece("C:\\a", (0, 0))]).len(), 1);
        assert_eq!(found("wait...", &[piece("wait…", (0, 0))]).len(), 1);
        let wanted = Wanted::new("CO M3").unwrap();
        assert!(!wanted.exactly(&wanted.find(&pieces)[0].text));
        assert!(wanted.exactly(&wanted.find(&[piece("COM3", (0, 0))])[0].text));
    }

    #[test]
    fn a_part_of_a_word_or_a_number_is_found() {
        let line = [piece("Looking at 17 files", (0, 0))];
        for wanted in ["ok", "king", "7", "at 1"] {
            assert_eq!(found(wanted, &line).len(), 1, "{wanted}");
        }
    }

    #[test]
    fn a_part_of_a_word_is_not_a_number() {
        let looking = [piece("Looking for option IO", (0, 0))];
        for number in ["100", "10", "1"] {
            let found = found(number, &looking);
            // "IO" could be a 10 as a whole.
            assert!(found.iter().all(|(area, _)| area.x >= 190), "{found:?}");
        }
        assert_eq!(found("look", &[piece("100k", (0, 0))]).len(), 1);
        assert_eq!(found("look", &[piece("a100km", (0, 0))]), []);
        assert_eq!(found("opt1on", &looking).len(), 1, "all of a word");
    }

    #[test]
    fn a_number_in_a_word_is_found_if_the_letter_can_be_one() {
        let ms = |one: f32| {
            unsure(&[
                &[('l', 0.9), ('1', one)][..],
                &[('_', 1.0)],
                &[('0', 1.0)],
                &[('m', 1.0)],
                &[('s', 1.0)],
            ])
        };
        assert_eq!(found("10", &[ms(0.02)]).len(), 1);
        assert_eq!(found("10", &[ms(0.002)]), []);
        assert_eq!(found("10ms", &[ms(0.002)]).len(), 1, "all of the word");
    }

    #[test]
    fn a_text_is_not_made_of_the_ends_of_two_words() {
        let line = [piece("Do you need to keep it? 100 % of 3 GB", (0, 0))];
        for wanted in ["ok", "tok", "dto"] {
            assert_eq!(found(wanted, &line), [], "{wanted}");
        }
        // Spaces do not count for whole words.
        for wanted in ["to keep", "tokeep", "100%", "3GB", "need to k", "it?"] {
            assert_eq!(found(wanted, &line).len(), 1, "{wanted}");
        }
        let steps = [
            &[('t', 1.0)][..],
            &[('o', 1.0)],
            &[(' ', 1.0)],
            &[('k', 1.0)],
            &[('e', 1.0)],
        ];
        assert_eq!(found("ok", &[unsure(&steps)]), []);
    }

    #[test]
    fn a_number_is_not_made_of_two_numbers() {
        let route = [piece("192.168.1.1 0.0.0.0 UG 20 0 3", (0, 0))];
        for wanted in ["192.168.1.10", "200", "03"] {
            assert_eq!(found(wanted, &route), [], "{wanted}");
        }
        // Spaces do not count beside anything else.
        for wanted in ["192.168.1.1", "168.1", "20 0", "0 3", "UG20"] {
            assert_eq!(found(wanted, &route).len(), 1, "{wanted}");
        }
        let columns = [piece("10", (0, 0)), piece("0", (300, 0))];
        assert_eq!(found("100", &columns), []);
        assert_eq!(found("10 0", &columns).len(), 1);
        // Nor of what could be there.
        let steps = [
            &[('2', 1.0)][..],
            &[('8', 0.6), ('0', 0.4)],
            &[(' ', 1.0)],
            &[('0', 1.0)],
        ];
        assert_eq!(found("200", &[unsure(&steps)]), []);
        assert_eq!(found("20 0", &[unsure(&steps)]).len(), 1);
        // Nor where a space was read, but not for sure.
        let day = [
            &[('1', 1.0)][..],
            &[('7', 1.0)],
            &[(' ', 0.7), ('_', 0.3)],
            &[('2', 1.0)],
        ];
        assert_eq!(found("172", &[unsure(&day)]), []);
        assert_eq!(found("17 2", &[unsure(&day)]).len(), 1);
    }

    #[test]
    fn a_backslash_is_found_as_korean_windows_draws_it() {
        // A ₩, which the models do not know.
        for read in ["C:WUsersWme>", "C:#Users#me>", "C:\\Users\\me>"] {
            assert_eq!(
                found("C:\\Users", &[piece(read, (0, 0))]).len(),
                1,
                "{read}"
            );
        }
        assert_eq!(found("#", &[piece("Windows", (0, 0))]), []);
        assert_eq!(found("W", &[piece("~#", (0, 0))]), []);
    }

    #[test]
    fn a_text_can_go_over_a_gap_but_not_over_rows() {
        let pieces = [
            piece("Status", (0, 0)),
            piece("OK", (300, 0)),
            piece("Error", (0, 30)),
        ];
        assert_eq!(
            found("status ok", &pieces),
            [(area(0, 0, 320), "StatusOK".into())]
        );
        assert_eq!(found("ok error", &pieces), []);
    }

    /// At every step what it can be, each with how likely; `_` is no letter. Read as the
    /// first of each. The steps are 10 pixels apart.
    fn unsure(steps: &[&[(char, f32)]]) -> Piece {
        let read = (0..).zip(steps).filter(|(_, step)| step[0].0 != '_');
        let letter = |(i, step): (u32, &&[(char, f32)])| Letter {
            letter: step[0].0,
            at: i as f32 * 10.0 + 5.0,
        };
        let step = |step: &&[(char, f32)]| {
            let letter = |&(c, p): &(char, f32)| ((c != '_').then_some(c), p.ln());
            step.iter().map(letter).collect()
        };
        Piece {
            area: area(100, 0, steps.len() as u32 * 10),
            letters: read.map(letter).collect(),
            confidence: 1.0,
            steps: Steps {
                wide: 10.0,
                likely: steps.iter().map(step).collect(),
            },
        }
    }

    #[test]
    fn a_text_is_found_if_it_is_nearly_as_likely_as_what_was_read() {
        let key = [
            &[(' ', 1.0)][..],
            &[('저', 1.0)],
            &[('장', 1.0)],
            &[('_', 0.8), ('(', 0.2)],
            &[('D', 0.6), ('S', 0.3), ('V', 0.002)],
            &[(')', 1.0)],
            &[('x', 1.0)],
        ];
        let [(place, text)] = &found("저장(S)", &[unsure(&key)])[..] else {
            panic!("not found once");
        };
        assert_eq!((place.x, place.width), (110, 50));
        assert_eq!(text, "저장D)", "as it was read");
        assert_eq!(found("저장(V)", &[unsure(&key)]), [], "too unlikely");
        assert_eq!(found("저장(X)", &[unsure(&key)]), [], "not possible");
        assert_eq!(found("저장", &[unsure(&key)]).len(), 1, "found once");
    }

    #[test]
    fn a_letter_that_is_not_possible_is_not_there() {
        // As at an icon: the model is sure of a letter that has no name here.
        let icon = [unsure(&[&[('0', 0.0005), ('Q', 0.0004)][..]])];
        assert_eq!(found("7", &icon), []);
        assert_eq!(found("예", &icon), []);
        assert_eq!(found("q", &icon).len(), 1, "possible");
        let mut unnamed = unsure(&[&[('_', 1.0)][..], &[('b', 0.6), ('h', 0.4)]]);
        unnamed.steps.likely[0].clear();
        assert_eq!(found("7", &[unnamed.clone()]), [], "nothing is possible");
        assert_eq!(found("h", &[unnamed]).len(), 1, "behind such a step");
    }

    #[test]
    fn korean_is_likely_only_where_korean_was_read() {
        let zero = &[('0', 0.9), ('이', 0.1)][..];
        assert_eq!(found("이", &[unsure(&[zero])]), []);
        assert_eq!(found("이", &[unsure(&[zero, &[('름', 1.0)]])]).len(), 1);
    }

    #[test]
    fn a_text_is_not_where_no_letter_was_read() {
        let steps = [
            &[('_', 0.5), ('예', 0.01)][..],
            &[('_', 1.0)],
            &[('소', 1.0)],
            &[('리', 1.0)],
        ];
        assert_eq!(found("예", &[unsure(&steps)]), []);
        assert_eq!(found("예소리", &[unsure(&steps)]).len(), 1, "a part of it");
        let space = [&[('a', 1.0)][..], &[(' ', 0.5), ('7', 0.01)]];
        assert_eq!(found("7", &[unsure(&space)]), []);
    }

    #[test]
    fn the_same_letter_twice_needs_a_gap() {
        let long = [&[('o', 1.0)][..], &[('o', 1.0)], &[('k', 0.9), ('x', 0.1)]];
        assert_eq!(found("oox", &[unsure(&long)]), []);
        assert_eq!(found("ox", &[unsure(&long)]).len(), 1);
        let two = [
            &[('o', 1.0)][..],
            &[('_', 1.0)],
            &[('o', 1.0)],
            &[('k', 0.9), ('x', 0.1)],
        ];
        assert_eq!(found("oox", &[unsure(&two)]).len(), 1);
    }

    #[test]
    fn the_line_around_it_is_told() {
        let pieces = [piece("12 passed,", (0, 0)), piece("0 failed", (200, 0))];
        let found = Wanted::new("passed").unwrap().find(&pieces);
        assert_eq!(found[0].line, "12 passed, 0 failed");
    }

    #[test]
    fn the_nearest_line_has_at_least_half_of_the_letters() {
        let pieces = [
            piece("Device name", (0, 0)),
            piece("the build has fai1ed: 3", (0, 30)),
            piece("설치된", (0, 60)),
        ];
        let nearest = |text: &str| Wanted::new(text).unwrap().nearest(&pieces);
        assert_eq!(
            nearest("build hes fajled").unwrap(),
            "the build has fai1ed: 3"
        );
        assert_eq!(nearest("설치된 RAM").unwrap(), "설치된");
        assert_eq!(nearest("login:"), None);
        assert_eq!(Wanted::new("a").unwrap().nearest(&[]), None);
    }

    #[test]
    fn every_place_is_found_from_the_top() {
        let pieces = [piece("ok ok", (0, 30)), piece("ok", (0, 0))];
        let places: Vec<_> = found("ok", &pieces)
            .iter()
            .map(|(a, _)| (a.x, a.y))
            .collect();
        assert_eq!(places, [(0, 0), (0, 30), (30, 30)]);
    }

    #[test]
    fn what_can_never_be_read_is_an_error() {
        for wanted in ["", "  ", "漢字", "é"] {
            assert!(Wanted::new(wanted).is_err(), "{wanted}");
        }
        assert!(Wanted::new("로그인").unwrap().korean());
        assert!(!Wanted::new("login").unwrap().korean());
    }
}
