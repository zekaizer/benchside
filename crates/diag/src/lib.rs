//! Typed diagnostics: components fill a [`Snapshot`] through [`Sample`]; the
//! app keeps a [`History`] of snapshots and derives every rate from it.

pub mod events;

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Value {
    /// Cumulative since the component started; only grows.
    Counter(u64),
    Gauge(f64),
    Bool(bool),
    Text(String),
}

/// Denominator of a derived value.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Per {
    /// Seconds of host time between snapshots.
    Second,
    /// Steps of another counter (full key).
    Counter(String),
}

/// `scale * Δnum / Δper` between two snapshots.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ratio {
    pub num: String,
    pub per: Per,
    pub scale: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub values: BTreeMap<String, Value>,
    pub ratios: BTreeMap<String, Ratio>,
    #[serde(skip)]
    prefix: String,
}

/// A component that reports itself. Reads only state it already holds:
/// sampling never touches a device.
pub trait Sample {
    fn sample(&self, out: &mut Snapshot);
}

impl<T: Sample + ?Sized> Sample for std::sync::Arc<T> {
    fn sample(&self, out: &mut Snapshot) {
        (**self).sample(out);
    }
}

impl Snapshot {
    fn key(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.prefix)
        }
    }

    pub fn counter(&mut self, key: &str, v: u64) {
        self.values.insert(self.key(key), Value::Counter(v));
    }

    pub fn gauge(&mut self, key: &str, v: f64) {
        self.values.insert(self.key(key), Value::Gauge(v));
    }

    pub fn flag(&mut self, key: &str, v: bool) {
        self.values.insert(self.key(key), Value::Bool(v));
    }

    pub fn text(&mut self, key: &str, v: impl Into<String>) {
        self.values.insert(self.key(key), Value::Text(v.into()));
    }

    /// `scale * Δnum` per second of host time.
    pub fn rate(&mut self, key: &str, num: &str, scale: f64) {
        let ratio = Ratio {
            num: self.key(num),
            per: Per::Second,
            scale,
        };
        self.ratios.insert(self.key(key), ratio);
    }

    /// `scale * Δnum / Δden`, both counters of this snapshot.
    pub fn ratio(&mut self, key: &str, num: &str, den: &str, scale: f64) {
        let ratio = Ratio {
            num: self.key(num),
            per: Per::Counter(self.key(den)),
            scale,
        };
        self.ratios.insert(self.key(key), ratio);
    }

    fn counter_value(&self, key: &str) -> Option<u64> {
        match self.values.get(key)? {
            Value::Counter(v) => Some(*v),
            _ => None,
        }
    }

    /// Run `f` with every key it writes under `prefix.`.
    pub fn with(&mut self, prefix: &str, f: impl FnOnce(&mut Snapshot)) {
        let inner = self.key(prefix);
        let outer = std::mem::replace(&mut self.prefix, inner);
        f(self);
        self.prefix = outer;
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Every value, by its key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// How the derived value `key` is made.
    pub fn ratio_of(&self, key: &str) -> Option<&Ratio> {
        self.ratios.get(key)
    }

    /// Add `other`'s values and ratios; its keys are already full.
    pub fn extend(&mut self, other: Snapshot) {
        self.values.extend(other.values);
        self.ratios.extend(other.ratios);
    }

    /// `key value` pairs under `prefix.`, keys relative to it, joined by `, `.
    pub fn line(&self, prefix: &str) -> String {
        let dot = format!("{prefix}.");
        self.values
            .iter()
            .filter_map(|(k, v)| Some(format!("{} {v}", k.strip_prefix(&dot)?)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Counter(v) => write!(f, "{v}"),
            Value::Gauge(v) => write!(f, "{v}"),
            Value::Bool(v) => write!(f, "{v}"),
            Value::Text(v) => f.write_str(v),
        }
    }
}

/// What a counter did between two snapshots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// From its end to the latest snapshot.
    pub ago: Duration,
    pub took: Duration,
    pub grown: u64,
}

impl Step {
    pub fn per_second(&self) -> f64 {
        self.grown as f64 / self.took.as_secs_f64()
    }
}

/// Snapshots taken at host times (since launch), oldest first.
#[derive(Serialize)]
pub struct History {
    snapshots: VecDeque<(Duration, Snapshot)>,
    #[serde(skip)]
    capacity: usize,
}

impl History {
    pub fn new(capacity: usize) -> Self {
        History {
            snapshots: VecDeque::new(),
            capacity: capacity.max(2),
        }
    }

    pub fn push(&mut self, at: Duration, snapshot: Snapshot) {
        if self.snapshots.len() == self.capacity {
            self.snapshots.pop_front();
        }
        self.snapshots.push_back((at, snapshot));
    }

    pub fn latest(&self) -> Option<&(Duration, Snapshot)> {
        self.snapshots.back()
    }

    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &(Duration, Snapshot)> {
        self.snapshots.iter()
    }

    /// The latest snapshot's ratios over the step from the one before. `None`
    /// for a ratio whose denominator did not move or whose counters went
    /// back (the component restarted).
    /// The derived values under `prefix.` as `key value` pairs, `-` for none.
    pub fn derived_line(&self, prefix: &str) -> String {
        let dot = format!("{prefix}.");
        self.derived()
            .iter()
            .filter_map(|(k, v)| {
                let v = v.map_or("-".into(), |v| format!("{v:.2}"));
                Some(format!("{} {v}", k.strip_prefix(&dot)?))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// How `counter` grew from snapshot to snapshot over the last `within`,
    /// oldest first. One that went back was started again from 0.
    pub fn steps(&self, counter: &str, within: Duration) -> Vec<Step> {
        let Some((last, _)) = self.snapshots.back() else {
            return Vec::new();
        };
        let pairs = self.snapshots.iter().zip(self.snapshots.iter().skip(1));
        pairs
            .filter(|((from, _), _)| *last - *from <= within)
            .filter_map(|((from, before), (to, now))| {
                let (old, new) = (before.counter_value(counter)?, now.counter_value(counter)?);
                Some(Step {
                    ago: *last - *to,
                    took: *to - *from,
                    grown: new.checked_sub(old).unwrap_or(new),
                })
            })
            .collect()
    }

    /// What `counter` did since the snapshot before the latest.
    pub fn last_step(&self, counter: &str) -> Option<Step> {
        let ((last, _), (before, _)) = (self.snapshots.back()?, self.snapshots.iter().nth_back(1)?);
        self.steps(counter, *last - *before).pop()
    }

    pub fn derived(&self) -> BTreeMap<String, Option<f64>> {
        let Some((t1, now)) = self.snapshots.back() else {
            return BTreeMap::new();
        };
        let before = self
            .snapshots
            .len()
            .checked_sub(2)
            .map(|i| &self.snapshots[i]);
        let step = |key: &str| {
            let (_, prev) = before?;
            now.counter_value(key)?
                .checked_sub(prev.counter_value(key)?)
        };
        now.ratios
            .iter()
            .map(|(key, r)| {
                let per = match &r.per {
                    Per::Second => before.map(|(t0, _)| t1.saturating_sub(*t0).as_secs_f64()),
                    Per::Counter(den) => step(den).map(|d| d as f64),
                };
                let value = step(&r.num)
                    .zip(per.filter(|p| *p > 0.0))
                    .map(|(n, p)| r.scale * n as f64 / p);
                (key.clone(), value)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    fn video(frames: u64, pts_steps: u64, sof: u64) -> Snapshot {
        let mut s = Snapshot::default();
        s.with("video", |s| {
            s.counter("frames", frames);
            s.counter("pts_steps", pts_steps);
            s.counter("sof_steps", sof);
            s.text("format", "YUY2");
            s.rate("recv_fps", "frames", 1.0);
            s.ratio("source_fps", "pts_steps", "sof_steps", 1000.0);
        });
        s
    }

    #[test]
    fn keys_nest_under_prefixes() {
        let mut s = Snapshot::default();
        s.with("usb", |s| s.with("12345678", |s| s.gauge("temp", 1.5)));
        s.counter("top", 3);
        assert_eq!(s.get("usb.12345678.temp"), Some(&Value::Gauge(1.5)));
        assert_eq!(s.get("top"), Some(&Value::Counter(3)));
        let v = video(0, 0, 0);
        assert_eq!(
            v.ratios.get("video.source_fps"),
            Some(&Ratio {
                num: "video.pts_steps".into(),
                per: Per::Counter("video.sof_steps".into()),
                scale: 1000.0
            })
        );
    }

    #[test]
    fn ratios_are_derived_from_the_last_step() {
        let mut h = History::new(10);
        h.push(secs(1.0), video(100, 100, 1000));
        assert_eq!(h.derived().get("video.recv_fps"), Some(&None));
        h.push(secs(3.0), video(220, 221, 3000));
        let d = h.derived();
        assert_eq!(d["video.recv_fps"], Some(60.0));
        assert_eq!(d["video.source_fps"], Some(60.5));
    }

    #[test]
    fn a_still_denominator_or_a_restart_has_no_value() {
        let mut h = History::new(10);
        h.push(secs(1.0), video(100, 100, 1000));
        h.push(secs(2.0), video(100, 100, 1000));
        assert_eq!(h.derived()["video.source_fps"], None);
        assert_eq!(h.derived()["video.recv_fps"], Some(0.0));
        h.push(secs(3.0), video(5, 5, 50));
        assert_eq!(h.derived()["video.recv_fps"], None);
        assert_eq!(h.derived()["video.source_fps"], None);
    }

    #[test]
    fn snapshots_merge_and_render_by_prefix() {
        let mut all = Snapshot::default();
        all.extend(video(61, 60, 1000));
        let mut audio = Snapshot::default();
        audio.with("audio", |s| s.gauge("peak", 0.25));
        all.extend(audio);
        assert_eq!(all.get("audio.peak"), Some(&Value::Gauge(0.25)));
        assert!(all.ratios.contains_key("video.source_fps"));
        assert_eq!(
            all.line("video"),
            "format YUY2, frames 61, pts_steps 60, sof_steps 1000"
        );
        assert_eq!(all.line("audio"), "peak 0.25");
        assert_eq!(all.line("none"), "");
    }

    #[test]
    fn derived_values_render_by_prefix() {
        let mut h = History::new(10);
        h.push(secs(1.0), video(100, 100, 1000));
        assert_eq!(h.derived_line("video"), "recv_fps -, source_fps -");
        h.push(secs(2.0), video(161, 162, 2000));
        assert_eq!(h.derived_line("video"), "recv_fps 61.00, source_fps 62.00");
        assert_eq!(h.derived_line("audio"), "");
    }

    #[test]
    fn steps_are_those_of_the_time_asked_for() {
        let mut h = History::new(10);
        assert_eq!(h.steps("video.frames", secs(60.0)), []);
        for (at, frames) in [(1.0, 10), (2.0, 70), (4.0, 100), (5.0, 8)] {
            h.push(secs(at), video(frames, 0, 0));
        }
        let step = |ago, took, grown| Step {
            ago: secs(ago),
            took: secs(took),
            grown,
        };
        let all = [step(3.0, 1.0, 60), step(1.0, 2.0, 30), step(0.0, 1.0, 8)];
        assert_eq!(h.steps("video.frames", secs(60.0)), all);
        assert_eq!(h.steps("video.frames", secs(3.5)), all[1..]);
        assert_eq!(h.steps("video.format", secs(60.0)), []);
        assert_eq!(all[1].per_second(), 15.0);
    }

    #[test]
    fn history_serializes_values_untagged() {
        let mut h = History::new(2);
        h.push(secs(1.5), video(7, 0, 0));
        let j = serde_json::to_value(&h).unwrap();
        let s = &j["snapshots"][0];
        assert_eq!(s[0]["secs"], 1);
        assert_eq!(s[1]["values"]["video.frames"], 7);
        assert_eq!(s[1]["values"]["video.format"], "YUY2");
        assert_eq!(s[1]["ratios"]["video.recv_fps"]["per"], "Second");
    }

    #[test]
    fn flags_render_and_serialize_as_booleans() {
        let mut s = Snapshot::default();
        s.with("kvm", |s| s.flag("caps_lock", true));
        assert_eq!(s.line("kvm"), "caps_lock true");
        assert_eq!(
            serde_json::to_value(&s).unwrap()["values"]["kvm.caps_lock"],
            true
        );
    }

    #[test]
    fn history_keeps_the_newest() {
        let mut h = History::new(2);
        for i in 0..5u32 {
            h.push(secs(f64::from(i)), video(i.into(), 0, 0));
        }
        let kept: Vec<_> = h.iter().map(|(at, _)| at.as_secs()).collect();
        assert_eq!(kept, vec![3, 4]);
    }
}
