//! The main window's menu bar.

use super::*;

/// A menu button's shortcut at its right. egui draws it weak, gray on the selection's blue
/// when the button is selected: it then takes the selection's text color.
fn menu_shortcut<'a>(
    ui: &egui::Ui,
    button: egui::Button<'a>,
    label: String,
    selected: bool,
) -> egui::Button<'a> {
    if selected {
        let color = ui.visuals().selection.stroke.color;
        button.right_text(egui::RichText::new(label).color(color))
    } else {
        button.shortcut_text(label)
    }
}

impl AudioStradaApp {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut chosen = Vec::new();
        let keymap = self.prefs.keymap.clone();
        let mac = self.mac;
        let (undo, redo) = {
            let doc = self.doc.borrow();
            let h = doc.history();
            (
                h.undo_label().map(str::to_owned),
                h.redo_label().map(str::to_owned),
            )
        };
        let item = |ui: &mut egui::Ui,
                    chosen: &mut Vec<Action>,
                    action: Action,
                    text: Option<String>,
                    enabled: bool| {
            let mut button = egui::Button::new(text.unwrap_or_else(|| action.label().to_owned()));
            if let Some(label) = keymap.label(action, mac) {
                button = button.shortcut_text(label);
            }
            if ui.add_enabled(enabled, button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        // A toggle in a menu, under its command's name or `text` inside a submenu named for it.
        let toggle = |ui: &mut egui::Ui,
                      chosen: &mut Vec<Action>,
                      action: Action,
                      on: bool,
                      text: Option<&str>| {
            let mut button = egui::Button::new(text.unwrap_or(action.label())).selected(on);
            if let Some(label) = keymap.label(action, mac) {
                button = menu_shortcut(ui, button, label, on);
            }
            if ui.add(button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        let check = |ui: &mut egui::Ui, chosen: &mut Vec<Action>, action: Action, on: bool| {
            let mut button = egui::Button::new(action.label()).selected(on);
            if let Some(label) = keymap.label(action, mac) {
                button = menu_shortcut(ui, button, label, on);
            }
            if ui.add(button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        let mut open_recent = None;
        let mut open_audio = false;
        // Roomier than egui's menu bar, so the hovered title stands in a pill.
        let roomy = |style: &mut egui::Style| {
            egui::containers::menu::menu_style(style);
            style.spacing.button_padding = egui::vec2(9.0, 4.0);
            style.spacing.item_spacing.x = 2.0;
        };
        egui::MenuBar::new().style(roomy).ui(ui, |ui| {
            ui.menu_button(tr("File"), |ui| {
                item(ui, &mut chosen, Action::NewProject, None, true);
                item(ui, &mut chosen, Action::NewFromTemplate, None, true);
                item(ui, &mut chosen, Action::OpenProject, None, true);
                ui.menu_button(tr("Open recent"), |ui| {
                    if self.recent.is_empty() {
                        ui.weak(tr("No recent projects"));
                    }
                    for file in &self.recent {
                        if ui.button(file.display().to_string()).clicked() {
                            open_recent = Some(file.clone());
                            ui.close();
                        }
                    }
                });
                ui.menu_button(tr("Tabs"), |ui| {
                    for action in [
                        Action::NewProjectTab,
                        Action::OpenProjectInTab,
                        Action::NextTab,
                        Action::PreviousTab,
                        Action::CloseTab,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::Save, None, true);
                item(ui, &mut chosen, Action::SaveAs, None, true);
                item(ui, &mut chosen, Action::SaveAsTemplate, None, true);
                item(ui, &mut chosen, Action::ProjectVersions, None, true);
                ui.separator();
                ui.menu_button(tr("Import"), |ui| {
                    item(ui, &mut chosen, Action::ImportAudio, None, true);
                    item(ui, &mut chosen, Action::ImportMidi, None, true);
                    item(ui, &mut chosen, Action::ImportDawProject, None, true);
                });
                ui.menu_button(tr("Export"), |ui| {
                    item(ui, &mut chosen, Action::Export, None, true);
                    item(ui, &mut chosen, Action::ExportMidi, None, true);
                    item(ui, &mut chosen, Action::ExportDawProject, None, true);
                });
                ui.menu_button(tr("Project files"), |ui| {
                    item(ui, &mut chosen, Action::CollectMedia, None, true);
                    item(ui, &mut chosen, Action::ArchiveProject, None, true);
                });
                ui.separator();
                item(ui, &mut chosen, Action::Quit, None, true);
            });
            ui.menu_button(tr("Edit"), |ui| {
                let text = undo.as_ref().map(|l| trf!("Undo {action}", action = l));
                item(ui, &mut chosen, Action::Undo, text, undo.is_some());
                let text = redo.as_ref().map(|l| trf!("Redo {action}", action = l));
                item(ui, &mut chosen, Action::Redo, text, redo.is_some());
                ui.separator();
                for action in [
                    Action::Cut,
                    Action::Copy,
                    Action::Paste,
                    Action::Duplicate,
                    Action::Delete,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                item(ui, &mut chosen, Action::SelectAll, None, true);
                item(ui, &mut chosen, Action::Deselect, None, true);
                ui.menu_button(tr("Selection"), |ui| {
                    for action in [
                        Action::RangeFromClips,
                        Action::RangeFromLoop,
                        Action::RangeAllTracks,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::Split, None, true);
                ui.menu_button(tr("Nudge"), |ui| {
                    item(ui, &mut chosen, Action::NudgeLeft, None, true);
                    item(ui, &mut chosen, Action::NudgeRight, None, true);
                });
                ui.menu_button(tr("Whole project"), |ui| {
                    for action in [
                        Action::CropToSelection,
                        Action::RemoveSection,
                        Action::ClearSection,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                ui.menu_button(tr("Tools"), |ui| {
                    let tool = self.views.borrow().timeline.tool;
                    for t in crate::timeline::Tool::ALL {
                        check(ui, &mut chosen, t.action(), tool == t);
                    }
                });
                ui.menu_button(tr("Edit mode and grid"), |ui| {
                    for (action, mode) in [
                        (Action::ModeSlip, EditMode::Slip),
                        (Action::ModeShuffle, EditMode::Shuffle),
                        (Action::ModeGrid, EditMode::Grid),
                    ] {
                        check(ui, &mut chosen, action, self.edit.mode == mode);
                    }
                    ui.separator();
                    check(ui, &mut chosen, Action::ToggleSnap, self.edit.snap);
                    item(ui, &mut chosen, Action::GridFiner, None, true);
                    item(ui, &mut chosen, Action::GridCoarser, None, true);
                });
                ui.separator();
                item(ui, &mut chosen, Action::Preferences, None, true);
            });
            ui.menu_button(tr("Clip"), |ui| {
                item(ui, &mut chosen, Action::NewMidiClip, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Fades, None, true);
                for action in [Action::Heal, Action::Consolidate, Action::StripSilence] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                item(ui, &mut chosen, Action::ProcessClips, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Quantize, None, true);
            });
            ui.menu_button(tr("Track"), |ui| {
                ui.menu_button(tr("Add"), |ui| {
                    for action in [
                        Action::AddTrack,
                        Action::AddStereoTrack,
                        Action::AddInstrumentTrack,
                        Action::AddDrumTrack,
                        Action::AddBus,
                        Action::AddVca,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                    ui.separator();
                    item(ui, &mut chosen, Action::AddTracks, None, true);
                    item(ui, &mut chosen, Action::AddFromTemplate, None, true);
                });
                ui.separator();
                ui.label(egui::RichText::new(tr("Selected tracks")).small().weak());
                for action in [
                    Action::DuplicateTracks,
                    Action::DeleteTracks,
                    Action::RouteToNewBus,
                    Action::GroupTracks,
                    Action::SaveTracksAsTemplate,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.menu_button(tr("Express Mix"), |ui| {
                    for action in [
                        Action::CleanUpTracks,
                        Action::BringOutTracks,
                        Action::PrepareTracks,
                        Action::RemovePreparation,
                        Action::ToggleExpressMix,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                for action in [Action::MuteTracks, Action::SoloTracks, Action::ArmTracks] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.menu_button(tr("Move and select"), |ui| {
                    for action in [
                        Action::MoveTrackUp,
                        Action::MoveTrackDown,
                        Action::SelectPreviousTrack,
                        Action::SelectNextTrack,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Playlists"), |ui| {
                    for action in [Action::NewPlaylist, Action::NextPlaylist] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::ToggleGroups, None, true);
            });
            ui.menu_button(tr("Transport"), |ui| {
                for action in [
                    Action::PlayPause,
                    Action::Stop,
                    Action::Panic,
                    Action::Record,
                    Action::GoToStart,
                    Action::GoToEnd,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                ui.menu_button(tr("Loop and punch"), |ui| {
                    item(ui, &mut chosen, Action::ToggleLoop, None, true);
                    item(ui, &mut chosen, Action::LoopSelection, None, true);
                    ui.separator();
                    item(ui, &mut chosen, Action::TogglePunch, None, true);
                });
                ui.menu_button(tr("Markers"), |ui| {
                    for action in [
                        Action::AddMarker,
                        Action::PreviousMarker,
                        Action::NextMarker,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Transients"), |ui| {
                    item(ui, &mut chosen, Action::PreviousTransient, None, true);
                    item(ui, &mut chosen, Action::NextTransient, None, true);
                });
                ui.menu_button(tr("Metronome"), |ui| {
                    item(ui, &mut chosen, Action::ToggleMetronome, None, true);
                    item(ui, &mut chosen, Action::MetronomeSettings, None, true);
                });
                item(ui, &mut chosen, Action::FollowSync, None, true);
                item(
                    ui,
                    &mut chosen,
                    Action::ToggleLink,
                    None,
                    crate::link::AVAILABLE,
                );
                ui.menu_button(tr("Reference track"), |ui| {
                    item(ui, &mut chosen, Action::ListenToReference, None, true);
                    item(ui, &mut chosen, Action::ReferenceTrack, None, true);
                });
                ui.separator();
                let low = self.doc.borrow().player().low_latency();
                check(ui, &mut chosen, Action::LowLatency, low);
            });
            ui.menu_button(tr("View"), |ui| {
                ui.menu_button(tr("Panels"), |ui| {
                    for pane in Pane::ALL {
                        let action = match pane {
                            Pane::Timeline => Action::ShowTimeline,
                            Pane::Mixer => Action::ShowMixer,
                            Pane::Browser => Action::ShowBrowser,
                            Pane::Inspector => Action::ShowInspector,
                            Pane::Markers => Action::ShowMarkers,
                            Pane::PianoRoll => Action::ShowPianoRoll,
                            Pane::Rack => Action::ShowRack,
                            Pane::Strip => Action::ShowStrip,
                        };
                        check(
                            ui,
                            &mut chosen,
                            action,
                            layout::is_visible(&self.tree, pane)
                                || self.shown_detached().contains(&pane),
                        );
                    }
                });
                ui.menu_button(tr("Layout"), |ui| {
                    for (action, name) in [
                        (Action::LayoutClassic, "Classic"),
                        (Action::LayoutStrip, "Strip at the left"),
                        (Action::LayoutUncluttered, "Uncluttered"),
                    ] {
                        item(ui, &mut chosen, action, Some(tr(name).to_owned()), true);
                    }
                    ui.separator();
                    let two = screens::monitors(ui.ctx()).len() > 1;
                    let name = tr("Mixer on the second screen").to_owned();
                    item(ui, &mut chosen, Action::LayoutTwoScreens, Some(name), two);
                });
                check(
                    ui,
                    &mut chosen,
                    Action::DetachPianoRoll,
                    self.detached.contains(&Pane::PianoRoll),
                );
                ui.separator();
                ui.menu_button(tr("Mixer"), |ui| {
                    let (compact, left) = {
                        let views = self.views.borrow();
                        (views.mixer.compact, views.mixer.master_left)
                    };
                    let detached = self.detached.contains(&Pane::Mixer);
                    toggle(
                        ui,
                        &mut chosen,
                        Action::DetachMixer,
                        detached,
                        Some(tr("In its own window")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::CompactMixer,
                        compact,
                        Some(tr("Compact")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::MasterOnLeft,
                        left,
                        Some(tr("Master on the left")),
                    );
                });
                ui.menu_button(tr("Transport"), |ui| {
                    let (bottom, large) = (self.prefs.transport_bottom, self.prefs.transport_large);
                    toggle(
                        ui,
                        &mut chosen,
                        Action::TransportAtBottom,
                        bottom,
                        Some(tr("At the bottom")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::LargeTransport,
                        large,
                        Some(tr("Large")),
                    );
                });
                let master = self.views.borrow().timeline.show_master;
                check(ui, &mut chosen, Action::MasterTrack, master);
                let tempo = self.views.borrow().timeline.show_tempo;
                check(ui, &mut chosen, Action::TempoLane, tempo);
                let follow = self.prefs.follow_playhead;
                check(ui, &mut chosen, Action::FollowPlayhead, follow);
                check(
                    ui,
                    &mut chosen,
                    Action::ToggleFullscreen,
                    fullscreen(ui.ctx()),
                );
                ui.separator();
                ui.menu_button(tr("Zoom"), |ui| {
                    for action in [
                        Action::ZoomIn,
                        Action::ZoomOut,
                        Action::ZoomToSelection,
                        Action::ZoomToFit,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Track height"), |ui| {
                    item(ui, &mut chosen, Action::TallerTracks, None, true);
                    item(ui, &mut chosen, Action::ShorterTracks, None, true);
                });
                ui.menu_button(tr("Waveforms"), |ui| {
                    for action in [
                        Action::WaveformZoomIn,
                        Action::WaveformZoomOut,
                        Action::WaveformZoomReset,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::CommandPalette, None, true);
            });
            for extension in &mut self.views.borrow_mut().extensions {
                if let Some(title) = extension.menu_title() {
                    let doc = &self.doc;
                    ui.menu_button(title, |ui| extension.menu(ui, &mut doc.borrow_mut()));
                }
            }
            ui.menu_button(tr("Help"), |ui| {
                item(ui, &mut chosen, Action::Manual, None, true);
                item(ui, &mut chosen, Action::WhatsNew, None, true);
                item(ui, &mut chosen, Action::CheckUpdates, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::KeyboardShortcuts, None, true);
                item(ui, &mut chosen, Action::CommandPalette, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::ReportIssue, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Assistants, None, true);
                item(ui, &mut chosen, Action::Setup, None, true);
                item(ui, &mut chosen, Action::License, None, true);
                item(ui, &mut chosen, Action::About, None, true);
            });
            ui.add_space(16.0);
            if let Some(stream) = self.host.stream() {
                let info = stream.info();
                let text = format!(
                    "{} · {} Hz · {:.1} ms",
                    info.backend,
                    info.sample_rate,
                    info.buffer_latency_ms()
                );
                let label =
                    egui::Label::new(egui::RichText::new(text).weak()).sense(egui::Sense::click());
                open_audio |= ui.add(label).on_hover_text(tr("Audio settings")).clicked();
            } else if let Some(error) = self.host.error() {
                open_audio |= ui.colored_label(settings::ERROR, error).clicked();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let version = concat!("AudioStrada ", env!("CARGO_PKG_VERSION"));
                ui.label(egui::RichText::new("AudioStrada").strong().size(15.0))
                    .on_hover_text(version);
                // Right to left: the logo goes before the name.
                let (mark, response) =
                    ui.allocate_exact_size(egui::vec2(18.0, 16.5), egui::Sense::hover());
                paint_logo(ui.painter(), mark);
                response.on_hover_text(version);
                ui.add_space(6.0);
                // The AI assistants: lit while they may drive AudioStrada.
                let listening = self.control.as_ref().map(|c| c.port);
                let (rect, robot) =
                    ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
                let p = theme::current(ui);
                if robot.hovered() {
                    ui.painter().rect_filled(rect, 5.0, p.hover);
                }
                let ink = if listening.is_some() {
                    theme::PLAY
                } else if robot.hovered() {
                    p.text
                } else {
                    p.text.gamma_multiply(0.7)
                };
                theme::paint_icon(ui.painter(), rect.shrink(3.0), theme::Icon::Robot, ink);
                let hint = match listening {
                    Some(port) => trf!(
                        "AI assistants: on (port {port}). Click to set them up",
                        port = port
                    ),
                    None => tr("AI assistants: off. Click to connect Claude or another assistant")
                        .to_owned(),
                };
                if robot.on_hover_text(hint).clicked() {
                    self.assistants_window.open();
                }
                if let Some(release) = &self.updates.found {
                    let text = trf!("Version {version} available", version = release.version);
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new(text).small().strong(),
                        ))
                        .on_hover_text(self.coverage(release))
                        .clicked()
                    {
                        self.update_window.open();
                    }
                }
                if self.license.evaluation() {
                    let badge = egui::Button::new(
                        egui::RichText::new(tr("Evaluation"))
                            .small()
                            .strong()
                            .color(theme::RECORD),
                    )
                    .stroke(egui::Stroke::new(1.0, theme::RECORD))
                    .corner_radius(8.0);
                    if ui
                        .add(badge)
                        .on_hover_text(tr("This copy has no license: see the License window"))
                        .clicked()
                    {
                        self.license_window.open();
                    }
                }
            });
        });
        if open_audio {
            self.preferences.open_audio();
        }
        if let Some(file) = open_recent {
            self.open(ui.ctx(), file, false);
        }
        chosen
    }
}
