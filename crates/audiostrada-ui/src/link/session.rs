//! The Link session joined, looked at once per frame: the engine keeps in time by itself
//! between two looks.

use std::sync::atomic::{AtomicU64, Ordering};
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
/// Time for an order to reach the audio thread besides its blocks, in seconds.
const MARGIN: f64 = 0.005;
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
    /// The document played, by its engine.
    doc: usize,
    /// The tempo of the project at the playhead, and its map, last seen.
    bpm: f64,
    tempo: TempoMap,
    /// The session's tempo last seen.
    theirs: f64,
    /// Undone or redone steps seen; the last tempo came from the others, one ever did.
    returns: u64,
    taken: bool,
    foreign: bool,
    map: Option<Arc<TempoMap>>,
    /// The others were playing at the last look.
    others: bool,
    /// Their start was just obeyed.
    called: bool,
    run: Option<Run>,
    /// Numbers the times the song moved under its playhead.
    moved: u64,
}

/// Numbers the starts told to the engines, never the same from one session to the next.
static STARTS: AtomicU64 = AtomicU64::new(1);

/// Playback in time with the session.
#[derive(Clone, Copy, Debug)]
struct Run {
    start: u64,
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
            doc: 0,
            bpm,
            tempo: TempoMap::default(),
            theirs: bpm,
            returns: 0,
            taken: false,
            foreign: false,
            others: false,
            called: false,
            map: None,
            run: None,
            moved: 0,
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
        self.meet(doc, micros);
        self.share_tempo(doc, micros);
        if share {
            self.obey(doc, micros);
        }
        let held = doc.player_mut().engine_mut().take_held();
        if let Some(held) = held {
            self.launch(doc, held, share, micros, now);
        } else if doc.player().engine().playing() {
            if self.run.is_none() && !doc.player().engine().aside() {
                self.join_in(doc, micros, now);
            }
        } else if self
            .run
            .is_some_and(|r| now.saturating_duration_since(r.since) > Duration::from_millis(200))
        {
            self.run = None;
            doc.player_mut().engine_mut().chase(None);
            // The end of the song, or another tab, stops nobody else.
            if share && self.state.is_playing() && !doc.player().engine().aside() {
                self.state.set_is_playing(false, micros);
                self.link.commit_app_session_state(&self.state);
                self.others = false;
            }
        }
        self.tell(doc, micros, now);
        self.link.num_peers()
    }

    /// Another document is shown: it plays from its own start, and takes nothing nor imposes
    /// its tempo by being opened.
    fn meet(&mut self, doc: &mut Document, micros: i64) {
        let engine = Arc::as_ptr(doc.player().engine().shared()) as usize;
        if std::mem::replace(&mut self.doc, engine) == engine {
            return;
        }
        self.run = None;
        self.tempo = doc.project().tempo.clone();
        self.bpm = tempo_here(doc);
        self.theirs = self.state.tempo();
        self.returns = doc.history().returns();
        self.map = None;
        (self.taken, self.foreign) = (false, false);
        if self.link.num_peers() == 0 && !self.state.is_playing() {
            self.push(self.bpm, micros);
        }
    }

    /// A change here goes to the session, one there to a project of a single tempo.
    fn share_tempo(&mut self, doc: &mut Document, micros: i64) {
        let mine = tempo_here(doc);
        let edited = doc.project().tempo != self.tempo;
        let returned = std::mem::replace(&mut self.returns, doc.history().returns())
            != doc.history().returns();
        self.tempo = doc.project().tempo.clone();
        // A tempo change met while playing counts, one gone to while stopped does not.
        let met = doc.player().engine().playing() && !doc.player().engine().aside();
        if (self.bpm - mine).abs() > SAME && (edited || met) {
            // An older step brought back a tempo from before the others' one: theirs stays.
            if !(returned && self.foreign && self.taken && self.take(doc)) {
                self.push(mine, micros);
                self.taken = returned;
            }
        } else if (self.state.tempo() - self.theirs).abs() > SAME {
            self.take(doc);
        }
        self.theirs = self.state.tempo();
        self.bpm = tempo_here(doc);
        // The same beat is elsewhere in the song: gone to at once.
        let map = doc.player().engine().tempo_map();
        if self.map.as_ref().is_none_or(|m| !Arc::ptr_eq(m, map)) {
            self.map = Some(Arc::clone(map));
            self.moved += 1;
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

    /// The project's tempo and the others' are one while playing with them.
    fn agree(&mut self, doc: &mut Document, micros: i64) {
        let mine = tempo_here(doc);
        if (self.state.tempo() - mine).abs() > SAME
            && !(self.link.num_peers() > 0 && self.take(doc))
        {
            self.push(mine, micros);
        }
        self.bpm = tempo_here(doc);
    }

    fn push(&mut self, bpm: f64, micros: i64) {
        self.state.set_tempo(bpm, micros);
        self.link.commit_app_session_state(&self.state);
        self.theirs = self.state.tempo();
        self.taken = false;
        self.forget_told();
    }

    fn take(&mut self, doc: &mut Document) -> bool {
        let took = doc.take_shared_tempo(self.state.tempo());
        if took {
            self.taken = true;
            self.foreign = true;
            self.tempo = doc.project().tempo.clone();
            self.forget_told();
        }
        took
    }

    /// Playback asked for: at once alone, at the same place of the bar with others.
    fn launch(&mut self, doc: &mut Document, held: Held, share: bool, micros: i64, now: Instant) {
        if self.run.is_none() {
            self.agree(doc, micros);
        }
        let (engine, tempo) = (doc.player().engine(), &doc.project().tempo);
        let rate = f64::from(engine.sample_rate());
        let from = tempo.seconds_to_beat(held.position as f64 / rate);
        let bar = tempo.signature_at_beat(from).beats_per_bar();
        // Not before the first samples can be heard.
        let shared = engine.shared();
        let ahead = f64::from(shared.latency() + 2 * shared.block()) / rate + MARGIN;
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
        self.run = Some(Run {
            start: STARTS.fetch_add(1, Ordering::Relaxed),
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
        // Meeting others moved it before the song's first beat: silent until there.
        if run.from.is_none() && beat < -0.02 {
            run.from = Some(0.0);
            run.start = STARTS.fetch_add(1, Ordering::Relaxed);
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
            start: run.start,
            moved: self.moved,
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
            let tempo = p.tempo.with_playing(0.0, 97.5, 4, 4);
            audiostrada_core::edit::set_tempo(p, tempo);
        });
        // Link's own thread may bring an older state back for a moment.
        let asked = Instant::now();
        loop {
            session.step(&mut doc, true);
            session.link.capture_app_session_state(&mut others);
            if (others.tempo() - 97.5).abs() < SAME {
                break;
            }
            assert!(asked.elapsed().as_secs() < 10, "{}", others.tempo());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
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
            let asked = Instant::now();
            session.launch(
                &mut doc,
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
            // Two beats a second, however long this took.
            let since = asked.elapsed().as_secs_f64() * 2.0;
            assert!(beat > 1.8 && beat < 2.2 + since, "{beat}");
            session.run.as_mut().unwrap().since -= Duration::from_secs(1);
            session.step(&mut doc, share);
            assert!(session.run.is_none());
            let asked = Instant::now();
            while playing(&session) {
                assert!(asked.elapsed() < Duration::from_secs(10));
            }
        }
    }

    #[test]
    fn the_others_start_and_stop_the_song() {
        let mut doc = doc();
        let mut session = Session::alone(120.0);
        session.step(&mut doc, true);
        for playing in [true, false] {
            others(&session, |state, now| state.set_is_playing(playing, now));
            // Link's own thread may take a while to agree on the last word.
            let asked = Instant::now();
            while doc.player().engine().playing() != playing {
                assert!(asked.elapsed() < Duration::from_secs(10), "{playing}");
                session.step(&mut doc, true);
            }
            session.step(&mut doc, true);
        }
    }

    /// Another program's hand on the session.
    fn others(session: &Session, change: impl FnOnce(&mut SessionState, i64)) {
        let mut state = SessionState::new();
        session.link.capture_app_session_state(&mut state);
        change(&mut state, session.link.clock_micros());
        session.link.commit_app_session_state(&state);
    }

    fn session_bpm(session: &Session) -> f64 {
        let mut state = SessionState::new();
        session.link.capture_app_session_state(&mut state);
        state.tempo()
    }

    #[test]
    fn undoing_an_edit_keeps_the_others_tempo() {
        let mut doc = doc();
        let mut session = Session::alone(120.0);
        session.step(&mut doc, true);
        doc.history_mut().edit("Rename", |p| p.name = "Song".into());
        others(&session, |s, now| s.set_tempo(133.0, now));
        session.step(&mut doc, true);
        doc.history_mut().undo();
        assert_eq!(doc.project().tempo.tempos()[0].bpm, 120.0);
        session.step(&mut doc, true);
        assert_eq!(doc.project().tempo.tempos()[0].bpm, 133.0);
        assert!((session_bpm(&session) - 133.0).abs() < SAME);
    }

    #[test]
    fn a_project_shown_while_others_play_does_not_impose_its_tempo() {
        let (mut one, mut two) = (doc(), doc());
        two.history_mut().modify_unrecorded(|p| {
            p.tempo = TempoMap::constant(90.0, 4, 4);
        });
        let mut session = Session::alone(120.0);
        session.step(&mut one, true);
        others(&session, |s, now| s.set_is_playing(true, now - 5_000_000));
        session.step(&mut one, true);
        session.step(&mut two, true);
        session.step(&mut two, true);
        assert!((session_bpm(&session) - 120.0).abs() < SAME);
        assert_eq!(two.project().tempo.tempos()[0].bpm, 90.0);
    }

    #[test]
    fn the_end_of_the_song_and_a_passage_checked_leave_the_others_alone() {
        let mut doc = doc();
        let mut session = Session::alone(120.0);
        session.step(&mut doc, true);
        let playing = |session: &Session| {
            let mut state = SessionState::new();
            session.link.capture_app_session_state(&mut state);
            state.is_playing()
        };
        doc.player_mut().engine_mut().audition();
        session.step(&mut doc, true);
        assert!(!playing(&session) && session.run.is_none());
        doc.player_mut().engine_mut().stop();
        session.step(&mut doc, true);

        others(&session, |s, now| s.set_is_playing(true, now));
        session.step(&mut doc, true);
        session.step(&mut doc, true);
        session.run.as_mut().unwrap().since -= Duration::from_secs(1);
        doc.player_mut().engine_mut().stop_aside();
        session.step(&mut doc, true);
        assert!(session.run.is_none() && playing(&session));
    }
}
