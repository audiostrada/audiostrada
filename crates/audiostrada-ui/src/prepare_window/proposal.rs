//! What the window proposes: the instrument guessed, the steps, and how they are written to
//! the tracks and taken back.

use super::*;

/// The family a bus holds: as prepared before, else what most of its tracks were prepared as,
/// else its name, else what most of its tracks' names say.
pub(super) fn guess_bus(
    doc: &Document,
    track: TrackId,
    members: &[TrackId],
) -> (Instrument, Guess) {
    let project = doc.project();
    let Some(t) = project.track(track) else {
        return (Instrument::Other, Guess::Unknown);
    };
    if let Some(i) = t
        .prepared
        .as_ref()
        .and_then(|p| Instrument::from_id(&p.instrument))
    {
        return (rules::bus_family(i), Guess::Chosen);
    }
    let most = |found: Vec<Instrument>| {
        rules::BUSES
            .into_iter()
            .map(|b| {
                (
                    b,
                    found.iter().filter(|i| rules::bus_family(**i) == b).count(),
                )
            })
            // Tracks prepared as "other" say nothing of what the bus holds.
            .filter(|(b, n)| *n > 0 && *b != Instrument::Other)
            .max_by_key(|(_, n)| *n)
            .map(|(b, _)| b)
    };
    let tracks = || members.iter().filter_map(|m| project.track(*m));
    let prepared = tracks()
        .filter_map(|m| {
            m.prepared
                .as_ref()
                .and_then(|p| Instrument::from_id(&p.instrument))
        })
        .collect();
    if let Some(b) = most(prepared) {
        return (b, Guess::Instrument);
    }
    if let Some(i) = Instrument::from_name(&t.name, None) {
        return (rules::bus_family(i), Guess::Name);
    }
    let named = tracks()
        .filter_map(|m| Instrument::from_name(&m.name, None))
        .collect();
    match most(named) {
        Some(b) => (b, Guess::Instrument),
        None => (Instrument::Other, Guess::Unknown),
    }
}

/// The instrument of a track: as prepared before, else its name (what its sound tells on top),
/// its instrument. A voice beside a track named as the lead one is a backing vocal.
pub(super) fn guess(
    doc: &Document,
    track: TrackId,
    analysis: &Analysis,
    names: &[String],
) -> (Instrument, Guess) {
    let project = doc.project();
    let Some(t) = project.track(track) else {
        return (Instrument::Other, Guess::Unknown);
    };
    if let Some(i) = t
        .prepared
        .as_ref()
        .and_then(|p| Instrument::from_id(&p.instrument))
    {
        return (i, Guess::Chosen);
    }
    if let Some(i) = Instrument::from_name(&t.name, analysis.pitch) {
        let i = i.refine(analysis);
        let backing = matches!(i, Instrument::VocalMale | Instrument::VocalFemale)
            && !Instrument::leads(&t.name)
            && names.iter().any(|n| {
                *n != t.name
                    && Instrument::leads(n)
                    && Instrument::from_name(n, None).is_some_and(Instrument::is_vocal)
            });
        let i = if backing {
            Instrument::BackingVocals
        } else {
            i
        };
        return (i, Guess::Name);
    }
    match t.inserts.first().map(|i| i.effect.as_str()) {
        Some("drums") => return (Instrument::Drums, Guess::Instrument),
        Some("synth") => return (Instrument::Synth, Guess::Instrument),
        Some("bass808") => return (Instrument::Bass, Guess::Instrument),
        Some(id) if audiostrada_dsp::keys::is_piano(id) => {
            return (Instrument::Keys, Guess::Instrument);
        }
        _ => {}
    }
    (Instrument::Other, Guess::Unknown)
}

pub(super) fn propose(
    analysis: &Analysis,
    instrument: Instrument,
    mode: Mode,
    (clean, bring, flavor): Doses,
    bus: Option<&Bus>,
    hands: &[&'static str],
) -> Vec<Choice> {
    let mut steps = Vec::new();
    match bus {
        Some(bus) => {
            if mode.cleans() {
                steps.extend(rules::clean_bus(analysis, instrument, clean));
            }
            if mode.brings_out() {
                steps.extend(rules::bring_out_bus(
                    analysis,
                    instrument,
                    bus.lighter(bring),
                    flavor,
                ));
            }
        }
        None => {
            if mode.cleans() {
                steps.extend(rules::clean(analysis, instrument, clean));
            }
            if mode.brings_out() {
                let before: Vec<Step> = steps
                    .iter()
                    .filter(|step| by_hand(step).is_none_or(|m| !hands.contains(&m)))
                    .filter(|step| step.default_on())
                    .cloned()
                    .collect();
                steps.extend(rules::bring_out(
                    analysis, instrument, bring, flavor, &before,
                ));
            }
        }
    }
    steps
        .into_iter()
        .filter(|step| by_hand(step).is_none_or(|m| !hands.contains(&m)))
        .map(|step| Choice {
            on: step.default_on(),
            step,
            amount: 0.5,
        })
        .collect()
}

/// The channel strip module or the effect a step sets, by the name its hand goes by (see
/// `write::hands`).
fn by_hand(step: &Step) -> Option<&'static str> {
    match step {
        Step::Filters { .. } => Some("filters"),
        Step::Gate { .. } => Some("gate"),
        Step::Eq { .. } => Some("eq"),
        Step::Compressor { .. } => Some("comp"),
        Step::Resonance(_) | Step::Plosives(_) | Step::Mids(_) => Some("cuts"),
        Step::DeEss { .. } => Some("deess"),
        Step::Transient { .. } => Some("transient"),
        _ => None,
    }
}

/// The kind of a step, as kept with the project.
pub(super) fn kind(step: &Step) -> &'static str {
    match step {
        Step::Filters { .. } => "filters",
        Step::Resonance(_) => "resonance",
        Step::Plosives(_) => "plosives",
        Step::Mids(_) => "mids",
        Step::DeEss { .. } => "deess",
        Step::Gate { .. } => "gate",
        Step::Eq { .. } => "eq",
        Step::Compressor { .. } => "comp",
        Step::Transient { .. } => "transient",
        Step::Ride(_) => "ride",
        Step::StripSilence(_) => "strip_silence",
    }
}

/// A step as chosen: its kind, ticked or not, its amount.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Pick {
    pub(super) kind: String,
    pub(super) on: bool,
    pub(super) amount: f32,
}

pub(super) fn picks(steps: &[Choice]) -> Vec<Pick> {
    steps
        .iter()
        .map(|c| Pick {
            kind: kind(&c.step).to_owned(),
            on: c.on,
            amount: c.amount,
        })
        .collect()
}

/// Keeps in `new` what was ticked and dosed by hand in `old`, step by step of the same kind.
pub(super) fn carry(old: &[Pick], new: &mut [Choice]) {
    let rank = |kinds: &[&str], k: usize| kinds[..k].iter().filter(|x| **x == kinds[k]).count();
    let olds: Vec<&str> = old.iter().map(|p| p.kind.as_str()).collect();
    let news: Vec<&str> = new.iter().map(|c| kind(&c.step)).collect();
    for k in 0..new.len() {
        let n = rank(&news, k);
        if let Some(o) = (0..old.len()).find(|&j| olds[j] == news[k] && rank(&olds, j) == n) {
            new[k].on = old[o].on;
            new[k].amount = old[o].amount.clamp(0.0, 1.0);
        }
    }
}

/// What was chosen for a track at the last Apply, saved with the project.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Memory {
    pub(super) track: TrackId,
    pub(super) included: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) instrument: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) steps: Vec<Pick>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) console: Option<Console>,
}

pub(super) fn memories(project: &Project) -> Vec<Memory> {
    project
        .extensions
        .get(write::TRACKS)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The steps kept, each at its amount.
pub(super) fn chosen(r: &Ready) -> Vec<Step> {
    r.steps
        .iter()
        .filter(|c| c.on)
        .map(|c| c.step.scaled(c.amount * 2.0))
        .collect()
}

/// A time of the audio analysed, in the project: its gaps were left out (see `played`).
pub(super) fn project_time(timeline: &[(f64, f64)], at: f64) -> f64 {
    timeline
        .iter()
        .rev()
        .find(|(audio, _)| *audio <= at)
        .map_or(at, |(audio, project)| project + (at - audio))
}

/// What a track's ticked steps write, for a track played `shift` dB louder (its input gain
/// raised); `gain` keeps the level on the strip's output.
pub(super) fn preparation(
    r: &Ready,
    mode: Mode,
    rate: u32,
    (after_first, shift): (bool, f32),
    gain: f32,
) -> Preparation {
    let picked: Vec<Step> = chosen(r).iter().map(|s| s.shifted(shift)).collect();
    let ride =
        picked
            .iter()
            .find_map(|s| match s {
                Step::Ride(points) => Some(points),
                _ => None,
            })
            .map(|points| {
                std::iter::once((0, 0.0))
                    .chain(points.iter().map(|&(s, db)| {
                        ((project_time(&r.timeline, s) * f64::from(rate)) as u64, db)
                    }))
                    .collect()
            })
            .unwrap_or_default();
    let mut inserts = Vec::new();
    for out in [false, true] {
        let part = picked.iter().filter(|s| s.brings_out() == out);
        inserts.extend(
            rules::inserts(part)
                .into_iter()
                .map(|(effect, params)| Added {
                    effect: effect.to_owned(),
                    params,
                    gain_db: 0.0,
                    out,
                }),
        );
    }
    Preparation {
        instrument: r.instrument.id().to_owned(),
        clean: mode.cleans(),
        bring_out: mode.brings_out(),
        strip: rules::strip_settings(picked.iter()),
        strip_gain: gain,
        inserts,
        ride,
        after_first,
        ..Default::default()
    }
}

/// What the preview may change on `t`, as it is.
pub(super) fn saved(t: &audiostrada_core::Track) -> Saved {
    Saved {
        inserts: t.inserts.clone(),
        automation: t.automation.clone(),
        prepared: t.prepared.clone(),
        pan: t.pan,
        console: t.console,
        sends: t.sends.clone(),
        parent: t.parent,
        master_send: t.master_send,
        trim: t.trim_db,
        gain: t.gain_db,
    }
}

/// Puts a track back as it was when the window opened.
fn put_back(p: &mut Project, row: &Row) {
    // A bus removed since must not come back as a send to nothing.
    let mut sends = row.saved.sends.clone();
    sends.retain(|s| p.track(s.target).is_some());
    if let Some(t) = p.track_mut(row.track) {
        t.inserts = row.saved.inserts.clone();
        t.automation = row.saved.automation.clone();
        t.prepared = row.saved.prepared.clone();
        t.pan = row.saved.pan;
        t.console = row.saved.console;
        t.sends = sends;
        t.trim_db = row.saved.trim;
        t.gain_db = row.saved.gain;
    }
}

/// The mark of a space's bus in the project.
fn space_kind(space: Space) -> &'static str {
    match space {
        Space::Room => write::SPACES[0],
        Space::Plate => write::SPACES[1],
        Space::Hall => write::SPACE,
        Space::Echo => write::SPACES[3],
    }
}

/// Writes the preparations, each with its sends (dB) to the bus of its instrument's space in
/// the ambience (made if needed with the effect the ambience, its size, the style and the
/// tempo call for) and to the echo, and the project's console color. The space buses of
/// `kept` stay as they are.
fn write_all(
    p: &mut Project,
    plan: &[Planned],
    (flavor, (ambience, size)): (Flavor, (Ambience, f32)),
    kept: &[TrackId],
    console: Option<Console>,
) {
    if let Some(console) = console {
        p.console = console;
        if console.colors() {
            p.console_off = false;
        }
    }
    let bpm = p.tempo.bpm_at_beat(0.0);
    let bus_of = |p: &mut Project, space: Space| {
        let settings = space.settings(ambience, size, flavor, bpm);
        let name = tr(space.name(ambience));
        let bus = write::ensure_space_bus(p, space_kind(space), name, (space.effect(), &settings));
        // It follows the ambience and the style chosen, its name too unless it was renamed.
        if !kept.contains(&bus) {
            if let Some(t) = p.track_mut(bus)
                && Ambience::ALL.iter().any(|a| t.name == tr(space.name(*a)))
            {
                t.name = name.to_owned();
            }
            write::set_space(p, bus, space.effect(), &settings);
        }
        bus
    };
    for (track, prep, (send, echo)) in plan {
        let mut prep = prep.clone();
        let space = Instrument::from_id(&prep.instrument).and_then(|i| Space::of(i, ambience));
        prep.space = send.zip(space).map(|(db, space)| (bus_of(p, space), db));
        prep.echo = echo.map(|db| (bus_of(p, Space::Echo), db));
        write::prepare(p, *track, &prep);
    }
}

/// Makes the buses of `groups`; their keys and ids.
fn make(
    p: &mut Project,
    groups: &Groups,
    instruments: &[(TrackId, Instrument)],
) -> Vec<(&'static str, TrackId)> {
    let list: Vec<write::Group> = groups
        .iter()
        .map(|(key, tracks)| {
            let family = tracks
                .first()
                .and_then(|t| instruments.iter().find(|i| i.0 == *t))
                .map_or(Instrument::Other, |i| rules::bus_family(i.1));
            let name = rules::GROUPS
                .iter()
                .find(|g| g.0 == *key)
                .map_or("", |g| tr(g.1));
            write::Group {
                family: family.id().to_owned(),
                name: name.to_owned(),
                tracks: tracks.clone(),
            }
        })
        .collect();
    let buses = write::make_groups(p, &list);
    groups.iter().map(|g| g.0).zip(buses).collect()
}

/// Takes the buses made back out: the tracks back where they were.
fn unmake(p: &mut Project, made: &[(&'static str, TrackId)], rows: &[Row], structure: &[TrackId]) {
    if made.is_empty() {
        return;
    }
    for (_, bus) in made {
        p.remove_track(*bus);
    }
    for row in rows.iter().filter(|r| r.group.is_none()) {
        if let Some(t) = p.track_mut(row.track) {
            t.parent = row.saved.parent;
            t.master_send = row.saved.master_send;
        }
    }
    p.tracks.sort_by_key(|t| {
        structure
            .iter()
            .position(|id| *id == t.id)
            .unwrap_or(usize::MAX)
    });
    audiostrada_core::routing::normalize_order(p);
}

impl PrepareWindow {
    /// The input gain a track gets, and how much louder than when measured it then plays.
    /// Buses keep theirs.
    pub(super) fn staged(&self, row: &Row) -> (Option<f32>, f32) {
        let State::Ready(r) = &row.state else {
            return (None, 0.0);
        };
        if row.bus.is_some() {
            return (None, 0.0);
        }
        // Nothing to drive: the track is left as it is.
        let works = chosen(r)
            .iter()
            .any(|s| !matches!(s, Step::StripSilence(_)));
        if !works && !self.console_of(r).unwrap_or(self.console()).colors() {
            return (None, 0.0);
        }
        // Measured at the input gain it had before a preparation (see `start_source_render`).
        let now = row.saved.trim;
        let measured = row
            .saved
            .prepared
            .as_ref()
            .and_then(|p| p.trim)
            .unwrap_or(now);
        let trim = rules::staging(&r.analysis).map_or(now, |d| (measured + d).clamp(-24.0, 24.0));
        (Some(trim), trim - measured)
    }

    /// How much the mix is lowered at the master's input, once measured: down to -6 dBFS when
    /// the master's processing gives the loudness back, else only when it would clip, to -1.
    pub(super) fn lowered(&self) -> Option<f32> {
        let peak = self.mix_peak?;
        let (over, to) = if self.compensated {
            (HEADROOM, HEADROOM)
        } else {
            (0.0, -1.0)
        };
        (self.headroom && self.changes && peak > over).then(|| ((peak - to) * 10.0).ceil() / 10.0)
    }

    /// The console color the style brings, dosed by its intensity: 25 % (as measured) at the
    /// usual intensity, 50 % (run hot) at full. A transparent mix keeps the project's.
    pub(super) fn console(&self) -> Console {
        match self.flavor.character.console() {
            _ if self.single() => self.project_console.0,
            0 => self.first_console.0,
            k => Console {
                model: ConsoleModel::ALL[k.min(ConsoleModel::ALL.len() - 1)],
                amount: (self.flavor.amount.clamp(0.0, 1.0) * 50.0).round(),
            },
        }
    }

    /// The ambience asked, and the size within it.
    pub(super) fn space(&self) -> (Ambience, f32) {
        Ambience::at(self.ambience)
    }

    /// Puts the tracks back as they were when the window opened, outside the undo history.
    fn restore(&mut self, doc: &mut Document) {
        self.fade_in(doc);
        self.fading = 0;
        let spaces_were = self.spaces_were.clone();
        let (console, off) = self.project_console;
        let (made, rows, structure) = (&self.made, &self.rows, &self.structure);
        let (spaces_saved, buses_were) = (&self.spaces_saved, &self.buses_were);
        let (switched, off_on) = &self.off_was;
        let master = self.master_saved.clone();
        self.heard_room = None;
        doc.history_mut().modify_unrecorded(|p| {
            p.console = console;
            p.console_off = off;
            (p.master.inserts, p.master.headroom) = master;
            unmake(p, made, rows, structure);
            for row in rows.iter().filter(|r| r.group.is_none()) {
                put_back(p, row);
            }
            for bus in buses_were {
                write::set_bypassed(p, *bus, false);
            }
            if switched.is_some() {
                p.express_off.clone_from(switched);
                for t in off_on {
                    write::set_bypassed(p, *t, true);
                }
            }
            for (bus, name, inserts, prepared) in spaces_saved {
                if let Some(t) = p.track_mut(*bus) {
                    t.name.clone_from(name);
                    t.inserts.clone_from(inserts);
                    t.prepared.clone_from(prepared);
                }
            }
            // The space buses made here go once nothing sends to them any more.
            for bus in write::space_buses(p) {
                let fed = p
                    .tracks
                    .iter()
                    .any(|t| t.sends.iter().any(|s| s.target == bus));
                if !spaces_were.contains(&bus) && !fed {
                    p.remove_track(bus);
                }
            }
        });
        self.made.clear();
        self.made_for.clear();
    }

    /// Before: what an earlier Express Mix applied is heard off too, the hand's changes kept.
    fn take_off(&mut self, doc: &mut Document) {
        let single = self.single();
        let (rows, buses_were) = (&self.rows, &self.buses_were);
        let (console, off) = self.first_console;
        doc.history_mut().modify_unrecorded(|p| {
            let tracks = rows.iter().filter(|r| r.group.is_none()).map(|r| r.track);
            for t in tracks.chain(buses_were.iter().copied()) {
                write::set_bypassed(p, t, true);
            }
            if !single {
                (p.console, p.console_off) = (console, off);
                if p.express_off.is_none() {
                    write::master_headroom(p, None);
                }
            }
        });
    }

    /// The console color a track gets of its own, if any.
    fn console_of(&self, r: &Ready) -> Option<Console> {
        r.console
    }

    /// The instruments of the tracks measured.
    pub(super) fn instruments(&self) -> Vec<(TrackId, Instrument)> {
        self.rows
            .iter()
            .filter_map(|row| match &row.state {
                State::Ready(r) => Some((row.track, r.instrument)),
                _ => None,
            })
            .collect()
    }

    /// The buses proposed: the groups of at least two tracks kept that are in no bus yet, in
    /// the order set, each with its tracks in the usual order of their instruments.
    pub(super) fn groups(&self) -> Groups {
        if !self.grouping {
            return Vec::new();
        }
        let mut out = Vec::new();
        for &key in &self.group_order {
            let mut tracks: Vec<(usize, TrackId)> = self
                .rows
                .iter()
                .filter_map(|row| {
                    let State::Ready(r) = &row.state else {
                        return None;
                    };
                    let place = Instrument::ALL.iter().position(|i| *i == r.instrument)?;
                    (row.included
                        && row.bus.is_none()
                        && row.saved.parent.is_none()
                        && rules::group(r.instrument) == Some(key))
                    .then_some((place, row.track))
                })
                .collect();
            if tracks.len() >= 2 {
                tracks.sort_by_key(|t| t.0);
                out.push((key, tracks.into_iter().map(|t| t.1).collect()));
            }
        }
        out
    }

    /// Keeps a row for each bus made, measured once its tracks are heard: a new row, or the
    /// same one with the bus's new id (measured again if it holds other tracks).
    fn sync_groups(&mut self, doc: &Document) {
        let made = self.made.clone();
        let shown = match self.view {
            View::Track(k) => self.rows.get(k).map(|r| r.track),
            View::Overview | View::Check => None,
        };
        self.rows
            .retain(|r| r.group.is_none_or(|g| made.iter().any(|m| m.0 == g)));
        for (key, bus) in made {
            let members = self
                .made_for
                .iter()
                .find(|g| g.0 == key)
                .map(|g| g.1.clone())
                .unwrap_or_default();
            if let Some(row) = self.rows.iter_mut().find(|r| r.group == Some(key)) {
                row.track = bus;
                if row.bus.as_ref().is_none_or(|b| b.members != members) {
                    row.state = State::Queued;
                    row.heard = false;
                    row.level_of.clear();
                }
                row.bus = Some(Bus {
                    prepared: members.len(),
                    members,
                });
                continue;
            }
            let Some(t) = doc.project().track(bus) else {
                continue;
            };
            self.rows.push(Row {
                track: bus,
                name: t.name.clone(),
                color: theme::track_color(t.color),
                saved: saved(t),
                state: State::Queued,
                included: true,
                bus: Some(Bus {
                    prepared: members.len(),
                    members,
                }),
                group: Some(key),
                heard: false,
                level: 0.0,
                level_of: Vec::new(),
                leveling: None,
                hands: Vec::new(),
                new: false,
                memory: None,
            });
        }
        self.view = match shown.and_then(|t| self.rows.iter().position(|r| r.track == t)) {
            Some(k) => View::Track(k),
            None if shown.is_some() => View::Overview,
            None => self.view,
        };
    }

    /// What each track kept is given: its preparation and its send to the space bus. Bringing
    /// out also sets its console color, its send, and spreads the pairs left in the center.
    pub(super) fn plan(&self, doc: &Document, mode: Mode) -> Vec<Planned> {
        let rate = doc.project().sample_rate;
        let kept: Vec<(&Row, &Ready)> = self
            .rows
            .iter()
            .filter_map(|row| match &row.state {
                State::Ready(r) if row.included => Some((row, &**r)),
                _ => None,
            })
            .collect();
        let pans = if mode.brings_out() {
            let tracks: Vec<(Instrument, &str)> = kept
                .iter()
                .map(|(row, r)| {
                    let centered =
                        write::first_pan(row.saved.pan, row.saved.prepared.as_ref()).abs() < 0.005;
                    // Panned by hand, or a bus: left alone.
                    let instrument = if centered && row.bus.is_none() {
                        r.instrument
                    } else {
                        Instrument::Other
                    };
                    (instrument, row.name.as_str())
                })
                .collect();
            rules::pans(&tracks, self.wide)
        } else {
            vec![None; kept.len()]
        };
        // The faders of a balanced mix, for the tracks (the buses keep theirs).
        let faders: Vec<Option<f32>> = if self.balance > 0.005 && mode.brings_out() {
            let mixed: Vec<(Instrument, f32, f32, f32)> = kept
                .iter()
                .filter(|(row, _)| row.bus.is_none())
                .filter_map(|(row, r)| {
                    let report = &r.analysis.report;
                    Some((
                        r.instrument,
                        report.integrated?,
                        report.sample_peak,
                        write::first_gain(row.saved.gain, row.saved.prepared.as_ref()),
                    ))
                })
                .collect();
            let mut set = rules::mix::balance(&mixed, self.flavor).into_iter();
            let k = self.balance.clamp(0.0, 1.0);
            kept.iter()
                .map(|(row, r)| {
                    (row.bus.is_none() && r.analysis.report.integrated.is_some())
                        .then(|| set.next())
                        .flatten()
                        .map(|to| {
                            let from =
                                write::first_gain(row.saved.gain, row.saved.prepared.as_ref());
                            ((from + (to - from) * k) * 10.0).round() / 10.0
                        })
                })
                .collect()
        } else {
            vec![None; kept.len()]
        };
        let colors = mode.brings_out() && self.console().colors();
        let (ambience, _) = self.space();
        kept.iter()
            .zip(pans)
            .zip(faders)
            .filter_map(|(((row, r), pan), fader)| {
                let after_first = doc.is_instrument_track(row.track);
                let (trim, shift) = self.staged(row);
                // Until the level is measured again for a new input gain, that gain is taken
                // back at once: no jump in level meanwhile.
                let measured = row
                    .level_of
                    .iter()
                    .find(|(k, _)| k == "trim")
                    .map_or(0.0, |x| x.1);
                let gain = row.level - (shift - measured);
                let mut prep = preparation(r, mode, rate, (after_first, shift), gain);
                prep.trim = trim;
                prep.hands = row.hands.iter().map(|m| (*m).to_owned()).collect();
                let mut send = (None, None);
                if mode.brings_out() {
                    prep.pan = pan;
                    prep.console = self.console_of(r);
                    prep.gain = fader;
                    if row.bus.is_none() {
                        send = (
                            rules::space_send_db(r.instrument, self.depth, ambience),
                            rules::echo_send_db(r.instrument, self.depth, ambience),
                        );
                    }
                }
                // Nothing asked of it: the track stays as it is, untouched.
                let idle = prep.strip.is_empty()
                    && prep.inserts.is_empty()
                    && prep.ride.is_empty()
                    && prep.pan.is_none()
                    && prep.console.is_none()
                    && prep.gain.is_none()
                    && send == (None, None)
                    && !colors;
                (!idle).then_some((row.track, prep, send))
            })
            .collect()
    }

    /// Lets the proposal be heard: written outside the undo history over what is already heard
    /// (the effects stay in place, their settings change), the buses made when the grouping
    /// changes, or taken back out. False while tracks are still being measured.
    pub(super) fn preview(&mut self, doc: &mut Document, mode: Mode) -> bool {
        // Buses are measured after their tracks: those are heard first.
        if self
            .rows
            .iter()
            .any(|r| r.bus.is_none() && !matches!(r.state, State::Ready(_) | State::Failed(_)))
        {
            return false;
        }
        if !self.after {
            self.restore(doc);
            self.take_off(doc);
            return true;
        }
        let groups = self.groups();
        let rebuild = groups != self.made_for;
        let instruments = self.instruments();
        let plan = self.plan(doc, mode);
        let console = self.written_console(mode);
        let (rows, structure) = (&self.rows, &self.structure);
        let (flavor, space) = (self.flavor, self.space());
        let (spaces_were, fixed) = (self.spaces_were.clone(), self.spaces_fixed.clone());
        let buses_were = self.buses_were.clone();
        let (off, off_on) = &self.off_was;
        let first_console = (mode.brings_out() && !self.single()).then_some(self.first_console);
        let mut made = self.made.clone();
        doc.history_mut().modify_unrecorded(|p| {
            if rebuild {
                unmake(p, &made, rows, structure);
                made = make(p, &groups, &instruments);
            }
            for row in rows.iter().filter(|r| r.group.is_none()) {
                if !plan.iter().any(|x| x.0 == row.track) {
                    put_back(p, row);
                }
            }
            let plan: Vec<_> = plan
                .iter()
                .filter(|x| !rebuild || !rows.iter().any(|r| r.track == x.0 && r.group.is_some()))
                .map(|(track, prep, send)| {
                    let prep = Preparation {
                        hold: true,
                        ..prep.clone()
                    };
                    (*track, prep, *send)
                })
                .collect();
            // Applying switches the Express Mix back on.
            if off.is_some() {
                write::switch(p, true);
                for t in off_on {
                    write::set_bypassed(p, *t, false);
                }
            }
            for bus in &buses_were {
                write::set_bypassed(p, *bus, false);
            }
            if let Some((console, off)) = first_console {
                (p.console, p.console_off) = (console, off);
            }
            write_all(p, &plan, (flavor, space), &fixed, console);
            // Those that were there stay until Apply: the tracks' sends go back to them.
            write::tidy_space_but(p, &spaces_were);
        });
        self.changes = !plan.is_empty();
        for row in &mut self.rows {
            row.heard |=
                plan.iter().any(|x| x.0 == row.track) || matches!(row.state, State::Ready(_));
        }
        if rebuild {
            self.made = made;
            self.made_for = groups;
            self.sync_groups(doc);
            self.dirty = true;
        }
        true
    }

    /// Writes every track's ticked steps, and the buses grouping them, in one undo step.
    pub(super) fn apply(&mut self, doc: &mut Document, mode: Mode) {
        let groups = self.groups();
        let instruments = self.instruments();
        let plan = self.plan(doc, mode);
        let console = self.written_console(mode);
        let lowered = self.lowered();
        let keys: Vec<(TrackId, &'static str)> = self
            .rows
            .iter()
            .filter_map(|r| r.group.map(|g| (r.track, g)))
            .collect();
        let first_console = (mode.brings_out() && !self.single()).then_some(self.first_console);
        let kept = (!self.single()).then(|| Kept {
            console,
            first_console: console.map(|_| self.first_console),
            ..self.kept()
        });
        let (flavor, fixed, space) = (self.flavor, self.spaces_fixed.clone(), self.space());
        let remembered = self.remembered(doc.project());
        self.restore(doc);
        let off = self.off_was.0.is_some();
        doc.history_mut().edit(tr("Express Mix"), |p| {
            if off {
                write::switch(p, true);
            }
            let made = make(p, &groups, &instruments);
            // The buses made again have new ids.
            let plan: Vec<_> = plan
                .into_iter()
                .filter_map(
                    |(track, prep, send)| match keys.iter().find(|k| k.0 == track) {
                        Some((_, key)) => {
                            made.iter().find(|m| m.0 == *key).map(|m| (m.1, prep, send))
                        }
                        None => Some((track, prep, send)),
                    },
                )
                .collect();
            if let Some((console, off)) = first_console {
                (p.console, p.console_off) = (console, off);
            }
            write_all(p, &plan, (flavor, space), &fixed, console);
            write::tidy_space(p);
            if let Ok(value) = serde_json::to_value(&remembered) {
                p.extensions.insert(write::TRACKS.to_owned(), value);
            }
            if let Some(kept) = &kept {
                write::master_headroom(p, lowered);
                if let Ok(value) = serde_json::to_value(kept) {
                    p.extensions.insert(SETTINGS.to_owned(), value);
                }
            }
        });
        if kept.is_some()
            && let Some(db) = lowered
            && !self.compensated
        {
            doc.notify(trf!(
                "Express Mix lowered the mix by {db} dB on the master: it would have clipped",
                db = format!("{db:.1}")
            ));
        }
        self.mode = None;
        self.mix = None;
        self.rows.clear();
    }

    /// What is chosen for each track measured, with what was kept for the others.
    pub(super) fn remembered(&self, project: &Project) -> Vec<Memory> {
        let mut list: Vec<Memory> = memories(project)
            .into_iter()
            .filter(|m| project.track(m.track).is_some())
            .filter(|m| {
                !self
                    .rows
                    .iter()
                    .any(|r| r.track == m.track && matches!(r.state, State::Ready(_)))
            })
            .collect();
        for row in self.rows.iter().filter(|r| r.group.is_none()) {
            if let State::Ready(r) = &row.state {
                list.push(Memory {
                    track: row.track,
                    included: row.included,
                    instrument: Some(r.instrument.id().to_owned()),
                    steps: picks(&r.steps),
                    console: r.console,
                });
            }
        }
        list
    }

    /// Closes without keeping anything.
    pub(super) fn cancel(&mut self, doc: &mut Document) {
        self.mix = None;
        if self.mode.take().is_some() {
            self.restore(doc);
            self.rows.clear();
        }
    }
}
