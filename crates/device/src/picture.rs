//! The newest picture of a stream: handed from the stream's thread to its
//! consumers, with what changed in it and where its black bars are.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::PictureSettings;
use crate::bars::{self, Area, Bars, Evidence};

/// Rows per damage band.
pub const BAND_ROWS: u32 = 16;

/// Per-sample differences up to this do not count as a change: a source's
/// temporal dithering moves a static screen by 1 to 2 codes.
const TOLERANCE: u8 = 2;

/// New levels are in the frames from this one on after the chip took them.
const RELEVELLED: u64 = 2;

/// The longest wait for that frame.
const RELEVEL_WAIT: Duration = Duration::from_millis(250);

/// The newest complete frame, packed YUY2.
pub struct Frame {
    pub data: Vec<u8>,
    /// Increments with every published frame; 0 before the first.
    pub seq: u64,
    pub done_at: Instant,
    /// Per band of [`BAND_ROWS`] rows: changed since the last
    /// [`Frame::take_dirty`]. All set until the first take.
    dirty: Vec<bool>,
}

impl Frame {
    /// The bands changed since the previous call; clears them. For the one
    /// consumer that mirrors the picture elsewhere.
    pub fn take_dirty(&mut self) -> Vec<bool> {
        let bands = self.dirty.len();
        std::mem::replace(&mut self.dirty, vec![false; bands])
    }
}

/// Whether all of the picture is black.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    pub dark: bool,
    pub since: Instant,
    /// How long it had been the other way.
    pub after: Duration,
}

/// Reads the pictures of one stream. Older frames are overwritten, never queued.
pub struct Picture {
    width: u32,
    height: u32,
    newest: Mutex<Frame>,
    fresh: Condvar,
    judged: Mutex<Judged>,
    /// [`Picture::find_bars_again`] was called.
    again: AtomicBool,
    /// Luma at or below this is black; `None` while it changes.
    black: Mutex<Option<u8>>,
    shade: Mutex<Option<Shade>>,
    received: AtomicU64,
    changed: AtomicU64,
}

/// The last judgement of the bars.
struct Judged {
    bars: Bars,
    /// Of the newest frame.
    content: Option<Area>,
    evidence: Evidence,
    /// `bars` is so.
    since: Instant,
    changes: u64,
    /// Times that the frames before were forgotten.
    restarts: u64,
}

/// Publishes the pictures of one stream.
pub struct Publisher {
    picture: Arc<Picture>,
    /// Each band as it was when it last changed; empty before the first frame.
    reference: Vec<u8>,
    tracker: bars::Tracker,
    /// Of the last frame that was looked at.
    bounds: Option<Area>,
    /// The next frame counts for the bars even if it is like the last one.
    missed: bool,
}

/// Both ends for packed YUY2 frames of `width` x `height`. No bars are looked
/// for until the levels of the picture settings are known.
pub fn channel(width: u32, height: u32) -> (Publisher, Arc<Picture>) {
    let picture = Arc::new(Picture {
        width,
        height,
        newest: Mutex::new(Frame {
            data: vec![0; (width * height * 2) as usize],
            seq: 0,
            done_at: Instant::now(),
            dirty: vec![true; height.div_ceil(BAND_ROWS) as usize],
        }),
        fresh: Condvar::new(),
        judged: Mutex::new(Judged {
            bars: Bars::None,
            content: None,
            evidence: Evidence::default(),
            since: Instant::now(),
            changes: 0,
            restarts: 0,
        }),
        again: AtomicBool::new(false),
        black: Mutex::new(None),
        shade: Mutex::new(None),
        received: AtomicU64::new(0),
        changed: AtomicU64::new(0),
    });
    let publisher = Publisher {
        picture: picture.clone(),
        reference: Vec::new(),
        tracker: bars::Tracker::default(),
        bounds: None,
        missed: false,
    };
    (publisher, picture)
}

impl Publisher {
    /// Make `filled` the newest frame by swapping buffers; it comes back
    /// holding an older frame's buffer.
    pub fn publish(&mut self, filled: &mut Vec<u8>) {
        let done_at = Instant::now();
        let p = self.picture.clone();
        let dirty = self.compare(filled);
        let changed = dirty.contains(&true);
        if changed {
            p.changed.fetch_add(1, Ordering::Relaxed);
        }
        if p.again.swap(false, Ordering::Relaxed) {
            self.tracker = bars::Tracker::default();
            self.missed = true;
            p.judged.lock().unwrap().restarts += 1;
        }
        let black = *p.black.lock().unwrap();
        if let Some(black) = black {
            if changed || self.missed {
                self.bounds = bars::content_bounds(filled, p.width, p.height, black);
                p.shade_is(self.bounds.is_none(), done_at);
            }
            self.tracker.add(self.bounds, p.width, p.height);
            p.judged.lock().unwrap().renew(
                self.tracker.bars(p.width, p.height),
                self.bounds,
                self.tracker.evidence(),
                done_at,
            );
        }
        self.missed = black.is_none() && (changed || self.missed);
        {
            let mut newest = p.newest.lock().unwrap();
            std::mem::swap(&mut newest.data, filled);
            newest.seq += 1;
            newest.done_at = done_at;
            for (all, now) in newest.dirty.iter_mut().zip(&dirty) {
                *all |= now;
            }
        }
        p.received.fetch_add(1, Ordering::Relaxed);
        p.fresh.notify_all();
    }

    /// Which bands differ from their reference, which moves to the new content.
    fn compare(&mut self, frame: &[u8]) -> Vec<bool> {
        let band = (BAND_ROWS * self.picture.width * 2) as usize;
        if self.reference.is_empty() {
            self.reference = frame.to_vec();
            return vec![true; frame.len().div_ceil(band)];
        }
        self.reference
            .chunks_mut(band)
            .zip(frame.chunks(band))
            .map(|(old, new)| {
                let changed = differs(old, new);
                if changed {
                    old.copy_from_slice(new);
                }
                changed
            })
            .collect()
    }
}

impl Judged {
    fn renew(&mut self, bars: Bars, content: Option<Area>, evidence: Evidence, now: Instant) {
        if bars != self.bars {
            (self.bars, self.since) = (bars, now);
            self.changes += 1;
        }
        if self.evidence.all.is_some() && evidence.all.is_none() {
            self.restarts += 1;
        }
        (self.content, self.evidence) = (content, evidence);
    }
}

impl Picture {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The newest frame once its `seq` differs from `seq`; `None` after `timeout`.
    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> Option<MutexGuard<'_, Frame>> {
        let guard = self.newest.lock().unwrap();
        let (guard, _) = self
            .fresh
            .wait_timeout_while(guard, timeout, |f| f.seq == seq)
            .unwrap();
        (guard.seq != seq).then_some(guard)
    }

    /// Run `change`, which makes the chip give frames the levels of
    /// `settings`, and wait until frames have them. The bars stay as they are
    /// meanwhile, and after a failure until the next change.
    pub(crate) fn relevel<E>(
        &self,
        settings: &PictureSettings,
        change: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        *self.black.lock().unwrap() = None;
        change()?;
        let newest = self.newest.lock().unwrap();
        let relevelled = newest.seq + RELEVELLED;
        let waited = self
            .fresh
            .wait_timeout_while(newest, RELEVEL_WAIT, |f| f.seq < relevelled);
        drop(waited.unwrap());
        *self.black.lock().unwrap() = Some(bars::black(settings));
        Ok(())
    }

    /// Black bars in the frames so far.
    pub fn bars(&self) -> Bars {
        self.judged.lock().unwrap().bars
    }

    /// Forget what the frames so far said about black bars. The next one starts
    /// over, also if the picture does not change.
    pub fn find_bars_again(&self) {
        tracing::info!(target: "device", "looking for black bars again");
        self.again.store(true, Ordering::Relaxed);
    }

    /// The target's picture: the part inside black bars that a source added,
    /// the whole frame where there are none or they are in doubt.
    pub fn area(&self) -> Area {
        match self.bars() {
            Bars::Picture(a) => a,
            Bars::None | Bars::Doubtful(..) => self.whole(),
        }
    }

    /// The brightest luma in the outer `across` columns at the left and at the right
    /// and in the outer `down` rows at the top and at the bottom of the newest
    /// frame. Without the first and the last column, as for
    /// [`bars::content_bounds`].
    fn edge_luma(&self, across: u32, down: u32) -> [u32; 4] {
        let (w, h) = (self.width as usize, self.height as usize);
        let (across, down) = (across as usize, down as usize);
        let newest = self.newest.lock().unwrap();
        let brightest = |rows: std::ops::Range<usize>, columns: std::ops::Range<usize>| {
            let lines = newest
                .data
                .chunks_exact(w * 2)
                .take(rows.end)
                .skip(rows.start);
            let luma = lines.flat_map(|l| l[columns.start * 2..columns.end * 2].iter().step_by(2));
            luma.copied().max().unwrap_or(0).into()
        };
        [
            brightest(0..h, 1..across),
            brightest(0..h, w - across..w - 1),
            brightest(0..down, 1..w - 1),
            brightest(h - down..h, 1..w - 1),
        ]
    }

    /// The whole frame.
    pub fn whole(&self) -> Area {
        Area {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// `None` until the levels of the picture are known.
    pub fn shade(&self) -> Option<Shade> {
        *self.shade.lock().unwrap()
    }

    fn shade_is(&self, dark: bool, now: Instant) {
        let mut shade = self.shade.lock().unwrap();
        if shade.is_none_or(|s| s.dark != dark) {
            *shade = Some(Shade {
                dark,
                since: now,
                after: shade.map_or(Duration::ZERO, |s| now - s.since),
            });
        }
    }

    /// Frames published so far.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }
}

/// How the black bars are judged, and from what.
pub struct BarsCheck<'a>(pub &'a Picture);

impl diag::Sample for BarsCheck<'_> {
    fn sample(&self, out: &mut diag::Snapshot) {
        let p = self.0;
        let black = *p.black.lock().unwrap();
        let sides = |[l, r, t, b]: [u32; 4]| format!("L {l}  R {r}  T {t}  B {b}");
        {
            let j = p.judged.lock().unwrap();
            let dark = |content: Option<Area>| match content {
                Some(a) => sides([a.x, p.width - a.x - a.width, a.y, p.height - a.y - a.height]),
                None => "all".into(),
            };
            out.text("found", j.bars.to_string());
            out.text(
                "why",
                match (black, j.evidence.all) {
                    (None, None) => "the levels of the picture are not known yet".into(),
                    _ => j.evidence.why(p.width, p.height),
                },
            );
            out.gauge("unchanged_s", j.since.elapsed().as_secs_f64());
            out.text("dark_newest", dark(j.content));
            out.text("dark_recent", dark(j.evidence.recent));
            out.text("dark_all", dark(j.evidence.all));
            out.counter("changes", j.changes);
            out.counter("restarts", j.restarts);
        }
        let (across, down) = (bars::least(p.width), bars::least(p.height));
        out.text("least_bar", format!("{across} x {down}"));
        if let Some(black) = black {
            out.gauge("black_up_to_luma", black.into());
        }
        out.text("edge_luma", sides(p.edge_luma(across, down)));
    }
}

impl diag::Sample for Picture {
    fn sample(&self, out: &mut diag::Snapshot) {
        out.counter("received", self.received());
        out.counter("changed", self.changed.load(Ordering::Relaxed));
        out.rate("received_fps", "received", 1.0);
        out.rate("changed_fps", "changed", 1.0);
    }
}

/// Whether any sample of `a` and `b` differs by more than [`TOLERANCE`].
fn differs(a: &[u8], b: &[u8]) -> bool {
    // Blocks keep the inner loop free of branches, so it vectorizes. In bytes only -
    // `abs_diff` is compiled to 32 bits for each.
    let (blocks_a, rest_a) = a.as_chunks::<64>();
    let (blocks_b, rest_b) = b.as_chunks::<64>();
    let apart = |(x, y): (&u8, &u8)| x.saturating_sub(*y).max(y.saturating_sub(*x));
    let most = |x: &[u8], y: &[u8]| x.iter().zip(y).map(apart).fold(0, u8::max);
    let mut blocks = blocks_a.iter().zip(blocks_b);
    blocks.any(|(x, y)| most(x, y) > TOLERANCE) || most(rest_a, rest_b) > TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_differs_from_the_tolerance_on() {
        let far = |x: u8, y: u8| x.abs_diff(y) > TOLERANCE;
        for (x, y) in (0..=255).flat_map(|x| (0..=255).map(move |y| (x, y))) {
            // In a block, and behind the last one.
            for (len, at) in [(64, 0), (64, 63), (70, 64), (70, 69)] {
                let old = vec![x; len];
                let mut new = old.clone();
                new[at] = y;
                assert_eq!(differs(&old, &new), far(x, y), "{x} and {y} at {at}");
            }
        }
    }

    const W: u32 = 8;
    const H: u32 = 40; // three bands, the last one short

    fn grey(v: u8) -> Vec<u8> {
        vec![v; (W * H * 2) as usize]
    }

    fn dirty(p: &Picture) -> Vec<bool> {
        p.newest.lock().unwrap().take_dirty()
    }

    #[test]
    fn publishing_swaps_the_buffers_and_counts() {
        let (mut publisher, p) = channel(W, H);
        let mut buffer = grey(7);
        publisher.publish(&mut buffer);
        assert_eq!(buffer, grey(0));
        let f = p.wait_newer(0, Duration::ZERO).unwrap();
        assert_eq!((f.seq, &f.data), (1, &grey(7)));
        drop(f);
        assert_eq!(p.received(), 1);
        assert!(p.wait_newer(1, Duration::ZERO).is_none());
    }

    #[test]
    fn a_waiting_reader_wakes_on_the_next_frame() {
        let (mut publisher, p) = channel(W, H);
        let reader =
            std::thread::spawn(move || p.wait_newer(0, Duration::from_secs(10)).map(|f| f.seq));
        publisher.publish(&mut grey(1));
        assert_eq!(reader.join().unwrap(), Some(1));
    }

    #[test]
    fn only_the_band_of_a_changed_row_is_dirty() {
        let (mut publisher, p) = channel(W, H);
        publisher.publish(&mut grey(50));
        assert_eq!(dirty(&p), [true; 3]);
        publisher.publish(&mut grey(50));
        assert_eq!(dirty(&p), [false; 3]);
        let mut f = grey(50);
        f[(W * 2 * 20) as usize] = 99; // row 20
        publisher.publish(&mut f);
        assert_eq!(dirty(&p), [false, true, false]);
    }

    #[test]
    fn changes_add_up_until_they_are_taken() {
        let (mut publisher, p) = channel(W, H);
        publisher.publish(&mut grey(50));
        dirty(&p);
        for row in [0, 39] {
            let mut f = grey(50);
            f[(W * 2 * row) as usize] = 99;
            publisher.publish(&mut f);
        }
        assert_eq!(dirty(&p), [true, false, true]);
    }

    #[test]
    fn dithering_is_no_change_but_small_steps_add_up() {
        let (mut publisher, p) = channel(W, H);
        publisher.publish(&mut grey(50));
        dirty(&p);
        publisher.publish(&mut grey(52));
        assert_eq!(dirty(&p), [false; 3]);
        publisher.publish(&mut grey(53)); // 3 away from the reference
        assert_eq!(dirty(&p), [true; 3]);
    }

    #[test]
    fn the_area_leaves_out_black_bars() {
        let (w, h) = (64, 36);
        let (mut publisher, p) = channel(w, h);
        assert_eq!(p.area(), p.whole());
        let levels = PictureSettings::default();
        p.relevel(&levels, || Ok::<_, ()>(())).unwrap();
        let mut f = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                f.extend([if (8..56).contains(&x) { 200 } else { 16 }, 128]);
            }
        }
        publisher.publish(&mut f);
        let picture = Area {
            x: 8,
            y: 0,
            width: 48,
            height: h,
        };
        assert_eq!(p.area(), picture);
    }

    const WIDE: u32 = 64;
    const SMALL_BARS: u32 = 8;

    /// A frame with bars of `bar` beside a picture of `content`.
    fn wide(bar: u8, content: u8) -> Vec<u8> {
        let inside = SMALL_BARS..WIDE - SMALL_BARS;
        let row = (0..WIDE).map(|x| if inside.contains(&x) { content } else { bar });
        let row: Vec<u8> = row.flat_map(|y| [y, 128]).collect();
        row.repeat(H as usize)
    }

    fn bright(brightness: i8, contrast: u8) -> PictureSettings {
        PictureSettings {
            brightness,
            contrast,
            ..Default::default()
        }
    }

    fn inner() -> Bars {
        Bars::Picture(Area {
            x: SMALL_BARS,
            y: 0,
            width: WIDE - 2 * SMALL_BARS,
            height: H,
        })
    }

    #[test]
    fn a_picture_is_dark_while_all_of_it_is_black() {
        let (mut publisher, p) = channel(W, H);
        publisher.publish(&mut grey(16));
        assert_eq!(p.shade(), None, "the levels are unknown");
        p.relevel(&bright(0, 128), || Ok::<_, ()>(())).unwrap();
        publisher.publish(&mut grey(16));
        let first = p.shade().unwrap();
        assert!(first.dark);
        // Another black does not start it anew.
        publisher.publish(&mut grey(20));
        assert_eq!(p.shade(), Some(first));
        let mut lit = grey(16);
        lit[200] = 90;
        publisher.publish(&mut lit);
        let then = p.shade().unwrap();
        assert!(!then.dark && then.since > first.since);
    }

    #[test]
    fn bars_are_found_with_changed_levels() {
        // As the chip gives a bar of 16 and a picture of 95.
        for (brightness, contrast, bar, content) in [
            (0, 128, 16, 95),
            (40, 128, 56, 135),
            (40, 255, 71, 229),
            (40, 64, 48, 87),
            (-32, 192, 0, 110),
        ] {
            let (mut publisher, p) = channel(WIDE, H);
            publisher.publish(&mut wide(bar, content));
            assert_eq!(p.bars(), Bars::None, "the levels are unknown");
            p.relevel(&bright(brightness, contrast), || Ok::<_, ()>(()))
                .unwrap();
            // Also if the picture does not change.
            publisher.publish(&mut wide(bar, content));
            assert_eq!(p.bars(), inner(), "{brightness} {contrast}");
        }
    }

    #[test]
    fn bars_are_found_in_a_picture_that_stands_still() {
        let (mut publisher, p) = channel(WIDE, H);
        p.relevel(&bright(0, 128), || Ok::<_, ()>(())).unwrap();
        publisher.publish(&mut wide(95, 95));
        // 4:3 in the middle of 16:9.
        for _ in 0..bars::RECENT_FRAMES {
            publisher.publish(&mut wide(16, 95));
        }
        assert_eq!(p.bars(), inner());
    }

    #[test]
    fn the_check_of_the_bars_tells_what_it_saw() {
        let (mut publisher, p) = channel(WIDE, H);
        let value = |key: &str| {
            let mut s = diag::Snapshot::default();
            diag::Sample::sample(&BarsCheck(&p), &mut s);
            match s.get(key) {
                Some(diag::Value::Text(t)) => t.clone(),
                Some(diag::Value::Counter(n)) => n.to_string(),
                Some(diag::Value::Gauge(n)) => n.to_string(),
                other => format!("{other:?}"),
            }
        };
        assert_eq!(value("why"), "the levels of the picture are not known yet");
        p.relevel(&bright(0, 128), || Ok::<_, ()>(())).unwrap();
        assert_eq!(value("why"), "nothing but black so far");
        assert_eq!(value("black_up_to_luma"), "24");
        assert_eq!(value("least_bar"), "4 x 4");
        publisher.publish(&mut wide(16, 95));
        assert_eq!(value("found"), "48x40 at 8,0");
        assert_eq!(value("why"), "equal bars on one axis");
        assert_eq!(value("dark_newest"), "L 8  R 8  T 0  B 0");
        assert_eq!(value("edge_luma"), "L 16  R 16  T 95  B 95");
        publisher.publish(&mut wide(95, 95));
        assert_eq!(value("found"), "none");
        assert_eq!(value("why"), "content up to the edges");
        publisher.publish(&mut wide(16, 95));
        assert_eq!(value("why"), "content up to the edges");
        assert_eq!(value("dark_newest"), "L 8  R 8  T 0  B 0");
        assert_eq!(value("dark_all"), "L 1  R 1  T 0  B 0");
        assert_eq!(
            (value("changes"), value("restarts")),
            ("2".into(), "0".into())
        );
        publisher.publish(&mut wide(16, 16));
        assert_eq!(value("why"), "nothing but black so far");
        assert_eq!(value("dark_newest"), "all");
        publisher.publish(&mut wide(20, 20));
        assert_eq!(value("restarts"), "1");
    }

    #[test]
    fn bars_are_found_again_when_asked() {
        let (mut publisher, p) = channel(WIDE, H);
        p.relevel(&bright(0, 128), || Ok::<_, ()>(())).unwrap();
        publisher.publish(&mut wide(95, 95));
        publisher.publish(&mut wide(16, 95));
        assert_eq!(p.bars(), Bars::None, "the first frame had none");
        p.find_bars_again();
        publisher.publish(&mut wide(16, 95));
        assert_eq!(p.bars(), inner(), "the picture did not change");
        // Asked once, it starts over once.
        publisher.publish(&mut wide(95, 95));
        publisher.publish(&mut wide(16, 95));
        assert_eq!(p.bars(), Bars::None);
    }

    #[test]
    fn bars_stay_while_the_levels_change() {
        let (mut publisher, p) = channel(WIDE, H);
        p.relevel(&bright(0, 128), || Ok::<_, ()>(())).unwrap();
        publisher.publish(&mut wide(16, 95));
        assert_eq!(p.bars(), inner());
        let seen = p.clone();
        let change = || {
            // Two frames on their way, one with the new levels already.
            publisher.publish(&mut wide(16, 96));
            publisher.publish(&mut wide(56, 135));
            assert_eq!(seen.bars(), inner());
            Ok::<_, ()>(())
        };
        p.relevel(&bright(40, 128), change).unwrap();
        publisher.publish(&mut wide(56, 135));
        assert_eq!(p.bars(), inner());
        assert_eq!(
            p.relevel(&bright(0, 128), || Err("refused")),
            Err("refused")
        );
        publisher.publish(&mut wide(16, 95));
        publisher.publish(&mut wide(90, 95));
        assert_eq!(p.bars(), inner(), "unknown levels after a failure");
    }

    #[test]
    fn relevel_returns_once_frames_have_the_levels() {
        let (mut publisher, p) = channel(W, H);
        publisher.publish(&mut grey(1));
        let seen = p.clone();
        let waiting = std::thread::spawn(move || {
            let frames = || p.newest.lock().unwrap().seq;
            let mut before = 0;
            let change = || {
                before = frames();
                Ok::<_, ()>(())
            };
            p.relevel(&bright(1, 128), change).unwrap();
            (before, frames())
        });
        while !waiting.is_finished() {
            publisher.publish(&mut grey(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let (before, after) = waiting.join().unwrap();
        assert!(after >= before + RELEVELLED, "{before}, then {after}");
        // No frames: it does not wait for ever.
        let asked = Instant::now();
        seen.relevel(&bright(2, 128), || Ok::<_, ()>(())).unwrap();
        assert!(asked.elapsed() < 4 * RELEVEL_WAIT);
    }
}
