//! Opening, saving and closing projects, and the file choosers.

use super::*;

impl AudioStradaApp {
    fn remember(&mut self, file: &Path) {
        self.recent.retain(|p| p != file);
        self.recent.insert(0, file.to_path_buf());
        self.recent.truncate(MAX_RECENT);
        (self.hooks.recent_changed)(&self.recent);
    }

    pub(super) fn replace(&mut self, doc: Document) {
        let mut doc = doc;
        doc.set_plugins(self.doc.borrow().player().plugins().clone());
        self.surface.let_go(&mut self.doc.borrow_mut());
        let old = std::mem::replace(&mut *self.doc.borrow_mut(), doc);
        {
            let mut views = self.views.borrow_mut();
            views.mixer.reset();
            views.timeline.reset();
            views.piano.reset();
        }
        self.restart();
        // Once the stream has let go of its processor.
        drop(old);
    }

    /// Plays the current document, after it changed, on the stream kept open.
    pub(super) fn restart(&mut self) {
        self.host.reattach();
        if self.prefs_applied {
            self.open_midi_inputs();
        }
        let auto = self.prefs.auto_monitoring;
        self.doc.borrow_mut().player_mut().set_auto_monitoring(auto);
        let file = self.doc.borrow().paths().map(|p| p.file.clone());
        if let Some(file) = file {
            self.remember(&file);
        }
    }

    /// A new project: from the template chosen for them, else empty.
    pub(super) fn fresh(&mut self) -> Document {
        self.prefs
            .new_project
            .clone()
            .and_then(|key| self.load_template(&key))
            .unwrap_or_else(|| Document::new(self.dirs.clone()))
    }

    fn load_template(&mut self, key: &str) -> Option<Document> {
        let root = templates::root();
        match templates::load(root.as_deref(), templates::Kind::Project, key) {
            Ok(project) => Some(Document::from_template(project, self.dirs.clone())),
            Err(e) => {
                self.error = Some(trf!("Cannot open the template: {error}", error = e));
                None
            }
        }
    }

    /// At the start, the template of the new projects takes the place of the empty one.
    pub(super) fn start_from_default(&mut self) {
        let empty = {
            let doc = self.doc.borrow();
            doc.is_blank() && doc.project().tracks.is_empty()
        };
        if self.recovery.is_none()
            && let Some(root) = templates::root()
        {
            templates::sweep(&root);
        }
        if empty && self.recovery.is_none() && self.prefs.new_project.is_some() {
            let doc = self.fresh();
            self.replace(doc);
        }
    }

    /// Starts a project or adds tracks from the template chosen in its window.
    pub(super) fn template_window(&mut self, ctx: &egui::Context) {
        let before = self.prefs.new_project.clone();
        // An untitled project uses the files of its template where they are, until it is saved.
        let used = (0..self.tabs.len()).any(|i| {
            self.with_tab(i, |d| d.paths().is_none() && !d.project().tracks.is_empty())
                == Some(true)
        });
        let chosen = match self.doc.try_borrow_mut() {
            Ok(mut doc) => template_window::show(ctx, &mut doc, &mut self.prefs.new_project, used),
            Err(_) => return,
        };
        if self.prefs.new_project != before {
            self.ui_changed();
        }
        match chosen {
            Some((templates::Kind::Project, key)) => self.request(ctx, Pending::Template(key)),
            Some((templates::Kind::Tracks, key)) => {
                let mut doc = self.doc.borrow_mut();
                let at = add_tracks::below_selection(&doc);
                let root = templates::root();
                let added = templates::load(root.as_deref(), templates::Kind::Tracks, &key)
                    .and_then(|template| doc.add_template(template, at));
                if let Err(e) = added {
                    doc.notify(trf!("Cannot add the tracks: {error}", error = e));
                }
            }
            None => {}
        }
    }

    /// Runs `pending`, asking first if the current project has unsaved changes.
    pub(super) fn request(&mut self, ctx: &egui::Context, pending: Pending) {
        if self.doc.borrow().is_unsaved() {
            self.pending = Some(pending);
        } else {
            self.perform(ctx, pending);
        }
    }

    pub(super) fn perform(&mut self, ctx: &egui::Context, pending: Pending) {
        match pending {
            Pending::New => {
                self.doc.borrow_mut().discard_autosave();
                let doc = self.fresh();
                self.replace(doc);
            }
            Pending::Template(key) => {
                if let Some(doc) = self.load_template(&key) {
                    self.doc.borrow_mut().discard_autosave();
                    self.replace(doc);
                }
            }
            Pending::Open(file, tab) => {
                if let Some(offer) = RecoveryOffer::find(Some(&file), &self.dirs) {
                    self.recovery = Some(offer);
                    self.recovery_tab = tab;
                    return;
                }
                match Document::open(&file, self.dirs.clone()) {
                    Ok(doc) => self.show(doc, tab),
                    Err(e) => {
                        self.error = Some(trf!(
                            "Cannot open {file}: {error}",
                            file = file.display(),
                            error = e
                        ))
                    }
                }
            }
            Pending::CloseTab => self.close_current_tab(),
            Pending::Quit => {
                // Each project with changes asks in its turn.
                if self.quit_next() {
                    self.request(ctx, Pending::Quit);
                    return;
                }
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Shows an opened document in a new tab or in place of the current one.
    pub(super) fn show(&mut self, doc: Document, tab: bool) {
        if tab {
            self.add_tab(doc);
        } else {
            self.doc.borrow_mut().discard_autosave();
            self.replace(doc);
        }
    }

    /// Opens a project file, showing its tab when it is already open.
    pub(super) fn open(&mut self, ctx: &egui::Context, file: PathBuf, tab: bool) {
        if let Some(i) = self.tab_of(&file) {
            self.switch_tab(i);
        } else if tab {
            self.perform(ctx, Pending::Open(file, true));
        } else {
            self.request(ctx, Pending::Open(file, false));
        }
    }

    /// Starts quitting, noting the open tabs first.
    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        if !self.tabs_noted {
            self.remember_tabs();
            self.tabs_noted = true;
        }
        self.request(ctx, Pending::Quit);
    }

    /// Saves, asking for a location if the project has none: then the save happens once the
    /// dialog is answered, and `None` is returned. Otherwise true on success.
    pub(super) fn save(&mut self, ctx: &egui::Context, choose: bool) -> Option<bool> {
        if self.doc.borrow().paths().is_none() || choose {
            let name = self.doc.borrow().project().name.clone();
            dialogs::start(ctx, "save-project", move || dialogs::save_project(&name));
            return None;
        }
        let result = self.doc.borrow_mut().save();
        Some(self.saved(result))
    }

    pub(super) fn saved(&mut self, result: Result<(), audiostrada_core::ProjectError>) -> bool {
        match result {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(trf!("Cannot save: {error}", error = e));
                false
            }
        }
    }

    /// Saves, then does `then` if the save succeeded.
    pub(super) fn save_then(&mut self, ctx: &egui::Context, then: AfterSave) {
        self.after_save = Some(then);
        if let Some(saved) = self.save(ctx, false) {
            self.finish_save(ctx, saved);
        }
    }

    fn finish_save(&mut self, ctx: &egui::Context, saved: bool) {
        match self.after_save.take() {
            Some(AfterSave::Perform(pending)) if saved => self.perform(ctx, pending),
            Some(AfterSave::Archive) if saved => self.run(ctx, Action::ArchiveProject),
            _ => self.tabs_noted = false,
        }
    }

    /// Acts on the file dialogs opened by commands, once they are answered.
    pub(super) fn file_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(paths) = dialogs::answer::<ProjectPaths>(ctx, "save-project") {
            let saved = paths.is_some_and(|paths| {
                let file = paths.file.clone();
                let result = self.doc.borrow_mut().save_as(paths);
                let saved = self.saved(result);
                if saved {
                    self.remember(&file);
                }
                saved
            });
            self.finish_save(ctx, saved);
        }
        if let Some(Some(file)) = dialogs::answer(ctx, "open-project") {
            self.open(ctx, file, false);
        }
        if let Some(Some(file)) = dialogs::answer(ctx, "open-project-tab") {
            self.open(ctx, file, true);
        }
        if let Some(Some(mut target)) = dialogs::answer::<PathBuf>(ctx, "archive") {
            if !target.to_string_lossy().ends_with(".tar.gz") {
                target.set_extension("tar.gz");
            }
            let mut doc = self.doc.borrow_mut();
            if let Err(e) = doc.archive(target) {
                doc.notify(trf!("Cannot archive the project: {error}", error = e));
            }
        }
        if let Some(Some(files)) = dialogs::answer::<Vec<PathBuf>>(ctx, "import-audio") {
            // As in Reaper: onto the selected track at the playhead, else new tracks.
            let mut doc = self.doc.borrow_mut();
            let track = doc.focused_track().filter(|&t| {
                doc.project()
                    .track(t)
                    .is_some_and(|t| t.kind == audiostrada_core::TrackKind::Audio)
            });
            match track {
                Some(track) => {
                    let at = doc.player().position();
                    doc.import_at(&files, Some(track), at);
                }
                None => doc.import(&files),
            }
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "import-midi") {
            // Onto the selected instrument track at the playhead, else new tracks.
            let mut doc = self.doc.borrow_mut();
            let (track, at) = (doc.focused_track(), doc.player().position());
            let result = doc.import_midi_at(&path, track, at);
            drop(doc);
            if let Err(e) = result {
                self.error = Some(trf!(
                    "Cannot import {file}: {error}",
                    file = path.display(),
                    error = e
                ));
            }
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "export-dawproject") {
            self.doc.borrow_mut().export_dawproject(&path);
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "export-midi") {
            let track = self.doc.borrow().focused_track();
            let result = self.doc.borrow().export_midi(&path, track);
            if let Err(e) = result {
                self.error = Some(trf!("Cannot export MIDI: {error}", error = e));
            }
        }
        if let Some(Some((track, path))) =
            dialogs::answer::<(audiostrada_core::TrackId, PathBuf)>(ctx, "export-track")
        {
            let settings = self.prefs.export.clone();
            let result = self.doc.borrow_mut().export_track(track, settings, &path);
            if let Err(e) = result {
                self.error = Some(trf!("Cannot export: {error}", error = e));
            }
        }
    }
}
