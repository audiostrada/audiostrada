//! Playing in time with other devices: MIDI clock and timecode sent to the outputs chosen in
//! the preferences, or an external device followed.

use std::sync::Arc;
use std::time::Instant;

use audiostrada_core::tempo::TempoMap;
use audiostrada_midi::devices::MidiOutputs;
use audiostrada_midi::follow::{Follower, Source, Status};
use audiostrada_midi::sync::{FrameRate, Port};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::{AudioStradaApp, trf};

/// An output kept in time with the song.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncOutput {
    pub port: String,
    pub clock: bool,
    pub timecode: bool,
    /// Milliseconds later, or earlier when negative.
    pub offset: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncPrefs {
    pub outputs: Vec<SyncOutput>,
    /// Frame rate of the timecode sent, as MIDI numbers it.
    pub frames: u8,
    /// The input of the device followed.
    pub leader: Option<String>,
    /// It sends timecode rather than a clock.
    pub leader_timecode: bool,
    pub following: bool,
}

impl Default for SyncPrefs {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            frames: FrameRate::default().code(),
            leader: None,
            leader_timecode: false,
            following: false,
        }
    }
}

impl SyncPrefs {
    /// The input followed now.
    fn followed(&self) -> Option<(&str, Source)> {
        let source = if self.leader_timecode {
            Source::Timecode
        } else {
            Source::Clock
        };
        let port = self.leader.as_deref().filter(|_| self.following)?;
        Some((port, source))
    }

    fn led(&self) -> Vec<Port> {
        self.outputs
            .iter()
            .filter(|o| o.clock || o.timecode)
            .map(|o| Port {
                name: o.port.clone(),
                clock: o.clock,
                timecode: o.timecode,
                offset_ms: o.offset,
            })
            .collect()
    }
}

/// The follow button of the transport.
#[derive(Debug)]
pub struct Light {
    pub on: bool,
    pub alive: bool,
    /// How many others, when there may be several.
    pub count: u64,
    pub text: String,
}

#[derive(Debug, Default)]
pub(crate) struct Sync {
    /// The preferences in force.
    applied: Option<SyncPrefs>,
    tempo: Option<Arc<TempoMap>>,
    pub follower: Option<Arc<Follower>>,
    pub status: Status,
}

impl Sync {
    /// Follows anew with the next look at the preferences.
    pub fn forget(&mut self) {
        self.applied = None;
        self.tempo = None;
    }
}

/// What the device followed is doing, in words.
pub(crate) fn describe(prefs: &SyncPrefs, status: &Status) -> String {
    let Some(name) = prefs.leader.as_deref() else {
        return tr("Choose the device to follow in Preferences › MIDI.").to_owned();
    };
    if !prefs.following {
        return trf!("Click to follow {name}", name = name);
    }
    match (status.alive, status.line.is_some(), status.bpm) {
        (false, ..) => trf!("Waiting for {name}", name = name),
        (true, true, Some(bpm)) => {
            trf!(
                "Playing with {name}, {bpm} BPM",
                name = name,
                bpm = format!("{bpm:.1}")
            )
        }
        (true, true, None) => trf!("Playing with {name}", name = name),
        (true, false, Some(bpm)) => {
            trf!(
                "{name} is stopped, {bpm} BPM",
                name = name,
                bpm = format!("{bpm:.1}")
            )
        }
        (true, false, None) => trf!("{name} is stopped", name = name),
    }
}

impl AudioStradaApp {
    /// Keeps the other devices in time with the document, or the document with its leader.
    pub(crate) fn synchronize(&mut self) {
        let prefs = &self.prefs.sync;
        if self.prefs_applied && self.sync.applied.as_ref() != Some(prefs) {
            let before = self.sync.applied.replace(prefs.clone());
            let led = prefs.led();
            let frames = FrameRate::from_code(prefs.frames);
            if !led.is_empty() || self.midi_outputs.is_some() {
                self.midi_outputs
                    .get_or_insert_with(MidiOutputs::start)
                    .lead(led, frames);
            }
            let followed = prefs.followed();
            if before.as_ref().and_then(SyncPrefs::followed) != followed {
                self.sync.follower = followed.map(|(_, source)| Arc::new(Follower::new(source)));
                self.sync.status = Status::default();
                self.doc.borrow_mut().stop_following();
                self.open_midi_inputs();
            }
        }
        let mut doc = self.doc.borrow_mut();
        if let Some(outputs) = &self.midi_outputs {
            if let Some(feed) = doc.player_mut().engine_mut().take_sync() {
                outputs.set_feed(feed);
            }
            let tempo = doc.player().engine().tempo_map();
            if self
                .sync
                .tempo
                .as_ref()
                .is_none_or(|t| !Arc::ptr_eq(t, tempo))
            {
                outputs.set_tempo(Arc::clone(tempo));
                self.sync.tempo = Some(Arc::clone(tempo));
            }
        }
        if let Some(follower) = &self.sync.follower {
            let now = Instant::now();
            self.sync.status = follower.status(now);
            doc.follow(&self.sync.status, now);
        }
    }

    pub(crate) fn sync_light(&self) -> Option<Light> {
        let prefs = &self.prefs.sync;
        prefs.leader.as_ref()?;
        Some(Light {
            on: prefs.following,
            alive: self.sync.status.alive,
            count: 0,
            text: describe(prefs, &self.sync.status),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiostrada_midi::follow::{Line, Place};

    #[test]
    fn a_leader_starts_stops_and_gives_its_tempo() {
        let mut doc = crate::document::Document::new(Default::default());
        let now = Instant::now();
        let mut status = Status {
            alive: true,
            bpm: Some(127.97),
            stands: Some((1, Place::Beat(8.0))),
            ..Status::default()
        };
        doc.follow(&status, now);
        assert!((doc.project().tempo.tempos()[0].bpm - 128.0).abs() < 1e-9);
        let there = doc.project().tempo.beat_to_sample(8.0, 48_000);
        assert!(doc.player().position().abs_diff(there) < 2);
        assert_eq!(doc.history().undo_label(), None, "not an undo step");

        status.line = Some(Line {
            place: Place::Beat(8.0),
            at: now,
            start: 2,
        });
        status.bpm = Some(128.2);
        doc.follow(&status, now);
        assert!((doc.project().tempo.tempos()[0].bpm - 128.2).abs() < 1e-9);
        // Playing, a hair more is left to the drift; a real change is taken.
        let later = now + std::time::Duration::from_secs(1);
        status.bpm = Some(128.5);
        doc.follow(&status, later);
        assert!((doc.project().tempo.tempos()[0].bpm - 128.2).abs() < 1e-9);
        status.bpm = Some(140.0);
        doc.follow(&status, later + std::time::Duration::from_secs(1));
        assert!((doc.project().tempo.tempos()[0].bpm - 140.0).abs() < 1e-9);
    }

    #[test]
    fn a_project_with_tempo_changes_keeps_them() {
        use audiostrada_core::tempo::TempoPoint;
        let mut doc = crate::document::Document::new(Default::default());
        doc.history_mut().edit("Tempo", |p| {
            let signatures = p.tempo.signatures().to_vec();
            let tempos = vec![
                TempoPoint {
                    beat: 0.0,
                    bpm: 100.0,
                },
                TempoPoint {
                    beat: 8.0,
                    bpm: 50.0,
                },
            ];
            p.tempo = TempoMap::new(tempos, signatures);
        });
        let status = Status {
            alive: true,
            bpm: Some(90.0),
            stands: Some((1, Place::Beat(9.0))),
            ..Status::default()
        };
        doc.follow(&status, Instant::now());
        assert_eq!(doc.project().tempo.tempos()[0].bpm, 100.0);
        // Eight beats at 100, one at 50: 6 seconds.
        assert_eq!(doc.player().position(), 48_000 * 6);
    }
}
