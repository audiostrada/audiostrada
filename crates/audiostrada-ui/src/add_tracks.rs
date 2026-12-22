//! Adding audio tracks: below the selection, beside a track, or several at once from a dialog.

use audiostrada_core::routing::Channel;
use audiostrada_core::{Project, TrackId, TrackKind, routing};
use eframe::egui::{self, Color32, RichText};

use crate::dialog;
use crate::document::Document;
use crate::effect_browser::CHAIN_KEY;
use crate::i18n::tr;
use crate::theme;
use crate::timeline::TRACK_COLORS;
use crate::trf;

/// Where new tracks go: beside a track (after it when true).
pub(crate) type Place = Option<(TrackId, bool)>;

/// Below the last selected track (in the order of the tracks), else at the end.
pub(crate) fn below_selection(doc: &Document) -> Place {
    let project = doc.project();
    doc.selected_tracks()
        .iter()
        .filter_map(|&id| project.tracks.iter().position(|t| t.id == id))
        .max()
        .map(|i| (project.tracks[i].id, true))
}

/// Moves tracks just added (at the end) to their place.
pub(crate) fn place(project: &mut Project, ids: &[TrackId], at: Place) {
    if let Some((target, after)) = at {
        routing::move_tracks(project, ids, target, after);
    }
}

/// Adds one audio track at `at` and selects it.
pub(crate) fn add_one(doc: &mut Document, stereo: bool, at: Place) {
    let n = doc.project().tracks.len() + 1;
    let mut added = None;
    doc.history_mut().edit(tr("Add track"), |p| {
        let id = p.add_track(&trf!("Audio {n}", n = n));
        if let Some(t) = p.track_mut(id) {
            t.stereo = stereo;
        }
        place(p, &[id], at);
        added = Some(id);
    });
    if let Some(id) = added {
        doc.set_track_selection(vec![id]);
    }
}

#[derive(Clone, Debug)]
struct Dialog {
    viewport: egui::ViewportId,
    count: u32,
    name: String,
    stereo: bool,
    /// One color for all, else each its own.
    color: Option<[u8; 3]>,
    at: Place,
    /// Where `at` is, else at the end.
    beside: bool,
    focused: bool,
    /// A ready-made set of [`SETS`], else the tracks set by hand.
    set: Option<usize>,
    /// The first input of the device given to the first track, the next ones following.
    first_input: Option<u16>,
    armed: bool,
    /// Effects given to every track, in order: effect keys, or a chain's [`CHAIN_KEY`] key.
    effects: Vec<String>,
    /// Buses every track sends to.
    sends: Vec<TrackId>,
    output: Output,
}

/// Where the new tracks play.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Output {
    Master,
    Bus(TrackId),
    /// A bus made for them, named after them.
    NewBus,
}

/// A ready-made set of tracks: its name, what it is for, and each track with whether it is
/// stereo.
type Set = (&'static str, &'static str, &'static [(&'static str, bool)]);

const SETS: [Set; 4] = [
    (
        "Drum kit",
        "A miked kit: one track per microphone, the overheads and the room in stereo",
        &[
            ("Kick", false),
            ("Snare", false),
            ("Hi-hat", false),
            ("Tom 1", false),
            ("Tom 2", false),
            ("Floor tom", false),
            ("Overheads", true),
            ("Room", true),
        ],
    ),
    (
        "Guitar",
        "The direct signal and the miked amp, recorded together",
        &[("Guitar DI", false), ("Guitar amp", false)],
    ),
    (
        "Bass guitar",
        "The direct signal and the miked amp, recorded together",
        &[("Bass DI", false), ("Bass amp", false)],
    ),
    (
        "Vocals",
        "A lead vocal, its double and a harmony",
        &[("Lead vocal", false), ("Double", false), ("Harmony", false)],
    ),
];

fn id() -> egui::Id {
    egui::Id::unique("add-tracks-dialog")
}

fn last_id() -> egui::Id {
    egui::Id::unique("add-tracks-last")
}

/// Opens the dialog in the window being drawn, the new tracks going at `at` by default.
pub(crate) fn open(ctx: &egui::Context, at: Place) {
    let last = ctx.data(|d| d.get_temp::<Dialog>(last_id()));
    let dialog = Dialog {
        viewport: ctx.viewport_id(),
        at,
        beside: at.is_some(),
        focused: false,
        ..last.unwrap_or(Dialog {
            viewport: ctx.viewport_id(),
            count: 4,
            name: String::new(),
            stereo: false,
            color: None,
            at: None,
            beside: false,
            focused: false,
            set: None,
            first_input: None,
            armed: false,
            effects: Vec::new(),
            sends: Vec::new(),
            output: Output::Master,
        })
    };
    ctx.data_mut(|d| d.insert_temp(id(), dialog));
}

/// The new tracks, named and stereo or not: numbered when there are several.
fn names(dialog: &Dialog, existing: usize) -> Vec<(String, bool)> {
    if let Some((_, _, tracks)) = dialog.set.and_then(|k| SETS.get(k)) {
        return tracks
            .iter()
            .map(|&(name, stereo)| (tr(name).to_owned(), stereo))
            .collect();
    }
    let base = dialog.name.trim();
    (0..dialog.count as usize)
        .map(|i| match (base.is_empty(), dialog.count) {
            (true, _) => trf!("Audio {n}", n = existing + i + 1),
            (false, 1) => base.to_owned(),
            (false, _) => format!("{base} {}", i + 1),
        })
        .map(|name| (name, dialog.stereo))
        .collect()
}

/// The inputs of the new tracks, one after the other from the first one chosen.
fn inputs(dialog: &Dialog, tracks: &[(String, bool)]) -> Vec<u16> {
    let mut next = dialog.first_input.unwrap_or(0);
    tracks
        .iter()
        .map(|&(_, stereo)| {
            let input = next;
            if dialog.first_input.is_some() {
                next += if stereo { 2 } else { 1 };
            }
            input
        })
        .collect()
}

fn add(doc: &mut Document, dialog: &Dialog) {
    let names = names(dialog, doc.project().tracks.len());
    let inputs = inputs(dialog, &names);
    let at = dialog.at.filter(|_| dialog.beside);
    let mut ids = Vec::new();
    let label = if names.len() == 1 {
        tr("Add track").to_owned()
    } else {
        trf!("Add {count} tracks", count = names.len())
    };
    let chains = if dialog.effects.iter().any(|k| k.starts_with(CHAIN_KEY)) {
        crate::chains::list(crate::chains::root().as_deref())
    } else {
        Vec::new()
    };
    let bus = new_bus_name(dialog, doc.project());
    let mut failed = false;
    doc.history_mut().edit(&label, |p| {
        for ((name, stereo), input) in names.iter().zip(&inputs) {
            let id = p.add_track(name);
            if let Some(t) = p.track_mut(id) {
                t.stereo = *stereo;
                t.input = *input;
                t.armed = dialog.armed;
                if let Some(color) = dialog.color {
                    t.color = color;
                }
            }
            ids.push(id);
        }
        place(p, &ids, at);
        for &id in &ids {
            let channel = Channel::Track(id);
            for key in &dialog.effects {
                match key.strip_prefix(CHAIN_KEY) {
                    Some(name) => {
                        for insert in chains
                            .iter()
                            .filter(|c| c.name == name)
                            .flat_map(|c| &c.inserts)
                        {
                            let mut insert = insert.clone();
                            insert.monitor = false;
                            routing::add_insert_copy(p, channel, &insert);
                        }
                    }
                    None => {
                        routing::add_insert(p, channel, key, Default::default());
                    }
                }
            }
            for &to in &dialog.sends {
                failed |= routing::add_send(p, id, to).is_err();
            }
        }
        failed |= match dialog.output {
            Output::Master => false,
            Output::Bus(to) => routing::set_parents(p, &ids, Some(to)).is_err(),
            Output::NewBus => routing::new_bus(p, &ids, &bus).is_err(),
        };
    });
    if failed {
        doc.notify(tr("Some sends or outputs could not be set: they would make a loop").into());
    }
    doc.set_track_selection(ids);
}

/// The name of the bus made for the new tracks: the set's, the name given, else the next "Bus n".
fn new_bus_name(dialog: &Dialog, project: &Project) -> String {
    match dialog.set.and_then(|k| SETS.get(k)) {
        Some(set) => tr(set.0).to_owned(),
        None if !dialog.name.trim().is_empty() => dialog.name.trim().to_owned(),
        None => crate::mixer::bus_name(project, &[]),
    }
}

/// The buses of the project, by id and name.
fn buses(project: &Project) -> Vec<(TrackId, String)> {
    project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Bus)
        .map(|t| (t.id, t.name.clone()))
        .collect()
}

/// The first and the last of several names.
fn first_and_last(names: &[String]) -> String {
    match names {
        [one] => one.clone(),
        [first, .., last] => format!("{first} … {last}"),
        [] => String::new(),
    }
}

/// Shows the dialog when it was opened from the window being drawn.
pub(crate) fn dialog(ctx: &egui::Context, doc: &mut Document) {
    let Some(mut dialog) = ctx.data(|d| d.get_temp::<Dialog>(id())) else {
        return;
    };
    if dialog.viewport != ctx.viewport_id() {
        return;
    }
    let beside_name = dialog
        .at
        .and_then(|(t, _)| doc.project().track(t))
        .map(|t| t.name.clone());
    let existing = doc.project().tracks.len();
    let device_inputs = doc.stream_inputs();
    // Remembered from another project, or removed since.
    let buses = buses(doc.project());
    dialog.sends.retain(|t| buses.iter().any(|b| b.0 == *t));
    if let Output::Bus(to) = dialog.output
        && !buses.iter().any(|b| b.0 == to)
    {
        dialog.output = Output::Master;
    }
    let mut open = true;
    let (mut added, mut cancel) = (false, false);
    // The Enter that chose the command in the palette must not add the tracks.
    let first = !dialog.focused;
    dialog::Dialog::new("add-tracks", tr("Add audio tracks"))
        .detail(tr("Empty tracks to record on, or to drop audio files on"))
        .width(600.0)
        .modal()
        .show(ctx, &mut open, |ui, part| {
            let tracks = names(&dialog, existing);
            match part {
                dialog::Part::Body => {
                    body(
                        ui,
                        &mut dialog,
                        &tracks,
                        beside_name.as_deref(),
                        device_inputs,
                    );
                    mix(ui, &mut dialog, doc, &buses);
                }
                dialog::Part::Actions => {
                    let stereo = tracks.iter().filter(|t| t.1).count();
                    let text = match (tracks.len() - stereo, stereo) {
                        (mono, 0) => trf!("{count} mono track(s)", count = mono),
                        (0, stereo) => trf!("{count} stereo track(s)", count = stereo),
                        (mono, stereo) => trf!(
                            "{mono} mono and {stereo} stereo tracks",
                            mono = mono,
                            stereo = stereo
                        ),
                    };
                    let names: Vec<String> = tracks.iter().map(|t| t.0.clone()).collect();
                    let weak = theme::current(ui).weak;
                    ui.label(
                        RichText::new(format!("{text} · {}", first_and_last(&names)))
                            .size(11.5)
                            .color(weak),
                    );
                    dialog::buttons(ui, |ui| {
                        let enter = !first && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        added = dialog::primary(ui, tr("Add"), true).clicked() || enter;
                        cancel = dialog::secondary(ui, tr("Cancel")).clicked();
                    });
                }
            }
        });
    if added {
        add(doc, &dialog);
    }
    if added || cancel || !open {
        ctx.data_mut(|d| {
            d.remove::<Dialog>(id());
            d.insert_temp(last_id(), dialog);
        });
    } else {
        ctx.data_mut(|d| d.insert_temp(id(), dialog));
    }
}

fn body(
    ui: &mut egui::Ui,
    dialog: &mut Dialog,
    tracks: &[(String, bool)],
    beside_name: Option<&str>,
    device_inputs: usize,
) {
    dialog::section(ui, tr("Tracks"), |ui| {
        let mut choices: Vec<(Option<usize>, &str, bool)> = vec![(None, tr("Your own"), true)];
        choices.extend(
            SETS.iter()
                .enumerate()
                .map(|(k, s)| (Some(k), tr(s.0), true)),
        );
        let set = dialog.set;
        dialog::segmented(ui, &mut dialog.set, &choices);
        if dialog.set != set {
            dialog.output = if dialog.set.is_some() {
                Output::NewBus
            } else {
                Output::Master
            };
        }
        match dialog.set.and_then(|k| SETS.get(k)) {
            Some(set) => {
                dialog::hint(ui, tr(set.1));
                dialog::well(ui, |ui| {
                    for (name, stereo) in tracks {
                        ui.horizontal(|ui| {
                            ui.label(name);
                            ui.weak(if *stereo { tr("Stereo") } else { tr("Mono") });
                        });
                    }
                });
            }
            None => {
                dialog::field(ui, tr("Number"), |ui| {
                    let count = ui.add(
                        egui::DragValue::new(&mut dialog.count)
                            .range(1..=64)
                            .speed(0.1),
                    );
                    if !dialog.focused {
                        count.request_focus();
                    }
                });
                dialog::field(ui, tr("Name"), |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.name)
                            .hint_text(tr("Audio"))
                            .desired_width(240.0),
                    );
                });
                let names: Vec<String> = tracks.iter().map(|t| t.0.clone()).collect();
                dialog::hint(ui, &trf!("Named {names}", names = first_and_last(&names)));
                dialog::field(ui, tr("Channels"), |ui| {
                    dialog::segmented(
                        ui,
                        &mut dialog.stereo,
                        &[(false, tr("Mono"), true), (true, tr("Stereo"), true)],
                    );
                });
            }
        }
        dialog.focused = true;
    });
    dialog::section(ui, tr("Recording"), |ui| {
        dialog::field(ui, tr("Inputs"), |ui| {
            let mut follow = dialog.first_input.is_some();
            if ui
                .checkbox(&mut follow, tr("One after the other, from"))
                .changed()
            {
                dialog.first_input = follow.then_some(0);
            }
            if let Some(first) = &mut dialog.first_input {
                let mut shown = *first + 1;
                ui.add(
                    egui::DragValue::new(&mut shown)
                        .range(1..=256)
                        .speed(0.1)
                        .custom_formatter(|v, _| crate::mixer::input_label(v as u16 - 1, false))
                        .custom_parser(|t| {
                            t.trim_start_matches(|c: char| !c.is_ascii_digit())
                                .parse()
                                .ok()
                        }),
                );
                *first = shown - 1;
            }
        });
        match dialog.first_input {
            Some(_) => {
                let inputs = inputs(dialog, tracks);
                let last = tracks
                    .last()
                    .zip(inputs.last())
                    .map_or(0, |(t, &i)| i + u16::from(t.1));
                let range = trf!(
                    "{first} to {last}",
                    first = crate::mixer::input_label(inputs.first().copied().unwrap_or(0), false),
                    last = crate::mixer::input_label(last, false)
                );
                if device_inputs > 0 && usize::from(last) >= device_inputs {
                    ui.colored_label(
                        crate::settings::WARN,
                        trf!(
                            "{range}: the audio device has {count} inputs",
                            range = range,
                            count = device_inputs
                        ),
                    );
                } else {
                    dialog::hint(ui, &range);
                }
            }
            None => dialog::hint(ui, tr("All on In 1; each can be changed later")),
        }
        dialog::field(ui, tr("Arm"), |ui| {
            ui.checkbox(&mut dialog.armed, tr("Ready to record"));
        });
    });
    dialog::section(ui, tr("Look"), |ui| {
        dialog::field(ui, tr("Color"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(ui.available_width());
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                if ui
                    .selectable_label(dialog.color.is_none(), tr("Varied"))
                    .on_hover_text(tr("Each track takes the next color"))
                    .clicked()
                {
                    dialog.color = None;
                }
                for color in TRACK_COLORS {
                    let fill = Color32::from_rgb(color[0], color[1], color[2]);
                    let chosen = dialog.color == Some(color);
                    let swatch = egui::Button::new("")
                        .fill(fill)
                        .min_size(egui::vec2(14.0, 14.0))
                        .stroke(if chosen {
                            egui::Stroke::new(2.0, theme::current(ui).text)
                        } else {
                            egui::Stroke::NONE
                        });
                    if ui.add(swatch).clicked() {
                        dialog.color = Some(color);
                    }
                }
            });
        });
    });
    if let Some(name) = beside_name {
        let after = dialog.at.is_some_and(|(_, after)| after);
        let beside = if after {
            trf!("Below {name}", name = name)
        } else {
            trf!("Above {name}", name = name)
        };
        dialog::section(ui, tr("Place"), |ui| {
            dialog::segmented(
                ui,
                &mut dialog.beside,
                &[
                    (true, beside.as_str(), true),
                    (false, tr("After the last track"), true),
                ],
            );
        });
    }
}

/// The effects, sends and output given to every new track.
fn mix(ui: &mut egui::Ui, dialog: &mut Dialog, doc: &Document, buses: &[(TrackId, String)]) {
    dialog::section(ui, tr("Mix"), |ui| {
        dialog::field(ui, tr("Effects"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(ui.available_width());
                let mut removed = None;
                for (k, key) in dialog.effects.iter().enumerate() {
                    let name = match key.strip_prefix(CHAIN_KEY) {
                        Some(chain) => trf!("Chain {name}", name = chain),
                        None => crate::mixer::effect_name(doc, key),
                    };
                    if ui
                        .button(format!("{name}  ×"))
                        .on_hover_text(tr("Remove"))
                        .clicked()
                    {
                        removed = Some(k);
                    }
                }
                if let Some(k) = removed {
                    dialog.effects.remove(k);
                }
                ui.menu_button(tr("+ Effect"), |ui| {
                    if let Some(key) = effect_menu(ui, doc) {
                        dialog.effects.push(key);
                        ui.close();
                    }
                });
            });
        });
        dialog::field(ui, tr("Sends"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(ui.available_width());
                let name = |id: TrackId| buses.iter().find(|b| b.0 == id).map_or("?", |b| &b.1);
                let mut removed = None;
                for (k, &to) in dialog.sends.iter().enumerate() {
                    if ui
                        .button(format!("{}  ×", name(to)))
                        .on_hover_text(tr("Remove"))
                        .clicked()
                    {
                        removed = Some(k);
                    }
                }
                if let Some(k) = removed {
                    dialog.sends.remove(k);
                }
                let free: Vec<&(TrackId, String)> = buses
                    .iter()
                    .filter(|b| !dialog.sends.contains(&b.0))
                    .collect();
                let menu = ui.add_enabled_ui(!free.is_empty(), |ui| {
                    ui.menu_button(tr("+ Send"), |ui| {
                        for (id, name) in free {
                            if ui.button(name).clicked() {
                                dialog.sends.push(*id);
                                ui.close();
                            }
                        }
                    });
                });
                menu.response
                    .on_disabled_hover_text(tr("The project has no bus to send to"));
            });
        });
        dialog::field(ui, tr("Output"), |ui| {
            let new_bus = trf!(
                "New bus \"{name}\"",
                name = new_bus_name(dialog, doc.project())
            );
            let shown = match dialog.output {
                Output::Master => tr("Master").to_owned(),
                Output::Bus(to) => buses
                    .iter()
                    .find(|b| b.0 == to)
                    .map_or_else(String::new, |b| b.1.clone()),
                Output::NewBus => new_bus.clone(),
            };
            egui::ComboBox::from_id_salt("add-tracks-output")
                .selected_text(shown)
                .width(240.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut dialog.output, Output::Master, tr("Master"));
                    for (id, name) in buses {
                        ui.selectable_value(&mut dialog.output, Output::Bus(*id), name);
                    }
                    ui.selectable_value(&mut dialog.output, Output::NewBus, new_bus);
                });
        });
        dialog::hint(
            ui,
            tr("Given to every new track; each can be changed later"),
        );
    });
}

/// A menu of the user's chains, the built-in effects by family and the plugins by vendor;
/// returns the key chosen.
fn effect_menu(ui: &mut egui::Ui, doc: &Document) -> Option<String> {
    let mut chosen = None;
    let chains = crate::chains::recent(ui.ctx());
    if !chains.is_empty() {
        ui.menu_button(tr("Chains"), |ui| {
            for chain in chains.iter() {
                if ui.button(&chain.name).clicked() {
                    chosen = Some(format!("{CHAIN_KEY}{}", chain.name));
                }
            }
        });
        ui.separator();
    }
    let effects = || {
        audiostrada_dsp::EFFECTS
            .iter()
            .filter(|i| !i.instrument && i.id != routing::STRIP)
    };
    let mut families: Vec<&str> = Vec::new();
    for info in effects() {
        if !families.contains(&info.category) {
            families.push(info.category);
        }
    }
    for family in families {
        ui.menu_button(tr(family), |ui| {
            for info in effects().filter(|i| i.category == family) {
                if ui
                    .button(tr(info.name))
                    .on_hover_text(tr(info.description))
                    .clicked()
                {
                    chosen = Some(info.id.to_owned());
                }
            }
        });
    }
    let mut plugins: Vec<(String, String, String)> = doc
        .player()
        .plugins()
        .plugins()
        .filter(|p| audiostrada_plugins::enabled() && !p.instrument)
        .map(|p| (p.vendor.clone(), p.name.clone(), p.key()))
        .collect();
    plugins.sort_by_key(|p| (p.0.to_lowercase(), p.1.to_lowercase()));
    if !plugins.is_empty() {
        ui.separator();
        ui.menu_button(tr("Plugins"), |ui| {
            egui::ScrollArea::vertical()
                .max_height(400.0)
                .show(ui, |ui| {
                    let mut vendor = None;
                    for (v, name, key) in &plugins {
                        if vendor != Some(v) {
                            vendor = Some(v);
                            ui.label(RichText::new(v).weak().small());
                        }
                        if ui.button(name).clicked() {
                            chosen = Some(key.clone());
                        }
                    }
                });
        });
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::AppDirs;

    #[test]
    fn tracks_go_below_the_selection_or_beside_a_track() {
        let mut doc = Document::new(AppDirs::default());
        let mut ids = Vec::new();
        doc.history_mut().edit("Setup", |p| {
            ids = ["A", "B", "C"].map(|n| p.add_track(n)).to_vec();
        });
        let names = |doc: &Document| -> Vec<String> {
            doc.project()
                .tracks
                .iter()
                .map(|t| t.name.clone())
                .collect()
        };
        doc.set_track_selection(vec![ids[0]]);
        let at = below_selection(&doc);
        add_one(&mut doc, false, at);
        assert_eq!(names(&doc), ["A", "Audio 4", "B", "C"]);
        add_one(&mut doc, false, Some((ids[2], false)));
        assert_eq!(names(&doc), ["A", "Audio 4", "B", "Audio 5", "C"]);

        let dialog = Dialog {
            viewport: egui::ViewportId::ROOT,
            count: 3,
            name: "Gtr".into(),
            stereo: true,
            color: Some(TRACK_COLORS[2]),
            at: Some((ids[1], true)),
            beside: true,
            focused: true,
            set: None,
            first_input: Some(4),
            armed: true,
            effects: Vec::new(),
            sends: Vec::new(),
            output: Output::Master,
        };
        add(&mut doc, &dialog);
        assert_eq!(
            names(&doc),
            [
                "A", "Audio 4", "B", "Gtr 1", "Gtr 2", "Gtr 3", "Audio 5", "C"
            ]
        );
        let added = &doc.project().tracks[3..6];
        assert!(
            added
                .iter()
                .all(|t| t.stereo && t.armed && t.color == TRACK_COLORS[2])
        );
        let inputs: Vec<u16> = added.iter().map(|t| t.input).collect();
        assert_eq!(
            inputs,
            [4, 6, 8],
            "stereo tracks take their inputs in pairs"
        );
        assert_eq!(doc.selected_tracks().len(), 3);
    }

    #[test]
    fn new_tracks_get_their_effects_sends_and_a_bus_of_their_own() {
        let mut doc = Document::new(AppDirs::default());
        let mut verb = TrackId(0);
        doc.history_mut().edit("Setup", |p| {
            verb = routing::add_bus(p, "Verb");
        });
        let dialog = Dialog {
            viewport: egui::ViewportId::ROOT,
            count: 2,
            name: "Gtr".into(),
            stereo: false,
            color: None,
            at: None,
            beside: false,
            focused: true,
            set: None,
            first_input: None,
            armed: false,
            effects: vec!["drive".into(), "delay".into()],
            sends: vec![verb],
            output: Output::NewBus,
        };
        add(&mut doc, &dialog);
        let project = doc.project();
        let bus = project
            .tracks
            .iter()
            .find(|t| t.name == "Gtr" && t.kind == TrackKind::Bus)
            .expect("a bus named after the tracks");
        let added: Vec<_> = project
            .tracks
            .iter()
            .filter(|t| t.name.starts_with("Gtr "))
            .collect();
        assert_eq!(added.len(), 2);
        for t in added {
            assert_eq!(t.parent, Some(bus.id));
            let effects: Vec<&str> = t
                .inserts
                .iter()
                .map(|i| i.effect.as_str())
                .filter(|e| *e != routing::STRIP)
                .collect();
            assert_eq!(effects, ["drive", "delay"]);
            assert_eq!(t.sends.len(), 1);
            assert_eq!(t.sends[0].target, verb);
        }
        assert_eq!(doc.selected_tracks().len(), 2);
    }
}
