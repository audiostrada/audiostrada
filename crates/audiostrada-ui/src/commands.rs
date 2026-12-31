//! The application's commands: what each `Action` does, and showing the panel it needs.

use super::*;
use crate::templates::Kind;

impl AudioStradaApp {
    /// Runs a user command, whatever triggered it (menu, shortcut, palette, button).
    pub(super) fn run(&mut self, ctx: &egui::Context, action: Action) {
        // Something on the system clipboard, so that Ctrl+V reaches the application.
        if matches!(action, Action::Copy | Action::Cut) {
            ctx.copy_text(tr("AudioStrada clips").to_owned());
        }
        match action {
            Action::NewProject => self.request(ctx, Pending::New),
            Action::OpenProject => dialogs::start(ctx, "open-project", dialogs::pick_project),
            Action::NewProjectTab => {
                let doc = self.fresh();
                self.add_tab(doc);
            }
            Action::NewFromTemplate => template_window::choose(ctx, Kind::Project),
            Action::SaveAsTemplate => {
                template_window::save(ctx, Kind::Project, &mut self.doc.borrow_mut());
            }
            Action::OpenProjectInTab => {
                dialogs::start(ctx, "open-project-tab", dialogs::pick_project);
            }
            Action::CloseTab => self.close_tab(ctx, self.current),
            Action::NextTab => self.cycle_tab(1),
            Action::PreviousTab => self.cycle_tab(-1),
            Action::Save => {
                self.save(ctx, false);
            }
            Action::SaveAs => {
                self.save(ctx, true);
            }
            Action::ProjectVersions => versions_window::open(ctx),
            Action::CollectMedia => {
                let mut doc = self.doc.borrow_mut();
                let message = match doc.collect_media() {
                    Ok(0) => tr("Everything the project uses is already in its folder").to_owned(),
                    Ok(n) => trf!("{count} file(s) copied into the project folder", count = n),
                    Err(e) => trf!("Cannot collect the media: {error}", error = e),
                };
                doc.notify(message);
            }
            Action::ArchiveProject => {
                // A project never saved is saved first: the archive is made from its folder.
                if self.doc.borrow().paths().is_none() {
                    self.save_then(ctx, AfterSave::Archive);
                    return;
                }
                let name = self.doc.borrow().title().trim_end_matches(" *").to_owned();
                dialogs::start(ctx, "archive", move || dialogs::save_archive(&name));
            }
            Action::ImportAudio => dialogs::start(ctx, "import-audio", dialogs::pick_audio_files),
            Action::Export => self.export.open(),
            Action::ImportMidi => dialogs::start(ctx, "import-midi", dialogs::pick_midi_file),
            Action::ExportMidi => {
                let name = self.doc.borrow().project().name.clone();
                dialogs::start(ctx, "export-midi", move || dialogs::save_midi_file(&name));
            }
            Action::ImportDawProject => {
                dialogs::start(ctx, "open-project", dialogs::pick_other_project);
            }
            Action::ExportDawProject => {
                let name = self.doc.borrow().project().name.clone();
                dialogs::start(ctx, "export-dawproject", move || {
                    dialogs::save_dawproject(&name)
                });
            }
            Action::Quit => self.quit(ctx),
            Action::Undo => {
                self.doc.borrow_mut().history_mut().undo();
            }
            Action::Redo => {
                self.doc.borrow_mut().history_mut().redo();
            }
            Action::PlayPause => {
                let mut doc = self.doc.borrow_mut();
                if doc.player().engine().playing() {
                    doc.player_mut().engine_mut().stop();
                    if self.prefs.return_on_stop && doc.recording().is_none() {
                        doc.player_mut().locate(self.play_start);
                    }
                } else {
                    self.play_start = doc.player().position();
                    doc.player_mut().engine_mut().play();
                }
            }
            Action::Stop => {
                let mut doc = self.doc.borrow_mut();
                // Effects ring out after a stop; stopping again silences them.
                if doc.player().engine().playing() {
                    doc.player_mut().engine_mut().stop();
                } else {
                    doc.player_mut().engine_mut().flush();
                }
                doc.player_mut().locate(0);
            }
            Action::Panic => {
                self.doc.borrow_mut().player_mut().panic();
                let mut views = self.views.borrow_mut();
                views.piano.release_preview();
                views.timeline.note_piano_any().release_preview();
            }
            Action::GoToStart => {
                self.doc.borrow_mut().player_mut().locate(0);
                self.views.borrow_mut().timeline.reveal = true;
            }
            Action::GoToEnd => {
                let mut doc = self.doc.borrow_mut();
                let end = doc.project().length();
                doc.player_mut().locate(end);
                self.views.borrow_mut().timeline.reveal = true;
            }
            Action::ToggleMetronome => {
                self.doc
                    .borrow_mut()
                    .set_metronome(|m| m.enabled = !m.enabled);
            }
            Action::FollowSync => {
                let sync = &mut self.prefs.sync;
                if sync.leader.is_none() {
                    let text = tr("Choose the device to follow in Preferences › MIDI.");
                    self.doc.borrow_mut().notify(text.to_owned());
                } else {
                    sync.following = !sync.following;
                    self.prefs.link.on &= !self.prefs.sync.following;
                    self.ui_changed();
                }
            }
            Action::ToggleLink => self.toggle_link(),
            Action::MetronomeSettings => crate::metronome_window::open(ctx),
            Action::ListenToReference => reference_window::toggle(ctx, &mut self.doc.borrow_mut()),
            Action::LowLatency => {
                let mut doc = self.doc.borrow_mut();
                let on = !doc.player().low_latency();
                doc.player_mut().set_low_latency(on);
                doc.notify(if on {
                    tr(
                        "Low latency mode: effects adding more than 1 ms on the master and on \
                        the folders of the tracks being played are bypassed",
                    )
                    .into()
                } else {
                    tr("Low latency mode off").into()
                });
            }
            Action::ReferenceTrack => reference_window::open(ctx),
            Action::ToggleLoop => {
                // On over the loop kept, else the selection, else the whole project.
                let selection = self
                    .views
                    .borrow()
                    .timeline
                    .range
                    .as_ref()
                    .map(|r| (r.start, r.end));
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let on = project.looping().is_none();
                let range = project
                    .loop_range
                    .or(selection)
                    .unwrap_or((0, project.length().max(1)));
                doc.history_mut()
                    .edit(if on { tr("Loop on") } else { tr("Loop off") }, |p| {
                        p.loop_range = Some(range);
                        p.loop_off = !on;
                    });
            }
            Action::Manual => {
                let page = if i18n::is_french() {
                    "fr/manual/"
                } else {
                    "manual/"
                };
                ctx.open_url(egui::OpenUrl::new_tab(audiostrada_license::link(page)));
            }
            Action::WhatsNew => self.whats_new.open(),
            Action::CheckUpdates => self.check_updates(),
            Action::KeyboardShortcuts => self.preferences.open_keyboard(),
            Action::About => self.about = true,
            Action::License => self.license_window.open(),
            Action::ReportIssue => self.feedback.open(),
            Action::Assistants => self.assistants_window.open(),
            Action::Setup => self.setup.open(ctx),
            Action::AddVca => mixer::add_vca(&mut self.doc.borrow_mut()),
            Action::AddBus => mixer::add_bus(&mut self.doc.borrow_mut()),
            Action::CleanUpTracks | Action::BringOutTracks | Action::PrepareTracks => {
                let mode = match action {
                    Action::CleanUpTracks => prepare_window::Mode::Clean,
                    Action::BringOutTracks => prepare_window::Mode::BringOut,
                    _ => prepare_window::Mode::Both,
                };
                let mut tracks = self.doc.borrow().selected_tracks().to_vec();
                // Nothing selected: the whole song.
                if tracks.is_empty() {
                    tracks = prepare_window::every_track(&self.doc.borrow());
                }
                prepare_window::request(ctx, &tracks, mode);
            }
            Action::ToggleExpressMix => self.prepare.switch(&mut self.doc.borrow_mut()),
            Action::RemovePreparation => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                doc.history_mut().edit(tr("Remove the Express Mix"), |p| {
                    for t in tracks {
                        audiostrada_core::prepare::unprepare(p, t);
                    }
                    audiostrada_core::prepare::tidy_space(p);
                });
            }
            Action::RouteToNewBus => {
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let tracks: Vec<audiostrada_core::TrackId> = doc
                    .selected_tracks()
                    .iter()
                    .copied()
                    .filter(|&t| project.track(t).is_some_and(|t| t.kind.carries_audio()))
                    .collect();
                if tracks.is_empty() {
                    doc.notify(tr("Select the tracks to route to a new bus").into());
                } else if let Err(e) = mixer::route_to_new_bus(&mut doc, &tracks) {
                    doc.notify(e);
                }
            }
            Action::GroupTracks => mixer::group_selection(&mut self.doc.borrow_mut()),
            Action::ToggleGroups => {
                let mut doc = self.doc.borrow_mut();
                let off = !doc.project().groups_off;
                doc.history_mut().modify_unrecorded(|p| p.groups_off = off);
                doc.notify(if off {
                    tr("Groups off: every track behaves on its own").into()
                } else {
                    tr("Groups on").into()
                });
            }
            Action::DuplicateTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                let mut copies = Vec::new();
                doc.history_mut().edit(tr("Duplicate track"), |p| {
                    copies = audiostrada_core::edit::duplicate_tracks(p, &tracks);
                });
                if !copies.is_empty() {
                    doc.set_track_selection(copies);
                }
            }
            Action::DeleteTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                if !tracks.is_empty() {
                    doc.history_mut().edit(tr("Delete track"), |p| {
                        for &t in &tracks {
                            p.remove_track(t);
                        }
                        p.prune_sources();
                    });
                }
            }
            Action::SelectPreviousTrack | Action::SelectNextTrack => {
                let mut doc = self.doc.borrow_mut();
                let order: Vec<audiostrada_core::TrackId> =
                    audiostrada_core::routing::visible_tracks(doc.project())
                        .into_iter()
                        .map(|(i, _)| doc.project().tracks[i].id)
                        .collect();
                let current = doc
                    .focused_track()
                    .and_then(|f| order.iter().position(|&t| t == f));
                let next = match (current, action == Action::SelectNextTrack) {
                    (Some(i), true) => (i + 1).min(order.len().saturating_sub(1)),
                    (Some(i), false) => i.saturating_sub(1),
                    (None, _) => 0,
                };
                if let Some(&t) = order.get(next) {
                    doc.select_track(t, document::SelectMode::Only);
                }
            }
            Action::MuteTracks | Action::SoloTracks | Action::ArmTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                let Some(&first) = tracks.first() else {
                    return;
                };
                let Some(track) = doc.project().track(first) else {
                    return;
                };
                let (link, on, label) = match action {
                    Action::MuteTracks => (
                        audiostrada_core::groups::Link::Mute,
                        !track.mute,
                        tr("Mute"),
                    ),
                    Action::SoloTracks => (
                        audiostrada_core::groups::Link::Solo,
                        !track.solo,
                        tr("Solo"),
                    ),
                    _ => (audiostrada_core::groups::Link::Arm, !track.armed, "Arm"),
                };
                let apply = |p: &mut audiostrada_core::Project| {
                    for &t in &tracks {
                        audiostrada_core::groups::set_switch(p, t, link, on);
                    }
                };
                // Arming is not an edit of the song, as with the R buttons.
                if link == audiostrada_core::groups::Link::Arm {
                    doc.history_mut().modify_unrecorded(apply);
                } else {
                    doc.history_mut().edit(label, apply);
                }
            }
            Action::MoveTrackUp | Action::MoveTrackDown => {
                let focused = self.doc.borrow().focused_track();
                if let Some(track) = focused {
                    let up = action == Action::MoveTrackUp;
                    self.doc
                        .borrow_mut()
                        .history_mut()
                        .edit(tr("Move track"), |p| {
                            audiostrada_core::routing::move_track(p, track, up)
                        });
                }
            }
            Action::AddInstrumentTrack | Action::AddDrumTrack => {
                let mut doc = self.doc.borrow_mut();
                let n = doc.project().tracks.len() + 1;
                // The drum machine comes in at once; an instrument track opens the browser on
                // the instruments, to pick one (the built-in synth or a plugin).
                let drums = action == Action::AddDrumTrack;
                let (label, name) = if drums {
                    (tr("Add drum machine track"), trf!("Drums {n}", n = n))
                } else {
                    (tr("Add instrument track"), trf!("Instrument {n}", n = n))
                };
                let mut created = None;
                let at = add_tracks::below_selection(&doc);
                doc.history_mut().edit(label, |p| {
                    let t = p.add_track(&name);
                    if drums {
                        audiostrada_core::routing::add_insert(
                            p,
                            audiostrada_core::routing::Channel::Track(t),
                            "drums",
                            Default::default(),
                        );
                    }
                    add_tracks::place(p, &[t], at);
                    created = Some(t);
                });
                if let Some(t) = created {
                    doc.select_track(t, document::SelectMode::Only);
                    if !drums {
                        drop(doc);
                        self.views.borrow_mut().mixer.choose_instrument(t, false);
                    }
                }
            }
            Action::NewMidiClip => {
                self.views.borrow_mut().timeline.new_midi_clip(None);
            }
            Action::Quantize => {
                let mut views = self.views.borrow_mut();
                let views = &mut *views;
                // The note editor's notes while it is open, else the panel's.
                let piano = if views.timeline.note_editor_open() {
                    views.timeline.note_piano_any()
                } else {
                    &mut views.piano
                };
                piano.quantize(&self.edit);
            }
            Action::AddTrack | Action::AddStereoTrack => {
                let mut doc = self.doc.borrow_mut();
                let at = add_tracks::below_selection(&doc);
                add_tracks::add_one(&mut doc, action == Action::AddStereoTrack, at);
            }
            Action::AddTracks => {
                let at = add_tracks::below_selection(&self.doc.borrow());
                add_tracks::open(ctx, at);
            }
            Action::AddFromTemplate => template_window::choose(ctx, Kind::Tracks),
            Action::SaveTracksAsTemplate => {
                template_window::save(ctx, Kind::Tracks, &mut self.doc.borrow_mut());
            }
            Action::ModeSlip => self.edit.mode = EditMode::Slip,
            Action::ModeShuffle => self.edit.mode = EditMode::Shuffle,
            Action::ModeGrid => self.edit.mode = EditMode::Grid,
            Action::ToggleSnap => self.edit.snap = !self.edit.snap,
            Action::GridFiner => self.edit.grid = self.edit.grid.finer(),
            Action::GridCoarser => self.edit.grid = self.edit.grid.coarser(),
            Action::ShowTimeline
            | Action::ShowMixer
            | Action::ShowBrowser
            | Action::ShowInspector
            | Action::ShowMarkers
            | Action::ShowPianoRoll
            | Action::ShowRack
            | Action::ShowStrip => {
                if let Some(pane) = Pane::from_action(action) {
                    if self.detached.contains(&pane) {
                        // Opens or brings its window forward; Detach docks it back.
                        self.hidden.retain(|p| *p != pane);
                        let window = pane_window(pane);
                        ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Focus);
                    } else {
                        layout::toggle(&mut self.tree, pane);
                        self.fit_strip |=
                            pane == Pane::Strip && layout::is_visible(&self.tree, pane);
                        self.ui_changed();
                    }
                }
            }
            Action::RevealRack => self.reveal(ctx, Pane::Rack),
            Action::TransportAtBottom => {
                self.prefs.transport_bottom = !self.prefs.transport_bottom;
                self.ui_changed();
            }
            Action::LargeTransport => {
                self.prefs.transport_large = !self.prefs.transport_large;
                self.ui_changed();
            }
            Action::FollowPlayhead => {
                self.prefs.follow_playhead = !self.prefs.follow_playhead;
                set_follow_playhead(ctx, self.prefs.follow_playhead);
                self.ui_changed();
            }
            Action::MasterTrack => {
                let shown = {
                    let mut views = self.views.borrow_mut();
                    views.timeline.show_master = !views.timeline.show_master;
                    views.timeline.show_master
                };
                self.prefs.timeline_master = shown;
                self.ui_changed();
            }
            Action::TempoLane => {
                let shown = {
                    let mut views = self.views.borrow_mut();
                    views.timeline.show_tempo = !views.timeline.show_tempo;
                    views.timeline.show_tempo
                };
                self.prefs.timeline_tempo = shown;
                self.ui_changed();
            }
            Action::MasterOnLeft => {
                let left = {
                    let mut views = self.views.borrow_mut();
                    views.mixer.master_left = !views.mixer.master_left;
                    views.mixer.master_left
                };
                self.prefs.master_left = left;
                self.ui_changed();
            }
            Action::CompactMixer => {
                let compact = {
                    let mut views = self.views.borrow_mut();
                    views.mixer.compact = !views.mixer.compact;
                    views.mixer.compact
                };
                self.prefs.mixer_compact = compact;
                self.ui_changed();
            }
            Action::DetachMixer | Action::DetachPianoRoll => {
                let pane = if action == Action::DetachMixer {
                    Pane::Mixer
                } else {
                    Pane::PianoRoll
                };
                if self.detached.contains(&pane) {
                    self.reattach(pane);
                } else {
                    self.detach(pane);
                }
            }
            Action::ReduceLatency => self.reduce_latency(),
            Action::LayoutClassic | Action::LayoutStrip | Action::LayoutUncluttered => {
                let start = match action {
                    Action::LayoutStrip => layout::Start::Strip,
                    Action::LayoutUncluttered => layout::Start::Focus,
                    _ => layout::Start::Classic,
                };
                self.arrange(setup_window::Arrangement::One(start), None);
            }
            Action::LayoutTwoScreens => {
                let window = setup_window::mixer_window(&screens::monitors(ctx), ctx);
                self.arrange(setup_window::Arrangement::TwoScreens, window);
            }
            Action::ToggleFullscreen => {
                // Follows the main window; detached panels (mixer, piano roll) go with it, each
                // on its own screen.
                let on = !fullscreen(ctx);
                let windows = std::iter::once(egui::ViewportId::ROOT)
                    .chain(self.shown_detached().into_iter().map(pane_window));
                for window in windows {
                    #[cfg(target_os = "macos")]
                    if window != egui::ViewportId::ROOT
                        && let Some(title) = windowing::title_of(ctx, window)
                    {
                        audiostrada_plugins::window::fill_the_screen(&title, on);
                    }
                    ctx.send_viewport_cmd_to(window, screens::fullscreen(ctx, window, on));
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    let panels = self.shown_detached().into_iter();
                    let titles = std::iter::once(None)
                        .chain(panels.map(|p| Some(pane_window_title(p))))
                        .filter(|_| !on);
                    audiostrada_plugins::window::leaving_full_screen(titles.collect());
                }
            }
            Action::CommandPalette => self.palette.open(),
            Action::Preferences => self.preferences.open(),
            Action::Record => {
                let inputs = self.host.stream().map_or(0, |s| s.info().inputs as usize);
                let mut doc = self.doc.borrow_mut();
                if doc.recording().is_some() {
                    doc.stop_recording();
                } else if let Err(e) = doc.start_recording(inputs, self.prefs.record_offset) {
                    self.error = Some(e);
                }
            }
            Action::TogglePunch => {
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let range = match (project.punch_range, project.loop_range) {
                    (Some(_), _) => None,
                    (None, Some(range)) => Some(range),
                    (None, None) => {
                        let (tempo, rate) = (&project.tempo, project.sample_rate);
                        let from = doc.player().position();
                        let beat = tempo.sample_to_beat(from, rate);
                        let bars = 4.0 * tempo.signature_at_beat(beat).beats_per_bar();
                        Some((from, tempo.beat_to_sample(beat + bars, rate)))
                    }
                };
                let label = if range.is_some() {
                    tr("Punch on")
                } else {
                    tr("Punch off")
                };
                doc.history_mut().edit(label, |p| p.punch_range = range);
            }
            Action::Delete
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.delete_selected()) => {}
            Action::SelectAll if self.views.borrow_mut().notes().is_some() => {
                if let Some(p) = self.views.borrow_mut().notes() {
                    p.select_all();
                }
            }
            Action::Copy if self.views.borrow_mut().notes().is_some_and(|p| p.copy()) => {}
            Action::Cut if self.views.borrow_mut().notes().is_some_and(|p| p.cut()) => {}
            Action::Paste if self.views.borrow_mut().notes().is_some() => {
                let at = self.doc.borrow().player().position();
                if let Some(p) = self.views.borrow_mut().notes() {
                    p.paste(&self.edit, at);
                }
            }
            Action::Duplicate
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.duplicate()) => {}
            Action::NudgeLeft | Action::NudgeRight
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.nudge(&self.edit, action == Action::NudgeRight)) => {}
            Action::SelectAll
            | Action::Deselect
            | Action::Copy
            | Action::Cut
            | Action::Paste
            | Action::Delete
            | Action::Split
            | Action::Duplicate
            | Action::NudgeLeft
            | Action::NudgeRight
            | Action::LoopSelection
            | Action::AddMarker
            | Action::NextMarker
            | Action::PreviousMarker
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::ZoomToFit
            | Action::ZoomToSelection
            | Action::Fades
            | Action::NextTransient
            | Action::PreviousTransient
            | Action::ToolSmart
            | Action::ToolRange
            | Action::ToolSplit
            | Action::ToolErase
            | Action::ToolMute
            | Action::AutomationEditor
            | Action::NoteEditor
            | Action::AudioEditor
            | Action::TallerTracks
            | Action::ShorterTracks
            | Action::Heal
            | Action::Consolidate
            | Action::StripSilence
            | Action::ProcessClips
            | Action::CropToSelection
            | Action::RangeFromClips
            | Action::RangeFromLoop
            | Action::RangeAllTracks
            | Action::RemoveSection
            | Action::ClearSection
            | Action::WaveformZoomIn
            | Action::WaveformZoomOut
            | Action::WaveformZoomReset
            | Action::NewPlaylist
            | Action::NextPlaylist => {
                self.views.borrow_mut().timeline.run(action, &self.edit);
            }
        }
    }

    /// Actions bound to the keys pressed this frame.
    pub(super) fn pressed_actions(&self, ctx: &egui::Context) -> Vec<Action> {
        if self.palette.is_open() || self.preferences.capturing_keys() {
            return Vec::new();
        }
        self.views.borrow_mut().timeline.take_editor_keys(ctx);
        pressed_actions(ctx, &self.prefs.keymap)
    }

    /// Asks where to write one track and exports it with the last export settings.
    pub(super) fn export_track(&mut self, ctx: &egui::Context, track: audiostrada_core::TrackId) {
        let name = {
            let doc = self.doc.borrow();
            let project = doc.project();
            let track = project.track(track).map_or("Track", |t| t.name.as_str());
            format!("{} - {track}", project.name)
        };
        let extension = self.prefs.export.format.extension();
        dialogs::start(ctx, "export-track", move || {
            dialogs::save_audio_file(&name, extension).map(|path| (track, path))
        });
    }

    /// Moves a panel into its own window, e.g. the console on a second screen.
    pub(super) fn detach(&mut self, pane: Pane) {
        self.hidden.retain(|p| *p != pane);
        if !self.detached.contains(&pane) {
            layout::set_visible(&mut self.tree, pane, false);
            self.detached.push(pane);
            self.prefs.detached = self.detached.clone();
            self.ui_changed();
        }
    }

    /// Puts a detached panel back in the main window.
    /// Selects a clip a window asked for and shows it in the piano roll.
    pub(super) fn reveal_clip(&mut self, ctx: &egui::Context) {
        let Some(id) = self.doc.borrow_mut().take_revealed_clip() else {
            return;
        };
        self.views.borrow_mut().timeline.selection = vec![id];
        // The note editor, when open, shows it in place of the panel.
        if !self.views.borrow().timeline.note_editor_open() {
            self.reveal(ctx, Pane::PianoRoll);
        }
    }

    /// With the mixer in its own window, a newly selected track brings its panel forward among
    /// the docked tabs: the rack for an audio track, the piano roll for an instrument.
    pub(super) fn follow_selection(&mut self) {
        let selected = self.doc.borrow().selected_tracks().last().copied();
        if selected == self.last_selected {
            return;
        }
        self.last_selected = selected;
        let Some(track) = selected else {
            return;
        };
        if !self.detached.contains(&Pane::Mixer) {
            return;
        }
        let doc = self.doc.borrow();
        let Some(kind) = doc.project().track(track).map(|t| t.kind) else {
            return;
        };
        if kind != audiostrada_core::TrackKind::Audio {
            return;
        }
        let pane = if doc.is_instrument_track(track) {
            Pane::PianoRoll
        } else {
            Pane::Rack
        };
        drop(doc);
        if !self.detached.contains(&pane) && layout::is_visible(&self.tree, pane) {
            layout::activate(&mut self.tree, pane);
        }
    }

    /// Shows a panel and brings it forward, docked or in its window.
    fn reveal(&mut self, ctx: &egui::Context, pane: Pane) {
        if self.detached.contains(&pane) {
            self.hidden.retain(|p| *p != pane);
            let window = pane_window(pane);
            ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Focus);
        } else {
            if !layout::is_visible(&self.tree, pane) {
                layout::toggle(&mut self.tree, pane);
            }
            layout::activate(&mut self.tree, pane);
            self.ui_changed();
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// Runs what the panels asked for: menu commands, exports, detached windows' shortcuts.
    pub(super) fn run_requests(&mut self, ctx: &egui::Context) {
        let typed = self.doc.borrow_mut().player_mut().take_plugin_keys();
        if !self.palette.is_open() && !self.preferences.capturing_keys() {
            let mut inbox = self.inbox.borrow_mut();
            for (sym, mods) in typed {
                inbox
                    .actions
                    .extend(self.prefs.keymap.action_for_keysym(sym, mods));
            }
        }
        let (mut actions, closed, hide) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                std::mem::take(&mut inbox.actions),
                std::mem::take(&mut inbox.closed),
                std::mem::take(&mut inbox.hide),
            )
        };
        for pane in closed {
            self.reattach(pane);
        }
        for pane in hide {
            self.close_window(pane);
        }
        let resized = {
            let mut views = self.views.borrow_mut();
            std::mem::take(&mut views.timeline.header_resized)
                .then_some(views.timeline.header_width)
        };
        if let Some(width) = resized {
            self.prefs.header_width = width;
            (self.hooks.ui_changed)(&self.prefs);
        }
        let (tool, waves) = {
            let views = self.views.borrow();
            (views.timeline.tool, views.timeline.wave_view)
        };
        if tool != self.prefs.timeline_tool || waves != self.prefs.waveforms {
            self.prefs.timeline_tool = tool;
            self.prefs.waveforms = waves;
            (self.hooks.ui_changed)(&self.prefs);
        }
        let stem = {
            let mut views = self.views.borrow_mut();
            if let Some((clip, add)) = views.timeline.clip_effects.take() {
                let doc = Rc::clone(&views.doc);
                if let Ok(mut doc) = doc.try_borrow_mut() {
                    views.mixer.show_clip_effects(&mut doc, clip, add);
                }
            }
            actions.append(&mut views.timeline.requests);
            actions.append(&mut views.mixer.requests);
            actions.append(&mut views.strip.requests);
            views
                .timeline
                .stem_request
                .take()
                .or(views.mixer.stem_request.take())
                .or(views.strip.stem_request.take())
        };
        if let Some(track) = stem {
            self.export_track(ctx, track);
        }
        for action in actions {
            self.run(ctx, action);
        }
    }
}
