//! A strip's inserts: their slots, dragging, adding and removing them, and the built-in
//! Channel's modules.

use super::*;

/// The outputs of a plugin besides its main one, each ticked getting a strip of its own.
fn outputs_menu(ui: &mut Ui, doc: &mut Document, track: TrackId, insert: InsertId) {
    let outputs = doc
        .player_mut()
        .plugin_outputs(Channel::Track(track), insert)
        .to_vec();
    if outputs.is_empty() {
        return;
    }
    let heard: Vec<u32> = doc
        .project()
        .tracks
        .iter()
        .filter_map(|t| t.plugin_output)
        .filter(|o| o.insert == insert)
        .map(|o| o.channel)
        .collect();
    let config = egui::containers::menu::MenuConfig::new()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let menu = egui::containers::menu::SubMenuButton::new(tr("Outputs")).config(config);
    let (button, _) = menu.ui(ui, |ui| {
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                for output in &outputs {
                    let mut on = heard.contains(&output.channel);
                    let text = if output.stereo {
                        output.name.clone()
                    } else {
                        trf!("{name} (mono)", name = output.name)
                    };
                    if ui.checkbox(&mut on, text).changed() {
                        doc.set_plugin_output(track, insert, output, on);
                    }
                }
            });
    });
    button.on_hover_text(tr(
        "Tick an output to give it its own strip in the mixer, with its level, effects and \
         sends. The main output stays on this track; the others are not heard until ticked",
    ));
}

/// How an insert's slot looks.
pub(super) struct Slot<'a> {
    pub(super) name: &'a str,
    pub(super) color: Color32,
    pub(super) lit: bool,
    pub(super) error: bool,
    /// The delay it adds, when it adds one.
    pub(super) latency: Option<&'a str>,
}

/// An insert's slot: its family's color, an on/off button, its name and the delay it adds.
/// Returns the name's response (click, drag, menu) and the button's.
pub(super) fn insert_slot(
    ui: &mut Ui,
    size: egui::Vec2,
    salt: u64,
    slot: &Slot,
) -> (Response, Response) {
    let p = theme::current(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // Clear of the family bar.
    let power_rect = Rect::from_min_size(rect.min + vec2(4.0, 0.0), vec2(size.y, size.y));
    let name_rect = Rect::from_min_max(pos2(power_rect.right(), rect.top()), rect.max);
    let name = ui.interact(
        name_rect,
        ui.scope_id().with(("slot", salt)),
        Sense::click_and_drag(),
    );
    let power = ui.interact(
        power_rect,
        ui.scope_id().with(("power", salt)),
        Sense::click(),
    );
    let painter = ui.painter();
    let fill = if name.hovered() || power.hovered() {
        p.hover
    } else {
        p.surface
    };
    painter.rect_filled(rect, 3.0, fill);
    painter.rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        egui::CornerRadius {
            nw: 3,
            sw: 3,
            ..Default::default()
        },
        slot.color.gamma_multiply(if slot.lit { 1.0 } else { 0.3 }),
    );
    let glyph = if !slot.lit && power.hovered() {
        p.text
    } else {
        theme::power_ink(slot.lit, &p)
    };
    theme::paint_power(painter, power_rect.shrink(3.0), glyph);
    let ink = if slot.error {
        ERROR
    } else if slot.lit {
        p.text
    } else {
        p.weak
    };
    let mut text_rect = name_rect.shrink2(vec2(2.0, 0.0));
    if let Some(latency) = slot.latency {
        let galley =
            painter.layout_no_wrap(latency.to_owned(), egui::FontId::proportional(8.5), p.weak);
        let at = pos2(
            text_rect.right() - galley.size().x,
            text_rect.center().y - galley.size().y / 2.0,
        );
        text_rect.max.x = at.x - 3.0;
        painter.galley(at, galley, p.weak);
    }
    let font = egui::FontId::proportional(if size.y >= 20.0 { 11.5 } else { 10.5 });
    let galley = painter.layout_no_wrap(slot.name.to_owned(), font, ink);
    let width = galley.size().x.min(text_rect.width());
    let at = pos2(
        text_rect.left(),
        text_rect.center().y - galley.size().y / 2.0,
    );
    painter.with_clip_rect(text_rect).galley(at, galley, ink);
    if !slot.lit {
        let y = text_rect.center().y;
        painter.line_segment(
            [pos2(at.x, y), pos2(at.x + width, y)],
            egui::Stroke::new(1.0, p.weak.gamma_multiply(0.7)),
        );
    }
    (name, power)
}

/// The modules of the channel strip: label, help and family.
pub(super) const STRIP_MODULES: [(&str, &str, &str); 5] = [
    ("HP", "Filters: high pass and low pass", "EQ & Filter"),
    ("GT", "Gate", "Dynamics"),
    ("CP", "Compressor", "Dynamics"),
    ("EQ", "Four-band EQ", "EQ & Filter"),
    ("DR", "Drive: a gentle saturation", "Color"),
];

/// Each module of a channel's strip (its switch parameter) and whether it is on.
/// The modules of a channel's strip in the order they play: their index into
/// [`STRIP_MODULES`] and whether each is on.
pub(super) fn strip_modules(project: &Project, channel: Channel) -> [(usize, bool); 5] {
    let strip = routing::strip(project, channel);
    let order = audiostrada_dsp::channel::module_order(
        strip
            .and_then(|s| s.params.get("order").copied())
            .unwrap_or(0.0),
    );
    order.map(|m| {
        let id = audiostrada_dsp::channel::MODULES[m];
        (
            m,
            strip.is_some_and(|s| !s.bypass && s.params.get(id).is_some_and(|&v| v >= 0.5)),
        )
    })
}

/// Where the `shown`-th insert of a list (as shown, without the channel strip) is in the whole
/// list; past the last one for a larger index.
pub(super) fn listed_index(
    project: &Project,
    channel: Channel,
    monitor: bool,
    shown: usize,
) -> usize {
    let list: Vec<&audiostrada_core::Insert> = routing::inserts(project, channel)
        .iter()
        .filter(|i| i.monitor == monitor)
        .collect();
    let visible: Vec<usize> = (0..list.len())
        .filter(|&i| list[i].effect != routing::STRIP)
        .collect();
    match visible.get(shown) {
        Some(&i) => i,
        None => visible.last().map_or(list.len(), |&i| i + 1).max(
            list.iter()
                .position(|i| i.effect == routing::STRIP)
                .map_or(0, |s| s + 1),
        ),
    }
}

/// The family of an insert's effect (built-in or plugin), for its color.
pub(super) fn family(doc: &Document, effect: &str) -> &'static str {
    if effect == routing::PARALLEL {
        return "Utility";
    }
    match audiostrada_dsp::info(effect) {
        Some(info) => info.category,
        None => doc.player().plugins().find(effect).map_or("", |d| {
            if d.instrument {
                "Instrument"
            } else {
                crate::plugin_categories::guess(&d.tags)
            }
        }),
    }
}

/// The delay an insert adds, as a short label, when it adds one.
pub(super) fn latency_label(doc: &Document, channel: Channel, id: InsertId) -> Option<String> {
    let samples = doc.player().insert_latency(channel, id);
    let rate = doc.player().engine().sample_rate().max(1);
    (samples > 0).then(|| {
        let ms = samples as f32 * 1000.0 / rate as f32;
        if ms < 10.0 {
            format!("{ms:.1} ms")
        } else {
            format!("{ms:.0} ms")
        }
    })
}

/// An empty slot of a list: clicking it adds an effect or a send.
pub(super) fn empty_slot(ui: &mut Ui, width: f32, hint: &str, first: bool) -> Response {
    // The first one hints at itself; the others only show under the pointer.
    let (rect, response) = ui.allocate_exact_size(vec2(width, SLOT - 2.0), Sense::click());
    let p = theme::current(ui);
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 3.0, p.hover);
    }
    if hovered || first {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "+",
            egui::FontId::proportional(13.0),
            p.weak.gamma_multiply(if hovered { 1.0 } else { 0.6 }),
        );
    }
    response.on_hover_text(hint)
}

/// A slot with a faint outline, labelled with what clicking it adds.
pub(super) fn add_slot(ui: &mut Ui, size: egui::Vec2, label: &str, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let p = theme::current(ui);
    let hovered = response.hovered();
    let fill = if hovered { p.hover } else { p.panel };
    ui.painter().rect_filled(rect, 3.0, fill);
    let line = p.weak.gamma_multiply(if hovered { 0.8 } else { 0.35 });
    ui.painter().rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
    let plus = p.weak.gamma_multiply(if hovered { 1.0 } else { 0.5 });
    let size = if label == "+" { 13.0 } else { 11.0 };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(size),
        plus,
    );
    response.on_hover_text(hint)
}

/// A small cross without a frame, lit when hovered.
fn remove_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    let p = theme::current(ui);
    let ink = if response.hovered() {
        ERROR
    } else {
        p.weak.gamma_multiply(0.6)
    };
    let r = rect.shrink(5.5);
    let stroke = egui::Stroke::new(1.4, ink);
    ui.painter()
        .line_segment([r.left_top(), r.right_bottom()], stroke);
    ui.painter()
        .line_segment([r.right_top(), r.left_bottom()], stroke);
    response.on_hover_text(tr("Remove"))
}

/// Where a dragged insert would land: before the `index`-th insert of a channel's list.
#[derive(Clone, Copy, Debug)]
pub(super) struct FxTarget {
    pub(super) channel: Channel,
    pub(super) monitor: bool,
    pub(super) index: usize,
    pub(super) line: [egui::Pos2; 2],
    /// A whole strip to outline instead of a line.
    pub(super) outline: Option<Rect>,
}

impl MixerView {
    /// Removes an insert and closes its editor.
    pub(super) fn remove_insert(&mut self, doc: &mut Document, channel: Channel, id: InsertId) {
        doc.history_mut().edit(tr("Remove insert"), |p| {
            routing::remove_insert(p, channel, id)
        });
        self.editors.retain(|e| *e != (channel, id));
    }

    /// The buttons bypassing a channel's inserts (and every insert, on the master).
    pub(super) fn fx_toggles(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        channel: Channel,
        small: bool,
    ) {
        ui.spacing_mut().item_spacing.x = 2.0;
        let master = channel == Channel::Master;
        // The master's two bypasses share a line of their own.
        let wide = if master && small {
            (ui.available_width() - 2.0) / 2.0
        } else {
            0.0
        };
        let project = doc.project();
        let all_off = project.all_fx_off;
        let channel_off = match channel {
            Channel::Track(t) => project.track(t).is_some_and(|t| t.fx_off),
            Channel::Master => project.master.fx_off,
            Channel::Clip(_) => channel
                .track(project)
                .and_then(|t| project.track(t))
                .is_some_and(|t| t.fx_off),
        };
        // Lit once bypassed, as a mute is lit once muted.
        let toggle = |ui: &mut Ui, label: &str, off: bool, hint: &str| {
            if small {
                let lit = off.then_some(crate::settings::WARN);
                return title_button_wide(ui, label, lit, wide)
                    .on_hover_text(hint)
                    .clicked();
            }
            let text = RichText::new(label).size(10.0);
            let button = if off {
                egui::Button::new(text.strong().color(Color32::BLACK)).fill(crate::settings::WARN)
            } else {
                egui::Button::new(text.weak())
            };
            ui.add(button).on_hover_text(hint).clicked()
        };
        let hint = match (channel_off, all_off, master) {
            (false, false, true) => tr("Effects on: click to bypass the master's inserts"),
            (false, false, false) => tr("Effects on: click to bypass every insert of this track"),
            (true, _, true) => tr("Effects bypassed: click to turn the master's inserts back on"),
            (true, _, false) => {
                tr("Effects bypassed: click to turn every insert of this track back on")
            }
            (false, true, _) => tr("Every effect is bypassed by the global bypass on the master"),
        };
        let label = if master {
            tr("Bypass master")
        } else {
            tr("Bypass")
        };
        if toggle(ui, label, channel_off || all_off, hint) {
            let alone = clutch(ui);
            doc.history_mut()
                .edit(tr("Bypass inserts"), |p| match channel {
                    Channel::Track(t) => groups::maybe_alone(p, alone, |p| {
                        groups::set_switch(p, t, Link::Fx, !channel_off)
                    }),
                    Channel::Master => p.master.fx_off = !p.master.fx_off,
                    Channel::Clip(_) => {}
                });
        }
        if channel == Channel::Master
            && toggle(
                ui,
                tr("Global bypass"),
                all_off,
                if all_off {
                    tr("Every effect bypassed: click to turn them back on")
                } else {
                    tr(
                        "Effects on: click to bypass every insert of every track and of the \
                        master (an instrument leading a track keeps playing)",
                    )
                },
            )
        {
            doc.history_mut()
                .edit(tr("Bypass all inserts"), |p| p.all_fx_off = !p.all_fx_off);
        }
        if channel == Channel::Master && !small {
            Self::same_loudness(ui, doc, false, 0.0);
        }
    }

    /// The global bypass heard at the loudness the mix has with its effects.
    fn same_loudness(ui: &mut Ui, doc: &mut Document, small: bool, width: f32) {
        let p = theme::current(ui);
        let on = doc.project().all_fx_matched;
        let hint = match doc.matched_bypass() {
            _ if !on => tr(
                "Hear the global bypass at the same loudness: the mix without its effects raised \
                 to the loudness it has with them, to judge what they do rather than how loud \
                 they make it",
            )
            .to_owned(),
            (Some(db), false) => trf!(
                "Same loudness: without its effects, the mix is raised by {db} dB, heard only, \
                 never exported. Click to turn it off",
                db = format!("{db:+.1}")
            ),
            _ => tr("Same loudness: measuring the mix with and without its effects…").to_owned(),
        };
        let label = tr("Same loudness");
        let clicked = if small {
            title_button_wide(ui, label, on.then_some(p.accent), width)
                .on_hover_text(hint)
                .clicked()
        } else {
            let text = RichText::new(label).size(10.0);
            let button = if on {
                egui::Button::new(text.strong().color(theme::text_on(p.accent))).fill(p.accent)
            } else {
                egui::Button::new(text.weak())
            };
            ui.add(button).on_hover_text(hint).clicked()
        };
        if clicked {
            doc.history_mut()
                .modify_unrecorded(|p| p.all_fx_matched = !p.all_fx_matched);
        }
    }

    /// The title of a tall strip's insert list, with its bypass buttons.
    pub(super) fn inserts_title(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        channel: Channel,
        title: &str,
        toggles: bool,
    ) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.set_height(13.0);
            ui.add_space(4.0);
            ui.label(
                RichText::new(title)
                    .size(8.5)
                    .color(theme::current(ui).weak),
            );
            if toggles {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(2.0);
                    if channel != Channel::Master {
                        self.fx_toggles(ui, doc, channel, true);
                    }
                });
            }
        });
        if toggles && channel == Channel::Master {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.set_height(13.0);
                self.fx_toggles(ui, doc, channel, true);
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.set_height(13.0);
                Self::same_loudness(ui, doc, true, ui.available_width());
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn inserts_section(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        channel: Channel,
        inserts: &[audiostrada_core::Insert],
        owner: &str,
        monitor: bool,
        height: Option<f32>,
    ) {
        let start = ui.cursor().top();
        // Without a height, the list has a window of its own: wider rows with their buttons.
        let wide = height.is_none();
        let project = doc.project();
        let all_off = project.all_fx_off;
        let channel_off = match channel {
            Channel::Track(t) => project.track(t).is_some_and(|t| t.fx_off),
            Channel::Master => project.master.fx_off,
            Channel::Clip(_) => channel
                .track(project)
                .and_then(|t| project.track(t))
                .is_some_and(|t| t.fx_off),
        };
        let off = all_off || (channel_off && !monitor);
        // The channel strip has its own section.
        let shown: Vec<&audiostrada_core::Insert> = inserts
            .iter()
            .filter(|i| i.monitor == monitor && i.effect != routing::STRIP)
            .collect();
        if wide && !monitor {
            ui.add_space(4.0);
            self.channel_section(ui, doc, channel, ui.available_width());
            ui.add_space(6.0);
            ui.label(
                RichText::new("FX / INSERTS")
                    .size(8.5)
                    .color(theme::current(ui).weak),
            );
        }
        for (row, insert) in shown.iter().enumerate() {
            let id = insert.id;
            let name = effect_name(doc, &insert.effect);
            let error = doc.player().plugin_error(id).map(str::to_owned);
            let forced = doc.player().low_latency_bypassed().contains(&id);
            let hint = match &error {
                None if forced => trf!(
                    "{owner}: {name}, bypassed by the low latency mode (it adds more than 1 ms)",
                    owner = owner,
                    name = name
                ),
                Some(e) => trf!(
                    "{owner}: {name} cannot be loaded: {e}",
                    owner = owner,
                    name = name,
                    e = e
                ),
                None => trf!(
                    "{owner}: {name}. Click to edit, Shift+click to bypass, Ctrl+click to \
                     remove; drag to reorder, onto another track to copy (Alt: move)",
                    owner = owner,
                    name = name
                ),
            };
            let plugin = audiostrada_dsp::info(&insert.effect).is_none();
            let lit = !(insert.bypass || off || forced);
            let color = theme::family_color(family(doc, &insert.effect));
            let latency = latency_label(doc, channel, id);
            let power_hint = if insert.bypass {
                tr("Bypassed: click to enable")
            } else {
                tr("Playing: click to bypass")
            };
            let look = Slot {
                name: &name,
                color,
                lit,
                error: error.is_some(),
                latency: latency.as_deref(),
            };
            let (response, row_rect, toggled, removed) = if wide {
                let row = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.add_sized(
                        [14.0, 24.0],
                        egui::Label::new(RichText::new(format!("{}", row + 1)).size(10.0).weak()),
                    );
                    let size = vec2(ui.available_width() - 22.0, 24.0);
                    let (name, power) = insert_slot(ui, size, id.0, &look);
                    let name = name.on_hover_text(hint);
                    let toggled = power.on_hover_text(power_hint).clicked();
                    let removed = remove_button(ui).clicked();
                    (name, toggled, removed)
                });
                let (name, toggled, removed) = row.inner;
                (name, row.response.rect, toggled, removed)
            } else {
                let (name, power) = insert_slot(ui, vec2(STRIP_WIDTH - 12.0, 18.0), id.0, &look);
                let name = name.on_hover_text(hint);
                let toggled = power.on_hover_text(power_hint).clicked();
                let rect = name.rect.union(Rect::from_min_size(
                    name.rect.min - vec2(18.0, 0.0),
                    vec2(18.0, 18.0),
                ));
                (name, rect, toggled, false)
            };
            if response.drag_started() {
                self.fx_drag = Some((channel, id, name.clone()));
                self.fx_viewport = ui.ctx().viewport_id();
            }
            #[cfg(test)]
            tests::seen(format!("insert {}", id.0), response.rect);
            self.insert_drop_row(ui, (channel, monitor, row), row_rect, true);
            let modifiers = ui.input(|i| i.modifiers);
            if removed {
                self.remove_insert(doc, channel, id);
                continue;
            }
            if toggled || (response.clicked() && modifiers.shift) {
                let bypass = !insert.bypass;
                doc.history_mut().edit(tr("Bypass insert"), |p| {
                    routing::set_bypass(p, channel, id, bypass)
                });
            } else if response.clicked() && modifiers.command {
                self.remove_insert(doc, channel, id);
            } else if response.clicked() && insert.effect == routing::PARALLEL {
                self.reveal_rack(doc, channel);
            } else if response.clicked() && plugin {
                // A plugin shows its own window; AudioStrada's is in the right-click menu.
                if !self.open_gui.contains(&(channel, id)) {
                    self.open_gui.push((channel, id));
                }
            } else if response.clicked() {
                self.show_editor(channel, id);
            }
            let instrument = row == 0
                && !monitor
                && matches!(channel, Channel::Track(_))
                && is_instrument(doc, &insert.effect);
            menus::slot_menu(&response, wide, true, |ui| {
                if instrument && let Channel::Track(track) = channel {
                    if ui
                        .button(tr("Change instrument…"))
                        .on_hover_text(tr(
                            "The built-in synth or an installed instrument plugin (CLAP, VST3, \
                             VST2, LV2) in its place",
                        ))
                        .clicked()
                    {
                        self.choose_instrument(track, true);
                        ui.close();
                    }
                    if ui
                        .button(tr("Add an instrument…"))
                        .on_hover_text(tr(
                            "Another instrument playing the same notes, layered on this one: \
                             their sounds add up, the effects after them process the mix",
                        ))
                        .clicked()
                    {
                        self.choose_instrument(track, false);
                        ui.close();
                    }
                    ui.separator();
                }
                if plugin {
                    if ui.button(tr("Plugin window")).clicked() {
                        self.open_gui.push((channel, id));
                        ui.close();
                    }
                    if ui
                        .button(tr("Presets, levels and parameters…"))
                        .on_hover_text(tr(
                            "AudioStrada's window for this plugin: presets, A/B, input and output \
                             levels, Match, every parameter",
                        ))
                        .clicked()
                    {
                        self.show_editor(channel, id);
                        ui.close();
                    }
                    ui.separator();
                }
                if ui
                    .button(if insert.bypass {
                        tr("Enable")
                    } else {
                        tr("Bypass")
                    })
                    .clicked()
                {
                    let bypass = !insert.bypass;
                    doc.history_mut().edit(tr("Bypass insert"), |p| {
                        routing::set_bypass(p, channel, id, bypass)
                    });
                    ui.close();
                }
                if doc.player_mut().has_sidechain(channel, id) {
                    ui.menu_button(tr("Sidechain"), |ui| {
                        effect_frame::sidechain_menu(ui, doc, channel, insert)
                    });
                }
                if let Channel::Track(track) = channel {
                    outputs_menu(ui, doc, track, id);
                }
                if ui.button(tr("Move up")).clicked() {
                    doc.history_mut().edit(tr("Move insert"), |p| {
                        routing::move_insert(p, channel, id, true)
                    });
                    ui.close();
                }
                if ui.button(tr("Move down")).clicked() {
                    doc.history_mut().edit(tr("Move insert"), |p| {
                        routing::move_insert(p, channel, id, false)
                    });
                    ui.close();
                }
                if channel == Channel::Master {
                    let label = if insert.monitor {
                        tr("Move to the mix (exported)")
                    } else {
                        tr("Move to monitoring only")
                    };
                    if ui.button(label).clicked() {
                        let to_monitor = !insert.monitor;
                        doc.history_mut().edit(tr("Move insert"), |p| {
                            if let Some(i) = p.master.inserts.iter_mut().find(|i| i.id == id) {
                                i.monitor = to_monitor;
                            }
                        });
                        ui.close();
                    }
                }
                if error.is_some() && ui.button(tr("Reload plugin")).clicked() {
                    doc.player_mut().reload_plugin(id);
                    ui.close();
                }
                save_chain_menu(ui, doc, (channel, monitor), owner);
                if insert.effect != routing::PARALLEL
                    && ui
                        .button(tr("Replace…"))
                        .on_hover_text(tr("Another effect or plugin in its place"))
                        .clicked()
                {
                    self.choose_replacement(channel, monitor, id);
                    ui.close();
                }
                if ui.button(tr("Remove")).clicked() {
                    self.remove_insert(doc, channel, id);
                    ui.close();
                }
            });
        }
        if wide {
            ui.add_space(2.0);
            let add = add_slot(
                ui,
                vec2(ui.available_width() - 22.0, 26.0),
                tr("+ Add an effect or a plugin"),
                tr("The effect browser: built-in effects and installed plugins"),
            );
            if add.clicked() {
                self.rack.place = None;
                self.replacing = None;
                self.browser.borrow_mut().open((channel, monitor));
            }
            self.insert_drop_row(ui, (channel, monitor, shown.len()), add.rect, false);
            if !shown.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        "Drag an effect to reorder the chain. Click to edit, right-click for \
                         more.",
                    ))
                    .size(9.5)
                    .color(theme::current(ui).weak.gamma_multiply(0.8)),
                );
            }
        }
        // Empty slots down to the bottom of the section, one at least in a strip.
        let least = if wide { 0.0 } else { 1.0 };
        let free = height.map_or(least, |h| {
            ((h + 2.0 - (ui.cursor().top() - start)) / SLOT).floor()
        });
        for k in 0..(free.max(least) as usize) {
            let slot = empty_slot(
                ui,
                STRIP_WIDTH - 12.0,
                tr("Add an effect or a plugin"),
                k == 0,
            );
            if slot.clicked() {
                self.rack.place = None;
                self.replacing = None;
                self.browser.borrow_mut().open((channel, monitor));
            }
            self.insert_drop_row(ui, (channel, monitor, shown.len()), slot.rect, false);
        }
        // The free room below the list: its end.
        let rest = Rect::from_min_max(
            pos2(ui.max_rect().left(), ui.cursor().top()),
            ui.max_rect().right_bottom(),
        );
        self.insert_drop_row(ui, (channel, monitor, shown.len()), rest, false);
    }

    /// While an insert is dragged over `rect` (row `index` of a channel's list, or the end of
    /// the list), remembers where it would land.
    fn insert_drop_row(
        &mut self,
        ui: &Ui,
        (channel, monitor, index): (Channel, bool, usize),
        rect: Rect,
        row: bool,
    ) {
        if self.fx_drag.is_none() || self.fx_viewport != ui.ctx().viewport_id() {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        if !rect.contains(pos) || !ui.clip_rect().contains(pos) {
            return;
        }
        let after = row && pos.y > rect.center().y;
        let y = if after {
            rect.bottom() + 1.0
        } else {
            rect.top() - 1.0
        };
        let width = (STRIP_WIDTH - 12.0).max(rect.width());
        self.fx_target = Some(FxTarget {
            channel,
            monitor,
            index: index + usize::from(after),
            line: [pos2(rect.left(), y), pos2(rect.left() + width, y)],
            outline: None,
        });
    }

    /// A dragged insert over a strip but not over its list goes at the end of the list.
    pub(super) fn insert_drop_strip(
        &mut self,
        ui: &Ui,
        channel: Channel,
        count: usize,
        rect: Rect,
    ) {
        if self.fx_drag.is_none()
            || self.fx_viewport != ui.ctx().viewport_id()
            || !ui.rect_contains_pointer(rect)
        {
            return;
        }
        self.fx_fallback = Some(FxTarget {
            channel,
            monitor: false,
            index: count,
            line: [rect.left_top(), rect.right_top()],
            outline: Some(rect),
        });
    }

    /// Shows the dragged insert under the pointer and puts it where it is dropped: moved
    /// within its list, copied to another track (moved with Alt).
    pub(super) fn drop_insert(&mut self, ui: &Ui, doc: &mut Document) {
        let Some((from, id, name)) = self.fx_drag.clone() else {
            return;
        };
        if self.fx_viewport != ui.ctx().viewport_id() {
            return;
        }
        let p = theme::current(ui);
        let (pointer, released, alt) = ui.input(|i| {
            (
                i.pointer.hover_pos(),
                !i.pointer.any_down(),
                i.modifiers.alt,
            )
        });
        let target = self.fx_target.or(self.fx_fallback);
        let copy = target.is_some_and(|t| t.channel != from) && !alt;
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("insert-drag"),
        ));
        if let Some(pos) = pointer {
            let text = if copy { format!("+ {name}") } else { name };
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), p.text);
            let rect = Rect::from_min_size(pos + vec2(14.0, 6.0), galley.size() + vec2(10.0, 4.0));
            painter.rect_filled(rect, 3.0, p.surface);
            painter.galley(rect.min + vec2(5.0, 2.0), galley, p.text);
        }
        if let Some(t) = &target {
            match t.outline {
                Some(rect) => painter.rect_stroke(
                    rect,
                    6.0,
                    egui::Stroke::new(2.0, p.accent),
                    egui::StrokeKind::Inside,
                ),
                None => painter.line_segment(t.line, egui::Stroke::new(2.0, p.accent)),
            };
        }
        if !released {
            ui.ctx().request_repaint();
            return;
        }
        self.fx_drag = None;
        let Some(t) = target else {
            return;
        };
        // The lists show the inserts without the channel strip: the drop goes among those.
        let index = listed_index(doc.project(), t.channel, t.monitor, t.index);
        // Dropped where it already is.
        let list = routing::inserts(doc.project(), from);
        let monitor = list.iter().find(|i| i.id == id).is_some_and(|i| i.monitor);
        let at = list
            .iter()
            .filter(|i| i.monitor == monitor)
            .position(|i| i.id == id);
        if !copy
            && t.channel == from
            && t.monitor == monitor
            && at.is_some_and(|a| index == a || index == a + 1)
        {
            return;
        }
        let mut placed = None;
        let label = if copy {
            tr("Copy insert")
        } else {
            tr("Move insert")
        };
        doc.history_mut().edit(label, |p| {
            placed = routing::place_insert(p, (from, id), (t.channel, t.monitor, index), copy);
        });
        if placed.is_none() {
            doc.notify(tr("This track cannot hold effects").into());
        } else if !copy && t.channel != from {
            for editor in &mut self.editors {
                if *editor == (from, id) {
                    editor.0 = t.channel;
                }
            }
        }
    }

    /// Adds an effect to a channel and opens its editor (and its own window for a plugin).
    pub(super) fn add_insert(
        &mut self,
        doc: &mut Document,
        channel: Channel,
        monitor: bool,
        key: &str,
        name: &str,
    ) -> Option<InsertId> {
        if let Some(chain) = key.strip_prefix(crate::effect_browser::CHAIN_KEY) {
            let root = crate::chains::root();
            if let Some(chain) = crate::chains::list(root.as_deref())
                .into_iter()
                .find(|c| c.name == chain)
            {
                apply_chain(doc, (channel, monitor), &chain);
            }
            return None;
        }
        let mut added = None;
        let settings = if key == "trigger" {
            crate::trigger_editor::first_settings(doc, channel)
        } else {
            Default::default()
        };
        // An instrument goes after those leading its track, layered on them (the first one
        // leads), or in place of the first when the browser was opened to change it.
        let replace = std::mem::take(&mut self.replace_instrument);
        let replacing = self
            .replacing
            .take()
            .filter(|(c, _)| *c == channel)
            .map(|r| r.1);
        let leading = |doc: &Document, t: TrackId| -> Vec<InsertId> {
            doc.project().track(t).map_or_else(Vec::new, |t| {
                t.inserts
                    .iter()
                    .take_while(|i| is_instrument(doc, &i.effect))
                    .map(|i| i.id)
                    .collect()
            })
        };
        let replaced = match channel {
            Channel::Track(t) if is_instrument(doc, key) => {
                let leading = leading(doc, t);
                Some(if replace {
                    (leading.first().copied(), 0)
                } else {
                    (None, leading.len())
                })
            }
            _ => None,
        };
        let label = if replacing.is_some() {
            trf!("Replace with {name}", name = name)
        } else {
            trf!("Insert {name}", name = name)
        };
        doc.history_mut().edit(&label, |p| {
            added = routing::add_insert(p, channel, key, settings);
            if monitor && let Some(i) = p.master.inserts.iter_mut().find(|i| Some(i.id) == added) {
                i.monitor = true;
            }
            if let (Some((old, at)), Some(id)) = (replaced, added) {
                if let Some(old) = old {
                    routing::remove_insert(p, channel, old);
                }
                added = routing::place_insert(p, (channel, id), (channel, false, at), false);
            }
            if let (Some(old), Some(id)) = (replacing, added)
                && routing::replace_insert(p, channel, old, id).is_none()
            {
                routing::remove_insert(p, channel, id);
                added = None;
            }
        });
        if let Some(old) = replacing.filter(|_| added.is_some()) {
            self.editors.retain(|e| *e != (channel, old));
            self.open_gui.retain(|e| *e != (channel, old));
        }
        if let Some((Some(old), _)) = replaced {
            self.editors.retain(|e| *e != (channel, old));
        }
        if let Some(id) = added {
            if audiostrada_dsp::info(key).is_none() {
                self.open_gui.push((channel, id));
            } else {
                self.editors.push((channel, id));
            }
        }
        added
    }

    /// Opens the browser to put another effect or plugin in the place of insert `id`.
    pub(super) fn choose_replacement(&mut self, channel: Channel, monitor: bool, id: InsertId) {
        self.rack.place = None;
        self.replacing = Some((channel, id));
        self.browser.borrow_mut().open((channel, monitor));
    }

    /// Opens the browser on the instruments for a track: to replace its lead instrument, or
    /// to add one (the first, or a layer on those there).
    pub fn choose_instrument(&mut self, track: TrackId, replace: bool) {
        self.rack.place = None;
        self.replacing = None;
        self.replace_instrument = replace;
        self.browser
            .borrow_mut()
            .open_instruments((Channel::Track(track), false));
    }

    /// Opens the channel strip of a channel, adding it if it has none yet.
    pub(super) fn open_strip(&mut self, doc: &mut Document, channel: Channel) {
        let id = match routing::strip(doc.project(), channel) {
            Some(strip) => Some(strip.id),
            None => {
                let after_first =
                    matches!(channel, Channel::Track(t) if doc.is_instrument_track(t));
                let mut id = None;
                doc.history_mut().edit(tr("Channel strip"), |p| {
                    id = routing::ensure_strip(p, channel, after_first)
                });
                id
            }
        };
        if let Some(id) = id {
            self.show_editor(channel, id);
        }
    }

    /// The console a channel plays through, as a dot of its color; a click picks it.
    fn console_dot(&mut self, ui: &mut Ui, doc: &mut Document, channel: Channel) {
        let console = crate::console_ui::of_channel(doc, channel);
        let own = match channel {
            Channel::Track(t) => doc.project().track(t).is_some_and(|t| t.console.is_some()),
            Channel::Master | Channel::Clip(_) => false,
        };
        let (rect, response) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::click());
        let tint = crate::console_ui::color(console.model);
        let lit = console.colors() && !doc.project().console_off;
        let center = rect.center();
        if lit {
            ui.painter().circle_filled(center, 3.5, tint);
        } else {
            ui.painter().circle_stroke(
                center,
                3.0,
                egui::Stroke::new(1.0, tint.gamma_multiply(0.6)),
            );
        }
        if own {
            // Its own console: a ring around the dot.
            ui.painter()
                .circle_stroke(center, 5.5, egui::Stroke::new(1.0, tint));
        }
        let hint = if console.colors() {
            trf!(
                "Console: {name}, {amount} %. Click to change it",
                name = crate::console_ui::name(console.model),
                amount = console.amount.round()
            )
        } else {
            tr("Console: neutral. Click to change it").to_owned()
        };
        let response = response.on_hover_text(hint);
        egui::Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| match channel {
                Channel::Track(t) => crate::console_ui::track_menu(ui, doc, t),
                Channel::Master => crate::console_ui::console_menu(ui, doc),
                Channel::Clip(_) => {}
            });
    }

    /// Switches a module of the channel strip, adding the strip if it has none yet.
    pub(super) fn set_strip_module(
        &mut self,
        doc: &mut Document,
        channel: Channel,
        module: &str,
        on: bool,
    ) {
        let after_first = matches!(channel, Channel::Track(t) if doc.is_instrument_track(t));
        let label = if on {
            tr("Channel strip module on")
        } else {
            tr("Channel strip module off")
        };
        doc.history_mut().edit(label, |p| {
            if let Some(id) = routing::ensure_strip(p, channel, after_first) {
                routing::set_insert_param(p, channel, id, module, if on { 1.0 } else { 0.0 });
            }
        });
    }

    /// The channel strip on a tall strip: its modules, lit when on (a click switches one), and
    /// its curve and gain reduction (a click opens it).
    pub(super) fn channel_section(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        channel: Channel,
        width: f32,
    ) {
        let p = theme::current(ui);
        let modules = strip_modules(doc.project(), channel);
        let open = routing::strip(doc.project(), channel)
            .is_some_and(|s| self.editors.contains(&(channel, s.id)));
        ui.horizontal(|ui| {
            ui.set_height(13.0);
            // One button, its title and an arrow out of a box: opens its window.
            let galley = ui.painter().layout_no_wrap(
                tr("CHANNEL STRIP").to_owned(),
                egui::FontId::proportional(8.5),
                p.weak,
            );
            let size = vec2(galley.size().x + 20.0, 13.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let fill = if open {
                p.accent.gamma_multiply(0.6)
            } else if response.hovered() {
                p.hover
            } else {
                p.surface
            };
            let ink = if open || response.hovered() {
                p.text
            } else {
                p.weak
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 3.0, fill);
            painter.galley_with_override_text_color(
                pos2(rect.left() + 4.0, rect.center().y - galley.size().y / 2.0),
                galley,
                ink,
            );
            let r =
                Rect::from_center_size(pos2(rect.right() - 8.0, rect.center().y), vec2(6.0, 6.0));
            let stroke = egui::Stroke::new(1.2, ink);
            painter.line_segment([r.left_bottom(), r.right_top()], stroke);
            painter.line_segment([r.right_top(), r.right_top() + vec2(-4.0, 0.0)], stroke);
            painter.line_segment([r.right_top(), r.right_top() + vec2(0.0, 4.0)], stroke);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr("Open the channel strip: its curve and every setting"))
                .clicked()
            {
                self.open_strip(doc, channel);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(2.0);
                self.console_dot(ui, doc, channel);
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let w = ((width - 8.0) / modules.len() as f32).floor();
            for &(k, on) in &modules {
                let module = audiostrada_dsp::channel::MODULES[k];
                let (label, hint, family) = STRIP_MODULES[k];
                let (rect, response) = ui.allocate_exact_size(vec2(w, 14.0), Sense::click());
                let color = theme::family_color(family);
                let fill = if on {
                    color.gamma_multiply(0.85)
                } else if response.hovered() {
                    p.hover
                } else {
                    p.surface
                };
                ui.painter().rect_filled(rect, 3.0, fill);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(8.5),
                    if on { theme::text_on(fill) } else { p.weak },
                );
                if response.on_hover_text(tr(hint)).clicked() {
                    self.set_strip_module(doc, channel, module, !on);
                }
            }
        });
        let (rect, response) = ui.allocate_exact_size(vec2(width - 4.0, 24.0), Sense::click());
        // On a small screen, as the rack's EQ.
        let painter = ui.painter_at(rect);
        rack::lcd_box(&painter, rect);
        let x_of = |f: f32| rect.left() + rect.width() * (f / 20.0).log10() / 3.0;
        for f in [100.0, 1000.0, 10_000.0] {
            painter.line_segment(
                [pos2(x_of(f), rect.top()), pos2(x_of(f), rect.bottom())],
                egui::Stroke::new(1.0, Color32::from_white_alpha(12)),
            );
        }
        let strip = routing::strip(doc.project(), channel).cloned();
        if let Some(strip) = &strip {
            // The response of its filters and EQ.
            let info = &audiostrada_dsp::channel::INFO;
            use audiostrada_dsp::Effect;
            let mut dsp = audiostrada_dsp::channel::Channel::default();
            dsp.prepare(48_000, 64);
            for (i, param) in info.params.iter().enumerate() {
                if param.id == "character" {
                    dsp.set_param(i, crate::console_ui::character(doc, channel) as f32);
                } else if let Some(&v) = strip.params.get(param.id) {
                    dsp.set_param(i, v);
                }
            }
            let mid = rect.center().y;
            painter.line_segment(
                [pos2(rect.left(), mid), pos2(rect.right(), mid)],
                egui::Stroke::new(1.0, Color32::from_white_alpha(30)),
            );
            let points: Vec<egui::Pos2> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48.0;
                    let freq = 20.0 * 1000f64.powf(f64::from(t));
                    let db = dsp.eq_response_db(freq).clamp(-12.0, 12.0) as f32;
                    pos2(
                        rect.left() + rect.width() * t,
                        mid - db / 12.0 * rect.height() * 0.44,
                    )
                })
                .collect();
            let tint = if strip.bypass {
                Color32::from_white_alpha(90)
            } else {
                theme::family_color("EQ & Filter")
            };
            // The area under the curve faintly lit, a soft glow, then the curve.
            for pair in points.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                painter.add(egui::Shape::convex_polygon(
                    vec![a, b, pos2(b.x, mid), pos2(a.x, mid)],
                    tint.gamma_multiply(0.26),
                    egui::Stroke::NONE,
                ));
            }
            painter.add(egui::Shape::line(
                points.clone(),
                egui::Stroke::new(3.5, tint.gamma_multiply(0.22)),
            ));
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.4, tint)));
            if let Some(meters) = doc.player_mut().insert_meters(channel, strip.id) {
                let reduction = meters.get(1).copied().unwrap_or(0.0).abs().min(24.0);
                if reduction > 0.1 {
                    let bar = Rect::from_min_max(
                        pos2(rect.right() - 4.0, rect.top() + 2.0),
                        pos2(
                            rect.right() - 1.0,
                            rect.top() + 2.0 + (rect.height() - 4.0) * reduction / 24.0,
                        ),
                    );
                    ui.painter()
                        .rect_filled(bar, 1.0, theme::family_color("Dynamics"));
                }
            }
        } else {
            let mid = rect.center().y;
            painter.line_segment(
                [pos2(rect.left(), mid), pos2(rect.right(), mid)],
                egui::Stroke::new(1.0, Color32::from_white_alpha(30)),
            );
        }
        if response
            .on_hover_text(tr("Channel strip: click to open it"))
            .clicked()
        {
            self.open_strip(doc, channel);
        }
        if let Channel::Track(t) = channel {
            ui.add_space(2.0);
            crate::prepare_window::strip_line(ui, doc, t, width - 4.0);
        }
    }
}
