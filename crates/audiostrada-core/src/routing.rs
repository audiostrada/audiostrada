//! Signal routing between tracks (folders, sends, VCAs), insert chains and the editor order.
//!
//! Like Reaper, any audio track can act as a bus: its input sums its clips, its children and
//! the sends it receives. Operations refuse anything that would create a feedback loop.

use std::collections::{BTreeMap, HashSet};

use crate::automation::{AutomationLane, AutomationTarget};
use crate::model::{
    Branch, ClipId, Insert, InsertId, PluginOutput, Project, TrackId, TrackKind, TrackSend,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoutingError {
    #[error("unknown track")]
    UnknownTrack,
    #[error("this routing would create a feedback loop")]
    Cycle,
    #[error("VCA tracks carry no audio")]
    NotAudio,
    #[error("the send already exists")]
    Duplicate,
    #[error("tracks can only be routed to a bus")]
    NotBus,
}

/// A mixer channel holding inserts, or a clip's own chain of effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    Track(TrackId),
    Master,
    Clip(ClipId),
}

impl Channel {
    /// The track a channel belongs to: its own, or its clip's.
    pub fn track(self, project: &Project) -> Option<TrackId> {
        match self {
            Channel::Track(id) => Some(id),
            Channel::Master => None,
            Channel::Clip(id) => crate::edit::track_of_clip(project, id),
        }
    }
}

fn audio(project: &Project, id: TrackId) -> Result<(), RoutingError> {
    match project.track(id).map(|t| t.kind) {
        Some(TrackKind::Audio | TrackKind::Bus) => Ok(()),
        Some(TrackKind::Vca) => Err(RoutingError::NotAudio),
        None => Err(RoutingError::UnknownTrack),
    }
}

/// Tracks fed directly by `id`: its folder (when it sends there), its send targets and the
/// strips of its plugins' other outputs.
pub fn destinations(project: &Project, id: TrackId) -> Vec<TrackId> {
    let Some(t) = project.track(id).filter(|t| t.kind.carries_audio()) else {
        return Vec::new();
    };
    let mut out: Vec<TrackId> = t.sends.iter().map(|s| s.target).collect();
    if t.master_send
        && let Some(parent) = t.parent
    {
        out.push(parent);
    }
    out.extend(output_strips(project, id));
    out
}

/// The buses playing the other outputs of the plugins of track `id`.
pub fn output_strips(project: &Project, id: TrackId) -> Vec<TrackId> {
    let Some(track) = project.track(id) else {
        return Vec::new();
    };
    project
        .tracks
        .iter()
        .filter(|t| {
            t.plugin_output
                .is_some_and(|o| find_in(&track.inserts, o.insert).is_some())
        })
        .map(|t| t.id)
        .collect()
}

/// The track whose plugin the bus `id` plays an output of.
pub fn output_source(project: &Project, id: TrackId) -> Option<TrackId> {
    let output = project.track(id)?.plugin_output?;
    project
        .tracks
        .iter()
        .find(|t| find_in(&t.inserts, output.insert).is_some())
        .map(|t| t.id)
}

/// The strips of the outputs of track `id`, and of the plugins on those strips in turn.
pub fn all_output_strips(project: &Project, id: TrackId) -> Vec<TrackId> {
    let mut out = output_strips(project, id);
    let mut i = 0;
    while i < out.len() {
        for strip in output_strips(project, out[i]) {
            if strip != id && !out.contains(&strip) {
                out.push(strip);
            }
        }
        i += 1;
    }
    out
}

/// Gives an output of a plugin of `track` a strip of its own, after the track and the strips
/// it has already, routed as the track is. An output has one strip at most.
pub fn add_output(
    project: &mut Project,
    track: TrackId,
    output: PluginOutput,
    name: &str,
) -> Option<TrackId> {
    let owner = project.track(track)?;
    let taken = |t: &std::sync::Arc<crate::Track>| {
        t.plugin_output
            .is_some_and(|o| (o.insert, o.channel) == (output.insert, output.channel))
    };
    if find_in(&owner.inserts, output.insert).is_none() || project.tracks.iter().any(taken) {
        return None;
    }
    let (color, parent) = (owner.color, owner.parent);
    // Heard where the track is: by its sends alone when it is out of the mix.
    let master_send = owner.master_send;
    let sends = if master_send {
        Vec::new()
    } else {
        owner.sends.clone()
    };
    // In the order of the plugin's outputs.
    let after = project
        .tracks
        .iter()
        .rfind(|t| {
            t.parent == parent
                && t.plugin_output
                    .is_some_and(|o| o.insert == output.insert && o.channel < output.channel)
        })
        .map_or(track, |t| t.id);
    let new = add_bus(project, name);
    if let Some(t) = project.track_mut(new) {
        t.color = color;
        t.stereo = true;
        t.plugin_output = Some(output);
        t.master_send = master_send;
        t.sends = sends;
    }
    move_tracks(project, &[new], after, true);
    Some(new)
}

/// Takes away the strip of an output of a plugin: it is no longer heard.
pub fn remove_output(project: &mut Project, insert: InsertId, channel: u32) {
    let strips: Vec<TrackId> = project
        .tracks
        .iter()
        .filter(|t| {
            t.plugin_output
                .is_some_and(|o| (o.insert, o.channel) == (insert, channel))
        })
        .map(|t| t.id)
        .collect();
    for id in strips {
        project.remove_track(id);
    }
}

/// Removes the strips of outputs whose plugin is gone from the tracks, or was moved where
/// they lead (a loop).
pub(crate) fn prune_outputs(project: &mut Project) {
    loop {
        let stale: Vec<TrackId> = project
            .tracks
            .iter()
            .filter(|t| t.plugin_output.is_some())
            .map(|t| t.id)
            .filter(|&id| {
                output_source(project, id).is_none_or(|source| reaches(project, id, source))
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        for id in stale {
            project.remove_track(id);
        }
    }
}

/// True if audio flows from `from` to `to`, directly or through other tracks.
pub fn reaches(project: &Project, from: TrackId, to: TrackId) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from];
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if seen.insert(id) {
            stack.extend(destinations(project, id));
        }
    }
    false
}

pub fn add_send(project: &mut Project, from: TrackId, to: TrackId) -> Result<(), RoutingError> {
    audio(project, from)?;
    audio(project, to)?;
    if from == to || reaches(project, to, from) {
        return Err(RoutingError::Cycle);
    }
    let track = project.track_mut(from).ok_or(RoutingError::UnknownTrack)?;
    if track.sends.iter().any(|s| s.target == to) {
        return Err(RoutingError::Duplicate);
    }
    track.sends.push(TrackSend {
        target: to,
        gain_db: 0.0,
        pre_fader: false,
        mute: false,
    });
    Ok(())
}

/// Moves `track`'s send to `target` just before its send to `before`, or last.
pub fn move_send(project: &mut Project, track: TrackId, target: TrackId, before: Option<TrackId>) {
    let Some(t) = project.track_mut(track) else {
        return;
    };
    let Some(from) = t.sends.iter().position(|s| s.target == target) else {
        return;
    };
    let send = t.sends.remove(from);
    let at = before
        .and_then(|b| t.sends.iter().position(|s| s.target == b))
        .unwrap_or(t.sends.len());
    t.sends.insert(at, send);
}

/// Gives `to` the same send as `from`'s to `target`: level, position and mute.
pub fn copy_send(
    project: &mut Project,
    from: TrackId,
    target: TrackId,
    to: TrackId,
) -> Result<(), RoutingError> {
    let send = project
        .track(from)
        .and_then(|t| t.sends.iter().find(|s| s.target == target))
        .cloned()
        .ok_or(RoutingError::UnknownTrack)?;
    add_send(project, to, target)?;
    if let Some(s) = project
        .track_mut(to)
        .and_then(|t| t.sends.iter_mut().find(|s| s.target == target))
    {
        *s = send;
    }
    Ok(())
}

/// Sends `track`'s send to `target` to `new` instead, in the same place with the same settings.
pub fn retarget_send(
    project: &mut Project,
    track: TrackId,
    target: TrackId,
    new: TrackId,
) -> Result<(), RoutingError> {
    if target == new {
        return Ok(());
    }
    let t = project.track(track).ok_or(RoutingError::UnknownTrack)?;
    let at = t
        .sends
        .iter()
        .position(|s| s.target == target)
        .ok_or(RoutingError::UnknownTrack)?;
    let mut send = t.sends[at].clone();
    add_send(project, track, new)?;
    remove_send(project, track, target);
    send.target = new;
    if let Some(t) = project.track_mut(track) {
        t.sends.retain(|s| s.target != new);
        t.sends.insert(at.min(t.sends.len()), send);
    }
    Ok(())
}

pub fn remove_send(project: &mut Project, from: TrackId, to: TrackId) {
    if let Some(t) = project.track_mut(from) {
        t.sends.retain(|s| s.target != to);
        t.automation
            .retain(|l| l.target != AutomationTarget::Send(to));
    }
}

/// `id` and every track inside it, at any depth.
pub fn subtree(project: &Project, id: TrackId) -> Vec<TrackId> {
    subtree_of(&project.tracks, id)
}

fn subtree_of(tracks: &[std::sync::Arc<crate::Track>], id: TrackId) -> Vec<TrackId> {
    let mut out = vec![id];
    let mut i = 0;
    while i < out.len() {
        let current = out[i];
        out.extend(
            tracks
                .iter()
                .filter(|t| t.parent == Some(current))
                .map(|t| t.id),
        );
        i += 1;
    }
    out
}

/// Routes `id` to the bus `parent`, under which it shows (or to the master).
pub fn set_parent(
    project: &mut Project,
    id: TrackId,
    parent: Option<TrackId>,
) -> Result<(), RoutingError> {
    let track = project.track(id).ok_or(RoutingError::UnknownTrack)?;
    if let Some(parent) = parent {
        if project.track(parent).map(|t| t.kind) != Some(TrackKind::Bus) {
            return Err(RoutingError::NotBus);
        }
        if subtree(project, id).contains(&parent)
            || (track.master_send && track.kind.carries_audio() && reaches(project, parent, id))
        {
            return Err(RoutingError::Cycle);
        }
    }
    if let Some(t) = project.track_mut(id) {
        t.parent = parent;
    }
    normalize_order(project);
    Ok(())
}

/// Routes several tracks to the bus `parent` (or to the master) keeping their order; those
/// entering the bus go after its tracks.
pub fn set_parents(
    project: &mut Project,
    ids: &[TrackId],
    parent: Option<TrackId>,
) -> Result<(), RoutingError> {
    let entering: Vec<TrackId> = project
        .tracks
        .iter()
        .filter(|t| ids.contains(&t.id) && t.parent != parent)
        .map(|t| t.id)
        .collect();
    let mut result = Ok(());
    for &id in &entering {
        result = result.and(set_parent(project, id, parent));
    }
    if parent.is_some() {
        for id in entering {
            if let Some(i) = project
                .tracks
                .iter()
                .position(|t| t.id == id && t.parent == parent)
            {
                let track = project.tracks.remove(i);
                project.tracks.push(track);
            }
        }
        normalize_order(project);
    }
    result
}

/// Enables or disables the feed to the bus or master, refusing loops.
pub fn set_master_send(project: &mut Project, id: TrackId, on: bool) -> Result<(), RoutingError> {
    let parent = project.track(id).ok_or(RoutingError::UnknownTrack)?.parent;
    if on
        && let Some(parent) = parent
        && reaches(project, parent, id)
    {
        return Err(RoutingError::Cycle);
    }
    if let Some(t) = project.track_mut(id) {
        t.master_send = on;
    }
    Ok(())
}

/// Reorders tracks so that every folder is directly followed by its contents.
pub fn normalize_order(project: &mut Project) {
    let ids: Vec<TrackId> = project.tracks.iter().map(|t| t.id).collect();
    let exists = |id: Option<TrackId>| id.is_some_and(|p| ids.contains(&p));
    let mut order = Vec::with_capacity(ids.len());
    fn visit(project: &Project, id: TrackId, order: &mut Vec<TrackId>) {
        if order.contains(&id) {
            return;
        }
        order.push(id);
        for child in project.tracks.iter().filter(|t| t.parent == Some(id)) {
            visit(project, child.id, order);
        }
    }
    for t in project.tracks.iter().filter(|t| !exists(t.parent)) {
        visit(project, t.id, &mut order);
    }
    let mut tracks = std::mem::take(&mut project.tracks);
    for id in order {
        if let Some(i) = tracks.iter().position(|t| t.id == id) {
            project.tracks.push(tracks.remove(i));
        }
    }
    project.tracks.extend(tracks);
}

/// Moves tracks (with their contents) just before or after `target`, into its folder when
/// that creates no loop. Dragging tracks onto one of their own contents does nothing.
pub fn move_tracks(project: &mut Project, ids: &[TrackId], target: TrackId, after: bool) {
    let mut moved: Vec<TrackId> = Vec::new();
    for &id in ids {
        if project.track(id).is_none() || moved.contains(&id) {
            continue;
        }
        moved.extend(subtree(project, id));
    }
    if moved.contains(&target) || project.track(target).is_none() {
        return;
    }
    let parent = project.track(target).and_then(|t| t.parent);
    // Only the outermost moved tracks change folder; their contents follow.
    let tops: Vec<TrackId> = ids
        .iter()
        .copied()
        .filter(|&id| {
            project
                .track(id)
                .is_some_and(|t| t.parent.is_none_or(|p| !moved.contains(&p)))
        })
        .collect();
    for &id in &tops {
        let _ = set_parent(project, id, parent);
    }
    let mut tracks = std::mem::take(&mut project.tracks);
    let mut taken = Vec::new();
    tracks.retain(|t| {
        if moved.contains(&t.id) {
            taken.push(t.clone());
            false
        } else {
            true
        }
    });
    let at = match tracks.iter().position(|t| t.id == target) {
        Some(i) if after => {
            let inside = subtree_of(&tracks, target);
            tracks
                .iter()
                .rposition(|t| inside.contains(&t.id))
                .map_or(i + 1, |j| j + 1)
        }
        Some(i) => i,
        None => tracks.len(),
    };
    tracks.splice(at..at, taken);
    project.tracks = tracks;
    normalize_order(project);
}

/// Moves a track (with its contents) before its previous or after its next sibling.
pub fn move_track(project: &mut Project, id: TrackId, up: bool) {
    let Some(parent) = project.track(id).map(|t| t.parent) else {
        return;
    };
    let siblings: Vec<usize> = project
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.parent == parent)
        .map(|(i, _)| i)
        .collect();
    let Some(k) = siblings.iter().position(|&i| project.tracks[i].id == id) else {
        return;
    };
    let other = if up { k.checked_sub(1) } else { Some(k + 1) };
    if let Some(&j) = other.and_then(|o| siblings.get(o)) {
        project.tracks.swap(siblings[k], j);
        normalize_order(project);
    }
}

/// Number of folders containing `id`.
pub fn depth(project: &Project, id: TrackId) -> usize {
    let mut depth = 0;
    let mut current = project.track(id).and_then(|t| t.parent);
    while let Some(p) = current {
        depth += 1;
        if depth > project.tracks.len() {
            break;
        }
        current = project.track(p).and_then(|t| t.parent);
    }
    depth
}

pub fn has_children(project: &Project, id: TrackId) -> bool {
    project.tracks.iter().any(|t| t.parent == Some(id))
}

/// Indices of the tracks shown in the editor (inside no collapsed folder), with their depth.
pub fn visible_tracks(project: &Project) -> Vec<(usize, usize)> {
    project
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            let mut current = t.parent;
            let mut steps = 0;
            while let Some(p) = current {
                let Some(parent) = project.track(p) else {
                    break;
                };
                if parent.collapsed {
                    return false;
                }
                current = parent.parent;
                steps += 1;
                if steps > project.tracks.len() {
                    break;
                }
            }
            true
        })
        .map(|(i, t)| (i, depth(project, t.id)))
        .collect()
}

/// Adds an empty bus at the end.
pub fn add_bus(project: &mut Project, name: &str) -> TrackId {
    let id = project.add_track(name);
    if let Some(t) = project.track_mut(id) {
        t.kind = TrackKind::Bus;
    }
    id
}

/// Routes `tracks` to a new bus placed where the first of them was, in their common bus if
/// they share one. Tracks inside another selected bus stay where they are.
pub fn new_bus(
    project: &mut Project,
    tracks: &[TrackId],
    name: &str,
) -> Result<TrackId, RoutingError> {
    let mut chosen: Vec<TrackId> = project
        .tracks
        .iter()
        .filter(|t| tracks.contains(&t.id) && t.kind.carries_audio())
        .map(|t| t.id)
        .collect();
    let inside: HashSet<TrackId> = chosen
        .iter()
        .flat_map(|&t| subtree(project, t).into_iter().skip(1))
        .collect();
    chosen.retain(|t| !inside.contains(t));
    let first = chosen.first().copied().ok_or(RoutingError::UnknownTrack)?;
    let color = project.track(first).map(|t| t.color);
    let bus = add_bus(project, name);
    if let (Some(t), Some(color)) = (project.track_mut(bus), color) {
        t.color = color;
    }
    move_tracks(project, &[bus], first, false);
    set_parents(project, &chosen, Some(bus))?;
    for id in chosen {
        if let Some(t) = project.track_mut(id) {
            t.master_send = true;
        }
    }
    Ok(bus)
}

/// Adds a VCA track: it has no audio, only a fader and a mute for its members.
pub fn add_vca(project: &mut Project, name: &str) -> TrackId {
    let id = project.add_track(name);
    if let Some(t) = project.track_mut(id) {
        t.kind = TrackKind::Vca;
        t.master_send = false;
        t.color = [150, 150, 150];
    }
    id
}

pub fn set_vca(
    project: &mut Project,
    id: TrackId,
    vca: Option<TrackId>,
) -> Result<(), RoutingError> {
    audio(project, id)?;
    if let Some(v) = vca
        && project.track(v).map(|t| t.kind) != Some(TrackKind::Vca)
    {
        return Err(RoutingError::NotAudio);
    }
    if let Some(t) = project.track_mut(id) {
        t.vca = vca;
    }
    Ok(())
}

/// Gain and mute of a track including its VCA. An instrument muted mutes its other outputs.
pub fn effective_gain(project: &Project, id: TrackId) -> (f32, bool) {
    let with_vca = |id| {
        let t = project.track(id)?;
        Some(match t.vca.and_then(|v| project.track(v)) {
            Some(v) => (t.gain_db + v.gain_db, t.mute || v.mute),
            None => (t.gain_db, t.mute),
        })
    };
    let Some((gain, mute)) = with_vca(id) else {
        return (0.0, true);
    };
    let source = output_source(project, id).and_then(with_vca);
    (gain, mute || source.is_some_and(|(_, mute)| mute))
}

/// What a solo lets through: the tracks heard in full, and those heard only through their sends,
/// feeding a soloed bus (a reverb soloed with what is sent to it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Soloed {
    pub audible: HashSet<TrackId>,
    pub sends_only: HashSet<TrackId>,
}

impl Soloed {
    /// Whether the track is heard at all, in full or through its sends.
    pub fn heard(&self, id: TrackId) -> bool {
        self.audible.contains(&id) || self.sends_only.contains(&id)
    }
}

/// What stays audible while something is soloed, or `None` when nothing is. Soloing a track
/// keeps its destinations audible, its plugins' other outputs too; soloing a folder or a VCA solos its members; the tracks
/// sending to a soloed bus feed it through their sends, their own output silent.
pub fn solo_audible(project: &Project) -> Option<Soloed> {
    let soloed: Vec<TrackId> = project
        .tracks
        .iter()
        .filter(|t| t.solo || t.vca.and_then(|v| project.track(v)).is_some_and(|v| v.solo))
        .map(|t| t.id)
        .collect();
    if soloed.is_empty() {
        return None;
    }
    let mut audible = HashSet::new();
    for &id in &soloed {
        // Its members too keep what they send to (a reverb) audible.
        let mut stack = subtree(project, id);
        while let Some(current) = stack.pop() {
            if audible.insert(current) {
                stack.extend(destinations(project, current));
            }
        }
    }
    // What is sent to a soloed bus, or to a track feeding it, and what is routed into those.
    let mut targets: Vec<TrackId> = soloed.iter().flat_map(|&id| subtree(project, id)).collect();
    let mut sends_only = HashSet::new();
    let mut i = 0;
    while i < targets.len() {
        let target = targets[i];
        i += 1;
        for track in &project.tracks {
            if audible.contains(&track.id)
                || sends_only.contains(&track.id)
                || !track.kind.carries_audio()
                || !track.sends.iter().any(|s| s.target == target)
            {
                continue;
            }
            sends_only.insert(track.id);
            for member in subtree(project, track.id) {
                if member != track.id {
                    sends_only.remove(&member);
                    audible.insert(member);
                }
                targets.push(member);
            }
        }
    }
    Some(Soloed {
        audible,
        sends_only,
    })
}

/// Whether a channel takes effects: an audio track or bus, the master, an audio clip.
fn accepts_inserts(project: &Project, channel: Channel) -> bool {
    match channel {
        Channel::Track(id) => audio(project, id).is_ok(),
        Channel::Master => true,
        Channel::Clip(id) => crate::edit::clip(project, id).is_some_and(|c| !c.is_midi()),
    }
}

fn inserts_mut(project: &mut Project, channel: Channel) -> Option<&mut Vec<Insert>> {
    match channel {
        Channel::Track(id) => project.track_mut(id).map(|t| &mut t.inserts),
        Channel::Master => Some(&mut project.master.inserts),
        Channel::Clip(id) => crate::edit::clip_mut(project, id).map(|c| &mut c.inserts),
    }
}

fn lanes_mut(project: &mut Project, channel: Channel) -> Option<&mut Vec<AutomationLane>> {
    match channel {
        Channel::Track(id) => project.track_mut(id).map(|t| &mut t.automation),
        Channel::Master => Some(&mut project.master.automation),
        Channel::Clip(id) => crate::edit::clip_mut(project, id).map(|c| &mut c.automation),
    }
}

fn insert_mut(project: &mut Project, channel: Channel, id: InsertId) -> Option<&mut Insert> {
    find_in_mut(inserts_mut(project, channel)?, id)
}

fn find_in_mut(list: &mut [Insert], id: InsertId) -> Option<&mut Insert> {
    for insert in list {
        if insert.id == id {
            return Some(insert);
        }
        for branch in &mut insert.branches {
            if let Some(found) = find_in_mut(&mut branch.inserts, id) {
                return Some(found);
            }
        }
    }
    None
}

fn find_in(list: &[Insert], id: InsertId) -> Option<&Insert> {
    list.iter().find_map(|i| {
        (i.id == id)
            .then_some(i)
            .or_else(|| i.branches.iter().find_map(|b| find_in(&b.inserts, id)))
    })
}

/// An insert of a channel to change, in its list or in a branch.
pub fn find_insert_mut(
    project: &mut Project,
    channel: Channel,
    id: InsertId,
) -> Option<&mut Insert> {
    insert_mut(project, channel, id)
}

/// An insert of a channel, in its list or in a branch of a parallel chain.
pub fn find_insert(project: &Project, channel: Channel, id: InsertId) -> Option<&Insert> {
    find_in(inserts(project, channel), id)
}

/// Every insert of a list, the ones in branches after their parallel chain.
pub fn flatten(list: &[Insert]) -> Vec<&Insert> {
    let mut out = Vec::new();
    for insert in list {
        out.push(insert);
        for branch in &insert.branches {
            out.extend(flatten(&branch.inserts));
        }
    }
    out
}

/// Effect of a parallel chain: no sound of its own, its branches mixed.
pub const PARALLEL: &str = "parallel";

/// Where an insert goes: the channel's list, or a branch (parallel chain, branch index).
pub type Place = Option<(InsertId, usize)>;

fn list_mut(project: &mut Project, channel: Channel, place: Place) -> Option<&mut Vec<Insert>> {
    let list = inserts_mut(project, channel)?;
    match place {
        None => Some(list),
        Some((parallel, branch)) => find_in_mut(list, parallel)?
            .branches
            .get_mut(branch)
            .map(|b| &mut b.inserts),
    }
}

/// Takes an insert out of a list or its branches.
fn take(list: &mut Vec<Insert>, id: InsertId) -> Option<Insert> {
    if let Some(at) = list.iter().position(|i| i.id == id) {
        return Some(list.remove(at));
    }
    list.iter_mut()
        .flat_map(|i| i.branches.iter_mut())
        .find_map(|b| take(&mut b.inserts, id))
}

/// A branch of a parallel chain, to change its name, level, mute or solo.
pub fn branch_mut(
    project: &mut Project,
    channel: Channel,
    parallel: InsertId,
    branch: usize,
) -> Option<&mut Branch> {
    insert_mut(project, channel, parallel)?
        .branches
        .get_mut(branch)
}

/// Gives an insert copy (and the inserts of its branches) new ids, and `lanes`, the copies of
/// their automation.
pub(crate) fn renew_ids(project: &mut Project, insert: &mut Insert, lanes: &mut [AutomationLane]) {
    let mut renamed = std::collections::HashMap::new();
    insert.for_each_mut(&mut |i| {
        let fresh = project.new_insert_id();
        renamed.insert(i.id, fresh);
        i.id = fresh;
    });
    for lane in lanes {
        if let AutomationTarget::Param { insert, .. } = &mut lane.target
            && let Some(fresh) = renamed.get(insert)
        {
            *insert = *fresh;
        }
    }
}

pub fn inserts(project: &Project, channel: Channel) -> &[Insert] {
    match channel {
        Channel::Track(id) => project.track(id).map_or(&[], |t| t.inserts.as_slice()),
        Channel::Master => &project.master.inserts,
        Channel::Clip(id) => crate::edit::clip(project, id).map_or(&[], |c| c.inserts.as_slice()),
    }
}

/// Effect of the channel strip, the insert ahead of the others (see [`ensure_strip`]).
pub const STRIP: &str = "channel";

/// The channel strip of a channel, if it has one.
pub fn strip(project: &Project, channel: Channel) -> Option<&Insert> {
    inserts(project, channel).iter().find(|i| i.effect == STRIP)
}

/// The channel strip of a channel, added ahead of its inserts if missing (after the first one
/// when it leads the channel: an instrument). Returns its id.
pub fn ensure_strip(
    project: &mut Project,
    channel: Channel,
    after_first: bool,
) -> Option<InsertId> {
    if let Some(strip) = strip(project, channel) {
        return Some(strip.id);
    }
    let id = add_insert(project, channel, STRIP, BTreeMap::new())?;
    let has_first = inserts(project, channel).len() > 1;
    let index = usize::from(after_first && has_first);
    place_insert(project, (channel, id), (channel, false, index), false)
}

pub fn add_insert(
    project: &mut Project,
    channel: Channel,
    effect: &str,
    params: BTreeMap<String, f32>,
) -> Option<InsertId> {
    if !accepts_inserts(project, channel) {
        return None;
    }
    let id = project.new_insert_id();
    inserts_mut(project, channel)?.push(Insert {
        id,
        effect: effect.to_owned(),
        bypass: false,
        params,
        state: None,
        files: BTreeMap::new(),
        sidechain: None,
        monitor: false,
        gain_db: 0.0,
        branches: Vec::new(),
        macros: Vec::new(),
        name: None,
    });
    Some(id)
}

/// Adds an effect at `index` of a channel's list or of a branch. Returns its id.
pub fn add_insert_at(
    project: &mut Project,
    channel: Channel,
    (place, index): (Place, usize),
    effect: &str,
) -> Option<InsertId> {
    let id = add_insert(project, channel, effect, BTreeMap::new())?;
    move_within(project, channel, id, (place, index))
}

/// A parallel chain of two empty branches at `index` of a channel's list: the first passes
/// the signal as it comes, effects go on the second.
pub fn add_parallel(project: &mut Project, channel: Channel, index: usize) -> Option<InsertId> {
    let id = add_insert(project, channel, PARALLEL, BTreeMap::new())?;
    if let Some(insert) = insert_mut(project, channel, id) {
        insert.branches = vec![Branch::new("A"), Branch::new("B")];
    }
    move_within(project, channel, id, (None, index))
}

/// Adds an empty branch to a parallel chain; returns its index.
pub fn add_branch(project: &mut Project, channel: Channel, parallel: InsertId) -> Option<usize> {
    let insert = insert_mut(project, channel, parallel)?;
    let name = ((b'A' + (insert.branches.len() % 26) as u8) as char).to_string();
    insert.branches.push(Branch::new(&name));
    Some(insert.branches.len() - 1)
}

/// Removes a branch and its inserts (with their automation and MIDI mappings).
pub fn remove_branch(project: &mut Project, channel: Channel, parallel: InsertId, branch: usize) {
    let Some(insert) = insert_mut(project, channel, parallel) else {
        return;
    };
    if branch >= insert.branches.len() {
        return;
    }
    let gone = insert.branches.remove(branch);
    let ids: Vec<InsertId> = flatten(&gone.inserts).iter().map(|i| i.id).collect();
    forget(project, channel, &ids);
}

/// Drops the automation and MIDI mappings of removed inserts.
fn forget(project: &mut Project, channel: Channel, ids: &[InsertId]) {
    if let Some(lanes) = lanes_mut(project, channel) {
        lanes.retain(|l| !ids.iter().any(|&id| l.target.is_param_of(id)));
    }
    project
        .midi_map
        .retain(|m| !ids.iter().any(|&id| m.target.is_param_of(id)));
}

/// Moves an insert within its channel, to `index` of its list or of a branch (a parallel
/// chain stays out of branches). Returns its id when placed.
pub fn move_within(
    project: &mut Project,
    channel: Channel,
    id: InsertId,
    (place, index): (Place, usize),
) -> Option<InsertId> {
    let parallel = find_insert(project, channel, id)?.effect == PARALLEL;
    if place.is_some() && parallel {
        return None;
    }
    // Into its own place: the old position no longer counts.
    let list = inserts_mut(project, channel)?;
    let mut index = index;
    let same: Option<usize> = match place {
        None => list.iter().filter(|i| !i.monitor).position(|i| i.id == id),
        Some((p, b)) => find_in_mut(list, p)?
            .branches
            .get(b)?
            .inserts
            .iter()
            .position(|i| i.id == id),
    };
    if same.is_some_and(|w| w < index) {
        index -= 1;
    }
    let insert = take(inserts_mut(project, channel)?, id)?;
    let list = list_mut(project, channel, place)?;
    let at = match place {
        // Among the mix inserts, before the monitoring ones of the master.
        None => list
            .iter()
            .enumerate()
            .filter(|(_, i)| !i.monitor)
            .nth(index)
            .map_or_else(
                || list.iter().rposition(|i| !i.monitor).map_or(0, |p| p + 1),
                |(p, _)| p,
            ),
        Some(_) => index.min(list.len()),
    };
    list.insert(at, insert);
    Some(id)
}

/// Adds a copy of `insert` (a saved one: preset chain, other project) at the end of a channel's
/// list, with a new id. Returns its id.
pub fn add_insert_copy(
    project: &mut Project,
    channel: Channel,
    insert: &Insert,
) -> Option<InsertId> {
    if !accepts_inserts(project, channel) {
        return None;
    }
    let mut copy = insert.clone();
    renew_ids(project, &mut copy, &mut []);
    copy.monitor = copy.monitor && channel == Channel::Master;
    copy.sidechain = None;
    let id = copy.id;
    inserts_mut(project, channel)?.push(copy);
    Some(id)
}

pub fn remove_insert(project: &mut Project, channel: Channel, id: InsertId) {
    let removed = inserts_mut(project, channel).and_then(|list| take(list, id));
    let mut ids = vec![id];
    if let Some(removed) = &removed {
        ids.extend(
            removed
                .branches
                .iter()
                .flat_map(|b| flatten(&b.inserts))
                .map(|i| i.id),
        );
    }
    forget(project, channel, &ids);
}

/// Puts insert `new` of a channel in the place of `old` (in its list or in its branch, among
/// the monitoring inserts or not), which goes with its automation and MIDI mappings. A
/// parallel chain takes no place in a branch. Returns the id in place.
pub fn replace_insert(
    project: &mut Project,
    channel: Channel,
    old: InsertId,
    new: InsertId,
) -> Option<InsertId> {
    if old == new || find_insert(project, channel, old).is_none() {
        return None;
    }
    let list = inserts_mut(project, channel)?;
    let in_branch = list.iter().all(|i| i.id != old);
    let mut insert = take(list, new)?;
    if in_branch && insert.effect == PARALLEL {
        list.push(insert);
        return None;
    }
    let slot = find_in_mut(list, old)?;
    insert.monitor = slot.monitor;
    let removed = std::mem::replace(slot, insert);
    let mut ids = vec![old];
    ids.extend(
        removed
            .branches
            .iter()
            .flat_map(|b| flatten(&b.inserts))
            .map(|i| i.id),
    );
    forget(project, channel, &ids);
    Some(new)
}

/// Puts insert `id` of `from` before the `index`-th insert of `to` that is in the same list
/// (`monitor` or not; past the last one for a larger index), moving it or copying it with a
/// new id. A move to another channel takes its automation and MIDI mappings along. Returns
/// the id of the insert in place.
pub fn place_insert(
    project: &mut Project,
    (from, id): (Channel, InsertId),
    (to, monitor, index): (Channel, bool, usize),
    copy: bool,
) -> Option<InsertId> {
    if !accepts_inserts(project, to) {
        return None;
    }
    let mut insert = inserts(project, from).iter().find(|i| i.id == id)?.clone();
    // Moving down its own list: the insert's old place no longer counts.
    let mut index = index;
    if !copy && from == to && insert.monitor == monitor {
        let was = inserts(project, from)
            .iter()
            .filter(|i| i.monitor == monitor)
            .position(|i| i.id == id);
        if was.is_some_and(|w| w < index) {
            index -= 1;
        }
    }
    // Its own, and those of its branches.
    let ids: Vec<InsertId> = flatten(std::slice::from_ref(&insert))
        .iter()
        .map(|i| i.id)
        .collect();
    let is_ours = |t: &AutomationTarget| ids.iter().any(|&id| t.is_param_of(id));
    let ours = |l: &AutomationLane| is_ours(&l.target);
    let mut lanes: Vec<AutomationLane> = lanes_mut(project, from)
        .map(|l| l.iter().filter(|l| ours(l)).cloned().collect())
        .unwrap_or_default();
    if copy {
        renew_ids(project, &mut insert, &mut lanes);
    } else {
        inserts_mut(project, from)?.retain(|i| i.id != id);
        if from != to {
            if let Some(l) = lanes_mut(project, from) {
                l.retain(|l| !ours(l));
            }
            let track = to.track(project);
            for m in project.midi_map.iter_mut() {
                if is_ours(&m.target) {
                    m.track = track;
                }
            }
        } else {
            lanes.clear();
        }
    }
    insert.monitor = monitor && to == Channel::Master;
    let placed = insert.id;
    let list = inserts_mut(project, to)?;
    let at = list
        .iter()
        .enumerate()
        .filter(|(_, i)| i.monitor == insert.monitor)
        .nth(index)
        .map_or_else(
            || {
                list.iter()
                    .rposition(|i| i.monitor == insert.monitor)
                    .map_or(list.len(), |p| p + 1)
            },
            |(p, _)| p,
        );
    list.insert(at, insert);
    if let Some(l) = lanes_mut(project, to) {
        l.extend(lanes);
    }
    Some(placed)
}

pub fn move_insert(project: &mut Project, channel: Channel, id: InsertId, up: bool) {
    if let Some(list) = inserts_mut(project, channel)
        && let Some(i) = list.iter().position(|x| x.id == id)
    {
        let j = if up {
            i.checked_sub(1)
        } else {
            Some(i + 1).filter(|&j| j < list.len())
        };
        if let Some(j) = j {
            list.swap(i, j);
        }
    }
}

/// Sets or removes (`None`) the file of an insert's slot.
pub fn set_insert_file(
    project: &mut Project,
    channel: Channel,
    id: InsertId,
    slot: &str,
    file: Option<std::path::PathBuf>,
) {
    if let Some(insert) = insert_mut(project, channel, id) {
        match file {
            Some(file) => {
                insert.files.insert(slot.to_owned(), file);
            }
            None => {
                insert.files.remove(slot);
            }
        }
    }
}

pub fn set_insert_param(
    project: &mut Project,
    channel: Channel,
    id: InsertId,
    name: &str,
    value: f32,
) {
    if let Some(insert) = insert_mut(project, channel, id) {
        insert.params.insert(name.to_owned(), value);
    }
}

/// Sets the gain after an insert's effect, in dB.
pub fn set_insert_gain(project: &mut Project, channel: Channel, id: InsertId, gain_db: f32) {
    if let Some(insert) = insert_mut(project, channel, id) {
        insert.gain_db = gain_db.clamp(-24.0, 24.0);
    }
}

pub fn set_bypass(project: &mut Project, channel: Channel, id: InsertId, bypass: bool) {
    if let Some(insert) = insert_mut(project, channel, id) {
        insert.bypass = bypass;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_goes_ahead_of_the_inserts_once() {
        let mut p = Project::new("t", 48_000);
        let t = p.add_track("Keys");
        let synth = add_insert(&mut p, Channel::Track(t), "synth", BTreeMap::new()).unwrap();
        add_insert(&mut p, Channel::Track(t), "reverb", BTreeMap::new()).unwrap();
        let strip = ensure_strip(&mut p, Channel::Track(t), true).unwrap();
        let order: Vec<InsertId> = inserts(&p, Channel::Track(t))
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(order[..2], [synth, strip], "after the instrument");
        assert_eq!(
            ensure_strip(&mut p, Channel::Track(t), true),
            Some(strip),
            "only one"
        );
        let master = ensure_strip(&mut p, Channel::Master, false).unwrap();
        assert_eq!(p.master.inserts.first().map(|i| i.id), Some(master));
    }

    #[test]
    fn parallel_chains_hold_their_branches() {
        let (mut p, a, b, _) = project();
        let c = Channel::Track(a);
        let eq = add_insert(&mut p, c, "eq", BTreeMap::new()).unwrap();
        let par = add_parallel(&mut p, c, 1).unwrap();
        let comp = add_insert_at(&mut p, c, (Some((par, 1)), 0), "compressor").unwrap();
        let order = |p: &Project| inserts(p, c).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(order(&p), [eq, par]);
        assert_eq!(find_insert(&p, c, comp).unwrap().effect, "compressor");
        assert_eq!(flatten(inserts(&p, c)).len(), 3);
        // Settings reach an insert in a branch.
        set_bypass(&mut p, c, comp, true);
        assert!(find_insert(&p, c, comp).unwrap().bypass);
        // The EQ moves into the first branch, then back after the chain.
        move_within(&mut p, c, eq, (Some((par, 0)), 0)).unwrap();
        assert_eq!(order(&p), [par]);
        assert_eq!(inserts(&p, c)[0].branches[0].inserts[0].id, eq);
        move_within(&mut p, c, eq, (None, 1)).unwrap();
        assert_eq!(order(&p), [par, eq]);
        // A chain never goes into a branch.
        assert!(move_within(&mut p, c, par, (Some((par, 0)), 0)).is_none());
        // A copy elsewhere gets new ids down its branches.
        let copy = place_insert(&mut p, (c, par), (Channel::Track(b), false, 0), true).unwrap();
        let inner = inserts(&p, Channel::Track(b))[0].branches[1].inserts[0].id;
        assert!(copy != par && inner != comp);
        // Removing the chain takes its branches' automation along.
        p.track_mut(a)
            .unwrap()
            .automation
            .push(AutomationLane::new(AutomationTarget::Param {
                insert: comp,
                param: "ratio".into(),
            }));
        remove_insert(&mut p, c, par);
        assert_eq!(order(&p), [eq]);
        assert!(p.track(a).unwrap().automation.is_empty());
        let added = add_parallel(&mut p, c, 0).unwrap();
        assert_eq!(add_branch(&mut p, c, added), Some(2));
        remove_branch(&mut p, c, added, 0);
        assert_eq!(inserts(&p, c)[0].branches.len(), 2);
    }

    #[test]
    fn an_insert_replaced_keeps_its_place_and_drops_its_automation() {
        let (mut p, a, _, _) = project();
        let c = Channel::Track(a);
        let eq = add_insert(&mut p, c, "eq", BTreeMap::new()).unwrap();
        let comp = add_insert(&mut p, c, "compressor", BTreeMap::new()).unwrap();
        let delay = add_insert(&mut p, c, "delay", BTreeMap::new()).unwrap();
        p.track_mut(a)
            .unwrap()
            .automation
            .push(AutomationLane::new(AutomationTarget::Param {
                insert: comp,
                param: "ratio".into(),
            }));
        let drive = add_insert(&mut p, c, "drive", BTreeMap::new()).unwrap();
        assert_eq!(replace_insert(&mut p, c, comp, drive), Some(drive));
        let order: Vec<InsertId> = inserts(&p, c).iter().map(|i| i.id).collect();
        assert_eq!(order, [eq, drive, delay]);
        assert!(p.track(a).unwrap().automation.is_empty());
        // In a branch, and never a parallel chain there.
        let par = add_parallel(&mut p, c, 3).unwrap();
        let inner = add_insert_at(&mut p, c, (Some((par, 0)), 0), "compressor").unwrap();
        let tape = add_insert(&mut p, c, "tape", BTreeMap::new()).unwrap();
        replace_insert(&mut p, c, inner, tape).unwrap();
        assert_eq!(inserts(&p, c)[3].branches[0].inserts[0].id, tape);
        let other = add_parallel(&mut p, c, 4).unwrap();
        assert!(replace_insert(&mut p, c, tape, other).is_none());
        assert!(find_insert(&p, c, tape).is_some() && find_insert(&p, c, other).is_some());
    }

    #[test]
    fn inserts_move_and_copy_with_their_automation() {
        let (mut p, a, b, _) = project();
        let (ca, cb) = (Channel::Track(a), Channel::Track(b));
        let ids: Vec<InsertId> = ["eq", "compressor", "delay"]
            .iter()
            .map(|e| add_insert(&mut p, ca, e, BTreeMap::new()).unwrap())
            .collect();
        let order = |p: &Project, c| inserts(p, c).iter().map(|i| i.id).collect::<Vec<_>>();
        // Dropped after the last one: moves to the end.
        place_insert(&mut p, (ca, ids[0]), (ca, false, 3), false);
        assert_eq!(order(&p, ca), [ids[1], ids[2], ids[0]]);
        place_insert(&mut p, (ca, ids[0]), (ca, false, 0), false);
        assert_eq!(order(&p, ca), ids);
        // A copy to another track gets a new id; a move takes the automation along.
        let lane = |insert| AutomationTarget::Param {
            insert,
            param: "mix".into(),
        };
        p.track_mut(a)
            .unwrap()
            .automation
            .push(AutomationLane::new(lane(ids[2])));
        let copy = place_insert(&mut p, (ca, ids[1]), (cb, false, 0), true).unwrap();
        assert_ne!(copy, ids[1]);
        assert_eq!(order(&p, ca).len(), 3);
        place_insert(&mut p, (ca, ids[2]), (cb, false, 0), false);
        assert_eq!(order(&p, cb), [ids[2], copy]);
        assert!(p.track(a).unwrap().automation.is_empty());
        assert_eq!(p.track(b).unwrap().automation[0].target, lane(ids[2]));
        // Into the master's monitoring list.
        place_insert(&mut p, (cb, copy), (Channel::Master, true, 0), false);
        assert!(p.master.inserts[0].monitor);
    }

    #[test]
    fn removing_an_insert_drops_its_automation_and_mappings() {
        let (mut p, a, _, _) = project();
        let ca = Channel::Track(a);
        let eq = add_insert(&mut p, ca, "eq", BTreeMap::new()).unwrap();
        let target = AutomationTarget::Param {
            insert: eq,
            param: "gain".into(),
        };
        assert!(target.is_param_of(eq) && !AutomationTarget::Gain.is_param_of(eq));
        let track = p.track_mut(a).unwrap();
        track.automation.push(AutomationLane::new(target.clone()));
        track
            .automation
            .push(AutomationLane::new(AutomationTarget::Pan));
        p.midi_map.push(crate::model::MidiMapping {
            channel: 0,
            controller: 7,
            track: Some(a),
            target,
            min: 0.0,
            max: 1.0,
        });
        set_bypass(&mut p, ca, eq, true);
        set_insert_param(&mut p, ca, eq, "gain", 3.0);
        set_insert_gain(&mut p, ca, eq, 40.0);
        set_insert_file(&mut p, ca, eq, "ir", Some("room.wav".into()));
        let insert = &inserts(&p, ca)[0];
        assert!(insert.bypass);
        assert_eq!(insert.params["gain"], 3.0);
        assert_eq!(insert.gain_db, 24.0, "clamped");
        assert_eq!(insert.files.len(), 1);
        set_insert_file(&mut p, ca, eq, "ir", None);
        assert!(inserts(&p, ca)[0].files.is_empty());
        remove_insert(&mut p, ca, eq);
        assert!(inserts(&p, ca).is_empty());
        let lanes = &p.track(a).unwrap().automation;
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].target, AutomationTarget::Pan);
        assert!(p.midi_map.is_empty());
    }

    #[test]
    fn inserts_are_copied_and_reordered() {
        let (mut p, a, _, _) = project();
        let ca = Channel::Track(a);
        let mut saved = Insert {
            id: InsertId(999),
            effect: "reverb".into(),
            bypass: false,
            params: BTreeMap::new(),
            state: None,
            files: BTreeMap::new(),
            sidechain: Some(a),
            monitor: true,
            gain_db: 0.0,
            branches: Vec::new(),
            macros: Vec::new(),
            name: None,
        };
        let copy = add_insert_copy(&mut p, ca, &saved).unwrap();
        let first = &inserts(&p, ca)[0];
        assert_ne!(copy, saved.id);
        assert!(!first.monitor && first.sidechain.is_none());
        saved.effect = "delay".into();
        let second = add_insert_copy(&mut p, Channel::Master, &saved).unwrap();
        assert!(inserts(&p, Channel::Master)[0].monitor);
        let vca = add_vca(&mut p, "vca");
        assert_eq!(add_insert_copy(&mut p, Channel::Track(vca), &saved), None);
        add_insert_copy(&mut p, ca, &saved).unwrap();
        let effects = |p: &Project| -> Vec<String> {
            inserts(p, ca).iter().map(|i| i.effect.clone()).collect()
        };
        move_insert(&mut p, ca, copy, true);
        assert_eq!(effects(&p), ["reverb", "delay"], "already first");
        move_insert(&mut p, ca, copy, false);
        assert_eq!(effects(&p), ["delay", "reverb"]);
        move_insert(&mut p, ca, copy, false);
        assert_eq!(effects(&p), ["delay", "reverb"], "already last");
        assert_ne!(second, copy);
    }

    #[test]
    fn the_folder_feed_refuses_loops_and_siblings_swap() {
        let (mut p, a, b, bus) = project();
        set_parent(&mut p, a, Some(bus)).unwrap();
        set_master_send(&mut p, a, false).unwrap();
        add_send(&mut p, bus, a).unwrap();
        assert_eq!(set_master_send(&mut p, a, true), Err(RoutingError::Cycle));
        assert_eq!(
            set_master_send(&mut p, TrackId(999), true),
            Err(RoutingError::UnknownTrack)
        );
        let order = |p: &Project| p.tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(order(&p), [b, bus, a]);
        move_track(&mut p, bus, true);
        assert_eq!(order(&p), [bus, a, b], "the folder moves with its contents");
        move_track(&mut p, bus, true);
        assert_eq!(order(&p), [bus, a, b], "already first");
        move_track(&mut p, b, false);
        assert_eq!(order(&p), [bus, a, b], "already last");
    }

    fn project() -> (Project, TrackId, TrackId, TrackId) {
        let mut p = Project::default();
        let a = p.add_track("a");
        let b = p.add_track("b");
        let bus = add_bus(&mut p, "bus");
        (p, a, b, bus)
    }

    #[test]
    fn sends_refuse_loops() {
        let (mut p, a, b, bus) = project();
        add_send(&mut p, a, bus).unwrap();
        add_send(&mut p, b, bus).unwrap();
        assert_eq!(add_send(&mut p, a, bus), Err(RoutingError::Duplicate));
        assert_eq!(add_send(&mut p, bus, a), Err(RoutingError::Cycle));
        assert_eq!(add_send(&mut p, a, a), Err(RoutingError::Cycle));
        assert!(reaches(&p, a, bus));
        assert!(!reaches(&p, bus, a));
        remove_send(&mut p, a, bus);
        add_send(&mut p, bus, a).unwrap();
    }

    #[test]
    fn folders_keep_their_contents_after_them() {
        let (mut p, a, b, bus) = project();
        set_parent(&mut p, a, Some(bus)).unwrap();
        let order: Vec<TrackId> = p.tracks.iter().map(|t| t.id).collect();
        assert_eq!(order, vec![b, bus, a]);
        assert_eq!(depth(&p, a), 1);
        assert!(has_children(&p, bus));
        assert_eq!(destinations(&p, a), vec![bus]);
        let inner = add_bus(&mut p, "inner");
        set_parent(&mut p, inner, Some(bus)).unwrap();
        assert_eq!(
            set_parent(&mut p, bus, Some(inner)),
            Err(RoutingError::Cycle)
        );
        add_send(&mut p, b, a).unwrap();
        assert_eq!(
            set_parent(&mut p, b, Some(a)),
            Err(RoutingError::NotBus),
            "only a bus receives tracks"
        );
        p.track_mut(bus).unwrap().collapsed = true;
        assert_eq!(visible_tracks(&p), vec![(0, 0), (1, 0)]);
        move_track(&mut p, bus, true);
        set_parent(&mut p, a, None).unwrap();
        assert_eq!(depth(&p, a), 0);
    }

    #[test]
    fn removing_a_track_cleans_references() {
        let (mut p, a, b, bus) = project();
        set_parent(&mut p, a, Some(bus)).unwrap();
        add_send(&mut p, b, bus).unwrap();
        let vca = add_vca(&mut p, "vca");
        set_vca(&mut p, b, Some(vca)).unwrap();
        assert_eq!(set_vca(&mut p, b, Some(a)), Err(RoutingError::NotAudio));
        p.remove_track(bus);
        p.remove_track(vca);
        assert_eq!(p.track(a).unwrap().parent, None);
        assert!(p.track(b).unwrap().sends.is_empty());
        assert_eq!(p.track(b).unwrap().vca, None);
    }

    #[test]
    fn vca_and_solo() {
        let (mut p, a, b, bus) = project();
        let vca = add_vca(&mut p, "vca");
        set_vca(&mut p, a, Some(vca)).unwrap();
        p.track_mut(vca).unwrap().gain_db = -6.0;
        p.track_mut(a).unwrap().gain_db = -3.0;
        assert_eq!(effective_gain(&p, a), (-9.0, false));
        assert!(solo_audible(&p).is_none());
        add_send(&mut p, b, bus).unwrap();
        p.track_mut(b).unwrap().solo = true;
        let soloed = solo_audible(&p).unwrap();
        let audible = &soloed.audible;
        assert!(audible.contains(&b) && audible.contains(&bus) && !audible.contains(&a));
        assert!(soloed.sends_only.is_empty());
        p.track_mut(b).unwrap().solo = false;
        p.track_mut(vca).unwrap().solo = true;
        assert!(solo_audible(&p).unwrap().audible.contains(&a));
        // A soloed bus hears what is sent to it, through the sends only.
        p.track_mut(vca).unwrap().solo = false;
        p.track_mut(bus).unwrap().solo = true;
        let soloed = solo_audible(&p).unwrap();
        assert!(soloed.sends_only.contains(&b) && !soloed.audible.contains(&b));
        assert!(!soloed.heard(a));
        set_parent(&mut p, b, Some(bus)).unwrap();
        let soloed = solo_audible(&p).unwrap();
        assert!(
            soloed.audible.contains(&b) && !soloed.sends_only.contains(&b),
            "folder solo includes children"
        );
    }

    #[test]
    fn a_soloed_bus_hears_its_feeders_and_what_is_routed_into_them() {
        let (mut p, a, b, reverb) = project();
        let group = add_bus(&mut p, "group");
        set_parent(&mut p, a, Some(group)).unwrap();
        add_send(&mut p, group, reverb).unwrap();
        p.track_mut(reverb).unwrap().solo = true;
        let soloed = solo_audible(&p).unwrap();
        assert!(soloed.sends_only.contains(&group));
        assert!(
            soloed.audible.contains(&a),
            "heard into the group, which feeds the reverb"
        );
        assert!(!soloed.heard(b));
    }

    #[test]
    fn insert_chain_edits() {
        let (mut p, a, ..) = project();
        let x = add_insert(&mut p, Channel::Track(a), "utility", BTreeMap::new()).unwrap();
        let y = add_insert(&mut p, Channel::Master, "utility", BTreeMap::new()).unwrap();
        let z = add_insert(&mut p, Channel::Track(a), "utility", BTreeMap::new()).unwrap();
        move_insert(&mut p, Channel::Track(a), z, true);
        assert_eq!(inserts(&p, Channel::Track(a))[0].id, z);
        set_insert_param(&mut p, Channel::Track(a), x, "gain", -3.0);
        set_bypass(&mut p, Channel::Track(a), x, true);
        let insert = &inserts(&p, Channel::Track(a))[1];
        assert!(insert.bypass && insert.params["gain"] == -3.0);
        remove_insert(&mut p, Channel::Master, y);
        assert!(inserts(&p, Channel::Master).is_empty());
        let vca = add_vca(&mut p, "vca");
        assert!(add_insert(&mut p, Channel::Track(vca), "utility", BTreeMap::new()).is_none());
    }

    #[test]
    fn tracks_move_before_or_after_another_with_their_contents() {
        let mut p = Project::new("t", 48_000);
        let a = p.add_track("a");
        let folder = add_bus(&mut p, "folder");
        let child = p.add_track("child");
        let b = p.add_track("b");
        set_parent(&mut p, child, Some(folder)).unwrap();
        let names = |p: &Project| p.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        move_tracks(&mut p, &[b], a, false);
        assert_eq!(names(&p), ["b", "a", "folder", "child"]);
        move_tracks(&mut p, &[folder], b, false);
        assert_eq!(names(&p), ["folder", "child", "b", "a"]);
        move_tracks(&mut p, &[a], child, true);
        assert_eq!(names(&p), ["folder", "child", "a", "b"]);
        assert_eq!(p.track(a).unwrap().parent, Some(folder), "joins the folder");
        move_tracks(&mut p, &[a, b], folder, false);
        assert_eq!(names(&p), ["a", "b", "folder", "child"]);
        assert_eq!(p.track(a).unwrap().parent, None);
        move_tracks(&mut p, &[folder], child, false);
        assert_eq!(names(&p), ["a", "b", "folder", "child"], "not into itself");
    }

    #[test]
    fn tracks_enter_a_folder_in_their_order() {
        let mut p = Project::new("t", 48_000);
        let a = p.add_track("a");
        let b = p.add_track("b");
        let c = p.add_track("c");
        let bus = add_bus(&mut p, "bus");
        let names = |p: &Project| p.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        // In the order they were selected, last to first.
        set_parents(&mut p, &[c, a, b], Some(bus)).unwrap();
        assert_eq!(names(&p), ["bus", "a", "b", "c"]);
        let d = p.add_track("d");
        set_parents(&mut p, &[d, b], Some(bus)).unwrap();
        assert_eq!(names(&p), ["bus", "a", "b", "c", "d"], "after the contents");
        set_parents(&mut p, &[a, c], None).unwrap();
        assert_eq!(p.track(a).unwrap().parent, None);
        assert_eq!(p.track(b).unwrap().parent, Some(bus));
    }

    #[test]
    fn a_new_bus_receives_the_selection_where_its_first_track_was() {
        let mut p = Project::new("t", 48_000);
        let a = p.add_track("a");
        let kick = p.add_track("kick");
        let snare = p.add_track("snare");
        let drums = new_bus(&mut p, &[snare, kick], "Drums").unwrap();
        let names = |p: &Project| p.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&p), ["a", "Drums", "kick", "snare"]);
        assert_eq!(p.track(drums).unwrap().kind, TrackKind::Bus);
        assert_eq!(p.track(kick).unwrap().parent, Some(drums));
        let all = new_bus(&mut p, &[drums, snare, a], "All").unwrap();
        assert_eq!(names(&p), ["All", "a", "Drums", "kick", "snare"]);
        assert_eq!(
            p.track(snare).unwrap().parent,
            Some(drums),
            "stays in its selected bus"
        );
        assert_eq!(p.track(drums).unwrap().parent, Some(all));
        assert_eq!(
            new_bus(&mut p, &[], "None"),
            Err(RoutingError::UnknownTrack)
        );
    }

    #[test]
    fn sends_move_copy_and_change_destination_keeping_their_settings() {
        let mut p = Project::new("t", 48_000);
        let a = p.add_track("a");
        let b = p.add_track("b");
        let (verb, delay, other) = (
            add_bus(&mut p, "verb"),
            add_bus(&mut p, "delay"),
            add_bus(&mut p, "other"),
        );
        add_send(&mut p, a, verb).unwrap();
        add_send(&mut p, a, delay).unwrap();
        if let Some(s) = p
            .track_mut(a)
            .unwrap()
            .sends
            .iter_mut()
            .find(|s| s.target == verb)
        {
            (s.gain_db, s.pre_fader) = (-6.0, true);
        }
        let targets = |p: &Project, t| {
            p.track(t)
                .unwrap()
                .sends
                .iter()
                .map(|s| s.target)
                .collect::<Vec<_>>()
        };
        move_send(&mut p, a, delay, Some(verb));
        assert_eq!(targets(&p, a), [delay, verb]);
        copy_send(&mut p, a, verb, b).unwrap();
        let copied = &p.track(b).unwrap().sends[0];
        assert_eq!(
            (copied.target, copied.gain_db, copied.pre_fader),
            (verb, -6.0, true)
        );
        retarget_send(&mut p, a, verb, other).unwrap();
        assert_eq!(targets(&p, a), [delay, other]);
        assert_eq!(p.track(a).unwrap().sends[1].gain_db, -6.0);
        assert_eq!(
            retarget_send(&mut p, a, other, delay),
            Err(RoutingError::Duplicate)
        );
    }

    #[test]
    fn the_outputs_of_an_instrument_follow_it() {
        let (mut p, a, b, bus) = project();
        set_parent(&mut p, a, Some(bus)).unwrap();
        let drums = add_insert(&mut p, Channel::Track(a), "clap:drums", BTreeMap::new()).unwrap();
        let output = |channel| PluginOutput {
            insert: drums,
            channel,
            stereo: true,
        };
        let hats = add_output(&mut p, a, output(2), "Hats").unwrap();
        let kick = add_output(&mut p, a, output(0), "Kick").unwrap();
        assert_eq!(add_output(&mut p, a, output(0), "Again"), None);
        assert_eq!(add_output(&mut p, b, output(4), "Elsewhere"), None);
        // Below it in the plugin's order, routed as it is.
        let place = |id| p.tracks.iter().position(|t| t.id == id).unwrap();
        assert_eq!((place(kick), place(hats)), (place(a) + 1, place(a) + 2));
        assert_eq!(p.track(kick).unwrap().parent, Some(bus));
        assert_eq!(output_strips(&p, a), [kick, hats]);
        assert_eq!(output_source(&p, hats), Some(a));
        assert_eq!(output_source(&p, a), None);
        // No loop back into the instrument.
        assert_eq!(add_send(&mut p, kick, a), Err(RoutingError::Cycle));
        // Muted and soloed with it, or soloed alone.
        p.track_mut(a).unwrap().mute = true;
        assert!(effective_gain(&p, kick).1);
        p.track_mut(a).unwrap().mute = false;
        assert!(!effective_gain(&p, kick).1);
        p.track_mut(a).unwrap().solo = true;
        let heard = solo_audible(&p).unwrap();
        assert!(heard.heard(kick) && heard.heard(hats) && !heard.heard(b));
        p.track_mut(a).unwrap().solo = false;
        p.track_mut(kick).unwrap().solo = true;
        let heard = solo_audible(&p).unwrap();
        assert!(heard.heard(kick) && !heard.heard(hats) && !heard.heard(a));
        p.track_mut(kick).unwrap().solo = false;
        // A copy of the instrument has outputs of its own.
        let copy = crate::edit::duplicate_track(&mut p, a).unwrap();
        let strips = output_strips(&p, copy);
        let channels: Vec<u32> = strips
            .iter()
            .map(|&s| p.track(s).unwrap().plugin_output.unwrap().channel)
            .collect();
        assert_eq!(channels, [0, 2]);
        assert_eq!(output_strips(&p, a), [kick, hats]);
        // A strip routed elsewhere stays there in the copy, and one copied alone is a plain bus.
        let other = add_bus(&mut p, "Other");
        set_parent(&mut p, hats, Some(other)).unwrap();
        let again = crate::edit::duplicate_track(&mut p, a).unwrap();
        let parents: Vec<_> = output_strips(&p, again)
            .iter()
            .map(|&s| p.track(s).unwrap().parent)
            .collect();
        assert_eq!(parents, [Some(bus), Some(other)]);
        p.remove_track(again);
        let alone = crate::edit::duplicate_track(&mut p, kick).unwrap();
        assert_eq!(p.track(alone).unwrap().plugin_output, None);
        p.remove_track(alone);
        set_parent(&mut p, hats, Some(bus)).unwrap();
        // Selected with the instrument, they are copied once.
        let count = p.tracks.len();
        let copies = crate::edit::duplicate_tracks(&mut p, &[kick, a, hats]);
        assert_eq!((copies.len(), p.tracks.len()), (1, count + 3));
        p.remove_track(copies[0]);
        // In a branch of a parallel chain, the plugin keeps them.
        let chain = add_parallel(&mut p, Channel::Track(a), 0).unwrap();
        move_within(&mut p, Channel::Track(a), drums, (Some((chain, 1)), 0)).unwrap();
        assert_eq!(output_strips(&p, a).len(), 2);
        assert_eq!(output_source(&p, kick), Some(a));
        let more = add_output(&mut p, a, output(6), "More").unwrap();
        let copy_in_branch = crate::edit::duplicate_track(&mut p, a).unwrap();
        assert_eq!(output_strips(&p, copy_in_branch).len(), 3);
        p.remove_track(copy_in_branch);
        remove_output(&mut p, drums, 6);
        assert!(p.track(more).is_none());
        move_within(&mut p, Channel::Track(a), drums, (None, 0)).unwrap();
        remove_insert(&mut p, Channel::Track(a), chain);
        // Out of the mix, heard through a send: so is a new output.
        add_send(&mut p, a, b).unwrap();
        p.track_mut(a).unwrap().master_send = false;
        let sent = add_output(&mut p, a, output(6), "Sent").unwrap();
        let strip = p.track(sent).unwrap();
        assert!(!strip.master_send && strip.sends[0].target == b);
        remove_output(&mut p, drums, 6);
        p.track_mut(a).unwrap().master_send = true;
        remove_send(&mut p, a, b);
        // Gone with the plugin, and back when that is undone.
        let mut history = crate::History::new(p);
        history.edit("Remove", |p| remove_insert(p, Channel::Track(a), drums));
        assert!(history.project().track(kick).is_none());
        assert_eq!(output_strips(history.project(), copy).len(), 2);
        history.undo();
        assert_eq!(output_strips(history.project(), a), [kick, hats]);
        history.edit("Remove track", |p| {
            p.remove_track(a);
        });
        assert!(history.project().track(hats).is_none());
        history.undo();
        // Moved to the track its outputs lead to: they cannot.
        history.edit("Move", |p| {
            place_insert(
                p,
                (Channel::Track(a), drums),
                (Channel::Track(bus), false, 0),
                false,
            );
        });
        assert!(output_strips(history.project(), bus).is_empty());
    }

    #[test]
    fn a_soloed_bus_keeps_the_reverb_of_its_tracks() {
        let (mut p, a, b, bus) = project();
        set_parent(&mut p, a, Some(bus)).unwrap();
        let reverb = add_bus(&mut p, "reverb");
        add_send(&mut p, a, reverb).unwrap();
        p.track_mut(bus).unwrap().solo = true;
        let heard = solo_audible(&p).unwrap();
        assert!(heard.audible.contains(&a) && heard.audible.contains(&reverb));
        assert!(!heard.heard(b));
    }

    #[test]
    fn a_moved_parallel_chain_keeps_the_automation_of_its_branches() {
        let (mut p, a, b, _) = project();
        let (from, to) = (Channel::Track(a), Channel::Track(b));
        let parallel = add_parallel(&mut p, from, 0).unwrap();
        let eq = add_insert(&mut p, from, "eq", BTreeMap::new()).unwrap();
        move_within(&mut p, from, eq, (Some((parallel, 0)), 0)).unwrap();
        let lane = AutomationLane::new(AutomationTarget::Param {
            insert: eq,
            param: "b1_gain".into(),
        });
        p.track_mut(a).unwrap().automation.push(lane);
        place_insert(&mut p, (from, parallel), (to, false, 0), false).unwrap();
        assert!(p.track(a).unwrap().automation.is_empty());
        assert!(p.track(b).unwrap().automation[0].target.is_param_of(eq));
    }
}
