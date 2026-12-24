//! A track's strip, full or narrow: its name plate, input, fader, switches and lists.

use super::*;

/// Track name on its color, at the bottom of a strip.
/// The plate under a strip, `kind` ("BUS", "VCA") at the right of the name. `tall` (the mixer
/// in its own window), as in Logic: the track's icon in its color above, its name on a band of
/// its color below; else the icon and the name on one line. Without an icon (the master) the
/// name fills the plate.
pub(super) fn name_plate(
    ui: &mut Ui,
    width: f32,
    name: &str,
    color: Color32,
    (tall, kind): (bool, Option<&str>),
    icon: Option<crate::track_icons::TrackIcon>,
    fold: bool,
) -> Plate {
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, plate_height(tall)), Sense::click_and_drag());
    let p = theme::current(ui);
    // Opaque, so the name reads the same on dark and light themes; full color on light ones,
    // and for the master, whose color is chosen to stand out.
    let solid = color == master_color(ui);
    let fill = if p.dark && icon.is_some() && !solid {
        theme::mix(p.panel, color, 0.45)
    } else {
        color
    };
    let ink = theme::text_on(fill);
    let painter = ui.painter();
    let mut icon_at = None;
    let band = match icon {
        Some(icon) if tall => {
            let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 20.0));
            let corners = |top: u8, bottom: u8| egui::CornerRadius {
                nw: top,
                ne: top,
                sw: bottom,
                se: bottom,
            };
            // The icon on a dark tile above the name, the master's as the tracks'.
            let tile = theme::mix(p.base, if solid { fill } else { color }, 0.12);
            painter.rect_filled(top, corners(4, 0), tile);
            let band = Rect::from_min_max(pos2(rect.left(), top.bottom()), rect.max);
            painter.rect_filled(band, corners(0, 4), fill);
            let at = Rect::from_center_size(top.center(), vec2(30.0, 30.0));
            crate::track_icons::paint(ui, at, icon, if solid { ink } else { color });
            icon_at = Some(at);
            band
        }
        _ => {
            painter.rect_filled(rect, 4.0, fill);
            rect
        }
    };
    // On one line: the icon at the left, or alone when there is no name.
    let mut left = band.left() + 5.0;
    if let Some(icon) = icon.filter(|_| !tall) {
        let at = if name.is_empty() {
            Rect::from_center_size(band.center(), vec2(17.0, 17.0))
        } else {
            Rect::from_center_size(pos2(band.left() + 14.0, band.center().y), vec2(17.0, 17.0))
        };
        crate::track_icons::paint(ui, at, icon, ink);
        icon_at = Some(at);
        left = at.right() + 2.0;
    }
    // A bus's fold arrow takes the right end (see `fold_arrow`).
    let end = band.right() - if fold { 16.0 } else { 0.0 };
    let mut right = end - 5.0;
    if let Some(kind) = kind {
        let galley = ui
            .painter()
            .layout_no_wrap(kind.to_owned(), theme::strong(8.5), ink);
        let badge = Rect::from_min_size(
            pos2(end - galley.size().x - 9.0, band.center().y - 6.5),
            vec2(galley.size().x + 6.0, 13.0),
        );
        ui.painter()
            .rect_filled(badge, 3.0, Color32::from_black_alpha(70));
        ui.painter().galley(
            pos2(badge.left() + 3.0, badge.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
        right = badge.left() - 2.0;
    }
    let name_at = Rect::from_x_y_ranges(left..=right.max(left), band.y_range());
    let plate = Plate {
        response,
        icon: icon_at,
        name: name_at,
    };
    if name.is_empty() {
        return plate;
    }
    let size = if tall && icon.is_some() { 12.0 } else { 13.5 };
    let mut job =
        egui::text::LayoutJob::simple_singleline(name.to_owned(), theme::strong(size), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    // Centered on the plate, pushed aside only by the icon or the badge.
    let x = (band.center().x - galley.size().x / 2.0)
        .max(left)
        .min(right - galley.size().x);
    ui.painter().galley(
        pos2(x, band.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    plate
}

/// On a bus's name plate, the arrow folding its tracks away, as in the timeline.
fn fold_arrow(ui: &mut Ui, doc: &mut Document, project: &Project, track: &Track, plate: &Plate) {
    if !routing::has_children(project, track.id) {
        return;
    }
    let rect = Rect::from_center_size(
        pos2(plate.response.rect.right() - 10.0, plate.name.center().y),
        vec2(16.0, 18.0),
    );
    let response = ui
        .interact(
            rect,
            ui.scope_id().with(("fold", track.id.0)),
            Sense::click(),
        )
        .on_hover_text(tr("Show or hide the tracks of this bus"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = theme::current(ui);
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            3.0,
            Color32::from_black_alpha(if p.dark { 70 } else { 30 }),
        );
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        if track.collapsed { "▸" } else { "▾" },
        egui::FontId::proportional(12.0),
        theme::text_on(color(track)),
    );
    if response.clicked() {
        let (id, collapsed) = (track.id, !track.collapsed);
        doc.history_mut().modify_unrecorded(|p| {
            if let Some(t) = p.track_mut(id) {
                t.collapsed = collapsed;
            }
        });
    }
}

/// A drawn name plate: its response, and where its icon and its name are.
pub(super) struct Plate {
    pub(super) response: Response,
    pub(super) icon: Option<Rect>,
    pub(super) name: Rect,
}

/// Height of the name plate: with its icon above the name in the mixer's own window.
pub(super) fn plate_height(tall: bool) -> f32 {
    if tall { 56.0 } else { 25.0 }
}

/// A track's name read upwards, in the room above a narrow strip's fader.
fn upright_name(ui: &Ui, room: Rect, name: &str) {
    let p = theme::current(ui);
    let mut job =
        egui::text::LayoutJob::simple_singleline(name.to_owned(), theme::strong(11.5), p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.height() - 8.0);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let at = pos2(room.center().x - galley.size().y / 2.0, room.bottom() - 4.0);
    ui.painter_at(room).add(
        egui::epaint::TextShape::new(at, galley, p.text).with_angle(-std::f32::consts::FRAC_PI_2),
    );
}

/// What a track's VCA adds to its level now (its automation while it plays).
fn vca_offset(doc: &Document, track: &Track) -> f32 {
    let Some(v) = track.vca.and_then(|v| doc.project().track(v)) else {
        return 0.0;
    };
    doc.automation_value(Channel::Track(v.id), &AutomationTarget::Gain)
        .unwrap_or(v.gain_db)
}

pub(super) fn readout(ui: &mut Ui, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    theme::well(ui.painter(), rect, ui.visuals().dark_mode);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::monospace(11.0),
        theme::current(ui).text,
    );
}

pub(super) fn pan_label(pan: f32) -> String {
    let percent = (pan * 100.0).round() as i32;
    match percent {
        0 => "C".to_owned(),
        p if p < 0 => trf!("L: {amount}%", amount = -p),
        p => trf!("R: {amount}%", amount = p),
    }
}

pub(super) fn db_label(db: f32) -> String {
    if db <= FADER_MIN_DB {
        "-∞".to_owned()
    } else {
        format!("{db:+.1}")
    }
}

impl MixerView {
    pub(super) fn strip_frame(
        ui: &mut Ui,
        width: f32,
        accent: Color32,
        selected: bool,
        add: impl FnOnce(&mut Ui),
    ) -> Response {
        let p = theme::current(ui);
        let fill = match (p.look.face, ui.visuals().dark_mode) {
            (Some(face), _) => face,
            (None, true) => theme::mix(p.panel, p.surface, 0.3),
            (None, false) => theme::mix(p.panel, p.surface, 0.45),
        };
        let stroke = egui::Stroke::new(1.0, p.border);
        // A glossy face goes under the strip, once its size is known.
        let slot = ui.painter().add(egui::Shape::Noop);
        let mut halo = None;
        let response = egui::Frame::new()
            .fill(if p.look.gloss {
                Color32::TRANSPARENT
            } else {
                fill
            })
            .stroke(stroke)
            .corner_radius(6.0)
            .inner_margin(egui::Margin {
                left: 6,
                right: 6,
                top: 0,
                bottom: 6,
            })
            .show(ui, |ui| {
                // No wider than the cap: a wider child would spill past the margin.
                let inner = width + 4.0;
                ui.set_width(inner);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.set_width(inner);
                    halo = Some(ui.painter().add(egui::Shape::Noop));
                    // Room for the cap, drawn once the frame is known.
                    ui.allocate_exact_size(vec2(inner, 4.0), Sense::hover());
                    ui.add_space(2.0);
                    add(ui);
                });
            })
            .response;
        let rect = response.rect;
        if p.look.gloss {
            let face = theme::face(rect, 6.0, fill, &p);
            ui.painter().set(slot, egui::Shape::Vec(face));
        }
        if let Some(halo) = halo {
            // The track's color glows down from its cap, both inside the frame's edge.
            let inner = rect.shrink(1.0);
            let cap = Rect::from_x_y_ranges(inner.x_range(), inner.top()..=rect.top() + 4.0);
            let from = cap.bottom();
            let band = |length: f32, strength: f32, color: Color32| {
                crate::gear::sheen_shape(
                    Rect::from_x_y_ranges(inner.x_range(), from..=from + length),
                    color.gamma_multiply(strength),
                    Color32::TRANSPARENT,
                )
            };
            let (near, mid, far) = if p.dark {
                (0.3, 0.16, 0.12)
            } else {
                (0.24, 0.12, 0.09)
            };
            let mut shapes = Vec::new();
            if selected {
                // Washed in the track's color from the top, as its header in the timeline.
                // Bright under the cap, gentler over the lists so that their buttons read.
                let length = rect.bottom() - 6.0 - from;
                let (body, head) = if p.dark { (0.2, 0.14) } else { (0.15, 0.1) };
                shapes.push(band(length, body, accent));
                shapes.push(band(70.0, head, accent));
            }
            shapes.extend([
                band(220.0, far, accent),
                band(48.0, mid, accent),
                band(8.0, near, accent),
                egui::Shape::rect_filled(
                    cap,
                    egui::CornerRadius {
                        nw: 5,
                        ne: 5,
                        sw: 0,
                        se: 0,
                    },
                    accent,
                ),
                // Lit along its upper edge, like the rack's modules.
                egui::Shape::rect_filled(
                    Rect::from_x_y_ranges(
                        cap.left() + 4.0..=cap.right() - 4.0,
                        cap.top()..=cap.top() + 1.0,
                    ),
                    0.0,
                    theme::mix(accent, Color32::WHITE, 0.4),
                ),
            ]);
            ui.painter().set(halo, egui::Shape::Vec(shapes));
        }
        response
    }

    /// Pads to the tallest top part of the last frame and remembers this one.
    pub(super) fn align_top(&mut self, ui: &mut Ui, top: f32) {
        let used = ui.cursor().top() - top;
        self.top_height = self.top_height.max(used);
        let pad = (self.top_height.max(self.top_last) - used).max(0.0);
        // add_space is ignored in this centered layout; the allocation adds the item spacing.
        let pad = pad - ui.spacing().item_spacing.y;
        if pad > 0.0 {
            ui.allocate_exact_size(vec2(1.0, pad), Sense::hover());
        }
    }

    /// [`Self::align_top`] for a narrow strip: with the other narrow ones only.
    fn align_narrow_top(&mut self, ui: &mut Ui, top: f32) {
        let used = ui.cursor().top() - top;
        self.top_height = self.top_height.max(used);
        self.narrow_top = self.narrow_top.max(used);
        let pad = (self.narrow_top.max(self.narrow_last) - used).max(0.0);
        let pad = pad - ui.spacing().item_spacing.y;
        if pad > 0.0 {
            ui.allocate_exact_size(vec2(1.0, pad), Sense::hover());
        }
    }

    pub(super) fn strip(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        track: &Track,
        depth: usize,
    ) {
        let id = track.id;
        let width = STRIP_WIDTH;
        let vca = track.kind == TrackKind::Vca;
        let mut levels = doc.track_level(id);
        let fader_height = self.fader_height;
        let sizes = self.sizes;
        let selected = doc.is_track_selected(id);
        // Clicks on the strip's background select the track, drags move it; its controls come
        // first.
        let background = egui::UiBuilder::new().sense(Sense::click_and_drag());
        let strip = ui.scope_builder(background, |ui| {
            Self::strip_frame(ui, width, color(track), selected, |ui| {
                let folder = track.kind == TrackKind::Bus;
                let top = ui.cursor().top();
                let channel = Channel::Track(id);
                if vca {
                    ui.add_space(4.0);
                    let members = project.tracks.iter().filter(|t| t.vca == Some(id)).count();
                    ui.label(RichText::new("VCA").strong().size(11.0));
                    ui.label(
                    RichText::new(trf!(
                        "Moves the level and mute of {members} track(s), keeping their balance.",
                        members = members
                    ))
                    .size(9.5)
                    .weak(),
                );
                    let selected: Vec<TrackId> = doc
                        .selected_tracks()
                        .iter()
                        .copied()
                        .filter(|&t| t != id)
                        .collect();
                    if ui
                        .add_enabled(
                            !selected.is_empty(),
                            egui::Button::new(tr("Assign selected")).small(),
                        )
                        .on_hover_text(tr("Make this VCA control the selected tracks"))
                        .clicked()
                    {
                        doc.history_mut().edit(tr("Assign VCA"), |p| {
                            for &t in &selected {
                                let _ = routing::set_vca(p, t, Some(id));
                            }
                        });
                    }
                    self.vca_members(ui, doc, project, id, width);
                } else {
                    // In the signal's order: input, channel strip, inserts, sends, output.
                    if sizes.input {
                        ui.add_space(3.0);
                        self.input_section(ui, doc, track);
                    }
                    if self.full_strips {
                        ui.add_space(3.0);
                        self.channel_section(ui, doc, channel, width);
                        self.inserts_title(ui, doc, channel, "FX / INSERTS", true);
                        section(ui, None, sizes.fx, ("inserts", id.0), |ui| {
                            self.inserts_section(
                                ui,
                                doc,
                                channel,
                                &track.inserts,
                                &track.name,
                                false,
                                Some(sizes.fx),
                            );
                        });
                        if let Some(height) = sizes.sends {
                            section(ui, Some(tr("SENDS")), height, ("sends", id.0), |ui| {
                                self.sends_section(ui, doc, project, track, Some(height));
                            });
                        }
                    }
                    ui.add_space(2.0);
                    self.routing_section(ui, doc, project, track, width - 4.0);
                    self.pan_control(ui, doc, track, width - 4.0, true);
                }
                self.align_top(ui, top);
                let shown_gain = doc
                    .automation_value(channel, &AutomationTarget::Gain)
                    .unwrap_or(track.gain_db)
                    + vca_offset(doc, track);
                let row_top = ui.cursor().top();
                let strip_right = ui.max_rect().right();
                ui.horizontal(|ui| {
                    self.gain_fader(ui, doc, track, shown_gain, fader_height, true);
                    // The switches stand in a column right of the meter.
                    if !vca {
                        widgets::meter(ui, &mut levels, fader_height);
                    }
                    if self.full_strips || vca {
                        // Centered in the room left of the strip.
                        let free = strip_right - ui.cursor().left() - 24.0;
                        ui.add_space((free / 2.0 - ui.spacing().item_spacing.x).max(0.0));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            self.track_switches(ui, doc, track, vec2(24.0, 20.0), true);
                        });
                    } else {
                        // A column as tall as the fader, whatever the track: the lists at
                        // the top, the switches two by two at the bottom, at the height they
                        // took last time.
                        let (column, _) =
                            ui.allocate_exact_size(vec2(51.0, fader_height), Sense::hover());
                        let key = egui::Id::unique(("switches-height", track.id.0));
                        let items: u8 = if track.kind == TrackKind::Audio { 5 } else { 3 };
                        let rows = ui
                            .ctx()
                            .data(|d| d.get_temp::<f32>(key))
                            .unwrap_or(f32::from(items.div_ceil(2)) * 21.0);
                        let lists = column.with_max_y(column.bottom() - rows - 6.0);
                        let down = egui::Layout::top_down(egui::Align::Min);
                        let centered = egui::Layout::top_down(egui::Align::Center);
                        let mut lists_ui =
                            ui.new_child(egui::UiBuilder::new().max_rect(lists).layout(centered));
                        self.list_buttons(&mut lists_ui, doc, track);
                        let switches = column.with_min_y(column.bottom() - rows);
                        let used = ui
                            .scope_builder(
                                egui::UiBuilder::new().max_rect(switches).layout(down),
                                |ui| {
                                    ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.set_max_width(51.0);
                                        self.track_switches(ui, doc, track, vec2(24.0, 18.0), true);
                                    });
                                },
                            )
                            .response
                            .rect
                            .height();
                        if (used - rows).abs() > 0.5 {
                            ui.ctx().data_mut(|d| d.insert_temp(key, used));
                            ui.ctx().request_repaint();
                        }
                    }
                });
                let bottom = ui.cursor().top();
                self.row_height = bottom - row_top;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let group = groups::group_of(project, id).map(|g| &project.groups[g]);
                    let master = track.vca.and_then(|v| project.track(v));
                    let others = if group.is_some() { 19.0 } else { 0.0 }
                        + if master.is_some() { 19.0 } else { 0.0 };
                    // The reading takes what the chips leave.
                    readout(ui, ui.available_width() - others, &db_label(shown_gain));
                    if let Some(v) = master {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(16.0, 18.0), Sense::click());
                        ui.painter().rect_filled(rect, 3.0, color(v));
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "V",
                            egui::FontId::proportional(10.0),
                            Color32::BLACK,
                        );
                        if response
                            .on_hover_text(trf!(
                                "Controlled by the VCA {name}. Click to select it",
                                name = v.name
                            ))
                            .clicked()
                        {
                            doc.select_track(v.id, crate::document::SelectMode::Only);
                        }
                    }
                    if let Some(g) = group {
                        let c = Color32::from_rgb(g.color[0], g.color[1], g.color[2]);
                        let c = if g.active { c } else { c.gamma_multiply(0.4) };
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(16.0, 18.0), Sense::click());
                        ui.painter().rect_filled(rect, 3.0, c);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            g.name.chars().next().unwrap_or('G').to_string(),
                            egui::FontId::proportional(10.0),
                            Color32::BLACK,
                        );
                        if response
                            .on_hover_text(trf!(
                                "Group {name}. Click to select its tracks",
                                name = g.name
                            ))
                            .clicked()
                        {
                            doc.set_track_selection(g.tracks.clone());
                        }
                    }
                });
                let name = format!("{}{}", "› ".repeat(depth), track.name);
                // Height down to the name plate, which the master strip lines up with.
                self.bottom_height = self.bottom_height.max(ui.cursor().top() - bottom);
                self.pad_bottom(ui, bottom);
                let icon = crate::track_icons::of(project, track);
                let kind = match track.kind {
                    TrackKind::Vca => Some("VCA"),
                    TrackKind::Bus if track.plugin_output.is_some() => Some(tr("OUT")),
                    TrackKind::Bus => Some(tr("BUS")),
                    TrackKind::Audio => None,
                };
                let tall = self.detached;
                let fold = routing::has_children(project, track.id);
                let drawn = name_plate(
                    ui,
                    width,
                    &name,
                    color(track),
                    (tall, kind),
                    Some(icon),
                    fold,
                );
                fold_arrow(ui, doc, project, track, &drawn);
                self.plate_editing(ui, doc, track, &drawn);
                let plate = drawn.response.on_hover_text(if vca {
                    tr("VCA. Click to select, drag to reorder, right-click for options")
                } else if track.plugin_output.is_some() {
                    tr(
                        "An output of an instrument. Click to select, drag to reorder, right-click \
                        for options",
                    )
                } else if folder {
                    tr("Bus. Click to select, drag to reorder, right-click for options")
                } else {
                    tr(
                        "Click to select (Ctrl adds, Shift extends), drag to reorder, right-click \
                     for options",
                    )
                });
                if plate.double_clicked() {
                    self.renaming = Some((id, track.name.clone()));
                } else if plate.clicked() {
                    let mode =
                        crate::document::SelectMode::from_modifiers(ui.input(|i| i.modifiers));
                    doc.select_track(id, mode);
                }
                #[cfg(test)]
                tests::seen(format!("plate {}", id.0), plate.rect);
                if plate.drag_started() {
                    self.start_track_drag(doc, id, selected);
                }
                plate.context_menu(|ui| self.track_menu(ui, doc, id));
            })
        });
        let frame = strip.inner;
        self.strips_bottom = self.strips_bottom.max(frame.rect.bottom());
        if track.kind.carries_audio() {
            let count = track.inserts.len();
            self.insert_drop_strip(ui, Channel::Track(id), count, strip.response.rect);
            // A send dropped anywhere else on the strip: last, copied (Alt: moved).
            if strip
                .response
                .dnd_hover_payload::<SendDrag>()
                .is_some_and(|d| d.from != id)
            {
                ui.painter().rect_stroke(
                    strip.response.rect,
                    6.0,
                    egui::Stroke::new(2.0, theme::current(ui).accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(drag) = strip.response.dnd_release_payload::<SendDrag>() {
                let alt = ui.input(|i| i.modifiers.alt);
                if let Err(e) = drop_send(doc, *drag, id, None, alt) {
                    self.error = Some(e);
                }
            }
        }
        #[cfg(test)]
        tests::seen(format!("strip {}", id.0), strip.response.rect);
        if strip.response.clicked() {
            let mode = crate::document::SelectMode::from_modifiers(ui.input(|i| i.modifiers));
            doc.select_track(id, mode);
            // Compact: a click folds the opened strip back.
            if self.compact {
                self.expanded = None;
            }
        }
        if strip.response.drag_started() {
            self.start_track_drag(doc, id, selected);
        }
        strip
            .response
            .context_menu(|ui| self.track_menu(ui, doc, id));
        self.drop_tracks(ui, doc, &frame, id);
        doc.set_track_level(id, levels);
    }

    /// A narrow strip of the compact mixer: pan, fader, meter, switches and the track's icon,
    /// its name upright above the fader. A click opens it full width.
    pub(super) fn narrow_strip(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        track: &Track,
    ) {
        let id = track.id;
        let width = NARROW_WIDTH;
        let vca = track.kind == TrackKind::Vca;
        let mut levels = doc.track_level(id);
        // Its top is shorter than the open strip's: the fader takes the difference.
        let taller = (self.top_last - self.narrow_last).max(0.0).round();
        let fader_height = self.fader_height + taller;
        let selected = doc.is_track_selected(id);
        let icon = crate::track_icons::of(project, track);
        let mut plate = None;
        let background = egui::UiBuilder::new().sense(Sense::click_and_drag());
        let strip = ui.scope_builder(background, |ui| {
            Self::strip_frame(ui, width, color(track), selected, |ui| {
                let top = ui.cursor().top();
                if !vca {
                    ui.add_space(2.0);
                    self.pan_control(ui, doc, track, width, false);
                }
                // The room above the fader shows the name, upright.
                let before = ui.cursor().top();
                ui.allocate_exact_size(vec2(width, NAME_ROOM), Sense::hover());
                self.align_narrow_top(ui, top);
                let room = Rect::from_min_max(
                    pos2(ui.max_rect().left(), before),
                    pos2(ui.max_rect().right(), ui.cursor().top()),
                );
                if room.height() > 30.0 {
                    upright_name(ui, room, &track.name);
                }
                #[cfg(test)]
                tests::seen(format!("room {}", id.0), room);
                let shown_gain = doc
                    .automation_value(Channel::Track(id), &AutomationTarget::Gain)
                    .unwrap_or(track.gain_db)
                    + vca_offset(doc, track);
                let row_top = ui.cursor().top();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.gain_fader(ui, doc, track, shown_gain, fader_height, false);
                    if !vca {
                        widgets::meter(ui, &mut levels, fader_height);
                    }
                });
                let bottom = ui.cursor().top();
                if taller == 0.0 {
                    self.row_height = bottom - row_top;
                }
                readout(ui, width, &db_label(shown_gain));
                ui.horizontal_wrapped(|ui| {
                    ui.set_max_width(width);
                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                    self.track_switches(ui, doc, track, vec2(22.0, 18.0), false);
                });
                self.bottom_height = self.bottom_height.max(ui.cursor().top() - bottom);
                self.pad_bottom(ui, bottom);
                let drawn = name_plate(
                    ui,
                    width,
                    "",
                    color(track),
                    (self.detached, None),
                    Some(icon),
                    false,
                );
                self.plate_editing(ui, doc, track, &drawn);
                plate = Some(drawn.response);
            })
        });
        let frame = strip.inner;
        self.strips_bottom = self.strips_bottom.max(frame.rect.bottom());
        if track.kind.carries_audio() {
            let count = track.inserts.len();
            self.insert_drop_strip(ui, Channel::Track(id), count, strip.response.rect);
        }
        #[cfg(test)]
        tests::seen(format!("narrow {}", id.0), strip.response.rect);
        let hint = trf!("{name}. Click to open the strip", name = track.name);
        let response = strip.response.on_hover_text(&hint);
        let plate = plate.map(|p| p.on_hover_text(&hint));
        let clicked = response.clicked() || plate.as_ref().is_some_and(Response::clicked);
        if clicked {
            let mode = crate::document::SelectMode::from_modifiers(ui.input(|i| i.modifiers));
            doc.select_track(id, mode);
            self.expanded = Some(id);
        }
        let dragged = response.drag_started() || plate.as_ref().is_some_and(Response::drag_started);
        if dragged {
            self.start_track_drag(doc, id, selected);
        }
        response.context_menu(|ui| self.track_menu(ui, doc, id));
        if let Some(plate) = &plate {
            plate.context_menu(|ui| self.track_menu(ui, doc, id));
        }
        self.drop_tracks(ui, doc, &frame, id);
        doc.set_track_level(id, levels);
    }

    /// On a strip's plate, as in the timeline: a click on the icon chooses it, and the name
    /// double-clicked is typed in place (Enter keeps it, Escape leaves it).
    fn plate_editing(&mut self, ui: &mut Ui, doc: &mut Document, track: &Track, plate: &Plate) {
        let id = track.id;
        if let Some(rect) = plate.icon {
            let icon = ui
                .interact(
                    rect,
                    ui.scope_id().with(("plate-icon", id.0)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr("Click to choose the icon"));
            egui::Popup::menu(&icon)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    if crate::track_icons::picker(ui, doc, id) {
                        ui.close();
                    }
                });
        }
        let Some((_, text)) = self.renaming.as_mut().filter(|(t, _)| *t == id) else {
            return;
        };
        let edit_id = ui.scope_id().with(("plate-rename", id.0));
        let response = ui.put(
            plate.name.shrink2(vec2(0.0, 2.0)),
            egui::TextEdit::singleline(text)
                .id(edit_id)
                .font(theme::strong(12.0))
                .align(egui::Align2::CENTER_CENTER)
                .margin(vec2(2.0, 1.0)),
        );
        if !response.has_focus() && !response.lost_focus() {
            response.request_focus();
            // The whole name selected, to type a new one.
            let mut state = egui::TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(text.chars().count()),
                )));
            state.store(ui.ctx(), edit_id);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.renaming = None;
        } else if response.lost_focus() {
            let name = text.trim().to_owned();
            self.renaming = None;
            if !name.is_empty() && name != track.name {
                doc.history_mut().edit(tr("Rename track"), |p| {
                    if let Some(t) = p.track_mut(id) {
                        t.name = name;
                    }
                });
            }
        }
    }

    /// Pads to the tallest part under the fader rows of the last frame, so the name plates
    /// line up.
    fn pad_bottom(&mut self, ui: &mut Ui, bottom: f32) {
        let used = ui.cursor().top() - bottom;
        let pad = self.bottom_last - used - ui.spacing().item_spacing.y;
        if pad > 0.5 {
            // add_space is ignored in this centered layout.
            ui.allocate_exact_size(vec2(1.0, pad), Sense::hover());
        }
    }

    /// A track's pan, automated, grouped and MIDI-learnable.
    fn pan_control(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        track: &Track,
        width: f32,
        labelled: bool,
    ) {
        let id = track.id;
        let channel = Channel::Track(id);
        let shown = doc
            .automation_value(channel, &AutomationTarget::Pan)
            .unwrap_or(track.pan);
        // The wheel only on a selected track: passing over the mixer must not move it.
        let wheel = doc.is_track_selected(id);
        // As the effects' knobs: centered, its value under it when there is room.
        let size = if labelled { PAN_KNOB } else { PAN_KNOB_NARROW };
        let row =
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let knob = widgets::pan_knob(ui, shown, size, wheel);
                if labelled {
                    // Only off the center; the line stays, so that the strips keep in line.
                    let pan = knob.0.unwrap_or(shown);
                    let centered = (pan * 100.0).round() == 0.0;
                    let text = if centered {
                        " ".to_owned()
                    } else {
                        pan_label(pan)
                    };
                    ui.label(
                        RichText::new(text)
                            .size(10.5)
                            .color(theme::current(ui).accent),
                    );
                }
                knob
            });
        let (changed, response) = row.inner;
        let pan = changed.unwrap_or(shown);
        let response = response.on_hover_text(trf!(
            "Pan {pan}. Drag up or right (Shift for fine steps), wheel on a selected \
             track; double-click to center",
            pan = pan_label(pan)
        ));
        let name = track.name.clone();
        let alone = clutch(ui);
        // The other selected tracks follow, by as much (the clutch key moves this one alone).
        let also = if alone {
            Vec::new()
        } else {
            selection_with(doc, id)
        };
        automated_control(
            doc,
            channel,
            &AutomationTarget::Pan,
            (pan != shown).then_some(pan),
            &response,
            |doc, pan| {
                doc.history_mut().edit_merged(
                    &trf!("Pan {name}", name = name),
                    &format!("pan:{}", id.0),
                    |p| groups::maybe_alone(p, alone, |p| groups::set_pan_with(p, id, pan, &also)),
                );
            },
        );
        learn_menu(&response, doc, channel, &AutomationTarget::Pan, (-1.0, 1.0));
    }

    /// A track's fader, automated, grouped and MIDI-learnable.
    fn gain_fader(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        track: &Track,
        shown_gain: f32,
        height: f32,
        scale: bool,
    ) {
        let id = track.id;
        let channel = Channel::Track(id);
        // Under a VCA, the fader stands at the level heard and moves with the VCA's.
        let offset = vca_offset(doc, track);
        // The wheel only on a selected track: passing over the mixer must not move it.
        let wheel = doc.is_track_selected(id);
        let (changed, response) = widgets::fader(ui, shown_gain, height, scale, wheel);
        let changed = changed.map(|db| db - offset);
        let response = if offset != 0.0 {
            response.on_hover_text(trf!(
                "{own} dB of its own, {vca} dB from its VCA",
                own = format!("{:+.1}", shown_gain - offset),
                vca = format!("{offset:+.1}")
            ))
        } else {
            response
        };
        let name = track.name.clone();
        let alone = clutch(ui);
        let also = if alone {
            Vec::new()
        } else {
            selection_with(doc, id)
        };
        automated_control(
            doc,
            channel,
            &AutomationTarget::Gain,
            changed,
            &response,
            |doc, db| {
                doc.history_mut().edit_merged(
                    &trf!("Gain {name}", name = name),
                    &format!("gain:{}", id.0),
                    |p| groups::maybe_alone(p, alone, |p| groups::set_gain_with(p, id, db, &also)),
                );
            },
        );
        learn_menu(
            &response,
            doc,
            channel,
            &AutomationTarget::Gain,
            (FADER_MIN_DB, FADER_MAX_DB),
        );
    }

    /// Mute, solo, and for audio tracks arm and input monitoring, in the layout of `ui`; then
    /// the automation mode when `mode`.
    fn track_switches(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        track: &Track,
        size: egui::Vec2,
        mode: bool,
    ) {
        let id = track.id;
        let channel = Channel::Track(id);
        let plays = track.kind == TrackKind::Audio;
        let monitored = plays && !doc.is_instrument_track(id);
        // Flat, as in the track headers.
        let toggle = |ui: &mut Ui, text: &str, on: bool, color: Color32, hint: &str| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            theme::flat_toggle(ui, rect, &response, text, on, color);
            response.on_hover_text(hint).clicked()
        };
        let auto_mute = doc.automation_value(channel, &AutomationTarget::Mute);
        let shown_mute = track.mute || auto_mute.is_some_and(|v| v >= 0.5);
        if toggle(ui, "M", shown_mute, theme::MUTE, tr("Mute")) {
            let mute = !shown_mute;
            if doc.automation_gesture(
                channel,
                &AutomationTarget::Mute,
                Some(f32::from(u8::from(mute))),
            ) {
                // Switches keep writing until playback stops; in Read they only flip once.
                if !(doc.automation_mode(channel).writes() && doc.player().engine().playing()) {
                    doc.automation_gesture(channel, &AutomationTarget::Mute, None);
                }
            } else {
                let alone = clutch(ui);
                doc.history_mut()
                    .edit(&trf!("Mute {name}", name = track.name), |p| {
                        groups::maybe_alone(p, alone, |p| {
                            groups::set_switch(p, id, Link::Mute, mute)
                        })
                    });
            }
        }
        if toggle(ui, "S", track.solo, theme::SOLO, tr("Solo")) {
            let solo = !track.solo;
            let alone = clutch(ui);
            doc.history_mut()
                .edit(&trf!("Solo {name}", name = track.name), |p| {
                    groups::maybe_alone(p, alone, |p| groups::set_switch(p, id, Link::Solo, solo))
                });
        }
        let arm = plays.then(|| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            theme::flat_arm(ui, rect, &response, track.armed);
            response.on_hover_text(tr("Record arm")).clicked()
        });
        if arm == Some(true) {
            let armed = !track.armed;
            let alone = clutch(ui);
            doc.history_mut().modify_unrecorded(|p| {
                groups::maybe_alone(p, alone, |p| groups::set_switch(p, id, Link::Arm, armed))
            });
        }
        if monitored {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            monitor_toggle(ui, rect, doc, track, true);
        }
        if mode {
            mode_selector(ui, doc, Channel::Track(track.id), size);
        }
    }

    /// A track's right-click menu; its commands go to the application.
    pub(super) fn track_menu(&mut self, ui: &mut Ui, doc: &mut Document, id: TrackId) {
        for request in crate::track_menu::show(ui, doc, id) {
            match request {
                crate::track_menu::Request::Action(a) => self.requests.push(a),
                crate::track_menu::Request::Export(t) => self.stem_request = Some(t),
            }
        }
    }

    /// Drags a track, with the others selected along with it.
    fn start_track_drag(&mut self, doc: &Document, id: TrackId, selected: bool) {
        let dragged = if selected {
            doc.selected_tracks().to_vec()
        } else {
            vec![id]
        };
        // Our own drag state: egui's drag and drop is cleared by the other windows' frames when
        // the mixer is detached.
        self.dragging = Some(dragged);
    }

    /// The names of the dragged tracks under the pointer.
    pub(super) fn track_drag_ghost(&self, ui: &Ui, project: &Project) {
        let Some(dragged) = &self.dragging else {
            return;
        };
        let Some(pos) = ui.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        let names: Vec<&str> = dragged
            .iter()
            .filter_map(|id| project.track(*id))
            .map(|t| t.name.as_str())
            .collect();
        let text = match names.as_slice() {
            [] => return,
            [one] => (*one).to_owned(),
            [first, rest @ ..] => trf!("{name} and {n} more", name = first, n = rest.len()),
        };
        let p = theme::current(ui);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("track-drag"),
        ));
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), p.text);
        let rect = Rect::from_min_size(pos + vec2(14.0, 6.0), galley.size() + vec2(10.0, 4.0));
        painter.rect_filled(rect, 3.0, p.surface);
        painter.rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
        painter.galley(rect.min + vec2(5.0, 2.0), galley, p.text);
        ui.ctx().request_repaint();
    }

    /// Tracks dropped on a strip move before or after it, from the side of the pointer.
    fn drop_tracks(&mut self, ui: &mut Ui, doc: &mut Document, frame: &Response, target: TrackId) {
        let Some(dragged) = &self.dragging else {
            return;
        };
        let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        if !frame.rect.contains(pointer) {
            return;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let after = pointer.x > frame.rect.center().x;
        let x = if after {
            frame.rect.right() + 2.0
        } else {
            frame.rect.left() - 2.0
        };
        ui.painter().line_segment(
            [pos2(x, frame.rect.top()), pos2(x, frame.rect.bottom())],
            egui::Stroke::new(3.0, theme::current(ui).accent),
        );
        if ui.input(|i| i.pointer.any_released()) && !dragged.contains(&target) {
            let dragged = dragged.clone();
            doc.history_mut().edit(tr("Move tracks"), |p| {
                routing::move_tracks(p, &dragged, target, after)
            });
            self.dragging = None;
        }
    }

    /// The audio input to record, MIDI for an instrument, or the tracks a bus receives.
    fn input_choice(&mut self, ui: &mut Ui, doc: &mut Document, track: &Track, width: f32) {
        let id = track.id;
        if let Some((source, name)) = doc.plugin_output_name(track) {
            let instrument = doc.project().track(source).map_or("", |t| t.name.as_str());
            let hint = trf!(
                "Plays the output {name} of {track}. Click to select its track",
                name = name,
                track = instrument
            );
            let button = egui::Button::new(name).wrap_mode(egui::TextWrapMode::Truncate);
            if ui
                .add_sized([width, 18.0], button)
                .on_hover_text(hint)
                .clicked()
            {
                doc.set_track_selection(vec![source]);
            }
        } else if track.kind == TrackKind::Bus {
            let routed: Vec<TrackId> = doc
                .project()
                .tracks
                .iter()
                .filter(|t| t.parent == Some(id))
                .map(|t| t.id)
                .collect();
            let text = trf!("{count} track(s)", count = routed.len());
            let button = egui::Button::new(text).wrap_mode(egui::TextWrapMode::Truncate);
            if ui
                .add_sized([width, 18.0], button)
                .on_hover_text(tr("The tracks routed to this bus. Click to select them"))
                .clicked()
            {
                doc.set_track_selection(routed);
            }
        } else if doc.is_instrument_track(id) {
            // An instrument plays MIDI: no audio input to choose.
            ui.add_sized(
                [width, 18.0],
                egui::Label::new(RichText::new(tr("MIDI")).weak()),
            )
            .on_hover_text(tr(
                "Plays the MIDI it receives while armed: keyboards and controllers, its \
                 instrument's own keyboard or pads",
            ));
        } else {
            let label = input_label(track.input, track.stereo);
            egui::ComboBox::from_id_salt(("mixer-input", id.0))
                .width(width)
                .truncate()
                .selected_text(label)
                .show_ui(ui, |ui| input_choices(ui, doc, track));
        }
    }

    /// The input, its gain and its polarity on one row, as tall whatever the input is.
    fn input_section(&mut self, ui: &mut Ui, doc: &mut Document, track: &Track) {
        let id = track.id;
        ui.horizontal(|ui| {
            ui.set_height(20.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = 18.0;
            ui.spacing_mut().button_padding = vec2(3.0, 1.0);
            ui.style_mut().override_font_id = Some(egui::FontId::proportional(10.5));
            // The input takes what the gain and the polarity leave.
            let input = (ui.available_width() - 28.0 - 16.0 - 2.0 * 2.0).max(30.0);
            self.input_choice(ui, doc, track, input);
            let mut trim = track.trim_db;
            let response = ui
                .add_sized(
                    [28.0, 18.0],
                    egui::DragValue::new(&mut trim)
                        .range(-24.0..=24.0)
                        .speed(0.1)
                        .custom_formatter(|v, _| format!("{v:+.1}")),
                )
                .on_hover_text(tr("Input gain, before the inserts"));
            if response.changed() {
                doc.history_mut()
                    .edit_merged(tr("Trim"), &format!("trim:{}", id.0), |p| {
                        if let Some(t) = p.track_mut(id) {
                            t.trim_db = trim;
                        }
                    });
            }
            end_gesture(doc.history_mut(), &response);
            let invert = track.invert;
            if ui
                .add_sized([16.0, 18.0], egui::Button::selectable(invert, "Ø"))
                .on_hover_text(tr("Invert polarity"))
                .clicked()
            {
                let alone = clutch(ui);
                doc.history_mut().edit(tr("Polarity"), |p| {
                    groups::maybe_alone(p, alone, |p| {
                        groups::set_switch(p, id, Link::Polarity, !invert)
                    })
                });
            }
        });
    }

    /// The output button: where the sound goes, colored like the bus it goes to.
    fn routing_section(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        track: &Track,
        width: f32,
    ) {
        let bus = track
            .parent
            .and_then(|p| project.track(p))
            .filter(|_| track.master_send);
        let label = output_label(project, track);
        // OUT at the left as on a console, the destination in the middle, a menu mark at the right.
        let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
        let p = theme::current(ui);
        let base = bus.map_or(p.surface, |b| theme::mix(p.panel, color(b), 0.35));
        let fill = if response.hovered() {
            theme::mix(base, p.hover, 0.6)
        } else {
            base
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, fill);
        let out = painter.text(
            pos2(rect.left() + 5.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            tr("OUT"),
            egui::FontId::proportional(8.0),
            p.weak,
        );
        painter.text(
            pos2(rect.right() - 5.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "▾",
            egui::FontId::proportional(9.0),
            p.weak,
        );
        let room = Rect::from_x_y_ranges(out.right() + 3.0..=rect.right() - 14.0, rect.y_range());
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.clone(),
            egui::FontId::proportional(10.5),
            p.text,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.width());
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(
            pos2(
                room.center().x - galley.size().x / 2.0,
                room.center().y - galley.size().y / 2.0,
            ),
            galley,
            p.text,
        );
        let response = response.on_hover_text(trf!("Output: {label}", label = label));
        // Routing changes apply to every selected track when this one is part of the selection.
        let tracks = audio_selection_with(doc, project, track.id);
        egui::Popup::menu(&response).show(|ui| {
            if let Err(e) = output_menu(ui, doc, project, &tracks) {
                self.error = Some(e);
            }
        });
    }

    /// The buttons beside a docked strip's fader, in the signal's order: the channel strip,
    /// the effects, then the sends; each list opens in a popover.
    fn list_buttons(&mut self, ui: &mut Ui, doc: &mut Document, track: &Track) {
        let channel = Channel::Track(track.id);
        let size = vec2(42.0, 18.0);
        let fx = track
            .inserts
            .iter()
            .filter(|i| i.effect != routing::STRIP)
            .count();
        let project = doc.project().clone();
        self.strip_button(ui, doc, channel, size);
        self.list_button(ui, doc, &project, (channel, List::Inserts), fx, size);
        self.list_button(
            ui,
            doc,
            &project,
            (channel, List::Sends),
            track.sends.len(),
            size,
        );
    }

    /// The button of the channel strip, lit when one of its modules is on; opens it.
    pub(super) fn strip_button(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        channel: Channel,
        size: egui::Vec2,
    ) {
        let p = theme::current(ui);
        let on = strip_modules(doc.project(), channel)
            .iter()
            .any(|&(_, on)| on);
        let mut button = egui::Button::new("").min_size(size);
        if on {
            button = button.fill(p.accent.gamma_multiply(0.35));
        }
        let response = ui.add(button);
        // A small EQ curve: the strip.
        let r = response.rect.shrink2(vec2(8.0, 5.0));
        let points: Vec<egui::Pos2> = (0..=12)
            .map(|i| {
                let t = i as f32 / 12.0;
                let bump = (-(t - 0.6).powi(2) / 0.02).exp() * 0.8 - (1.0 - t).powi(6) * 0.9;
                pos2(
                    r.left() + r.width() * t,
                    r.center().y - bump * r.height() * 0.5,
                )
            })
            .collect();
        ui.painter().add(egui::Shape::line(
            points,
            egui::Stroke::new(1.5, if on { p.text } else { p.weak }),
        ));
        // The console's color along the bottom of the button.
        let console = crate::console_ui::of_channel(doc, channel);
        if console.colors() && !doc.project().console_off {
            let r = response.rect.shrink2(vec2(6.0, 3.0));
            ui.painter().line_segment(
                [r.left_bottom(), r.right_bottom()],
                egui::Stroke::new(2.0, crate::console_ui::color(console.model)),
            );
        }
        let response = response.on_hover_text(tr(
            "Channel strip: filters, gate, compressor, EQ and drive, ahead of the inserts. Click \
             to open, right-click for the console",
        ));
        if response.clicked() {
            self.open_strip(doc, channel);
        }
        egui::Popup::context_menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| match channel {
                Channel::Track(t) => crate::console_ui::track_menu(ui, doc, t),
                Channel::Master => crate::console_ui::console_menu(ui, doc),
                Channel::Clip(_) => {}
            });
    }

    /// A button of a docked strip opening one of its lists in a popover, kept open while the
    /// pointer works in it.
    pub(super) fn list_button(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        (channel, list): (Channel, List),
        count: usize,
        size: egui::Vec2,
    ) {
        let p = theme::current(ui);
        let (label, hint) = match list {
            List::Inserts => (
                tr("FX"),
                trf!("Effects: {count}. Click to open the list", count = count),
            ),
            List::Sends => (
                tr("Sends"),
                trf!("Sends: {count}. Click to open the list", count = count),
            ),
            List::Monitor => (
                tr("Mon"),
                trf!(
                    "Monitoring effects (not exported): {count}. Click to open the list",
                    count = count
                ),
            ),
        };
        let font = if size.y < 20.0 { 9.0 } else { 10.0 };
        let text = if count > 0 {
            RichText::new(format!("{label} {count}"))
                .size(font)
                .strong()
        } else {
            RichText::new(label).size(font).color(p.weak)
        };
        // Narrow margins, so that "Sends 2" holds on one line.
        let mut button = egui::Button::new(text).min_size(size);
        if count > 0 {
            button = button.fill(p.accent.gamma_multiply(0.35));
        }
        let padding = ui.spacing().button_padding;
        ui.spacing_mut().button_padding.x = 2.0;
        let response = ui.add(button);
        ui.spacing_mut().button_padding = padding;
        let response = response.on_hover_text(hint);
        #[cfg(test)]
        tests::seen(format!("list {list:?} {channel:?}"), response.rect);
        if response.clicked() {
            menus::forget_list_menu(ui.ctx());
        }
        // A click in a slot's menu, over the list, leaves the list open.
        let behavior = if menus::list_menu_open(ui.ctx()) {
            egui::PopupCloseBehavior::IgnoreClicks
        } else {
            egui::PopupCloseBehavior::CloseOnClickOutside
        };
        let popover = egui::Popup::from_toggle_button_response(&response)
            .close_behavior(behavior)
            .width(if list == List::Sends { 300.0 } else { 280.0 });
        let open = popover.is_open();
        if open {
            ui.painter().rect_stroke(
                response.rect,
                4.0,
                egui::Stroke::new(1.5, p.accent),
                egui::StrokeKind::Inside,
            );
        }
        popover.show(|ui| {
            self.list_header(ui, doc, project, channel, list);
            ui.add_space(6.0);
            match (list, channel) {
                (List::Sends, Channel::Track(t)) => {
                    if let Some(track) = project.track(t) {
                        self.sends_section(ui, doc, project, track, None);
                    }
                }
                (List::Sends, Channel::Master | Channel::Clip(_)) => {}
                (List::Inserts | List::Monitor, _) => {
                    let inserts = routing::inserts(project, channel);
                    let owner = owner_name(project, channel);
                    self.fx_target = None;
                    self.fx_fallback = None;
                    let monitor = list == List::Monitor;
                    self.inserts_section(ui, doc, channel, inserts, owner, monitor, None);
                    self.drop_insert(ui, doc);
                }
            }
        });
    }

    /// The head of a list popover: the owner's color and name, what the list holds and, for
    /// the effects, their bypass buttons.
    fn list_header(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        channel: Channel,
        list: List,
    ) {
        let p = theme::current(ui);
        let (name, color) = match channel {
            Channel::Master => (tr("Master"), Color32::from_gray(200)),
            Channel::Clip(c) => (
                audiostrada_core::edit::clip(project, c).map_or("?", |c| c.name.as_str()),
                Color32::from_gray(200),
            ),
            Channel::Track(t) => project.track(t).map_or(("?", Color32::GRAY), |t| {
                (
                    t.name.as_str(),
                    Color32::from_rgb(t.color[0], t.color[1], t.color[2]),
                )
            }),
        };
        let summary = match list {
            List::Sends => {
                let count = match channel {
                    Channel::Track(t) => project.track(t).map_or(0, |t| t.sends.len()),
                    Channel::Master | Channel::Clip(_) => 0,
                };
                trf!("Sends: {count}", count = count)
            }
            List::Inserts | List::Monitor => {
                let monitor = list == List::Monitor;
                let shown: Vec<_> = routing::inserts(project, channel)
                    .iter()
                    .filter(|i| i.monitor == monitor && i.effect != routing::STRIP)
                    .collect();
                let bypassed = shown.iter().filter(|i| i.bypass).count();
                if bypassed > 0 {
                    trf!(
                        "Effects: {count}, bypassed: {bypassed}",
                        count = shown.len(),
                        bypassed = bypassed
                    )
                } else {
                    trf!("Effects: {count}", count = shown.len())
                }
            }
        };
        let frame = egui::Frame::new()
            .fill(color.gamma_multiply(0.16))
            .corner_radius(6.0)
            .inner_margin(egui::Margin {
                left: 12,
                right: 6,
                top: 6,
                bottom: 6,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(
                            egui::Label::new(RichText::new(name).size(14.0).strong().color(p.text))
                                .truncate(),
                        );
                        ui.label(RichText::new(summary).size(10.0).color(p.weak));
                    });
                    if list == List::Inserts {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.fx_toggles(ui, doc, channel, false);
                        });
                    }
                });
            });
        let rect = frame.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, vec2(4.0, rect.height())),
            egui::CornerRadius {
                nw: 6,
                sw: 6,
                ..Default::default()
            },
            color,
        );
    }
}
