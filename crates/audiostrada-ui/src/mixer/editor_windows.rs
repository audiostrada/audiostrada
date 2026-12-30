//! The windows of effects and plugins opened from the mixer: where they open, their size, and
//! following the selected track.

use super::*;

/// Where the windows of a mixer view are: last seen, and given when each one opened (kept
/// while it stays open: a builder that changed would move the window under the user's hand).
#[derive(Clone, Debug, Default)]
pub(super) struct WindowPlaces {
    pub(super) last: HashMap<egui::ViewportId, egui::Pos2>,
    pub(super) opened: HashMap<egui::ViewportId, Option<egui::Pos2>>,
}

/// Where a window opened keeps the focus once its track is selected. Not tried on Linux.
const OPENED_KEEPS_FOCUS: bool = cfg!(any(windows, target_os = "macos"));

/// The track a window opened for a channel selects: none for the master and the busses
/// (tracks others play into, by their output or a send).
fn follows_selection(project: &Project, channel: Channel) -> Option<TrackId> {
    let Channel::Track(t) = channel else {
        return None;
    };
    let bus = routing::has_children(project, t)
        || project
            .tracks
            .iter()
            .any(|x| x.sends.iter().any(|s| s.target == t));
    (!bus).then_some(t)
}

/// A window gone: it opens again where it was last, fitted anew.
fn forget_window(ctx: &egui::Context, places: egui::Id, id: egui::ViewportId) {
    ctx.data_mut(|d| {
        d.remove::<u64>(egui::Id::unique(("fit-opened", id)));
        d.remove::<egui::Vec2>(egui::Id::unique(("fit-size", id)));
        d.remove::<(f32, f32, bool)>(egui::Id::unique(("fit-room", id)));
        d.remove::<bool>(egui::Id::unique(("fit-by-hand", id)));
        d.remove::<egui::Vec2>(egui::Id::unique(("fit-last-inner", id)));
        d.get_temp_mut_or_default::<WindowPlaces>(places)
            .opened
            .remove(&id);
    });
}

/// Asks the editor window being drawn to keep its height this frame: its content fills the
/// height it has rather than setting it.
pub(crate) fn keep_height(ctx: &egui::Context) {
    let id = ctx.viewport_id();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("fit-keep-height", id)), true));
}

/// What an editor window gives its content: the keys it took for it, and the body under
/// the bars.
struct Fit {
    pub(super) keys: Vec<egui::Key>,
    /// The body's content size, and the room it had.
    pub(super) size: Option<(egui::Vec2, egui::Vec2)>,
}

impl Fit {
    /// The content, scrolled when the window is too small; the window follows its size.
    pub(super) fn body(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        egui::CentralPanel::default().show(ui, |ui| {
            let output = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, add);
            self.size = Some((output.content_size, output.inner_rect.size()));
        });
    }
}

/// Takes the plain presses of `keys` before the shortcuts do; Left and Right stay with a
/// text field being typed in.
fn take_keys(ctx: &egui::Context, keys: &[egui::Key]) -> Vec<egui::Key> {
    if keys.is_empty() {
        return Vec::new();
    }
    let typing = ctx.text_edit_focused();
    ctx.input_mut(|i| {
        let mut taken = Vec::new();
        i.events.retain(|e| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none()
                && keys.contains(key)
                && !(typing && matches!(key, egui::Key::ArrowLeft | egui::Key::ArrowRight)) =>
            {
                taken.push(*key);
                false
            }
            _ => true,
        });
        taken
    })
}

#[allow(clippy::too_many_arguments)]
fn editor_window(
    ctx: &egui::Context,
    places: egui::Id,
    key: impl std::hash::Hash + std::fmt::Debug + Copy,
    title: &str,
    size: [f32; 2],
    raise: bool,
    keys: &[egui::Key],
    add: impl FnOnce(&mut Ui, &mut Fit),
) -> bool {
    let id = egui::ViewportId::from_hash_of(key);
    if raise {
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
    }
    let position = ctx.data_mut(|d| {
        let p = d.get_temp_mut_or_default::<WindowPlaces>(places);
        let last = p.last.get(&id).copied();
        *p.opened.entry(id).or_insert(last)
    });
    // Drawn inside the main window (screenshots only), its size is held here and follows the
    // content as the window's would.
    let held_id = egui::Id::unique(("embedded-size", id));
    let held = ctx.embed_viewports().then(|| {
        ctx.data(|d| d.get_temp::<egui::Vec2>(held_id))
            .unwrap_or(egui::vec2(size[0], size[1]))
    });
    let builder = egui::ViewportBuilder::default()
        .with_title(format!("{title} — AudioStrada"))
        .with_inner_size(size);
    let builder = match held {
        Some(s) => builder
            .with_inner_size(s)
            .with_min_inner_size(s)
            .with_max_inner_size(s),
        None => builder.with_min_inner_size([280.0, 180.0]),
    };
    let builder = match position {
        Some(p) => builder.with_position(p),
        None => builder,
    };
    let builder = crate::floating_builder(ctx, id, crate::Floating::Editor(id), builder);
    let mut add = Some(add);
    let open = ctx.show_viewport_immediate(id, builder, |ui, _| {
        crate::pace_input_frame(ui.ctx());
        let keys = take_keys(ui.ctx(), keys);
        // Before the widgets, so that Space plays instead of pressing a focused button.
        crate::window_shortcuts(ui.ctx());
        let mut fit = Fit { keys, size: None };
        if let Some(add) = add.take() {
            add(ui, &mut fit);
        }
        if let (Some(held), Some((content, room))) = (held, fit.size) {
            let wanted = egui::vec2(held.x, (held.y + content.y - room.y).round());
            if (wanted.y - held.y).abs() > 1.0 {
                ui.ctx().data_mut(|d| d.insert_temp(held_id, wanted));
                ui.ctx().request_repaint();
            }
        }
        crate::effect_shot::tick(ui.ctx(), id, ui.min_rect());
        let content = fit.size;
        // The window follows its content, as it changes: no empty space below or at the right,
        // nothing cut when controls appear.
        let ctx = ui.ctx().clone();
        // The first frames lay the content out: the window follows it from the third one.
        let opened = egui::Id::unique(("fit-opened", id));
        let frame = ctx.cumulative_frame_nr();
        let first = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(opened, || frame));
        let keep_height = ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(("fit-keep-height", id))))
            .unwrap_or(false);
        // A maximized window is the screen's: its content follows it, not the other way.
        let maximized = ctx.input(|i| {
            let v = i.viewport();
            v.maximized == Some(true) || v.fullscreen == Some(true)
        });
        // Linux: once resized by hand, the window keeps the size given, its content scrolled;
        // following the content then fought the hand, the window jumping between both.
        let by_hand = cfg!(all(unix, not(target_os = "macos")))
            && resized_by_hand(&ctx, id, frame >= first + 4);
        if let Some((content, room)) =
            content.filter(|_| held.is_none() && frame >= first + 2 && !maximized && !by_hand)
        {
            let (inner, monitor) = ctx.input(|i| {
                let v = i.viewport();
                (
                    v.inner_rect
                        .map_or(egui::vec2(size[0], size[1]), |r| r.size()),
                    v.monitor_size.unwrap_or(egui::vec2(f32::MAX, f32::MAX)),
                )
            });
            // As much more or less as the content needs than the room it had: content that
            // fills the room stays as it is.
            let mut wanted = inner + (content - room);
            // Content that grows with the room (a row a few pixels too wide) would widen the
            // window for ever: once seen, the width stays.
            let seen = egui::Id::unique(("fit-room", id));
            let (last_room, last_content, mut tracking) = ctx
                .data(|d| d.get_temp::<(f32, f32, bool)>(seen))
                .unwrap_or((room.x, content.x, false));
            tracking |= room.x > last_room + 0.5
                && ((content.x - last_content) - (room.x - last_room)).abs() < 1.0;
            ctx.data_mut(|d| d.insert_temp(seen, (room.x, content.x, tracking)));
            if tracking && wanted.x > inner.x {
                wanted.x = inner.x;
            }
            if keep_height {
                wanted.y = inner.y;
            }
            let wanted = egui::vec2(
                wanted.x.round().min(monitor.x - 40.0),
                wanted.y.round().min(monitor.y - 60.0),
            );
            if (wanted - inner).abs().max_elem() > 1.0 {
                let key = egui::Id::unique(("fit-size", id));
                if ctx.data(|d| d.get_temp::<egui::Vec2>(key)) != Some(wanted) {
                    ctx.data_mut(|d| d.insert_temp(key, wanted));
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(wanted));
                }
            }
        }
        if let Some(rect) = ui.ctx().input(|i| i.viewport().outer_rect) {
            ui.ctx().data_mut(|d| {
                let p = d.get_temp_mut_or_default::<WindowPlaces>(places);
                p.last.insert(id, rect.min);
            });
        }
        !ui.ctx().input(|i| i.viewport().close_requested())
    });
    if !open {
        forget_window(ctx, places, id);
    }
    // The window goes at the next frame of the one that opened it: right away. Its close
    // button is only read when that one draws: often enough.
    if open {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    } else {
        ctx.request_repaint();
    }
    open
}

/// Whether the window `id` was resized by hand: its size changed to another than the one
/// last asked for it. Counted once `settled`, after its first frames.
fn resized_by_hand(ctx: &egui::Context, id: egui::ViewportId, settled: bool) -> bool {
    let (flag, last_key) = (
        egui::Id::unique(("fit-by-hand", id)),
        egui::Id::unique(("fit-last-inner", id)),
    );
    if ctx.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false) {
        return true;
    }
    let Some(now) = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())) else {
        return false;
    };
    let last = ctx.data(|d| d.get_temp::<egui::Vec2>(last_key));
    ctx.data_mut(|d| d.insert_temp(last_key, now));
    let asked = ctx.data(|d| d.get_temp::<egui::Vec2>(egui::Id::unique(("fit-size", id))));
    let moved = last.is_some_and(|l| (now - l).abs().max_elem() > 1.0);
    let ours = asked.is_some_and(|a| (now - a).abs().max_elem() <= 2.0);
    let by_hand = settled && moved && !ours;
    if by_hand {
        ctx.data_mut(|d| d.insert_temp(flag, true));
    }
    by_hand
}

impl MixerView {
    /// Opens an insert's window in AudioStrada, or brings it to the front.
    pub(crate) fn show_editor(&mut self, channel: Channel, id: InsertId) {
        if let Channel::Track(t) = channel {
            self.reveal = Some(t);
        }
        if self.editors.contains(&(channel, id)) {
            self.raise.push(id);
        } else {
            self.editors.push((channel, id));
            // Linux: opened over another floating window, it stayed behind it.
            if cfg!(all(unix, not(target_os = "macos"))) {
                self.raise.push(id);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn close_editors(&mut self) {
        self.editors.clear();
    }

    /// Selects the track of a window just opened. Windows stay open whatever is selected;
    /// selecting a track (a click, the arrows) brings its windows to the front, then gives
    /// the focus back to the window it was in, so the keys keep going there.
    fn follow_selection(&mut self, ctx: &egui::Context, doc: &mut Document, project: &Project) {
        let mut revealed = false;
        let opened_key = egui::Id::unique("window-opened-selects");
        if let Some(t) = self.reveal.take()
            && follows_selection(project, Channel::Track(t)).is_some()
        {
            if doc.is_track_selected(t) {
                // Selected by the click that opened the window, which would lose the focus.
                revealed = OPENED_KEEPS_FOCUS;
            } else {
                doc.select_track(t, crate::document::SelectMode::Only);
                revealed = true;
            }
            ctx.data_mut(|d| d.insert_temp(opened_key, (t, std::time::Instant::now())));
        }
        let now = ctx.input(|i| i.time);
        if let Some((viewport, at)) = self.refocus
            && now >= at
        {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            self.refocus = None;
        }
        let selection = doc.selected_tracks().to_vec();
        if selection == self.followed {
            return;
        }
        let added: Vec<TrackId> = selection
            .iter()
            .filter(|t| !self.followed.contains(t))
            .copied()
            .collect();
        self.followed = selection;
        // The mixer and the track strip both follow: the other one may have opened it.
        revealed |= OPENED_KEEPS_FOCUS
            && ctx
                .data(|d| d.get_temp::<(TrackId, std::time::Instant)>(opened_key))
                .is_some_and(|(t, at)| added.contains(&t) && at.elapsed().as_millis() < 500);
        // A window opened selects its track: that one is in front already, with the focus.
        if revealed || added.is_empty() {
            return;
        }
        let mut raised = false;
        for &(channel, id) in &self.editors {
            if matches!(channel, Channel::Track(t) if added.contains(&t)) {
                self.raise.push(id);
                raised = true;
            }
        }
        for track in project.tracks.iter().filter(|t| added.contains(&t.id)) {
            let channel = Channel::Track(track.id);
            for insert in routing::flatten(&track.inserts) {
                if let Some(plugin) = doc.player_mut().plugin(channel, insert.id)
                    && plugin.gui_open()
                {
                    plugin.raise_gui();
                    raised = true;
                }
            }
        }
        if raised {
            let focused = ctx.input(|i| {
                i.raw
                    .viewports
                    .iter()
                    .find(|(_, v)| v.focused == Some(true))
                    .map(|(id, _)| *id)
            });
            // Once the windows came up: a plugin's own window answers from its process.
            let delay = 0.15;
            self.refocus = Some((focused.unwrap_or(egui::ViewportId::ROOT), now + delay));
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay));
        }
    }

    /// Opens the plugins' own windows asked for, once each plugin is loaded; a plugin without
    /// a window this system can show (or that failed to load) gets AudioStrada's window instead.
    pub(super) fn plugin_windows(&mut self, doc: &mut Document, project: &Project) {
        for (channel, id) in std::mem::take(&mut self.open_gui) {
            let Some(insert) = routing::find_insert(project, channel, id) else {
                continue;
            };
            if let Channel::Track(t) = channel {
                self.reveal = Some(t);
            }
            if doc.player().plugin_error(id).is_some() {
                self.show_editor(channel, id);
                continue;
            }
            let title = format!(
                "{}: {}",
                owner_name(project, channel),
                effect_name(doc, &insert.effect)
            );
            let Some(plugin) = doc.player_mut().plugin(channel, id) else {
                // Still loading.
                self.open_gui.push((channel, id));
                continue;
            };
            if !plugin.has_gui() {
                self.show_editor(channel, id);
            } else if plugin.gui_open() {
                plugin.raise_gui();
            } else if let Err(e) = plugin.open_gui(&title) {
                self.error = Some(e);
                self.show_editor(channel, id);
            }
        }
    }

    pub(super) fn insert_editors(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        project: &Project,
    ) {
        if std::mem::take(&mut self.parked) {
            ctx.data_mut(|d| {
                d.get_temp_mut_or_default::<WindowPlaces>(self.places)
                    .opened
                    .clear()
            });
        }
        self.plugin_windows(doc, project);
        self.follow_selection(ctx, doc, project);
        if let Some((channel, id)) = crate::synth_editor::shot::open(ctx, doc) {
            self.show_editor(channel, id);
        }
        if let Some((channel, id)) = crate::drums_editor::shot::open(ctx, doc) {
            self.show_editor(channel, id);
        }
        if let Some((channel, id)) = crate::effect_shot::open(ctx, project) {
            self.show_editor(channel, id);
        }
        let mut closed = Vec::new();
        for (channel, id) in self.editors.clone() {
            let Some(insert) = routing::find_insert(project, channel, id) else {
                closed.push((channel, id));
                continue;
            };
            let owner = owner_name(project, channel);
            let Some(info) = audiostrada_dsp::info(&insert.effect) else {
                if !self.plugin_editor(ctx, doc, channel, insert, owner) {
                    closed.push((channel, id));
                }
                continue;
            };
            let title = format!("{owner}: {}", tr(info.name));
            let size = audiostrada_editors::window_size(info.id);
            // The rig picks its own files.
            let rig = info.id == "amp_rig";
            let raise = self.raise.contains(&id);
            let places = self.places;
            let meter = effect_editors::is_meter(info.id);
            let keys = self.editor_states.entry(id).or_default().frame.keys(!meter);
            let open = editor_window(
                ctx,
                places,
                ("insert-editor", id.0),
                &title,
                size,
                raise,
                &keys,
                |ui, fit| {
                    let state = self.editor_states.entry(id).or_default();
                    let who = effect_frame::Identity {
                        name: tr(info.name).to_owned(),
                        detail: tr(info.category).to_owned(),
                        color: crate::effect_browser::family_color(info.category),
                        dot: true,
                        presets: !meter,
                        interface: None,
                    };
                    let top = effect_frame::top(
                        ui,
                        &fit.keys,
                        doc,
                        channel,
                        insert,
                        &mut state.frame,
                        &who,
                    );
                    if let Some(bypass) = top.bypass {
                        doc.history_mut().edit(tr("Bypass insert"), |p| {
                            routing::set_bypass(p, channel, id, bypass)
                        });
                    }
                    // An instrument has no input to match, unless it listens to a sidechain.
                    if !meter && (!info.instrument || audiostrada_dsp::supports_sidechain(info.id))
                    {
                        effect_frame::bottom(
                            ui,
                            doc,
                            channel,
                            insert,
                            &mut state.matching,
                            audiostrada_dsp::supports_sidechain(info.id),
                        );
                    }
                    effect_frame::song_row(ui, doc, channel, id);
                    fit.body(ui, |ui| {
                        // The synth and Strada-Grain show their files on their own faces.
                        if !rig
                            && !info.files.is_empty()
                            && !matches!(info.id, "synth" | "drums" | "trigger" | "grain")
                        {
                            effect_files(ui, doc, channel, insert, info);
                            ui.separator();
                        }
                        let values: Vec<f32> = info
                            .params
                            .iter()
                            .map(|p| {
                                let lane = AutomationTarget::Param {
                                    insert: id,
                                    param: p.id.to_owned(),
                                };
                                doc.automation_value(channel, &lane).unwrap_or_else(|| {
                                    insert.params.get(p.id).copied().unwrap_or(p.default)
                                })
                            })
                            .collect();
                        let meters = doc
                            .player_mut()
                            .insert_meters(channel, id)
                            .unwrap_or_default();
                        let state = self.editor_states.entry(id).or_default();
                        let mut params = effect_editors::Params {
                            doc: &mut *doc,
                            channel,
                            insert: id,
                            info,
                            values,
                        };
                        effect_editors::show(ui, &mut params, &meters, state);
                    });
                },
            );
            if !open {
                closed.push((channel, id));
            }
        }
        self.editors.retain(|e| !closed.contains(e));
        // Match only lasts while its window is open.
        for (channel, id) in closed {
            doc.player_mut().set_insert_match(channel, id, false);
            doc.player_mut().set_insert_watched(channel, id, false);
            if let Some(state) = self.editor_states.get_mut(&id) {
                effect_frame::close(&mut state.frame, doc, channel, id);
                state.matching = false;
                state.synth.release(doc);
                state.drums.release(doc);
                // A chain comes back to its knobs, and its comparison stops, with the window.
                state.effects.close();
                let target = AutomationTarget::Param {
                    insert: id,
                    param: "compare".into(),
                };
                doc.player_mut()
                    .set_override(project, channel, &target, None);
                // A soloed EQ band only lasts while its window is open too.
                if state.eq.solo.take().is_some() {
                    let target = AutomationTarget::Param {
                        insert: id,
                        param: "solo".into(),
                    };
                    doc.player_mut()
                        .set_override(project, channel, &target, None);
                }
            }
        }
        self.raise.clear();
        let open: Vec<InsertId> = self.editors.iter().map(|e| e.1).collect();
        self.plugin_params.retain(|id, _| open.contains(id));
    }

    /// Generic editor of a plugin insert; returns false once closed.
    fn plugin_editor(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        channel: Channel,
        insert: &audiostrada_core::Insert,
        owner: &str,
    ) -> bool {
        let id = insert.id;
        let name = effect_name(doc, &insert.effect);
        let error = doc.player().plugin_error(id).map(str::to_owned);
        if !self.plugin_params.contains_key(&id)
            && let Some(plugin) = doc.player_mut().plugin(channel, id)
        {
            let params = plugin.params().into_iter().filter(|p| !p.hidden).collect();
            self.plugin_params.insert(id, params);
        }
        let params = self.plugin_params.get(&id).cloned().unwrap_or_default();
        let filter = self.param_filter.to_lowercase();
        let shown: Vec<&audiostrada_plugins::ParamDesc> = params
            .iter()
            .filter(|p| filter.is_empty() || p.name.to_lowercase().contains(&filter))
            .take(400)
            .collect();
        // Values and their text, read from the plugin before drawing.
        let mut rows = Vec::with_capacity(shown.len());
        let mut has_gui = false;
        let mut gui_open = false;
        let automated: Vec<Option<f32>> = shown
            .iter()
            .map(|p| {
                let lane = AutomationTarget::Param {
                    insert: id,
                    param: p.id.to_string(),
                };
                doc.automation_value(channel, &lane)
            })
            .collect();
        if let Some(plugin) = doc.player_mut().plugin(channel, id) {
            has_gui = plugin.has_gui();
            gui_open = plugin.gui_open();
            for (p, auto) in shown.iter().zip(&automated) {
                let value = auto
                    .map(f64::from)
                    .or_else(|| insert.params.get(&p.id.to_string()).map(|&v| f64::from(v)))
                    .or_else(|| plugin.param_value(p.id))
                    .unwrap_or(p.default);
                let text = plugin
                    .value_text(p.id, value)
                    .unwrap_or_else(|| format!("{value:.2}"));
                rows.push((*p, value, text));
            }
        }
        let mut toggle_gui = false;
        let title = format!("{owner}: {name}");
        let raise = self.raise.contains(&id);
        let places = self.places;
        let detail = doc
            .player()
            .plugins()
            .find(&insert.effect)
            .map_or_else(String::new, |d| {
                if d.vendor.is_empty() {
                    d.format.name().to_owned()
                } else {
                    format!("{} · {}", d.vendor, d.format.name())
                }
            });
        let loaded = error.is_none();
        let keys = self.editor_states.entry(id).or_default().frame.keys(loaded);
        let open = editor_window(
            ctx,
            places,
            ("insert-editor", id.0),
            &title,
            [640.0, 560.0],
            raise,
            &keys,
            |ui, fit| {
                let state = self.editor_states.entry(id).or_default();
                let who = effect_frame::Identity {
                    name: name.clone(),
                    detail,
                    color: egui::Color32::from_rgb(138, 147, 163),
                    dot: false,
                    presets: loaded,
                    interface: loaded.then_some(effect_frame::Interface {
                        available: has_gui,
                        open: gui_open,
                    }),
                };
                let top =
                    effect_frame::top(ui, &fit.keys, doc, channel, insert, &mut state.frame, &who);
                if let Some(bypass) = top.bypass {
                    doc.history_mut().edit(tr("Bypass insert"), |p| {
                        routing::set_bypass(p, channel, id, bypass)
                    });
                }
                toggle_gui = top.interface;
                if loaded {
                    let sidechain = doc.player_mut().has_sidechain(channel, id);
                    effect_frame::bottom(ui, doc, channel, insert, &mut state.matching, sidechain);
                    effect_frame::song_row(ui, doc, channel, id);
                }
                fit.body(ui, |ui| {
                    if let Some(error) = &error {
                        ui.colored_label(
                            ERROR,
                            trf!("This plugin cannot be loaded: {error}", error = error),
                        );
                        return;
                    }
                    filter_field(ui, &mut self.param_filter);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Grid::new(("plugin-params", id.0))
                                .num_columns(3)
                                .spacing([10.0, 4.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    for (p, current, text) in &rows {
                                        // Wide enough to read, the whole name on hover.
                                        ui.scope(|ui| {
                                            ui.set_width(150.0);
                                            ui.add(egui::Label::new(&p.name).truncate())
                                        })
                                        .inner
                                        .on_hover_text(
                                            if p.module.is_empty() {
                                                p.name.clone()
                                            } else {
                                                format!("{}\n{}", p.name, p.module)
                                            },
                                        );
                                        let mut value = *current;
                                        let mut slider =
                                            egui::Slider::new(&mut value, p.min..=p.max)
                                                .show_value(false);
                                        if p.stepped {
                                            slider = slider.step_by(1.0);
                                        }
                                        let response = ui.add_enabled(!p.read_only, slider);
                                        if response.double_clicked() {
                                            value = p.default;
                                        }
                                        ui.monospace(text);
                                        let lane = AutomationTarget::Param {
                                            insert: id,
                                            param: p.id.to_string(),
                                        };
                                        let changed = (value != *current).then_some(value as f32);
                                        automated_control(
                                            doc,
                                            channel,
                                            &lane,
                                            changed,
                                            &response,
                                            |doc, value| {
                                                doc.history_mut().edit_merged(
                                                    &format!("{name} {}", p.name),
                                                    &format!("insert:{}:{}", id.0, p.id),
                                                    |proj| {
                                                        routing::set_insert_param(
                                                            proj,
                                                            channel,
                                                            id,
                                                            &p.id.to_string(),
                                                            value,
                                                        )
                                                    },
                                                );
                                            },
                                        );
                                        learn_menu(
                                            &response,
                                            doc,
                                            channel,
                                            &lane,
                                            (p.min as f32, p.max as f32),
                                        );
                                        ui.end_row();
                                    }
                                });
                            if params.is_empty() {
                                ui.weak(tr("This plugin exposes no parameters."));
                            }
                        });
                });
            },
        );
        if toggle_gui && let Some(plugin) = doc.player_mut().plugin(channel, id) {
            if plugin.gui_open() {
                plugin.close_gui();
            } else if let Err(e) = plugin.open_gui(&title) {
                self.error = Some(e);
            }
        }
        open
    }
}

/// The field filtering a plugin's parameters, as the bars' fields.
fn filter_field(ui: &mut Ui, filter: &mut String) {
    let p = theme::current(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().rect(
        rect,
        effect_frame::radius(&p),
        effect_frame::field_fill(&p),
        egui::Stroke::new(1.0, effect_frame::button_edge(&p)),
        egui::StrokeKind::Inside,
    );
    let text = rect.shrink2(egui::vec2(10.0, 1.0));
    ui.put(
        text,
        egui::TextEdit::singleline(filter)
            .frame(egui::Frame::NONE)
            .hint_text(tr("Filter parameters"))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(text.width()),
    );
    ui.add_space(6.0);
}
