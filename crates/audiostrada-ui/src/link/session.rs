//! The Link session joined, looked at once per frame: the engine keeps in time by itself
//! between two looks.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use audiostrada_core::tempo::TempoMap;
use audiostrada_engine::{Chase, Held, Launch};
use eframe::egui;
use rusty_link::{AblLink, SessionState};

use crate::document::Document;

/// How often the engine is told where the session is.
const TOLD_EVERY: Duration = Duration::from_millis(100);
/// A tempo is stored as whole microseconds per beat: closer than this, it is the same.
const SAME: f64 = 0.0005;
/// Time for an order to reach the audio thread, in seconds.
const MARGIN: f64 = 0.015;
/// Joined later than this after the others started, playing waits for the user.
const FRESH: i64 = 2_000_000;

/// `rusty_link` 0.4.9 frees a callback as soon as it is set: ours must capture nothing.
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

fn look() {
    if let Some(ctx) = WINDOW.get() {
        ctx.request_repaint();
    }
}

pub(super) struct Session {
    link: AblLink,
    state: SessionState,
    /// The tempo of the project at the playhead, last seen.
    bpm: Option<f64>,
    map: Option<Arc<TempoMap>>,
    /// The others were playing at the last look.
    others: bool,
    /// Their start was just obeyed.
    called: bool,
    run: Option<Run>,
    /// Numbers the starts told to the engine.
    starts: u64,
}

/// Playback in time with the session.
#[derive(Clone, Copy, Debug)]
struct Run {
    /// Beat where it starts, until it does.
    from: Option<f64>,
    bar: f64,
    /// Beats from the session's to the song's, whose loops the others know nothing of.
    offset: f64,
    /// The song's beat last told.
    last: f64,
    counted: bool,
    since: Instant,
    told: Option<Instant>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub fn join(bpm: f64, ctx: egui::Context) -> Self {
        let session = Self::alone(bpm);
        // What the others do is looked at when it happens, without redrawing all the time.
        let _ = WINDOW.set(ctx);
        session.link.set_num_peers_callback(|_| look());
        session.link.set_tempo_callback(|_| look());
        session.link.set_start_stop_callback(|_| look());
        session.link.enable(true);
        session
    }

    /// Not on the network.
    fn alone(bpm: f64) -> Self {
        Self {
            link: AblLink::new(bpm),
            state: SessionState::new(),
            bpm: None,
            others: false,
            called: false,
            map: None,
            run: None,
            starts: 0,
        }
    }

    /// Exchanges tempo, starts and stops with the session, and tells the engine where it is.
    /// How many others take part.
    pub fn step(&mut self, doc: &mut Document, share: bool) -> u64 {
        if self.link.is_start_stop_sync_enabled() != share {
            self.link.enable_start_stop_sync(share);
        }
        doc.player_mut().engine_mut().set_held(true);
        self.link.capture_app_session_state(&mut self.state);
        let (micros, now) = (self.link.clock_micros(), Instant::now());
        self.share_tempo(doc, micros);
        if share {
            self.obey(doc, micros);
        }
        let held = doc.player_mut().engine_mut().take_held();
        if let Some(held) = held {
            self.launch(doc, held, share, micros, now);
        } else if doc.player().engine().playing() {
            if self.run.is_none() {
                self.join_in(doc, micros, now);
            }
        } else if self
            .run
            .is_some_and(|r| now.saturating_duration_since(r.since) > Duration::from_millis(200))
        {
            self.run = None;
            doc.player_mut().engine_mut().chase(None);
            if share && self.state.is_playing() {
                self.state.set_is_playing(false, micros);
                self.link.commit_app_session_state(&self.state);
                self.others = false;
            }
        }
        self.tell(doc, micros, now);
        self.link.num_peers()
    }

    /// A change here goes to the session, one there to a project of a single tempo.
    fn share_tempo(&mut self, doc: &mut Document, micros: i64) {
        let mine = tempo_here(doc);
        if self.bpm.is_none_or(|b| (b - mine).abs() > SAME) {
            self.state.set_tempo(mine, micros);
            self.link.commit_app_session_state(&self.state);
            self.forget_told();
            self.bpm = Some(mine);
        } else if (self.state.tempo() - mine).abs() > SAME
            && doc.take_shared_tempo(self.state.tempo())
        {
            self.bpm = Some(tempo_here(doc));
            self.forget_told();
        }
        // The same beat is elsewhere in the song: gone to at once.
        let map = doc.player().engine().tempo_map();
        if self.map.as_ref().is_none_or(|m| !Arc::ptr_eq(m, map)) {
            self.map = Some(Arc::clone(map));
            self.starts += 1;
            self.forget_told();
        }
    }

    /// Starts and stops with the others.
    fn obey(&mut self, doc: &mut Document, micros: i64) {
        let playing = self.state.is_playing();
        let here = doc.player().engine().playing();
        if playing && !self.others && !here {
            if micros - self.state.time_for_is_playing() < FRESH {
                self.called = true;
                doc.player_mut().engine_mut().play();
            }
        } else if !playing && self.others && here && self.run.is_some() {
            if doc.recording().is_some() {
                doc.stop_recording();
            }
            doc.player_mut().engine_mut().stop();
        }
        self.others = playing;
    }

    /// Playback asked for: at once alone, at the same place of the bar with others.
    fn launch(&mut self, doc: &Document, held: Held, share: bool, micros: i64, now: Instant) {
        let (engine, tempo) = (doc.player().engine(), &doc.project().tempo);
        let rate = f64::from(engine.sample_rate());
        let from = tempo.seconds_to_beat(held.position as f64 / rate);
        let bar = tempo.signature_at_beat(from).beats_per_bar();
        // Not before the first samples can be heard.
        let ahead = f64::from(engine.shared().latency()) / rate + MARGIN;
        let at = micros + ((held.count_in as f64 / rate + ahead) * 1e6) as i64;
        if std::mem::take(&mut self.called) {
            self.state.request_beat_at_start_playing_time(from, bar);
        } else {
            self.state.request_beat_at_time(from, at, bar);
            if share && !self.others {
                self.state.set_is_playing(true, at);
                self.others = true;
            }
        }
        self.link.commit_app_session_state(&self.state);
        self.start(Some(from), from, bar, held.count_in > 0, now);
    }

    /// Already playing when joining.
    fn join_in(&mut self, doc: &Document, micros: i64, now: Instant) {
        let (engine, tempo) = (doc.player().engine(), &doc.project().tempo);
        let latency = f64::from(engine.shared().latency());
        let heard = (engine.position() as f64 - latency).max(0.0);
        let beat = tempo.seconds_to_beat(heard / f64::from(engine.sample_rate()));
        let bar = tempo.signature_at_beat(beat).beats_per_bar();
        self.state.request_beat_at_time(beat, micros, bar);
        self.link.commit_app_session_state(&self.state);
        self.start(None, beat, bar, false, now);
    }

    fn start(&mut self, from: Option<f64>, last: f64, bar: f64, counted: bool, now: Instant) {
        self.starts += 1;
        self.run = Some(Run {
            from,
            bar,
            offset: 0.0,
            last,
            counted,
            since: now,
            told: None,
        });
    }

    fn forget_told(&mut self) {
        if let Some(run) = &mut self.run {
            run.told = None;
        }
    }

    fn tell(&mut self, doc: &mut Document, micros: i64, now: Instant) {
        let Some(run) = &mut self.run else {
            return;
        };
        if run
            .told
            .is_some_and(|t| now.saturating_duration_since(t) < TOLD_EVERY)
        {
            return;
        }
        run.told = Some(now);
        // A song with tempo changes goes on alone when the others left its tempo.
        if (self.state.tempo() - tempo_here(doc)).abs() > SAME {
            doc.player_mut().engine_mut().chase(None);
            return;
        }
        let rate = f64::from(doc.player().engine().sample_rate());
        let tempo = &doc.project().tempo;
        let mut beat = self.state.beat_at_time(micros, run.bar) + run.offset;
        run.from = run.from.filter(|&from| beat < from);
        if let Some((start, end)) = doc.project().looping() {
            let project_rate = doc.project().sample_rate;
            let start = tempo.sample_to_beat(start, project_rate);
            let end = tempo.sample_to_beat(end, project_rate);
            if run.last < end && start < end && beat >= end {
                let back = ((beat - end) / (end - start)).floor() + 1.0;
                run.offset -= back * (end - start);
                beat -= back * (end - start);
            }
        }
        run.last = beat;
        // Before the start, the tempo is the one of the start.
        let first = run.from.unwrap_or(0.0);
        let before = (first - beat).max(0.0) * 60.0 / tempo.bpm_at_beat(first);
        let place = tempo.beat_to_seconds(beat.max(first)) - before;
        let launch = Launch {
            from: run
                .from
                .map_or(f64::NEG_INFINITY, |from| tempo.beat_to_seconds(from) * rate),
            click: run
                .counted
                .then(|| run.bar * 60.0 / tempo.bpm_at_beat(first) * rate),
        };
        doc.player_mut().engine_mut().chase(Some(Chase {
            position: place * rate,
            at: now,
            start: self.starts,
            launch: Some(launch),
        }));
    }
}

fn tempo_here(doc: &Document) -> f64 {
    let tempo = &doc.project().tempo;
    let beat = tempo.sample_to_beat(doc.player().position(), doc.project().sample_rate);
    tempo.bpm_at_beat(beat)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::new(Default::default())
    }

    #[test]
    fn the_tempo_goes_both_ways() {
        let mut doc = doc();
        let mut session = Session::alone(120.0);
        session.step(&mut doc, true);
        let mut others = SessionState::new();
        session.link.capture_app_session_state(&mut others);
        others.set_tempo(133.0, session.link.clock_micros());
        session.link.commit_app_session_state(&others);
        session.step(&mut doc, true);
        assert_eq!(doc.project().tempo.tempos()[0].bpm, 133.0);

        doc.history_mut().edit("Tempo", |p| {
            let tempo = p.tempo.with_start(97.5, 4, 4);
            audiostrada_core::edit::set_tempo(p, tempo);
        });
        session.step(&mut doc, true);
        session.link.capture_app_session_state(&mut others);
        assert!((others.tempo() - 97.5).abs() < SAME);
        session.step(&mut doc, true);
        assert_eq!(doc.project().tempo.tempos()[0].bpm, 97.5);
    }

    #[test]
    fn starts_and_stops_are_shared_when_asked() {
        for share in [true, false] {
            let mut doc = doc();
            let mut session = Session::alone(120.0);
            session.step(&mut doc, share);
            let playing = |session: &Session| {
                let mut state = SessionState::new();
                session.link.capture_app_session_state(&mut state);
                state.is_playing()
            };
            let from = 48_000;
            doc.player_mut().locate(from);
            session.launch(
                &doc,
                Held {
                    position: from,
                    count_in: 0,
                },
                share,
                session.link.clock_micros(),
                Instant::now(),
            );
            assert_eq!(playing(&session), share);
            // Alone, it starts at once, at beat 2.
            let run = session.run.unwrap();
            let beat = session
                .state
                .beat_at_time(session.link.clock_micros(), run.bar);
            assert!((beat - 2.0).abs() < 0.2, "{beat}");
            session.run.as_mut().unwrap().since -= Duration::from_secs(1);
            session.step(&mut doc, share);
            assert!(session.run.is_none() && !playing(&session));
        }
    }

    #[test]
    fn the_others_start_and_stop_the_song() {
        let mut doc = doc();
        let mut session = Session::alone(120.0);
        session.step(&mut doc, true);
        let set = |session: &Session, playing| {
            let mut state = SessionState::new();
            session.link.capture_app_session_state(&mut state);
            state.set_is_playing(playing, session.link.clock_micros());
            session.link.commit_app_session_state(&state);
        };
        set(&session, true);
        session.step(&mut doc, true);
        assert!(doc.player().engine().playing());
        session.step(&mut doc, true);
        set(&session, false);
        session.step(&mut doc, true);
        assert!(!doc.player().engine().playing());
    }
}
