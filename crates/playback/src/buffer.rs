//! What lies between a stream and the output that plays it. The two run on
//! different clocks, and the stream arrives in bursts.

use std::collections::VecDeque;

use crate::Frame;

/// Frames that wait are held near this, which is the delay of the sound.
const TARGET_MS: usize = 40;
/// Above this the oldest frames are dropped, down to the target.
const MAX_MS: usize = 150;
/// Largest change of speed, inaudible and far above the 0.01 % by which real
/// clocks differ.
const MAX_CORRECTION: f64 = 0.005;
/// Change of speed for being off the target by all of it.
const GAIN: f64 = 0.01;
/// Part of the new level in the smoothed one, at each call of `fill`.
const SMOOTHING: f64 = 0.02;

const SILENCE: [f32; 2] = [0.0; 2];

pub struct Buffer {
    waiting: VecDeque<Frame>,
    target: usize,
    max: usize,
    /// Frames are being played, not collected up to the target.
    playing: bool,
    /// Smoothed number of waiting frames.
    level: f64,
    /// Frames of the stream per frame of the output, at equal clocks.
    step: f64,
    /// The next output frame lies at `position` between `from` (0) and `to` (1).
    position: f64,
    from: [f32; 2],
    to: [f32; 2],
    stats: Stats,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub received: u64,
    pub played: u64,
    /// Times the frames ran out while playing.
    pub underruns: u64,
    /// Times frames were dropped while playing.
    pub overruns: u64,
    /// Fewest frames that waited when the output asked, since the last call
    /// of [`Buffer::take_stats`].
    pub lowest: Option<usize>,
}

impl Buffer {
    /// For a stream of `rate` frames a second.
    pub fn new(rate: u32) -> Buffer {
        let frames = |ms: usize| rate as usize * ms / 1000;
        Buffer {
            waiting: VecDeque::new(),
            target: frames(TARGET_MS),
            max: frames(MAX_MS),
            playing: false,
            level: 0.0,
            step: 1.0,
            position: 2.0,
            from: SILENCE,
            to: SILENCE,
            stats: Stats::default(),
        }
    }

    /// Start anew for an output that takes `output` frames a second.
    pub fn connect(&mut self, rate: u32, output: u32) {
        *self = Buffer {
            step: f64::from(rate) / f64::from(output),
            stats: self.stats,
            ..Buffer::new(rate)
        };
    }

    /// Frames that wait.
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// The counts so far.
    pub fn take_stats(&mut self) -> Stats {
        let stats = self.stats;
        self.stats.lowest = None;
        stats
    }

    /// Add what arrived from the stream.
    pub fn push(&mut self, frames: &[Frame]) {
        self.stats.received += frames.len() as u64;
        self.waiting.extend(frames);
        if self.waiting.len() > self.max {
            self.waiting.drain(..self.waiting.len() - self.target);
            if self.playing {
                self.stats.overruns += 1;
            }
        }
    }

    /// Fill `out` for the output; silent until enough frames wait.
    pub fn fill(&mut self, out: &mut [[f32; 2]]) {
        let waiting = self.waiting.len();
        if !self.playing && waiting >= self.target {
            self.playing = true;
            self.level = waiting as f64;
        }
        if self.playing {
            self.level += (waiting as f64 - self.level) * SMOOTHING;
            let lowest = self.stats.lowest.map_or(waiting, |l| l.min(waiting));
            self.stats.lowest = Some(lowest);
        }
        let off = self.level / self.target as f64 - 1.0;
        let correction = match self.playing {
            true => (off * GAIN).clamp(-MAX_CORRECTION, MAX_CORRECTION),
            false => 0.0,
        };
        for frame in out {
            while self.position >= 1.0 {
                self.from = self.to;
                self.to = self.next();
                self.position -= 1.0;
            }
            let t = self.position as f32;
            *frame = [0, 1].map(|ch| self.from[ch] + (self.to[ch] - self.from[ch]) * t);
            self.position += self.step * (1.0 + correction);
        }
    }

    /// The next frame of the stream; silence while collecting.
    fn next(&mut self) -> [f32; 2] {
        if !self.playing {
            return SILENCE;
        }
        let Some(frame) = self.waiting.pop_front() else {
            self.playing = false;
            self.stats.underruns += 1;
            return SILENCE;
        };
        self.stats.played += 1;
        frame.map(|s| f32::from(s) / 32768.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame a millisecond: collects 40, holds 150.
    const RATE: u32 = 1000;

    fn ramp(frames: std::ops::RangeInclusive<i16>) -> Vec<Frame> {
        frames.map(|v| [v, -v]).collect()
    }

    /// Left samples of the next `n` output frames, as they were pushed.
    fn play(buffer: &mut Buffer, n: usize) -> Vec<f32> {
        let mut out = vec![[9.0; 2]; n];
        buffer.fill(&mut out);
        for [l, r] in &out {
            assert_eq!(*l, -*r, "left and right stay apart");
        }
        out.iter().map(|f| f[0] * 32768.0).collect()
    }

    #[test]
    fn playing_starts_once_enough_waits() {
        let mut b = Buffer::new(RATE);
        b.push(&ramp(1..=39));
        assert_eq!(play(&mut b, 3), [0.0; 3]);
        b.push(&ramp(40..=40));
        let out: Vec<f32> = play(&mut b, 5).iter().map(|s| s.round()).collect();
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn running_out_is_silent_until_enough_waits_again() {
        let mut b = Buffer::new(RATE);
        b.push(&ramp(1..=40));
        let out = play(&mut b, 60);
        assert_eq!(out[50..], [0.0; 10]);
        b.push(&ramp(1..=39));
        assert_eq!(play(&mut b, 5), [0.0; 5]);
        assert_eq!(b.take_stats().underruns, 1);
        assert_eq!(b.take_stats().played, 40);
    }

    #[test]
    fn too_much_is_cut_to_the_newest() {
        let mut b = Buffer::new(RATE);
        b.push(&ramp(1..=151));
        assert_eq!(b.len(), 40);
        assert_eq!(b.take_stats().overruns, 0, "nothing played yet");
        play(&mut b, 1);
        b.push(&ramp(1..=150));
        assert_eq!(b.take_stats().overruns, 1);
    }

    #[test]
    fn another_rate_of_the_output_is_converted() {
        let mut b = Buffer::new(RATE);
        b.connect(RATE, 2 * RATE);
        b.push(&ramp(1..=40));
        let out = play(&mut b, 12);
        let steps: Vec<f32> = out.windows(2).skip(4).map(|w| w[1] - w[0]).collect();
        assert!(steps.iter().all(|s| (s - 0.5).abs() < 0.02), "{steps:?}");
    }

    #[test]
    fn the_lowest_level_is_for_the_time_since_the_last_look() {
        let mut b = Buffer::new(RATE);
        b.push(&ramp(1..=100));
        play(&mut b, 60);
        play(&mut b, 1);
        let low = b.take_stats().lowest.unwrap();
        assert!((39..=41).contains(&low), "{low}");
        assert_eq!(b.take_stats().lowest, None);
    }

    /// Without correction, clocks this far apart run out or overflow within
    /// seven minutes.
    #[test]
    fn clocks_that_differ_play_for_an_hour_without_a_gap() {
        for ppm in [-300.0, 300.0] {
            let mut b = Buffer::new(5_000);
            let mut owed = 0.0;
            // 10 ms each.
            for tick in 0..360_000 {
                // The stream brings 8 ms at a time.
                let brought = (tick + 1) * 10 / 8 - tick * 10 / 8;
                for _ in 0..brought {
                    b.push(&[[1000; 2]; 40]);
                }
                owed += 50.0 * (1.0 + ppm * 1e-6);
                let mut out = vec![SILENCE; owed as usize];
                owed -= out.len() as f64;
                b.fill(&mut out);
            }
            let stats = b.take_stats();
            assert_eq!((stats.underruns, stats.overruns), (0, 0), "{ppm} ppm");
            assert!(stats.played > 17_900_000);
        }
    }
}
