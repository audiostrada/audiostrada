//! Recording: audio takes, MIDI takes and their loop passes, and takes found after a crash.

use super::*;

/// A recording in progress, or finishing after the stop.
#[derive(Debug)]
pub(super) struct Recording {
    recorder: Option<Recorder>,
    /// Tracks recorded after their effects, for their printed twins.
    prints: Vec<Recorder>,
    /// Where the audio dropped out, in project samples.
    pub(super) dropouts: Vec<u64>,
    /// Audio dropouts counted at the last check.
    xruns: Option<u64>,
    pub(super) midi: Option<MidiTake>,
    /// Project position where the visible take starts.
    pub(super) start: u64,
    pub(super) tracks: Vec<TrackId>,
    pub(super) offset: i64,
    seen_playing: bool,
    stopping: bool,
}

/// MIDI being recorded on instrument tracks.
#[derive(Debug)]
pub(super) struct MidiTake {
    pub(super) reader: LiveReader,
    /// Messages not turned into notes yet, and their arrival position (project samples).
    events: Vec<([u8; 3], u64)>,
    pub(super) tracks: Vec<TrackId>,
    /// Loop recording: passes merged so far, the clip they went into on each track, the
    /// notes recorded and the playhead at the last poll (to notice the jump back).
    passes: u32,
    pub(super) clips: Vec<(TrackId, ClipId)>,
    pub(super) notes: usize,
    pub(super) last: Option<u64>,
}

/// Notes and controller points of `events` (project positions) between `from` and `to`,
/// relative to `from`. Note-ons more than `early` before `from` are dropped (count-in) and
/// notes still held end at `to`.
fn midi_from_events(
    events: &[([u8; 3], u64)],
    from: u64,
    to: u64,
    early: u64,
) -> (Vec<Note>, Vec<audiostrada_core::ControlPoint>) {
    let to = to.max(from + 1);
    let mut open: Vec<(u8, u8, u64, u8)> = Vec::new();
    let mut notes = Vec::new();
    let mut controls = Vec::new();
    for &(data, position) in events {
        let at = position.clamp(from, to) - from;
        let event = audiostrada_midi::MidiEvent { time: 0, data };
        if event.as_note_on().is_some() && position + early < from {
            continue;
        }
        if let Some(point) = audiostrada_core::ControlPoint::from_message(at, data) {
            if position + early >= from {
                controls.push(point);
            }
            continue;
        }
        if let Some((key, velocity)) = event.as_note_on() {
            open.push((event.channel(), key, at, velocity));
        } else if let Some(key) = event.as_note_off()
            && let Some(i) = open
                .iter()
                .position(|o| o.0 == event.channel() && o.1 == key)
        {
            let (channel, key, on, velocity) = open.remove(i);
            notes.push(Note {
                start: on,
                length: (at - on).max(1),
                key,
                velocity,
                channel,
                ..Default::default()
            });
        }
    }
    for (channel, key, on, velocity) in open {
        notes.push(Note {
            start: on,
            length: (to - from - on).max(1),
            key,
            velocity,
            channel,
            ..Default::default()
        });
    }
    notes.sort_by_key(|n| (n.start, n.key));
    (notes, controls)
}

fn midi_clip(
    name: String,
    start: u64,
    length: u64,
    notes: Vec<Note>,
    controls: Vec<audiostrada_core::ControlPoint>,
) -> Clip {
    Clip {
        controls: (!controls.is_empty()).then(|| std::sync::Arc::new(controls)),
        notes: Some(std::sync::Arc::new(notes)),
        ..Clip::new(ClipId(0), SourceId(0), name, start, length)
    }
}

impl Document {
    /// Records the armed tracks from the playhead (inside the punch range if set) and starts
    /// playback. `inputs` is the stream's input count; `offset` moves takes earlier.
    pub fn start_recording(&mut self, inputs: usize, offset: i64) -> Result<(), String> {
        if self.recording.is_some() {
            return Ok(());
        }
        if self.hardware_busy() {
            return Err(tr("wait for the current export to finish").into());
        }
        let project = self.history.project().clone();
        let armed_all: Vec<_> = project.tracks.iter().filter(|t| t.armed).collect();
        if armed_all.is_empty() {
            return Err(tr("Arm a track with its R button to record on it.").into());
        }
        let (midi_tracks, armed): (Vec<_>, Vec<_>) = armed_all
            .into_iter()
            .partition(|t| self.is_instrument_track(t.id));
        if inputs == 0 && !armed.is_empty() {
            return Err(
                tr("The audio stream has no inputs. Enable some in Preferences › Audio.").into(),
            );
        }
        let mut targets = Vec::new();
        let mut printed = Vec::new();
        for track in &armed {
            let first = usize::from(track.input);
            let channels: Vec<usize> = if track.stereo {
                vec![first, first + 1]
            } else {
                vec![first]
            };
            if let Some(missing) = channels.iter().find(|&&c| c >= inputs) {
                return Err(trf!(
                    "Track \"{name}\" records input {input}, but the stream has {inputs} input(s).",
                    name = track.name,
                    input = missing + 1,
                    inputs = inputs
                ));
            }
            if track.record_source.processed() {
                printed.push((track.id, track.name.clone(), track.stereo));
            }
            if track.record_source.raw() {
                targets.push(TakeTarget {
                    track: track.id,
                    name: track.name.clone(),
                    inputs: channels,
                });
            }
        }
        let dir = match (&self.paths, &self.dirs.recordings) {
            (Some(paths), _) => paths.audio_dir(),
            (None, Some(dir)) => dir.clone(),
            (None, None) => std::env::temp_dir().join("audiostrada-recordings"),
        };
        let mut punch = project.punch_range;
        let tracks = armed.iter().chain(&midi_tracks).map(|t| t.id).collect();
        // Joining a leader already playing: from where it is, without a count-in.
        let led = self
            .leader_position(std::time::Instant::now())
            .filter(|_| !self.player.engine().playing());
        if let Some(position) = led {
            self.player.locate(position);
        }
        let position = led.unwrap_or_else(|| self.player.position());
        let start = punch.map_or(position, |(a, _)| position.max(a));
        let (count_in, pre_roll) = (project.metronome.count_in, project.metronome.pre_roll);
        let mut counted = 0;
        if count_in + pre_roll > 0 && led.is_none() && !self.player.engine().playing() {
            let tempo = &project.tempo;
            let rate = project.sample_rate;
            // The pre-roll plays bars of the song before where recording starts, which only
            // records from there.
            let mut from = position;
            if pre_roll > 0 {
                let beat = tempo.sample_to_beat(start, rate);
                let bars = f64::from(pre_roll) * tempo.signature_at_beat(beat).beats_per_bar();
                from = tempo.beat_to_sample((beat - bars).max(0.0), rate);
                punch = Some(punch.map_or((start, u64::MAX), |(_, b)| (start, b)));
                self.player.locate(from);
            }
            // The count-in clicks its bars before anything plays, even at the song's start.
            if count_in > 0 {
                let beat = tempo.sample_to_beat(from, rate);
                let beats = f64::from(count_in) * tempo.signature_at_beat(beat).beats_per_bar();
                let seconds = beats * 60.0 / tempo.bpm_at_beat(beat).max(1.0);
                counted = self
                    .player
                    .to_engine((seconds * f64::from(rate)).round() as u64);
            }
        }
        let recorder = if targets.is_empty() {
            None
        } else {
            Some(self.player.start_recording(targets, dir.clone(), punch)?)
        };
        // Where the armed tracks record, what they had is not heard: only the new playing. A
        // loop recorded over is quiet from its start on every pass.
        let window = punch.unwrap_or_else(|| {
            let from = project.looping().map_or(start, |(a, _)| start.min(a));
            (from, u64::MAX)
        });
        let mut audio: Vec<TrackId> = armed.iter().map(|t| t.id).collect();
        audio.extend(
            project
                .tracks
                .iter()
                .filter(|t| {
                    t.printed_from
                        .is_some_and(|f| printed.iter().any(|p| p.0 == f))
                })
                .map(|t| t.id),
        );
        self.player.set_record_window(&audio, Some(window));
        // Its effects ring before the start: it starts where the input does.
        let from = Some(punch.unwrap_or((start, u64::MAX)));
        let mut prints = Vec::new();
        for (track, name, stereo) in printed {
            let name = trf!("{name} (printed)", name = name);
            match self
                .player
                .start_print(track, name, stereo, dir.clone(), from)
            {
                Ok(recorder) => prints.push(recorder),
                Err(e) => self.messages.push(e),
            }
        }
        let midi = (!midi_tracks.is_empty()).then(|| MidiTake {
            reader: self.player.live_midi().reader(),
            events: Vec::new(),
            tracks: midi_tracks.iter().map(|t| t.id).collect(),
            passes: 0,
            clips: Vec::new(),
            notes: 0,
            last: None,
        });
        // What was played answered what was heard: the playback, delayed by the effects.
        let heard = self.player.engine().shared().latency();
        let offset = offset + self.player.to_project(u64::from(heard)) as i64;
        self.player.set_recording_click(true);
        if counted > 0 {
            self.player.engine_mut().play_after_count_in(counted);
        } else {
            self.player.engine_mut().play();
        }
        self.recording = Some(Recording {
            recorder,
            prints,
            dropouts: Vec::new(),
            xruns: None,
            midi,
            start,
            tracks,
            offset,
            seen_playing: false,
            stopping: false,
        });
        Ok(())
    }

    /// Stops capturing; takes are added to the project once their files are closed.
    pub fn stop_recording(&mut self) {
        if let Some(recording) = &mut self.recording
            && !recording.stopping
        {
            recording.stopping = true;
            self.player.set_recording_click(false);
            if recording.recorder.is_some() || !recording.prints.is_empty() {
                self.player.stop_recording();
            }
            if let Some(take) = recording.midi.take() {
                let start = recording.start;
                match self.project().looping() {
                    Some((_, b)) if take.passes > 0 => {
                        let end = self.player.position().min(b);
                        if let Some(r) = &mut self.recording {
                            r.midi = Some(take);
                        }
                        self.merge_midi_pass(end, true);
                    }
                    _ => self.finish_midi_take(take, start),
                }
            }
        }
    }

    /// Turns recorded MIDI into a clip on each recorded instrument track.
    fn finish_midi_take(&mut self, mut take: MidiTake, start: u64) {
        let player = &self.player;
        take.reader
            .drain(|data, position| take.events.push((data, player.to_project(position))));
        let end = self.player.position().max(start + 1);
        // Notes played during a count-in are dropped, except a slightly early first note.
        let early = u64::from(self.project().sample_rate) / 10;
        let (notes, controls) = midi_from_events(&take.events, start, end, early);
        if notes.is_empty() && controls.is_empty() {
            self.messages
                .push(tr("No MIDI was received while recording").into());
            return;
        }
        let tracks = take.tracks;
        let count = notes.len();
        self.history.edit(tr("Record MIDI"), |p| {
            for track in tracks {
                let name = p.track(track).map_or_else(String::new, |t| t.name.clone());
                let clip = midi_clip(name, start, end - start, notes.clone(), controls.clone());
                edit::place_take(p, track, clip);
            }
        });
        self.messages
            .push(trf!("Recorded {count} MIDI note(s)", count = count));
    }

    /// Loop recording: when the playhead jumps back to the loop start, merges the pass just
    /// played into the take, so it plays along on the next pass.
    fn poll_midi_loop(&mut self) {
        let Some((a, b)) = self.project().looping() else {
            return;
        };
        let position = self.player.position();
        let Some(take) = self
            .recording
            .as_mut()
            .filter(|r| !r.stopping)
            .and_then(|r| r.midi.as_mut())
        else {
            return;
        };
        let wrapped = take.last.is_some_and(|last| position + (b - a) / 2 < last);
        take.last = Some(position);
        if wrapped {
            self.merge_midi_pass(b, false);
        }
    }

    /// Adds one loop pass, ending at `end`, to the MIDI clip of each recorded track (created at
    /// the first pass with notes, over the loop). The last pass also ends the recording.
    fn merge_midi_pass(&mut self, end: u64, last: bool) {
        let Some((a, b)) = self.project().looping() else {
            return;
        };
        let rate = self.project().sample_rate;
        let Some(recording) = &mut self.recording else {
            return;
        };
        let start = recording.start;
        let Some(take) = &mut recording.midi else {
            return;
        };
        let player = &self.player;
        take.reader
            .drain(|data, position| take.events.push((data, player.to_project(position))));
        // Messages after the jump back belong to the next pass.
        let split = if last {
            take.events.len()
        } else {
            take.events
                .windows(2)
                .position(|w| w[1].1 + (b - a) / 2 < w[0].1)
                .map_or(take.events.len(), |i| i + 1)
        };
        let pass: Vec<_> = take.events.drain(..split).collect();
        let first = take.passes == 0;
        take.passes += 1;
        let from = if first { start } else { a };
        let early = if first { u64::from(rate) / 10 } else { 0 };
        let (notes, controls) = midi_from_events(&pass, from, end, early);
        take.notes += notes.len();
        let clip_start = start.min(a);
        let shift = from - clip_start;
        let notes: Vec<Note> = notes
            .into_iter()
            .map(|n| Note {
                start: n.start + shift,
                ..n
            })
            .collect();
        let controls: Vec<audiostrada_core::ControlPoint> = controls
            .into_iter()
            .map(|c| audiostrada_core::ControlPoint {
                time: c.time + shift,
                ..c
            })
            .collect();
        let tracks = take.tracks.clone();
        let mut clips = take.clips.clone();
        let total = take.notes;
        if !notes.is_empty() || !controls.is_empty() {
            self.history
                .edit_merged(tr("Record MIDI"), "midi-loop-record", |p| {
                    for track in tracks {
                        let existing = clips.iter().find(|c| c.0 == track).map(|c| c.1);
                        let clip = existing.and_then(|id| {
                            p.track_mut(track)?.clips.iter_mut().find(|c| c.id == id)
                        });
                        match clip {
                            Some(clip) => {
                                let all =
                                    std::sync::Arc::make_mut(clip.notes.get_or_insert_default());
                                all.extend(notes.iter().cloned());
                                all.sort_by_key(|n| (n.start, n.key));
                                if !controls.is_empty() {
                                    let all = std::sync::Arc::make_mut(
                                        clip.controls.get_or_insert_default(),
                                    );
                                    all.extend(controls.iter().cloned());
                                    all.sort_by_key(|c| c.time);
                                }
                            }
                            None => {
                                let name =
                                    p.track(track).map_or_else(String::new, |t| t.name.clone());
                                let clip = midi_clip(
                                    name,
                                    clip_start,
                                    b - clip_start,
                                    notes.clone(),
                                    controls.clone(),
                                );
                                let id = edit::place_take(p, track, clip);
                                clips.retain(|c| c.0 != track);
                                clips.push((track, id));
                            }
                        }
                    }
                });
        }
        if let Some(take) = self.recording.as_mut().and_then(|r| r.midi.as_mut()) {
            take.clips = clips;
        }
        if last {
            if let Some(r) = &mut self.recording {
                r.midi = None;
            }
            self.messages.push(if total == 0 {
                tr("No MIDI was received while recording").into()
            } else {
                trf!("Recorded {count} MIDI note(s) in loop", count = total)
            });
        }
    }

    /// Waveforms of the takes being recorded: track, start and length of a peak (project
    /// samples), and the peaks.
    pub fn live_recording(&self, mut each: impl FnMut(TrackId, u64, f64, &[f32])) {
        let Some(recording) = self.recording.as_ref() else {
            return;
        };
        let rate = self.player.engine().sample_rate().max(1);
        let block = f64::from(audiostrada_engine::record::LIVE_BLOCK)
            * f64::from(self.project().sample_rate)
            / f64::from(rate);
        for recorder in recording.recorder.iter().chain(&recording.prints) {
            recorder.live(|track, start, peaks| {
                each(track, self.player.to_project(start), block, peaks)
            });
        }
    }

    /// Start position and tracks of the recording in progress.
    pub fn recording(&self) -> Option<(u64, &[TrackId])> {
        self.recording
            .as_ref()
            .filter(|r| !r.stopping)
            .map(|r| (r.start, r.tracks.as_slice()))
    }

    pub(super) fn poll_recording(&mut self) {
        let playing = self.player.engine().playing();
        let Some(recording) = &mut self.recording else {
            return;
        };
        recording.seen_playing |= playing;
        if !recording.stopping && recording.seen_playing && !playing {
            self.stop_recording();
            return;
        }
        self.poll_midi_loop();
        let Some(recording) = &mut self.recording else {
            return;
        };
        if !recording.stopping
            || !recording
                .recorder
                .as_ref()
                .is_none_or(Recorder::is_finished)
            || !recording.prints.iter().all(Recorder::is_finished)
        {
            return;
        }
        let Some(recording) = self.recording.take() else {
            return;
        };
        let offset = recording.offset;
        let results: Vec<_> = recording
            .recorder
            .map(|r| (r.finish(), false))
            .into_iter()
            .chain(recording.prints.into_iter().map(|r| (r.finish(), true)))
            .collect();
        for (result, _) in &results {
            self.messages.extend(
                result
                    .errors
                    .iter()
                    .map(|e| trf!("Recording error: {error}", error = e)),
            );
            if result.dropped > 0 {
                self.messages.push(trf!(
                    "{count} frames were lost while recording: the disk did not keep up.",
                    count = result.dropped
                ));
            }
        }
        let takes: Vec<(TrackId, Source, Clip, bool, u64)> = results
            .iter()
            .flat_map(|(result, printed)| result.takes.iter().map(move |take| (take, *printed)))
            .map(|(take, printed)| {
                let (source, clip) =
                    self.take_clip(take, self.player.engine().sample_rate(), offset);
                (take.track, source, clip, printed, take.clipped)
            })
            .collect();
        if takes.is_empty() {
            return;
        }
        let count = takes.len();
        let dropouts = recording.dropouts;
        let twins: HashMap<TrackId, String> = takes
            .iter()
            .filter(|t| t.3)
            .filter_map(|t| self.project().track(t.0))
            .map(|t| (t.id, trf!("{name} (printed)", name = t.name)))
            .collect();
        self.history.edit(tr("Record"), |p| {
            for (track, source, mut clip, printed, clipped) in takes {
                if clip.length == 0 {
                    continue;
                }
                clip.source = p.add_source(source);
                let target = match twins.get(&track).filter(|_| printed) {
                    Some(name) => {
                        // Heard through the effects already: silent beside its raw take.
                        let both = p
                            .track(track)
                            .is_some_and(|t| t.record_source == RecordSource::Both);
                        edit::printed_twin(p, track, name, both)
                    }
                    None => track,
                };
                let (start, end) = (clip.start, clip.start + clip.length);
                let lost = dropouts
                    .iter()
                    .filter(|&&d| d >= start && d < end)
                    .map(|d| d - start + clip.offset)
                    .collect();
                edit::place_recorded_take(p, target, clip, clipped, lost);
            }
        });
        self.messages
            .push(trf!("Recorded {count} take(s)", count = count));
    }

    /// The source and clip of a recorded file; `offset` moves it earlier (project samples).
    fn take_clip(
        &self,
        take: &audiostrada_engine::record::Take,
        rate: u32,
        offset: i64,
    ) -> (Source, Clip) {
        let stored = self
            .paths
            .as_ref()
            .map_or_else(|| take.path.clone(), |p| p.relativize(&take.path));
        let name = take
            .path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let source = Source {
            path: stored,
            channels: take.channels,
            sample_rate: rate,
            frames: take.frames,
        };
        let project_rate = self.project().sample_rate;
        let to_project = |samples: u64| {
            (u128::from(samples) * u128::from(project_rate) / u128::from(rate.max(1))) as u64
        };
        let start = to_project(take.start) as i64 - offset;
        let trim = (-start).max(0) as u64;
        let length = to_project(take.frames).saturating_sub(trim);
        let clip = Clip {
            offset: trim,
            ..Clip::new(ClipId(0), SourceId(0), name, start.max(0) as u64, length)
        };
        (source, clip)
    }

    /// Notes the audio dropouts counted so far: those during a recording mark its takes.
    pub fn note_dropouts(&mut self, count: u64) {
        let position = self.player.position();
        let Some(recording) = self.recording.as_mut().filter(|r| !r.stopping) else {
            return;
        };
        if recording.xruns.is_some_and(|before| count > before) {
            recording.dropouts.push(position);
        }
        recording.xruns = Some(count);
    }

    /// Puts back the takes of a recording cut short (AudioStrada stopped while recording),
    /// as one undo step.
    pub(super) fn recover_takes(&mut self) {
        let Some(dir) = self.paths.as_ref().map(ProjectPaths::audio_dir) else {
            return;
        };
        let recovered = audiostrada_engine::record::recover(&dir);
        if recovered.is_empty() {
            return;
        }
        let count = recovered.len();
        let takes: Vec<(TrackId, Source, Clip)> = recovered
            .iter()
            .filter(|(take, _)| self.project().track(take.track).is_some())
            .map(|(take, rate)| {
                let (source, clip) = self.take_clip(take, *rate, 0);
                (take.track, source, clip)
            })
            .collect();
        self.history.edit(tr("Recover takes"), |p| {
            for (track, source, mut clip) in takes {
                clip.source = p.add_source(source);
                edit::place_recorded_take(p, track, clip, 0, Vec::new());
            }
        });
        self.messages.push(trf!(
            "{count} take(s) of a recording cut short were put back on their tracks.",
            count = count
        ));
    }
}
