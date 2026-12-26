//! What a fader or an encoder of a control surface sets: a level, a pan, a send or a parameter
//! of an effect, read, moved and shown the same way.

use audiostrada_core::automation::AutomationTarget;
use audiostrada_core::groups;
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{InsertId, TrackId};
use audiostrada_dsp::ParamInfo;
use audiostrada_midi::mackie;

use crate::document::Document;
use crate::effect_editors::{automatable, format_value, from_unit, to_unit};
use crate::i18n::tr;
use crate::mixer;
use crate::trf;
use crate::widgets::{fader_db, fader_position};

/// All the surface's moves held together make one undo step.
const GESTURE: &str = "surface";
/// One step of an encoder, as a share of the range; four times less with Shift.
const STEP: f32 = 0.01;

#[derive(Clone, Debug, PartialEq)]
pub struct Aim {
    pub channel: Channel,
    pub target: AutomationTarget,
}

/// A parameter of the effect the encoders set.
#[derive(Clone, Debug)]
pub struct Param {
    pub id: String,
    pub name: String,
    min: f32,
    max: f32,
    default: f32,
    stepped: bool,
    info: Option<&'static ParamInfo>,
}

impl Param {
    fn share(&self, v: f32) -> f32 {
        let t = match self.info {
            Some(p) => to_unit(p, v),
            None => (v - self.min) / (self.max - self.min),
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn at_share(&self, t: f32) -> f32 {
        let v = match self.info {
            Some(p) => from_unit(p, t),
            None => self.min + (self.max - self.min) * t,
        };
        if self.counted() { v.round() } else { v }
    }

    /// It goes by whole numbers. A VST3's steps are parts of one that it does not tell.
    fn counted(&self) -> bool {
        self.stepped && self.max - self.min >= 1.0 && (self.info.is_some() || self.max > 1.0)
    }

    fn turned(&self, v: f32, steps: i32, fine: bool) -> f32 {
        if self.counted() {
            return (v.round() + steps as f32).clamp(self.min, self.max);
        }
        let step = if self.stepped { 2.0 * STEP } else { STEP };
        self.at_share(
            (self.share(v) + steps as f32 * if fine { step / 4.0 } else { step }).clamp(0.0, 1.0),
        )
    }

    /// Pushed: a switch turns over, a choice goes to the next one, the rest to its default.
    fn pushed(&self, v: f32) -> f32 {
        match (self.stepped, self.counted()) {
            (true, true) if v.round() >= self.max => self.min,
            (true, true) => v.round() + 1.0,
            (true, false) if self.share(v) >= 0.5 => self.min,
            (true, false) => self.max,
            _ => self.default,
        }
    }
}

/// The parameters of an insert worth a knob; none for a plugin not loaded yet.
pub fn params(doc: &mut Document, channel: Channel, insert: InsertId) -> Vec<Param> {
    let Some(ins) = routing::find_insert(doc.project(), channel, insert) else {
        return Vec::new();
    };
    if let Some(info) = audiostrada_dsp::info(&ins.effect) {
        return info
            .params
            .iter()
            .filter(|p| automatable(&ins.effect, &ins.params, p.id))
            .map(|p| Param {
                id: p.id.to_owned(),
                name: tr(p.name).to_owned(),
                min: p.min,
                max: p.max,
                default: p.default,
                stepped: p.stepped(),
                info: Some(p),
            })
            .collect();
    }
    let Some(plugin) = doc.player_mut().plugin(channel, insert) else {
        return Vec::new();
    };
    let params = plugin.params().into_iter();
    params
        .filter(|p| !p.hidden && !p.read_only)
        .map(|p| Param {
            id: p.id.to_string(),
            name: p.name,
            min: p.min as f32,
            max: p.max as f32,
            default: p.default as f32,
            stepped: p.stepped,
            info: None,
        })
        .collect()
}

/// A channel's level as the mixer shows it, and what its VCA adds to its own.
pub fn level(doc: &Document, channel: Channel) -> Option<(f32, f32)> {
    let project = doc.project();
    let (own, offset) = match channel {
        Channel::Master => (project.master.gain_db, 0.0),
        Channel::Track(id) => {
            let track = project.track(id)?;
            (track.gain_db, mixer::vca_offset(doc, track))
        }
        Channel::Clip(_) => return None,
    };
    let own = doc
        .automation_value(channel, &AutomationTarget::Gain)
        .unwrap_or(own);
    Some((own + offset, offset))
}

/// Short enough for a strip's six characters, and in ASCII.
fn level_label(db: f32) -> String {
    if fader_position(db) <= 0.0 {
        "-inf".to_owned()
    } else {
        format!("{db:+.1}")
    }
}

fn pan_label(pan: f32) -> String {
    match (pan * 100.0).round() as i32 {
        0 => "C".to_owned(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

/// A name in a strip's six characters, those of the same kind told apart: "Band 1 frequency"
/// gives "B1Freq", "Pedal 2" "Pedal2".
pub fn short_name(name: &str) -> String {
    const ROOM: usize = mackie::CELL - 1;
    let name = name.strip_prefix("Strada-").unwrap_or(name).trim();
    if name.chars().count() <= ROOM {
        return name.to_owned();
    }
    let small = |w: &&str| !matches!(*w, "de" | "du" | "des" | "la" | "le" | "of" | "the" | "/");
    let words: Vec<Vec<char>> = name
        .split_whitespace()
        .filter(small)
        .map(|w| w.chars().collect())
        .collect();
    let number = |w: &[char]| w.iter().all(char::is_ascii_digit);
    // A letter of each word and the numbers whole, then the word that tells most.
    let mut kept: Vec<usize> = words
        .iter()
        .map(|w| if number(w) { w.len() } else { 1 })
        .collect();
    let mut order: Vec<usize> = (0..words.len()).collect();
    if !words.last().is_some_and(|w| number(w)) {
        order.reverse();
    }
    for i in order {
        let room = ROOM.saturating_sub(kept.iter().sum());
        kept[i] += room.min(words[i].len() - kept[i]);
    }
    let mut short = String::new();
    for (word, kept) in words.iter().zip(kept) {
        short.extend(word[0].to_uppercase());
        short.extend(&word[1..kept]);
    }
    short.chars().take(ROOM).collect()
}

/// Without the spaces, nor the unit when there is no room for it.
fn squeezed(text: &str) -> String {
    let text: String = text.split_whitespace().collect();
    let long = text.chars().count() >= mackie::CELL;
    let units = ["Hz", "dB", "ms"].iter();
    match units.filter_map(|u| text.strip_suffix(u)).next() {
        Some(short) if long => short.to_owned(),
        _ => text,
    }
}

/// How an encoder's lights tell a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lights {
    /// From the center, -1 to 1.
    Center(f32),
    /// From the left, 0 to 1.
    Left(f32),
}

impl Aim {
    pub fn gain(channel: Channel) -> Self {
        let target = AutomationTarget::Gain;
        Self { channel, target }
    }

    pub fn track(id: TrackId, target: AutomationTarget) -> Self {
        let channel = Channel::Track(id);
        Self { channel, target }
    }

    fn param<'a>(&self, params: &'a [Param]) -> Option<&'a Param> {
        let AutomationTarget::Param { param, .. } = &self.target else {
            return None;
        };
        params.iter().find(|p| p.id == *param)
    }

    /// The value shown; `None` when it is not there any more.
    pub fn value(&self, doc: &mut Document, params: &[Param]) -> Option<f32> {
        let automated = doc.automation_value(self.channel, &self.target);
        match (&self.target, self.channel) {
            (AutomationTarget::Gain, channel) => level(doc, channel).map(|l| l.0),
            (AutomationTarget::Pan, Channel::Track(id)) => {
                let track = doc.project().track(id)?;
                Some(automated.unwrap_or(track.pan))
            }
            (AutomationTarget::Send(to), Channel::Track(id)) => {
                let track = doc.project().track(id)?;
                let send = track.sends.iter().find(|s| s.target == *to)?;
                Some(automated.unwrap_or(send.gain_db))
            }
            (AutomationTarget::Param { insert, param }, channel) => {
                let own = routing::find_insert(doc.project(), channel, *insert)?;
                let own = own.params.get(param).copied();
                let default = self.param(params)?.default;
                let told = || {
                    let plugin = doc.player_mut().plugin(channel, *insert)?;
                    Some(plugin.param_value(param.parse().ok()?)? as f32)
                };
                Some(automated.or(own).or_else(told).unwrap_or(default))
            }
            _ => None,
        }
    }

    /// Sets the value shown, through the automation when it takes it.
    pub fn set(&self, doc: &mut Document, params: &[Param], value: f32) {
        let own = self.own(doc, value);
        if doc.automation_gesture(self.channel, &self.target, Some(own)) {
            return;
        }
        let name = match self.channel {
            Channel::Track(id) => doc.project().track(id).map_or("", |t| &t.name),
            _ => "",
        };
        let label = match (&self.target, self.channel) {
            (AutomationTarget::Gain, Channel::Track(_)) => trf!("Gain {name}", name = name),
            (AutomationTarget::Gain, _) => tr("Master gain").to_owned(),
            (AutomationTarget::Pan, _) => trf!("Pan {name}", name = name),
            (AutomationTarget::Send(_), _) => tr("Send level").to_owned(),
            _ => self
                .param(params)
                .map_or_else(String::new, |p| p.name.clone()),
        };
        let key = doc.gesture_key(GESTURE);
        doc.history_mut()
            .edit_merged(&label, key, |p| match (&self.target, self.channel) {
                (AutomationTarget::Gain, Channel::Master) => p.master.gain_db = own,
                (AutomationTarget::Gain, Channel::Track(id)) => {
                    groups::set_gain_with(p, id, own, &[]);
                }
                (AutomationTarget::Pan, Channel::Track(id)) => groups::set_pan(p, id, own),
                (AutomationTarget::Send(to), Channel::Track(id)) => {
                    groups::set_send_gain(p, id, *to, own);
                }
                (AutomationTarget::Param { insert, param }, channel) => {
                    routing::set_insert_param(p, channel, *insert, param, own);
                }
                _ => {}
            });
    }

    /// The control's own value for the one shown: a level leaves out what its VCA adds.
    fn own(&self, doc: &Document, value: f32) -> f32 {
        match self.target {
            AutomationTarget::Gain => value - level(doc, self.channel).map_or(0.0, |l| l.1),
            _ => value,
        }
    }

    /// Held where it is: automation stops moving it, or writes it.
    pub fn grip(&self, doc: &mut Document, params: &[Param]) {
        if let Some(value) = self.value(doc, params) {
            let own = self.own(doc, value);
            doc.automation_gesture(self.channel, &self.target, Some(own));
        }
    }

    pub fn share(&self, params: &[Param], value: f32) -> f32 {
        match self.target {
            AutomationTarget::Gain | AutomationTarget::Send(_) => fader_position(value),
            AutomationTarget::Pan => (value + 1.0) / 2.0,
            _ => self.param(params).map_or(0.0, |p| p.share(value)),
        }
    }

    pub fn at_share(&self, params: &[Param], share: f32) -> Option<f32> {
        Some(match self.target {
            AutomationTarget::Gain | AutomationTarget::Send(_) => fader_db(share),
            AutomationTarget::Pan => share * 2.0 - 1.0,
            _ => self.param(params)?.at_share(share),
        })
    }

    /// The value once an encoder has turned by `steps`.
    pub fn turned(&self, params: &[Param], value: f32, steps: i32, fine: bool) -> Option<f32> {
        if let AutomationTarget::Param { .. } = self.target {
            return Some(self.param(params)?.turned(value, steps, fine));
        }
        let step = if fine { STEP / 4.0 } else { STEP };
        let share = self.share(params, value) + steps as f32 * step;
        self.at_share(params, share.clamp(0.0, 1.0))
    }

    /// The value once its encoder is pushed; a send is not set but muted, by the surface.
    pub fn pushed(&self, params: &[Param], value: f32) -> Option<f32> {
        match self.target {
            AutomationTarget::Gain | AutomationTarget::Pan => Some(0.0),
            AutomationTarget::Param { .. } => Some(self.param(params)?.pushed(value)),
            _ => None,
        }
    }

    pub fn text(&self, doc: &mut Document, params: &[Param], value: f32) -> String {
        match &self.target {
            AutomationTarget::Send(to) if self.send_muted(doc, *to) => tr("Muted").to_owned(),
            AutomationTarget::Gain | AutomationTarget::Send(_) => level_label(value),
            AutomationTarget::Pan => pan_label(value),
            AutomationTarget::Param { insert, param } => {
                let Some(p) = self.param(params) else {
                    return String::new();
                };
                if let Some(info) = p.info {
                    return squeezed(&match info.toggle {
                        true if value >= 0.5 => tr("On").to_owned(),
                        true => tr("Off").to_owned(),
                        false => format_value(info, value),
                    });
                }
                let plugin = doc.player_mut().plugin(self.channel, *insert);
                let told = plugin
                    .and_then(|plugin| plugin.value_text(param.parse().ok()?, f64::from(value)));
                squeezed(&told.unwrap_or_else(|| format!("{value:.2}")))
            }
            _ => String::new(),
        }
    }

    pub fn send_muted(&self, doc: &Document, to: TrackId) -> bool {
        let Channel::Track(id) = self.channel else {
            return false;
        };
        let track = doc.project().track(id);
        track.is_some_and(|t| t.sends.iter().any(|s| s.target == to && s.mute))
    }

    pub fn lights(&self, params: &[Param], value: f32) -> Lights {
        let both_ways = match self.target {
            AutomationTarget::Pan => true,
            _ => self
                .param(params)
                .is_some_and(|p| p.min < 0.0 && p.max == -p.min && !p.stepped),
        };
        let share = self.share(params, value);
        if both_ways {
            Lights::Center(share * 2.0 - 1.0)
        } else {
            Lights::Left(share)
        }
    }
}
