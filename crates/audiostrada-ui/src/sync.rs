//! Playing in time with other devices: MIDI clock and timecode sent to the outputs chosen in
//! the preferences, or an external device followed.

use std::sync::Arc;
use std::time::Instant;

use audiostrada_core::tempo::TempoMap;
use audiostrada_midi::devices::MidiOutputs;
use audiostrada_midi::follow::{Follower, Source, Status};
use audiostrada_midi::sync::{FrameRate, Port};
use eframe::egui;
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
    /// The input listened to, followed or not: a leader playing is joined at any time.
    fn source(&self) -> Option<(&str, Source)> {
        let source = if self.leader_timecode {
            Source::Timecode
        } else {
            Source::Clock
        };
        let port = self.leader.as_deref()?;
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
    following: bool,
    tempo: Option<Arc<TempoMap>>,
    pub follower: Option<Arc<Follower>>,
    pub status: Status,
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
    pub(crate) fn synchronize(&mut self, ctx: &egui::Context) {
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
            let source = prefs.source();
            if before.as_ref().and_then(SyncPrefs::source) != source {
                self.sync.follower = source.map(|(_, source)| {
                    let ctx = ctx.clone();
                    let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
                    Arc::new(Follower::new(source).waking(wake))
                });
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
            let following = self.prefs.sync.following;
            if following {
                doc.follow(&self.sync.status, now);
            } else if self.sync.following {
                doc.stop_following();
            }
            self.sync.following = following;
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

    fn status(line: Option<(f64, u64)>, bpm: Option<f64>, at: Instant) -> Status {
        Status {
            alive: true,
            bpm,
            line: line.map(|(beat, start)| Line {
                place: Place::Beat(beat),
                at,
                start,
            }),
            ..Status::default()
        }
    }

    fn document() -> crate::document::Document {
        crate::document::Document::new(Default::default())
    }

    fn bpm(doc: &crate::document::Document) -> f64 {
        doc.project().tempo.tempos()[0].bpm
    }

    #[test]
    fn a_leader_at_rest_moves_the_playhead_and_not_the_tempo() {
        let mut doc = document();
        let now = Instant::now();
        let mut rest = status(None, Some(98.0), now);
        rest.stands = Some((1, Place::Beat(8.0)));
        doc.follow(&rest, now);
        assert_eq!((bpm(&doc), doc.history().is_dirty()), (120.0, false));
        assert_eq!(doc.player().position(), 48_000 * 4);
        // Told once: the user may then go elsewhere.
        doc.player_mut().locate(0);
        doc.follow(&rest, now);
        assert_eq!(doc.player().position(), 0);
        // Still playing when the place comes: gone to once stopped.
        doc.player_mut().engine_mut().play();
        rest.stands = Some((2, Place::Beat(4.0)));
        doc.follow(&rest, now);
        doc.player_mut().engine_mut().stop();
        doc.follow(&rest, now);
        assert_eq!(doc.player().position(), 48_000 * 2);
    }

    #[test]
    fn the_leaders_tempo_is_taken_when_it_starts_then_refined() {
        let mut doc = document();
        let t0 = Instant::now();
        let second = std::time::Duration::from_secs(1);
        // It sends no clock while stopped: the tempo comes after a beat, close to ours.
        doc.follow(&status(Some((0.0, 5)), None, t0), t0);
        doc.follow(
            &status(Some((1.0, 5)), Some(120.8), t0 + second),
            t0 + second,
        );
        assert_eq!(bpm(&doc), 120.8);
        // A little more is left to the drift until it is well known.
        doc.follow(&status(Some((2.0, 5)), Some(121.0), t0), t0);
        assert_eq!(bpm(&doc), 120.8);
        let mut steady = status(Some((9.0, 5)), Some(121.02), t0);
        steady.steady = true;
        doc.follow(&steady, t0);
        assert_eq!(bpm(&doc), 121.0);
        steady.bpm = Some(121.1);
        doc.follow(&steady, t0);
        assert_eq!(bpm(&doc), 121.0);
        // A real change, heard over a beat only.
        doc.follow(&status(Some((12.0, 5)), Some(140.0), t0), t0);
        assert_eq!(bpm(&doc), 140.0);
        // All in one undo step.
        doc.history_mut().undo();
        assert_eq!((bpm(&doc), doc.history().undo_label()), (120.0, None));
    }

    #[test]
    fn a_jump_of_the_leader_does_not_stop_the_song() {
        let mut doc = document();
        let now = Instant::now();
        doc.follow(&status(Some((0.0, 1)), None, now), now);
        doc.player_mut().engine_mut().play();
        let mut jumping = status(None, None, now);
        jumping.starting = true;
        doc.follow(&jumping, now);
        assert!(doc.player().engine().playing());
        doc.follow(&status(None, None, now), now);
        assert!(!doc.player().engine().playing());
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
