//! A strip's sends: their slots and levels, dragging them, and their settings.

use super::*;

/// A level as a bar in a color (a parallel branch's in the rack): drag (Shift for fine steps), wheel,
/// double-click for 0 dB.
pub(super) fn send_level(
    ui: &mut Ui,
    width: f32,
    db: f32,
    color: Color32,
    muted: bool,
) -> (Option<f32>, Response) {
    let p = theme::current(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 14.0), Sense::click_and_drag());
    let position = widgets::fader_position(db);
    let mut changed = None;
    let fine = ui.input(|i| i.modifiers.shift);
    if response.dragged() {
        let delta = response.drag_delta().x / width * if fine { 0.2 } else { 1.0 };
        changed = Some(widgets::fader_db(position + delta));
    }
    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0 {
            changed = Some(
                (db + wheel.signum() * if fine { 0.1 } else { 0.5 })
                    .clamp(FADER_MIN_DB, FADER_MAX_DB),
            );
        }
    }
    if response.double_clicked() {
        changed = Some(0.0);
    }
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, p.base);
    let shown = changed.map_or(position, widgets::fader_position);
    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * shown, rect.height()));
    painter.rect_filled(
        fill,
        3.0,
        color.gamma_multiply(if muted { 0.25 } else { 0.7 }),
    );
    let unity = rect.left() + rect.width() * widgets::fader_position(0.0);
    painter.line_segment(
        [
            pos2(unity, rect.top() + 2.0),
            pos2(unity, rect.bottom() - 2.0),
        ],
        egui::Stroke::new(1.0, p.text.gamma_multiply(0.35)),
    );
    let value = changed.unwrap_or(db);
    let text = if value <= FADER_MIN_DB + 0.05 {
        "-∞".to_owned()
    } else {
        format!("{value:.1}")
    };
    painter.text(
        pos2(rect.right() - 3.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        text,
        egui::FontId::proportional(8.5),
        p.text.gamma_multiply(if muted { 0.5 } else { 0.9 }),
    );
    (changed, response)
}

/// A send's slot, as an insert's: its destination's color and name, its level, PRE before the
/// fader; struck through and dimmed when muted. Clicks, drags and the wheel go to the caller.
fn send_slot(
    ui: &mut Ui,
    size: egui::Vec2,
    (name, color): (&str, Color32),
    send: &audiostrada_core::TrackSend,
    db: f32,
) -> Response {
    let p = theme::current(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        3.0,
        if response.hovered() {
            p.hover
        } else {
            p.surface
        },
    );
    painter.rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        egui::CornerRadius {
            nw: 3,
            sw: 3,
            ..Default::default()
        },
        color.gamma_multiply(if send.mute { 0.3 } else { 1.0 }),
    );
    let small = egui::FontId::proportional(8.5);
    let level = if db <= FADER_MIN_DB + 0.05 {
        "-∞".to_owned()
    } else {
        format!("{db:.1}")
    };
    let mut right = rect.right() - 4.0;
    let galley = painter.layout_no_wrap(level, small.clone(), p.weak);
    right -= galley.size().x;
    painter.galley(
        pos2(right, rect.center().y - galley.size().y / 2.0),
        galley,
        p.weak,
    );
    if send.pre_fader {
        let galley = painter.layout_no_wrap(tr("PRE").to_owned(), small, WARN);
        right -= galley.size().x + 3.0;
        painter.galley(
            pos2(right, rect.center().y - galley.size().y / 2.0),
            galley,
            WARN,
        );
    }
    let ink = if send.mute { p.weak } else { p.text };
    let text = Rect::from_min_max(
        pos2(rect.left() + 7.0, rect.top()),
        pos2(right - 3.0, rect.bottom()),
    );
    let font = egui::FontId::proportional(if size.y >= 20.0 { 11.5 } else { 10.5 });
    let galley = painter.layout_no_wrap(name.to_owned(), font, ink);
    let width = galley.size().x.min(text.width());
    let at = pos2(text.left(), text.center().y - galley.size().y / 2.0);
    painter.with_clip_rect(text).galley(at, galley, ink);
    if send.mute {
        painter.line_segment(
            [
                pos2(at.x, text.center().y),
                pos2(at.x + width, text.center().y),
            ],
            egui::Stroke::new(1.0, p.weak.gamma_multiply(0.7)),
        );
    }
    response
}

/// A send being dragged: from its track, to its destination.
#[derive(Clone, Copy, Debug)]
pub(super) struct SendDrag {
    pub(super) from: TrackId,
    pub(super) target: TrackId,
}

/// A dragged send dropped on `track`'s strip, before its send to `before` or last: moved within
/// the track, copied from another one (`moved`: taken from it).
pub(super) fn drop_send(
    doc: &mut Document,
    drag: SendDrag,
    track: TrackId,
    before: Option<TrackId>,
    moved: bool,
) -> Result<(), String> {
    let mut result = Ok(());
    if drag.from == track {
        if before != Some(drag.target) {
            doc.history_mut().edit(tr("Move send"), |p| {
                routing::move_send(p, track, drag.target, before)
            });
        }
        return Ok(());
    }
    let label = if moved {
        tr("Move send")
    } else {
        tr("Copy send")
    };
    doc.history_mut().edit(label, |p| {
        result = routing::copy_send(p, drag.from, drag.target, track);
        if result.is_ok() {
            routing::move_send(p, track, drag.target, before);
            if moved {
                routing::remove_send(p, drag.from, drag.target);
            }
        }
    });
    result.map_err(|e| e.to_string())
}

/// The settings of a send, in its window: from its track to its destination, then where it
/// goes, its level, its position and its mute. Returns its new destination when it changed.
fn send_settings(
    ui: &mut Ui,
    doc: &mut Document,
    project: &Project,
    id: TrackId,
    send: &audiostrada_core::TrackSend,
) -> Result<Option<TrackId>, String> {
    let p = theme::current(ui);
    let target = send.target;
    let track = |t: TrackId| {
        project
            .track(t)
            .map_or(("?", Color32::GRAY), |t| (t.name.as_str(), color(t)))
    };
    let ((from, from_color), (to, to_color)) = (track(id), track(target));
    let mut result = Ok(None);
    // The route, from the track's color to the destination's.
    egui::Frame::new()
        .fill(theme::mix(p.panel, to_color, 0.18))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(from).strong().color(from_color));
                ui.label(RichText::new("→").color(p.weak));
                ui.label(RichText::new(to).strong().color(to_color));
                if send.pre_fader {
                    ui.label(RichText::new(tr("PRE")).small().color(WARN));
                }
            });
        });
    let edit = |doc: &mut Document, label: &str, f: &dyn Fn(&mut audiostrada_core::TrackSend)| {
        doc.history_mut().edit(label, |p| {
            if let Some(s) = p
                .track_mut(id)
                .and_then(|t| t.sends.iter_mut().find(|s| s.target == target))
            {
                f(s);
            }
        });
    };
    dialog::section(ui, tr("Route"), |ui| {
        dialog::field(ui, tr("Destination"), |ui| {
            let sends = project
                .track(id)
                .map(|t| t.sends.clone())
                .unwrap_or_default();
            egui::ComboBox::from_id_salt(("send-target", id.0, target.0))
                .width(200.0)
                .selected_text(to)
                .show_ui(ui, |ui| {
                    let choices = project.tracks.iter().filter(|t| {
                        t.kind.carries_audio()
                            && t.id != id
                            && !routing::reaches(project, t.id, id)
                            && (t.id == target || !sends.iter().any(|s| s.target == t.id))
                    });
                    // The buses first.
                    let mut choices: Vec<_> = choices.collect();
                    choices.sort_by_key(|t| t.kind != TrackKind::Bus);
                    for t in choices {
                        if ui.selectable_label(t.id == target, &t.name).clicked() && t.id != target
                        {
                            let new = t.id;
                            doc.history_mut().edit(tr("Send destination"), |p| {
                                result = routing::retarget_send(p, id, target, new)
                                    .map(|()| Some(new))
                                    .map_err(|e| e.to_string());
                            });
                        }
                    }
                });
        });
        dialog::field(ui, tr("Position"), |ui| {
            let mut pre = send.pre_fader;
            let choices = [
                (true, tr("Pre-fader"), true),
                (false, tr("Post-fader"), true),
            ];
            if dialog::segmented(ui, &mut pre, &choices) {
                edit(doc, tr("Send position"), &|s| s.pre_fader = pre);
            }
        });
        dialog::hint(
            ui,
            if send.pre_fader {
                tr("The level does not follow the fader")
            } else {
                tr("The level follows the fader")
            },
        );
    });
    dialog::section(ui, tr("Level"), |ui| {
        dialog::field(ui, tr("Level"), |ui| {
            let mut db = send.gain_db;
            let response = ui.add(
                egui::Slider::new(&mut db, FADER_MIN_DB..=FADER_MAX_DB)
                    .suffix(" dB")
                    .fixed_decimals(1),
            );
            if response.changed() {
                doc.history_mut().edit_merged(
                    tr("Send level"),
                    &format!("send:{}:{}", id.0, target.0),
                    |p| groups::set_send_gain(p, id, target, db),
                );
            }
            end_gesture(doc.history_mut(), &response);
        });
        dialog::field(ui, tr("Mute"), |ui| {
            let mut mute = send.mute;
            if ui.checkbox(&mut mute, tr("Muted")).changed() {
                edit(doc, tr("Mute send"), &|s| s.mute = mute);
            }
        });
    });
    result
}

impl MixerView {
    /// The settings of the send opened by a click, in a window; it closes with its button or
    /// when the send is gone.
    pub(super) fn send_settings_window(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        project: &Project,
    ) {
        let Some((id, target)) = self.send_window else {
            return;
        };
        let send = project
            .track(id)
            .and_then(|t| t.sends.iter().find(|s| s.target == target))
            .cloned();
        let (Some(send), Some(from)) = (send, project.track(id)) else {
            self.send_window = None;
            return;
        };
        let to = project.track(target).map_or("?", |t| t.name.as_str());
        let title = trf!("Send of {track}", track = from.name);
        let (mut open, mut close, mut remove) = (true, false, false);
        let (mut retarget, mut error) = (None, None);
        dialog::Dialog::new("send-settings", &title)
            .detail(trf!(
                "Part of the signal of {track}, sent to {target}",
                track = from.name,
                target = to
            ))
            .width(500.0)
            .show(ctx, &mut open, |ui, part| match part {
                dialog::Part::Body => match send_settings(ui, doc, project, id, &send) {
                    Ok(new) => retarget = retarget.or(new),
                    Err(e) => error = Some(e),
                },
                dialog::Part::Actions => {
                    remove = dialog::secondary(ui, tr("Remove the send")).clicked();
                    dialog::buttons(ui, |ui| {
                        close = dialog::secondary(ui, tr("Close")).clicked();
                    });
                }
            });
        if let Some(new) = retarget {
            self.send_window = Some((id, new));
        }
        if error.is_some() {
            self.error = error;
        }
        if remove {
            doc.history_mut()
                .edit(tr("Remove send"), |p| routing::remove_send(p, id, target));
        }
        if !open || close || remove {
            self.send_window = None;
        }
    }

    pub(super) fn sends_section(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        track: &Track,
        height: Option<f32>,
    ) {
        let start = ui.cursor().top();
        let id = track.id;
        let edit_send = |doc: &mut Document,
                         label: &str,
                         target: TrackId,
                         f: &dyn Fn(&mut audiostrada_core::TrackSend)| {
            doc.history_mut().edit(label, |p| {
                if let Some(s) = p
                    .track_mut(id)
                    .and_then(|t| t.sends.iter_mut().find(|s| s.target == target))
                {
                    f(s);
                }
            });
        };
        let wide = height.is_none();
        if !wide {
            // Rows exactly as tall as the slots, so the list fits its section.
            ui.spacing_mut().interact_size.y = SLOT - 2.0;
        }
        for send in &track.sends {
            let target = send.target;
            let name = project.track(target).map_or("?", |t| t.name.as_str());
            let color = project.track(target).map_or(Color32::GRAY, color);
            let lane = AutomationTarget::Send(target);
            let shown = doc
                .automation_value(Channel::Track(id), &lane)
                .unwrap_or(send.gain_db);
            ui.add_space(if wide { 2.0 } else { 0.0 });
            let size = vec2(
                if wide {
                    ui.available_width()
                } else {
                    STRIP_WIDTH - 12.0
                },
                if wide { 24.0 } else { SLOT - 2.0 },
            );
            let slot = send_slot(ui, size, (name, color), send, shown);
            let slot = slot.on_hover_text(trf!(
                "Send to {name}. Click for its settings, drag to reorder or onto another track \
                 to copy it (Alt: move), wheel for its level; Shift+click mutes, Ctrl+click \
                 removes",
                name = name
            ));
            slot.dnd_set_drag_payload(SendDrag { from: id, target });
            if slot.clicked() {
                let modifiers = ui.input(|i| i.modifiers);
                if modifiers.shift {
                    edit_send(doc, tr("Mute send"), target, &|s| s.mute = !s.mute);
                } else if modifiers.command {
                    doc.history_mut()
                        .edit(tr("Remove send"), |p| routing::remove_send(p, id, target));
                } else {
                    self.send_window = Some((id, target));
                }
            }
            // On a selected track, the wheel sets its level, half a dB a notch (Shift: a tenth).
            if slot.hovered() && doc.is_track_selected(id) {
                let fine = ui.input(|i| i.modifiers.shift);
                let notches = widgets::wheel_notches(ui);
                if notches != 0.0 {
                    let step = if fine { 0.1 } else { 0.5 };
                    let db = (shown + notches * step).clamp(FADER_MIN_DB, FADER_MAX_DB);
                    let alone = clutch(ui);
                    doc.history_mut().edit_merged(
                        tr("Send level"),
                        &format!("send:{}:{}", id.0, target.0),
                        |p| {
                            groups::maybe_alone(p, alone, |p| {
                                groups::set_send_gain(p, id, target, db)
                            })
                        },
                    );
                }
            }
            #[cfg(test)]
            tests::seen(format!("send {}", id.0), slot.rect);
            menus::slot_menu(&slot, wide, true, |ui| {
                if ui.button(tr("Settings…")).clicked() {
                    self.send_window = Some((id, target));
                    ui.close();
                }
                let position = if send.pre_fader {
                    tr("Post-fader")
                } else {
                    tr("Pre-fader")
                };
                if ui.button(position).clicked() {
                    edit_send(doc, tr("Send position"), target, &|s| {
                        s.pre_fader = !s.pre_fader
                    });
                    ui.close();
                }
                if ui
                    .button(if send.mute { tr("Unmute") } else { tr("Mute") })
                    .clicked()
                {
                    edit_send(doc, tr("Mute send"), target, &|s| s.mute = !s.mute);
                    ui.close();
                }
                if ui.button(tr("Remove")).clicked() {
                    doc.history_mut()
                        .edit(tr("Remove send"), |p| routing::remove_send(p, id, target));
                    ui.close();
                }
            });
            // A send dropped on another: it goes before it, copied from another track (Alt:
            // moved).
            if slot
                .dnd_hover_payload::<SendDrag>()
                .is_some_and(|d| d.target != target || d.from != id)
            {
                ui.painter().hline(
                    slot.rect.x_range(),
                    slot.rect.top() - 1.0,
                    egui::Stroke::new(2.0, theme::current(ui).accent),
                );
            }
            if let Some(drag) = slot.dnd_release_payload::<SendDrag>() {
                let alt = ui.input(|i| i.modifiers.alt);
                if let Err(e) = drop_send(doc, *drag, id, Some(target), alt) {
                    self.error = Some(e);
                }
            }
        }
        // Empty slots down to the bottom of the section, one at least; each offers the buses.
        let free = height.map_or(1.0, |h| {
            ((h + 2.0 - (ui.cursor().top() - start)) / SLOT).floor()
        });
        for k in 0..(free.max(1.0) as usize) {
            let slot = if wide {
                ui.add_space(2.0);
                add_slot(
                    ui,
                    vec2(ui.available_width(), 26.0),
                    tr("+ Add a send"),
                    tr("Add a send"),
                )
            } else {
                empty_slot(ui, STRIP_WIDTH - 12.0, tr("Add a send"), k == 0)
            };
            #[cfg(test)]
            tests::seen(format!("add send {}", id.0), slot.rect);
            menus::slot_menu(&slot, wide, false, |ui| {
                self.add_send_menu(ui, doc, project, id)
            });
        }
    }

    /// The buses a send can go to, with the option to cut the output to the master.
    pub(super) fn add_send_menu(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        id: TrackId,
    ) {
        // Like the output, a send is added to every selected track.
        let tracks = audio_selection_with(doc, project, id);
        // The tracks of `tracks` that can send to `target`.
        let senders = |target: TrackId| -> Vec<TrackId> {
            tracks
                .iter()
                .copied()
                .filter(|&t| {
                    t != target
                        && !routing::reaches(project, target, t)
                        && project
                            .track(t)
                            .is_some_and(|t| !t.sends.iter().any(|s| s.target == target))
                })
                .collect()
        };
        if tracks.len() > 1 {
            ui.weak(trf!("{count} tracks selected", count = tracks.len()));
        }
        let cut_id = egui::Id::unique("send-cuts-main-output");
        let mut cut = ui.data(|d| d.get_temp::<bool>(cut_id)).unwrap_or(false);
        if ui
            .checkbox(&mut cut, tr("Cut the output to the master"))
            .on_hover_text(tr(
                "The track is then heard only through the send (its output is turned off)",
            ))
            .changed()
        {
            ui.data_mut(|d| d.insert_temp(cut_id, cut));
        }
        ui.separator();
        let candidates: Vec<&Track> = project
            .tracks
            .iter()
            .map(|t| t.as_ref())
            .filter(|t| {
                t.kind.carries_audio()
                    && !tracks.contains(&t.id)
                    && tracks.iter().any(|&from| {
                        project
                            .track(from)
                            .is_some_and(|f| !f.sends.iter().any(|s| s.target == t.id))
                    })
            })
            .collect();
        let mut candidates = candidates;
        // The buses first, the tracks after.
        candidates.sort_by_key(|t| t.kind != TrackKind::Bus);
        let new_bus = ui
            .button(tr("New effect bus"))
            .on_hover_text(tr("A bus fed by these sends, for a reverb or a delay"));
        #[cfg(test)]
        tests::seen("new effect bus".into(), new_bus.rect);
        if new_bus.clicked() {
            let name = bus_name(project, &[]);
            let mut result = Ok(());
            let mut bus = TrackId(0);
            doc.history_mut().edit(tr("New effect bus"), |p| {
                bus = routing::add_bus(p, &name);
                for &t in &tracks {
                    result = result.and(routing::add_send(p, t, bus));
                    if cut {
                        result = result.and(routing::set_master_send(p, t, false));
                    }
                }
            });
            if let Err(e) = result {
                self.error = Some(e.to_string());
            }
            doc.select_track(bus, crate::document::SelectMode::Only);
            ui.close();
        }
        // A long list scrolls rather than leaving its window.
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .show(ui, |ui| {
                let mut tracks_shown = false;
                for target in candidates {
                    if target.kind != TrackKind::Bus && !tracks_shown {
                        tracks_shown = true;
                        ui.separator();
                    }
                    let from = senders(target.id);
                    let response = ui
                        .add_enabled(!from.is_empty(), egui::Button::new(&target.name))
                        .on_disabled_hover_text(tr("Would create a feedback loop"));
                    if response.clicked() {
                        let mut result = Ok(());
                        doc.history_mut().edit(tr("Add send"), |p| {
                            for &t in &from {
                                result = result.and(routing::add_send(p, t, target.id));
                                if cut {
                                    result = result.and(routing::set_master_send(p, t, false));
                                }
                            }
                        });
                        if let Err(e) = result {
                            self.error = Some(e.to_string());
                        }
                        ui.close();
                    }
                }
            });
    }
}
