//! The transport led by another device.

use std::time::{Duration, Instant};

use audiostrada_core::edit;
use audiostrada_engine::Chase;
use audiostrada_midi::follow::{Place, Status};

use super::Document;

/// How often the engine is told the leader's place again.
const TOLD_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, Default)]
pub(super) struct Following {
    /// The leader's start obeyed, and when it was last told.
    line: Option<(u64, Instant)>,
    stands: Option<u64>,
}

/// The tempo a leader's clock means: whole tenths are never heard exactly.
fn rounded(bpm: f64) -> f64 {
    let tenths = (bpm * 10.0).round() / 10.0;
    if (bpm - tenths).abs() < 0.04 {
        tenths
    } else {
        (bpm * 100.0).round() / 100.0
    }
}

impl Document {
    /// Plays, stops and moves as the leader does. A project of a single tempo takes the one of
    /// its clock; with tempo changes, it keeps them and only stays at the leader's place.
    pub fn follow(&mut self, status: &Status, now: Instant) {
        let Some(line) = status.line else {
            if self.following.line.take().is_some() {
                self.player.engine_mut().chase(None);
                if self.recording().is_some() {
                    self.stop_recording();
                }
                self.player.engine_mut().stop();
                // Its place is looked at next time, once the engine has stopped.
                return;
            }
            // First: the place in beats is read with it.
            if let Some(bpm) = status.bpm
                && !self.player.engine().playing()
            {
                self.take_tempo(bpm, 0.05);
            }
            if let Some((number, place)) = status.stands
                && self.following.stands != Some(number)
            {
                self.following.stands = Some(number);
                if !self.player.engine().playing() {
                    let seconds = self.seconds_at(place);
                    let rate = f64::from(self.project().sample_rate);
                    self.player.locate((seconds * rate) as u64);
                }
            }
            return;
        };
        let started = self.following.line.is_none_or(|l| l.0 != line.start);
        let told = self.following.line.map(|l| l.1);
        if !started && told.is_some_and(|t| now.saturating_duration_since(t) < TOLD_EVERY) {
            return;
        }
        if let Some(bpm) = status.bpm {
            // While playing, a slight change would move the song more than the drift it mends.
            self.take_tempo(bpm, if started { 0.05 } else { bpm * 0.01 });
        }
        self.following.line = Some((line.start, now));
        self.following.stands = status.stands.map(|s| s.0);
        let position = self.seconds_at(line.place) * f64::from(self.player.engine().sample_rate());
        self.player.engine_mut().chase(Some(Chase {
            position,
            at: line.at,
            start: line.start,
            launch: None,
        }));
    }

    /// Goes on alone from now.
    pub fn stop_following(&mut self) {
        if self.following.line.is_some() {
            self.player.engine_mut().chase(None);
        }
        self.following = Following::default();
    }

    fn seconds_at(&self, place: Place) -> f64 {
        match place {
            Place::Beat(beat) => self.project().tempo.beat_to_seconds(beat),
            Place::Seconds(seconds) => seconds,
        }
    }

    fn take_tempo(&mut self, bpm: f64, off: f64) {
        let bpm = rounded(bpm);
        if (self.project().tempo.tempos()[0].bpm - bpm).abs() >= off {
            self.set_shared_tempo(bpm);
        }
    }

    /// The tempo of a Link session, kept exact to stay in time; whether the project took it.
    #[cfg(feature = "link")]
    pub fn take_shared_tempo(&mut self, bpm: f64) -> bool {
        let hundredths = (bpm * 100.0).round() / 100.0;
        let near = (bpm - hundredths).abs() < 0.0005;
        self.set_shared_tempo(if near { hundredths } else { bpm })
    }

    fn set_shared_tempo(&mut self, bpm: f64) -> bool {
        let tempo = &self.project().tempo;
        if tempo.tempos().len() > 1 || !(20.0..=400.0).contains(&bpm) || self.recording().is_some()
        {
            return false;
        }
        let first = tempo.signatures()[0];
        let tempo = tempo.with_start(bpm, first.numerator, first.denominator);
        self.history
            .modify_unrecorded(|p| edit::set_tempo(p, tempo));
        true
    }
}
