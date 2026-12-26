//! Templates: a project, or some of its tracks, kept without what was recorded, to start others.

use std::collections::HashMap;
use std::sync::Arc;

use crate::model::{Project, Track, TrackId};
use crate::tempo::TempoMap;

/// Where a template of tracks notes, among the project's extensions, which tracks it adds. The
/// others are the buses they use.
const TRACKS: &str = "template-tracks";

/// The settings of a project, without its recordings, its MIDI, or its automation.
pub fn of_project(source: &Project) -> Project {
    let mut p = source.clone();
    for track in &mut p.tracks {
        empty(Arc::make_mut(track));
    }
    p.sources.clear();
    p.master.automation.clear();
    let first = p.tempo.signature_at_beat(0.0);
    p.tempo = TempoMap::constant(p.tempo.bpm_at_beat(0.0), first.numerator, first.denominator);
    p.loop_range = None;
    p.punch_range = None;
    p.markers.clear();
    p.snapshots.clear();
    p.reference = None;
    p
}

fn empty(track: &mut Track) {
    track.clips.clear();
    track.alternates.clear();
    track.takes.clear();
    track.automation.clear();
    track.playlist = "Main".to_owned();
    track.show_automation = false;
    track.show_takes = false;
    track.frozen = None;
    track.solo = false;
}

/// The tracks `ids` (with what buses among them hold), and the buses and VCAs they use.
pub fn of_tracks(source: &Project, ids: &[TrackId]) -> Project {
    let mut own: Vec<TrackId> = Vec::new();
    for &id in ids {
        for inside in crate::routing::subtree(source, id) {
            let outputs = crate::routing::all_output_strips(source, inside);
            for track in std::iter::once(inside).chain(outputs) {
                if source.track(track).is_some() && !own.contains(&track) {
                    own.push(track);
                }
            }
        }
    }
    let mut kept = own.clone();
    let mut next = 0;
    while let Some(track) = kept.get(next).and_then(|&id| source.track(id)) {
        for used in used_by(track) {
            if source.track(used).is_some() && !kept.contains(&used) {
                kept.push(used);
            }
        }
        next += 1;
    }
    let mut p = of_project(source);
    p.tracks.retain(|t| kept.contains(&t.id));
    for track in &mut p.tracks {
        Arc::make_mut(track).prepared = None;
    }
    p.groups.retain_mut(|g| {
        g.tracks.retain(|t| own.contains(t));
        g.tracks.len() > 1
    });
    p.master.inserts.clear();
    p.master.headroom = None;
    p.express_off = None;
    p.midi_map.clear();
    p.extensions.clear();
    own.sort_by_key(|id| p.tracks.iter().position(|t| t.id == *id));
    p.extensions
        .insert(TRACKS.to_owned(), serde_json::json!(own));
    p
}

fn used_by(track: &Track) -> impl Iterator<Item = TrackId> + '_ {
    (track.parent.into_iter())
        .chain(track.vca)
        .chain(track.sends.iter().map(|s| s.target))
}

/// The tracks a template of tracks adds, in their order; all of them in a project's template.
pub fn own_tracks(template: &Project) -> Vec<TrackId> {
    template
        .extensions
        .get(TRACKS)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(|| template.tracks.iter().map(|t| t.id).collect())
}

/// Adds the tracks of a template beside a track (after it when true), else at the end. The
/// buses and VCAs they use are those of the project with the same names, else added too.
/// Returns the tracks added, without these buses.
pub fn add_tracks(
    project: &mut Project,
    template: &Project,
    at: Option<(TrackId, bool)>,
) -> Vec<TrackId> {
    let own = own_tracks(template);
    let mut ids: HashMap<TrackId, TrackId> = HashMap::new();
    let mut added: Vec<TrackId> = Vec::new();
    for &id in own.iter().filter(|&&id| template.track(id).is_some()) {
        ids.insert(id, project.new_track_id());
        added.push(id);
    }
    let mut next = 0;
    while let Some(track) = added.get(next).and_then(|&id| template.track(id)) {
        for used in used_by(track) {
            let Some(wanted) = template.track(used).filter(|_| !ids.contains_key(&used)) else {
                continue;
            };
            let name = wanted.name.trim().to_lowercase();
            let same = (project.tracks.iter())
                .filter(|t| t.kind == wanted.kind && t.name.trim().to_lowercase() == name)
                // Two buses of one name in the template stay two.
                .find(|t| !ids.values().any(|&taken| taken == t.id));
            match same.map(|t| t.id) {
                Some(there) => {
                    ids.insert(used, there);
                }
                None => {
                    ids.insert(used, project.new_track_id());
                    added.push(used);
                }
            }
        }
        next += 1;
    }
    let place = at.and_then(|(target, after)| {
        let inside = crate::routing::subtree(project, target);
        let mut places = (project.tracks.iter().enumerate())
            .filter(|(_, t)| inside.contains(&t.id))
            .map(|(i, _)| i);
        if after {
            places.next_back().map(|i| i + 1)
        } else {
            places.next()
        }
    });
    let mut place = place.unwrap_or(project.tracks.len());
    let mut renewed = HashMap::new();
    for id in &added {
        let Some(mut track) = template.track(*id).cloned() else {
            continue;
        };
        track.id = ids[id];
        track.parent = track.parent.and_then(|t| ids.get(&t).copied());
        track.vca = track.vca.and_then(|t| ids.get(&t).copied());
        track.printed_from = track.printed_from.and_then(|t| ids.get(&t).copied());
        track.sends.retain_mut(|s| match ids.get(&s.target) {
            Some(&target) => {
                s.target = target;
                true
            }
            None => false,
        });
        for insert in &mut track.inserts {
            let ids_of = |i: &crate::Insert| -> Vec<crate::InsertId> {
                let list = std::slice::from_ref(i);
                crate::routing::flatten(list).iter().map(|i| i.id).collect()
            };
            let old = ids_of(insert);
            crate::routing::renew_ids(project, insert, &mut track.automation);
            renewed.extend(old.into_iter().zip(ids_of(insert)));
            insert.for_each_mut(&mut |i| {
                i.monitor = false;
                i.sidechain = i.sidechain.and_then(|t| ids.get(&t).copied());
            });
        }
        // The buses added for them go last.
        if own.contains(id) {
            project.tracks.insert(place, Arc::new(track));
            place += 1;
        } else {
            project.tracks.push(Arc::new(track));
        }
    }
    // The outputs of the plugins added, on the strips added with them.
    for id in added.iter().map(|id| ids[id]) {
        if let Some(track) = project.track_mut(id)
            && let Some(output) = track.plugin_output
        {
            track.plugin_output = renewed
                .get(&output.insert)
                .map(|&insert| crate::PluginOutput { insert, ..output });
        }
    }
    for group in &template.groups {
        let mut group = group.clone();
        group.tracks = group
            .tracks
            .iter()
            .filter(|t| own.contains(t))
            .filter_map(|t| ids.get(t).copied())
            .collect();
        if group.tracks.len() > 1 {
            project.groups.push(group);
        }
    }
    crate::routing::normalize_order(project);
    own.iter().filter_map(|id| ids.get(id).copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{self, Channel};

    /// Two voices on a "Vocals" bus, sending to "Reverb", the second ducked by a "Kick".
    fn song() -> (Project, [TrackId; 5]) {
        let mut p = Project::new("Song", 44_100);
        let kick = p.add_track("Kick");
        let lead = p.add_track("Lead");
        let double = p.add_track("Double");
        let vocals = routing::add_bus(&mut p, "Vocals");
        let reverb = routing::add_bus(&mut p, "Reverb");
        routing::add_insert(&mut p, Channel::Track(reverb), "reverb", Default::default());
        for t in [lead, double] {
            p.track_mut(t).unwrap().parent = Some(vocals);
            routing::add_send(&mut p, t, reverb).unwrap();
        }
        routing::add_insert(
            &mut p,
            Channel::Track(double),
            "compressor",
            Default::default(),
        );
        let t = p.track_mut(double).unwrap();
        t.inserts[0].sidechain = Some(kick);
        t.input = 3;
        t.solo = true;
        p.markers.push(crate::model::Marker {
            id: crate::model::MarkerId(900),
            position: 10,
            name: "Verse".into(),
        });
        routing::normalize_order(&mut p);
        p.loop_range = Some((0, 100));
        p.tempo = TempoMap::constant(97.0, 3, 4);
        (p, [kick, lead, double, vocals, reverb])
    }

    #[test]
    fn a_project_template_keeps_settings_and_no_recording() {
        let (mut p, [kick, _, double, ..]) = song();
        let source = p.add_source(crate::model::Source {
            path: "kick.wav".into(),
            channels: 1,
            sample_rate: 44_100,
            frames: 1000,
        });
        p.add_clip(kick, source, 0).unwrap();
        let t = of_project(&p);
        assert!(t.sources.is_empty() && t.markers.is_empty() && t.loop_range.is_none());
        assert!(t.tracks.iter().all(|t| t.clips.is_empty() && !t.solo));
        assert_eq!(t.tracks.len(), 5);
        assert_eq!((t.sample_rate, t.tempo.bpm_at_beat(0.0)), (44_100, 97.0));
        let d = t.track(double).unwrap();
        assert_eq!((d.input, d.sends.len(), d.inserts.len()), (3, 1, 1));
    }

    #[test]
    fn a_track_template_brings_the_buses_it_uses_into_a_project_without_them() {
        let (p, [_, lead, double, ..]) = song();
        let template = of_tracks(&p, &[double, lead]);
        assert_eq!(own_tracks(&template), [lead, double]);
        let mut other = Project::new("Other", 48_000);
        let first = other.add_track("Guitar");
        other.add_track("Bass");
        let new = add_tracks(&mut other, &template, Some((first, true)));
        let names: Vec<&str> = other.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            ["Guitar", "Bass", "Vocals", "Lead", "Double", "Reverb"]
        );
        let find = |name: &str| other.tracks.iter().find(|t| t.name == name).unwrap();
        let d = other.track(new[1]).unwrap();
        assert_eq!(d.parent, Some(find("Vocals").id));
        assert_eq!(d.sends[0].target, find("Reverb").id);
        assert_eq!(
            d.inserts[0].sidechain, None,
            "the kick is not in the template"
        );
        assert_eq!(find("Reverb").inserts.len(), 1);
        let mut ids: Vec<u64> = other.tracks.iter().map(|t| t.id.0).collect();
        ids.extend(
            other
                .tracks
                .iter()
                .flat_map(|t| t.inserts.iter().map(|i| i.id.0)),
        );
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "every id is new");
    }

    #[test]
    fn a_track_template_uses_the_buses_of_the_same_name() {
        let (p, [_, lead, ..]) = song();
        let template = of_tracks(&p, &[lead]);
        let mut other = Project::new("Other", 48_000);
        let reverb = routing::add_bus(&mut other, "reverb");
        let new = add_tracks(&mut other, &template, None);
        assert_eq!(other.track(new[0]).unwrap().sends[0].target, reverb);
        assert_eq!(other.tracks.len(), 3, "the lead and its bus");
        // Again: a second lead on the same buses.
        add_tracks(&mut other, &template, None);
        assert_eq!(other.tracks.len(), 4);
    }

    #[test]
    fn an_instrument_comes_with_the_strips_of_its_outputs() {
        let (mut p, [kick, ..]) = song();
        let drums = routing::add_insert(
            &mut p,
            Channel::Track(kick),
            "clap:drums",
            Default::default(),
        )
        .unwrap();
        let output = crate::PluginOutput {
            insert: drums,
            channel: 2,
            stereo: true,
        };
        routing::add_output(&mut p, kick, output, "Hats").unwrap();
        let template = of_tracks(&p, &[kick]);
        let mut other = Project::new("Other", 48_000);
        for _ in 0..2 {
            let new = add_tracks(&mut other, &template, None);
            assert_eq!(new.len(), 2);
            assert_eq!(routing::output_strips(&other, new[0]), [new[1]]);
        }
    }

    #[test]
    fn two_buses_of_one_name_stay_two() {
        let (mut p, [_, lead, ..]) = song();
        let second = routing::add_bus(&mut p, "Reverb");
        routing::add_send(&mut p, lead, second).unwrap();
        let template = of_tracks(&p, &[lead]);
        let mut other = Project::new("Other", 48_000);
        let there = routing::add_bus(&mut other, "Reverb");
        let new = add_tracks(&mut other, &template, None);
        let sends = &other.track(new[0]).unwrap().sends;
        assert_eq!(sends.len(), 2);
        assert!(sends[0].target == there && sends[1].target != there);
        let count = other.tracks.len();
        add_tracks(&mut other, &template, None);
        assert_eq!(other.tracks.len(), count + 1, "both are used again");
    }

    #[test]
    fn a_bus_template_comes_with_its_tracks_and_groups() {
        let (mut p, [kick, lead, double, vocals, _]) = song();
        let mut group = crate::groups::TrackGroup::new("Voices", [1, 2, 3]);
        group.tracks = vec![kick, lead, double];
        p.groups.push(group);
        let template = of_tracks(&p, &[vocals]);
        let mut other = Project::new("Other", 48_000);
        let new = add_tracks(&mut other, &template, None);
        assert_eq!(new.len(), 3);
        assert_eq!(other.groups[0].tracks, [new[1], new[2]]);
    }
}
