use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;

struct Nothing;
impl diag::Sample for Nothing {
    fn sample(&self, _: &mut diag::Snapshot) {}
}

/// The source that a test steers.
#[derive(Default)]
struct Steered {
    broken: Option<String>,
    opened: usize,
    running: Arc<AtomicUsize>,
    feed: Option<Feed>,
    end: Option<OnEnd>,
}

struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn bench(steered: Steered) -> (Arc<Mutex<Steered>>, Running, Sound, Arc<AtomicUsize>) {
    let steered = Arc::new(Mutex::new(steered));
    let told = Arc::new(AtomicUsize::new(0));
    let (source, count) = (steered.clone(), told.clone());
    let open = move |feed: Feed, on_end: OnEnd| {
        let mut s = source.lock().unwrap();
        s.opened += 1;
        if let Some(e) = &s.broken {
            return Err(e.clone());
        }
        s.running.fetch_add(1, Ordering::SeqCst);
        (s.feed, s.end) = (Some(feed), Some(on_end));
        Ok(Source {
            counters: Arc::new(Nothing),
            running: Box::new(Counted(s.running.clone())),
        })
    };
    let notify = move || {
        count.fetch_add(1, Ordering::SeqCst);
    };
    let (running, sound) = start(open, Arc::new(notify));
    (steered, running, sound, told)
}

#[track_caller]
fn wait(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ignore(_: &[Frame]) {}

#[test]
fn listeners_hear_the_sound_until_they_stop() {
    let (steered, _running, sound, _) = bench(Steered::default());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let listen = |name| {
        let heard = heard.clone();
        sound.listen(move |f| heard.lock().unwrap().push((name, f.to_vec())))
    };
    let (_a, b) = (listen('a'), listen('b'));
    wait("running", || sound.state() == State::Running);
    let mut feed = steered.lock().unwrap().feed.take().unwrap();
    feed(&[[1, 2]]);
    drop(b);
    feed(&[[3, 4]]);
    let expected = [
        ('a', vec![[1, 2]]),
        ('b', vec![[1, 2]]),
        ('a', vec![[3, 4]]),
    ];
    assert_eq!(*heard.lock().unwrap(), expected);
}

#[test]
fn the_source_runs_only_while_somebody_listens() {
    let (steered, _running, sound, _) = bench(Steered::default());
    let running = steered.lock().unwrap().running.clone();
    let opened = || steered.lock().unwrap().opened;
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((sound.state(), opened()), (State::Off, 0));
    let first = sound.listen(ignore);
    let second = sound.listen(ignore);
    wait("running", || sound.state() == State::Running);
    drop(first);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((sound.state(), opened()), (State::Running, 1));
    drop(second);
    wait("off", || sound.state() == State::Off);
    assert_eq!(running.load(Ordering::SeqCst), 0);
    let _again = sound.listen(ignore);
    wait("running again", || sound.state() == State::Running);
    assert_eq!((running.load(Ordering::SeqCst), opened()), (1, 2));
}

#[test]
fn what_cannot_be_opened_is_not_tried_for_nobody() {
    let (_, _running, sound, _) = bench(Steered {
        broken: Some("taken".into()),
        ..Steered::default()
    });
    let listening = sound.listen(ignore);
    let taken = State::Unavailable("taken".into());
    wait("told why", || sound.state() == taken);
    drop(listening);
    wait("off", || sound.state() == State::Off);
}

#[test]
fn the_late_end_of_a_stopped_source_is_not_that_of_the_next_one() {
    let (steered, _running, sound, _) = bench(Steered::default());
    let listening = sound.listen(ignore);
    wait("running", || sound.state() == State::Running);
    let end = steered.lock().unwrap().end.take().unwrap();
    drop(listening);
    wait("off", || sound.state() == State::Off);
    let _again = sound.listen(ignore);
    wait("running again", || sound.state() == State::Running);
    end("late".into());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(sound.state(), State::Running);
    assert_eq!(steered.lock().unwrap().opened, 2);
}

#[test]
fn a_source_that_ends_is_started_again_for_the_same_listeners() {
    let (steered, _running, sound, _) = bench(Steered::default());
    let heard = Arc::new(AtomicUsize::new(0));
    let count = heard.clone();
    let _listening = sound.listen(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    wait("running", || sound.state() == State::Running);
    let end = steered.lock().unwrap().end.take().unwrap();
    end("broke".into());
    let broke = State::Unavailable("broke".into());
    wait("told that it broke", || sound.state() == broke);
    wait("opened again", || {
        let s = steered.lock().unwrap();
        s.opened == 2 && s.running.load(Ordering::SeqCst) == 1
    });
    wait("running", || sound.state() == State::Running);
    let mut feed = steered.lock().unwrap().feed.take().unwrap();
    feed(&[[0; 2]]);
    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failure_that_stays_the_same_is_told_once() {
    let (steered, running, sound, told) = bench(Steered {
        broken: Some("taken".into()),
        ..Steered::default()
    });
    let _listening = sound.listen(ignore);
    wait("tried twice", || steered.lock().unwrap().opened == 2);
    drop(running);
    assert_eq!(sound.state(), State::Unavailable("taken".into()));
    // Of the opening and of the failure.
    assert_eq!(told.load(Ordering::SeqCst), 2);
}

#[test]
fn closing_stops_the_source() {
    let (steered, running, sound, _) = bench(Steered::default());
    let _listening = sound.listen(ignore);
    wait("running", || sound.state() == State::Running);
    let count = steered.lock().unwrap().running.clone();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    drop(running);
    assert_eq!(count.load(Ordering::SeqCst), 0);
}
