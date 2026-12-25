//! Finds windows, menus and messages in a picture by their edges, whatever their colour is.

use std::ops::Range;

use ocr::{Area, RgbImage};

/// Smaller than this it can be a button or a bar.
const LEAST: (u32, u32) = (64, 32);
/// Pixels that may be missing at the end of an edge, such as at a round corner.
const OFF: u32 = 12;
/// Pixels in a row of an edge that can look like what is behind it.
const GAP: u32 = 8;

/// More are of a pattern or a photograph and tell nothing, but take long. The screens of the
/// tests have up to 378 edges and 714 frames.
const MOST_EDGES: usize = 512;
const MOST_FRAMES: usize = 4096;

/// Where all of a line differs from the one before it: from one pixel to another.
struct Edge {
    /// The line, from the upper or left edge of the picture.
    at: u32,
    along: Range<u32>,
}

impl Edge {
    fn covers(&self, from: u32, to: u32) -> bool {
        self.along.start <= from + OFF && self.along.end + OFF >= to
    }
}

/// All that has an edge around it, of which some sides can be those of the picture.
pub fn frames(picture: &RgbImage) -> Vec<Area> {
    let (width, height) = picture.dimensions();
    let pixel = |x: u32, y: u32| picture.get_pixel(x, y).0;
    let mut rows = edges((width, height), LEAST.0, |x, y| {
        (pixel(x, y - 1), pixel(x, y))
    });
    let columns = edges((height, width), LEAST.1, |y, x| {
        (pixel(x - 1, y), pixel(x, y))
    });
    if rows.len().max(columns.len()) > MOST_EDGES {
        return vec![];
    }
    let side = |at| Edge {
        at,
        along: 0..width,
    };
    rows.insert(0, side(0));
    rows.push(side(height));
    let mut frames = Vec::new();
    for (i, top) in rows.iter().enumerate() {
        for bottom in rows[i + 1..].iter().filter(|b| b.at - top.at >= LEAST.1) {
            // Text beside the frame can make its edges longer.
            let from = top.along.start.max(bottom.along.start);
            let to = top.along.end.min(bottom.along.end);
            let between = columns
                .iter()
                .filter(|c| c.at + OFF >= from && c.at <= to + OFF && c.covers(top.at, bottom.at));
            let mut between = between.map(|c| c.at);
            let (left, right) = match (between.next(), between.next_back()) {
                (Some(left), Some(right)) => (left, right),
                (Some(one), None) if from == 0 && to == width => match one > width / 2 {
                    true => (0, one),
                    false => (one, width),
                },
                (Some(one), None) if from == 0 => (0, one),
                (Some(one), None) if to == width => (one, width),
                _ => continue,
            };
            if frames.len() == MOST_FRAMES {
                return vec![];
            }
            if right - left >= LEAST.0 {
                frames.push(Area {
                    x: left,
                    y: top.at,
                    width: right - left,
                    height: bottom.at - top.at,
                });
            }
        }
    }
    frames
}

/// The edges between `lines` lines of `length` pixels that are at least so long. `pair`: a
/// pixel and the one of the line before. Of edges in lines that follow each other, as those
/// of a border or a pattern, it is the first.
fn edges(
    (length, lines): (u32, u32),
    least: u32,
    pair: impl Fn(u32, u32) -> ([u8; 3], [u8; 3]),
) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut before: Vec<Range<u32>> = Vec::new();
    for at in 1..lines {
        let differs = |along: &u32| {
            let (a, b) = pair(*along, at);
            a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > ocr::ALIKE)
        };
        let mut runs: Vec<(Range<u32>, u32)> = Vec::new();
        for along in (0..length).filter(differs) {
            match runs.last_mut() {
                Some((run, count)) if along - run.end <= GAP => {
                    run.end = along + 1;
                    *count += 1;
                }
                _ => runs.push((along..along + 1, 1)),
            }
        }
        runs.retain(|(run, count)| {
            let long = run.end - run.start;
            long >= least && count * 5 >= long * 4
        });
        let runs: Vec<_> = runs.into_iter().map(|(run, _)| run).collect();
        let is_first = |run: &&Range<u32>| {
            let like = |b: &Range<u32>| {
                b.start.abs_diff(run.start) <= OFF && b.end.abs_diff(run.end) <= OFF
            };
            !before.iter().any(like)
        };
        let first = runs.iter().filter(is_first).cloned();
        edges.extend(first.map(|along| Edge { at, along }));
        before = runs;
    }
    edges
}

#[cfg(test)]
mod tests {
    use ocr::RgbImage;

    use super::*;

    /// A picture in which a pixel has the colour of the last window that holds it, or `back`.
    fn picture(back: impl Fn(u32, u32) -> u8, windows: &[(Area, u8)]) -> RgbImage {
        RgbImage::from_fn(640, 480, |x, y| {
            let window = windows.iter().rfind(|(area, _)| area.holds((x, y)));
            ocr::Rgb([window.map_or_else(|| back(x, y), |(_, colour)| *colour); 3])
        })
    }

    fn area(x: u32, y: u32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_window_is_found_by_its_edges() {
        let window = area(100, 50, 300, 200);
        assert_eq!(frames(&picture(|_, _| 0, &[(window, 200)])), [window]);
        // Of the colour of what is behind it, with a border.
        let inside = area(101, 51, 298, 198);
        let found = frames(&picture(|_, _| 0, &[(window, 90), (inside, 0)]));
        assert!(found.contains(&area(100, 50, 299, 199)), "{found:?}");
        // At the edges of the picture.
        let corner = area(400, 300, 240, 180);
        let found = frames(&picture(|_, _| 0, &[(corner, 200)]));
        assert!(found.contains(&corner), "{found:?}");
    }

    #[test]
    fn a_bar_or_a_button_is_no_window() {
        let bar = (area(100, 50, 300, 20), 200);
        let button = (area(100, 100, 50, 40), 200);
        assert_eq!(frames(&picture(|_, _| 0, &[bar, button])), []);
    }

    #[test]
    fn a_pattern_has_no_windows() {
        let line = |at: u32| at.is_multiple_of(5);
        let grid = |x: u32, y: u32| if line(x) || line(y) { 200 } else { 0 };
        assert_eq!(frames(&picture(grid, &[])), []);
    }
}
