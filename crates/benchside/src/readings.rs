//! What the commands that read the text in the picture told about it, as diagnostic values
//! (ADR 0002).

use std::sync::Mutex;

use diag::{Sample, Snapshot};
use ipc::Reading;

use crate::models::{self, Installed};

#[derive(Default)]
pub struct Readings(Mutex<Option<Kept>>);

/// Since the first reading; the times are of the last command.
#[derive(Default)]
struct Kept {
    wait: bool,
    korean: bool,
    opened_ms: u64,
    first_ms: Option<u64>,
    /// Of a picture of which only the changes were read.
    again_ms: Option<u64>,
    peak: Option<u64>,
    pictures: u64,
    lines_read: u64,
    lines_kept: u64,
    found: u64,
    over: u64,
}

impl Readings {
    pub fn take(&self, reading: Reading) {
        let mut kept = self.0.lock().unwrap();
        let kept = kept.get_or_insert_default();
        match reading {
            Reading::Opened { wait, korean, ms } => {
                (kept.wait, kept.korean, kept.opened_ms) = (wait, korean, ms);
                (kept.first_ms, kept.again_ms, kept.peak) = (None, None, None);
            }
            Reading::Looked {
                first,
                ms,
                lines_read,
                lines_kept,
                peak,
            } => {
                match first {
                    true => kept.first_ms = Some(ms),
                    false => kept.again_ms = Some(ms),
                }
                kept.peak = peak;
                kept.pictures += 1;
                kept.lines_read += lines_read;
                kept.lines_kept += lines_kept;
            }
            Reading::Waited {
                found,
                ms,
                pictures,
            } => {
                match found {
                    true => kept.found += 1,
                    false => kept.over += 1,
                }
                tracing::info!(target: "reading", found, ms, pictures, "waited for a text");
            }
        }
    }
}

impl Sample for Readings {
    fn sample(&self, out: &mut Snapshot) {
        if let Ok(folder) = models::folder() {
            let installed = models::installed(&folder);
            let text = match installed {
                Installed::Yes => "installed",
                Installed::Partly => "incomplete",
                Installed::No => "not installed",
            };
            out.text("models", text);
            if installed == Installed::Yes {
                out.gauge("models_mb", models::bytes() as f64 / 1e6);
            }
        }
        let kept = self.0.lock().unwrap();
        let Some(kept) = &*kept else {
            return;
        };
        out.text("last_for", if kept.wait { "wait text" } else { "text" });
        let letters = match kept.korean {
            true => "Korean and Latin",
            false => "Latin",
        };
        out.text("last_letters", letters);
        out.gauge("last_open_ms", kept.opened_ms as f64);
        if let Some(ms) = kept.first_ms {
            out.gauge("last_first_ms", ms as f64);
        }
        if let Some(ms) = kept.again_ms {
            out.gauge("last_again_ms", ms as f64);
        }
        if let Some(bytes) = kept.peak {
            out.gauge("last_peak_mb", bytes as f64 / f64::from(1 << 20));
        }
        out.counter("pictures", kept.pictures);
        out.counter("lines_read", kept.lines_read);
        out.counter("lines_kept", kept.lines_kept);
        out.counter("waits_found", kept.found);
        out.counter("waits_over", kept.over);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use diag::Value;
    use diag::events::Recorder;

    use super::*;

    fn looked(first: bool, ms: u64) -> Reading {
        Reading::Looked {
            first,
            ms,
            lines_read: 3,
            lines_kept: 40,
            peak: Some(200 << 20),
        }
    }

    /// Without those of the models that are installed here.
    fn values(readings: &Readings) -> Vec<(String, Value)> {
        let mut snapshot = Snapshot::default();
        readings.sample(&mut snapshot);
        let values = snapshot.iter().map(|(k, v)| (k.to_owned(), v.clone()));
        values.filter(|(k, _)| !k.starts_with("models")).collect()
    }

    fn value(readings: &Readings, key: &str) -> Option<Value> {
        let all = values(readings).into_iter();
        all.into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[test]
    fn the_times_are_of_the_last_command_and_the_counts_of_all() {
        let readings = Readings::default();
        assert_eq!(values(&readings), [], "nothing was read");
        let opened = |wait, korean| Reading::Opened {
            wait,
            korean,
            ms: 300,
        };
        for reading in [opened(true, false), looked(true, 600), looked(false, 120)] {
            readings.take(reading);
        }
        let text = |text: &str| Some(Value::Text(text.into()));
        assert_eq!(value(&readings, "last_for"), text("wait text"));
        assert_eq!(value(&readings, "last_letters"), text("Latin"));
        assert_eq!(value(&readings, "last_first_ms"), Some(Value::Gauge(600.0)));
        assert_eq!(value(&readings, "last_again_ms"), Some(Value::Gauge(120.0)));
        assert_eq!(value(&readings, "last_peak_mb"), Some(Value::Gauge(200.0)));
        readings.take(opened(false, true));
        readings.take(looked(true, 700));
        assert_eq!(value(&readings, "last_for"), text("text"));
        assert_eq!(value(&readings, "last_letters"), text("Korean and Latin"));
        assert_eq!(value(&readings, "last_open_ms"), Some(Value::Gauge(300.0)));
        assert_eq!(value(&readings, "last_first_ms"), Some(Value::Gauge(700.0)));
        assert_eq!(value(&readings, "last_again_ms"), None);
        assert_eq!(value(&readings, "pictures"), Some(Value::Counter(3)));
        assert_eq!(value(&readings, "lines_read"), Some(Value::Counter(9)));
        assert_eq!(value(&readings, "lines_kept"), Some(Value::Counter(120)));
    }

    #[test]
    fn the_end_of_a_wait_is_counted_and_an_event() {
        let recorder = Recorder::new(Instant::now(), tracing::Level::INFO, 0, 5, None);
        let log = recorder.log();
        let readings = Readings::default();
        tracing::subscriber::with_default(recorder, || {
            for found in [true, false, true] {
                readings.take(Reading::Waited {
                    found,
                    ms: 5280,
                    pictures: 11,
                });
            }
        });
        assert_eq!(value(&readings, "waits_found"), Some(Value::Counter(2)));
        assert_eq!(value(&readings, "waits_over"), Some(Value::Counter(1)));
        let last = log.last().expect("an event");
        assert_eq!(
            (last.target.as_str(), last.message.as_str()),
            ("reading", "waited for a text")
        );
        let fields = [("found", "true"), ("ms", "5280"), ("pictures", "11")];
        let fields = fields.map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(last.fields, fields);
    }
}
