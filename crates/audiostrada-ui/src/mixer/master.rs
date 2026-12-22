//! The master's strip: its fader, loudness readings and buttons.

use super::*;

/// The master's color: a selected strip's, darker by a quarter; its name and icon are in the
/// color that reads on it.
pub(super) fn master_color(ui: &Ui) -> Color32 {
    let p = theme::current(ui);
    let tint = match (p.look.face, p.dark) {
        (Some(face), _) => theme::mix(face, p.accent, 0.2),
        (None, true) => theme::mix(p.surface, p.accent, 0.22),
        (None, false) => theme::mix(p.surface, p.accent, 0.18),
    };
    theme::mix(tint, Color32::BLACK, 0.25)
}

/// A button of the master's column: plain at rest, filled with its color when on.
fn master_button(ui: &mut Ui, size: egui::Vec2, text: &str, on: bool, color: Color32) -> Response {
    let p = theme::current(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let (fill, ink) = if on {
        (color, theme::text_on(color))
    } else if response.hovered() {
        (p.hover, p.text)
    } else {
        (p.surface, p.text)
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let edge = if on { color } else { p.border };
    ui.painter().rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_uppercase(), theme::strong(9.5), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 4.0);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl MixerView {
    pub(super) fn master_strip(&mut self, ui: &mut Ui, doc: &mut Document, project: &Project) {
        let mut levels = doc.master_level();
        let sizes = self.sizes;
        let fader_height = self.fader_height;
        let width = STRIP_WIDTH + 24.0;
        // Compact, the master stays short so the narrow faders get the height.
        let full = self.full_strips && !self.compact;
        let selected = doc.is_master_selected();
        let mut plate_clicked = false;
        // A click on its background or its plate selects it, its controls come first.
        let background = egui::UiBuilder::new().sense(Sense::click());
        let strip = ui.scope_builder(background, |ui| {
            Self::strip_frame(ui, width, master_color(ui), selected, |ui| {
                let top = ui.cursor().top();
                if full {
                    ui.add_space(3.0);
                    self.channel_section(ui, doc, Channel::Master, width);
                    self.inserts_title(ui, doc, Channel::Master, "FX / INSERTS", true);
                    section(ui, None, sizes.fx, "master-inserts", |ui| {
                        self.inserts_section(
                            ui,
                            doc,
                            Channel::Master,
                            &project.master.inserts,
                            tr("Master"),
                            false,
                            Some(sizes.fx),
                        );
                    });
                    let monitor = sizes.sends.unwrap_or(24.0);
                    self.inserts_title(
                        ui,
                        doc,
                        Channel::Master,
                        tr("MONITOR (NOT EXPORTED)"),
                        false,
                    );
                    section(ui, None, monitor, "monitor-inserts", |ui| {
                        self.inserts_section(
                            ui,
                            doc,
                            Channel::Master,
                            &project.master.inserts,
                            tr("Monitor"),
                            true,
                            Some(monitor),
                        );
                    });
                } else {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        self.strip_button(ui, doc, Channel::Master, vec2(54.0, 22.0));
                    });
                    ui.horizontal(|ui| {
                        let inserts = &project.master.inserts;
                        let monitor = inserts.iter().filter(|i| i.monitor).count();
                        let fx = inserts
                            .iter()
                            .filter(|i| !i.monitor && i.effect != routing::STRIP)
                            .count();
                        let size = vec2(50.0, 18.0);
                        let master = (Channel::Master, List::Inserts);
                        self.list_button(ui, doc, project, master, fx, size);
                        let master = (Channel::Master, List::Monitor);
                        self.list_button(ui, doc, project, master, monitor, size);
                    });
                }
                self.align_top(ui, top);
                let row_top = ui.cursor().top();
                ui.horizontal(|ui| {
                    ui.set_max_height(fader_height);
                    let shown = doc
                        .automation_value(Channel::Master, &AutomationTarget::Gain)
                        .unwrap_or(project.master.gain_db);
                    let wheel = doc.is_master_selected();
                    let (changed, response) = widgets::fader(ui, shown, fader_height, true, wheel);
                    automated_control(
                        doc,
                        Channel::Master,
                        &AutomationTarget::Gain,
                        changed,
                        &response,
                        |doc, db| {
                            doc.history_mut()
                                .edit_merged(tr("Master gain"), "gain:master", |p| {
                                    p.master.gain_db = db
                                });
                        },
                    );
                    learn_menu(
                        &response,
                        doc,
                        Channel::Master,
                        &AutomationTarget::Gain,
                        (FADER_MIN_DB, FADER_MAX_DB),
                    );
                    widgets::meter(ui, &mut levels, fader_height);
                    // As the tracks' switch column: mute and the automation mode at the top, the
                    // readings, then the listening switches, Reset and REF at the bottom.
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let top = ui.cursor().top();
                        let width = ui.available_width().clamp(44.0, 60.0);
                        self.master_mute(ui, doc, vec2(width, 20.0));
                        mode_selector(ui, doc, Channel::Master, vec2(width, 20.0));
                        let buttons = 3.0 * MASTER_BUTTON + 2.0 * 3.0;
                        let used = ui.cursor().top() - top;
                        // Low, the readings leave the room to the switches.
                        if self.full_strips {
                            self.loudness(ui, doc, fader_height - used - buttons, width);
                        }
                        let left = fader_height - (ui.cursor().top() - top) - buttons;
                        if left > 0.0 {
                            ui.add_space(left);
                        }
                        self.loudness_buttons(ui, doc, width);
                    });
                });
                // As tall as the tracks' fader row.
                // The allocation adds the item spacing: a gap smaller than it gets no spacer.
                let short =
                    self.row_height - (ui.cursor().top() - row_top) - ui.spacing().item_spacing.y;
                if short > 0.5 {
                    ui.allocate_exact_size(vec2(1.0, short), Sense::hover());
                }
                let bottom = ui.cursor().top();
                readout(
                    ui,
                    64.0,
                    &db_label(
                        doc.automation_value(Channel::Master, &AutomationTarget::Gain)
                            .unwrap_or(project.master.gain_db),
                    ),
                );
                // Same height as the track strips' buttons, so the name plates line up.
                let used = ui.cursor().top() - bottom;
                let pad = (self.bottom_height - used - ui.spacing().item_spacing.y).max(0.0);
                if pad > 0.0 {
                    // add_space is ignored in this centered layout.
                    ui.allocate_exact_size(vec2(1.0, pad), Sense::hover());
                }
                let plate = name_plate(
                    ui,
                    width,
                    "Master",
                    master_color(ui),
                    (self.detached, None),
                    Some(crate::track_icons::TrackIcon::Bus),
                    false,
                );
                plate
                    .response
                    .context_menu(|ui| master_side(ui, self.master_left, &mut self.requests));
                plate_clicked = plate
                    .response
                    .on_hover_text(tr(
                        "Click to select the master: the rack and the Inspector show it",
                    ))
                    .clicked();
            })
        });
        if plate_clicked || strip.response.clicked() {
            doc.select_master();
        }
        strip
            .response
            .context_menu(|ui| master_side(ui, self.master_left, &mut self.requests));
        let frame = strip.inner;
        self.strips_bottom = self.strips_bottom.max(frame.rect.bottom());
        doc.set_master_level(levels);
    }

    /// The master's mute, which only the speakers hear.
    fn master_mute(&mut self, ui: &mut Ui, doc: &mut Document, size: egui::Vec2) {
        let (mute, dim, mono) = doc.player().control_room();
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        theme::flat_toggle(ui, rect, &response, "M", mute, theme::MUTE);
        if response
            .on_hover_text(tr(
                "Mute the speakers: what is heard only, never the export",
            ))
            .clicked()
        {
            doc.player_mut().set_control_room((!mute, dim, mono));
        }
    }

    /// The loudness of the mix and its highest peak since Reset, as many as `height` holds.
    pub(super) fn loudness(&mut self, ui: &mut Ui, doc: &mut Document, height: f32, width: f32) {
        let p = theme::current(ui);
        let loudness = doc.player().loudness();
        let value = |v: Option<f64>| match v {
            Some(v) if v.is_finite() => format!("{v:.1}"),
            _ => "--".to_owned(),
        };
        let peak = gain_to_db(loudness.peak());
        let readings = [
            (
                value(loudness.integrated()),
                tr("LUFS"),
                p.text,
                tr(
                    "Loudness of the mix since Reset (integrated). Streaming platforms bring songs \
                     to about -14 LUFS",
                ),
            ),
            (
                value(Some(f64::from(peak))),
                tr("PEAK"),
                if peak > -1.0 { ERROR } else { p.text },
                tr(
                    "Highest sample since Reset, in dB. Over -1 dB (in red) it may clip once \
                     encoded",
                ),
            ),
        ];
        const READING: f32 = 32.0;
        const RESET: f32 = 16.0;
        let shown = (((height - RESET) / READING).max(0.0) as usize).min(readings.len());
        for (value, unit, color, hint) in readings.into_iter().take(shown) {
            let (rect, response) =
                ui.allocate_exact_size(vec2(width, READING - 3.0), Sense::hover());
            let painter = ui.painter();
            painter.text(
                pos2(rect.center().x, rect.top() + 1.0),
                egui::Align2::CENTER_TOP,
                value,
                egui::FontId::monospace(13.0),
                color,
            );
            painter.text(
                pos2(rect.center().x, rect.bottom()),
                egui::Align2::CENTER_BOTTOM,
                unit,
                theme::strong(8.5),
                p.weak,
            );
            response.on_hover_text(hint);
        }
        // Discreet, under what it resets.
        if height >= RESET {
            let link = ui.add_sized(
                [width, RESET - 3.0],
                egui::Label::new(RichText::new(tr("Reset")).size(9.0).color(p.weak))
                    .sense(Sense::click()),
            );
            let link = link
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr("Restart the loudness measurement"));
            if link.hovered() {
                let r = link.rect;
                ui.painter().hline(
                    r.center().x - 16.0..=r.center().x + 16.0,
                    r.bottom() - 1.0,
                    egui::Stroke::new(1.0, p.weak),
                );
            }
            if link.clicked() {
                doc.player_mut().loudness_mut().reset();
            }
        }
    }

    /// Dim and Mono, which only the speakers hear, then the reference track switch, one per row
    /// under the master's readings.
    fn loudness_buttons(&mut self, ui: &mut Ui, doc: &mut Document, width: f32) {
        let p = theme::current(ui);
        let (mute, mut dim, mut mono) = doc.player().control_room();
        let before = (dim, mono);
        let size = vec2(width, MASTER_BUTTON);
        if master_button(ui, size, tr("Dim"), dim, theme::SOLO)
            .on_hover_text(tr(
                "Lower what is heard by 20 dB, to talk or answer the phone; never the export",
            ))
            .clicked()
        {
            dim = !dim;
        }
        if master_button(ui, size, tr("Mono"), mono, theme::MUTE)
            .on_hover_text(tr(
                "Hear left and right summed, to check the mix in mono; never the export",
            ))
            .clicked()
        {
            mono = !mono;
        }
        if (dim, mono) != before {
            doc.player_mut().set_control_room((mute, dim, mono));
        }
        // Lit while the reference is heard instead of the mix.
        let listening = doc.player().reference_listening();
        let response = master_button(ui, size, tr("REF"), listening, p.accent).on_hover_text(
            if doc.project().reference.is_some() {
                tr(
                    "Click to hear the reference track instead of the mix, at the same \
                     loudness; right-click for its settings",
                )
            } else {
                tr("Choose a reference track to compare the mix with")
            },
        );
        if response.clicked() {
            crate::reference_window::toggle(ui.ctx(), doc);
        }
        if response.secondary_clicked() {
            crate::reference_window::open(ui.ctx());
        }
    }
}
