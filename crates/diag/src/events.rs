//! A `tracing` subscriber that keeps the first and the recent events and writes
//! each as a JSON line. Spans are not tracked.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event as TracingEvent, Level, Metadata};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    /// Milliseconds since launch.
    pub t_ms: u64,
    /// Milliseconds since the Unix epoch.
    pub wall_ms: u64,
    pub level: String,
    pub target: String,
    pub message: String,
    pub fields: Vec<(String, String)>,
}

/// The first events since launch and the recent ones.
#[derive(Clone)]
pub struct Log(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    first: Vec<Event>,
    /// How many were dropped after the first ones, and the last of them.
    dropped: Option<(u64, Event)>,
    recent: VecDeque<Event>,
}

impl Log {
    /// Oldest first. An event that says how many stands for those that were not
    /// kept between the first and the recent ones.
    pub fn events(&self) -> Vec<Event> {
        let kept = self.0.lock().unwrap();
        let gap = kept.dropped.as_ref().map(|(count, last)| Event {
            level: Level::INFO.to_string(),
            target: "log".into(),
            message: "older events not kept".into(),
            fields: vec![("count".into(), count.to_string())],
            ..*last
        });
        let first = kept.first.iter().cloned();
        first
            .chain(gap)
            .chain(kept.recent.iter().cloned())
            .collect()
    }

    pub fn last(&self) -> Option<Event> {
        let kept = self.0.lock().unwrap();
        kept.recent.back().or(kept.first.last()).cloned()
    }
}

/// Bytes of lines that wait to be written. More are left out.
const MAX_WAITING: usize = 1 << 20;
/// The longest wait for the last lines.
const LAST_WITHIN: Duration = Duration::from_secs(1);

/// Writes lines from a thread of its own, so that an output that nobody reads
/// holds up no event. Dropping it waits for the last lines, but not for long.
pub struct Sink(Arc<Lines>);

#[derive(Default)]
struct Lines {
    state: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    lines: Vec<u8>,
    /// Some that are not in `lines` any more are being written.
    writing: bool,
    closed: bool,
}

impl Sink {
    pub fn new(mut out: impl Write + Send + 'static) -> Sink {
        let lines = Arc::new(Lines::default());
        let sink = Sink(lines.clone());
        thread::spawn(move || {
            while let Some(next) = lines.next() {
                // A failing output loses them; the log still has the events.
                let _ = out.write_all(&next);
            }
        });
        sink
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.closed = true;
        self.0.changed.notify_all();
        let left = |s: &mut Waiting| s.writing || !s.lines.is_empty();
        let _ = self.0.changed.wait_timeout_while(state, LAST_WITHIN, left);
    }
}

impl Lines {
    fn put(&self, line: &[u8]) {
        let mut state = self.state.lock().unwrap();
        if !state.closed && state.lines.len() + line.len() <= MAX_WAITING {
            state.lines.extend_from_slice(line);
            self.changed.notify_all();
        }
    }

    /// All that wait, once those before are written; `None` at the end.
    fn next(&self) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        state.writing = false;
        self.changed.notify_all();
        let idle = |s: &mut Waiting| s.lines.is_empty() && !s.closed;
        let mut state = self.changed.wait_while(state, idle).unwrap();
        state.writing = !state.lines.is_empty();
        state.writing.then(|| std::mem::take(&mut state.lines))
    }
}

pub struct Recorder {
    launched: Instant,
    max: Level,
    first: usize,
    recent: usize,
    log: Log,
    sink: Option<Arc<Lines>>,
    next_span: AtomicU64,
}

impl Recorder {
    /// Events at `max` or more severe, the `first` and the last `recent` ones
    /// kept; each also goes to `sink` as one JSON line. Those with the path of a
    /// module as the target are from libraries, and count from `WARN` on.
    pub fn new(
        launched: Instant,
        max: Level,
        first: usize,
        recent: usize,
        sink: Option<&Sink>,
    ) -> Self {
        Recorder {
            launched,
            max,
            first,
            recent: recent.max(1),
            log: Log(Arc::default()),
            sink: sink.map(|s| s.0.clone()),
            next_span: AtomicU64::new(1),
        }
    }

    pub fn log(&self) -> Log {
        self.log.clone()
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    rest: Vec<(String, String)>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let mut s = String::new();
        let _ = write!(s, "{value:?}");
        self.put(field, s);
    }
}

impl Fields {
    fn put(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = value;
        } else {
            self.rest.push((field.name().to_string(), value));
        }
    }
}

impl tracing::Subscriber for Recorder {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let library = metadata.target().contains("::");
        let max = if library {
            self.max.min(Level::WARN)
        } else {
            self.max
        };
        *metadata.level() <= max
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::from_level(self.max))
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &TracingEvent<'_>) {
        let meta = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        let wall_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let e = Event {
            t_ms: self.launched.elapsed().as_millis() as u64,
            wall_ms,
            level: meta.level().to_string(),
            target: meta.target().to_string(),
            message: fields.message,
            fields: fields.rest,
        };
        if let Some(sink) = &self.sink
            && let Ok(mut line) = serde_json::to_vec(&e)
        {
            line.push(b'\n');
            sink.put(&line);
        }
        let mut kept = self.log.0.lock().unwrap();
        if kept.first.len() < self.first {
            kept.first.push(e);
            return;
        }
        if kept.recent.len() == self.recent
            && let Some(oldest) = kept.recent.pop_front()
        {
            let count = kept.dropped.as_ref().map_or(0, |(n, _)| *n);
            kept.dropped = Some((count + 1, oldest));
        }
        kept.recent.push_back(e);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// A sink the test can read back.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn events_keep_message_and_fields() {
        let rec = Recorder::new(Instant::now(), Level::INFO, 0, 10, None);
        let log = rec.log();
        tracing::subscriber::with_default(rec, || {
            tracing::warn!(target: "usb", serial = "12345678", status = 0x2be, "stream {} ended", 3);
            tracing::debug!(target: "usb", "below the level");
            tracing::info!("of a library");
        });
        let e = log.events();
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].level.as_str(), e[0].target.as_str()), ("WARN", "usb"));
        assert_eq!(e[0].message, "stream 3 ended");
        assert_eq!(
            e[0].fields,
            vec![
                ("serial".to_string(), "12345678".to_string()),
                ("status".to_string(), "702".to_string())
            ]
        );
        assert!(e[0].wall_ms > 0);
    }

    #[test]
    fn the_first_and_the_newest_are_kept() {
        let kept_of = |n| {
            let rec = Recorder::new(Instant::now(), Level::INFO, 3, 2, None);
            let log = rec.log();
            tracing::subscriber::with_default(rec, || {
                for i in 0..n {
                    tracing::info!(target: "test", "e{i}");
                }
            });
            let messages: Vec<_> = log.events().into_iter().map(|e| e.message).collect();
            (messages, log.last().map(|e| e.message), log.events())
        };
        assert_eq!(kept_of(0).1, None);
        let (messages, last, _) = kept_of(2);
        assert_eq!(messages, ["e0", "e1"]);
        assert_eq!(last.unwrap(), "e1");
        // Nothing is left out yet.
        assert_eq!(kept_of(5).0, ["e0", "e1", "e2", "e3", "e4"]);
        let (messages, last, events) = kept_of(9);
        assert_eq!(
            messages,
            ["e0", "e1", "e2", "older events not kept", "e7", "e8"]
        );
        assert_eq!(last.unwrap(), "e8");
        assert_eq!(events[3].fields, [("count".to_string(), "4".to_string())]);
        assert!(events.is_sorted_by_key(|e| (e.t_ms, e.wall_ms)));
    }

    #[test]
    fn each_event_is_one_json_line() {
        let out = Shared::default();
        let sink = Sink::new(out.clone());
        let rec = Recorder::new(Instant::now(), Level::INFO, 0, 2, Some(&sink));
        tracing::subscriber::with_default(rec, || {
            tracing::info!(target: "test", n = 1, "a \"quoted\" one");
            tracing::error!(target: "test", "b");
        });
        drop(sink);
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["message"], "a \"quoted\" one");
        assert_eq!(lines[0]["fields"][0], serde_json::json!(["n", "1"]));
        assert_eq!(lines[1]["level"], "ERROR");
    }

    #[test]
    fn an_output_that_nobody_reads_holds_up_no_event() {
        let (_nobody_reads, out) = std::io::pipe().unwrap();
        let sink = Sink::new(out);
        let rec = Recorder::new(Instant::now(), Level::INFO, 0, 1, Some(&sink));
        let log = rec.log();
        let (tell, told) = mpsc::channel();
        thread::spawn(move || {
            tracing::subscriber::with_default(rec, || {
                let long = "x".repeat(1000);
                (0..5000).for_each(|n| tracing::info!(target: "test", n, long, "one"));
            });
            drop(sink);
            tell.send(()).unwrap();
        });
        let ended = told.recv_timeout(Duration::from_secs(10));
        let last = log.last().unwrap().fields[0].1.clone();
        assert!(ended.is_ok() && last == "4999", "stopped at event {last}");
    }
}
