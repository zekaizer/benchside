//! Active picture area: the part of a frame inside the black bars a source
//! adds when it scales a picture of another aspect ratio into its output mode
//! (a 16:10 screen mirrored to 1920x1080 arrives pillarboxed). A target maps
//! absolute pointer coordinates to that picture, not to the whole frame.

use crate::PictureSettings;
use std::fmt;

/// Pixel rectangle in frame coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Luma at or below this counts as bar black (limited-range black is 16), as
/// long as the chip does not change the luma.
pub const BLACK: u8 = 24;

/// What [`BLACK`] becomes with `settings`.
pub fn black(settings: &PictureSettings) -> u8 {
    let scaled = i32::from(BLACK) * i32::from(settings.contrast) / 128;
    let luma = scaled + i32::from(settings.brightness);
    luma.clamp(0, 255) as u8
}

/// Bounding box of the pixels of a packed YUY2 frame with a luma above
/// `black`; `None` if there are none. The first and the last column do not
/// count: the chip makes them brighter when it sharpens, up to 28 for black.
pub fn content_bounds(data: &[u8], width: u32, height: u32, black: u8) -> Option<Area> {
    let (w, h) = (width as usize, height as usize);
    let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
    for (row, line) in data.chunks_exact(w * 2).take(h).enumerate() {
        let lit = |x: &usize| line[x * 2] > black;
        let Some(first) = (1..w - 1).find(lit) else {
            continue;
        };
        let last = (first..w - 1).rev().find(lit).unwrap_or(first);
        left = left.min(first);
        right = right.max(last + 1);
        top = top.min(row);
        bottom = row + 1;
    }
    (right > left).then(|| Area {
        x: left as u32,
        y: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}

/// Judges the bars by the [`content_bounds`] of the frames of one stream.
#[derive(Debug, Default)]
pub struct Tracker {
    /// Of all frames since it last started over.
    bounds: Option<Area>,
    /// The last picture between bars since the last all-black frame.
    known: Option<Area>,
    /// Content was in only one of the bars of `known`, so they are not a
    /// scaler's. Until content is in both.
    refuted: bool,
    /// Bounds of the frames in the current and in the last full half of
    /// [`RECENT_FRAMES`].
    recent: [Option<Area>; 2],
    /// Frames in `recent[0]`.
    in_half: u32,
}

impl Tracker {
    /// Folds in the [`content_bounds`] of one `width` x `height` frame, also of
    /// one like the last.
    ///
    /// Content outside the picture counts at once, narrower content only if all
    /// recent frames agree: a source can scale another picture into its output
    /// without a black frame. As dark content looks the same, the recent frames
    /// must then show a usual screen or the bars known from before, unless
    /// those in use are doubtful anyway. An all-black frame starts over.
    pub fn add(&mut self, bounds: Option<Area>, width: u32, height: u32) {
        let Some(new) = bounds else {
            *self = Tracker::default();
            return;
        };
        if let Some(known) = self.known {
            let [left, right, top, bottom] = outside(known, new);
            if left != right || top != bottom {
                self.refuted = true;
            } else if left || top {
                self.refuted = false;
            }
        }
        self.bounds = union(self.bounds, bounds);
        self.recent[0] = union(self.recent[0], bounds);
        self.in_half += 1;
        if self.in_half == RECENT_FRAMES / 2 {
            self.recent = [None, self.recent[0]];
            self.in_half = 0;
        }
        let recent = union(self.recent[0], self.recent[1]);
        if let Bars::Picture(area) = bars(recent, width, height)
            && !self.refuted
        {
            let like = |other| near(area, other);
            let scaled = usual(area, width, height) || self.known.is_some_and(like);
            let moves = match self.bars(width, height) {
                Bars::None => scaled,
                Bars::Picture(all) => scaled && !like(all),
                Bars::Doubtful(..) => true,
            };
            if moves {
                self.bounds = recent;
            }
        }
        if let Bars::Picture(area) = self.bars(width, height) {
            self.known = Some(area);
        }
    }

    /// What [`Tracker::bars`] rests on.
    pub fn evidence(&self) -> Evidence {
        Evidence {
            all: self.bounds,
            recent: union(self.recent[0], self.recent[1]),
            refuted: self.refuted,
        }
    }

    /// What the content seen since the last all-black frame says about bars
    /// in a `width` x `height` frame. The picture is centred on the narrower
    /// of two opposite bars, as sources centre a scaled picture.
    pub fn bars(&self, width: u32, height: u32) -> Bars {
        bars(self.bounds, width, height)
    }
}

/// Where content was.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Evidence {
    /// Since the last start or the last narrowing.
    pub all: Option<Area>,
    /// In the recent frames.
    pub recent: Option<Area>,
    /// It was in only one of two bars.
    pub refuted: bool,
}

impl Evidence {
    /// Why [`Tracker::bars`] says what it does of a `width` x `height` frame.
    pub fn why(&self, width: u32, height: u32) -> String {
        if self.all.is_none() {
            return "nothing but black so far".into();
        }
        match bars(self.all, width, height) {
            Bars::Picture(_) => "equal bars on one axis".into(),
            _ if self.refuted => "there was content in only one of the bars".into(),
            Bars::Doubtful(_, Doubt::BothAxes) => "dark on all sides".into(),
            Bars::Doubtful(_, Doubt::TooSmall) => "too little between the bars".into(),
            Bars::Doubtful(_, Doubt::Unequal) => "the bars are not equal".into(),
            Bars::None => match bars(self.recent, width, height) {
                Bars::Picture(a) => {
                    format!("{}x{} lately, which is no usual screen", a.width, a.height)
                }
                _ => "content up to the edges".into(),
            },
        }
    }
}

/// Width and height of screens narrower than 16:9. The last three are MacBooks
/// below their notch.
const NARROW: [(u32, u32); 8] = [
    (4, 3),
    (5, 4),
    (3, 2),
    (16, 10),
    (5, 3),
    (1512, 982),
    (1728, 1117),
    (1470, 956),
];

/// Whether `area` is a [`NARROW`] screen at full height in a signal of 16:9, which
/// the chip may have stretched to `width` x `height`. Bars above and below do not
/// count: films have them.
fn usual(area: Area, width: u32, height: u32) -> bool {
    let whole = area.height + 2 * MAX_SKEW >= height;
    let fits =
        |&(w, h): &(u32, u32)| (width * 9 * w / (16 * h)).abs_diff(area.width) <= 2 * MAX_SKEW;
    whole && NARROW.iter().any(fits)
}

/// Whether `content` is beyond the left, right, upper and lower edge of `area` by
/// more than [`MAX_SKEW`].
fn outside(area: Area, content: Area) -> [bool; 4] {
    let end = |a: Area| (a.x + a.width, a.y + a.height);
    let ((right, bottom), (to_x, to_y)) = (end(area), end(content));
    [
        content.x + MAX_SKEW < area.x,
        to_x > right + MAX_SKEW,
        content.y + MAX_SKEW < area.y,
        to_y > bottom + MAX_SKEW,
    ]
}

/// Whether the edges of two areas are within [`MAX_SKEW`].
fn near(a: Area, b: Area) -> bool {
    let edges = |a: Area| [a.x, a.y, a.x + a.width, a.y + a.height];
    edges(a)
        .iter()
        .zip(edges(b))
        .all(|(a, b)| a.abs_diff(b) <= MAX_SKEW)
}

fn union(a: Option<Area>, b: Option<Area>) -> Option<Area> {
    let (Some(a), Some(b)) = (a, b) else {
        return a.or(b);
    };
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Some(Area {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

fn bars(bounds: Option<Area>, width: u32, height: u32) -> Bars {
    let Some(b) = bounds else {
        return Bars::None;
    };
    // (narrower bar, whether the opposite one is within MAX_SKEW of it)
    let bar = |start: u32, len: u32, total: u32| {
        let end = total - (start + len);
        let narrower = start.min(end);
        if narrower < least(total) {
            (0, true)
        } else {
            (narrower, start.abs_diff(end) <= MAX_SKEW)
        }
    };
    let ((side, side_even), (cap, cap_even)) =
        (bar(b.x, b.width, width), bar(b.y, b.height, height));
    let area = Area {
        x: side,
        y: cap,
        width: width - 2 * side,
        height: height - 2 * cap,
    };
    if side == 0 && cap == 0 {
        Bars::None
    } else if side > 0 && cap > 0 {
        Bars::Doubtful(area, Doubt::BothAxes)
    } else if !(side_even && cap_even) {
        Bars::Doubtful(area, Doubt::Unequal)
    } else if area.width * 10 < width * MIN_TENTHS || area.height * 10 < height * MIN_TENTHS {
        Bars::Doubtful(area, Doubt::TooSmall)
    } else {
        Bars::Picture(area)
    }
}

/// Whether the picture in a `frame`, both as width and height, can have this `size`.
pub fn can_be(size: (u32, u32), frame: (u32, u32)) -> bool {
    let ((width, height), (across, down)) = (size, frame);
    if width > across || height > down {
        return false;
    }
    let centred = Area {
        x: (across - width) / 2,
        y: (down - height) / 2,
        width,
        height,
    };
    size == frame || matches!(bars(Some(centred), across, down), Bars::Picture(_))
}

/// The recent frames that may narrow the picture: the last half to all of this
/// many, a second at 60 a second.
pub const RECENT_FRAMES: u32 = 60;

/// Opposite bars may differ by this many pixels (scaler rounding).
pub const MAX_SKEW: u32 = 4;

/// The narrowest bar in a frame that is `total` long on its axis.
pub fn least(total: u32) -> u32 {
    MIN_BAR.max(total / MIN_PART)
}

/// Bars narrower than this are a dark margin, not a scaler's bar.
pub const MIN_BAR: u32 = 4;

/// So are bars under this part of the frame: the chip stretches the dark edge of
/// a small screen. The narrowest real ones are 1/32 (2048x1080 in 16:9).
pub const MIN_PART: u32 = 64;

/// A picture spans at least this many tenths of the frame on the cropped axis
/// (a 9:16 portrait screen in a 16:9 frame spans 3.2).
pub const MIN_TENTHS: u32 = 3;

/// Black bars found in the frames of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bars {
    /// No bars, or no content yet.
    None,
    /// A picture scaled into the frame with bars on one axis.
    Picture(Area),
    /// Dark borders that do not look like a scaler's bars, and the area they
    /// leave.
    Doubtful(Area, Doubt),
}

impl fmt::Display for Bars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let area = |f: &mut fmt::Formatter<'_>, a: &Area| {
            write!(f, "{}x{} at {},{}", a.width, a.height, a.x, a.y)
        };
        match self {
            Bars::None => write!(f, "none"),
            Bars::Picture(a) => area(f, a),
            Bars::Doubtful(a, doubt) => {
                area(f, a)?;
                write!(f, ", doubtful: {doubt:?}")
            }
        }
    }
}

/// Why dark borders are not taken for bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// Borders on both axes; a scaler that keeps the aspect ratio bars one.
    BothAxes,
    /// The area left is under [`MIN_TENTHS`] of the frame.
    TooSmall,
    /// Opposite bars differ by more than [`MAX_SKEW`]; a scaler centres the
    /// picture.
    Unequal,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A black YUY2 frame with luma `y` over `lit`.
    fn frame(width: u32, height: u32, lit: Area, y: u8) -> Vec<u8> {
        let mut f = Vec::with_capacity((width * height * 2) as usize);
        for row in 0..height {
            for col in 0..width {
                let inside = (lit.x..lit.x + lit.width).contains(&col)
                    && (lit.y..lit.y + lit.height).contains(&row);
                f.extend([if inside { y } else { 16 }, 128]);
            }
        }
        f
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
    fn bars_are_told_by_the_area_they_leave() {
        let area = Area {
            x: 128,
            y: 0,
            width: 1664,
            height: 1080,
        };
        assert_eq!(Bars::Picture(area).to_string(), "1664x1080 at 128,0");
        assert_eq!(Bars::None.to_string(), "none");
    }

    #[test]
    fn bounds_of_a_pillarboxed_frame() {
        let f = frame(32, 8, area(4, 0, 24, 8), 200);
        assert_eq!(content_bounds(&f, 32, 8, BLACK), Some(area(4, 0, 24, 8)));
    }

    #[test]
    fn the_outermost_columns_do_not_count() {
        // As the chip sharpens them.
        let sharpened = |lit| {
            let mut f = frame(32, 8, lit, 200);
            for row in f.as_chunks_mut::<{ 32 * 2 }>().0 {
                (row[0], row[31 * 2]) = (28, 28);
            }
            content_bounds(&f, 32, 8, BLACK)
        };
        let inner = area(4, 0, 24, 8);
        assert_eq!(sharpened(inner), Some(inner));
        assert_eq!(sharpened(area(0, 0, 0, 0)), None);
        let mut t = Tracker::default();
        t.add(sharpened(area(0, 0, 32, 8)), 32, 8);
        assert_eq!(t.bars(32, 8), Bars::None);
    }

    #[test]
    fn dark_content_above_the_threshold_counts() {
        let f = frame(32, 8, area(3, 2, 5, 1), BLACK + 1);
        assert_eq!(content_bounds(&f, 32, 8, BLACK), Some(area(3, 2, 5, 1)));
    }

    #[test]
    fn an_all_black_frame_has_no_bounds() {
        let f = frame(32, 8, area(0, 0, 0, 0), 200);
        assert_eq!(content_bounds(&f, 32, 8, BLACK), None);
    }

    #[test]
    fn the_picture_is_the_union_of_frames_since_the_last_black_one() {
        let mut t = Tracker::default();
        t.add(Some(area(16, 0, 8, 2)), 32, 8);
        t.add(Some(area(8, 3, 4, 5)), 32, 8);
        assert_eq!(t.bars(32, 8), Bars::Picture(area(8, 0, 16, 8)));
        t.add(None, 32, 8);
        assert_eq!(t.bars(32, 8), Bars::None);
        t.add(Some(area(4, 0, 24, 8)), 32, 8);
        assert_eq!(t.bars(32, 8), Bars::Picture(area(4, 0, 24, 8)));
    }

    #[test]
    fn doubtful_bars_give_way_to_steady_recent_ones() {
        // The source sent a wider picture, then rescaled without blanking.
        let mut t = Tracker::default();
        t.add(Some(area(8, 0, 40, 8)), 64, 8);
        t.add(Some(area(16, 0, 32, 8)), 64, 8);
        assert!(matches!(t.bars(64, 8), Bars::Doubtful(..)));
        for _ in 0..RECENT_FRAMES {
            t.add(Some(area(16, 0, 32, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::Picture(area(16, 0, 32, 8)));
    }

    #[test]
    fn bars_come_back_after_a_stray_frame_over_all_of_the_frame() {
        let mut t = Tracker::default();
        t.add(Some(area(16, 0, 32, 8)), 64, 8);
        t.add(Some(area(0, 0, 64, 8)), 64, 8);
        assert_eq!(t.bars(64, 8), Bars::None);
        for _ in 0..RECENT_FRAMES {
            t.add(Some(area(16, 0, 32, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::Picture(area(16, 0, 32, 8)));
        // Sharpening moves the edges a little.
        t.add(Some(area(0, 0, 64, 8)), 64, 8);
        for _ in 0..RECENT_FRAMES {
            t.add(Some(area(15, 0, 34, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::Picture(area(15, 0, 34, 8)));
    }

    #[test]
    fn dark_content_after_a_stray_frame_is_not_taken_for_bars() {
        let mut t = Tracker::default();
        t.add(Some(area(16, 0, 32, 8)), 64, 8);
        t.add(Some(area(0, 0, 64, 8)), 64, 8);
        for _ in 0..2 * RECENT_FRAMES {
            t.add(Some(area(24, 0, 16, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::None);
    }

    #[test]
    fn bars_of_a_usual_screen_are_found_without_a_black_frame() {
        // Windows 10 at 1920x1080, then 800x600 and 1280x1024 in the same signal.
        let add = |t: &mut Tracker, bounds, times| {
            for _ in 0..times {
                t.add(Some(bounds), 1920, 1080);
            }
            t.bars(1920, 1080)
        };
        let (full, vga) = (area(1, 0, 1918, 1080), area(240, 0, 1440, 1080));
        let sxga = area(285, 0, 1350, 1080);
        let mut t = Tracker::default();
        assert_eq!(add(&mut t, full, 1), Bars::None);
        assert_eq!(add(&mut t, vga, RECENT_FRAMES), Bars::Picture(vga));
        assert_eq!(add(&mut t, sxga, RECENT_FRAMES), Bars::Picture(sxga));
        assert_eq!(add(&mut t, vga, 1), Bars::Picture(vga));
        assert_eq!(add(&mut t, full, 1), Bars::None, "at once");
        // The edges of the picture are a little dark.
        let dim = area(242, 4, 1436, 1076);
        let mut t = Tracker::default();
        add(&mut t, full, 1);
        let Bars::Picture(a) = add(&mut t, dim, RECENT_FRAMES) else {
            panic!("{}", t.bars(1920, 1080));
        };
        assert_eq!((a.x, a.width), (242, 1436));
        // A film of 2.39:1, and something dark that is no usual screen.
        for other in [area(0, 138, 1920, 804), area(400, 0, 1120, 1080)] {
            let mut t = Tracker::default();
            add(&mut t, full, 1);
            assert_eq!(
                add(&mut t, other, 2 * RECENT_FRAMES),
                Bars::None,
                "{other:?}"
            );
        }
    }

    /// Runs `each` with a new tracker and its own random numbers, 300 times.
    fn histories(mut each: impl FnMut(&mut Tracker, &mut dyn FnMut(u32) -> u32)) {
        for seed in 1..=300u32 {
            let mut state = seed.wrapping_mul(0x9E37_79B9);
            let mut random = |below: u32| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state % below
            };
            let mut t = Tracker::default();
            each(&mut t, &mut random);
        }
    }

    fn random_content(random: &mut dyn FnMut(u32) -> u32) -> Option<Area> {
        let centred = |width| area((1920 - width) / 2, 0, width, 1080);
        Some(match random(8) {
            0 => return None,
            1 => area(1, 0, 1918, 1080),
            2 => centred(1440),
            3 => centred(1664),
            4 => area(0, 138, 1920, 804),
            5 => centred(2 + random(1900)),
            _ => {
                let (x, y) = (random(1900), random(1060));
                area(x, y, 1 + random(1920 - x), 1 + random(1080 - y))
            }
        })
    }

    #[test]
    fn content_is_never_cut_off() {
        histories(|t, random| {
            for _ in 0..40 {
                let content = random_content(random);
                for _ in 0..1 + random(2 * RECENT_FRAMES) {
                    t.add(content, 1920, 1080);
                    if let (Bars::Picture(p), Some(c)) = (t.bars(1920, 1080), content) {
                        assert!(union(Some(p), Some(c)) == Some(p), "{c:?} in {p:?}");
                    }
                }
            }
        });
    }

    #[test]
    fn a_usual_screen_is_found_whatever_was_there_before() {
        histories(|t, random| {
            for _ in 0..random(20) {
                let content = random_content(random);
                for _ in 0..1 + random(2 * RECENT_FRAMES) {
                    t.add(content, 1920, 1080);
                }
            }
            // The desktop, then another resolution of it without a black frame.
            t.add(Some(area(1, 0, 1918, 1080)), 1920, 1080);
            let width = [1440, 1350, 1728, 1620, 1664][random(5) as usize];
            let screen = area((1920 - width) / 2, 0, width, 1080);
            for _ in 0..RECENT_FRAMES {
                t.add(Some(screen), 1920, 1080);
            }
            assert_eq!(t.bars(1920, 1080), Bars::Picture(screen));
        });
    }

    #[test]
    fn black_beside_a_film_is_no_bar_once_the_pointer_was_there() {
        let add = |t: &mut Tracker, bounds, times| {
            for _ in 0..times {
                t.add(Some(bounds), 1920, 1080);
            }
            matches!(t.bars(1920, 1080), Bars::Picture(_))
        };
        let (desktop, film) = (area(1, 0, 1918, 1080), area(240, 0, 1440, 1080));
        for pointer in [area(100, 0, 1580, 1080), area(1, 0, 1679, 1080)] {
            // Also with a film from the start.
            for before in [1, 0] {
                let mut t = Tracker::default();
                add(&mut t, desktop, before);
                assert!(
                    add(&mut t, film, RECENT_FRAMES),
                    "it can be a screen of 4:3"
                );
                assert!(!add(&mut t, pointer, 1));
                assert!(!add(&mut t, film, 3 * RECENT_FRAMES), "{pointer:?}");
                // Another 4:3 after it.
                assert!(!add(&mut t, desktop, 1));
                assert!(add(&mut t, film, RECENT_FRAMES));
            }
        }
    }

    #[test]
    fn dark_content_of_a_picture_without_bars_is_not_taken_for_bars() {
        let mut t = Tracker::default();
        t.add(Some(area(0, 0, 64, 8)), 64, 8);
        for _ in 0..2 * RECENT_FRAMES {
            t.add(Some(area(16, 0, 32, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::None);
    }

    #[test]
    fn a_picture_is_not_narrowed_by_dark_content() {
        let mut t = Tracker::default();
        t.add(Some(area(16, 0, 32, 8)), 64, 8);
        for _ in 0..2 * RECENT_FRAMES {
            t.add(Some(area(24, 0, 16, 8)), 64, 8);
        }
        assert_eq!(t.bars(64, 8), Bars::Picture(area(16, 0, 32, 8)));
    }

    #[test]
    fn bars_within_the_skew_are_centred_on_the_narrower() {
        let mut t = Tracker::default();
        t.add(Some(area(8, 0, 48 - 8 - 8 - MAX_SKEW, 8)), 48, 8);
        assert_eq!(t.bars(48, 8), Bars::Picture(area(8, 0, 32, 8)));
    }

    #[test]
    fn unequal_bars_are_doubtful() {
        let mut t = Tracker::default();
        // Dark content at the right edge of a picture with 8-pixel bars.
        t.add(Some(area(8, 0, 48 - 8 - 8 - MAX_SKEW - 1, 8)), 48, 8);
        assert_eq!(
            t.bars(48, 8),
            Bars::Doubtful(area(8, 0, 32, 8), Doubt::Unequal)
        );
    }

    #[test]
    fn letterbox_bars() {
        let mut t = Tracker::default();
        t.add(Some(area(0, 6, 32, 20)), 32, 32);
        assert_eq!(t.bars(32, 32), Bars::Picture(area(0, 6, 32, 20)));
    }

    #[test]
    fn narrow_dark_margins_are_not_bars() {
        let mut t = Tracker::default();
        t.add(
            Some(area(MIN_BAR - 1, 2, 32 - 2 * (MIN_BAR - 1), 28)),
            32,
            32,
        );
        assert_eq!(t.bars(32, 32), Bars::None);
    }

    #[test]
    fn dark_edges_of_a_stretched_small_screen_are_not_bars() {
        // A dark desktop of 800x600 and of 1024x768, as measured.
        for dark in [area(8, 17, 1902, 1063), area(5, 14, 1907, 1066)] {
            let mut t = Tracker::default();
            t.add(Some(dark), 1920, 1080);
            assert_eq!(t.bars(1920, 1080), Bars::None, "{dark:?}");
        }
        // The narrowest bars of a usual screen: 2048x1080.
        let mut t = Tracker::default();
        t.add(Some(area(0, 34, 1920, 1012)), 1920, 1080);
        let between = Bars::Picture(area(0, 34, 1920, 1012));
        assert_eq!(t.bars(1920, 1080), between);
    }

    #[test]
    fn borders_on_both_axes_are_doubtful() {
        let mut t = Tracker::default();
        t.add(Some(area(4, 6, 24, 20)), 32, 32);
        assert_eq!(
            t.bars(32, 32),
            Bars::Doubtful(area(4, 6, 24, 20), Doubt::BothAxes)
        );
    }

    #[test]
    fn a_portrait_screen_is_a_picture_but_a_sliver_is_doubtful() {
        // 9:16 in a 1920x1080 frame: 608 of 1920 columns.
        let mut t = Tracker::default();
        t.add(Some(area(656, 0, 608, 1080)), 1920, 1080);
        assert_eq!(t.bars(1920, 1080), Bars::Picture(area(656, 0, 608, 1080)));
        let mut t = Tracker::default();
        t.add(Some(area(760, 0, 400, 1080)), 1920, 1080);
        assert_eq!(
            t.bars(1920, 1080),
            Bars::Doubtful(area(760, 0, 400, 1080), Doubt::TooSmall)
        );
    }
}
