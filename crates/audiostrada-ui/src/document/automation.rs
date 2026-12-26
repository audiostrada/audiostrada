//! Automation as it is written, held and read back: the lanes behind the controls.

use super::*;
use audiostrada_core::automation::sampled;

/// Automation being written for one control.
#[derive(Debug)]
pub(super) struct Writer {
    pub(super) mode: AutomationMode,
    pub(super) value: f32,
    pub(super) held: bool,
    /// Project time of the last written point.
    pub(super) last: u64,
    pub(super) start: u64,
    /// The lane before writing (return point).
    pub(super) original: Vec<AutomationPoint>,
    /// Control value when the touch started (Trim).
    pub(super) base: f32,
}

/// Delay after a Touch release before returning to the existing automation.
const RETURN_SECONDS: f64 = 0.05;

/// Range used to clamp trimmed values.
fn target_range(target: &AutomationTarget) -> (f32, f32) {
    match target {
        AutomationTarget::Gain | AutomationTarget::Send(_) => (-120.0, 24.0),
        AutomationTarget::Pan => (-1.0, 1.0),
        AutomationTarget::Mute => (0.0, 1.0),
        AutomationTarget::Param { .. } => (f32::MIN, f32::MAX),
    }
}

/// The automation lanes of a channel.
fn lanes_of(project: &Project, channel: Channel) -> &[AutomationLane] {
    match channel {
        Channel::Master => &project.master.automation,
        Channel::Track(id) => project.track(id).map_or(&[], |t| t.automation.as_slice()),
        Channel::Clip(c) => {
            audiostrada_core::edit::clip(project, c).map_or(&[], |c| c.automation.as_slice())
        }
    }
}

/// The lane of `target` on a channel, created if missing.
fn lane_in<'a>(
    project: &'a mut Project,
    channel: Channel,
    target: &AutomationTarget,
) -> Option<&'a mut AutomationLane> {
    let lanes = match channel {
        Channel::Master => &mut project.master.automation,
        Channel::Track(id) => &mut project.track_mut(id)?.automation,
        Channel::Clip(_) => return None,
    };
    if let Some(i) = lanes.iter().position(|l| &l.target == target) {
        return lanes.get_mut(i);
    }
    lanes.push(AutomationLane::new(target.clone()));
    lanes.last_mut()
}

impl Document {
    pub fn automation_mode(&self, channel: Channel) -> AutomationMode {
        match channel {
            Channel::Master => self.project().master.automation_mode,
            Channel::Track(id) => self
                .project()
                .track(id)
                .map_or(AutomationMode::Off, |t| t.automation_mode),
            // A clip's lanes play as its track's do.
            Channel::Clip(_) => channel
                .track(self.project())
                .and_then(|t| self.project().track(t))
                .map_or(AutomationMode::Off, |t| t.automation_mode),
        }
    }

    /// True when a lane drives this control.
    pub fn automation_active(&self, channel: Channel, target: &AutomationTarget) -> bool {
        self.automation_mode(channel) != AutomationMode::Off
            && lanes_of(self.project(), channel)
                .iter()
                .any(|l| &l.target == target && l.enabled && !l.points.is_empty())
    }

    /// Value to show for an automated control: held or written value, else the lane at the
    /// playhead. `None` when the control is not automated.
    pub fn automation_value(&self, channel: Channel, target: &AutomationTarget) -> Option<f32> {
        let key = (channel, target.clone());
        if let Some(w) = self.writers.get(&key) {
            return Some(w.value);
        }
        if let Some(&v) = self.held.get(&key) {
            return Some(v);
        }
        if !self.automation_active(channel, target) {
            return None;
        }
        let mut position = self.player.position();
        // A clip's lanes count from the start of its content.
        if let Channel::Clip(c) = channel
            && let Some(clip) = audiostrada_core::edit::clip(self.project(), c)
        {
            position = (position + clip.offset).saturating_sub(clip.start);
        }
        lanes_of(self.project(), channel)
            .iter()
            .find(|l| &l.target == target)
            .and_then(|l| l.value_at(position))
    }

    /// A control moved (`Some`) or was released (`None`). Returns true when automation took
    /// the change (written or overriding the lane); false means it is a static edit.
    pub fn automation_gesture(
        &mut self,
        channel: Channel,
        target: &AutomationTarget,
        value: Option<f32>,
    ) -> bool {
        let key = (channel, target.clone());
        let project = self.history.project().clone();
        let Some(value) = value else {
            if let Some(w) = self.writers.get_mut(&key) {
                w.held = false;
                if matches!(w.mode, AutomationMode::Touch | AutomationMode::Trim) {
                    self.finish_writer(&key, true);
                }
                return true;
            }
            if self.held.remove(&key).is_some() {
                self.player.set_override(&project, channel, target, None);
                return true;
            }
            return false;
        };
        if let Some(w) = self.writers.get_mut(&key) {
            w.value = value;
            w.held = true;
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        let mode = self.automation_mode(channel);
        let playing = self.player.engine().playing();
        let active = self.automation_active(channel, target);
        // A clip's lanes are drawn, not written during playback.
        let offered = match target {
            AutomationTarget::Param { insert, param } => {
                routing::find_insert(&project, channel, *insert)
                    .is_none_or(|i| crate::effect_editors::automatable(&i.effect, &i.params, param))
            }
            _ => true,
        };
        let writable = offered && !matches!(channel, Channel::Clip(_));
        if writable && playing && mode.writes() && (mode != AutomationMode::Trim || active) {
            let now = self.player.position();
            let original = lanes_of(&project, channel)
                .iter()
                .find(|l| &l.target == target)
                .map(|l| l.points.clone())
                .unwrap_or_default();
            let (before, shape) = sampled(&original, now).unwrap_or((value, CurveShape::Linear));
            self.history
                .edit_merged(tr("Write automation"), "automation-write", |p| {
                    if let Some(lane) = lane_in(p, channel, target) {
                        lane.add(now, before, shape);
                    }
                });
            // Playback may have started with the control in hand.
            self.held.remove(&key);
            self.writers.insert(
                key,
                Writer {
                    mode,
                    value,
                    held: true,
                    last: now,
                    start: now,
                    original,
                    base: before,
                },
            );
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        if active {
            self.held.insert(key, value);
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        false
    }

    /// The merge key of a gesture's own edits, `key` unless automation is being written: both
    /// then make one undo step, instead of one each at every frame.
    pub(crate) fn gesture_key<'a>(&self, key: &'a str) -> &'a str {
        if self.writers.is_empty() {
            key
        } else {
            "automation-write"
        }
    }

    /// Stops writing a control, adding a return to the previous automation if asked.
    fn finish_writer(&mut self, key: &(Channel, AutomationTarget), return_point: bool) {
        let Some(w) = self.writers.remove(key) else {
            return;
        };
        let (channel, target) = key;
        let rate = f64::from(self.project().sample_rate);
        let back = w.last + (RETURN_SECONDS * rate) as u64;
        // What Trim leaves is always followed by the curve as it was.
        let returned = (return_point || w.mode == AutomationMode::Trim)
            .then(|| sampled(&w.original, back))
            .flatten();
        let (min, max) = target_range(target);
        let tolerance = if max - min < 1e6 {
            (max - min) * 0.002
        } else {
            0.001
        };
        self.history
            .edit_merged(tr("Write automation"), "automation-write", |p| {
                if let Some(lane) = lane_in(p, *channel, target) {
                    if let Some((value, shape)) = returned {
                        lane.add(back, value, shape);
                    }
                    lane.thin(w.start + 1, w.last.saturating_sub(1), tolerance);
                }
            });
        let project = self.history.project().clone();
        self.player.set_override(&project, *channel, target, None);
        if self.writers.is_empty() {
            self.history.end_gesture();
        }
    }

    /// Advances automation writing with the transport.
    pub(super) fn poll_automation(&mut self) {
        let playing = self.player.engine().playing();
        let now = self.player.position();
        if playing && !self.was_playing {
            // Write mode: every lane of the track is written from the start of playback.
            let project = self.history.project().clone();
            let tracks = project.tracks.iter().map(|t| Channel::Track(t.id));
            for channel in tracks.chain([Channel::Master]) {
                if self.automation_mode(channel) != AutomationMode::Write {
                    continue;
                }
                for lane in lanes_of(&project, channel).iter().filter(|l| l.enabled) {
                    let key = (channel, lane.target.clone());
                    if self.writers.contains_key(&key) {
                        continue;
                    }
                    // A lane still empty is written at what its control is set to.
                    let value = lane.value_at(now);
                    let Some(value) = value.or_else(|| self.control_value(channel, &lane.target))
                    else {
                        continue;
                    };
                    self.writers.insert(
                        key,
                        Writer {
                            mode: AutomationMode::Write,
                            value,
                            held: false,
                            last: now,
                            start: now,
                            original: lane.points.clone(),
                            base: value,
                        },
                    );
                    self.player
                        .set_override(&project, channel, &lane.target, Some(value));
                }
            }
        }
        if playing {
            let mut edits = Vec::new();
            for ((channel, target), w) in &mut self.writers {
                if now < w.last {
                    // Loop wrap: continue from the loop start.
                    w.last = now;
                    w.start = now;
                    continue;
                }
                if now > w.last {
                    edits.push((
                        *channel,
                        target.clone(),
                        w.last,
                        now,
                        w.value,
                        (w.mode == AutomationMode::Trim)
                            .then(|| (w.original.clone(), w.value - w.base)),
                    ));
                    w.last = now;
                }
            }
            if !edits.is_empty() {
                self.history
                    .edit_merged(tr("Write automation"), "automation-write", |p| {
                        for (channel, target, from, to, value, trimmed) in edits {
                            let (min, max) = target_range(&target);
                            if let Some(lane) = lane_in(p, channel, &target) {
                                match trimmed {
                                    Some((original, delta)) => {
                                        lane.trim(&original, (from, to), delta, (min, max));
                                    }
                                    None => lane.write(from, to, value),
                                }
                            }
                        }
                    });
            }
        } else if self.was_playing {
            let keys: Vec<_> = self.writers.keys().cloned().collect();
            for key in keys {
                self.finish_writer(&key, false);
            }
            self.history.end_gesture();
        }
        self.was_playing = playing;
    }

    /// Sets a control's own value (not automation), merging continuous changes.
    pub fn set_static(&mut self, channel: Channel, target: &AutomationTarget, value: f32) {
        let key = format!("control:{channel:?}:{target:?}");
        self.history
            .edit_merged(tr("Change control"), &key, |p| match (channel, target) {
                (Channel::Master, AutomationTarget::Gain) => p.master.gain_db = value,
                (Channel::Track(t), AutomationTarget::Gain) => {
                    if let Some(t) = p.track_mut(t) {
                        t.gain_db = value;
                    }
                }
                (Channel::Track(t), AutomationTarget::Pan) => {
                    if let Some(t) = p.track_mut(t) {
                        t.pan = value.clamp(-1.0, 1.0);
                    }
                }
                (Channel::Track(t), AutomationTarget::Mute) => {
                    if let Some(t) = p.track_mut(t) {
                        t.mute = value >= 0.5;
                    }
                }
                (Channel::Track(t), AutomationTarget::Send(to)) => {
                    if let Some(s) = p
                        .track_mut(t)
                        .and_then(|t| t.sends.iter_mut().find(|s| s.target == *to))
                    {
                        s.gain_db = value;
                    }
                }
                (_, AutomationTarget::Param { insert, param }) => {
                    audiostrada_core::routing::set_insert_param(p, channel, *insert, param, value);
                }
                _ => {}
            });
    }

    /// What a control is at now: its automation where it plays, else its own value.
    pub(super) fn control_value(&self, channel: Channel, target: &AutomationTarget) -> Option<f32> {
        if let Some(v) = self.automation_value(channel, target) {
            return Some(v);
        }
        let project = self.project();
        match (channel, target) {
            (Channel::Master, AutomationTarget::Gain) => Some(project.master.gain_db),
            (Channel::Track(t), AutomationTarget::Gain) => project.track(t).map(|t| t.gain_db),
            (Channel::Track(t), AutomationTarget::Pan) => project.track(t).map(|t| t.pan),
            (Channel::Track(t), AutomationTarget::Send(to)) => project
                .track(t)?
                .sends
                .iter()
                .find(|s| s.target == *to)
                .map(|s| s.gain_db),
            (_, AutomationTarget::Param { insert, param }) => {
                let insert = audiostrada_core::routing::find_insert(project, channel, *insert)?;
                insert.params.get(param.as_str()).copied().or_else(|| {
                    let info = audiostrada_dsp::info(&insert.effect)?;
                    info.params
                        .iter()
                        .find(|p| p.id == param)
                        .map(|p| p.default)
                })
            }
            _ => None,
        }
    }
}
