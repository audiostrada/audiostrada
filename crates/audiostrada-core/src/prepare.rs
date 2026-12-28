//! Writes a track's preparation (see `audiostrada_dsp::prepare`) into the project: settings of
//! its channel strip, the effects added after it (a Strada-EQ for its resonances, a de-esser,
//! a transient shaper), a ride of the strip's output, its pan, its console color and its send
//! to the shared space bus; takes it back out, or bypasses it for a comparison.

use crate::automation::{self, AutomationPoint, AutomationTarget};
use crate::console::Console;
use crate::model::{
    Bypassed, ExpressOff, Headroom, InsertId, Prepared, Project, TrackId, TrackKind,
};
use crate::routing::{self, Channel};

/// The `instrument` marking a space bus the preparation made: the hall, the first there was.
pub const SPACE: &str = "space";
/// The space buses a mix can have: a room, a plate, the hall and the echo.
pub const SPACES: [&str; 4] = ["space_room", "space_plate", SPACE, "space_echo"];

/// The key in `Project::extensions` of the settings last applied.
pub const SETTINGS: &str = "express_mix";
/// The key of what was chosen for each track: kept, its instrument, its steps.
pub const TRACKS: &str = "express_mix_tracks";

/// `instrument` marks a space bus.
pub fn is_space(instrument: &str) -> bool {
    SPACES.contains(&instrument)
}

/// An effect added after the channel strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Added {
    pub effect: String,
    pub params: Vec<(String, f32)>,
    /// Its output gain, dB: what keeps the level it had going in.
    pub gain_db: f32,
    /// Part of bringing out (else of the cleaning).
    pub out: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preparation {
    pub instrument: String,
    pub clean: bool,
    pub bring_out: bool,
    /// Channel strip settings, by parameter id.
    pub strip: Vec<(String, f32)>,
    /// Added to the strip's output gain, dB: what keeps the level it had going in.
    pub strip_gain: f32,
    /// The effects, the cleaning's then bringing out's, in their order after the strip.
    pub inserts: Vec<Added>,
    /// Gain of the strip's output (project samples, dB); empty, no ride.
    pub ride: Vec<(u64, f32)>,
    /// The track leads with an instrument: the strip goes after it.
    pub after_first: bool,
    /// Bringing out: the track's pan, its console color, its send (dB) to the space bus and
    /// to the echo.
    pub pan: Option<f32>,
    pub console: Option<Console>,
    pub space: Option<(TrackId, f32)>,
    pub echo: Option<(TrackId, f32)>,
    /// The track's input gain (dB), set first to bring it to the working level.
    pub trim: Option<f32>,
    /// The track's fader (dB), when the balance is set.
    pub gain: Option<f32>,
    /// Channel strip modules set by hand: left as they are.
    pub hands: Vec<String>,
    /// Heard while it is adjusted: the effects added before and no longer wanted stay in
    /// place, without action, so that nothing is rebuilt nor the track's delay changes.
    pub hold: bool,
}

/// The space bus of a kind (one of [`SPACES`]) the preparation made, if there is one.
pub fn space_bus(project: &Project, kind: &str) -> Option<TrackId> {
    project
        .tracks
        .iter()
        .find(|t| {
            t.kind == TrackKind::Bus && t.prepared.as_ref().is_some_and(|p| p.instrument == kind)
        })
        .map(|t| t.id)
}

/// Every space bus the preparation made.
pub fn space_buses(project: &Project) -> Vec<TrackId> {
    project
        .tracks
        .iter()
        .filter(|t| {
            t.kind == TrackKind::Bus && t.prepared.as_ref().is_some_and(|p| is_space(&p.instrument))
        })
        .map(|t| t.id)
        .collect()
}

/// The space bus of a kind, made with its effect (`effect`, set to `settings`) when there is
/// none yet; one already there keeps its settings, which may have been changed by hand.
pub fn ensure_space_bus(
    project: &mut Project,
    kind: &str,
    name: &str,
    (effect, settings): (&str, &[(&str, f32)]),
) -> TrackId {
    if let Some(bus) = space_bus(project, kind) {
        return bus;
    }
    let bus = routing::add_bus(project, name);
    if let Some(t) = project.track_mut(bus) {
        t.prepared = Some(Prepared {
            instrument: kind.to_owned(),
            ..Default::default()
        });
    }
    let params = settings
        .iter()
        .map(|(k, v)| ((*k).to_owned(), *v))
        .collect();
    routing::add_insert(project, Channel::Track(bus), effect, params);
    bus
}

/// Sets a space bus's effect and keeps what was written, to tell later what the hand changed.
pub fn set_space(project: &mut Project, bus: TrackId, effect: &str, settings: &[(&str, f32)]) {
    let Some(insert) = project
        .track(bus)
        .and_then(|t| t.inserts.iter().find(|i| i.effect == effect))
        .map(|i| i.id)
    else {
        return;
    };
    for (param, value) in settings {
        routing::set_insert_param(project, Channel::Track(bus), insert, param, *value);
    }
    if let Some(p) = project.track_mut(bus).and_then(|t| t.prepared.as_mut()) {
        p.strip = settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect();
    }
}

/// The space bus's effect was changed by hand since, or nothing tells (made before 0.4).
pub fn space_by_hand(project: &Project, bus: TrackId) -> bool {
    let Some(t) = project.track(bus) else {
        return true;
    };
    let wrote = t.prepared.as_ref().map_or(&[][..], |p| &p.strip);
    let same = |i: &crate::model::Insert| {
        wrote.iter().all(|(k, v)| {
            i.params
                .get(k.as_str())
                .is_some_and(|now| (now - v).abs() < 1e-3)
        })
    };
    wrote.is_empty() || t.inserts.len() != 1 || !same(&t.inserts[0])
}

/// Removes the space buses nothing sends to any more.
pub fn tidy_space(project: &mut Project) {
    tidy_space_but(project, &[]);
}

/// The same, but for the buses of `kept`: those a preview must be able to send to again.
pub fn tidy_space_but(project: &mut Project, kept: &[TrackId]) {
    for bus in space_buses(project) {
        if !kept.contains(&bus)
            && !project
                .tracks
                .iter()
                .any(|t| t.sends.iter().any(|s| s.target == bus))
        {
            project.remove_track(bus);
        }
    }
}

/// A bus the Express Mix groups tracks into.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The family it holds, as an instrument id: its bus is prepared as such.
    pub family: String,
    pub name: String,
    /// Its tracks, in their order.
    pub tracks: Vec<TrackId>,
}

/// Makes the buses of `groups`, one after the other in their order where the first of their
/// tracks was, each followed by its tracks; their ids.
pub fn make_groups(project: &mut Project, groups: &[Group]) -> Vec<TrackId> {
    let before: Vec<TrackId> = project.tracks.iter().map(|t| t.id).collect();
    let members: Vec<TrackId> = groups.iter().flat_map(|g| g.tracks.clone()).collect();
    let Some(anchor) = before.iter().position(|t| members.contains(t)) else {
        return Vec::new();
    };
    let mut buses = Vec::new();
    for g in groups {
        let bus = routing::add_bus(project, &g.name);
        let color = g
            .tracks
            .first()
            .and_then(|t| project.track(*t))
            .map(|t| t.color);
        if let Some(t) = project.track_mut(bus) {
            if let Some(color) = color {
                t.color = color;
            }
            t.prepared = Some(Prepared {
                instrument: g.family.clone(),
                ..Default::default()
            });
        }
        for &id in &g.tracks {
            if let Some(t) = project.track_mut(id) {
                t.parent = Some(bus);
                t.master_send = true;
            }
        }
        buses.push(bus);
    }
    let block: Vec<TrackId> = groups
        .iter()
        .zip(&buses)
        .flat_map(|(g, &bus)| std::iter::once(bus).chain(g.tracks.iter().copied()))
        .collect();
    let tracks = std::mem::take(&mut project.tracks);
    let (mut grouped, others): (Vec<_>, Vec<_>) =
        tracks.into_iter().partition(|t| block.contains(&t.id));
    grouped.sort_by_key(|t| block.iter().position(|id| *id == t.id));
    let at = others
        .iter()
        .filter(|t| before.iter().position(|id| *id == t.id) < Some(anchor))
        .count();
    let mut others = others;
    let tail = others.split_off(at);
    project.tracks = others.into_iter().chain(grouped).chain(tail).collect();
    routing::normalize_order(project);
    buses
}

/// Puts the tracks of `order` in that order, in the places they hold together: the others stay
/// where they are.
pub fn order_tracks(project: &mut Project, order: &[TrackId]) {
    let place = |id: TrackId| order.iter().position(|t| *t == id);
    let tracks = std::mem::take(&mut project.tracks);
    let mut sorted: Vec<_> = tracks
        .iter()
        .filter(|t| place(t.id).is_some())
        .cloned()
        .collect();
    sorted.sort_by_key(|t| place(t.id));
    let mut sorted = sorted.into_iter();
    project.tracks = tracks
        .into_iter()
        .map(|t| match place(t.id) {
            Some(_) => sorted.next().unwrap_or(t),
            None => t,
        })
        .collect();
    routing::normalize_order(project);
}

/// The channel strip modules a preparation sets.
pub const MODULES: [&str; 4] = ["filters", "gate", "eq", "comp"];

/// The effects a preparation adds, and the names their hands go by beside [`MODULES`].
pub const EFFECTS: [(&str, &str); 3] = [
    ("eq", "cuts"),
    ("deesser", "deess"),
    ("transient", "transient"),
];

/// The name the hand on an effect added goes by.
fn effect_hand(effect: &str) -> Option<&'static str> {
    EFFECTS.iter().find(|e| e.0 == effect).map(|e| e.1)
}

/// The module of a channel strip parameter, among [`MODULES`].
pub fn module_of(param: &str) -> Option<&'static str> {
    match param {
        "filters" | "hpf" | "lpf" | "slope" => Some("filters"),
        "gate" => Some("gate"),
        "eq" => Some("eq"),
        "comp" => Some("comp"),
        p if p.starts_with("gate_") => Some("gate"),
        p if p.starts_with("comp_") => Some("comp"),
        p if ["low_", "lmf_", "hmf_", "high_"]
            .iter()
            .any(|band| p.starts_with(band)) =>
        {
            Some("eq")
        }
        _ => None,
    }
}

/// The channel strip modules set by hand on a track with these effects: switched on where no
/// preparation was made, or changed since the preparation wrote them; then the effects it
/// added that were changed since (see [`EFFECTS`]).
pub fn hands(inserts: &[crate::model::Insert], prepared: Option<&Prepared>) -> Vec<&'static str> {
    let done = prepared.filter(|p| p.cleaned || p.brought_out);
    let mut found = strip_hands(inserts, done);
    let Some(done) = done else {
        return found;
    };
    for id in done.inserts.iter().chain(&done.out_inserts) {
        let Some(insert) = inserts.iter().find(|i| i.id == *id) else {
            continue;
        };
        let Some(hand) = effect_hand(&insert.effect) else {
            continue;
        };
        let changed = done
            .wrote_inserts
            .iter()
            .find(|w| w.0 == *id)
            .is_some_and(|w| {
                w.1.iter().any(|(k, v)| {
                    insert
                        .params
                        .get(k)
                        .is_some_and(|now| (now - v).abs() > 1e-3)
                })
            });
        if (changed || done.hands.iter().any(|h| h == hand)) && !found.contains(&hand) {
            found.push(hand);
        }
    }
    found
}

fn strip_hands(inserts: &[crate::model::Insert], done: Option<&Prepared>) -> Vec<&'static str> {
    let Some(strip) = inserts.iter().find(|i| i.effect == routing::STRIP) else {
        return Vec::new();
    };
    // Bypassed, its modules are off: what they were counts.
    let switched = done.and_then(|d| d.bypassed.as_ref());
    let value = |k: &str| {
        switched
            .and_then(|b| b.switches.iter().find(|s| s.0 == k).map(|s| s.1))
            .or_else(|| strip.params.get(k).copied())
    };
    let on = |m: &str| value(m).unwrap_or(0.0) != 0.0;
    MODULES
        .into_iter()
        .filter(|m| match done {
            None => on(m),
            Some(d) if d.hands.iter().any(|h| h == m) => true,
            // Prepared before this was kept: nothing tells.
            Some(d) if d.strip.is_empty() => false,
            Some(d) => d
                .strip
                .iter()
                .filter(|(k, _)| module_of(k) == Some(m))
                .any(|(k, v)| value(k).is_some_and(|now| (now - v).abs() > 1e-3)),
        })
        .collect()
}

/// Changed by hand since it was written (`wrote`); unknown before this was kept.
fn moved(wrote: Option<f32>, now: f32) -> bool {
    wrote.is_some_and(|w| (w - now).abs() > 1e-3)
}

/// The fader a track would have without its preparation: the first one, unless the hand moved
/// it since or the preparation is already off.
pub fn first_gain(gain_db: f32, done: Option<&Prepared>) -> f32 {
    done.filter(|d| d.bypassed.is_none() && !moved(d.wrote_gain, gain_db))
        .and_then(|d| d.gain)
        .unwrap_or(gain_db)
}

/// The same for its pan.
pub fn first_pan(pan: f32, done: Option<&Prepared>) -> f32 {
    done.filter(|d| d.bypassed.is_none() && !moved(d.wrote_pan, pan))
        .and_then(|d| d.pan)
        .unwrap_or(pan)
}

fn reset(clean: bool) -> &'static [(&'static str, f32)] {
    if clean {
        &[("filters", 0.0), ("gate", 0.0)]
    } else {
        &[
            ("eq", 0.0),
            ("low_gain", 0.0),
            ("lmf_gain", 0.0),
            ("hmf_gain", 0.0),
            ("high_gain", 0.0),
            ("comp", 0.0),
        ]
    }
}

fn ride_target(project: &Project, track: TrackId) -> Option<AutomationTarget> {
    routing::strip(project, Channel::Track(track)).map(|s| AutomationTarget::Param {
        insert: s.id,
        param: "output".to_owned(),
    })
}

fn strip_mut(project: &mut Project, track: TrackId) -> Option<&mut crate::model::Insert> {
    project
        .track_mut(track)?
        .inserts
        .iter_mut()
        .find(|i| i.effect == routing::STRIP)
}

/// Undoes the parts named of what was prepared before: the modules they set, the effects
/// added (but those kept: they are about to be set again), the ride, the pan, the send, the
/// console color (unless `console` is false: it is left as it is), and the gain on the strip.
fn take_back(
    project: &mut Project,
    track: TrackId,
    (clean, bring_out): (bool, bool),
    (keep, keep_out): (&[InsertId], &[InsertId]),
    console: bool,
    hands: &[String],
) {
    let channel = Channel::Track(track);
    let Some(done) = project.track(track).and_then(|t| t.prepared.clone()) else {
        return;
    };
    let strip = routing::strip(project, channel).map(|s| s.id);
    for (part, did) in [
        (true, clean && done.cleaned),
        (false, bring_out && done.brought_out),
    ] {
        if !did {
            continue;
        }
        if let Some(id) = strip {
            for &(param, value) in reset(part) {
                if !by_hand(hands, param) && !by_hand(&done.hands, param) {
                    routing::set_insert_param(project, channel, id, param, value);
                }
            }
        }
        let (added, kept) = if part {
            (&done.inserts, keep)
        } else {
            (&done.out_inserts, keep_out)
        };
        for &id in added.iter().filter(|id| !kept.contains(id)) {
            routing::remove_insert(project, channel, id);
        }
        if part {
            continue;
        }
        if let Some(target) = ride_target(project, track)
            && let Some(t) = project.track_mut(track)
        {
            t.automation.retain(|l| l.target != target);
        }
        let buses = space_buses(project);
        let Some(t) = project.track_mut(track) else {
            continue;
        };
        t.pan = first_pan(t.pan, Some(&done));
        if done.space {
            t.sends.retain(|s| !buses.contains(&s.target));
        }
        if done.console_set && console {
            t.console = done.console;
        }
        t.gain_db = first_gain(t.gain_db, Some(&done));
    }
    if let Some(s) = strip_mut(project, track) {
        s.gain_db -= done.strip_gain;
    }
    let cleaned = done.cleaned && !clean;
    let brought_out = done.brought_out && !bring_out;
    let console_kept = brought_out || (bring_out && !console && done.console_set);
    if let Some(t) = project.track_mut(track) {
        t.prepared = (cleaned || brought_out || console_kept).then(|| Prepared {
            cleaned,
            brought_out,
            inserts: if cleaned { done.inserts } else { Vec::new() },
            out_inserts: if brought_out {
                done.out_inserts
            } else {
                Vec::new()
            },
            strip_gain: 0.0,
            pan: done.pan.filter(|_| brought_out),
            console_set: console_kept && done.console_set,
            space: done.space && brought_out,
            gain: done.gain.filter(|_| brought_out),
            bypassed: None,
            ..done
        });
    }
}

/// `param` belongs to a module of `hands`.
fn by_hand(hands: &[String], param: &str) -> bool {
    module_of(param).is_some_and(|m| hands.iter().any(|h| h == m))
}

/// Of what was added for a part, the effect kept in place for each one wanted, when the same
/// effect comes again; then those left over.
fn reusable(
    project: &Project,
    track: TrackId,
    done: &[InsertId],
    wanted: &[&Added],
) -> (Vec<Option<InsertId>>, Vec<InsertId>) {
    let Some(t) = project.track(track) else {
        return (Vec::new(), Vec::new());
    };
    let mut free: Vec<(InsertId, &str)> = done
        .iter()
        .filter_map(|id| t.inserts.iter().find(|i| i.id == *id))
        .map(|i| (i.id, i.effect.as_str()))
        .collect();
    let reuse = wanted
        .iter()
        .map(|a| {
            let k = free.iter().position(|f| f.1 == a.effect)?;
            Some(free.remove(k).0)
        })
        .collect();
    (reuse, free.into_iter().map(|f| f.0).collect())
}

/// Leaves an effect added before in place without action; false for an effect that cannot.
fn neutral(project: &mut Project, track: TrackId, id: InsertId) -> bool {
    let Some(insert) = project
        .track_mut(track)
        .and_then(|t| t.inserts.iter_mut().find(|i| i.id == id))
    else {
        return false;
    };
    let params: Vec<(String, f32)> = match insert.effect.as_str() {
        "eq" => insert
            .params
            .keys()
            .filter(|k| k.ends_with("_used"))
            .map(|k| (k.clone(), 0.0))
            .collect(),
        "deesser" => vec![("range".to_owned(), 0.0)],
        "transient" => ["attack", "sustain", "clip", "output"]
            .into_iter()
            .map(|k| (k.to_owned(), 0.0))
            .collect(),
        _ => return false,
    };
    insert.gain_db = 0.0;
    for (param, value) in params {
        routing::set_insert_param(project, Channel::Track(track), id, &param, value);
    }
    true
}

/// Places `wanted` one after the other from `after` (else the start of the chain), reusing
/// `reuse` when given; their ids.
fn place(
    project: &mut Project,
    track: TrackId,
    wanted: &[&Added],
    reuse: &[Option<InsertId>],
    mut after: Option<InsertId>,
) -> Option<Vec<InsertId>> {
    let channel = Channel::Track(track);
    let mut added = Vec::new();
    for (k, a) in wanted.iter().enumerate() {
        let id = match reuse.get(k).copied().flatten() {
            Some(id) => {
                // Bands it no longer uses are switched off.
                let stale: Vec<String> = project
                    .track(track)?
                    .inserts
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| {
                        i.params
                            .keys()
                            .filter(|k| {
                                k.ends_with("_used") && !a.params.iter().any(|(n, _)| n == *k)
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                for param in stale {
                    routing::set_insert_param(project, channel, id, &param, 0.0);
                }
                id
            }
            None => {
                let index = after
                    .and_then(|after| {
                        routing::inserts(project, channel)
                            .iter()
                            .position(|i| i.id == after)
                    })
                    .map_or(0, |i| i + 1);
                routing::add_insert_at(project, channel, (None, index), &a.effect)?
            }
        };
        for (param, value) in &a.params {
            routing::set_insert_param(project, channel, id, param, *value);
        }
        if let Some(i) = project
            .track_mut(track)?
            .inserts
            .iter_mut()
            .find(|i| i.id == id)
        {
            i.gain_db = a.gain_db;
        }
        added.push(id);
        after = Some(id);
    }
    Some(added)
}

/// Prepares `track`: what it did before for the same parts is replaced, never added to.
pub fn prepare(project: &mut Project, track: TrackId, p: &Preparation) -> Option<()> {
    let channel = Channel::Track(track);
    set_bypassed(project, track, false);
    let done = project.track(track)?.prepared.clone().unwrap_or_default();
    let done_trim = done.trim;
    let fader = project.track(track)?.gain_db;
    // Effects it added and the hand changed since stay as they are, and its own.
    let by_hand_ids: Vec<InsertId> = project.track(track).map_or_default(|t| {
        t.inserts
            .iter()
            .filter(|i| {
                (done.inserts.contains(&i.id) || done.out_inserts.contains(&i.id))
                    && effect_hand(&i.effect).is_some_and(|h| p.hands.iter().any(|x| x == h))
            })
            .map(|i| i.id)
            .collect()
    });
    let mine = |a: &&Added| effect_hand(&a.effect).is_none_or(|h| !p.hands.iter().any(|x| x == h));
    let cleaning: Vec<&Added> = p.inserts.iter().filter(|a| !a.out).filter(mine).collect();
    let out: Vec<&Added> = p.inserts.iter().filter(|a| a.out).filter(mine).collect();
    let free = |ids: &[InsertId]| -> Vec<InsertId> {
        ids.iter()
            .filter(|id| !by_hand_ids.contains(id))
            .copied()
            .collect()
    };
    // The same effects as last time stay in place, only their settings change: nothing is
    // rebuilt under a preparation heard while it is adjusted.
    let (reuse, left) = if done.cleaned && p.clean {
        reusable(project, track, &free(&done.inserts), &cleaning)
    } else {
        Default::default()
    };
    let (reuse_out, left_out) = if done.brought_out && p.bring_out {
        reusable(project, track, &free(&done.out_inserts), &out)
    } else {
        Default::default()
    };
    let kept = |reuse: &[Option<InsertId>], left: &[InsertId]| -> Vec<InsertId> {
        let held = left.iter().filter(|_| p.hold);
        reuse
            .iter()
            .flatten()
            .chain(held)
            .chain(&by_hand_ids)
            .copied()
            .collect()
    };
    take_back(
        project,
        track,
        (p.clean, p.bring_out),
        (&kept(&reuse, &left), &kept(&reuse_out, &left_out)),
        true,
        &p.hands,
    );
    let before = project.track(track)?.prepared.clone();
    // A track given only a place in the mix (fader, pan, send) gets no strip for it.
    let needed = !p.strip.is_empty() || p.strip_gain != 0.0 || !p.ride.is_empty();
    let strip = if needed {
        Some(routing::ensure_strip(project, channel, p.after_first)?)
    } else {
        routing::strip(project, channel).map(|s| s.id)
    };
    // What is written on the strip, kept to tell later what the hand changed.
    let mut wrote: Vec<(String, f32)> = before.as_ref().map_or_default(|b| b.strip.clone());
    let mut write = |project: &mut Project, param: &str, value: f32| {
        let Some(strip) = strip.filter(|_| !by_hand(&p.hands, param)) else {
            return;
        };
        routing::set_insert_param(project, channel, strip, param, value);
        match wrote.iter_mut().find(|w| w.0 == param) {
            Some(w) => w.1 = value,
            None => wrote.push((param.to_owned(), value)),
        }
    };
    for (part, on) in [(true, p.clean), (false, p.bring_out)] {
        if on {
            for &(param, value) in reset(part) {
                write(project, param, value);
            }
        }
    }
    for (param, value) in &p.strip {
        write(project, param, *value);
    }
    if let Some(s) = strip_mut(project, track) {
        s.gain_db += p.strip_gain;
    }
    // Held without action, else made again later in their place.
    let hold = |project: &mut Project, placed: &mut Vec<InsertId>, left: &[InsertId]| {
        for &id in left.iter().filter(|_| p.hold) {
            if neutral(project, track, id) {
                placed.push(id);
            } else {
                routing::remove_insert(project, channel, id);
            }
        }
    };
    let by_hand_of = |ids: &[InsertId]| -> Vec<InsertId> {
        ids.iter()
            .filter(|id| by_hand_ids.contains(id))
            .copied()
            .collect()
    };
    let inserts = if p.clean {
        let mut placed = by_hand_of(&done.inserts);
        placed.extend(place(project, track, &cleaning, &reuse, strip)?);
        hold(project, &mut placed, &left);
        placed
    } else {
        before
            .as_ref()
            .map(|b| b.inserts.clone())
            .unwrap_or_default()
    };
    let out_inserts = if p.bring_out {
        let after = inserts.last().copied().or(strip);
        let mut placed = by_hand_of(&done.out_inserts);
        placed.extend(place(project, track, &out, &reuse_out, after)?);
        hold(project, &mut placed, &left_out);
        placed
    } else {
        before
            .as_ref()
            .map(|b| b.out_inserts.clone())
            .unwrap_or_default()
    };
    if !p.ride.is_empty()
        && let Some(target) = ride_target(project, track)
        && let Some(t) = project.track_mut(track)
    {
        let lane = automation::lane_mut(t, &target);
        lane.points = p
            .ride
            .iter()
            .map(|&(time, value)| AutomationPoint {
                time,
                value,
                shape: Default::default(),
                tension: 0.0,
            })
            .collect();
        lane.enabled = true;
    }
    let mut space = before.as_ref().is_some_and(|b| b.space) && !p.bring_out;
    for (bus, db) in p.space.into_iter().chain(p.echo) {
        if match routing::add_send(project, track, bus) {
            Ok(()) => true,
            Err(e) => e == routing::RoutingError::Duplicate,
        } && let Some(send) = project
            .track_mut(track)?
            .sends
            .iter_mut()
            .find(|s| s.target == bus)
        {
            send.gain_db = db;
            send.mute = false;
            space = true;
        }
    }
    // What was written on each effect; those set by hand keep what was written first.
    let wrote_inserts = project.track(track).map_or_default(|t| {
        inserts
            .iter()
            .chain(&out_inserts)
            .filter_map(|id| {
                if by_hand_ids.contains(id) {
                    return done.wrote_inserts.iter().find(|w| w.0 == *id).cloned();
                }
                let i = t.inserts.iter().find(|i| i.id == *id)?;
                let params = i.params.iter().map(|(k, v)| (k.clone(), *v)).collect();
                Some((*id, params))
            })
            .collect()
    });
    let t = project.track_mut(track)?;
    let mut pan = before.as_ref().and_then(|b| b.pan).filter(|_| !p.bring_out);
    if let Some(to) = p.pan {
        pan = Some(t.pan);
        t.pan = to.clamp(-1.0, 1.0);
    }
    let (mut console_set, mut console) = before
        .as_ref()
        .map_or((false, None), |b| (b.console_set, b.console));
    if let Some(c) = p.console {
        if !console_set {
            console = t.console;
        }
        console_set = true;
        t.console = Some(c);
    }
    // Gain staging: the input gain it had first is kept, to come back to.
    let first_trim = before
        .as_ref()
        .and_then(|b| b.trim)
        .or(done_trim)
        .unwrap_or(t.trim_db);
    t.trim_db = p.trim.unwrap_or(first_trim);
    let trim = p.trim.map(|_| first_trim);
    // The balance: the fader it had first is kept the same way (`take_back` gave it back).
    let gain = p.gain.map(|to| {
        let hand = moved(done.wrote_gain, fader);
        let first = done.gain.filter(|_| !hand).unwrap_or(t.gain_db);
        t.gain_db = to.clamp(-60.0, 12.0);
        first
    });
    t.prepared = Some(Prepared {
        instrument: p.instrument.clone(),
        cleaned: p.clean || before.as_ref().is_some_and(|b| b.cleaned),
        brought_out: p.bring_out || before.as_ref().is_some_and(|b| b.brought_out),
        inserts,
        out_inserts,
        strip_gain: p.strip_gain,
        pan,
        console_set,
        console,
        space,
        trim,
        gain,
        hands: p.hands.clone(),
        strip: wrote,
        wrote_pan: pan.map(|_| t.pan),
        wrote_gain: gain.map(|_| t.gain_db),
        wrote_trim: trim.map(|_| t.trim_db),
        wrote_inserts,
        bypassed: None,
    });
    Some(())
}

/// Takes the whole preparation of `track` back out (then [`tidy_space`] once every track is
/// done).
pub fn unprepare(project: &mut Project, track: TrackId) {
    set_bypassed(project, track, false);
    let trim = project
        .track(track)
        .and_then(|t| t.prepared.as_ref())
        .and_then(|p| p.trim);
    // What the hand changed since on the strip stays.
    let kept: Vec<String> = project
        .track(track)
        .map(|t| hands(&t.inserts, t.prepared.as_ref()))
        .unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect();
    take_back(project, track, (true, true), (&[], &[]), true, &kept);
    if let (Some(trim), Some(t)) = (trim, project.track_mut(track)) {
        t.trim_db = trim;
        if let Some(prepared) = &mut t.prepared {
            prepared.trim = None;
        }
    }
    // Nothing left to switch back on.
    if !any(project)
        && let Some(off) = project.express_off.take()
        && off.room
    {
        master_headroom(project, None);
    }
}

/// The parameter of a master effect that gives back the loudness the room took (Strada-Master's
/// loudness, a maximizer's or a limiter's input gain), with its range and default (dB).
fn makeup_param(effect: &str) -> Option<(&'static str, f32, f32, f32)> {
    match effect {
        "mastering" => Some(("loudness", -12.0, 18.0, 4.0)),
        "maximizer" => Some(("gain", 0.0, 24.0, 4.0)),
        "limiter" => Some(("input", 0.0, 24.0, 0.0)),
        _ => None,
    }
}

/// The master effect that gives the room's loudness back: the last one able to, playing and
/// not only monitored, other than the room's own gain.
pub fn master_makeup(project: &Project) -> Option<InsertId> {
    let trim = project.master.headroom.as_ref().map(|h| h.trim);
    project
        .master
        .inserts
        .iter()
        .rev()
        .find(|i| {
            !i.bypass && !i.monitor && Some(i.id) != trim && makeup_param(&i.effect).is_some()
        })
        .map(|i| i.id)
}

/// Keeps `db` of room before the master's processing, or takes it out (`None`): a
/// Strada-Utility first lowers the mix by `db`, and the master's own Strada-Master, maximizer
/// or limiter, when it has one, is raised as much, the loudness heard staying the same.
/// Set again, the same Utility is kept and the effect raised from its own setting; a limiter
/// earlier versions added to give the loudness back is taken out.
pub fn master_headroom(project: &mut Project, db: Option<f32>) {
    let channel = Channel::Master;
    let has = |project: &Project, id: InsertId| project.master.inserts.iter().any(|i| i.id == id);
    let mut kept = project
        .master
        .headroom
        .clone()
        .filter(|h| has(project, h.trim));
    // The effect raised last time gets its own setting back first.
    if let Some(h) = &mut kept
        && let Some(makeup) = h.makeup.take()
        && has(project, makeup)
    {
        let param = project
            .master
            .inserts
            .iter()
            .find(|i| i.id == makeup)
            .and_then(|i| makeup_param(&i.effect));
        match (h.makeup_gain.take(), param) {
            (Some(value), Some((param, ..))) => {
                routing::set_insert_param(project, channel, makeup, param, value)
            }
            _ => routing::remove_insert(project, channel, makeup),
        }
    }
    let Some(db) = db else {
        if let Some(h) = kept {
            routing::remove_insert(project, channel, h.trim);
        }
        project.master.headroom = None;
        return;
    };
    let mut h = match kept {
        Some(h) => h,
        None => {
            let Some(trim) = routing::add_insert_at(project, channel, (None, 0), "utility") else {
                return;
            };
            Headroom {
                trim,
                makeup: None,
                makeup_gain: None,
            }
        }
    };
    routing::set_insert_param(project, channel, h.trim, "gain", -db);
    project.master.headroom = Some(h.clone());
    if let Some(makeup) = master_makeup(project)
        && let Some(insert) = project.master.inserts.iter().find(|i| i.id == makeup)
        && let Some((param, min, max, default)) = makeup_param(&insert.effect)
    {
        let value = insert.params.get(param).copied().unwrap_or(default);
        routing::set_insert_param(
            project,
            channel,
            makeup,
            param,
            (value + db).clamp(min, max),
        );
        h.makeup = Some(makeup);
        h.makeup_gain = Some(value);
        project.master.headroom = Some(h);
    }
}

/// Bypasses what the preparation of `track` did, to compare, or puts it back: the strip's
/// modules it set and its gain, the effects it added, the ride, the send to the space bus,
/// the pan and the console color.
pub fn set_bypassed(project: &mut Project, track: TrackId, on: bool) {
    let channel = Channel::Track(track);
    let Some(done) = project.track(track).and_then(|t| t.prepared.clone()) else {
        return;
    };
    if done.bypassed.is_some() == on || is_space(&done.instrument) {
        return;
    }
    let strip = routing::strip(project, channel).map(|s| (s.id, s.params.clone()));
    let ride = ride_target(project, track);
    let buses = space_buses(project);
    // What the hand changed since stays.
    let hand: Vec<&str> = project
        .track(track)
        .map(|t| hands(&t.inserts, t.prepared.as_ref()))
        .unwrap_or_default();
    let added: Vec<InsertId> = done
        .inserts
        .iter()
        .chain(&done.out_inserts)
        .copied()
        .collect();
    if on {
        let mut b = Bypassed::default();
        if let Some((id, params)) = &strip {
            let mut modules = Vec::new();
            if done.cleaned {
                modules.extend(["filters", "gate"]);
            }
            if done.brought_out {
                modules.extend(["eq", "comp"]);
            }
            for m in modules {
                let value = params.get(m).copied().unwrap_or(0.0);
                if value != 0.0 && !hand.contains(&m) {
                    b.switches.push((m.to_owned(), value));
                    routing::set_insert_param(project, channel, *id, m, 0.0);
                }
            }
        }
        let inserts = project
            .track(track)
            .map(|t| t.inserts.clone())
            .unwrap_or_default();
        b.inserts = added
            .iter()
            .copied()
            .filter(|id| inserts.iter().any(|i| i.id == *id && !i.bypass))
            .collect();
        for &id in &b.inserts {
            routing::set_bypass(project, channel, id, true);
        }
        if let Some(s) = strip_mut(project, track) {
            s.gain_db -= done.strip_gain;
        }
        let Some(t) = project.track_mut(track) else {
            return;
        };
        if let Some(lane) = t
            .automation
            .iter_mut()
            .find(|l| Some(&l.target) == ride.as_ref())
            && lane.enabled
        {
            lane.enabled = false;
            b.ride = true;
        }
        for send in t
            .sends
            .iter_mut()
            .filter(|s| done.space && buses.contains(&s.target) && !s.mute)
        {
            send.mute = true;
            b.send = true;
            b.sends.push(send.target);
        }
        if let Some(pan) = done.pan {
            b.pan = t.pan;
            if !moved(done.wrote_pan, t.pan) {
                t.pan = pan;
            }
        }
        if done.console_set {
            b.console = t.console;
            t.console = done.console;
        }
        if let Some(trim) = done.trim {
            b.trim = t.trim_db;
            if !moved(done.wrote_trim, t.trim_db) {
                t.trim_db = trim;
            }
        }
        if let Some(gain) = done.gain
            && !moved(done.wrote_gain, t.gain_db)
        {
            b.gain = Some(t.gain_db);
            t.gain_db = gain;
        }
        if let Some(prepared) = &mut t.prepared {
            prepared.bypassed = Some(b);
        }
    } else {
        let Some(b) = done.bypassed else {
            return;
        };
        if let Some((id, _)) = strip {
            for (m, value) in &b.switches {
                routing::set_insert_param(project, channel, id, m, *value);
            }
        }
        for &id in &b.inserts {
            routing::set_bypass(project, channel, id, false);
        }
        if let Some(s) = strip_mut(project, track) {
            s.gain_db += done.strip_gain;
        }
        let Some(t) = project.track_mut(track) else {
            return;
        };
        if b.ride
            && let Some(lane) = t
                .automation
                .iter_mut()
                .find(|l| Some(&l.target) == ride.as_ref())
        {
            lane.enabled = true;
        }
        if b.send {
            for send in t.sends.iter_mut().filter(|s| {
                buses.contains(&s.target) && (b.sends.is_empty() || b.sends.contains(&s.target))
            }) {
                send.mute = false;
            }
        }
        // What the hand moved meanwhile stays, and counts as moved from now on.
        let (mut wrote_pan, mut wrote_trim, mut wrote_gain) =
            (done.wrote_pan, done.wrote_trim, done.wrote_gain);
        if let Some(pan) = done.pan {
            back(&mut t.pan, pan, b.pan, &mut wrote_pan);
        }
        if done.console_set && t.console == done.console {
            t.console = b.console;
        }
        if let Some(trim) = done.trim {
            back(&mut t.trim_db, trim, b.trim, &mut wrote_trim);
        }
        if let (Some(first), Some(gain)) = (done.gain, b.gain) {
            back(&mut t.gain_db, first, gain, &mut wrote_gain);
        }
        if let Some(prepared) = &mut t.prepared {
            prepared.bypassed = None;
            prepared.wrote_pan = wrote_pan;
            prepared.wrote_trim = wrote_trim;
            prepared.wrote_gain = wrote_gain;
        }
    }
}

/// Puts back `kept`, the value bypassing replaced with `first`, unless the hand changed it
/// since; `wrote` is the value the preparation wrote.
fn back(now: &mut f32, first: f32, kept: f32, wrote: &mut Option<f32>) {
    if moved(*wrote, kept) {
        return;
    }
    if moved(Some(first), *now) {
        wrote.get_or_insert(kept);
    } else {
        *now = kept;
    }
}

/// The track has an Express Mix of its own (not a space bus).
fn mixed(t: &crate::model::Track) -> bool {
    t.prepared
        .as_ref()
        .is_some_and(|p| (p.cleaned || p.brought_out) && !is_space(&p.instrument))
}

/// There is an Express Mix to switch on or off.
pub fn any(project: &Project) -> bool {
    project.tracks.iter().any(|t| mixed(t))
}

/// The console color the Express Mix set that is still there, with the one there was before.
fn first_console(project: &Project) -> Option<(Console, bool)> {
    let kept = project.extensions.get(SETTINGS)?;
    let read = |k: &str| kept.get(k).filter(|v| !v.is_null()).cloned();
    let set: Console = serde_json::from_value(read("console")?).ok()?;
    let first = serde_json::from_value(read("first_console")?).ok()?;
    (set == project.console).then_some(first)
}

/// Takes the room kept on the master off without removing it, or puts it back; true when it
/// did. The loudness given back for it follows.
fn switch_room(project: &mut Project, on: bool) -> bool {
    let channel = Channel::Master;
    let Some(mut h) = project.master.headroom.clone() else {
        return false;
    };
    let find = |id: InsertId| project.master.inserts.iter().find(|i| i.id == id);
    let Some(trim) = find(h.trim).filter(|i| i.bypass == on) else {
        return false;
    };
    let db = -trim.params.get("gain").copied().unwrap_or(0.0);
    let raised = h.makeup.and_then(find).cloned();
    routing::set_bypass(project, channel, h.trim, !on);
    let Some(insert) = raised else {
        return true;
    };
    match (h.makeup_gain, makeup_param(&insert.effect)) {
        (Some(own), Some((param, min, max, default))) => {
            let now = insert.params.get(param).copied().unwrap_or(default);
            let value = if on {
                h.makeup_gain = Some(now);
                now + db
            } else if moved(Some((own + db).clamp(min, max)), now) {
                now - db
            } else {
                own
            };
            let value = value.clamp(min, max);
            routing::set_insert_param(project, channel, insert.id, param, value);
            project.master.headroom = Some(h);
        }
        _ => routing::set_bypass(project, channel, insert.id, !on),
    }
    true
}

/// Switches the whole Express Mix off, or back on: every track's and group bus's, the
/// project's console color and the room on the master. What the hand changed stays, as do
/// the routing and the tracks bypassed one by one before.
pub fn switch(project: &mut Project, on: bool) {
    let tracks: Vec<TrackId> = project
        .tracks
        .iter()
        .filter(|t| mixed(t))
        .map(|t| t.id)
        .collect();
    if on {
        let Some(off) = project.express_off.take() else {
            return;
        };
        for t in tracks.into_iter().filter(|t| !off.already.contains(t)) {
            set_bypassed(project, t, false);
        }
        if let Some([set, put]) = off.console
            && (project.console, project.console_off) == put
        {
            (project.console, project.console_off) = set;
        }
        if off.room {
            switch_room(project, true);
        }
        return;
    }
    if project.express_off.is_some() || tracks.is_empty() {
        return;
    }
    let mut off = ExpressOff::default();
    for t in tracks {
        let bypassed = project
            .track(t)
            .and_then(|t| t.prepared.as_ref())
            .is_some_and(|p| p.bypassed.is_some());
        if bypassed {
            off.already.push(t);
        } else {
            set_bypassed(project, t, true);
        }
    }
    if let Some(first) = first_console(project) {
        off.console = Some([(project.console, project.console_off), first]);
        (project.console, project.console_off) = first;
    }
    off.room = switch_room(project, false);
    project.express_off = Some(off);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaning() -> Preparation {
        Preparation {
            instrument: "vocal_male".into(),
            clean: true,
            strip: vec![("filters".into(), 1.0), ("hpf".into(), 95.0)],
            strip_gain: 1.5,
            inserts: vec![
                Added {
                    effect: "eq".into(),
                    params: vec![("b1_used".into(), 1.0), ("b1_freq".into(), 3100.0)],
                    gain_db: 0.5,
                    out: false,
                },
                Added {
                    effect: "deesser".into(),
                    params: vec![("frequency".into(), 6000.0)],
                    gain_db: 0.0,
                    out: false,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn preparing_again_replaces_what_was_done() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        prepare(&mut p, t, &cleaning()).unwrap();
        let inserts = &p.track(t).unwrap().inserts;
        let effects: Vec<&str> = inserts.iter().map(|i| i.effect.as_str()).collect();
        assert_eq!(effects, [routing::STRIP, "eq", "deesser"]);
        assert_eq!(inserts[0].params["hpf"], 95.0);
        assert_eq!(inserts[0].gain_db, 1.5, "kept once, not twice");
        assert_eq!(inserts[1].params["b1_freq"], 3100.0);
        assert_eq!(inserts[1].gain_db, 0.5);
        let done = p.track(t).unwrap().prepared.clone().unwrap();
        assert!(done.cleaned && !done.brought_out);
        assert_eq!(done.inserts, [inserts[1].id, inserts[2].id]);
    }

    #[test]
    fn preparing_again_with_the_same_effects_keeps_them_in_place() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        let before: Vec<_> = p.track(t).unwrap().inserts.iter().map(|i| i.id).collect();
        let mut again = cleaning();
        again.inserts[0].params = vec![("b2_used".into(), 1.0), ("b2_freq".into(), 500.0)];
        prepare(&mut p, t, &again).unwrap();
        let inserts = &p.track(t).unwrap().inserts;
        let after: Vec<_> = inserts.iter().map(|i| i.id).collect();
        assert_eq!(before, after, "nothing is rebuilt");
        assert_eq!(inserts[1].params["b1_used"], 0.0, "the band left is off");
        assert_eq!(inserts[1].params["b2_freq"], 500.0);
    }

    #[test]
    fn an_effect_no_longer_wanted_is_held_without_action_while_the_preparation_is_heard() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        let ids: Vec<_> = p.track(t).unwrap().inserts.iter().map(|i| i.id).collect();
        let mut heard = cleaning();
        heard.inserts.truncate(1);
        heard.hold = true;
        prepare(&mut p, t, &heard).unwrap();
        let inserts = &p.track(t).unwrap().inserts;
        assert_eq!(inserts.iter().map(|i| i.id).collect::<Vec<_>>(), ids);
        assert_eq!(inserts[2].params["range"], 0.0, "the de-esser does nothing");
        heard.hold = false;
        prepare(&mut p, t, &heard).unwrap();
        let inserts = &p.track(t).unwrap().inserts;
        assert_eq!(inserts.len(), 2, "written for good, it goes");
        assert_eq!(inserts[1].id, ids[1], "the equalizer stays in place");
    }

    #[test]
    fn bringing_out_keeps_the_cleaning_and_removing_takes_both_back() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        let out = Preparation {
            instrument: "vocal_male".into(),
            bring_out: true,
            strip: vec![("eq".into(), 1.0), ("hmf_gain".into(), 2.0)],
            strip_gain: -2.0,
            ride: vec![(0, 0.0), (48_000, 3.0)],
            ..Default::default()
        };
        prepare(&mut p, t, &out).unwrap();
        let track = p.track(t).unwrap();
        assert_eq!(track.inserts.len(), 3, "the cleaning's effects stay");
        assert_eq!(track.inserts[0].gain_db, -2.0, "the level measured last");
        assert_eq!(track.automation.len(), 1);
        let done = track.prepared.clone().unwrap();
        assert!(done.cleaned && done.brought_out);
        unprepare(&mut p, t);
        let track = p.track(t).unwrap();
        assert_eq!(track.inserts.len(), 1, "only the strip is left");
        let strip = &track.inserts[0];
        assert_eq!(
            (
                strip.params["filters"],
                strip.params["eq"],
                strip.params["hmf_gain"]
            ),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(strip.gain_db, 0.0);
        assert!(track.automation.is_empty());
        assert!(track.prepared.is_none());
    }

    fn bringing_out(p: &mut Project) -> Preparation {
        let bus = ensure_space_bus(p, SPACE, "Space", ("reverb", &[("decay", 1.5)]));
        Preparation {
            instrument: "snare".into(),
            bring_out: true,
            strip: vec![("eq".into(), 1.0), ("hmf_gain".into(), 2.0)],
            strip_gain: -1.0,
            inserts: vec![Added {
                effect: "transient".into(),
                params: vec![("attack".into(), 25.0)],
                gain_db: 0.0,
                out: true,
            }],
            ride: vec![(0, 0.0), (48_000, 3.0)],
            pan: Some(0.3),
            console: Some(Console {
                model: crate::console::ConsoleModel::Discrete,
                amount: 50.0,
            }),
            space: Some((bus, -15.0)),
            ..Default::default()
        }
    }

    #[test]
    fn bringing_out_again_updates_the_pan_the_console_and_the_send_without_adding_any() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Snare");
        p.track_mut(t).unwrap().pan = -0.1;
        prepare(&mut p, t, &cleaning()).unwrap();
        let out = bringing_out(&mut p);
        prepare(&mut p, t, &out).unwrap();
        let mut again = out.clone();
        again.pan = Some(0.2);
        prepare(&mut p, t, &again).unwrap();
        let track = p.track(t).unwrap();
        let effects: Vec<&str> = track.inserts.iter().map(|i| i.effect.as_str()).collect();
        assert_eq!(effects, [routing::STRIP, "eq", "deesser", "transient"]);
        assert_eq!(track.pan, 0.2);
        assert_eq!(track.sends.len(), 1, "one send to the space bus");
        assert_eq!(track.sends[0].gain_db, -15.0);
        let done = track.prepared.clone().unwrap();
        assert_eq!(
            (done.pan, done.console, done.console_set),
            (Some(-0.1), None, true)
        );
        unprepare(&mut p, t);
        tidy_space(&mut p);
        let track = p.track(t).unwrap();
        assert_eq!(
            (track.pan, track.console, track.sends.len()),
            (-0.1, None, 0)
        );
        assert_eq!(track.inserts.len(), 1);
        assert_eq!(space_bus(&p, SPACE), None, "the empty space bus is gone");
    }

    #[test]
    fn grouped_tracks_go_into_their_buses_in_the_order_asked_where_the_first_was() {
        let mut p = Project::new("t", 48_000);
        let intro = p.add_track("Intro");
        let vox = p.add_track("Vox");
        let kick = p.add_track("Kick");
        let gtr = p.add_track("Gtr");
        let snare = p.add_track("Snare");
        let gtr2 = p.add_track("Gtr 2");
        let groups = [
            Group {
                family: "drums".into(),
                name: "Drums".into(),
                tracks: vec![kick, snare],
            },
            Group {
                family: "electric_guitar".into(),
                name: "Guitars".into(),
                tracks: vec![gtr, gtr2],
            },
        ];
        let buses = make_groups(&mut p, &groups);
        let order: Vec<TrackId> = p.tracks.iter().map(|t| t.id).collect();
        assert_eq!(
            order,
            [intro, vox, buses[0], kick, snare, buses[1], gtr, gtr2],
            "where the first grouped track was, after the tracks before it"
        );
        assert_eq!(p.track(snare).unwrap().parent, Some(buses[0]));
        assert_eq!(p.track(gtr2).unwrap().parent, Some(buses[1]));
        let bus = p.track(buses[0]).unwrap();
        assert_eq!(bus.kind, TrackKind::Bus);
        assert_eq!(bus.prepared.as_ref().unwrap().instrument, "drums");
    }

    #[test]
    fn tracks_put_in_order_leave_the_others_in_place() {
        let mut p = Project::new("t", 48_000);
        let bass = p.add_track("Bass");
        let midi = p.add_track("Midi");
        let kick = p.add_track("Kick");
        let snare = p.add_track("Snare");
        let vox = p.add_track("Vox");
        let groups = [Group {
            family: "drums".into(),
            name: "Drums".into(),
            tracks: vec![kick, snare],
        }];
        let bus = make_groups(&mut p, &groups)[0];
        let ids = |p: &Project| p.tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&p), [bass, midi, bus, kick, snare, vox]);
        order_tracks(&mut p, &[vox, bus, kick, snare, bass]);
        assert_eq!(ids(&p), [vox, midi, bus, kick, snare, bass]);
        assert_eq!(p.track(kick).unwrap().parent, Some(bus));
    }

    #[test]
    fn the_input_gain_set_comes_back_as_it_was() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Snare");
        p.track_mut(t).unwrap().trim_db = -2.0;
        let mut staged = cleaning();
        staged.trim = Some(6.0);
        prepare(&mut p, t, &staged).unwrap();
        prepare(&mut p, t, &staged).unwrap();
        assert_eq!(p.track(t).unwrap().trim_db, 6.0);
        set_bypassed(&mut p, t, true);
        assert_eq!(p.track(t).unwrap().trim_db, -2.0, "bypassed, as it was");
        set_bypassed(&mut p, t, false);
        assert_eq!(p.track(t).unwrap().trim_db, 6.0);
        unprepare(&mut p, t);
        assert_eq!(
            p.track(t).unwrap().trim_db,
            -2.0,
            "the first one, not the one before"
        );
    }

    #[test]
    fn a_bypassed_preparation_is_heard_as_before_and_comes_back_whole() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Snare");
        prepare(&mut p, t, &cleaning()).unwrap();
        let out = bringing_out(&mut p);
        prepare(&mut p, t, &out).unwrap();
        let prepared = p.track(t).unwrap().clone();
        set_bypassed(&mut p, t, true);
        let track = p.track(t).unwrap();
        let strip = &track.inserts[0];
        assert_eq!((strip.params["filters"], strip.params["eq"]), (0.0, 0.0));
        assert_eq!(strip.gain_db, 0.0);
        assert!(track.inserts[1..].iter().all(|i| i.bypass));
        assert!(track.sends[0].mute);
        assert!(!track.automation[0].enabled);
        assert_eq!((track.pan, track.console), (0.0, None));
        set_bypassed(&mut p, t, false);
        assert_eq!(p.track(t).unwrap(), &prepared);
        set_bypassed(&mut p, t, true);
        prepare(&mut p, t, &out).unwrap();
        let track = p.track(t).unwrap();
        assert!(track.prepared.as_ref().unwrap().bypassed.is_none());
        assert!(
            track.inserts.iter().all(|i| !i.bypass),
            "preparing again turns it back on"
        );
    }

    /// A track whose channel strip was set by hand: its EQ on, a boost in the lows.
    fn hand_set() -> (Project, TrackId) {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Bass");
        let channel = Channel::Track(t);
        let strip = routing::ensure_strip(&mut p, channel, false).unwrap();
        routing::set_insert_param(&mut p, channel, strip, "eq", 1.0);
        routing::set_insert_param(&mut p, channel, strip, "low_gain", 5.0);
        (p, t)
    }

    #[test]
    fn a_module_set_by_hand_is_left_alone_and_survives_the_removal() {
        let (mut p, t) = hand_set();
        let track = p.track(t).unwrap();
        assert_eq!(hands(&track.inserts, track.prepared.as_ref()), ["eq"]);
        let asked = Preparation {
            instrument: "bass".into(),
            clean: true,
            bring_out: true,
            strip: vec![
                ("filters".into(), 1.0),
                ("hpf".into(), 30.0),
                ("eq".into(), 1.0),
                ("low_gain".into(), -2.0),
                ("comp".into(), 1.0),
            ],
            hands: vec!["eq".into()],
            ..Default::default()
        };
        prepare(&mut p, t, &asked).unwrap();
        let strip = routing::strip(&p, Channel::Track(t)).unwrap();
        assert_eq!(strip.params["low_gain"], 5.0, "the hand's EQ is kept");
        assert_eq!((strip.params["hpf"], strip.params["comp"]), (30.0, 1.0));
        // Bypassed, the hand's module stays on; removed, it is still there.
        set_bypassed(&mut p, t, true);
        let strip = routing::strip(&p, Channel::Track(t)).unwrap();
        assert_eq!((strip.params["eq"], strip.params["comp"]), (1.0, 0.0));
        unprepare(&mut p, t);
        let strip = routing::strip(&p, Channel::Track(t)).unwrap();
        assert_eq!((strip.params["eq"], strip.params["low_gain"]), (1.0, 5.0));
        assert_eq!(
            strip.params["comp"], 0.0,
            "what the preparation set is gone"
        );
    }

    #[test]
    fn an_effect_it_added_and_the_hand_changed_stays_as_it_is_when_mixed_again() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        let eq = p.track(t).unwrap().inserts[1].id;
        routing::set_insert_param(&mut p, Channel::Track(t), eq, "b1_freq", 2800.0);
        let track = p.track(t).unwrap();
        let found = hands(&track.inserts, track.prepared.as_ref());
        assert_eq!(found, ["cuts"]);
        let mut again = cleaning();
        again.inserts[0].params = vec![("b1_used".into(), 1.0), ("b1_freq".into(), 4000.0)];
        again.hands = found.iter().map(|h| (*h).to_owned()).collect();
        prepare(&mut p, t, &again).unwrap();
        let track = p.track(t).unwrap();
        let effects: Vec<&str> = track.inserts.iter().map(|i| i.effect.as_str()).collect();
        assert_eq!(effects, [routing::STRIP, "eq", "deesser"], "no second EQ");
        assert_eq!(track.inserts[1].params["b1_freq"], 2800.0);
        let done = track.prepared.as_ref().unwrap();
        assert!(done.inserts.contains(&eq), "still part of the Express Mix");
        assert_eq!(hands(&track.inserts, Some(done)), ["cuts"]);
    }

    #[test]
    fn what_the_hand_changes_after_a_preparation_is_told_apart() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Lead vox");
        prepare(&mut p, t, &cleaning()).unwrap();
        let track = p.track(t).unwrap();
        assert!(
            hands(&track.inserts, track.prepared.as_ref()).is_empty(),
            "as the preparation wrote it"
        );
        let strip = routing::strip(&p, Channel::Track(t)).unwrap().id;
        routing::set_insert_param(&mut p, Channel::Track(t), strip, "hpf", 140.0);
        let track = p.track(t).unwrap();
        assert_eq!(hands(&track.inserts, track.prepared.as_ref()), ["filters"]);
        // Removing the preparation leaves the filters the hand moved.
        unprepare(&mut p, t);
        let strip = routing::strip(&p, Channel::Track(t)).unwrap();
        assert_eq!((strip.params["filters"], strip.params["hpf"]), (1.0, 140.0));
    }

    #[test]
    fn a_fader_moved_by_hand_after_the_balance_stays_when_it_is_bypassed_or_removed() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Keys");
        let placed = Preparation {
            instrument: "keys".into(),
            bring_out: true,
            gain: Some(-6.5),
            pan: Some(0.4),
            ..Default::default()
        };
        prepare(&mut p, t, &placed).unwrap();
        p.track_mut(t).unwrap().gain_db = -4.0;
        for on in [true, false] {
            set_bypassed(&mut p, t, on);
            let track = p.track(t).unwrap();
            assert_eq!(track.gain_db, -4.0, "the hand's fader");
            assert_eq!(track.pan, if on { 0.0 } else { 0.4 });
        }
        unprepare(&mut p, t);
        let track = p.track(t).unwrap();
        assert_eq!((track.gain_db, track.pan), (-4.0, 0.0));
    }

    /// Keys and drums mixed, the drums bypassed on their own, a console color and room on the
    /// master, where a limiter gives it back.
    fn whole() -> (Project, TrackId, TrackId, InsertId) {
        let mut p = Project::new("t", 48_000);
        let limiter = routing::add_insert(&mut p, Channel::Master, "limiter", Default::default());
        let placed = Preparation {
            instrument: "keys".into(),
            bring_out: true,
            gain: Some(-6.5),
            pan: Some(0.4),
            ..Default::default()
        };
        let (keys, drums) = (p.add_track("Keys"), p.add_track("Drums"));
        prepare(&mut p, keys, &placed).unwrap();
        prepare(&mut p, drums, &placed).unwrap();
        set_bypassed(&mut p, drums, true);
        p.console.amount = 25.0;
        p.extensions.insert(
            SETTINGS.to_owned(),
            serde_json::json!({
                "console": p.console,
                "first_console": (Console { amount: 10.0, ..p.console }, true),
            }),
        );
        master_headroom(&mut p, Some(5.0));
        (p, keys, drums, limiter.unwrap())
    }

    fn limiter_input(p: &Project, limiter: InsertId) -> f32 {
        let found = p.master.inserts.iter().find(|i| i.id == limiter).unwrap();
        found.params.get("input").copied().unwrap_or(0.0)
    }

    #[test]
    fn the_whole_express_mix_switches_off_and_back_on() {
        let (mut p, keys, drums, limiter) = whole();
        let on = p.clone();
        switch(&mut p, false);
        assert_eq!(p.track(keys).unwrap().gain_db, 0.0);
        assert_eq!((p.console.amount, p.console_off), (10.0, true));
        assert_eq!(limiter_input(&p, limiter), 0.0);
        let trim = p.master.headroom.as_ref().unwrap().trim;
        let room = p.master.inserts.iter().find(|i| i.id == trim).unwrap();
        assert!(room.bypass);
        let saved: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(saved.express_off, p.express_off, "kept with the project");
        let off = p.clone();
        switch(&mut p, false);
        assert_eq!(p, off, "off already");
        switch(&mut p, true);
        assert_eq!(p, on);
        let drums = p.track(drums).unwrap().prepared.as_ref().unwrap();
        assert!(drums.bypassed.is_some(), "bypassed on its own before");
    }

    #[test]
    fn what_the_hand_moves_while_the_express_mix_is_off_stays() {
        let (mut p, keys, _, limiter) = whole();
        switch(&mut p, false);
        p.track_mut(keys).unwrap().gain_db = -2.0;
        p.console.amount = 40.0;
        routing::set_insert_param(&mut p, Channel::Master, limiter, "input", 1.0);
        switch(&mut p, true);
        let track = p.track(keys).unwrap();
        assert_eq!((track.gain_db, track.pan), (-2.0, 0.4));
        assert_eq!(p.console.amount, 40.0);
        assert_eq!(limiter_input(&p, limiter), 6.0, "from its new setting");
        switch(&mut p, false);
        assert_eq!(p.track(keys).unwrap().gain_db, -2.0, "still the hand's");
        assert_eq!(limiter_input(&p, limiter), 1.0);
    }

    #[test]
    fn removing_an_express_mix_switched_off_leaves_nothing_to_switch() {
        let (mut p, keys, drums, limiter) = whole();
        switch(&mut p, false);
        unprepare(&mut p, keys);
        assert!(p.express_off.is_some(), "the drums still have theirs");
        unprepare(&mut p, drums);
        assert!(p.express_off.is_none() && p.master.headroom.is_none());
        assert_eq!(p.master.inserts.len(), 1, "the limiter alone");
        assert_eq!(limiter_input(&p, limiter), 0.0);
    }

    #[test]
    fn the_balance_sets_the_fader_and_gives_it_back() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Keys");
        p.track_mut(t).unwrap().gain_db = -1.0;
        let placed = Preparation {
            instrument: "keys".into(),
            bring_out: true,
            gain: Some(-6.5),
            ..Default::default()
        };
        prepare(&mut p, t, &placed).unwrap();
        let track = p.track(t).unwrap();
        assert_eq!(track.gain_db, -6.5);
        assert!(
            track.inserts.is_empty(),
            "a place in the mix asks for no channel strip"
        );
        // Set again, the first fader is still the one to come back to.
        prepare(
            &mut p,
            t,
            &Preparation {
                gain: Some(-3.0),
                ..placed.clone()
            },
        )
        .unwrap();
        assert_eq!(p.track(t).unwrap().gain_db, -3.0);
        set_bypassed(&mut p, t, true);
        assert_eq!(p.track(t).unwrap().gain_db, -1.0);
        set_bypassed(&mut p, t, false);
        assert_eq!(p.track(t).unwrap().gain_db, -3.0);
        // Without the balance, the fader is as it was; removed too.
        prepare(
            &mut p,
            t,
            &Preparation {
                gain: None,
                ..placed
            },
        )
        .unwrap();
        assert_eq!(p.track(t).unwrap().gain_db, -1.0);
        unprepare(&mut p, t);
        assert_eq!(p.track(t).unwrap().gain_db, -1.0);
    }

    #[test]
    fn each_space_has_its_bus_and_the_unused_ones_go() {
        let mut p = Project::new("t", 48_000);
        let (vox, toms) = (p.add_track("Vox"), p.add_track("Toms"));
        let plate = ensure_space_bus(
            &mut p,
            SPACES[1],
            "Space · Plate",
            ("reverb", &[("decay", 1.4)]),
        );
        let room = ensure_space_bus(
            &mut p,
            SPACES[0],
            "Space · Room",
            ("reverb", &[("decay", 0.6)]),
        );
        assert_ne!(plate, room);
        assert_eq!(
            ensure_space_bus(&mut p, SPACES[1], "again", ("reverb", &[("decay", 9.0)])),
            plate,
            "the one already there, as it is"
        );
        let reverb = &p.track(plate).unwrap().inserts[0];
        assert_eq!(reverb.params["decay"], 1.4);
        for (track, bus) in [(vox, plate), (toms, room)] {
            let sent = Preparation {
                bring_out: true,
                space: Some((bus, -12.0)),
                ..Default::default()
            };
            prepare(&mut p, track, &sent).unwrap();
        }
        assert_eq!(space_buses(&p).len(), 2);
        assert!(is_space(SPACE) && is_space("space_room") && !is_space("vocal_male"));
        // The toms no longer send: their room goes, the plate stays.
        unprepare(&mut p, toms);
        tidy_space(&mut p);
        assert_eq!(space_buses(&p), [plate]);
        assert_eq!(space_bus(&p, SPACES[0]), None);
    }

    #[test]
    fn without_effects_on_the_master_the_room_only_lowers_the_mix() {
        let mut p = Project::new("t", 48_000);
        master_headroom(&mut p, Some(4.0));
        let gains = |p: &Project| -> Vec<f32> {
            p.master.inserts.iter().map(|i| i.params["gain"]).collect()
        };
        assert_eq!(gains(&p), [-4.0]);
        master_headroom(&mut p, Some(15.0));
        assert_eq!(gains(&p), [-15.0]);
        master_headroom(&mut p, None);
        assert!(p.master.inserts.is_empty());
    }

    #[test]
    fn the_master_s_own_limiter_gives_the_room_back() {
        let mut p = Project::new("t", 48_000);
        let params = [("loudness".to_owned(), 3.0)].into_iter().collect();
        let master = routing::add_insert(&mut p, Channel::Master, "mastering", params).unwrap();
        let loudness = |p: &Project| {
            p.master
                .inserts
                .iter()
                .find(|i| i.id == master)
                .unwrap()
                .params["loudness"]
        };
        master_headroom(&mut p, Some(4.0));
        assert_eq!(p.master.inserts[0].params["gain"], -4.0);
        assert_eq!(loudness(&p), 7.0);
        // Set again, raised from its own setting, not from the last one.
        master_headroom(&mut p, Some(2.0));
        assert_eq!(loudness(&p), 5.0);
        master_headroom(&mut p, None);
        assert_eq!(loudness(&p), 3.0);
        assert_eq!(p.master.inserts.len(), 1);
    }

    #[test]
    fn the_limiter_of_earlier_versions_goes_when_the_room_is_set_again() {
        let mut p = Project::new("t", 48_000);
        let trim =
            routing::add_insert(&mut p, Channel::Master, "utility", Default::default()).unwrap();
        let makeup =
            routing::add_insert(&mut p, Channel::Master, "maximizer", Default::default()).unwrap();
        p.master.headroom = Some(Headroom {
            trim,
            makeup: Some(makeup),
            makeup_gain: None,
        });
        master_headroom(&mut p, Some(3.0));
        let effects: Vec<&str> = p.master.inserts.iter().map(|i| i.effect.as_str()).collect();
        assert_eq!(effects, ["utility"]);
        assert_eq!(p.master.inserts[0].params["gain"], -3.0);
    }

    #[test]
    fn console_amounts_of_older_projects_keep_their_push() {
        use crate::console::{Console, ConsoleModel};
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Vox");
        p.console = Console {
            model: ConsoleModel::Iron,
            amount: 100.0,
        };
        p.track_mut(t).unwrap().console = Some(Console {
            model: ConsoleModel::Velvet,
            amount: 50.0,
        });
        crate::legacy::rescale_console_amounts(&mut p);
        // 100 % was the console run hot, 50 % the console as measured: now 50 % and 25 %.
        assert_eq!(p.console.amount, 50.0);
        assert_eq!(p.track(t).unwrap().console.unwrap().amount, 25.0);
    }
}
