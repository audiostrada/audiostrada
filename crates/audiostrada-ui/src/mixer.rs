//! Mixing console: one vertical strip per track (input, inserts, sends, routing, VCA, pan,
//! fader and meter), the master with loudness readings on the right, insert editors in
//! windows. Every change goes through the undo history.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use audiostrada_core::automation::{AutomationMode, AutomationTarget};
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{History, InsertId, Project, Track, TrackId, TrackKind};
use audiostrada_io::tools::gain_to_db;
use eframe::egui::{self, Align, Color32, Layout, Rect, Response, RichText, Sense, Ui, pos2, vec2};

use crate::dialog;
use crate::dialogs;
use crate::document::Document;
use crate::effect_editors;
use crate::effect_frame;
use crate::i18n::tr;
use crate::settings::{ERROR, OK, WARN};
use crate::theme;
use crate::trf;
use crate::widgets;
use audiostrada_core::groups::{self, Link};

mod chain_dialog;
mod editor_windows;
mod inserts;
mod master;
mod menus;
mod rack;
mod sends;
mod strip;

use chain_dialog::*;
pub(crate) use chain_dialog::{save_chain_dialog, save_chain_menu};
pub(crate) use editor_windows::keep_height;
use inserts::*;
use master::*;
use menus::*;
pub(crate) use menus::{
    add_bus, add_vca, bus_name, group_selection, group_submenu, input_choices, input_label,
    learn_menu, learn_menu_with, output_label, output_menu, route_to_new_bus, vca_submenu,
};
use sends::*;
use strip::*;

const STRIP_WIDTH: f32 = 104.0;
/// The gap between two strips.
const STRIP_GAP: f32 = 3.0;
/// The switches beside a full strip's fader (mute, solo, arm, input, automation), one under
/// the other: the fader is never shorter, or the strips would not follow it.
const MIN_FADER: f32 = 5.0 * 20.0 + 4.0 * 3.0 + 4.0;
/// The column beside a docked strip's fader (the channel strip, FX, Sends, then the switches
/// two by two): the fader is never shorter, so that every strip keeps the same height.
const DOCKED_COLUMN: f32 = 3.0 * 22.0 + 3.0 * 24.0 + 6.0;
/// Width of a strip of the compact mixer.
const NARROW_WIDTH: f32 = 46.0;
/// Height kept above a narrow strip's fader for its name.
const NAME_ROOM: f32 = 110.0;
/// Strip height from which a docked mixer shows the insert and send slots, as in its own
/// window: room for the fader and both lists.
const FULL_STRIPS_HEIGHT: f32 = 560.0;
/// Height of the channel strip section of tall strips.
const STRIP_SECTION: f32 = 76.0;
/// What showing the send lists adds besides their own height (title, frame, the master's
/// monitoring list), until measured.
const SENDS_EXTRA: f32 = 40.0;
const FADER_MIN_DB: f32 = -60.0;
const FADER_MAX_DB: f32 = audiostrada_core::model::MAX_TRACK_GAIN_DB;

#[derive(Debug)]
pub struct MixerView {
    doc: Rc<RefCell<Document>>,
    /// Only the selected track's strip and the master's (the track strip panel).
    pub single: bool,
    /// Width of the track strip and of the whole panel's strips, measured when drawn.
    single_strip: f32,
    pub single_width: f32,
    /// Narrow strips, but for the one opened by a click.
    pub compact: bool,
    /// The master at the left of the tracks.
    pub master_left: bool,
    rack: rack::RackState,
    expanded: Option<TrackId>,
    /// Height under the fader rows, as measured last frame.
    bottom_last: f32,
    /// Plugins whose own window opens (or comes to the front) once they are loaded.
    open_gui: Vec<(Channel, InsertId)>,
    /// The selection the windows last followed, and a track to select for a window opened.
    followed: Vec<TrackId>,
    reveal: Option<TrackId>,
    /// Where this view's windows were, kept in the context's data (see [`WindowPlaces`]).
    places: egui::Id,
    /// The project went to the background: its windows reopen where they were last.
    parked: bool,
    /// Commands chosen in track menus, run by the application.
    pub requests: Vec<crate::actions::Action>,
    /// Track to export, chosen in its menu.
    pub stem_request: Option<TrackId>,
    editors: Vec<(Channel, InsertId)>,
    /// Tracks whose name plate is being dragged to another place.
    dragging: Option<Vec<TrackId>>,
    /// Insert being dragged (its channel, id and name), and where it would land.
    fx_drag: Option<(Channel, InsertId, String)>,
    /// Window the insert drag started in: it is dropped there.
    fx_viewport: egui::ViewportId,
    fx_target: Option<FxTarget>,
    /// The strip under the pointer, when not over its insert list: the end of that list.
    fx_fallback: Option<FxTarget>,
    /// Editors to bring to the front (their insert clicked again, their track selected).
    raise: Vec<InsertId>,
    /// The instrument the browser was opened to replace ("Change instrument…"); an
    /// instrument chosen otherwise is layered on those leading its track.
    replace_instrument: bool,
    /// The insert the browser was opened to replace ("Replace…").
    replacing: Option<(Channel, InsertId)>,
    /// The window to give the focus back to, and when: windows brought to the front for a
    /// track selected take it on the way.
    refocus: Option<(egui::ViewportId, f64)>,
    error: Option<String>,
    browser: crate::effect_browser::Shared,
    /// Parameters of open plugin editors.
    plugin_params: HashMap<InsertId, Vec<audiostrada_plugins::ParamDesc>>,
    param_filter: String,
    /// Fader travel, sized to fill the panel height.
    fader_height: f32,
    /// The track whose name is being typed on its plate, and the name so far.
    renaming: Option<(TrackId, String)>,
    /// The send whose settings window is open: its track and its destination.
    send_window: Option<(TrackId, TrackId)>,
    /// Last frame's strips and the room they had: the faders take the difference.
    fit: Option<(f32, f32)>,
    /// The lowest edge of the strips drawn this frame.
    strips_bottom: f32,
    /// Memory of the dedicated effect editors.
    editor_states: HashMap<InsertId, effect_editors::EditorState>,
    /// Sections shown, from the panel height.
    sizes: StripSizes,
    /// Height of the strips without their lists, measured with and without the send lists
    /// (full strips): their difference is what showing the send lists costs.
    fixed_with_sends: Option<f32>,
    fixed_without_sends: Option<f32>,
    /// Tallest parts above and below the faders at the last frame, so every fader lines up.
    top_height: f32,
    /// Height of the tracks' fader row, which the master's matches.
    row_height: f32,
    /// Tallest top part of the last frame: strips drawn before a taller one still line up.
    top_last: f32,
    /// The same for the narrow strips of the compact mixer, which line up among themselves:
    /// the strip open full width has a taller top.
    narrow_top: f32,
    narrow_last: f32,
    bottom_height: f32,
    /// The mixer is in its own window rather than docked.
    pub detached: bool,
    /// The strips show their insert and send slots (own window, or docked and tall enough);
    /// else buttons beside the fader open them in popovers, leaving the height to the fader.
    full_strips: bool,
}

/// A list of a docked strip, shown in a popover from its button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum List {
    Inserts,
    Sends,
    Monitor,
}

/// Height of an insert or send slot, with its spacing.
const SLOT: f32 = 20.0;
/// Diameter of a strip's pan knob, as an effect's; a narrow strip's is smaller.
const PAN_KNOB: f32 = 40.0;
const PAN_KNOB_NARROW: f32 = 32.0;
/// Height of the buttons under the master's readings.
const MASTER_BUTTON: f32 = 20.0;

/// Ctrl (Cmd) held: the control moves its own track alone, out of its group.
pub(crate) fn clutch(ui: &Ui) -> bool {
    ui.input(|i| i.modifiers.command)
}

/// The other selected tracks when `id` is part of a selection of several, else none.
fn selection_with(doc: &Document, id: TrackId) -> Vec<TrackId> {
    if doc.is_track_selected(id) && doc.selected_tracks().len() > 1 {
        doc.selected_tracks().to_vec()
    } else {
        Vec::new()
    }
}

/// The audio tracks of the selection `id` is part of, else `id` alone.
fn audio_selection_with(doc: &Document, project: &Project, id: TrackId) -> Vec<TrackId> {
    let mut tracks = selection_with(doc, id);
    tracks.retain(|t| project.track(*t).is_some_and(|t| t.kind.carries_audio()));
    if tracks.is_empty() {
        tracks.push(id);
    }
    tracks
}

/// Payload of a strip or track header being dragged to reorder tracks.
#[derive(Clone, Debug)]
pub(crate) struct DraggedTracks(pub Vec<TrackId>);

/// An editor in its own system window, which can go to another screen; false once closed.
/// Numbers the mixer views, one per project tab, to keep their windows' places apart.
static NEXT_VIEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Heights of the strip sections, from the panel height.
#[derive(Clone, Copy, Debug)]
struct StripSizes {
    fx: f32,
    sends: Option<f32>,
    input: bool,
}

impl StripSizes {
    /// Splits the strip height: the fader gets its share first, the insert and send lists
    /// what is left. `fixed` is the height of everything else without the send lists, and
    /// `sends_extra` what showing them adds besides their own height: the same room gives
    /// the same choice whichever was shown before, or the lists would come and go at each
    /// frame.
    fn new(available: f32, fixed: f32, sends_extra: f32) -> Self {
        // The channel strip section is taken from the fader, not from the lists.
        let fader = ((available * 0.4).clamp(120.0, 320.0) - STRIP_SECTION).max(120.0);
        let lists = available - fixed - fader;
        let with_sends = lists - sends_extra;
        let fx = (available * 0.22).clamp(46.0, 150.0);
        let sends = (available * 0.11).clamp(34.0, 90.0);
        let (fx, sends) = if with_sends >= fx + sends {
            (fx, Some(sends))
        } else if with_sends >= 46.0 + 34.0 {
            let fx = (with_sends * 0.62).max(46.0);
            (fx, Some((with_sends - fx).max(34.0)))
        } else {
            // The controls and one insert at least: the list scrolls.
            (lists.max(44.0), None)
        };
        Self {
            fx,
            sends,
            input: available >= 520.0,
        }
    }

    fn lists(&self) -> f32 {
        self.fx + self.sends.unwrap_or(0.0)
    }

    fn rounded(self) -> Self {
        Self {
            fx: self.fx.round(),
            sends: self.sends.map(f32::round),
            input: self.input,
        }
    }

    /// Less than a pixel apart, with the same sections.
    fn close_to(&self, other: &Self) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() < 1.0;
        self.input == other.input
            && near(self.fx, other.fx)
            && match (self.sends, other.sends) {
                (Some(a), Some(b)) => near(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

pub(crate) fn format_time(samples: u64, rate: u32) -> String {
    let secs = samples as f64 / f64::from(rate.max(1));
    format!("{:02}:{:06.3}", (secs / 60.0) as u64, secs % 60.0)
}

/// Ends a merged undo gesture once the pointer is released.
pub(crate) fn end_gesture(history: &mut History, response: &Response) {
    if released(response) {
        history.end_gesture();
    }
}

/// Display name of a built-in effect or plugin key.
pub(crate) fn effect_name(doc: &Document, key: &str) -> String {
    if key == routing::PARALLEL {
        return tr("Parallel chain").to_owned();
    }
    if let Some(info) = audiostrada_dsp::info(key) {
        return tr(info.name).to_owned();
    }
    if let Some(p) = doc.player().plugins().find(key) {
        return p.name.clone();
    }
    // Not installed: the name the other DAW gave it, else its identifier.
    fn named<'a>(inserts: &'a [audiostrada_core::Insert], key: &str) -> Option<&'a str> {
        inserts.iter().find_map(|i| {
            (i.effect == key)
                .then_some(i.name.as_deref())
                .flatten()
                .or_else(|| i.branches.iter().find_map(|b| named(&b.inserts, key)))
        })
    }
    let project = doc.project();
    project
        .tracks
        .iter()
        .map(|t| t.inserts.as_slice())
        .chain([project.master.inserts.as_slice()])
        .find_map(|inserts| named(inserts, key))
        .map_or_else(|| key.to_owned(), str::to_owned)
}

/// A built-in instrument or an instrument plugin.
fn is_instrument(doc: &Document, effect: &str) -> bool {
    audiostrada_dsp::info(effect).map_or_else(
        || {
            doc.player()
                .plugins()
                .find(effect)
                .is_some_and(|d| d.instrument)
        },
        |i| i.instrument,
    )
}

/// Name of a channel's owner in titles and hints.
pub(crate) fn owner_name(project: &Project, channel: Channel) -> &str {
    match channel {
        Channel::Master => tr("Master"),
        Channel::Track(t) => project.track(t).map_or("?", |t| t.name.as_str()),
        Channel::Clip(c) => {
            audiostrada_core::edit::clip(project, c).map_or("?", |c| c.name.as_str())
        }
    }
}

fn color(track: &Track) -> Color32 {
    theme::track_color(track.color)
}

/// File slots of a built-in effect: what is loaded, with buttons to load or remove.
fn effect_files(
    ui: &mut Ui,
    doc: &mut Document,
    channel: Channel,
    insert: &audiostrada_core::Insert,
    info: &audiostrada_dsp::EffectInfo,
) {
    egui::Grid::new(("effect-files", insert.id.0))
        .num_columns(3)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            for slot in info.files {
                ui.label(RichText::new(tr(slot.name)).strong());
                let loaded = insert.files.get(slot.id);
                ui.vertical(|ui| match loaded {
                    None => {
                        ui.add(egui::Label::new(RichText::new(tr("None")).weak()).extend());
                    }
                    Some(path) => {
                        let name = path
                            .file_stem()
                            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                        ui.label(name).on_hover_text(path.display().to_string());
                        match doc.player().effect_file(insert.id, slot.id) {
                            Some(Ok(text)) if !text.is_empty() => {
                                ui.label(RichText::new(text).small().weak());
                            }
                            Some(Err(e)) => {
                                ui.colored_label(ERROR, e);
                            }
                            _ => {}
                        }
                    }
                });
                ui.horizontal(|ui| {
                    load_button(ui, doc, channel, insert.id, slot);
                    if loaded.is_some() && ui.button(tr("Remove")).clicked() {
                        let _ = doc.set_effect_file(channel, insert.id, slot.id, None);
                    }
                });
                ui.end_row();
            }
        });
}

/// "Load…" for an effect's file slot, through the system's file chooser; true once a file
/// was chosen and loaded.
pub(crate) fn load_button(
    ui: &mut Ui,
    doc: &mut Document,
    channel: Channel,
    insert: InsertId,
    slot: &'static audiostrada_dsp::FileSlot,
) -> bool {
    let open = ui.button(tr("Load…")).clicked();
    let (pack, name, extensions) = (
        slot.kind == audiostrada_dsp::FileKind::Pack,
        slot.name,
        slot.extensions,
    );
    let id = ("effect-file", channel, insert, slot.id);
    let Some(file) = crate::dialogs::ask(ui.ctx(), id, open, move || {
        let dialog = crate::dialogs::file_dialog().set_title(tr(name));
        let dialog = crate::dialogs::in_last_folder(dialog, "effect-file");
        if pack {
            crate::dialogs::remembered_dir("effect-file", dialog.pick_folder())
        } else {
            let picked = dialog.add_filter(tr(name), extensions).pick_file();
            crate::dialogs::remembered("effect-file", picked)
        }
    }) else {
        return false;
    };
    match doc.set_effect_file(channel, insert, slot.id, Some(&file)) {
        Ok(()) => true,
        Err(e) => {
            doc.notify(trf!(
                "Cannot load {file}: {e}",
                file = file.display(),
                e = e
            ));
            false
        }
    }
}

/// A value in a small well `width` wide.
impl MixerView {
    /// The tracks a VCA controls, in its strip: a click selects one, × takes it out.
    fn vca_members(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        vca: TrackId,
        width: f32,
    ) {
        let members: Vec<&Track> = project
            .tracks
            .iter()
            .filter(|t| t.vca == Some(vca))
            .map(|t| t.as_ref())
            .collect();
        if members.is_empty() {
            return;
        }
        ui.add_space(6.0);
        let mut removed = None;
        egui::ScrollArea::vertical()
            .id_salt(("vca-members", vca.0))
            .max_height(220.0)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for member in members {
                    let (row, response) =
                        ui.allocate_exact_size(vec2(width - 12.0, 18.0), Sense::click());
                    let p = theme::current(ui);
                    let selected = doc.is_track_selected(member.id);
                    if selected || response.hovered() {
                        ui.painter().rect_filled(
                            row,
                            3.0,
                            if selected { p.pressed } else { p.hover },
                        );
                    }
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            row.min + vec2(2.0, 3.0),
                            vec2(3.0, row.height() - 6.0),
                        ),
                        1.0,
                        color(member),
                    );
                    let close = Rect::from_center_size(
                        pos2(row.right() - 8.0, row.center().y),
                        vec2(14.0, 14.0),
                    );
                    let font = egui::FontId::proportional(11.0);
                    let room = (row.width() - 28.0).max(10.0);
                    let mut text = member.name.clone();
                    let mut name = ui
                        .painter()
                        .layout_no_wrap(text.clone(), font.clone(), p.text);
                    while name.size().x > room && text.chars().count() > 1 {
                        text.pop();
                        name = ui.painter().layout_no_wrap(
                            format!("{}…", text.trim_end()),
                            font.clone(),
                            p.text,
                        );
                    }
                    let clipped = Rect::from_min_max(
                        row.min + vec2(9.0, 0.0),
                        pos2(close.left() - 2.0, row.bottom()),
                    );
                    ui.painter().with_clip_rect(clipped).galley(
                        pos2(clipped.left(), row.center().y - name.size().y / 2.0),
                        name,
                        p.text,
                    );
                    let x = ui.interact(
                        close,
                        ui.scope_id().with(("vca-out", vca.0, member.id.0)),
                        Sense::click(),
                    );
                    if response.hovered() || x.hovered() {
                        ui.painter().text(
                            close.center(),
                            egui::Align2::CENTER_CENTER,
                            "×",
                            egui::FontId::proportional(13.0),
                            if x.hovered() { theme::RECORD } else { p.text },
                        );
                    }
                    if x.on_hover_text(tr("Take this track out of the VCA"))
                        .clicked()
                    {
                        removed = Some(member.id);
                    } else if response.on_hover_text(member.name.clone()).clicked() {
                        doc.select_track(member.id, crate::document::SelectMode::Only);
                    }
                }
            });
        if let Some(t) = removed {
            doc.history_mut().edit(tr("Take out of the VCA"), |p| {
                let _ = routing::set_vca(p, t, None);
            });
        }
    }
}

/// What each column of the groups table links, with its help.
fn link_labels(link: Link) -> (&'static str, &'static str) {
    match link {
        Link::Gain => (
            tr("Level"),
            tr("Faders move together, keeping their balance"),
        ),
        Link::Pan => (tr("Pan"), tr("Pans move together, by as much")),
        Link::Sends => (
            tr("Sends"),
            tr("Sends to the same bus move together, keeping their balance"),
        ),
        Link::Mute => (tr("Mute"), tr("Mute")),
        Link::Solo => (tr("Solo"), tr("Solo")),
        Link::Arm => (tr("Arm"), tr("Record arm")),
        Link::Fx => (tr("FX"), tr("Bypass of the inserts")),
        Link::Automation => (tr("Auto"), tr("Automation mode")),
        Link::Polarity => ("Ø", tr("Polarity")),
        Link::Edit => (
            tr("Edit"),
            tr(
                "Clicking a clip or a track in the timeline selects the members' too: cuts, \
                 moves, trims and fades apply to all",
            ),
        ),
    }
}

/// A button 13 px tall for a section title, at least `width` wide, lit with `lit` when given:
/// drawn by hand so that it lines up with the title whatever the style's button height.
fn title_button_wide(ui: &mut Ui, text: &str, lit: Option<Color32>, width: f32) -> Response {
    let p = theme::current(ui);
    let font = egui::FontId::proportional(8.5);
    let ink = if lit.is_some() {
        Color32::BLACK
    } else {
        theme::mix(p.weak, p.text, 0.35)
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, ink);
    let size = vec2((galley.size().x + 8.0).max(22.0).max(width), 13.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = match lit {
        Some(color) => color,
        None if response.hovered() => p.hover,
        None => p.surface,
    };
    ui.painter().rect_filled(rect, 3.0, fill);
    if lit.is_none() {
        // Edged, so that it stands out on a strip washed in its track's color.
        ui.painter().rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.0, Color32::from_black_alpha(if p.dark { 90 } else { 40 })),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        if response.hovered() && lit.is_none() {
            p.text
        } else {
            ink
        },
    );
    response
}

/// What a monitoring mode does, for its button.
fn monitoring_help(mode: audiostrada_core::Monitoring) -> &'static str {
    use audiostrada_core::Monitoring;
    match mode {
        Monitoring::Auto => tr(
            "Automatic: hears its input while armed, as set in the preferences (always, or only \
             while stopped or recording)",
        ),
        Monitoring::Input => tr("Input: always hears its input, armed or not"),
        Monitoring::Off => tr("Off: never hears its input (heard through the audio interface)"),
    }
}

/// The input monitoring button of a track: a click goes to the next mode (for the selection
/// the track is part of), a right-click chooses one.
pub(crate) fn monitor_toggle(
    ui: &mut Ui,
    rect: Rect,
    doc: &mut Document,
    track: &Track,
    flat: bool,
) {
    use audiostrada_core::Monitoring;
    let id = track.id;
    let response = ui.interact(rect, ui.scope_id().with(("monitor", id.0)), Sense::click());
    let hearing = doc.player().monitoring(id);
    paint_monitor_toggle(ui, rect, &response, track.monitor, hearing, flat);
    let state = if hearing {
        tr("It hears its input now.")
    } else {
        tr("It does not hear its input now.")
    };
    let response = response.on_hover_text(format!(
        "{}\n{state}\n{}",
        monitoring_help(track.monitor),
        tr("Click for the next mode, right-click to choose")
    ));
    let mut tracks = selection_with(doc, id);
    if tracks.is_empty() {
        tracks.push(id);
    }
    let set = |doc: &mut Document, mode: Monitoring| {
        doc.history_mut().edit(tr("Input monitoring"), |p| {
            for &t in &tracks {
                if let Some(t) = p.track_mut(t) {
                    t.monitor = mode;
                }
            }
        });
    };
    if response.clicked() {
        set(
            doc,
            match track.monitor {
                Monitoring::Auto => Monitoring::Input,
                Monitoring::Input => Monitoring::Off,
                Monitoring::Off => Monitoring::Auto,
            },
        );
    }
    response.context_menu(|ui| {
        for mode in [Monitoring::Auto, Monitoring::Input, Monitoring::Off] {
            if ui
                .selectable_label(track.monitor == mode, monitoring_help(mode))
                .clicked()
            {
                set(doc, mode);
                ui.close();
            }
        }
    });
}

/// A titled box of fixed height whose content scrolls.
fn section(
    ui: &mut Ui,
    title: Option<&str>,
    height: f32,
    id: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut Ui),
) {
    let p = theme::current(ui);
    ui.add_space(2.0);
    if let Some(title) = title {
        ui.horizontal(|ui| {
            ui.set_height(13.0);
            ui.add_space(4.0);
            ui.label(RichText::new(title).size(8.0).color(p.weak));
        });
    }
    // No box around the list: a hairline over it.
    let line = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        line,
        egui::Stroke::new(1.0, p.weak.gamma_multiply(0.16)),
    );
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, 3))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    add(ui);
                });
        });
}

/// True when a gesture on the control ended this frame.
fn released(response: &Response) -> bool {
    response.drag_stopped() || (response.changed() && !response.dragged())
}

/// What the VCA of a track adds to its level, in dB.
pub(crate) fn vca_offset(doc: &Document, track: &Track) -> f32 {
    let Some(v) = track.vca.and_then(|v| doc.project().track(v)) else {
        return 0.0;
    };
    doc.automation_value(Channel::Track(v.id), &AutomationTarget::Gain)
        .unwrap_or(v.gain_db)
}

/// Whether a track is muted, by its switch or by its automation.
pub(crate) fn shown_mute(doc: &Document, track: &Track) -> bool {
    let automated = doc.automation_value(Channel::Track(track.id), &AutomationTarget::Mute);
    track.mute || automated.is_some_and(|v| v >= 0.5)
}

/// Flips a track's mute, written as automation when its mode does; `alone` leaves its group.
pub(crate) fn flip_mute(doc: &mut Document, track: &Track, alone: bool) {
    let channel = Channel::Track(track.id);
    let mute = !shown_mute(doc, track);
    let value = f32::from(u8::from(mute));
    if doc.automation_gesture(channel, &AutomationTarget::Mute, Some(value)) {
        // Switches keep writing until playback stops; in Read they only flip once.
        if !(doc.automation_mode(channel).writes() && doc.player().engine().playing()) {
            doc.automation_gesture(channel, &AutomationTarget::Mute, None);
        }
        return;
    }
    doc.history_mut()
        .edit(&trf!("Mute {name}", name = track.name), |p| {
            groups::maybe_alone(p, alone, |p| {
                groups::set_switch(p, track.id, Link::Mute, mute)
            })
        });
}

pub(crate) fn flip_solo(doc: &mut Document, track: &Track, alone: bool) {
    doc.history_mut()
        .edit(&trf!("Solo {name}", name = track.name), |p| {
            groups::maybe_alone(p, alone, |p| {
                groups::set_switch(p, track.id, Link::Solo, !track.solo)
            })
        });
}

pub(crate) fn flip_arm(doc: &mut Document, track: &Track, alone: bool) {
    doc.history_mut().modify_unrecorded(|p| {
        groups::maybe_alone(p, alone, |p| {
            groups::set_switch(p, track.id, Link::Arm, !track.armed)
        })
    });
}

/// Routes a control change through automation, falling back to a static edit; ends the
/// gesture when the control is released.
pub(crate) fn automated_control(
    doc: &mut Document,
    channel: Channel,
    target: &AutomationTarget,
    changed: Option<f32>,
    response: &Response,
    static_edit: impl FnOnce(&mut Document, f32),
) {
    if let Some(value) = changed
        && !doc.automation_gesture(channel, target, Some(value))
    {
        static_edit(doc, value);
    }
    if released(response) {
        doc.automation_gesture(channel, target, None);
        doc.history_mut().end_gesture();
    }
}

impl MixerView {
    pub fn new(doc: Rc<RefCell<Document>>) -> Self {
        Self {
            doc,
            single: false,
            single_strip: STRIP_WIDTH + 18.0,
            single_width: 0.0,
            compact: false,
            master_left: false,
            rack: Default::default(),
            expanded: None,
            bottom_last: 0.0,
            open_gui: Vec::new(),
            followed: Vec::new(),
            reveal: None,
            places: egui::Id::unique((
                "mixer-windows",
                NEXT_VIEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            )),
            parked: false,
            requests: Vec::new(),
            stem_request: None,
            editors: Vec::new(),
            dragging: None,
            fx_drag: None,
            fx_viewport: egui::ViewportId::ROOT,
            fx_target: None,
            fx_fallback: None,
            raise: Vec::new(),
            replace_instrument: false,
            replacing: None,
            refocus: None,
            error: None,
            browser: Default::default(),
            plugin_params: HashMap::new(),
            param_filter: String::new(),
            fader_height: 160.0,
            renaming: None,
            send_window: None,
            fit: None,
            strips_bottom: 0.0,
            editor_states: HashMap::new(),
            sizes: StripSizes::new(600.0, 230.0, SENDS_EXTRA),
            fixed_with_sends: None,
            fixed_without_sends: None,
            top_height: 0.0,
            row_height: 0.0,
            top_last: 0.0,
            narrow_top: 0.0,
            narrow_last: 0.0,
            bottom_height: 0.0,
            detached: true,
            full_strips: true,
        }
    }

    /// The project goes to the background: the plugin windows it closed open again on return.
    pub fn park(&mut self, plugin_windows: Vec<(Channel, InsertId)>) {
        self.parked = true;
        for window in plugin_windows {
            if !self.open_gui.contains(&window) {
                self.open_gui.push(window);
            }
        }
    }

    /// Clears per-project state after another document was opened.
    pub fn reset(&mut self) {
        self.editors.clear();
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if !self.single {
            self.toolbar(ui);
            self.missing_media(ui);
        }
        let doc_rc = Rc::clone(&self.doc);
        let mut doc = doc_rc.borrow_mut();
        doc.update_levels();
        let project = doc.project().clone();
        let shown = doc.selected_tracks().first().copied();
        let master_width = STRIP_WIDTH + 44.0;
        // Strips fill the panel: the fader takes what the other sections leave.
        let available = ui.available_height() - 16.0;
        // Last frame's strips, which `top_height` and `bottom_height` measured.
        let measured_full = self.full_strips;
        self.full_strips = self.detached || available >= FULL_STRIPS_HEIGHT;
        // The name plate and the space after it.
        let plate = plate_height(self.detached) + 4.0;
        // Height of the strip without the fader and the lists, as measured last frame.
        let fixed = if self.top_height > 0.0 {
            (self.top_height + self.bottom_height + plate - self.sizes.lists()).max(120.0)
        } else {
            230.0
        };
        // Measured with or without the send lists, as last frame showed them; their cost is
        // the difference, once both were seen.
        let with_sends = self.sizes.sends.is_some();
        if self.top_height > 0.0 && measured_full {
            if with_sends {
                self.fixed_with_sends = Some(fixed);
            } else {
                self.fixed_without_sends = Some(fixed);
            }
        }
        let sends_extra = match (self.fixed_with_sends, self.fixed_without_sends) {
            (Some(with), Some(without)) => (with - without).max(0.0),
            _ => SENDS_EXTRA,
        };
        let fixed = if with_sends {
            fixed - sends_extra
        } else {
            fixed
        };
        // Whole pixels, changed by a pixel at least: measuring last frame's layout must not make
        // this one drift or swing (the name plates would shake).
        let mut sizes = StripSizes::new(available, fixed, sends_extra).rounded();
        // The lists as tall as the longest one and a "+" row: empty slots leave the room to
        // the faders, which stay lined up.
        // Rows of SLOT, the last without its spacing: the frame's margins center them.
        let rows = |n: usize| (n + 1) as f32 * SLOT - 2.0;
        let listed = |inserts: &[audiostrada_core::Insert], monitor: bool| {
            inserts
                .iter()
                .filter(|i| i.monitor == monitor && i.effect != routing::STRIP)
                .count()
        };
        let audio = project.tracks.iter().filter(|t| t.kind.carries_audio());
        let fx_rows = audio
            .clone()
            .map(|t| listed(&t.inserts, false))
            .chain([listed(&project.master.inserts, false)])
            .max()
            .unwrap_or(0);
        let send_rows = audio
            .map(|t| t.sends.len())
            .chain([listed(&project.master.inserts, true)])
            .max()
            .unwrap_or(0);
        sizes.fx = sizes.fx.min(rows(fx_rows));
        sizes.sends = sizes.sends.map(|h| h.min(rows(send_rows)));
        if !self.full_strips {
            sizes.fx = 0.0;
            sizes.sends = None;
        }
        if !sizes.close_to(&self.sizes) {
            self.sizes = sizes;
        }
        // Measured once the strips were drawn: they then fill the room exactly, no scrolling.
        let fader = match self.fit {
            Some((content, room)) => self.fader_height + (room - content - 1.0),
            None => available - self.top_height - self.bottom_height - plate - 6.0,
        }
        .max(if self.full_strips {
            MIN_FADER
        } else {
            DOCKED_COLUMN
        })
        .round();
        if (fader - self.fader_height).abs() >= 1.0 {
            self.fader_height = fader;
        }
        self.top_last = self.top_height;
        self.top_height = 0.0;
        self.narrow_last = self.narrow_top;
        self.narrow_top = 0.0;
        self.bottom_last = self.bottom_height;
        self.bottom_height = 0.0;
        self.fx_target = None;
        self.fx_fallback = None;
        // The empty space around the strips: a click clears the selection, a right-click adds.
        let empty = ui.interact(
            ui.available_rect_before_wrap(),
            ui.scope_id().with("mixer-empty"),
            Sense::click(),
        );
        let scrolled = egui::ScrollArea::vertical()
            .id_salt("mixer-vertical")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The strips' own height: the area and the separator take all the room.
                let top = ui.cursor().top();
                self.strips_bottom = top;
                let row = ui.horizontal_top(|ui| {
                    if self.master_left {
                        self.master_strip(ui, &mut doc, &project);
                        ui.separator();
                    }
                    let width = if self.single {
                        self.single_strip
                    } else if self.master_left {
                        ui.available_width()
                    } else {
                        (ui.available_width() - master_width - 8.0).max(80.0)
                    };
                    ui.allocate_ui_with_layout(
                        vec2(width, ui.available_height()),
                        Layout::left_to_right(Align::Min),
                        |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt("mixer-strips")
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    let strips = ui.horizontal_top(|ui| {
                                        let mut first = true;
                                        for (index, depth) in routing::visible_tracks(&project) {
                                            let track = &project.tracks[index];
                                            if self.single && shown != Some(track.id) {
                                                continue;
                                            }
                                            // A narrower gap than the item spacing, which the
                                            // strips' contents keep.
                                            if !first {
                                                ui.add_space(
                                                    STRIP_GAP - ui.spacing().item_spacing.x,
                                                );
                                            }
                                            first = false;
                                            if self.compact
                                                && !self.single
                                                && self.expanded != Some(track.id)
                                            {
                                                self.narrow_strip(ui, &mut doc, &project, track);
                                            } else {
                                                self.strip(ui, &mut doc, &project, track, depth);
                                            }
                                        }
                                        if self.single && shown.is_none() {
                                            ui.weak(tr("Select a track to see its strip."));
                                        } else if project.tracks.is_empty() {
                                            ui.weak(tr(
                                        "No tracks yet. Import audio, or add a track with the \
                                         buttons above.",
                                    ));
                                        }
                                    });
                                    if self.single && shown.is_some() {
                                        self.single_strip = strips.response.rect.width();
                                    }
                                });
                        },
                    );
                    if !self.master_left {
                        ui.separator();
                        self.master_strip(ui, &mut doc, &project);
                    }
                });
                if self.single {
                    self.single_width = row.response.rect.width();
                }
                self.strips_bottom - top
            });
        self.fit = Some((scrolled.inner, scrolled.inner_rect.height()));
        // The strip panel shows the selection: a click beside it leaves it.
        if empty.clicked() && !self.single {
            doc.set_track_selection(Vec::new());
        }
        empty.context_menu(|ui| add_items(ui, &mut self.requests));
        self.drop_insert(ui, &mut doc);
        if ui.input(|i| i.pointer.any_down()) {
            self.track_drag_ghost(ui, &project);
        } else {
            self.dragging = None;
        }
    }

    /// The mixer's windows (effect editors, lists, effect browser), drawn at every frame by the
    /// window holding the mixer, whether its tab is shown or not.
    pub fn windows(&mut self, ctx: &egui::Context) {
        let doc_rc = Rc::clone(&self.doc);
        let Ok(mut doc) = doc_rc.try_borrow_mut() else {
            return;
        };
        let project = doc.project().clone();
        // Presets asked by MIDI, whether their windows are open or not.
        for (channel, id, step) in doc.take_preset_steps() {
            if let Some(insert) = routing::find_insert(&project, channel, id) {
                let state = self.editor_states.entry(id).or_default();
                effect_frame::step_preset(&mut doc, channel, insert, &mut state.frame, step);
            }
        }
        self.insert_editors(ctx, &mut doc, &project);
        self.send_settings_window(ctx, &mut doc, &project);
        if let Some(((channel, monitor), key, name)) =
            crate::effect_browser::show(&self.browser, ctx, &doc)
        {
            let added = self.add_insert(&mut doc, channel, monitor, &key, &name);
            // Asked from the rack: where it was asked.
            if let (Some(id), Some((at, place, index))) = (added, self.rack.place.take())
                && at == channel
            {
                doc.history_mut().edit(tr("Move insert"), |p| {
                    routing::move_within(p, channel, id, (place, index));
                });
            }
        }
        drop(doc);
        if let Some(error) = self.error.clone() {
            let mut open = true;
            let mut ok = false;
            dialog::Dialog::new("routing-error", tr("Cannot do this"))
                .detail(tr("The mixer was left as it was"))
                .width(440.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        let mut text = error.clone();
                        if let Some(first) = text.get(..1) {
                            text = first.to_uppercase() + &text[1..];
                        }
                        ui.label(RichText::new(text).size(13.5));
                    }
                    dialog::Part::Actions => {
                        dialog::buttons(ui, |ui| {
                            ok = dialog::primary(ui, tr("OK"), true).clicked();
                        });
                    }
                });
            if ok || !open {
                self.error = None;
            }
        }
    }

    /// The mixer's bar: its menus at the left, the console in the middle, the strips' width at
    /// the right.
    fn toolbar(&mut self, ui: &mut Ui) {
        let mut doc = self.doc.borrow_mut();
        let height = ui.spacing().interact_size.y + 4.0;
        let (row, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        let console = doc.project().console.model;
        let off = doc.project().console_off;
        let tint = crate::console_ui::color(console);
        let zone = |ui: &mut Ui, layout: egui::Layout| {
            ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout))
        };
        let mut left = zone(ui, egui::Layout::left_to_right(egui::Align::Center));
        left.menu_button(tr("Add"), |ui| add_items(ui, &mut self.requests))
            .response
            .on_hover_text(tr("Audio, instrument or drum machine tracks, and VCAs"));
        let label = if doc.project().groups_off {
            tr("Groups (off)")
        } else {
            tr("Groups")
        };
        crate::widgets::field_menu_button(&mut left, label, |ui| groups_menu(ui, &mut doc))
            .on_hover_text(tr(
                "Tracks whose level, mute, solo, arm, editing and more move together",
            ));
        crate::widgets::field_menu_button(&mut left, tr("Snapshots"), |ui| {
            snapshots_menu(ui, &mut doc)
        })
        .on_hover_text(tr("Save and recall the console settings"));
        crate::prepare_window::all_button(&mut left, &doc);
        if crate::prepare_window::switch_button(&mut left, &doc) {
            self.requests.push(crate::actions::Action::ToggleExpressMix);
        }
        let importing = doc.importing();
        if importing > 0 {
            left.spinner();
            left.weak(trf!("importing {count} file(s)…", count = importing));
        }
        let left_end = left.min_rect().right();

        let mut right = zone(ui, egui::Layout::right_to_left(egui::Align::Center));
        Self::strips_width_button(&mut right, self.compact, &mut self.requests);
        let right_start = right.min_rect().left();

        // The console in the middle of the bar, moved aside when the menus need the room.
        let mut label = RichText::new(crate::console_ui::button_label(&doc)).strong();
        if console != audiostrada_core::console::ConsoleModel::Clean {
            label = label.color(tint);
        }
        if off {
            label = label.strikethrough();
        }
        let gap = 2.0;
        let switch = 22.0;
        let text = egui::WidgetText::from(label.clone()).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        );
        let width = switch + gap + text.size().x + 2.0 * ui.spacing().button_padding.x;
        let margin = 12.0;
        let x = (row.center().x - width / 2.0)
            .min(right_start - margin - width)
            .max(left_end + margin);
        let middle = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
        let mut center = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(middle)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        center.spacing_mut().item_spacing.x = gap;
        crate::console_ui::power_switch(&mut center, &mut doc);
        let button = center.button(label).on_hover_text(tr(
            "The character of an analog console on every track, the buses and the master",
        ));
        // Stays open while its settings change.
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| crate::console_ui::console_menu(ui, &mut doc));
        ui.separator();
    }

    /// The strips' width: one button showing the mode in use, with its icon, that switches to
    /// the other.
    fn strips_width_button(ui: &mut Ui, compact: bool, requests: &mut Vec<crate::actions::Action>) {
        let p = theme::current(ui);
        let keys = crate::shortcut_labels(crate::actions::Action::CompactMixer)
            .first()
            .cloned()
            .unwrap_or_default();
        let (label, hint) = if compact {
            (
                tr("Compact mode"),
                trf!(
                    "Narrow strips: a click opens one full width ({keys})",
                    keys = keys
                ),
            )
        } else {
            (
                tr("Large mode"),
                trf!("Every strip full width ({keys})", keys = keys),
            )
        };
        let ink = Color32::WHITE;
        let font = egui::TextStyle::Button.resolve(ui.style());
        let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
        let pad = ui.spacing().button_padding.x;
        let icon = 12.0;
        let size = vec2(
            2.0 * pad + icon + 5.0 + galley.size().x,
            ui.spacing().interact_size.y,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let fill = theme::mix(
            p.accent,
            Color32::BLACK,
            if response.hovered() { 0.2 } else { 0.35 },
        );
        let painter = ui.painter();
        painter.rect_filled(rect, 4.0, fill);
        let at = Rect::from_center_size(
            pos2(rect.left() + pad + icon / 2.0, rect.center().y),
            vec2(icon, icon),
        );
        // Narrow strips side by side, or two wide ones.
        let (count, gap) = if compact { (4, 1.5) } else { (2, 2.0) };
        let width = (icon - gap * (count - 1) as f32) / count as f32;
        for k in 0..count {
            let x = at.left() + k as f32 * (width + gap);
            painter.rect_filled(
                Rect::from_min_size(pos2(x, at.top()), vec2(width, icon)),
                1.0,
                ink,
            );
        }
        painter.galley(
            pos2(at.right() + 5.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
        if response
            .on_hover_text(hint)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            requests.push(crate::actions::Action::CompactMixer);
        }
    }

    fn missing_media(&mut self, ui: &mut Ui) {
        let missing = self.doc.borrow().missing();
        if missing.is_empty() {
            return;
        }
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.colored_label(
                WARN,
                RichText::new(trf!(
                    "{count} media file(s) cannot be found",
                    count = missing.len()
                ))
                .strong(),
            );
            for (id, path, reason) in missing {
                ui.horizontal(|ui| {
                    ui.label(path.display().to_string()).on_hover_text(&reason);
                    let open = ui.button(tr("Locate…")).clicked();
                    if let Some(file) =
                        dialogs::ask(ui.ctx(), ("locate", id), open, dialogs::pick_audio_file)
                    {
                        self.doc.borrow_mut().relink(id, &file);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }

    /// Shows a channel's chain in the rack.
    fn reveal_rack(&mut self, doc: &mut Document, channel: Channel) {
        match channel {
            Channel::Track(t) => {
                doc.select_track(t, crate::document::SelectMode::Only);
                if self.rack.pin.is_some_and(|p| p != channel) {
                    self.rack.pin = None;
                }
            }
            Channel::Master => self.rack.pin = Some(channel),
            // The rack follows the clip selected; its track's clip is selected with it.
            Channel::Clip(c) => {
                if let Some(t) = channel.track(doc.project()) {
                    doc.select_track(t, crate::document::SelectMode::Only);
                }
                doc.set_focused_clip(Some(c));
                if self.rack.pin.is_some_and(|p| p != channel) {
                    self.rack.pin = None;
                }
            }
        }
        self.requests.push(crate::actions::Action::RevealRack);
    }

    /// Opens a clip's own effects, its chain in the rack, and the browser when `add` or while it
    /// has none, else the effect's window when it has one.
    pub fn show_clip_effects(
        &mut self,
        doc: &mut Document,
        clip: audiostrada_core::ClipId,
        add: bool,
    ) {
        let channel = Channel::Clip(clip);
        self.reveal_rack(doc, channel);
        let (count, first) = {
            let inserts = routing::inserts(doc.project(), channel);
            (
                inserts.len(),
                inserts.first().map(|i| (i.id, i.effect.clone())),
            )
        };
        match (count, first) {
            _ if add || count == 0 => {
                self.replacing = None;
                self.browser.borrow_mut().open((channel, false));
            }
            (1, Some((id, effect))) if effect != routing::PARALLEL => {
                if audiostrada_dsp::info(&effect).is_some() {
                    self.show_editor(channel, id);
                } else if !self.open_gui.contains(&(channel, id)) {
                    self.open_gui.push((channel, id));
                }
            }
            _ => {}
        }
    }
}

/// The input monitoring button: a speaker, lit while the input is heard; a small "A" in
/// automatic mode, struck through when off.
fn paint_monitor_toggle(
    ui: &Ui,
    rect: Rect,
    response: &Response,
    mode: audiostrada_core::Monitoring,
    hearing: bool,
    flat: bool,
) {
    use audiostrada_core::Monitoring;
    let p = theme::current(ui);
    let fill = if hearing {
        theme::MONITOR
    } else if response.hovered() {
        p.hover
    } else if flat {
        Color32::TRANSPARENT
    } else {
        p.surface
    };
    ui.painter()
        .rect_filled(rect, if flat { 4.0 } else { 3.0 }, fill);
    if flat && !hearing && !response.hovered() {
        // As the track headers' switches: a thin outline at rest.
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0, p.weak.gamma_multiply(0.25)),
            egui::StrokeKind::Inside,
        );
    } else if !hearing && !p.dark {
        ui.painter().rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
    }
    let color = if hearing {
        Color32::from_rgb(24, 24, 24)
    } else {
        p.weak
    };
    let s = rect.height() * 0.3;
    let shift = if mode == Monitoring::Auto { 1.0 } else { 0.5 };
    let c = rect.center() - vec2(s * shift, 0.0);
    let body = vec![
        pos2(c.x - s * 0.7, c.y - s * 0.35),
        pos2(c.x - s * 0.2, c.y - s * 0.35),
        pos2(c.x + s * 0.4, c.y - s * 0.9),
        pos2(c.x + s * 0.4, c.y + s * 0.9),
        pos2(c.x - s * 0.2, c.y + s * 0.35),
        pos2(c.x - s * 0.7, c.y + s * 0.35),
    ];
    ui.painter()
        .add(egui::Shape::convex_polygon(body, color, egui::Stroke::NONE));
    let stroke = egui::Stroke::new(1.3, color);
    match mode {
        Monitoring::Off => {
            ui.painter().line_segment(
                [pos2(c.x - s, c.y + s), pos2(c.x + s * 1.6, c.y - s)],
                egui::Stroke::new(1.6, color),
            );
        }
        _ => {
            for r in [0.75, 1.25] {
                let points: Vec<egui::Pos2> = (0..=8)
                    .map(|i| {
                        let a = (i as f32 / 8.0 - 0.5) * 1.6;
                        pos2(c.x + s * 0.4 + r * s * a.cos(), c.y + r * s * a.sin())
                    })
                    .collect();
                ui.painter().add(egui::Shape::line(points, stroke));
            }
        }
    }
    if mode == Monitoring::Auto {
        ui.painter().text(
            pos2(rect.right() - 2.0, rect.bottom() - 1.0),
            egui::Align2::RIGHT_BOTTOM,
            "A",
            theme::strong(8.0),
            color,
        );
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::rect as slot;
