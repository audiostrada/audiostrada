//! MIDI controllers driving the project: learned controls, presets stepped through, and the
//! knobs of a hardware synthesizer on the instrument played.

use super::*;

/// Standard sound controllers (GM2) and the synth parameter each one turns.
const SYNTH_CONTROLLERS: &[(u8, &str)] = &[
    (74, "cutoff"),
    (71, "resonance"),
    (73, "attack"),
    (75, "decay"),
    (72, "release"),
    (7, "volume"),
];

/// The value a controller gives a control of `min` to `max` that is at `now`: moved by as much
/// as the controller turned since its last message (`delta`, in 127ths), so that an endless
/// encoder never makes it jump; `None` at its first message, which only tells where it is.
/// Without a value to start from, the control goes where the controller is (`value`, 0 to
/// 127). Along the knob's own curve for a built-in effect's parameter (times and frequencies
/// on a logarithmic scale), so that the controller turns as the knob does.
pub(super) fn turned(
    (effect, param): (Option<&str>, &str),
    (min, max): (f32, f32),
    now: Option<f32>,
    value: u8,
    delta: Option<i16>,
) -> Option<f32> {
    use crate::effect_editors::{from_unit, to_unit};
    let info = effect
        .and_then(audiostrada_dsp::info)
        .and_then(|i| i.params.iter().find(|p| p.id == param))
        .filter(|p| p.min == min && p.max == max);
    let unit = |v: f32| {
        let t = match info {
            Some(p) => to_unit(p, v),
            None if max != min => (v - min) / (max - min),
            None => 0.0,
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let value_at = |t: f32| match info {
        Some(p) => from_unit(p, t),
        None => min + (max - min) * t,
    };
    match (now, delta) {
        (Some(now), Some(delta)) => Some(value_at(
            (unit(now) + f32::from(delta) / 127.0).clamp(0.0, 1.0),
        )),
        (Some(_), None) => None,
        (None, _) => Some(value_at(f32::from(value) / 127.0)),
    }
}

/// What MIDI asks of an insert's presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetStep {
    Next,
    Previous,
    /// The preset at this place in the menu, from 0 (a program change).
    Number(u8),
}

impl PresetStep {
    /// The names a MIDI mapping gives the presets' arrows, as parameters of the insert.
    pub const NEXT: &str = "@preset-next";
    pub const PREVIOUS: &str = "@preset-previous";

    fn of_param(param: &str) -> Option<Self> {
        match param {
            Self::NEXT => Some(Self::Next),
            Self::PREVIOUS => Some(Self::Previous),
            _ => None,
        }
    }
}

impl Document {
    /// Waits for the next MIDI controller moved to map it to a control.
    pub fn learn(&mut self, channel: Channel, target: AutomationTarget, min: f32, max: f32) {
        self.learning = Some((channel, target, min, max));
        self.messages
            .push(tr("MIDI learn: move a controller").into());
    }

    /// The kind of effect and the parameter an effect's control stands for: what a controller
    /// learned on it turns in every project.
    fn kind_of(&self, channel: Channel, target: &AutomationTarget) -> Option<(String, String)> {
        let AutomationTarget::Param { insert, param } = target else {
            return None;
        };
        audiostrada_core::routing::find_insert(self.project(), channel, *insert)
            .map(|i| (i.effect.clone(), param.clone()))
    }

    /// The effects of a kind the player plays: on the armed tracks, else on the tracks
    /// selected (the master's when it is selected).
    fn played_inserts(&self, effect: &str) -> Vec<(Channel, audiostrada_core::InsertId)> {
        let project = self.project();
        let of = |channel: Channel, inserts: &[audiostrada_core::Insert]| {
            inserts
                .iter()
                .filter(|i| i.effect == effect)
                .map(|i| (channel, i.id))
                .collect::<Vec<_>>()
        };
        let armed: Vec<_> = project
            .tracks
            .iter()
            .filter(|t| t.armed)
            .flat_map(|t| of(Channel::Track(t.id), &t.inserts))
            .collect();
        if !armed.is_empty() {
            return armed;
        }
        let mut selected: Vec<_> = self
            .track_selection
            .iter()
            .filter_map(|&id| project.track(id))
            .flat_map(|t| of(Channel::Track(t.id), &t.inserts))
            .collect();
        if self.master_selected {
            selected.extend(of(Channel::Master, &project.master.inserts));
        }
        selected
    }

    /// Controller mapped to a control: (channel, controller).
    pub fn mapping(&self, channel: Channel, target: &AutomationTarget) -> Option<(u8, u8)> {
        if let Some((effect, param)) = self.kind_of(channel, target)
            && let Some(learned) = crate::midi_learn::with(|s| s.of(&effect, &param))
        {
            return Some(learned);
        }
        let track = channel.track(self.project());
        self.project()
            .midi_map
            .iter()
            .find(|m| m.track == track && &m.target == target)
            .map(|m| (m.channel, m.controller))
    }

    pub fn forget_mapping(&mut self, channel: Channel, target: &AutomationTarget) {
        if let Some((effect, param)) = self.kind_of(channel, target) {
            crate::midi_learn::change(|s| s.forget(&effect, &param));
        }
        let track = channel.track(self.project());
        self.history.edit(tr("Forget MIDI mapping"), |p| {
            p.midi_map
                .retain(|m| !(m.track == track && &m.target == target));
        });
    }

    /// The preset changes MIDI asked for since the last call.
    pub fn take_preset_steps(&mut self) -> Vec<(Channel, audiostrada_core::InsertId, PresetStep)> {
        std::mem::take(&mut self.preset_steps)
    }

    /// A controller's value, and whether it presses a button: it rises past the middle, or
    /// comes high again after a pause (buttons that send only their pressed value).
    fn press(&mut self, midi_channel: u8, controller: u8, value: u8) -> bool {
        let now = std::time::Instant::now();
        let last = self
            .pressed
            .insert((midi_channel, controller), (value, now));
        value >= 64
            && last.is_none_or(|(before, at)| {
                before < 64 || now.duration_since(at) > std::time::Duration::from_millis(250)
            })
    }

    /// A program change: the built-in instruments of the armed tracks take that preset.
    fn program_change(&mut self, program: u8) {
        let steps: Vec<_> = self
            .project()
            .tracks
            .iter()
            .filter(|t| t.armed)
            .filter_map(|t| {
                let first = t.inserts.first()?;
                audiostrada_dsp::info(&first.effect)
                    .is_some_and(|i| i.instrument)
                    .then_some((Channel::Track(t.id), first.id, PresetStep::Number(program)))
            })
            .collect();
        self.preset_steps.extend(steps);
    }

    /// Applies MIDI controllers to their mapped controls, or maps one when learning.
    pub(super) fn poll_controllers(&mut self) {
        let mut moves = Vec::new();
        let mut programs = Vec::new();
        self.controllers.drain(|data, _| {
            let event = audiostrada_midi::MidiEvent { time: 0, data };
            if let Some((controller, value)) = event.as_control() {
                moves.push((event.channel(), controller, value));
            } else if data[0] & 0xF0 == 0xC0 {
                programs.push(data[1] & 0x7F);
            }
        });
        for program in programs {
            self.program_change(program);
        }
        for (midi_channel, controller, value) in moves {
            let before = self.pressed.get(&(midi_channel, controller)).map(|p| p.0);
            let delta = before.map(|b| i16::from(value) - i16::from(b));
            let pressed = self.press(midi_channel, controller, value);
            if let Some((channel, target, min, max)) = self.learning.take() {
                let track = channel.track(self.project());
                // An effect's parameter is learned for every project, by the kind of effect;
                // the mixer's controls (faders, pans, sends) for this project.
                let kind = self.kind_of(channel, &target);
                let project_has = |m: &audiostrada_core::MidiMapping| {
                    (m.channel == midi_channel && m.controller == controller)
                        || (m.track == track && m.target == target)
                };
                match kind {
                    Some((effect, param)) => {
                        crate::midi_learn::change(|s| {
                            s.learn(crate::midi_learn::Learned {
                                channel: midi_channel,
                                controller,
                                effect,
                                param,
                                min,
                                max,
                            });
                        });
                        if self.project().midi_map.iter().any(project_has) {
                            self.history.edit(tr("MIDI learn"), |p| {
                                p.midi_map.retain(|m| !project_has(m));
                            });
                        }
                    }
                    None => {
                        crate::midi_learn::change(|s| {
                            s.forget_controller(midi_channel, controller)
                        });
                        let mapping = audiostrada_core::MidiMapping {
                            channel: midi_channel,
                            controller,
                            track,
                            target: target.clone(),
                            min,
                            max,
                        };
                        self.history.edit(tr("MIDI learn"), |p| {
                            p.midi_map.retain(|m| !project_has(m));
                            p.midi_map.push(mapping);
                        });
                    }
                }
                self.messages.push(trf!(
                    "Mapped controller {controller} (channel {channel})",
                    controller = controller,
                    channel = midi_channel + 1
                ));
                continue;
            }
            let mapped: Vec<_> = self
                .project()
                .midi_map
                .iter()
                .filter(|m| m.channel == midi_channel && m.controller == controller)
                .cloned()
                .collect();
            let learned = crate::midi_learn::with(|s| s.turned_by(midi_channel, controller));
            if mapped.is_empty() && learned.is_empty() {
                self.play_synth_controller(controller, value, delta);
            }
            // What was learned for every project turns its parameter on the effects of that
            // kind the player plays.
            for l in learned {
                for (channel, insert) in self.played_inserts(&l.effect) {
                    if let Some(step) = PresetStep::of_param(&l.param) {
                        if pressed {
                            self.preset_steps.push((channel, insert, step));
                        }
                        continue;
                    }
                    let target = AutomationTarget::Param {
                        insert,
                        param: l.param.clone(),
                    };
                    let now = self.control_value(channel, &target);
                    let range = (l.min, l.max);
                    let Some(v) = turned((Some(&l.effect), &l.param), range, now, value, delta)
                    else {
                        continue;
                    };
                    if !self.automation_gesture(channel, &target, Some(v)) {
                        self.set_static(channel, &target, v);
                    }
                }
            }
            for m in mapped {
                let channel = m.track.map_or(Channel::Master, Channel::Track);
                // A button stepping an insert's presets.
                if let AutomationTarget::Param { insert, param } = &m.target
                    && let Some(step) = PresetStep::of_param(param)
                {
                    if pressed {
                        self.preset_steps.push((channel, *insert, step));
                    }
                    continue;
                }
                // A button switches as it is pressed and let go.
                let now = match m.target {
                    AutomationTarget::Mute => None,
                    _ => self.control_value(channel, &m.target),
                };
                let range = (m.min, m.max);
                let v = match &m.target {
                    AutomationTarget::Param { insert, param } => {
                        let effect = audiostrada_core::routing::find_insert(
                            self.project(),
                            channel,
                            *insert,
                        )
                        .map(|i| i.effect.clone());
                        turned((effect.as_deref(), param), range, now, value, delta)
                    }
                    _ => turned((None, ""), range, now, value, delta),
                };
                let Some(v) = v else {
                    continue;
                };
                if !self.automation_gesture(channel, &m.target, Some(v)) {
                    self.set_static(channel, &m.target, v);
                }
            }
        }
    }

    /// A keyboard's standard sound controllers on the built-in synth of the armed tracks, when
    /// no control was mapped to them.
    fn play_synth_controller(&mut self, controller: u8, value: u8, delta: Option<i16>) {
        let Some(&(_, id)) = SYNTH_CONTROLLERS.iter().find(|(cc, _)| *cc == controller) else {
            return;
        };
        let Some(param) =
            audiostrada_dsp::info("synth").and_then(|i| i.params.iter().find(|p| p.id == id))
        else {
            return;
        };
        let synths: Vec<(TrackId, audiostrada_core::InsertId)> = self
            .project()
            .tracks
            .iter()
            .filter(|t| t.armed)
            .filter_map(|t| {
                let first = t.inserts.first()?;
                let mpe = first.params.get("mpe").is_some_and(|&m| m >= 0.5);
                // In MPE mode CC 74 shapes each note instead.
                (first.effect == "synth" && !first.bypass && !(mpe && controller == 74))
                    .then_some((t.id, first.id))
            })
            .collect();
        for (track, insert) in synths {
            let channel = Channel::Track(track);
            let target = AutomationTarget::Param {
                insert,
                param: id.to_owned(),
            };
            let now = self.control_value(channel, &target);
            let range = (param.min, param.max);
            let Some(v) = turned((Some("synth"), id), range, now, value, delta) else {
                continue;
            };
            if !self.automation_gesture(channel, &target, Some(v)) {
                self.set_static(channel, &target, v);
            }
        }
    }
}
