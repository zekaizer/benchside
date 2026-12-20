//! Plays the target's sound on this computer.

use std::sync::{Arc, Mutex};

use device::sound::{self, Listening};
use device::{Live, Notify};
use diag::{Sample, Snapshot};
use eframe::egui::Ui;
use playback::{Player, State};

use super::bar::caption;
use super::theme::{MENU_WIDTH, checkbox, slider};

/// Plays the stream of a generation, if any. Clones are the same player.
#[derive(Clone, Default)]
pub struct Playing(Arc<Mutex<Option<Played>>>);

struct Played {
    generation: u64,
    /// The device sends no sound without it.
    _listening: Listening,
    player: Player,
}

impl Sample for Playing {
    fn sample(&self, out: &mut Snapshot) {
        if let Some(played) = &*self.0.lock().unwrap() {
            out.with("playback", |o| played.player.sample(o));
        }
    }
}

pub struct Speaker {
    on: bool,
    /// 0 to 1.
    volume: f32,
    player: Playing,
    notify: Notify,
}

impl Speaker {
    /// `volume`: 0 to 1.
    pub fn new(volume: f32, notify: Notify) -> Speaker {
        Speaker {
            on: false,
            volume,
            player: Playing::default(),
            notify,
        }
    }

    /// Play `live`, unless it plays already or the sound is off.
    pub fn follow(&mut self, live: Option<&Live>) {
        let wanted = live.filter(|_| self.on);
        let playing = self.player.0.lock().unwrap().as_ref().map(|p| p.generation);
        if wanted.map(|l| l.generation) == playing {
            return;
        }
        let player = wanted.map(|l| {
            let player = Player::start(sound::RATE, self.volume, self.notify.clone());
            Played {
                generation: l.generation,
                _listening: l.sound.listen(player.feed()),
                player,
            }
        });
        let before = std::mem::replace(&mut *self.player.0.lock().unwrap(), player);
        // Waits for its thread, so not under the lock.
        drop(before);
    }

    pub fn tools(&mut self, ui: &mut Ui) {
        checkbox(ui, &mut self.on, "Play on this computer");
        let volume = ui.add_enabled_ui(self.on, |ui| {
            caption(ui, &format!("Volume {:.0}%", self.volume * 100.0));
            slider(ui, &mut self.volume, 0.0..=1.0, MENU_WIDTH)
        });
        if volume.inner.changed()
            && let Some(played) = &*self.player.0.lock().unwrap()
        {
            played.player.set_volume(self.volume);
        }
    }

    /// 0 to 1, or `None` if the sound is off.
    pub fn volume(&self) -> Option<f32> {
        self.on.then_some(self.volume)
    }

    /// [`Speaker::volume`] as if it was on.
    pub fn level(&self) -> f32 {
        self.volume
    }

    pub fn playing(&self) -> Playing {
        self.player.clone()
    }

    /// Why nothing is heard although the sound is on.
    pub fn problem(&self, sound: &sound::Sound) -> Option<String> {
        let played = self.player.0.lock().unwrap();
        match (sound.state(), played.as_ref()?.player.state()) {
            (sound::State::Unavailable(why), _) | (_, State::Failed(why)) => Some(why),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_is_off_until_somebody_turns_it_on() {
        let speaker = Speaker::new(1.0, Arc::new(|| {}));
        assert_eq!(speaker.volume(), None);
    }
}
