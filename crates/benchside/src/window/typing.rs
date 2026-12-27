//! Types a text on the target, one character after the other, so that it can be
//! stopped.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use device::input::{Action, Input, Reply};
use device::{Notify, text};
use eframe::egui::{Align2, Event, Key, Margin, RichText, TextEdit, Ui};

use super::bar::button_width;
use super::theme::{MENU_WIDTH, Palette};
use crate::gate::Gate;

/// How long the bar tells how it went.
const SHOWN: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Typing {
        typed: usize,
        total: usize,
    },
    Typed,
    Stopped {
        typed: usize,
        total: usize,
    },
    /// Not all of it, and why.
    Failed(String),
}

/// Shared with the thread that types.
#[derive(Default)]
struct Progress {
    typed: AtomicUsize,
    stop: AtomicBool,
}

struct Work {
    total: usize,
    progress: Arc<Progress>,
    end: Receiver<News>,
}

pub struct Typing {
    text: String,
    /// Why nothing was typed or pasted.
    refused: Option<String>,
    work: Option<Work>,
    last: Option<(Instant, News)>,
    /// All of the text was typed since the last frame.
    done: bool,
    repaint: Notify,
}

impl Typing {
    pub fn new(repaint: Notify) -> Typing {
        Typing {
            text: String::new(),
            refused: None,
            work: None,
            last: None,
            done: false,
            repaint,
        }
    }

    /// To be called after [`Typing::news`]. Closes the menu that it is in once the text
    /// was typed.
    pub fn show(&mut self, ui: &mut Ui, gate: &Gate, input: &Input) {
        if self.done {
            ui.close();
        }
        ui.input_mut(|i| i.events.retain_mut(|event| self.takes(event)));
        let (label, about) = match self.work {
            None => ("Type", "Types on a US keyboard layout"),
            Some(_) => ("Stop", STOP),
        };
        let (field, button) = ui
            .horizontal(|ui| {
                let button = button_width(ui, label) + ui.spacing().item_spacing.x;
                let field = TextEdit::singleline(&mut self.text)
                    .hint_text("Text to type")
                    .interactive(self.work.is_none())
                    .margin(Margin::symmetric(8, 4))
                    .align(Align2::LEFT_CENTER)
                    .desired_width(MENU_WIDTH - button);
                let field = ui.add(field);
                (field, ui.button(label).on_hover_text(about))
            })
            .inner;
        if field.changed() {
            self.refused = None;
        }
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        // Only the first click of several: it changes what the button does.
        let again = button.double_clicked() || button.triple_clicked();
        let clicked = button.clicked() && !again;
        match self.work {
            Some(_) if clicked => self.stop(),
            None if entered || clicked => self.start(gate, input),
            _ => {}
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(why).color(Palette::of(ui).error));
        }
    }

    /// Whether the field gets `event`. It would make a space of a line break.
    fn takes(&mut self, event: &mut Event) -> bool {
        let (Event::Paste(text) | Event::MiddleClickPaste { text, .. }) = event else {
            return true;
        };
        let line_breaks = ['\r', '\n'];
        // Who copies a whole line has the one at its end too.
        text.truncate(text.trim_end_matches(line_breaks).len());
        let several = text.contains(line_breaks);
        if several {
            let why = "Nothing pasted: the text has several lines. Paste one at a time.";
            self.refused = Some(why.into());
        }
        !several
    }

    fn start(&mut self, gate: &Gate, input: &Input) {
        let strokes = match text::strokes(&self.text) {
            Ok(strokes) if strokes.is_empty() => return,
            Ok(strokes) => strokes,
            Err(c) => {
                let why = format!("Nothing typed: a US keyboard has no key for {c:?}.");
                self.refused = Some(why);
                return;
            }
        };
        self.refused = None;
        let progress = Arc::<Progress>::default();
        let (ended, end) = mpsc::channel();
        self.work = Some(Work {
            total: strokes.len(),
            progress: progress.clone(),
            end,
        });
        let (gate, input, repaint) = (gate.clone(), input.clone(), self.repaint.clone());
        thread::spawn(move || {
            let send = |actions| {
                let sent = gate.send(&input, actions);
                let taken = sent.ok_or("a script controls the target")?;
                Reply::wait(taken).map_err(|e| e.to_string())
            };
            let news = type_all(strokes, &progress, &*repaint, send);
            // Before the repaint, for `is_busy`.
            drop(progress);
            let _ = ended.send(news);
            repaint();
        });
    }

    /// Whether a text is being typed. Not from [`Typing::news`], which only the bar asks
    /// for: without one the end would not be seen.
    pub fn is_busy(&self) -> bool {
        let work = self.work.as_ref();
        work.is_some_and(|w| Arc::strong_count(&w.progress) > 1)
    }

    /// Leave out what is not typed yet.
    pub fn stop(&self) {
        if let Some(work) = &self.work {
            work.progress.stop.store(true, Ordering::Relaxed);
        }
    }

    /// While it types, and for a few seconds after it ended.
    pub fn news(&mut self, now: Instant) -> Option<News> {
        self.done = false;
        if let Some(work) = &self.work {
            match work.end.try_recv() {
                Err(TryRecvError::Empty) => {
                    return Some(News::Typing {
                        typed: work.progress.typed.load(Ordering::Relaxed),
                        total: work.total,
                    });
                }
                ended => {
                    self.done = ended == Ok(News::Typed);
                    if self.done {
                        // It may be a password.
                        self.text.clear();
                    }
                    self.last = ended.ok().map(|news| (now, news));
                    self.work = None;
                }
            }
        }
        let (came, news) = self.last.as_ref()?;
        (now.duration_since(*came) < SHOWN).then(|| news.clone())
    }
}

pub const STOP: &str = "Leave out the rest of the text";

/// `tell` is called once `progress` has the next number. `send` returns once the
/// target has got the actions. They are whole keystrokes, so nothing is held down
/// between them.
fn type_all(
    strokes: Vec<Vec<Action>>,
    progress: &Progress,
    mut tell: impl FnMut(),
    mut send: impl FnMut(Vec<Action>) -> Result<(), String>,
) -> News {
    let total = strokes.len();
    for (typed, stroke) in strokes.into_iter().enumerate() {
        if progress.stop.load(Ordering::Relaxed) {
            let _ = send(vec![Action::CapsLockBack]);
            return News::Stopped { typed, total };
        }
        if let Err(why) = send(stroke) {
            let _ = send(vec![Action::CapsLockBack]);
            return News::Failed(why);
        }
        progress.typed.store(typed + 1, Ordering::Relaxed);
        tell();
    }
    News::Typed
}

#[cfg(test)]
mod tests {
    use super::*;
    use device::input::{Ch343, Chip};
    use eframe::egui::{Context, Id, PointerButton, Popup, PopupCloseBehavior, Pos2, RawInput};

    /// The field for the text, in an open menu.
    struct Menu {
        ctx: Context,
        typing: Typing,
        gate: Gate,
        input: Input,
    }

    impl Menu {
        fn new() -> Menu {
            let no_chip = || Err::<Chip<Ch343>, String>("none".into());
            let (_, input) = device::input::start(no_chip, Default::default(), Arc::new(|| {}));
            let menu = Menu {
                ctx: Context::default(),
                typing: Typing::new(Arc::new(|| {})),
                gate: Gate::new(Arc::new(|| {})),
                input,
            };
            menu.open();
            menu
        }

        fn with_the_focus() -> Menu {
            let mut menu = Menu::new();
            // egui finds out how large the menu is before it shows it.
            menu.frame(vec![]);
            menu.frame(vec![Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
            assert!(menu.ctx.text_edit_focused());
            menu
        }

        fn open(&self) {
            Popup::open_id(&self.ctx, Id::unique("menu"));
        }

        /// As the bar does it. Returns whether the menu is open.
        fn frame(&mut self, events: Vec<Event>) -> bool {
            self.typing.news(Instant::now());
            let mut open = false;
            let raw = RawInput {
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(raw, |ui| {
                let id = Id::unique("menu");
                Popup::new(id, ui.ctx().clone(), Pos2::ZERO, ui.layer_id())
                    .open_memory(None)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| self.typing.show(ui, &self.gate, &self.input));
                open = Popup::is_any_open(ui.ctx());
            });
            output.textures_delta.clear();
            open
        }

        /// On the button beside the field.
        fn click(&mut self) {
            let area = self.ctx.memory(|m| m.area_rect(Id::unique("menu")));
            let area = area.expect("the menu was drawn");
            let pos = Pos2::new(area.right() - 20.0, area.center().y);
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        }

        /// As if a text was being typed. Returns how to end it.
        fn works(&mut self) -> (Arc<Progress>, mpsc::Sender<News>) {
            let progress = Arc::<Progress>::default();
            let (ended, end) = mpsc::channel();
            self.typing.work = Some(Work {
                total: 7,
                progress: progress.clone(),
                end,
            });
            (progress, ended)
        }
    }

    #[test]
    fn a_double_click_on_stop_does_not_type_the_text_again() {
        let mut menu = Menu::new();
        menu.typing.text = "hunter2".into();
        let (progress, ended) = menu.works();
        menu.frame(vec![]);
        menu.frame(vec![]);
        menu.click();
        assert!(progress.stop.load(Ordering::Relaxed));
        ended.send(News::Stopped { typed: 3, total: 7 }).unwrap();
        menu.frame(vec![]);
        assert!(menu.typing.work.is_none());
        menu.click();
        assert!(menu.typing.work.is_none(), "it is typed from its start");
    }

    #[test]
    fn a_double_click_on_type_does_not_stop_the_text() {
        // Frames of 1/60 s between the clicks, and whether the second one stops it.
        for (frames, stops) in [(3, false), (30, true)] {
            let mut menu = Menu::new();
            menu.frame(vec![]);
            menu.frame(vec![]);
            menu.click();
            let (progress, _ended) = menu.works();
            for _ in 0..frames {
                menu.frame(vec![]);
            }
            menu.click();
            assert_eq!(progress.stop.load(Ordering::Relaxed), stops, "{frames}");
        }
    }

    #[test]
    fn a_line_that_is_pasted_does_not_end_with_a_space() {
        for (pasted, line) in [
            ("hunter2", "hunter2"),
            ("hunter2\n", "hunter2"),
            ("a\r\n", "a"),
            ("a \n\n", "a "),
            ("\n", ""),
        ] {
            let mut menu = Menu::with_the_focus();
            menu.frame(vec![Event::Paste(pasted.into())]);
            assert_eq!(menu.typing.text, line, "{pasted:?}");
            assert_eq!(menu.typing.refused, None, "{pasted:?}");
        }
    }

    #[test]
    fn several_lines_are_not_pasted_as_one() {
        let mut menu = Menu::with_the_focus();
        menu.frame(vec![Event::Paste("ls".into())]);
        menu.frame(vec![Event::Paste("cd /tmp\nls".into())]);
        assert_eq!(menu.typing.text, "ls");
        menu.frame(vec![]);
        assert!(menu.typing.refused.is_some());
        menu.typing.start(&menu.gate, &menu.input);
        assert_eq!(menu.typing.refused, None, "what is there can be typed");
    }

    #[test]
    fn why_nothing_was_typed_or_pasted_is_told_until_the_field_changes() {
        for refused in ["\u{e9}", "a\nb"] {
            let mut menu = Menu::with_the_focus();
            menu.frame(vec![Event::Paste(refused.into())]);
            menu.typing.start(&menu.gate, &menu.input);
            menu.frame(vec![]);
            assert!(menu.typing.refused.is_some(), "{refused:?}");
            menu.frame(vec![Event::Text("a".into())]);
            assert_eq!(menu.typing.refused, None, "{refused:?}");
        }
    }

    #[test]
    fn a_text_that_is_typed_to_its_end_is_gone_with_the_menu() {
        let (typed, total) = (3, 7);
        for (end, done) in [
            (Some(News::Typed), true),
            (Some(News::Stopped { typed, total }), false),
            (Some(News::Failed("refused".into())), false),
            // The thread panicked.
            (None, false),
        ] {
            let mut menu = Menu::new();
            let (ended, on_end) = mpsc::channel();
            menu.typing.text = "hunter2".into();
            menu.typing.work = Some(Work {
                total,
                progress: Default::default(),
                end: on_end,
            });
            assert!(menu.frame(vec![]), "there is a button to stop it");
            assert_eq!(menu.typing.text, "hunter2");
            if let Some(end) = end.clone() {
                ended.send(end).unwrap();
            }
            drop(ended);
            assert_eq!(menu.frame(vec![]), !done, "{end:?}");
            assert_eq!(menu.typing.text.is_empty(), done, "{end:?}");
            menu.open();
            assert!(
                menu.frame(vec![]) && menu.frame(vec![]),
                "it can be opened again"
            );
        }
    }

    #[test]
    fn a_text_is_typed_to_its_end() {
        let progress = Progress::default();
        let (mut sent, mut told) = (Vec::new(), Vec::new());
        let strokes = text::strokes("abc").unwrap();
        let tell = || told.push(progress.typed.load(Ordering::Relaxed));
        let news = type_all(strokes.clone(), &progress, tell, |actions| {
            assert_eq!(progress.typed.load(Ordering::Relaxed), sent.len());
            sent.push(actions);
            Ok(())
        });
        assert_eq!((news, sent), (News::Typed, strokes));
        assert_eq!(told, [1, 2, 3]);
    }

    #[test]
    fn a_text_that_is_stopped_leaves_out_the_rest() {
        let progress = Progress::default();
        let mut sent = Vec::new();
        let strokes = text::strokes("abcd").unwrap();
        let tell = || {};
        let news = type_all(strokes, &progress, tell, |actions| {
            sent.push(actions);
            progress.stop.store(sent.len() == 2, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!(news, News::Stopped { typed: 2, total: 4 });
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2], [Action::CapsLockBack]);
    }

    #[test]
    fn a_failure_ends_the_text() {
        let mut sent = Vec::new();
        let strokes = text::strokes("abcd").unwrap();
        let tell = || {};
        let news = type_all(strokes, &Progress::default(), tell, |actions| {
            sent.push(actions);
            match sent.len() {
                2 => Err("refused".into()),
                _ => Ok(()),
            }
        });
        assert_eq!(news, News::Failed("refused".into()));
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2], [Action::CapsLockBack]);
    }

    #[test]
    fn it_is_busy_until_the_text_ends_also_if_nobody_asks_how_it_went() {
        let no_chip = || Err::<Chip<Ch343>, String>("none".into());
        let (_running, input) = device::input::start(no_chip, Default::default(), Arc::new(|| {}));
        let (told, changed) = mpsc::channel();
        let told = std::sync::Mutex::new(told);
        let mut typing = Typing::new(Arc::new(move || {
            let _ = told.lock().unwrap().send(());
        }));
        assert!(!typing.is_busy());
        typing.text = "ab".into();
        typing.start(&Gate::new(Arc::new(|| {})), &input);
        // The end is all there is to tell: without a chip nothing is typed.
        changed
            .recv_timeout(Duration::from_secs(5))
            .expect("an end");
        assert!(!typing.is_busy());
    }

    #[test]
    fn it_is_busy_as_long_as_the_thread_that_types_is_there() {
        let mut typing = Typing::new(Arc::new(|| {}));
        let of_the_thread = Arc::<Progress>::default();
        typing.work = Some(Work {
            total: 2,
            progress: of_the_thread.clone(),
            end: mpsc::channel().1,
        });
        assert!(typing.is_busy());
        // Also when it panics.
        drop(of_the_thread);
        assert!(!typing.is_busy());
    }

    #[test]
    fn how_it_went_is_told_for_a_few_seconds() {
        let no_chip = || {
            let none: Result<device::input::Chip<device::input::Ch343>, _> = Err("none".into());
            none
        };
        let (_running, input) = device::input::start(no_chip, Default::default(), Arc::new(|| {}));
        let (told, changed) = mpsc::channel();
        let told = std::sync::Mutex::new(told);
        let mut typing = Typing::new(Arc::new(move || {
            let _ = told.lock().unwrap().send(());
        }));
        let now = Instant::now();
        assert_eq!(typing.news(now), None);
        typing.text = "ab".into();
        typing.start(&Gate::new(Arc::new(|| {})), &input);
        let news = loop {
            changed
                .recv_timeout(Duration::from_secs(5))
                .expect("an end");
            match typing.news(now) {
                Some(News::Typing { .. }) => {}
                news => break news,
            }
        };
        assert!(matches!(news, Some(News::Failed(_))), "{news:?}");
        assert!(typing.news(now + Duration::from_secs(5)).is_some());
        assert_eq!(typing.news(now + SHOWN), None);
    }
}
