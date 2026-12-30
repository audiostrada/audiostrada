//! Express Mix: each track chosen is rendered alone and measured, its instrument
//! guessed, then the window proposes what Clean up and Bring out would set (see
//! `audiostrada_dsp::prepare`). While it is open the proposal is heard, against the track as
//! it was and at the same level; Apply writes it in one undo step.

use audiostrada_core::automation::AutomationLane;
use audiostrada_core::console::{Console, ConsoleModel};
use audiostrada_core::groups::{self, Link};
use audiostrada_core::model::ExpressOff;
use audiostrada_core::prepare::{self as write, Added, Preparation};
use audiostrada_core::{Insert, Prepared, Project, TrackId, TrackSend};
use audiostrada_dsp::prepare::{
    self as rules, Ambience, Analysis, Character, Cut, Flavor, Instrument, Space, Step, Strength,
};
use audiostrada_engine::export::KeptRender;
use eframe::egui::{
    self, Align2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};

use crate::document::{Document, Measuring};
use crate::effect_frame::{
    Face, bar_fill, field_fill, line_edge, paint_bottom_band, paint_title, paint_top_band, radius,
    text_button,
};
use crate::i18n::tr;
use crate::settings::WARN;
use crate::theme::{self, Palette};
use crate::trf;

mod arrange;
mod controls;
mod proposal;
mod strip_line;
mod view;

use arrange::*;
use controls::*;
use proposal::*;
pub use strip_line::{Request, all_button, every_track, menu, run, strip_line, switch_button};
use view::*;

const WIDTH: f32 = 1080.0;
const HEIGHT: f32 = 820.0;
/// Height of the settings of a single track, above its page.
const BAND: f32 = 128.0;
/// Height of a knob's box, inside its margins.
const DOSE_HEIGHT: f32 = 196.0;
/// Height of the bar showing where the song plays.
const PLAYHEAD: f32 = 52.0;
/// Width of the track list.
const LIST: f32 = 320.0;
/// Color of what the cleaning removes.
const CUT: Color32 = Color32::from_rgb(0xe3, 0xa2, 0x3b);
/// Color of the Express Mix buttons.
const EXPRESS: Color32 = Color32::from_rgb(0xf0, 0x8a, 0x34);
/// Color of the space.
const SPACE: Color32 = Color32::from_rgb(0x4f, 0xb3, 0xc8);
/// The mix's peak kept under this (dBFS), room for the master's processing.
const HEADROOM: f32 = -6.0;
/// Seconds between two previews while a knob is turned.
const LIVE: f64 = 0.15;
/// Tracks rendered at once to keep their loudness, not to take the audio's processor.
const LEVELING_AT_ONCE: usize = 2;
/// Color of the spread.
const WIDE: Color32 = Color32::from_rgb(0x9b, 0x7f, 0xd9);
/// Color of the balance.
const BALANCE: Color32 = Color32::from_rgb(0x6c, 0xc0, 0x8a);
/// Color of the ambience.
const AMBIENCE: Color32 = Color32::from_rgb(0x5f, 0x8f, 0xe0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Clean,
    BringOut,
    Both,
}

impl Mode {
    fn cleans(self) -> bool {
        matches!(self, Mode::Clean | Mode::Both)
    }

    fn brings_out(self) -> bool {
        matches!(self, Mode::BringOut | Mode::Both)
    }

    fn title(self) -> &'static str {
        match self {
            Mode::Clean => tr("Clean up"),
            Mode::BringOut => tr("Bring out"),
            Mode::Both => tr("Clean up and bring out"),
        }
    }
}

fn request_id() -> egui::Id {
    egui::Id::unique("prepare-request")
}

/// Asks for the window on `tracks`.
pub fn request(ctx: &egui::Context, tracks: &[TrackId], mode: Mode) {
    if !tracks.is_empty() {
        ctx.data_mut(|d| d.insert_temp(request_id(), (tracks.to_vec(), mode)));
    }
}

/// Where the instrument came from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guess {
    Name,
    Instrument,
    /// Nothing told it: to be chosen.
    Unknown,
    Chosen,
}

enum State {
    /// Waiting for its turn to be rendered.
    Queued,
    Measuring(Box<Measuring>),
    Analysing(std::thread::JoinHandle<Analysis>, Vec<(f64, f64)>),
    Ready(Box<Ready>),
    Failed(String),
}

/// A step proposed: kept or not, and how much of it (0.5: as proposed).
struct Choice {
    step: Step,
    on: bool,
    amount: f32,
}

struct Ready {
    analysis: Analysis,
    /// Where each part of the audio analysed starts in the project (seconds).
    timeline: Vec<(f64, f64)>,
    instrument: Instrument,
    guess: Guess,
    steps: Vec<Choice>,
    /// Its own console color, else the one set for every track.
    console: Option<Console>,
}

/// What a bus holds.
struct Bus {
    /// Its audio tracks, at every depth.
    members: Vec<TrackId>,
    /// Of them, those prepared already or with it.
    prepared: usize,
}

impl Bus {
    /// The strength for the bus: lighter as more of its tracks are prepared.
    fn lighter(&self, s: Strength) -> Strength {
        let share = self.prepared as f32 / self.members.len().max(1) as f32;
        Strength(s.0 * (1.0 - 0.4 * share))
    }
}

/// The doses of the parts and the character asked, for every track.
type Doses = (Strength, Strength, Flavor);

/// What a track is given: its preparation, and its sends (dB) to its space and to the echo.
type Planned = (TrackId, Preparation, (Option<f32>, Option<f32>));

/// The buses proposed: their group's key and their tracks.
type Groups = Vec<(&'static str, Vec<TrackId>)>;

/// What the preview changes on a track, as it was when the window opened.
struct Saved {
    inserts: Vec<Insert>,
    automation: Vec<AutomationLane>,
    prepared: Option<Prepared>,
    pan: f32,
    console: Option<Console>,
    sends: Vec<TrackSend>,
    parent: Option<TrackId>,
    master_send: bool,
    trim: f32,
    gain: f32,
}

/// Effect settings, by parameter.
type Settings = Vec<(String, f32)>;

struct Row {
    track: TrackId,
    name: String,
    color: Color32,
    saved: Saved,
    state: State,
    /// Prepared with the others (several tracks: each can be left out).
    included: bool,
    /// A bus (or a folder): prepared as a sum, not as an instrument.
    bus: Option<Bus>,
    /// A bus the window made to group tracks: its group's key.
    group: Option<&'static str>,
    /// Its proposal was written to the project, to be heard (and measured by its bus).
    heard: bool,
    /// Gain (dB) keeping the loudness the track had, for the settings in `level_of`.
    level: f32,
    level_of: Settings,
    /// That gain being computed on its own thread, for these settings.
    leveling: Option<(Settings, std::thread::JoinHandle<f32>)>,
    /// Channel strip modules set by hand: left as they are.
    hands: Vec<&'static str>,
    /// Not there at the last Express Mix: left out until ticked.
    new: bool,
    /// What was chosen for it last time, given back once it is measured.
    memory: Option<Memory>,
}

/// What the right side shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    /// Several tracks: their instruments checked, and the grouping chosen, first.
    Check,
    Overview,
    Track(usize),
}

pub struct PrepareWindow {
    mode: Option<Mode>,
    /// Just opened: its window comes to the front.
    raise: bool,
    rows: Vec<Row>,
    view: View,
    tab: Tab,
    /// How far each part goes, for every track.
    clean: Strength,
    bring: Strength,
    /// How much of the space the tracks get, 0 (dry) to 1.
    depth: f32,
    /// Which space, 0 to 1 through the ambiences (see `Ambience::at`).
    ambience: f32,
    /// The ambience last heard, to fade its buses out and in when it changes.
    heard_ambience: Option<Ambience>,
    /// Frames left before the space buses come back after an ambience changed.
    fading: u8,
    /// The space buses' faders, faded out, to bring back.
    faded: Vec<(TrackId, f32)>,
    /// The spread of pairs, 0 (off) to 1.
    wide: f32,
    /// The style asked of the mix; it brings its console color.
    flavor: Flavor,
    /// The project's console color and switch when the window opened.
    project_console: (Console, bool),
    /// Tracks grouped into buses by family, and as arranged by hand.
    grouping: bool,
    arranged: Arranged,
    /// The bus being renamed, and the text typed.
    renaming: Option<(&'static str, String)>,
    /// The buses made for the preview, and for which groups.
    made: Vec<(&'static str, TrackId)>,
    made_for: Groups,
    /// The order the preview gave the project.
    made_order: Vec<Item>,
    /// The tracks' order when the window opened.
    structure: Vec<TrackId>,
    /// Room kept before the master's processing when the mix peaks too high: asked, and
    /// possible (several tracks are prepared).
    headroom: bool,
    room_possible: bool,
    /// The master has a Strada-Master, a maximizer or a limiter giving the room's loudness back;
    /// without one, the mix is only lowered when it would clip.
    compensated: bool,
    /// While a mix with nothing to give its loudness back is lowered, a limiter on the outputs
    /// only gives it back, so that before and after compare at the same level; never written.
    heard_room: Option<audiostrada_core::InsertId>,
    /// The master's effects and room when the window opened.
    master_saved: (Vec<Insert>, Option<audiostrada_core::model::Headroom>),
    /// The master follows the mix measured.
    master_dirty: bool,
    /// The mix being rendered to measure its peak, and that peak (dBFS) once known.
    mix: Option<Box<Measuring>>,
    /// The last mix rendered, for the next one: its plugins stay loaded.
    mix_kept: Option<Box<KeptRender>>,
    mix_peak: Option<f32>,
    /// The proposal heard changed since the mix was measured.
    mix_stale: bool,
    /// The space buses the project had when the window opened.
    spaces_were: Vec<TrackId>,
    /// The group buses of an earlier Express Mix, not measured again: off with Before.
    buses_were: Vec<TrackId>,
    /// The Express Mix was switched off when the window opened, and the tracks it was off on.
    off_was: (Option<ExpressOff>, Vec<TrackId>),
    /// The console color before any Express Mix.
    first_console: (Console, bool),
    /// Those of them left as they are: changed by hand, or shared with tracks not opened here.
    spaces_fixed: Vec<TrackId>,
    /// Their name, effects and record when the window opened.
    spaces_saved: Vec<(TrackId, String, Vec<Insert>, Option<Prepared>)>,
    /// How far the faders go toward a balanced mix, 0 (as they are) to 1.
    balance: f32,
    /// The proposal heard changes something: only then is room kept on the master.
    changes: bool,
    /// The preparation is heard (else the tracks as they were).
    after: bool,
    /// The proposal changed: the preview follows.
    dirty: bool,
    /// A knob is being turned: the tracks' levels wait for it to be let go.
    held: bool,
    /// The doses last frame, and when the preview last followed a knob being turned.
    last_doses: [f32; 7],
    last_live: f64,
}

/// The limiter heard on the outputs only while the room is kept, giving its loudness back with
/// the peaks held, as `master_headroom` takes it away: set again for `db`, or taken out.
fn hear_room(
    p: &mut Project,
    heard: Option<audiostrada_core::InsertId>,
    db: Option<f32>,
) -> Option<audiostrada_core::InsertId> {
    use audiostrada_core::routing::{self, Channel};
    let heard = heard.filter(|id| p.master.inserts.iter().any(|i| i.id == *id));
    let Some(db) = db else {
        if let Some(id) = heard {
            routing::remove_insert(p, Channel::Master, id);
        }
        return None;
    };
    // Made again, it would start with its lookahead empty: a click at every preview.
    if let Some(id) = heard {
        routing::set_insert_param(p, Channel::Master, id, "gain", db.min(12.0));
        return Some(id);
    }
    let params = [
        ("ceiling".to_owned(), -1.0),
        ("gain".to_owned(), db.min(12.0)),
    ]
    .into_iter()
    .collect();
    let id = routing::add_insert(p, Channel::Master, "maximizer", params)?;
    if let Some(insert) = p.master.inserts.iter_mut().find(|i| i.id == id) {
        insert.monitor = true;
    }
    Some(id)
}

/// The tabs of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Mix,
    Tracks,
}

impl Default for PrepareWindow {
    fn default() -> Self {
        let (depth, ambience, wide) = Character::Transparent.place();
        Self {
            mode: None,
            raise: false,
            rows: Vec::new(),
            view: View::Overview,
            tab: Tab::Mix,
            clean: Strength::NORMAL,
            bring: Strength::NORMAL,
            depth,
            ambience,
            heard_ambience: None,
            fading: 0,
            faded: Vec::new(),
            wide,
            flavor: Flavor {
                character: Character::Transparent,
                amount: 0.5,
            },
            project_console: (Console::default(), false),
            grouping: false,
            arranged: Arranged::default(),
            renaming: None,
            made: Vec::new(),
            made_for: Vec::new(),
            made_order: Vec::new(),
            structure: Vec::new(),
            headroom: true,
            room_possible: false,
            compensated: false,
            heard_room: None,
            master_saved: (Vec::new(), None),
            master_dirty: false,
            mix: None,
            mix_kept: None,
            mix_peak: None,
            mix_stale: true,
            spaces_were: Vec::new(),
            buses_were: Vec::new(),
            off_was: (None, Vec::new()),
            first_console: (Console::default(), false),
            spaces_fixed: Vec::new(),
            spaces_saved: Vec::new(),
            balance: 0.0,
            changes: false,
            after: true,
            dirty: false,
            held: false,
            last_doses: [0.0; 7],
            last_live: 0.0,
        }
    }
}

impl std::fmt::Debug for PrepareWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrepareWindow")
            .field("mode", &self.mode)
            .field("rows", &self.rows.len())
            .finish()
    }
}

/// The key of [`Kept`] in `Project::extensions`.
use write::SETTINGS;

/// The window's settings last applied, saved with the project to open with them again.
#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    clean: f32,
    bring: f32,
    #[serde(alias = "space")]
    depth: f32,
    #[serde(default = "usual_ambience")]
    ambience: f32,
    wide: f32,
    style: usize,
    intensity: f32,
    #[serde(default, rename = "balance_dose")]
    balance: f32,
    #[serde(default = "yes")]
    room: bool,
    /// The console color it set, and the one there was before.
    #[serde(default)]
    console: Option<Console>,
    #[serde(default)]
    first_console: Option<(Console, bool)>,
}

fn yes() -> bool {
    true
}

fn usual_ambience() -> f32 {
    Character::Transparent.place().1
}

impl PrepareWindow {
    fn kept(&self) -> Kept {
        Kept {
            clean: self.clean.0,
            bring: self.bring.0,
            depth: self.depth,
            ambience: self.ambience,
            wide: self.wide,
            style: Character::STYLES
                .iter()
                .position(|c| *c == self.flavor.character)
                .unwrap_or(0),
            intensity: self.flavor.amount,
            balance: self.balance,
            room: self.headroom,
            console: None,
            first_console: None,
        }
    }

    fn take(&mut self, kept: &Kept) {
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.clean = Strength(unit(kept.clean));
        self.bring = Strength(unit(kept.bring));
        self.depth = unit(kept.depth);
        self.ambience = unit(kept.ambience);
        self.wide = unit(kept.wide);
        self.flavor = Flavor {
            character: Character::STYLES
                .get(kept.style)
                .copied()
                .unwrap_or_default(),
            amount: unit(kept.intensity),
        };
        self.balance = unit(kept.balance);
        self.headroom = self.room_possible && kept.room;
    }

    /// Every track measured.
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        !self.rows.is_empty() && self.rows.iter().all(|r| matches!(r.state, State::Ready(_)))
    }

    /// The instrument each track is prepared as.
    #[cfg(test)]
    pub fn prepared_as(&self) -> Vec<(TrackId, &'static str)> {
        let ready = |r: &Row| match &r.state {
            State::Ready(ready) => Some((r.track, ready.instrument.id())),
            _ => None,
        };
        self.rows.iter().filter_map(ready).collect()
    }

    /// Each track: included, new.
    #[cfg(test)]
    pub fn tracks_shown(&self) -> Vec<(TrackId, bool, bool)> {
        self.rows
            .iter()
            .map(|r| (r.track, r.included, r.new))
            .collect()
    }

    #[cfg(test)]
    pub fn include(&mut self, track: TrackId, on: bool) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.track == track) {
            row.included = on;
            self.dirty = true;
        }
    }

    /// The steps of a track: ticked, amount.
    #[cfg(test)]
    pub fn steps_of(&self, track: TrackId) -> Vec<(bool, f32)> {
        match self
            .rows
            .iter()
            .find(|r| r.track == track)
            .map(|r| &r.state)
        {
            Some(State::Ready(r)) => r.steps.iter().map(|c| (c.on, c.amount)).collect(),
            _ => Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn set_step(&mut self, track: TrackId, k: usize, on: bool, amount: f32) {
        if let Some(State::Ready(r)) = self
            .rows
            .iter_mut()
            .find(|r| r.track == track)
            .map(|r| &mut r.state)
        {
            r.steps[k].on = on;
            r.steps[k].amount = amount;
            self.dirty = true;
        }
    }

    /// Before or After, as clicked.
    #[cfg(test)]
    pub fn hear(&mut self, after: bool) {
        self.after = after;
        self.dirty = true;
    }

    #[cfg(test)]
    pub fn cancel_now(&mut self, doc: &mut Document) {
        self.cancel(doc);
    }

    /// Continue, as clicked under the check of the tracks.
    #[cfg(test)]
    pub fn continue_now(&mut self) {
        if self.view == View::Check {
            self.view = View::Overview;
        }
    }

    #[cfg(test)]
    pub fn apply_now(&mut self, doc: &mut Document) {
        if let Some(mode) = self.mode {
            self.apply(doc, mode);
        }
    }

    fn open(&mut self, doc: &mut Document, tracks: Vec<TrackId>, mode: Mode) {
        // Screenshots: `AUDIOSTRADA_SCREENSHOT_VIEW=single` opens on the first track alone.
        let mut tracks = tracks;
        if std::env::var("AUDIOSTRADA_SCREENSHOT_VIEW").is_ok_and(|v| v == "single") {
            tracks.truncate(1);
        }
        self.mode = Some(mode);
        self.raise = true;
        self.spaces_were = write::space_buses(doc.project());
        self.structure = doc.project().tracks.iter().map(|t| t.id).collect();
        self.made.clear();
        self.made_for.clear();
        self.made_order.clear();
        self.arranged = Arranged::default();
        self.renaming = None;
        self.mix = None;
        self.mix_kept = None;
        self.mix_peak = None;
        self.mix_stale = true;
        // One track: what is proposed for it first.
        self.tab = if tracks.len() == 1 {
            Tab::Tracks
        } else {
            Tab::Mix
        };
        (self.heard_ambience, self.fading) = (None, 0);
        self.faded.clear();
        let project = doc.project();
        self.master_saved = (
            project.master.inserts.clone(),
            project.master.headroom.clone(),
        );
        self.project_console = (project.console, project.console_off);
        self.first_console = self.project_console;
        self.balance = 0.0;
        // Buses, when nothing is grouped yet.
        let flat = |t: &TrackId| project.track(*t).is_none_or(|t| t.parent.is_none());
        let grouped = project.tracks.iter().any(|t| {
            t.kind == audiostrada_core::TrackKind::Bus
                && !t
                    .prepared
                    .as_ref()
                    .is_some_and(|p| write::is_space(&p.instrument))
        });
        self.grouping = tracks.len() > 1 && !grouped && tracks.iter().all(flat);
        let room = project.master.headroom.as_ref();
        // The limiter earlier versions added to give the room back goes when it is set again.
        let ours = |id| {
            room.is_some_and(|h| id == h.trim || (Some(id) == h.makeup && h.makeup_gain.is_none()))
        };
        self.compensated = project.master.inserts.iter().any(|i| {
            !i.bypass
                && !i.monitor
                && !ours(i.id)
                && matches!(i.effect.as_str(), "mastering" | "maximizer" | "limiter")
        });
        self.room_possible = true;
        self.headroom = true;
        self.changes = false;
        if let Some(kept) = project
            .extensions
            .get(SETTINGS)
            .and_then(|v| serde_json::from_value::<Kept>(v.clone()).ok())
        {
            self.take(&kept);
            // Unless another color was chosen by hand since.
            if let Some(first) = kept.first_console
                && kept.console == Some(self.project_console.0)
            {
                self.first_console = first;
            }
        }
        // One track: nothing that belongs to the whole mix.
        if tracks.len() == 1 {
            (self.balance, self.headroom, self.room_possible) = (0.0, false, false);
        }
        // Prepared before, their instruments are known: no need to check them again.
        let prepared_before = tracks.iter().all(|t| {
            doc.project()
                .track(*t)
                .and_then(|t| t.prepared.as_ref())
                .is_some_and(|p| p.cleaned || p.brought_out)
        });
        self.view = match (tracks.len(), prepared_before) {
            (1, _) => View::Track(0),
            (_, true) => View::Overview,
            _ => View::Check,
        };
        // Screenshots: `AUDIOSTRADA_SCREENSHOT_VIEW=overview` skips the check of the tracks.
        // `tracks` shows the Tracks tab.
        match std::env::var("AUDIOSTRADA_SCREENSHOT_VIEW").as_deref() {
            Ok("overview") => self.view = View::Overview,
            Ok("tracks") => (self.view, self.tab) = (View::Overview, Tab::Tracks),
            _ => {}
        }
        self.after = true;
        self.rows = tracks
            .iter()
            .copied()
            .filter_map(|track| {
                let t = doc.project().track(track)?;
                if t.kind == audiostrada_core::TrackKind::Vca
                    || t.prepared
                        .as_ref()
                        .is_some_and(|p| write::is_space(&p.instrument))
                {
                    return None;
                }
                let (name, color) = (t.name.clone(), theme::track_color(t.color));
                let project = doc.project();
                let bus = (t.kind == audiostrada_core::TrackKind::Bus
                    || audiostrada_core::routing::has_children(project, track))
                .then(|| {
                    let members: Vec<TrackId> = audiostrada_core::routing::subtree(project, track)
                        .into_iter()
                        .filter(|m| {
                            *m != track
                                && project
                                    .track(*m)
                                    .is_some_and(|m| m.kind == audiostrada_core::TrackKind::Audio)
                        })
                        .collect();
                    let prepared = members
                        .iter()
                        .filter(|m| {
                            tracks.contains(m)
                                || project
                                    .track(**m)
                                    .and_then(|m| m.prepared.as_ref())
                                    .is_some_and(|p| p.cleaned || p.brought_out)
                        })
                        .count();
                    Bus { members, prepared }
                });
                let saved = saved(t);
                let hands = write::hands(&saved.inserts, saved.prepared.as_ref());
                Some(Row {
                    track,
                    name,
                    color,
                    saved,
                    state: State::Queued,
                    included: true,
                    bus,
                    group: None,
                    heard: false,
                    level: 0.0,
                    level_of: Vec::new(),
                    leveling: None,
                    hands,
                    new: false,
                    memory: None,
                })
            })
            .collect();
        let memories = memories(doc.project());
        let several = self.rows.len() > 1;
        for row in &mut self.rows {
            row.memory = memories.iter().find(|m| m.track == row.track).cloned();
            match &row.memory {
                Some(m) => row.included = m.included || !several,
                None => row.new = several && !memories.is_empty(),
            }
            row.included &= !row.new;
        }
        // Their instruments were checked last time: no need to check them again.
        if self.view == View::Check
            && self
                .rows
                .iter()
                .all(|r| r.memory.as_ref().is_some_and(|m| m.instrument.is_some()))
        {
            self.view = View::Overview;
        }
        let project = doc.project();
        let off = project.express_off.clone().filter(|_| !self.single());
        let off_on = project.tracks.iter().filter(|t| {
            t.prepared.as_ref().is_some_and(|p| p.bypassed.is_some())
                && off.as_ref().is_some_and(|o| !o.already.contains(&t.id))
        });
        let off_on = off_on.map(|t| t.id).collect();
        self.off_was = (off, off_on);
        self.buses_were.clear();
        if !self.single() {
            for row in &self.rows {
                let mut up = project.track(row.track).and_then(|t| t.parent);
                while let Some(t) = up.and_then(|id| project.track(id)) {
                    let on = t.prepared.as_ref().is_some_and(|p| p.bypassed.is_none());
                    let listed = self.rows.iter().any(|r| r.track == t.id);
                    if on && !listed && !self.buses_were.contains(&t.id) {
                        self.buses_were.push(t.id);
                    }
                    up = t.parent;
                }
            }
        }
        let shared = |bus: TrackId| {
            project.tracks.iter().any(|t| {
                t.sends.iter().any(|s| s.target == bus)
                    && !self.rows.iter().any(|r| r.track == t.id)
            })
        };
        self.spaces_fixed = self
            .spaces_were
            .iter()
            .copied()
            .filter(|bus| self.single() || shared(*bus) || write::space_by_hand(project, *bus))
            .collect();
        self.spaces_saved = self
            .spaces_were
            .iter()
            .filter_map(|bus| project.track(*bus))
            .map(|t| (t.id, t.name.clone(), t.inserts.clone(), t.prepared.clone()))
            .collect();
    }

    /// Renders the tracks a few at a time, measures each on its own thread, then proposes.
    fn poll(&mut self, doc: &mut Document, mode: Mode) {
        let at_once = std::thread::available_parallelism()
            .map_or(3, |n| n.get() / 2)
            .clamp(2, 8);
        // Every track of the song tells which voice leads, not only those opened here.
        let names: Vec<String> = doc
            .project()
            .tracks
            .iter()
            .map(|t| t.name.clone())
            .collect();
        let mut busy = 0;
        for row in &mut self.rows {
            let state = std::mem::replace(&mut row.state, State::Queued);
            row.state = match state {
                State::Measuring(mut m) => match m.poll(doc) {
                    None => State::Measuring(m),
                    Some(Ok((left, right, rate))) => State::Analysing(
                        std::thread::spawn(move || {
                            audiostrada_rt::thread::lower_current_thread();
                            rules::analyse(&left, &right, rate)
                        }),
                        m.timeline(),
                    ),
                    Some(Err(e)) => State::Failed(e),
                },
                State::Analysing(handle, timeline) if handle.is_finished() => match handle.join() {
                    Ok(analysis) if analysis.report.integrated.is_some() => {
                        let (mut instrument, mut guess) = match &row.bus {
                            Some(bus) => guess_bus(doc, row.track, &bus.members),
                            None => guess(doc, row.track, &analysis, &names),
                        };
                        let memory = row.memory.take();
                        let remembered = memory
                            .as_ref()
                            .and_then(|m| Instrument::from_id(m.instrument.as_deref()?));
                        if let Some(i) = remembered.filter(|_| guess != Guess::Chosen) {
                            (instrument, guess) = (i, Guess::Chosen);
                        }
                        let mut steps = propose(
                            &analysis,
                            instrument,
                            mode,
                            (self.clean, self.bring, self.flavor),
                            row.bus.as_ref(),
                            &row.hands,
                        );
                        let memory = memory.filter(|_| remembered == Some(instrument));
                        if let Some(m) = &memory {
                            carry(&m.steps, &mut steps);
                        }
                        row.heard = false;
                        self.dirty = true;
                        State::Ready(Box::new(Ready {
                            timeline,
                            analysis,
                            instrument,
                            guess,
                            steps,
                            console: memory.and_then(|m| m.console),
                        }))
                    }
                    Ok(_) => State::Failed(tr("The track is silent").to_owned()),
                    Err(_) => State::Failed(tr("The analysis failed").to_owned()),
                },
                other => other,
            };
            if matches!(row.state, State::Failed(_)) {
                row.included = false;
            }
            busy += usize::from(matches!(
                row.state,
                State::Measuring(_) | State::Analysing(..)
            ));
        }
        // A bus is measured once the tracks it holds here are heard as proposed.
        let waiting: Vec<bool> = self
            .rows
            .iter()
            .map(|row| {
                row.bus.as_ref().is_some_and(|bus| {
                    self.rows.iter().any(|m| {
                        bus.members.contains(&m.track)
                            && m.included
                            && !m.heard
                            && !matches!(m.state, State::Failed(_))
                    })
                }) && self.after
            })
            .collect();
        for (row, waiting) in self.rows.iter_mut().zip(waiting) {
            if busy >= at_once {
                break;
            }
            if matches!(row.state, State::Queued) && !waiting {
                row.state = match doc.start_source_render(row.track) {
                    Ok(m) => State::Measuring(Box::new(m)),
                    Err(e) => {
                        row.included = false;
                        State::Failed(e)
                    }
                };
                busy += 1;
            }
        }
    }

    /// Computes, off the interface's thread, the gain keeping each track's loudness whenever
    /// its settings change; true while some are being computed.
    fn levels(&mut self) -> bool {
        let mut busy = false;
        let mut running = self.rows.iter().filter(|r| r.leveling.is_some()).count();
        let mut leveled = false;
        let shifts: Vec<f32> = self.rows.iter().map(|row| self.staged(row).1).collect();
        for (row, shift) in self.rows.iter_mut().zip(shifts) {
            let State::Ready(r) = &row.state else {
                continue;
            };
            if !row.included {
                continue;
            }
            if row.leveling.as_ref().is_some_and(|l| l.1.is_finished())
                && let Some((settings, handle)) = row.leveling.take()
            {
                row.level = handle.join().unwrap_or_default();
                row.level_of = settings;
                leveled = true;
            }
            if row.leveling.is_none() && !self.held && running < LEVELING_AT_ONCE {
                let picked: Vec<Step> = chosen(r).iter().map(|s| s.shifted(shift)).collect();
                let strip = rules::strip_settings(picked.iter());
                let inserts = rules::inserts(picked.iter());
                let mut settings = strip;
                settings.push(("trim".to_owned(), shift));
                for (effect, params) in &inserts {
                    settings.extend(params.iter().map(|(k, v)| (format!("{effect}/{k}"), *v)));
                }
                if settings != row.level_of {
                    let (excerpt, rate) = (r.analysis.excerpt.clone(), r.analysis.rate);
                    let handle = std::thread::spawn(move || {
                        audiostrada_rt::thread::lower_current_thread();
                        rules::level_kept(&excerpt, rate, shift, &picked)
                    });
                    row.leveling = Some((settings, handle));
                    running += 1;
                }
            }
            busy |= row.leveling.is_some();
        }
        // The new levels are heard together, once all are known: each preview rewrites the
        // tracks, and one after another they would click.
        if leveled && !busy {
            self.dirty = true;
        }
        busy
    }

    /// Measures the mix heard, in the background, whenever the proposal changed and every
    /// track is ready; true while it is measured.
    fn measure_mix(&mut self, doc: &mut Document) -> bool {
        if let Some(m) = &mut self.mix {
            match m.poll(doc) {
                None => return true,
                Some(Ok((left, right, _))) => {
                    let peak = left
                        .iter()
                        .chain(&right)
                        .fold(0.0f32, |m, x| m.max(x.abs()));
                    self.mix_peak = Some(20.0 * peak.max(1e-6).log10());
                    self.master_dirty = true;
                }
                Some(Err(_)) => self.mix_peak = None,
            }
            self.mix_kept = self.mix.take().and_then(|m| m.keep());
        } else if let Some(kept) = &mut self.mix_kept {
            kept.update();
        }
        let ready = self
            .rows
            .iter()
            .all(|r| matches!(r.state, State::Ready(_) | State::Failed(_)));
        if self.mix_stale && ready && self.after && !self.dirty && !self.held {
            self.mix_stale = false;
            let kept = self.mix_kept.take();
            self.mix = doc.start_mix_render(kept).ok().map(Box::new);
        }
        self.mix.is_some()
    }

    /// Proposes again at the strengths set, keeping what was ticked and dosed by hand.
    /// While a knob is turned the proposal is heard every so often, in full once let go; the
    /// tracks' levels, each a render of its own, wait for it.
    fn follow_knobs(&mut self, ui: &Ui, settled: bool) {
        let doses = [
            self.clean.0,
            self.bring.0,
            self.depth,
            self.ambience,
            self.wide,
            self.balance,
            self.flavor.amount,
        ];
        let moved = doses != self.last_doses;
        self.last_doses = doses;
        self.held = ui.ctx().dragged_id().is_some();
        let now = ui.input(|i| i.time);
        if settled {
            self.dirty = true;
        } else if moved && self.held && now - self.last_live >= LIVE {
            self.last_live = now;
            self.dirty = true;
        }
    }

    fn repropose(&mut self, mode: Mode) {
        for row in &mut self.rows {
            if let State::Ready(r) = &mut row.state {
                let mut steps = propose(
                    &r.analysis,
                    r.instrument,
                    mode,
                    (self.clean, self.bring, self.flavor),
                    row.bus.as_ref(),
                    &row.hands,
                );
                carry(&picks(&r.steps), &mut steps);
                r.steps = steps;
            }
        }
    }

    /// The console color written to the project: the style's, when it brings one.
    fn written_console(&self, mode: Mode) -> Option<Console> {
        (mode.brings_out() && self.flavor.character.console() != 0 && !self.single())
            .then(|| self.console())
    }

    /// A single track: its own page, nothing that belongs to the whole mix (console, balance,
    /// width, buses, the master's room, the settings kept for the next time).
    fn single(&self) -> bool {
        self.rows.iter().filter(|r| r.group.is_none()).count() == 1
    }

    /// Moves the measuring, the proposal heard and the master's room on; true while something
    /// is still being worked out.
    fn advance(&mut self, doc: &mut Document, mode: Mode) -> bool {
        self.poll(doc, mode);
        let leveling = self.levels();
        // Another ambience changes the reverbs' rooms: their buses fade out first, so that
        // nothing clicks, and come back once the new settings are heard.
        let playing = doc.player().engine().playing();
        // The tracks are heard as they are until Continue leaves their check.
        let hearing = self.view != View::Check;
        if self.fading > 0 {
            self.fading -= 1;
        } else if self.dirty
            && hearing
            && playing
            && self.after
            && self.heard_ambience.is_some_and(|a| a != self.space().0)
        {
            self.fade_out(doc);
            self.fading = 2;
        }
        if self.fading == 0 && self.dirty && hearing && self.preview(doc, mode) {
            self.dirty = false;
            self.mix_stale = true;
            self.master_dirty = true;
            self.heard_ambience = Some(self.space().0);
            self.fade_in(doc);
        }
        let mixing = self.measure_mix(doc);
        if self.master_dirty && self.after && !self.single() {
            self.master_dirty = false;
            let db = self.lowered();
            let mut heard = self.heard_room.take();
            let heard_db = db.filter(|_| !self.compensated);
            doc.history_mut().modify_unrecorded(|p| {
                write::master_headroom(p, db);
                heard = hear_room(p, heard, heard_db);
            });
            self.heard_room = heard;
        }
        let measuring = self
            .rows
            .iter()
            .any(|r| !matches!(r.state, State::Ready(_) | State::Failed(_)));
        measuring || leveling || mixing || self.mix_stale || self.dirty || self.fading > 0
    }

    /// Brings the space buses' faders down (the engine ramps them), keeping where they were.
    fn fade_out(&mut self, doc: &mut Document) {
        let mut faded = Vec::new();
        doc.history_mut().modify_unrecorded(|p| {
            for bus in write::space_buses(p) {
                if let Some(t) = p.track_mut(bus) {
                    faded.push((bus, t.gain_db));
                    t.gain_db = -80.0;
                }
            }
        });
        self.faded.extend(faded);
    }

    /// Brings the space buses faded out back.
    fn fade_in(&mut self, doc: &mut Document) {
        if self.faded.is_empty() {
            return;
        }
        let faded = std::mem::take(&mut self.faded);
        doc.history_mut().modify_unrecorded(|p| {
            for (bus, gain) in faded {
                if let Some(t) = p.track_mut(bus) {
                    t.gain_db = gain;
                }
            }
        });
    }

    /// Switches the whole Express Mix off or back on, in one undo step; with the window open,
    /// Before and After are what is compared.
    pub fn switch(&mut self, doc: &mut Document) {
        if self.mode.is_some() {
            self.after = !self.after;
            self.dirty = true;
            return;
        }
        if !write::any(doc.project()) {
            doc.notify(tr("No Express Mix in this project yet").to_owned());
            return;
        }
        let on = doc.project().express_off.is_some();
        let label = if on {
            tr("Switch the Express Mix back on")
        } else {
            tr("Switch the Express Mix off")
        };
        doc.history_mut().edit(label, |p| write::switch(p, on));
    }

    /// Shows the window, a window of its own that goes to any screen; true when it asks to
    /// play or pause.
    pub fn show(&mut self, ctx: &egui::Context, doc: &mut Document) -> bool {
        if let Some((tracks, mode)) =
            ctx.data_mut(|d| d.remove_temp::<(Vec<TrackId>, Mode)>(request_id()))
        {
            self.cancel(doc);
            self.open(doc, tracks, mode);
        }
        let Some(mode) = self.mode else {
            return false;
        };
        if self.advance(doc, mode) {
            let soon = if self.fading > 0 { 16 } else { 100 };
            ctx.request_repaint_after(std::time::Duration::from_millis(soon));
        }
        if matches!(self.view, View::Track(k) if k >= self.rows.len()) {
            self.view = View::Overview;
        }
        let mut asked = Asked::default();
        let playing = doc.player().engine().playing();
        // Screenshots: drawn inside the main window, to be captured with it.
        if std::env::var("AUDIOSTRADA_SCREENSHOT_ACTION").is_ok_and(|a| a == "PrepareTracks") {
            ctx.set_embed_viewports(true);
        }
        let id = egui::ViewportId::from_hash_of("express-mix");
        // Linux: a window opened over a floating editor stayed behind it, without the focus.
        if std::mem::take(&mut self.raise) && cfg!(all(unix, not(target_os = "macos"))) {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(format!("{} — AudioStrada", tr("Express Mix")))
            .with_inner_size([WIDTH, HEIGHT])
            .with_min_inner_size([760.0, 540.0]);
        let builder =
            crate::floating_builder(ctx, id, crate::Floating::Editor(ctx.viewport_id()), builder);
        ctx.show_viewport_immediate(id, builder, |ui, _| {
            crate::pace_input_frame(ui.ctx());
            crate::window_shortcuts(ui.ctx());
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                asked.close = true;
            }
            let p = theme::current_for(ui.ctx());
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(p.panel))
                .show(ui, |ui| {
                    // Drawn inside the main window (screenshots), it keeps its own size.
                    let size = if ui.ctx().embed_viewports() {
                        vec2(WIDTH, HEIGHT)
                    } else {
                        ui.available_size()
                    };
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.header(ui, &p, mode, size.x);
                    let body = (size.y - 58.0 - PLAYHEAD - 54.0).max(300.0);
                    self.body(ui, &p, doc, mode, vec2(size.x, body));
                    self.playhead(ui, doc, size.x);
                    self.footer(ui, &p, playing, size.x, &mut asked);
                });
        });
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
        }
        if asked.apply {
            self.apply(doc, mode);
        } else if asked.close {
            self.cancel(doc);
        }
        asked.play
    }
}

#[cfg(test)]
mod tests {
    use super::project_time;

    #[test]
    fn times_of_the_audio_measured_land_where_they_play_in_the_project() {
        let timeline = [(0.0, 0.0), (102.0, 9_000.0)];
        assert_eq!(project_time(&timeline, 40.0), 40.0);
        assert_eq!(project_time(&timeline, 105.0), 9_003.0);
        assert_eq!(project_time(&[], 7.0), 7.0);
    }
}
