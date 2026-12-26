//! The mixer's menus: groups, VCAs, buses, outputs, inputs, snapshots, MIDI learn, automation
//! modes.

use super::*;

/// Where the menu open over a list popover is kept: its slot, its position and the last pass that
/// drew it (the slot may be gone since).
type ListMenu = (egui::Id, egui::Pos2, u64);

fn list_menu_key(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("mixer-list-menu").with(ctx.viewport_id())
}

pub(super) fn list_menu_open(ctx: &egui::Context) -> bool {
    let (key, now) = (list_menu_key(ctx), ctx.cumulative_pass_nr());
    ctx.data(|d| d.get_temp::<ListMenu>(key))
        .is_some_and(|(_, _, pass)| pass + 1 >= now)
}

pub(super) fn forget_list_menu(ctx: &egui::Context) {
    let key = list_menu_key(ctx);
    ctx.data_mut(|d| d.remove::<ListMenu>(key));
}

/// A slot's menu, on a click or a right-click (`context`). egui keeps one popup open per window:
/// `in_list`, that is the list popover itself, so the menu over it keeps its own state.
pub(super) fn slot_menu(
    response: &Response,
    in_list: bool,
    context: bool,
    content: impl FnOnce(&mut Ui),
) {
    let popup = if context {
        egui::Popup::context_menu(response)
    } else {
        // Stays open when its checkbox is clicked.
        egui::Popup::menu(response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
    };
    if !in_list {
        popup.show(content);
        return;
    }
    let ctx = &response.ctx;
    let key = list_menu_key(ctx);
    let mut at = ctx
        .data(|d| d.get_temp::<ListMenu>(key))
        .filter(|(slot, ..)| *slot == response.id)
        .map(|(_, at, _)| at);
    let was_open = at.is_some();
    if context && response.secondary_clicked() || !context && !was_open && response.clicked() {
        at = Some(ctx.pointer_hover_pos().unwrap_or(response.rect.center()));
    } else if response.clicked() {
        at = None;
    }
    let mut open = at.is_some();
    let popup = match at {
        Some(at) if context => popup.at_position(at),
        _ => popup,
    };
    popup.open_bool(&mut open).show(content);
    match at.filter(|_| open) {
        Some(at) => {
            let pass = ctx.cumulative_pass_nr();
            ctx.data_mut(|d| d.insert_temp(key, (response.id, at, pass)));
        }
        None if was_open => forget_list_menu(ctx),
        None => {}
    }
}

/// Track groups: create, rename, choose what they link, switch off or delete.
pub(super) fn groups_menu(ui: &mut Ui, doc: &mut Document) {
    ui.set_min_width(760.0);
    ui.horizontal(|ui| {
        let selected = doc.selected_tracks().len();
        if ui
            .add_enabled(selected > 0, egui::Button::new(tr("Group selected tracks")))
            .on_hover_text(tr(
                "Ctrl+G. Select tracks first (click, Ctrl or Shift on their names)",
            ))
            .clicked()
        {
            group_selection(doc);
        }
        ui.weak(trf!("{count} track(s) selected", count = selected));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut on = !doc.project().groups_off;
            if ui
                .checkbox(&mut on, tr("Groups on"))
                .on_hover_text(tr(
                    "Ctrl+Shift+G. Off, every track behaves on its own. To move one track \
                     alone, hold Ctrl while using its control",
                ))
                .changed()
            {
                doc.history_mut().modify_unrecorded(|p| p.groups_off = !on);
            }
        });
    });
    let groups = doc.project().groups.clone();
    if groups.is_empty() {
        ui.weak(tr(
            "No groups yet. Members of a group share level changes, mute, solo, arm, editing \
             and more.",
        ));
        return;
    }
    let project = doc.project().clone();
    egui::Grid::new("groups-matrix")
        .num_columns(15)
        .spacing([6.0, 6.0])
        .show(ui, |ui| {
            ui.label("");
            ui.label(RichText::new(tr("Name")).size(10.0).weak());
            ui.label(RichText::new(tr("On")).size(10.0).weak());
            for link in Link::ALL {
                let (label, help) = link_labels(link);
                ui.label(RichText::new(label).size(10.0).weak())
                    .on_hover_text(help);
            }
            ui.label(RichText::new(tr("Members")).size(10.0).weak());
            ui.label("");
            ui.end_row();
            for (i, group) in groups.iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().circle_filled(
                    rect.center(),
                    6.0,
                    Color32::from_rgb(group.color[0], group.color[1], group.color[2]),
                );
                let mut name = group.name.clone();
                if ui
                    .add(egui::TextEdit::singleline(&mut name).desired_width(90.0))
                    .changed()
                {
                    doc.history_mut()
                        .edit_merged(tr("Rename group"), &format!("group:{i}"), |p| {
                            if let Some(g) = p.groups.get_mut(i) {
                                g.name = name;
                            }
                        });
                }
                let mut g = group.clone();
                let mut changed = ui.checkbox(&mut g.active, "").changed();
                for link in Link::ALL {
                    let help = link_labels(link).1;
                    changed |= ui
                        .checkbox(g.link_mut(link), "")
                        .on_hover_text(help)
                        .changed();
                }
                if changed {
                    doc.history_mut().edit(tr("Group links"), |p| {
                        if let Some(slot) = p.groups.get_mut(i) {
                            *slot = g;
                        }
                    });
                }
                let tracks = &group.tracks;
                let names: Vec<&str> = tracks
                    .iter()
                    .filter_map(|t| project.track(*t).map(|t| t.name.as_str()))
                    .collect();
                let summary = match names.len() {
                    0 => tr("none").to_owned(),
                    1..=2 => names.join(", "),
                    n => format!("{}, … ({n})", names[..2].join(", ")),
                };
                ui.label(RichText::new(summary).size(11.0))
                    .on_hover_text(names.join("\n"));
                ui.horizontal(|ui| {
                    if ui
                        .small_button(tr("Select"))
                        .on_hover_text(tr("Select the members"))
                        .clicked()
                    {
                        doc.set_track_selection(tracks.clone());
                    }
                    let selected = doc.selected_tracks().to_vec();
                    if ui
                        .add_enabled(
                            !selected.is_empty(),
                            egui::Button::new(tr("Add selected")).small(),
                        )
                        .clicked()
                    {
                        doc.history_mut().edit(tr("Join group"), |p| {
                            for &t in &selected {
                                groups::set_group(p, t, Some(i));
                            }
                        });
                    }
                    if ui.small_button(tr("Delete")).clicked() {
                        doc.history_mut().edit(tr("Delete group"), |p| {
                            if i < p.groups.len() {
                                p.groups.remove(i);
                            }
                        });
                    }
                });
                ui.end_row();
            }
        });
}

/// Adds a VCA controlling the selected tracks.
pub(crate) fn add_vca(doc: &mut Document) {
    let n = doc
        .project()
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Vca)
        .count()
        + 1;
    let members: Vec<TrackId> = doc
        .selected_tracks()
        .iter()
        .copied()
        .filter(|&t| {
            doc.project()
                .track(t)
                .is_some_and(|t| t.kind.carries_audio())
        })
        .collect();
    let mut created = None;
    doc.history_mut().edit(tr("Add VCA"), |p| {
        let vca = routing::add_vca(p, &trf!("VCA {n}", n = n));
        for &t in &members {
            let _ = routing::set_vca(p, t, Some(vca));
        }
        created = Some(vca);
    });
    if members.is_empty() {
        doc.notify(tr("VCA added: assign tracks from their output menu (→ Master)").into());
    } else if let Some(vca) = created {
        doc.select_track(vca, crate::document::SelectMode::Only);
    }
}

/// Makes a new group of the selected tracks (taking them out of their groups).
pub(crate) fn group_selection(doc: &mut Document) {
    let tracks = doc.selected_tracks().to_vec();
    group_tracks(doc, &tracks);
}

fn group_tracks(doc: &mut Document, tracks: &[TrackId]) {
    if tracks.is_empty() {
        return;
    }
    let n = doc.project().groups.len();
    let color = crate::timeline::TRACK_COLORS[(n * 5 + 2) % crate::timeline::TRACK_COLORS.len()];
    doc.history_mut().edit(tr("Group tracks"), |p| {
        p.groups.push(groups::TrackGroup::new(
            &trf!("Group {n}", n = n + 1),
            color,
        ));
        for &t in tracks {
            groups::set_group(p, t, Some(n));
        }
    });
}

/// Default name of the snapshot after `count` others: Mix A to Mix Z.
fn snapshot_name(count: usize) -> String {
    trf!("Mix {letter}", letter = (b'A' + (count % 26) as u8) as char)
}

/// Name of an input, or of a pair from `input` in stereo.
pub(crate) fn input_label(input: u16, stereo: bool) -> String {
    if stereo {
        trf!("In {first}-{second}", first = input + 1, second = input + 2)
    } else {
        trf!("In {input}", input = input + 1)
    }
}

/// The inputs of the audio stream a track can record: each one, then each pair in stereo.
pub(crate) fn input_choices(ui: &mut Ui, doc: &mut Document, track: &Track) {
    let id = track.id;
    let count = doc.stream_inputs().max(1) as u16;
    let mono = (0..count).map(|i| (i, false));
    let pairs = (0..count.saturating_sub(1)).step_by(2).map(|i| (i, true));
    let mut choices: Vec<(u16, bool)> = mono.chain(pairs).collect();
    // Keep the current choice visible even if the device has fewer inputs now.
    if !choices.contains(&(track.input, track.stereo)) {
        choices.push((track.input, track.stereo));
    }
    for (input, stereo) in choices {
        let text = input_label(input, stereo);
        let on = track.input == input && track.stereo == stereo;
        if ui.selectable_label(on, text).clicked() {
            doc.history_mut().edit(tr("Track input"), |p| {
                if let Some(t) = p.track_mut(id) {
                    t.input = input;
                    t.stereo = stereo;
                }
            });
        }
    }
}

/// Adds an empty bus after the selected track, else at the end, and selects it.
pub(crate) fn add_bus(doc: &mut Document) {
    let after = doc.selected_tracks().last().copied();
    let name = bus_name(doc.project(), &[]);
    let mut bus = TrackId(0);
    doc.history_mut().edit(tr("Add bus"), |p| {
        bus = routing::add_bus(p, &name);
        if let Some(after) = after {
            routing::move_tracks(p, &[bus], after, true);
        }
    });
    doc.select_track(bus, crate::document::SelectMode::Only);
}

/// The VCA controlling `tracks`, chosen among the project's VCAs.
pub(crate) fn vca_submenu(ui: &mut Ui, doc: &mut Document, tracks: &[TrackId]) {
    let project = doc.project().clone();
    let current = tracks
        .first()
        .and_then(|&t| project.track(t))
        .and_then(|t| t.vca);
    let vcas: Vec<&Track> = project
        .tracks
        .iter()
        .map(|t| t.as_ref())
        .filter(|t| t.kind == TrackKind::Vca)
        .collect();
    ui.menu_button(tr("VCA"), |ui| {
        if vcas.is_empty() {
            ui.weak(tr("No VCA yet: Track › Add VCA"));
        }
        let choices = std::iter::once((None, tr("None")))
            .chain(vcas.iter().map(|v| (Some(v.id), v.name.as_str())));
        for (choice, name) in choices {
            if ui.selectable_label(current == choice, name).clicked() {
                doc.history_mut().edit(tr("Assign VCA"), |p| {
                    for &t in tracks {
                        let _ = routing::set_vca(p, t, choice);
                    }
                });
                ui.close();
            }
        }
    });
}

/// Where a track's sound goes: the master, its bus, or nowhere.
pub(crate) fn output_label(project: &Project, track: &Track) -> String {
    match track.parent.and_then(|p| project.track(p)) {
        _ if !track.master_send => tr("No output").to_owned(),
        Some(bus) => bus.name.clone(),
        None => tr("Master").to_owned(),
    }
}

/// The output menu of `tracks`: the master, the buses they can go to, a new bus for them all,
/// or no output.
pub(crate) fn output_menu(
    ui: &mut Ui,
    doc: &mut Document,
    project: &Project,
    tracks: &[TrackId],
) -> Result<(), String> {
    let Some(first) = tracks.first().and_then(|&t| project.track(t)) else {
        return Ok(());
    };
    ui.set_min_width(200.0);
    if tracks.len() > 1 {
        ui.weak(trf!("Output of {count} tracks", count = tracks.len()));
    }
    let current = first.master_send.then_some(first.parent);
    let mut result = Ok(());
    let mut route = |doc: &mut Document, target: Option<TrackId>| {
        doc.history_mut().edit(tr("Output"), |p| {
            result = routing::set_parents(p, tracks, target).map_err(|e| e.to_string());
            for &t in tracks {
                if result.is_ok() {
                    result = routing::set_master_send(p, t, true).map_err(|e| e.to_string());
                }
            }
        });
    };
    if ui
        .selectable_label(current == Some(None), tr("Master"))
        .clicked()
    {
        route(doc, None);
        ui.close();
    }
    // A bus fed by one of the tracks would make a loop.
    let inside: Vec<TrackId> = tracks
        .iter()
        .flat_map(|&t| routing::subtree(project, t))
        .collect();
    let buses: Vec<&Track> = project
        .tracks
        .iter()
        .map(|t| t.as_ref())
        .filter(|t| {
            t.kind == TrackKind::Bus
                && !inside.contains(&t.id)
                && !tracks
                    .iter()
                    .any(|&from| routing::reaches(project, t.id, from))
        })
        .collect();
    if !buses.is_empty() {
        ui.separator();
        ui.label(RichText::new(tr("Buses")).weak().small());
    }
    for bus in buses {
        let count = project
            .tracks
            .iter()
            .filter(|t| t.parent == Some(bus.id))
            .count();
        let text = format!("{}  ({count})", bus.name);
        if ui
            .selectable_label(current == Some(Some(bus.id)), text)
            .clicked()
        {
            route(doc, Some(bus.id));
            ui.close();
        }
    }
    ui.separator();
    let new = trf!("New bus for {count} track(s)", count = tracks.len());
    if ui
        .button(new)
        .on_hover_text(tr(
            "A bus receiving these tracks, placed where the first of them is",
        ))
        .clicked()
    {
        if let Err(e) = route_to_new_bus(doc, tracks) {
            result = Err(e);
        }
        ui.close();
    }
    if ui
        .selectable_label(current.is_none(), tr("No output"))
        .on_hover_text(tr("Heard only through its sends"))
        .clicked()
    {
        doc.history_mut().edit(tr("Output"), |p| {
            for &t in tracks {
                let _ = routing::set_master_send(p, t, false);
            }
        });
        ui.close();
    }
    result
}

/// A name for a bus of `tracks`: what they have in common, else the next free "Bus n".
pub(crate) fn bus_name(project: &Project, tracks: &[TrackId]) -> String {
    use crate::track_icons::TrackIcon;
    let icons: Vec<TrackIcon> = tracks
        .iter()
        .filter_map(|&t| project.track(t))
        .map(|t| crate::track_icons::of(project, t))
        .collect();
    let drums = [
        TrackIcon::Drums,
        TrackIcon::Kick,
        TrackIcon::Snare,
        TrackIcon::RackTom,
        TrackIcon::FloorTom,
        TrackIcon::Cymbals,
        TrackIcon::HiHat,
        TrackIcon::DrumMachine,
    ];
    let taken = |name: &str| project.tracks.iter().any(|t| t.name == name);
    let common = match icons.first() {
        Some(_) if icons.iter().all(|i| drums.contains(i)) => Some(tr("Drums").to_owned()),
        Some(&first) if icons.iter().all(|&i| i == first) && first != TrackIcon::Waveform => {
            Some(first.label().to_owned())
        }
        _ => None,
    };
    if let Some(name) = common.filter(|n| !taken(n)) {
        return name;
    }
    (1..)
        .map(|n| trf!("Bus {n}", n = n))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

/// Routes `tracks` to a new bus, then selects it.
pub(crate) fn route_to_new_bus(doc: &mut Document, tracks: &[TrackId]) -> Result<(), String> {
    let name = bus_name(doc.project(), tracks);
    let mut result = Ok(TrackId(0));
    doc.history_mut().edit(tr("New bus"), |p| {
        result = routing::new_bus(p, tracks, &name);
    });
    let bus = result.map_err(|e| e.to_string())?;
    doc.select_track(bus, crate::document::SelectMode::Only);
    Ok(())
}

/// Group choice for one track, in its menus.
pub(crate) fn group_submenu(ui: &mut Ui, doc: &mut Document, track: TrackId) {
    let current = groups::group_of(doc.project(), track);
    // The selection when it holds this track, else this track alone.
    let tracks = if doc.selected_tracks().contains(&track) {
        doc.selected_tracks().to_vec()
    } else {
        vec![track]
    };
    ui.menu_button(tr("Group"), |ui| {
        if ui
            .button(if tracks.len() > 1 {
                tr("New group from the selected tracks")
            } else {
                tr("New group with this track")
            })
            .on_hover_text("Ctrl+G")
            .clicked()
        {
            group_tracks(doc, &tracks);
            ui.close();
        }
        ui.separator();
        if ui
            .selectable_label(current.is_none(), tr("No group"))
            .clicked()
        {
            doc.history_mut().edit(tr("Leave group"), |p| {
                for &t in &tracks {
                    groups::set_group(p, t, None);
                }
            });
            ui.close();
        }
        let names: Vec<String> = doc
            .project()
            .groups
            .iter()
            .map(|g| g.name.clone())
            .collect();
        for (i, name) in names.iter().enumerate() {
            if ui.selectable_label(current == Some(i), name).clicked() {
                doc.history_mut().edit(tr("Join group"), |p| {
                    for &t in &tracks {
                        groups::set_group(p, t, Some(i));
                    }
                });
                ui.close();
            }
        }
    });
}

/// Mix snapshots: save the console, recall, update, rename or delete a snapshot.
pub(super) fn snapshots_menu(ui: &mut Ui, doc: &mut Document) {
    use audiostrada_core::snapshot::MixSnapshot;
    ui.set_min_width(300.0);
    // The name typed for a new snapshot, and the snapshot being renamed, between frames.
    let name_id = egui::Id::unique("snapshot-name");
    let renaming_id = egui::Id::unique("snapshot-renaming");
    let count = doc.project().snapshots.len();
    let default = snapshot_name(count);
    let mut name: String = ui.data_mut(|d| d.get_temp(name_id)).unwrap_or(default);
    ui.horizontal(|ui| {
        let edit = ui.add(egui::TextEdit::singleline(&mut name).desired_width(170.0));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button(tr("Save snapshot")).clicked() || enter) && !name.trim().is_empty() {
            let title = name.trim().to_owned();
            doc.history_mut().edit(tr("Save snapshot"), |p| {
                let snapshot = MixSnapshot::capture(p, &title);
                p.snapshots.push(snapshot);
            });
            name = snapshot_name(count + 1);
        }
    });
    ui.data_mut(|d| d.insert_temp(name_id, name));
    let snapshots = doc.project().snapshots.clone();
    if snapshots.is_empty() {
        ui.weak(tr(
            "Snapshots keep the levels, pans, mutes, sends and effect settings.",
        ));
        return;
    }
    ui.separator();
    let mut renaming: Option<(usize, String)> = ui.data_mut(|d| d.get_temp(renaming_id));
    for (i, snapshot) in snapshots.iter().enumerate() {
        ui.horizontal(|ui| {
            match &mut renaming {
                Some((at, text)) if *at == i => {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(170.0));
                    // Before asking for the focus again, which hides that Enter took it away.
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    edit.request_focus();
                    if ui.button("OK").clicked() || enter {
                        let text = text.trim().to_owned();
                        if !text.is_empty() {
                            doc.history_mut().edit(tr("Rename snapshot"), |p| {
                                if let Some(s) = p.snapshots.get_mut(i) {
                                    s.name = text;
                                }
                            });
                        }
                        renaming = None;
                    }
                    return;
                }
                _ => {}
            }
            let recall = egui::Button::new(&snapshot.name).min_size(vec2(150.0, 0.0));
            if ui
                .add(recall)
                .on_hover_text(tr("Recall these settings"))
                .clicked()
            {
                doc.history_mut()
                    .edit(&trf!("Recall {name}", name = snapshot.name), |p| {
                        snapshot.recall(p)
                    });
            }
            if ui.small_button(tr("Rename")).clicked() {
                renaming = Some((i, snapshot.name.clone()));
            }
            if ui
                .small_button(tr("Update"))
                .on_hover_text(tr("Replace with the current settings"))
                .clicked()
            {
                doc.history_mut().edit(tr("Update snapshot"), |p| {
                    let fresh = MixSnapshot::capture(p, &snapshot.name);
                    if let Some(s) = p.snapshots.get_mut(i) {
                        *s = fresh;
                    }
                });
            }
            if ui.small_button("✕").on_hover_text(tr("Delete")).clicked() {
                doc.history_mut().edit(tr("Delete snapshot"), |p| {
                    if i < p.snapshots.len() {
                        p.snapshots.remove(i);
                    }
                });
            }
        });
    }
    ui.data_mut(|d| match renaming {
        Some(r) => {
            d.insert_temp(renaming_id, r);
        }
        None => d.remove::<(usize, String)>(renaming_id),
    });
}

/// Right-click menu mapping a MIDI controller to the control over `min..=max`.
pub(crate) fn learn_menu(
    response: &Response,
    doc: &mut Document,
    channel: Channel,
    target: &AutomationTarget,
    range: (f32, f32),
) {
    learn_menu_with(response, doc, channel, target, range, |_| {});
}

/// The same menu, with `more` items after the MIDI ones.
pub(crate) fn learn_menu_with(
    response: &Response,
    doc: &mut Document,
    channel: Channel,
    target: &AutomationTarget,
    (min, max): (f32, f32),
    more: impl FnOnce(&mut Ui),
) {
    // Its own popup id: egui gives a context menu the one of a drop-down list on the same
    // widget, which would close the list as soon as it opens.
    egui::Popup::context_menu(response)
        .id(response.id.with("learn-menu"))
        .show(|ui| {
            let mapped = doc.mapping(channel, target);
            if ui.button(tr("MIDI learn")).clicked() {
                doc.learn(channel, target.clone(), min, max);
                ui.close();
            }
            if let Some((midi_channel, controller)) = mapped
                && ui
                    .button(trf!(
                        "Forget MIDI mapping (CC {controller}, ch {channel})",
                        controller = controller,
                        channel = midi_channel + 1
                    ))
                    .clicked()
            {
                doc.forget_mapping(channel, target);
                ui.close();
            }
            more(ui);
        });
}

/// What each automation mode does, for the mode menus.
fn mode_help(mode: AutomationMode) -> &'static str {
    match mode {
        AutomationMode::Off => tr("Off: the automation lanes are ignored"),
        AutomationMode::Read => {
            tr("Read: the lanes play; moving a control overrides them while held")
        }
        AutomationMode::Touch => {
            tr("Touch: records while a control is held, then returns to the lane")
        }
        AutomationMode::Latch => {
            tr("Latch: records from the first touch and keeps the last value until stop")
        }
        AutomationMode::Write => tr("Write: records every control during the whole playback"),
        AutomationMode::Trim => {
            tr("Trim: moving a control offsets the lane instead of replacing it")
        }
    }
}

/// Small button with the automation mode of a track; its menu explains each mode.
/// The automation mode of a channel, its name small enough for the switch column.
pub(super) fn mode_selector(ui: &mut Ui, doc: &mut Document, channel: Channel, size: egui::Vec2) {
    let mode = doc.automation_mode(channel);
    let color = match mode {
        AutomationMode::Off => ui.visuals().weak_text_color(),
        AutomationMode::Read => OK,
        _ => ERROR,
    };
    let padding = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = vec2(0.0, 0.0);
    let text = RichText::new(mode.name()).size(8.0).strong().color(color);
    let response = ui.add_sized(size, egui::Button::new(text));
    ui.spacing_mut().button_padding = padding;
    #[cfg(test)]
    if let Channel::Track(id) = channel {
        tests::seen(format!("mode {}", id.0), response.rect);
    }
    let response = response.on_hover_text(trf!(
        "Automation: {mode}. {help}",
        mode = mode.name(),
        help = mode_help(mode)
    ));
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(330.0);
        ui.label(RichText::new(tr("Automation mode")).strong());
        for m in AutomationMode::ALL {
            if ui.selectable_label(mode == m, mode_help(m)).clicked() && mode != m {
                let alone = clutch(ui);
                doc.history_mut()
                    .edit(tr("Automation mode"), |p| match channel {
                        Channel::Track(id) => {
                            groups::maybe_alone(p, alone, |p| groups::set_automation_mode(p, id, m))
                        }
                        Channel::Master => p.master.automation_mode = m,
                        Channel::Clip(_) => {}
                    });
                ui.close();
            }
        }
    });
}

/// What can be added: tracks, buses and VCAs; from the toolbar and the empty space.
pub(super) fn add_items(ui: &mut Ui, requests: &mut Vec<crate::actions::Action>) {
    use crate::actions::Action;
    for (action, help) in [
        (
            Action::AddTrack,
            tr("A mono audio track, below the selected one"),
        ),
        (
            Action::AddStereoTrack,
            tr("A stereo audio track, below the selected one"),
        ),
        (
            Action::AddTracks,
            tr("Several audio tracks at once, with their name and color"),
        ),
        (
            Action::AddFromTemplate,
            tr("Tracks saved with their effects, sends and routing"),
        ),
        (
            Action::AddInstrumentTrack,
            tr("A MIDI track: choose its instrument in the browser"),
        ),
        (
            Action::AddDrumTrack,
            tr("A MIDI track with the built-in drum machine, ready to play"),
        ),
        (
            Action::AddBus,
            tr("A bus the tracks are routed to, or that sends feed: a reverb, a delay"),
        ),
        (
            Action::AddVca,
            tr(
                "A fader without audio that moves the level and mute of the selected \
                     tracks together, keeping their balance",
            ),
        ),
    ] {
        let mut button = egui::Button::new(action.label());
        if let Some(keys) = crate::shortcut_labels(action).first() {
            button = button.shortcut_text(keys.as_str());
        }
        if ui.add(button).on_hover_text(help).clicked() {
            requests.push(action);
            ui.close();
        }
    }
}

/// The master's right-click menu: the side of the tracks it sits on.
pub(super) fn master_side(ui: &mut Ui, left: bool, requests: &mut Vec<crate::actions::Action>) {
    let side = if left {
        tr("Master on the right")
    } else {
        tr("Master on the left")
    };
    if ui.button(side).clicked() {
        requests.push(crate::actions::Action::MasterOnLeft);
        ui.close();
    }
}
