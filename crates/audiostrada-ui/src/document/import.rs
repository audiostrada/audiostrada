//! Files coming into the project, audio and MIDI, and going out as MIDI or a DAWproject.

use super::*;

/// A file being imported: added to the project once decoded.
#[derive(Debug)]
pub(super) struct Import {
    pub(super) path: PathBuf,
    pub(super) copy: FileCopy,
    /// Existing track and position to place it at; `None` adds a track at the start.
    pub(super) target: Option<(Option<TrackId>, u64)>,
}

/// Where the copy of an imported file into the project's folder is, made in the background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FileCopy {
    Waiting,
    /// Given to the thread copying, which answers in the order of the imports.
    Running,
    /// Copied, or used where it is by a project without a folder.
    Done,
}

impl Document {
    /// Writes the project as a DAWproject, for other DAWs; says what could not go.
    pub fn export_dawproject(&mut self, out: &Path) {
        // Plugins under their names, for the other DAW to show and find.
        fn name(inserts: &mut [audiostrada_core::Insert], plugins: &Database) {
            for i in inserts {
                if let Some(p) = plugins.find(&i.effect) {
                    i.name = Some(p.name.clone());
                }
                for b in &mut i.branches {
                    name(&mut b.inserts, plugins);
                }
            }
        }
        let mut project = self.project().clone();
        let plugins = self.player.plugins();
        for t in &mut project.tracks {
            name(&mut std::sync::Arc::make_mut(t).inserts, plugins);
        }
        name(&mut project.master.inserts, plugins);
        match audiostrada_interchange::dawproject::export(&project, self.paths(), out) {
            Ok(warnings) => {
                self.notify(trf!("Exported to {file}", file = out.display()));
                for w in &warnings {
                    self.notify(interchange_warning(w));
                }
            }
            Err(e) => self.notify(trf!("Cannot export the DAWproject: {error}", error = e)),
        }
    }

    /// Starts importing audio files; each becomes a new track once decoded.
    pub fn import(&mut self, files: &[PathBuf]) {
        self.import_to(files, None);
    }

    /// Imports files at `position`: the first on `track` (or a new track), the others on new
    /// tracks.
    pub fn import_at(&mut self, files: &[PathBuf], track: Option<TrackId>, position: u64) {
        self.import_to(files, Some((track, position)));
    }

    fn import_to(&mut self, files: &[PathBuf], target: Option<(Option<TrackId>, u64)>) {
        if self.imports.is_empty() {
            self.import_fresh = self.project().sources.is_empty();
        }
        for (i, file) in files.iter().enumerate() {
            let target = target.map(|(track, position)| (track.filter(|_| i == 0), position));
            let copy = if self.paths.is_some() {
                FileCopy::Waiting
            } else {
                self.media.request(file);
                FileCopy::Done
            };
            self.imports.push(Import {
                path: file.clone(),
                copy,
                target,
            });
        }
        self.poll_copies();
    }

    /// Takes the files copied, to decode them, and has those waiting copied. One thread at a
    /// time, or two files of one name could take the same place.
    pub(super) fn poll_copies(&mut self) {
        use std::sync::mpsc::TryRecvError;
        while let Some(copies) = &self.copies {
            let copied = match copies.try_recv() {
                Ok(copied) => copied,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.copies = None;
                    break;
                }
            };
            let Some(k) = self
                .imports
                .iter()
                .position(|i| i.copy == FileCopy::Running)
            else {
                continue;
            };
            match copied {
                Ok(path) => {
                    self.media.request(&path);
                    self.imports[k].path = path;
                    self.imports[k].copy = FileCopy::Done;
                }
                Err(e) => {
                    let path = self.imports.remove(k).path;
                    self.messages.push(trf!(
                        "Cannot copy {path}: {error}",
                        path = path.display(),
                        error = e
                    ));
                }
            }
        }
        // Left without an answer by a thread that stopped.
        self.imports.retain(|i| i.copy != FileCopy::Running);
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let mut files = Vec::new();
        for import in &mut self.imports {
            if import.copy == FileCopy::Waiting {
                import.copy = FileCopy::Running;
                files.push(import.path.clone());
            }
        }
        if files.is_empty() {
            return;
        }
        let (sender, copies) = std::sync::mpsc::channel();
        self.copies = Some(copies);
        std::thread::spawn(move || {
            for file in files {
                let copied = file::import_media(&paths, &file)
                    .map(|stored| paths.resolve(&stored))
                    .map_err(|e| e.to_string());
                if sender.send(copied).is_err() {
                    return;
                }
            }
        });
    }

    pub fn importing(&self) -> usize {
        self.imports.len()
    }

    /// Adds decoded imports to the project, one undo step each, in the order requested.
    pub(super) fn finish_imports(&mut self) {
        let mut pending = Vec::new();
        for import in std::mem::take(&mut self.imports) {
            if !pending.is_empty() || import.copy != FileCopy::Done {
                pending.push(import);
                continue;
            }
            match self.media.state(&import.path) {
                Some(MediaState::Ready) => {
                    let Some((channels, sample_rate, frames)) = self.media.format(&import.path)
                    else {
                        continue;
                    };
                    let source = Source {
                        path: self
                            .paths
                            .as_ref()
                            .map_or_else(|| import.path.clone(), |p| p.relativize(&import.path)),
                        channels: channels as u16,
                        sample_rate,
                        frames: frames as u64,
                    };
                    let name = import
                        .path
                        .file_stem()
                        .map_or_else(|| "Audio".to_owned(), |s| s.to_string_lossy().into_owned());
                    let target = import.target;
                    let source_channels = source.channels;
                    let seconds = frames as f64 / f64::from(sample_rate.max(1));
                    self.history.edit(&trf!("Import {name}", name = name), |p| {
                        let source = p.add_source(source);
                        let (track, position) = match target {
                            Some((Some(track), position)) if p.track(track).is_some() => {
                                (track, position)
                            }
                            Some((_, position)) => (p.add_track(&name), position),
                            None => (p.add_track(&name), 0),
                        };
                        // A stereo file makes a new (or still empty) track stereo.
                        if source_channels > 1
                            && let Some(t) = p.track_mut(track)
                            && t.clips.is_empty()
                        {
                            t.stereo = true;
                        }
                        if let Some(clip) = p.add_clip(track, source, position) {
                            edit::resolve_overlaps(p, track, &[clip]);
                        }
                    });
                    self.imported.push(crate::import_rates::Imported {
                        name,
                        rate: sample_rate,
                        seconds,
                    });
                }
                Some(MediaState::Failed(e)) => {
                    self.messages.push(trf!(
                        "Cannot import {path}: {error}",
                        path = import.path.display(),
                        error = e
                    ));
                }
                _ => pending.push(import),
            }
        }
        self.imports = pending;
        if self.imports.is_empty() {
            let imported = std::mem::take(&mut self.imported);
            let report =
                crate::import_rates::report(&imported, self.media.rate(), self.import_fresh);
            self.rate_report = report.or(self.rate_report.take());
            match imported.as_slice() {
                [] => {}
                [file] => self
                    .messages
                    .push(trf!("Imported {name}", name = file.name)),
                names => self
                    .messages
                    .push(trf!("{count} files imported", count = names.len())),
            }
        }
    }

    /// Sources whose media could not be loaded, with the absolute path and reason.
    pub fn missing(&self) -> Vec<(SourceId, PathBuf, String)> {
        self.project()
            .sources
            .iter()
            .filter_map(|(id, s)| {
                let path = self.resolve(&s.path);
                match self.media.state(&path) {
                    Some(MediaState::Failed(reason)) => Some((*id, path, reason.clone())),
                    _ => None,
                }
            })
            .collect()
    }

    /// Points a source at another file (undoable).
    pub fn relink(&mut self, source: SourceId, file: &Path) {
        let stored = match &self.paths {
            Some(paths) => match file::import_media(paths, file) {
                Ok(stored) => stored,
                Err(e) => {
                    self.messages.push(trf!(
                        "Cannot copy {path}: {error}",
                        path = file.display(),
                        error = e
                    ));
                    return;
                }
            },
            None => file.to_path_buf(),
        };
        // It may be another recording, of another length or rate.
        let format = audiostrada_media::probe(file).ok();
        self.media.forget(&self.resolve(&stored));
        self.history.edit(tr("Relink media"), |p| {
            if let Some(s) = p.sources.get_mut(&source) {
                s.path = stored;
                if let Some((channels, sample_rate, frames)) = format {
                    (s.channels, s.sample_rate, s.frames) = (channels, sample_rate, frames);
                }
            }
        });
    }

    /// Imports a `.mid` file at the playhead: one instrument track (built-in Synth) per part.
    pub fn import_midi(&mut self, path: &Path) -> Result<usize, String> {
        let position = self.player.position();
        self.import_midi_at(path, None, position)
    }

    /// Imports a `.mid` file at `position`: onto `track` when it plays an instrument, its parts
    /// in one clip, else one instrument track (built-in Synth) per part. Returns the parts.
    pub fn import_midi_at(
        &mut self,
        path: &Path,
        track: Option<TrackId>,
        position: u64,
    ) -> Result<usize, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut tracks = audiostrada_midi::file::import(&bytes)?;
        if tracks.is_empty() {
            return Err(tr("the file has no notes").into());
        }
        let rate = f64::from(self.project().sample_rate);
        let count = tracks.len();
        let onto = track.filter(|&t| self.is_instrument_track(t));
        if onto.is_some() {
            let mut first = tracks.remove(0);
            for t in tracks {
                first.notes.extend(t.notes);
                first.controls.extend(t.controls);
            }
            first.controls.sort_by(|a, b| a.0.total_cmp(&b.0));
            tracks = vec![first];
        }
        self.history.edit(tr("Import MIDI"), |p| {
            for track in tracks {
                let notes: Vec<Note> = track
                    .notes
                    .iter()
                    .map(|n| Note {
                        start: (n.start * rate) as u64,
                        length: ((n.length * rate) as u64).max(1),
                        key: n.key,
                        velocity: n.velocity,
                        channel: n.channel,
                        ..Default::default()
                    })
                    .collect();
                let controls: Vec<audiostrada_core::ControlPoint> = track
                    .controls
                    .iter()
                    .filter_map(|&(time, data)| {
                        audiostrada_core::ControlPoint::from_message((time * rate) as u64, data)
                    })
                    .collect();
                let length = notes
                    .iter()
                    .map(|n| n.start + n.length)
                    .chain(controls.iter().map(|c| c.time + 1))
                    .max()
                    .unwrap_or(1);
                let t = match onto {
                    Some(t) => t,
                    None => {
                        let t = p.add_track(&track.name);
                        audiostrada_core::routing::add_insert(
                            p,
                            Channel::Track(t),
                            "synth",
                            Default::default(),
                        );
                        t
                    }
                };
                if let Some(clip) = p.add_midi_clip(t, position, length, notes) {
                    edit::set_controls(p, clip, controls);
                }
            }
        });
        Ok(count)
    }

    /// Writes the MIDI clips of `track` (or of every track) to a `.mid` file.
    pub fn export_midi(&self, path: &Path, track: Option<TrackId>) -> Result<(), String> {
        let project = self.project();
        let (tempo, rate) = (&project.tempo, project.sample_rate);
        let mut parts = Vec::new();
        for t in project
            .tracks
            .iter()
            .filter(|t| track.is_none_or(|id| id == t.id))
        {
            let mut notes = Vec::new();
            let mut controls = Vec::new();
            for clip in t.clips.iter().filter(|c| c.is_midi()) {
                let origin = clip.start.saturating_sub(clip.offset);
                for c in clip.controls.iter().flat_map(|c| c.iter()) {
                    let at = origin + c.time;
                    if at >= clip.start && at < clip.end() {
                        controls.push((tempo.sample_to_beat(at, rate), c.message()));
                    }
                }
                for n in clip.notes.iter().flat_map(|n| n.iter()) {
                    let on = origin + n.start;
                    if on < clip.start || on >= clip.end() {
                        continue;
                    }
                    let off = (on + n.length).min(clip.end());
                    let start = tempo.sample_to_beat(on, rate);
                    notes.push(audiostrada_midi::file::FileNote {
                        start,
                        length: tempo.sample_to_beat(off, rate) - start,
                        key: n.key,
                        velocity: n.velocity,
                        channel: n.channel,
                    });
                }
            }
            if !notes.is_empty() || !controls.is_empty() {
                parts.push(audiostrada_midi::file::FileTrack {
                    name: t.name.clone(),
                    notes,
                    controls,
                });
            }
        }
        if parts.is_empty() {
            return Err(tr("there are no MIDI notes to export").into());
        }
        let tempos: Vec<(f64, f64)> = tempo.tempos().iter().map(|t| (t.beat, t.bpm)).collect();
        let signatures: Vec<(f64, u32, u32)> = tempo
            .signatures()
            .iter()
            .map(|s| (tempo.bar_start(s.bar), s.numerator, s.denominator))
            .collect();
        let bytes = audiostrada_midi::file::export(&parts, &tempos, &signatures)?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }
}

/// What a project of another DAW lost on its way, in the interface's words.
pub(super) fn interchange_warning(w: &audiostrada_interchange::Warning) -> String {
    use audiostrada_interchange::Warning;
    match w {
        Warning::Left(name) => trf!("Left out (no equivalent here): {name}", name = name),
        Warning::NoSettings(name) => {
            trf!("Plugin without its settings: {name}", name = name)
        }
        Warning::Missing(path) => trf!("Audio file not found: {file}", file = path.display()),
    }
}
