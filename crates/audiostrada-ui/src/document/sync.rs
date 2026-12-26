//! The transport led by another device.

use std::time::{Duration, Instant};

use audiostrada_core::edit;
use audiostrada_core::tempo::TempoMap;
use audiostrada_engine::Chase;
use audiostrada_midi::follow::{Line, Place, Status};

use super::Document;
use crate::i18n::tr;

/// How often the engine is told the leader's place again.
const TOLD_EVERY: Duration = Duration::from_millis(100);

/// A leader gone while recording may only be going round its loop: the take waits so long.
const LOOPING: Duration = Duration::from_millis(100);

#[derive(Debug, Default)]
pub(super) struct Following {
    /// The leader's line obeyed.
    line: Option<Line>,
    /// When the engine was last told.
    told: Option<Instant>,
    stands: Option<u64>,
    gone: Option<Instant>,
    tuned: Tuned,
    /// Numbers the tempos taken while playing: the song moved under the playhead.
    moved: u64,
}

/// How well the leader's tempo is known since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tuned {
    #[default]
    No,
    /// From a beat of its clock.
    Roughly,
    Finely,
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
            if self.following.line.is_some() {
                // A jump: its first tick is on its way.
                if status.starting {
                    return;
                }
                let gone = *self.following.gone.get_or_insert(now);
                if self.recording().is_some() && now.saturating_duration_since(gone) < LOOPING {
                    return;
                }
                // Only a place told since then is gone to.
                let seen = self.following.stands;
                self.stop_following();
                self.following.stands = seen;
                if self.recording().is_some() {
                    self.stop_recording();
                }
                self.player.engine_mut().stop();
            } else if let Some((number, place)) = status.stands
                && self.following.stands != Some(number)
                && !self.player.engine().playing()
            {
                self.following.stands = Some(number);
                let seconds = self.seconds_at(place);
                let rate = f64::from(self.project().sample_rate);
                self.player.locate((seconds * rate) as u64);
            }
            return;
        };
        self.following.gone = None;
        let started = self.following.line.is_none_or(|l| l.start != line.start);
        if started {
            self.following.tuned = Tuned::No;
        }
        self.following.line = Some(line);
        self.following.stands = status.stands.map(|s| s.0);
        if self.tune(status) {
            self.following.moved += u64::from(!started);
            // Told once the engine has the new tempo.
            self.following.told = None;
            return;
        }
        let told = self.following.told;
        if !started && told.is_some_and(|t| now.saturating_duration_since(t) < TOLD_EVERY) {
            return;
        }
        self.following.told = Some(now);
        let position = self.seconds_at(line.place) * f64::from(self.player.engine().sample_rate());
        self.player.engine_mut().chase(Some(Chase {
            position,
            at: line.at,
            start: line.start,
            launch: None,
            moved: self.following.moved,
        }));
    }

    /// Goes on alone from now.
    pub fn stop_following(&mut self) {
        self.player.engine_mut().chase(None);
        self.following = Following::default();
    }

    /// Where the leader playing is now, in project samples.
    pub(super) fn leader_position(&self, now: Instant) -> Option<u64> {
        let line = self.following.line?;
        let since = now.saturating_duration_since(line.at).as_secs_f64();
        let seconds = self.seconds_at(line.place) + since;
        Some((seconds.max(0.0) * f64::from(self.project().sample_rate)) as u64)
    }

    /// Takes the tempo of the leader's clock: from its first beat, better once heard longer,
    /// then only when it really changes, each time moving the song a little. Whether it did.
    fn tune(&mut self, status: &Status) -> bool {
        let Some(bpm) = status.bpm else {
            return false;
        };
        let off = match (self.following.tuned, status.steady) {
            (Tuned::No, _) | (Tuned::Roughly, true) => 0.05,
            (Tuned::Finely, true) => bpm * 0.0015,
            (_, false) => bpm * 0.01,
        };
        let taken = self.take_tempo(bpm, off);
        if status.steady {
            self.following.tuned = Tuned::Finely;
        } else if taken || self.following.tuned == Tuned::No {
            self.following.tuned = Tuned::Roughly;
        }
        taken
    }

    fn seconds_at(&self, place: Place) -> f64 {
        match place {
            Place::Beat(beat) => self.project().tempo.beat_to_seconds(beat),
            Place::Seconds(seconds) => seconds,
        }
    }

    fn take_tempo(&mut self, bpm: f64, off: f64) -> bool {
        let bpm = rounded(bpm);
        if (self.project().tempo.tempos()[0].bpm - bpm).abs() < off {
            return false;
        }
        let Some(tempo) = self.led_tempo(bpm) else {
            return false;
        };
        // One undo step for all the takes of a start: the tempo there was can come back.
        self.history
            .edit_merged(tr("Tempo of the external device"), "leader-tempo", |p| {
                edit::set_tempo(p, tempo);
            })
    }

    /// The tempo of a Link session, kept exact to stay in time; whether the project took it.
    #[cfg(feature = "link")]
    pub fn take_shared_tempo(&mut self, bpm: f64) -> bool {
        let hundredths = (bpm * 100.0).round() / 100.0;
        let near = (bpm - hundredths).abs() < 0.0005;
        let Some(tempo) = self.led_tempo(if near { hundredths } else { bpm }) else {
            return false;
        };
        self.history
            .modify_unrecorded(|p| edit::set_tempo(p, tempo));
        true
    }

    /// The project's tempo map at another tempo, if it can take one now.
    fn led_tempo(&self, bpm: f64) -> Option<TempoMap> {
        let tempo = &self.project().tempo;
        if tempo.tempos().len() > 1 || !(20.0..=400.0).contains(&bpm) || self.recording().is_some()
        {
            return None;
        }
        let first = tempo.signatures()[0];
        Some(tempo.with_playing(0.0, bpm, first.numerator, first.denominator))
    }
}
