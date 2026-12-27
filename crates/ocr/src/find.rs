//! Finds lines where the text is on one colour, as in a console, also if that is only a
//! window: at the empty rows between them. The model for finding joins lines that are
//! close, and drops signs at their ends.

use std::ops::Range;

use image::RgbImage;
use image::imageops;

use crate::Area;

/// Share of a picture that has to have one colour.
const PLAIN: f64 = 0.9;
/// The same for a picture of a few lines, which has less around its text, and is not
/// high enough for a window.
const PLAIN_LOW: f64 = 0.6;
const FEW_LINES: u32 = 120;
/// Brightness that its pixels may be apart.
const SAME: u8 = 8;
/// Brightness from which a pixel belongs to a letter.
const INK: u8 = 50;
/// The same for one of its colours: red on dark blue is as bright as what is behind it.
const INK_COLOUR: u8 = 80;
/// More pixels in a row than any stroke has: an edge, a scroll bar or a bar.
const STROKE: usize = 60;
/// The most pixels across a scroll bar, which has arrows on it but no text.
const SCROLL_BAR: usize = 30;
/// Less high than this is no line.
const LOW: usize = 5;
/// Distances of lines.
const DISTANCES: Range<usize> = 12..48;
/// Widths of the cells of a console.
const CELLS: Range<usize> = 6..25;
/// How much of the ink may be at the edges of the cells, where 1 is as much as elsewhere.
const EDGES: f64 = 0.42;
/// Pixels of ink, less of which tell nothing about where they are.
const ENOUGH: usize = 300;
/// Smaller than this is no console.
const CONSOLE: (usize, usize) = (160, 60);
/// The side of the squares in which a picture is cut to find its parts.
const SQUARE: usize = 8;
/// How much the rows of ink have to repeat, where 1 is the same again.
const REPEATS: f64 = 0.2;

/// Whether the text of `picture` is on one colour.
pub fn plain(picture: &RgbImage) -> bool {
    let brightness = brightness(picture);
    let behind = commonest(&brightness);
    let same = brightness.iter().filter(|b| b.abs_diff(behind) <= SAME);
    let share = match picture.height() <= FEW_LINES {
        true => PLAIN_LOW,
        false => PLAIN,
    };
    same.count() as f64 >= brightness.len() as f64 * share
}

fn brightness(picture: &RgbImage) -> Vec<u8> {
    let of = |p: &image::Rgb<u8>| {
        let [r, g, b] = p.0.map(u32::from);
        ((77 * r + 150 * g + 29 * b) >> 8) as u8
    };
    picture.pixels().map(of).collect()
}

fn commonest(brightness: &[u8]) -> u8 {
    let mut count = [0_usize; 256];
    for &b in brightness {
        count[usize::from(b)] += 1;
    }
    (0..=255)
        .max_by_key(|&b| count[usize::from(b)])
        .unwrap_or(0)
}

/// The lines of a picture that is [`plain`], cut where there is a wide gap.
pub fn lines(picture: &RgbImage) -> Vec<Area> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let ink = ink(picture, true);
    let row = |y: usize, across: &Range<usize>| &ink[y * width..][across.clone()];
    let amount = |across: &Range<usize>, down: &Range<usize>| -> Vec<usize> {
        let count = |y| row(y, across).iter().filter(|i| **i).count();
        down.clone().map(count).collect()
    };
    let columns = |across: &Range<usize>, down: &Range<usize>, gap: usize| {
        let has_ink = |x: usize| down.clone().any(|y| ink[y * width + x]);
        let filled: Vec<bool> = across.clone().map(has_ink).collect();
        moved(runs(&filled, gap), across.start)
    };
    let mut lines = Vec::new();
    let all = (0..width, 0..height);
    let mut parts = vec![(distance(&amount(&all.0, &all.1)), all)];
    while let Some((distance_here, (across, down))) = parts.pop() {
        let amount_here = amount(&across, &down);
        let bands = |amount: &[usize]| {
            let filled: Vec<bool> = amount.iter().map(|&n| n > 0).collect();
            runs(&filled, 2)
        };
        for band in bands(&amount_here).into_iter().filter(|b| b.len() >= LOW) {
            let cuts = moved(cut(band.clone(), distance_here, &amount_here), down.start);
            let band = band.start + down.start..band.end + down.start;
            // Lines that are side by side need not be at the same height.
            let beside = columns(&across, &band, gap(band.len() / cuts.len()));
            // The dot of an i is less high than a quarter.
            let has_several = |column: &Range<usize>| {
                let lines = bands(&amount(column, &band)).into_iter();
                lines.filter(|l| l.len() * 4 >= band.len()).count() > 1
            };
            if beside.len() > 1 && (cuts.len() > 1 || beside.iter().any(has_several)) {
                parts.extend(beside.into_iter().map(|column| {
                    let own = distance(&amount(&column, &(0..height)));
                    (own.or(distance_here), (column, band.clone()))
                }));
                continue;
            }
            for line in cuts {
                let pieces = columns(&across, &line, gap(line.len())).into_iter();
                lines.extend(pieces.map(|piece| {
                    Area::between(
                        (
                            piece.start.saturating_sub(3) as u32,
                            line.start.saturating_sub(1) as u32,
                        ),
                        (
                            (piece.end + 3).min(width) as u32,
                            (line.end + 1).min(height) as u32,
                        ),
                    )
                }));
            }
        }
    }
    lines
}

fn moved(runs: Vec<Range<usize>>, by: usize) -> Vec<Range<usize>> {
    let runs = runs.into_iter();
    runs.map(|run| run.start + by..run.end + by).collect()
}

/// Pixels between two texts in a line that is so high.
fn gap(high: usize) -> usize {
    high * 5 / 2
}

/// The parts of `picture` with a console: on one colour, with rows and columns that
/// repeat.
pub fn consoles(picture: &RgbImage) -> Vec<Area> {
    let parts = parts(picture).into_iter();
    let parts = parts.map(|a| (a, imageops::crop_imm(picture, a.x, a.y, a.width, a.height)));
    let consoles = parts.filter(|(_, part)| in_cells(&part.to_image()));
    consoles.map(|(area, _)| area).collect()
}

/// The large parts of `picture` that have one colour behind what is on them.
fn parts(picture: &RgbImage) -> Vec<Area> {
    let width = picture.width() as usize;
    let height = picture.height() as usize;
    let brightness = brightness(picture);
    let (across, down) = (width / SQUARE, height / SQUARE);
    // Of each square the colour that it has for the most part.
    let squares: Vec<Option<u8>> = (0..across * down)
        .map(|i| {
            let (x, y) = (i % across * SQUARE, i / across * SQUARE);
            let rows = (y..y + SQUARE).map(|y| &brightness[y * width + x..][..SQUARE]);
            let square: Vec<u8> = rows.flatten().copied().collect();
            let behind = commonest(&square);
            let same = square.iter().filter(|b| b.abs_diff(behind) <= SAME);
            (same.count() * 5 >= square.len() * 2).then_some(behind)
        })
        .collect();
    let mut seen = vec![false; squares.len()];
    let mut parts = Vec::new();
    for start in 0..squares.len() {
        let Some(behind) = squares[start] else {
            continue;
        };
        let same = |i: usize| squares[i].is_some_and(|b| b.abs_diff(behind) <= SAME);
        let Some((area, count)) = spread(&mut seen, across, start, same) else {
            continue;
        };
        let (mut left, mut right) = (area.x as usize * SQUARE, area.right() as usize * SQUARE);
        let (mut top, mut bottom) = (area.y as usize * SQUARE, area.bottom() as usize * SQUARE);
        let filled = count * 10 >= (area.width * area.height) as usize * 7;
        if !filled || right - left < CONSOLE.0 || bottom - top < CONSOLE.1 {
            continue;
        }
        // From whole squares to the edge of the part.
        let behind = |x: usize, y: usize| brightness[y * width + x].abs_diff(behind) <= SAME;
        let most = |same: usize, all: usize| same * 10 >= all * 6;
        let column = |x: usize, (from, to): (usize, usize)| {
            most((from..to).filter(|&y| behind(x, y)).count(), to - from)
        };
        let row = |y: usize, (from, to): (usize, usize)| {
            most((from..to).filter(|&x| behind(x, y)).count(), to - from)
        };
        while left < right && !column(left, (top, bottom)) {
            left += 1;
        }
        while left < right && !column(right - 1, (top, bottom)) {
            right -= 1;
        }
        while top < bottom && !row(top, (left, right)) {
            top += 1;
        }
        while top < bottom && !row(bottom - 1, (left, right)) {
            bottom -= 1;
        }
        while left > 0 && column(left - 1, (top, bottom)) {
            left -= 1;
        }
        while right < width && column(right, (top, bottom)) {
            right += 1;
        }
        while top > 0 && row(top - 1, (left, right)) {
            top -= 1;
        }
        while bottom < height && row(bottom, (left, right)) {
            bottom += 1;
        }
        parts.push(Area::between(
            (left as u32, top as u32),
            (right as u32, bottom as u32),
        ));
    }
    parts
}

/// Whether the letters of `part` are in rows and columns.
fn in_cells(part: &RgbImage) -> bool {
    let (width, height) = (part.width() as usize, part.height() as usize);
    let brightness = brightness(part);
    let behind = commonest(&brightness);
    let same = brightness.iter().filter(|b| b.abs_diff(behind) <= SAME);
    if (same.count() as f64) < brightness.len() as f64 * PLAIN_LOW {
        return false;
    }
    [false, true].into_iter().any(|colours| {
        let (mut columns, mut rows) = (vec![0; width], vec![0; height]);
        let ink = ink(part, colours);
        for (i, _) in ink.iter().enumerate().filter(|(_, ink)| **ink) {
            columns[i % width] += 1;
            rows[i / width] += 1;
        }
        let all: usize = rows.iter().sum();
        let at_edges = |cell: usize| {
            let at = |start: usize| columns.iter().skip(start).step_by(cell).sum::<usize>();
            (0..cell).map(at).min().unwrap_or(0) * cell
        };
        let least = CELLS.map(at_edges).min().unwrap_or(all);
        all > ENOUGH && (least as f64) < all as f64 * EDGES && distance(&rows).is_some()
    })
}

/// All that hangs together with `start` in a picture that is `width` wide: around it, and
/// how many `belong`. None if `start` was `seen` before, or does not belong.
pub fn spread(
    seen: &mut [bool],
    width: usize,
    start: usize,
    mut belongs: impl FnMut(usize) -> bool,
) -> Option<(Area, usize)> {
    let height = seen.len() / width;
    let mut open = vec![start];
    let mut found: Option<(Area, usize)> = None;
    while let Some(at) = open.pop() {
        if seen[at] || !belongs(at) {
            continue;
        }
        seen[at] = true;
        let (x, y) = (at % width, at / width);
        let here = Area {
            x: x as u32,
            y: y as u32,
            width: 1,
            height: 1,
        };
        found = Some(found.map_or((here, 1), |(area, count)| (area.with(&here), count + 1)));
        let beside = [
            (x > 0).then(|| at - 1),
            (x + 1 < width).then_some(at + 1),
            (y > 0).then(|| at - width),
            (y + 1 < height).then_some(at + width),
        ];
        open.extend(beside.into_iter().flatten());
    }
    found
}

/// The pixels that belong to letters, by their brightness or also by their `colours`.
/// These run into what is beside a letter, as a picture has fewer of them than pixels.
pub fn ink(picture: &RgbImage, colours: bool) -> Vec<bool> {
    let width = picture.width() as usize;
    let brightness = brightness(picture);
    let behind = commonest(&brightness);
    let mut all: Vec<bool> = brightness
        .iter()
        .map(|b| b.abs_diff(behind) > INK)
        .collect();
    for colour in (0..3).filter(|_| colours) {
        let values: Vec<u8> = picture.pixels().map(|p| p.0[colour]).collect();
        let behind = commonest(&values);
        for (ink, value) in all.iter_mut().zip(values) {
            *ink |= value.abs_diff(behind) > INK_COLOUR;
        }
    }
    let mut ink = without_edges(&all, width);
    // With a bar went the text on it: what is unlike the most of a row of the bar.
    let mut on_bars = vec![false; all.len()];
    for (y, row) in all.chunks(width).enumerate() {
        for run in moved(runs(row, 1), y * width) {
            if run.len() > SCROLL_BAR && ink[run.clone()].contains(&false) {
                let bar = commonest(&brightness[run.clone()]);
                for i in run {
                    on_bars[i] = brightness[i].abs_diff(bar) > INK;
                }
            }
        }
    }
    let on_bars = without_edges(&on_bars, width);
    ink.iter_mut().zip(on_bars).for_each(|(ink, on)| *ink |= on);
    ink
}

/// `all` of a picture that is `width` wide, without what is longer than a stroke.
fn without_edges(all: &[bool], width: usize) -> Vec<bool> {
    let height = all.len() / width;
    let mut ink = all.to_vec();
    let mut strike = |count: usize, length: usize, at: &dyn Fn(usize, usize) -> usize| {
        for i in 0..count {
            let filled: Vec<bool> = (0..length).map(|j| all[at(i, j)]).collect();
            for run in runs(&filled, 1).into_iter().filter(|r| r.len() > STROKE) {
                for j in run {
                    ink[at(i, j)] = false;
                }
            }
        }
    };
    strike(width, height, &|x, y| y * width + x);
    strike(height, width, &|y, x| y * width + x);
    ink
}

/// Where `filled` is set, over gaps of less than `gap`.
fn runs(filled: &[bool], gap: usize) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for at in (0..filled.len()).filter(|&i| filled[i]) {
        match runs.last_mut() {
            Some(run) if at - run.end < gap => run.end = at + 1,
            _ => runs.push(at..at + 1),
        }
    }
    runs
}

/// After how many rows the `amount` of ink repeats: the distance of the lines.
fn distance(amount: &[usize]) -> Option<usize> {
    let height = amount.len();
    // One long line among short ones would be all that counts.
    let mut some: Vec<usize> = amount.iter().copied().filter(|a| *a > 0).collect();
    some.sort_unstable();
    let most = some.get(some.len() / 2).map_or(0, |middle| middle * 2);
    let amount: Vec<usize> = amount.iter().map(|a| *a.min(&most)).collect();
    let mean = amount.iter().sum::<usize>() as f64 / height as f64;
    let alike = |distance: usize| {
        let pairs = amount.iter().zip(&amount[distance..]);
        let sum: f64 = pairs
            .map(|(&a, &b)| (a as f64 - mean) * (b as f64 - mean))
            .sum();
        sum / (height - distance) as f64
    };
    // Of two lines at least.
    let distances = DISTANCES.start..DISTANCES.end.min(height / 2 + 1);
    let most = distances.clone().map(alike).fold(0.0, f64::max);
    // The first peak: twice the distance fits too.
    distances.into_iter().find(|&d| {
        let here = alike(d);
        let peak = here >= alike(d + 1) && here >= alike(d - 1);
        peak && here > most * 0.7 && here > alike(0) * REPEATS
    })
}

/// The lines in a band without an empty row, which touch if there are several: cut where
/// there is the least ink.
fn cut(band: Range<usize>, distance: Option<usize>, amount: &[usize]) -> Vec<Range<usize>> {
    let lines = distance.map_or(1.0, |d| (band.len() as f64 / d as f64).round().max(1.0));
    let lines = lines as usize;
    let between = (1..lines).map(|i| {
        let about = band.start + band.len() * i / lines;
        let near = about.saturating_sub(4).max(band.start)..(about + 5).min(band.end);
        near.min_by_key(|&y| amount[y]).unwrap_or(about)
    });
    let cuts: Vec<usize> = [band.start]
        .into_iter()
        .chain(between)
        .chain([band.end])
        .collect();
    cuts.windows(2).map(|c| c[0]..c[1]).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const LETTER: image::Rgb<u8> = image::Rgb([220; 3]);

    /// Letters of 6 x `high` pixels that are 8 apart, from this place.
    pub fn write(picture: &mut RgbImage, (x, y): (u32, u32), high: u32, letters: u32) {
        for letter in 0..letters {
            for down in 0..high {
                for across in 0..6 {
                    // Not filled, as no letter is.
                    if down == 0 || down == high - 1 || across == 0 {
                        picture.put_pixel(x + letter * 8 + across, y + down, LETTER);
                    }
                }
            }
        }
    }

    fn inside(areas: &[Area], text: Area) -> usize {
        let holds = |a: &&Area| {
            a.x <= text.x
                && a.y <= text.y
                && a.right() >= text.right()
                && a.bottom() >= text.bottom()
        };
        areas.iter().filter(holds).count()
    }

    fn text((x, y): (u32, u32), high: u32, letters: u32) -> Area {
        Area::between((x, y), (x + letters * 8 - 2, y + high))
    }

    #[test]
    fn every_line_is_found_and_cut_at_wide_gaps() {
        let mut picture = RgbImage::new(400, 200);
        write(&mut picture, (4, 10), 12, 20);
        write(&mut picture, (4, 30), 12, 5);
        write(&mut picture, (200, 30), 12, 5);
        assert!(plain(&picture));
        let found = lines(&picture);
        assert_eq!(found.len(), 3, "{found:?}");
        for part in [
            text((4, 10), 12, 20),
            text((4, 30), 12, 5),
            text((200, 30), 12, 5),
        ] {
            assert_eq!(inside(&found, part), 1, "{part:?} in {found:?}");
        }
    }

    #[test]
    fn letters_as_bright_as_what_is_behind_them_are_found() {
        let colours = [
            ([255, 0, 0], [1, 36, 86]),
            ([0, 0, 255], [0, 0, 0]),
            ([197, 15, 31], [12, 12, 12]),
        ];
        for (letter, behind) in colours {
            let mut picture = RgbImage::new(400, 200);
            write(&mut picture, (4, 10), 12, 20);
            write(&mut picture, (4, 30), 12, 5);
            for pixel in picture.pixels_mut() {
                pixel.0 = if *pixel == LETTER { letter } else { behind };
            }
            assert!(plain(&picture));
            assert_eq!(lines(&picture).len(), 2, "{letter:?} on {behind:?}");
        }
    }

    #[test]
    fn a_scroll_bar_or_an_edge_joins_no_lines() {
        let mut picture = RgbImage::new(400, 200);
        for line in 0..5 {
            write(&mut picture, (4, 10 + line * 20), 12, 20);
        }
        for y in 0..200 {
            picture.put_pixel(0, y, LETTER);
            picture.put_pixel(390, y, LETTER);
        }
        assert_eq!(lines(&picture).len(), 5);
    }

    #[test]
    fn lines_that_touch_are_cut_at_their_distance() {
        let mut picture = RgbImage::new(400, 200);
        for line in 0..9 {
            write(&mut picture, (4, 10 + line * 20), 12, 20);
            // As a letter with a tail, down to the next line.
            for y in 12..20 {
                picture.put_pixel(40, 10 + line * 20 + y, LETTER);
            }
        }
        let found = lines(&picture);
        assert_eq!(found.len(), 9, "{found:?}");
        for line in 0..9 {
            assert_eq!(
                inside(&found, text((4, 10 + line * 20), 12, 20)),
                1,
                "{found:?}"
            );
        }
    }

    #[test]
    fn columns_have_distances_of_their_own() {
        let mut picture = RgbImage::new(600, 400);
        let left: Vec<_> = (0..13).map(|line| (4, 10 + line * 28)).collect();
        let right: Vec<_> = (0..17).map(|line| (300, 13 + line * 21)).collect();
        for &at in left.iter().chain(&right) {
            write(&mut picture, at, 14, 20);
        }
        assert!(plain(&picture));
        let found = lines(&picture);
        assert_eq!(found.len(), 30, "{found:?}");
        for &at in left.iter().chain(&right) {
            assert_eq!(inside(&found, text(at, 14, 20)), 1, "{at:?} in {found:?}");
        }
        assert!(found.iter().all(|a| a.height < 28), "{found:?}");
    }

    #[test]
    fn a_few_lines_are_enough() {
        for count in 1..=3 {
            let high = 12 + (count - 1) * 18;
            let mut picture = RgbImage::new(170, high + 6);
            for line in 0..count {
                write(&mut picture, (4, 3 + line * 18), 12, 20);
            }
            for y in 3..3 + high {
                picture.put_pixel(40, y, LETTER);
            }
            assert!(plain(&picture), "{count}");
            assert_eq!(lines(&picture).len(), count as usize, "{count}");
        }
    }

    fn fill(picture: &mut RgbImage, area: Area, colour: [u8; 3]) {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                picture.put_pixel(x, y, image::Rgb(colour));
            }
        }
    }

    #[test]
    fn the_arrows_of_a_scroll_bar_are_no_text() {
        let mut picture = RgbImage::new(600, 400);
        write(&mut picture, (4, 10), 12, 20);
        fill(&mut picture, Area::between((574, 0), (600, 400)), [200; 3]);
        for y in [6, 384] {
            fill(
                &mut picture,
                Area::between((582, y), (592, y + 10)),
                [90; 3],
            );
        }
        assert_eq!(lines(&picture).len(), 1);
    }

    #[test]
    fn a_line_on_a_button_is_found() {
        let mut picture = RgbImage::from_pixel(600, 400, image::Rgb([24; 3]));
        write(&mut picture, (40, 40), 12, 20);
        fill(
            &mut picture,
            Area::between((200, 200), (380, 240)),
            [233, 84, 32],
        );
        write(&mut picture, (240, 214), 12, 11);
        assert!(plain(&picture));
        let found = lines(&picture);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(inside(&found, text((40, 40), 12, 20)), 1, "{found:?}");
        assert_eq!(inside(&found, text((240, 214), 12, 11)), 1, "{found:?}");
    }

    #[test]
    fn lines_on_bars_that_touch_are_found() {
        let red = [197, 15, 31];
        // All of each line, and only its first word.
        for widths in [[600, 330, 480, 200], [48; 4]] {
            let mut picture = RgbImage::from_pixel(900, 400, image::Rgb([12; 3]));
            let bars = (0..).map(|line| 100 + line * 20).zip(widths);
            for (y, width) in bars.clone() {
                fill(&mut picture, Area::between((0, y), (width, y + 20)), red);
                write(&mut picture, (4, y + 4), 12, width / 8 - 1);
                write(&mut picture, (width + 60, y + 4), 12, 20);
            }
            assert!(plain(&picture));
            let found = lines(&picture);
            for (y, width) in bars {
                for text in [
                    text((4, y + 4), 12, width / 8 - 1),
                    text((width + 60, y + 4), 12, 20),
                ] {
                    assert_eq!(inside(&found, text), 1, "{text:?} in {found:?}");
                }
            }
        }
    }

    #[test]
    fn a_window_over_a_desktop_is_not_plain() {
        let mut picture = RgbImage::new(100, 200);
        for (_, y, pixel) in picture.enumerate_pixels_mut() {
            *pixel = if y < 60 { LETTER } else { *pixel };
        }
        assert!(!plain(&picture));
        assert!(plain(&RgbImage::new(100, 100)));
        assert_eq!(lines(&RgbImage::new(100, 100)), []);
        assert_eq!(lines(&RgbImage::new(3, 2)), []);
    }

    /// A window of `size` at (203, 51) of a desktop, with lines that begin at `left`.
    fn window(size: (u32, u32), left: impl Fn(u32) -> u32) -> RgbImage {
        let mut picture = RgbImage::from_fn(900, 600, |x, y| {
            image::Rgb([(x / 5) as u8, (y / 4) as u8, 120])
        });
        let mut inside = RgbImage::new(size.0, size.1);
        for line in 0..(size.1 - 10) / 20 {
            write(
                &mut inside,
                (left(line), 8 + line * 20),
                12,
                5 + line * 7 % 20,
            );
        }
        image::imageops::replace(&mut picture, &inside, 203, 51);
        picture
    }

    #[test]
    fn a_console_is_found_in_its_window() {
        let found = consoles(&window((500, 330), |_| 4));
        let [area] = found[..] else {
            panic!("{found:?}");
        };
        let window = Area::between((203, 51), (703, 381));
        assert_eq!(area.with(&window), window, "{area:?}");
        assert!(area.width > 490 && area.height > 320, "{area:?}");
    }

    #[test]
    fn colours_that_run_into_the_gaps_hide_no_console() {
        let mut picture = RgbImage::from_pixel(900, 600, image::Rgb([90; 3]));
        let window = RgbImage::from_fn(500, 330, |x, y| {
            let (line, letter) = (y / 20, x / 8);
            let in_letter = matches!(y % 20, 0 | 5 | 11) && letter < 5 + line * 7 % 20;
            image::Rgb(match x % 8 {
                1..7 if in_letter => [240, 240, 60],
                // Yellow takes the blue beside it away.
                _ if in_letter => [0, 0, 50],
                _ => [0, 0, 160],
            })
        });
        image::imageops::replace(&mut picture, &window, 203, 51);
        assert_eq!(consoles(&picture).len(), 1);
    }

    #[test]
    fn a_long_line_among_short_ones_is_in_a_console_too() {
        let mut picture = RgbImage::from_pixel(900, 600, image::Rgb([90; 3]));
        let mut inside = RgbImage::new(700, 500);
        for line in 0..24 {
            let letters = if line == 20 { 80 } else { 5 };
            write(&mut inside, (4, 8 + line * 20), 12, letters);
        }
        image::imageops::replace(&mut picture, &inside, 100, 50);
        assert_eq!(consoles(&picture).len(), 1);
    }

    #[test]
    fn a_window_with_letters_in_no_columns_is_no_console() {
        assert_eq!(consoles(&window((500, 330), |line| 4 + line * 3)), []);
        assert_eq!(consoles(&window((500, 40), |_| 4)), [], "one line");
    }
}
