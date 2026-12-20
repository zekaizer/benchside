//! Stands in for lost sound: repeats the last pitch period of the stream,
//! found by autocorrelation, and crossfades back to real sound. A long loss
//! fades to silence. Looks at past sound only, so it adds no delay.

use crate::audio::Frame;

/// Frames of history that are looked at: [`WINDOW`] plus the longest period.
const HISTORY: usize = 960;
/// Frames matched against the sound one period earlier.
const WINDOW: usize = 240;
const MIN_PERIOD: usize = 32;
const MAX_PERIOD: usize = HISTORY - WINDOW;
/// Frames over which real sound takes over again.
const CROSSFADE: usize = 32;
/// Frames of a loss at full level, then frames over which it fades out.
const HOLD: usize = 480;
const FADE: usize = 1440;

#[derive(Default)]
pub struct Concealer {
    /// The stream so far; at most 2 x [`HISTORY`] frames.
    history: Vec<Frame>,
    loss: Option<Loss>,
}

struct Loss {
    /// Repeated for as long as the loss lasts. Empty without enough history.
    period: Vec<Frame>,
    /// Frames made up so far.
    frames: usize,
}

impl Loss {
    /// The next made-up frame.
    fn next(&mut self) -> [f32; 2] {
        let frame = match self.period.len() {
            0 => [0; 2],
            n => self.period[self.frames % n],
        };
        let faded = self.frames.saturating_sub(HOLD) as f32 / FADE as f32;
        self.frames += 1;
        frame.map(|s| f32::from(s) * (1.0 - faded).max(0.0))
    }
}

impl Concealer {
    /// Append `frames` that were received to `out`.
    pub fn received(&mut self, frames: impl ExactSizeIterator<Item = Frame>, out: &mut Vec<Frame>) {
        let start = out.len();
        let fade = CROSSFADE.min(frames.len());
        let mut loss = self.loss.take();
        out.extend(frames.enumerate().map(|(i, real)| match &mut loss {
            Some(loss) if i < fade => {
                let made_up = loss.next();
                let weight = (i + 1) as f32 / (fade + 1) as f32;
                let mix = |ch: usize| f32::from(real[ch]) * weight + made_up[ch] * (1.0 - weight);
                [mix(0).round() as i16, mix(1).round() as i16]
            }
            _ => real,
        }));
        self.remember(&out[start..]);
    }

    /// Append `frames` frames in place of lost ones to `out`.
    pub fn lost(&mut self, frames: usize, out: &mut Vec<Frame>) {
        let mut loss = self.loss.take().unwrap_or_else(|| Loss {
            period: self.last_period().to_vec(),
            frames: 0,
        });
        let start = out.len();
        out.extend((0..frames).map(|_| loss.next().map(|s| s.round() as i16)));
        self.loss = Some(loss);
        self.remember(&out[start..]);
    }

    fn remember(&mut self, frames: &[Frame]) {
        self.history.extend_from_slice(frames);
        if self.history.len() > 2 * HISTORY {
            self.history.drain(..self.history.len() - HISTORY);
        }
    }

    /// The end of the history, as long as the lag at which the last
    /// [`WINDOW`] frames correlate best with the sound before them.
    fn last_period(&self) -> &[Frame] {
        let mono: Vec<f32> = self
            .history
            .iter()
            .map(|&[l, r]| f32::from(l) + f32::from(r))
            .collect();
        let n = mono.len();
        if n < WINDOW + MIN_PERIOD {
            return &[];
        }
        let energy = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
        let tail = &mono[n - WINDOW..];
        let tail_energy = energy(tail);
        let likeness = |lag: usize| {
            let earlier = &mono[n - WINDOW - lag..n - lag];
            let norm = (tail_energy * energy(earlier)).sqrt();
            let product: f32 = tail.iter().zip(earlier).map(|(a, b)| a * b).sum();
            if norm == 0.0 {
                f32::MIN
            } else {
                product / norm
            }
        };
        // The shortest of equally good lags.
        let lags = MIN_PERIOD..=MAX_PERIOD.min(n - WINDOW);
        let (best, _) = lags
            .map(|lag| (lag, likeness(lag)))
            .reduce(|best, next| if next.1 > best.1 { next } else { best })
            .expect("at least the shortest lag");
        &self.history[n - best..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;
    const AMPLITUDE: f64 = 8192.0;
    const PACKET: usize = 48;

    fn sine(hz: f64, frames: std::ops::Range<usize>) -> Vec<Frame> {
        let at = |i: usize| AMPLITUDE * (std::f64::consts::TAU * hz * i as f64 / RATE).sin();
        frames.map(|i| [at(i).round() as i16; 2]).collect()
    }

    /// A sine that arrives in packets, without those that `lose` names.
    fn stream(hz: f64, packets: usize, lose: impl Fn(usize) -> bool) -> Vec<Frame> {
        let mut concealer = Concealer::default();
        let mut out = Vec::new();
        for p in 0..packets {
            if lose(p) {
                concealer.lost(PACKET, &mut out);
            } else {
                let packet = sine(hz, p * PACKET..(p + 1) * PACKET);
                concealer.received(packet.into_iter(), &mut out);
            }
        }
        assert_eq!(out.len(), packets * PACKET, "the stream keeps its length");
        out
    }

    #[test]
    fn a_lost_packet_of_a_steady_tone_is_bridged() {
        for hz in [1000.0, 440.0, 97.0] {
            let out = stream(hz, 40, |p| p == 30);
            let ideal = sine(hz, 0..40 * PACKET);
            let error = |i: usize| (i32::from(out[i][0]) - i32::from(ideal[i][0])).abs();
            // The packet after the lost one is crossfaded.
            let worst = (30 * PACKET..32 * PACKET).map(error).max().unwrap();
            assert!(worst < (AMPLITUDE * 0.1) as i32, "{hz} Hz: {worst}");
        }
    }

    #[test]
    fn the_edges_of_lost_packets_have_no_step() {
        let hz = 440.0;
        let out = stream(hz, 60, |p| p > 20 && p % 5 == 0);
        let steps = out
            .windows(2)
            .map(|w| (i32::from(w[1][0]) - i32::from(w[0][0])).abs());
        let slope = AMPLITUDE * std::f64::consts::TAU * hz / RATE;
        let worst = steps.max().unwrap();
        assert!(f64::from(worst) < slope * 1.5, "{worst}, sine {slope:.0}");
    }

    #[test]
    fn a_long_loss_fades_to_silence() {
        let out = stream(440.0, 120, |p| p >= 20);
        assert!(out[21 * PACKET..30 * PACKET].iter().any(|f| *f != [0; 2]));
        assert!(out[110 * PACKET..].iter().all(|f| *f == [0; 2]));
    }

    #[test]
    fn a_loss_at_the_start_is_silent() {
        let out = stream(440.0, 3, |_| true);
        assert!(out.iter().all(|f| *f == [0; 2]));
    }
}
