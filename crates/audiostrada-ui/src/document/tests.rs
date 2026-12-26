#[test]
fn a_file_imported_again_finishes_loading() {
    use audiostrada_media::{AudioData, write_wav};
    let dir = audiostrada_core::scratch::dir("reimport");
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("a.wav");
    write_wav(&wav, &AudioData::new(vec![vec![0.5; 48_000]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(std::slice::from_ref(&wav));
    assert!(doc.wait_loaded(std::time::Duration::from_secs(10)));
    let track = doc.project().tracks[0].id;
    doc.import_at(std::slice::from_ref(&wav), Some(track), 12_000);
    assert!(
        doc.wait_loaded(std::time::Duration::from_secs(10)),
        "on a track"
    );
    doc.import(std::slice::from_ref(&wav));
    assert!(doc.wait_loaded(std::time::Duration::from_secs(10)), "again");
    // A stereo file too.
    let stereo = dir.join("b.wav");
    write_wav(
        &stereo,
        &AudioData::new(vec![vec![0.5; 48_000], vec![-0.5; 48_000]], 48_000),
    )
    .unwrap();
    doc.import(std::slice::from_ref(&stereo));
    assert!(
        doc.wait_loaded(std::time::Duration::from_secs(10)),
        "stereo"
    );
    assert!(doc.project().tracks.iter().any(|t| t.stereo));
    let _ = std::fs::remove_dir_all(dir);
}

use super::*;
use audiostrada_media::{AudioData, write_wav};

fn temp(name: &str) -> PathBuf {
    let dir = audiostrada_core::scratch::dir(&format!("doc-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn import_save_reopen() {
    let dir = temp("cycle");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.1; 4800]], 48_000)).unwrap();
    let dirs = AppDirs {
        recovery: Some(dir.join("recovery")),
        peaks: Some(dir.join("peaks")),
        recordings: Some(dir.join("recordings")),
    };
    let mut doc = Document::new(dirs.clone());
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    assert_eq!(doc.project().tracks.len(), 1);
    assert_eq!(doc.history().undo_label(), Some("Import take"));
    assert!(doc.title().ends_with('*'));

    let paths = ProjectPaths::in_new_folder(&dir, "Song");
    doc.save_as(paths.clone()).unwrap();
    assert_eq!(doc.title(), "Song");
    assert!(
        paths.audio_dir().join("take.wav").exists(),
        "media collected into the project"
    );
    let source = doc.project().sources.values().next().unwrap();
    assert_eq!(source.path, PathBuf::from("Audio Files/take.wav"));

    let mut reopened = Document::open(&paths.file, dirs).unwrap();
    assert!(reopened.wait_loaded(Duration::from_secs(10)));
    assert!(reopened.missing().is_empty());
    assert_eq!(reopened.project().tracks.len(), 1);
    assert!(!reopened.history().is_dirty());
    assert!(reopened.dirs().recovery.is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn recording_adds_takes_with_the_latency_offset() {
    let dir = temp("record");
    let dirs = AppDirs {
        recordings: Some(dir.clone()),
        ..AppDirs::default()
    };
    let mut doc = Document::new(dirs);
    assert!(doc.start_recording(2, 0).is_err(), "nothing armed");
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        p.track_mut(t).unwrap().armed = true;
    });
    let mut processor = doc.processor(48_000, 64);
    assert!(doc.start_recording(0, 0).is_err(), "no inputs");
    doc.start_recording(2, 100).unwrap();
    let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
    storage.input_mut(0).fill(0.5);
    for _ in 0..20 {
        processor.render(&mut storage.buffers(64));
        doc.update();
    }
    assert!(doc.recording().is_some());
    doc.history_mut().mark_saved();
    assert!(
        doc.is_unsaved() && !doc.is_blank(),
        "the take is not to be lost"
    );
    doc.stop_recording();
    processor.render(&mut storage.buffers(64));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while doc.recording.is_some() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    let track = &doc.project().tracks[0];
    assert_eq!(track.clips.len(), 1);
    let clip = &track.clips[0];
    assert_eq!((clip.start, clip.offset), (0, 100));
    assert_eq!(clip.length, 20 * 64 - 100);
    assert_eq!(doc.history().undo_label(), Some("Record"));
    assert!(dir.join("Vox-01.wav").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn takes_land_where_the_delayed_playback_was_heard() {
    let dir = temp("record-heard");
    let dirs = AppDirs {
        recordings: Some(dir.clone()),
        ..AppDirs::default()
    };
    let mut doc = Document::new(dirs);
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        p.track_mut(t).unwrap().armed = true;
        audiostrada_core::routing::add_insert(p, Channel::Master, "limiter", Default::default())
            .unwrap();
    });
    let mut processor = doc.processor(48_000, 64);
    doc.update();
    let heard = u64::from(doc.player().engine().shared().latency());
    assert!(heard > 0);
    doc.player_mut().locate(2000);
    let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
    processor.render(&mut storage.buffers(64));
    doc.start_recording(2, 10).unwrap();
    for _ in 0..20 {
        processor.render(&mut storage.buffers(64));
        doc.update();
    }
    doc.stop_recording();
    processor.render(&mut storage.buffers(64));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while doc.recording.is_some() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    let clip = &doc.project().tracks[0].clips[0];
    assert_eq!(clip.start, 2000 - 10 - heard);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn both_puts_the_processed_take_on_a_silent_twin() {
    let dir = temp("record-both");
    let dirs = AppDirs {
        recordings: Some(dir.clone()),
        ..AppDirs::default()
    };
    let mut doc = Document::new(dirs);
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        let track = p.track_mut(t).unwrap();
        track.armed = true;
        track.record_source = RecordSource::Both;
        audiostrada_core::routing::add_insert(p, Channel::Track(t), "utility", Default::default())
            .unwrap();
    });
    let mut processor = doc.processor(48_000, 64);
    doc.update();
    doc.player_mut().locate(2000);
    let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
    storage.input_mut(0).fill(0.25);
    processor.render(&mut storage.buffers(64));
    doc.start_recording(2, 0).unwrap();
    for _ in 0..20 {
        processor.render(&mut storage.buffers(64));
        doc.update();
    }
    doc.stop_recording();
    processor.render(&mut storage.buffers(64));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while doc.recording.is_some() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    let project = doc.project();
    assert_eq!(project.tracks.len(), 2);
    let (vox, twin) = (&project.tracks[0], &project.tracks[1]);
    assert_eq!(twin.name, "Vox (printed)");
    assert_eq!(twin.printed_from, Some(vox.id));
    assert!(twin.mute && twin.inserts.is_empty());
    assert_eq!(vox.clips.len(), 1);
    assert_eq!(twin.clips.len(), 1);
    assert_eq!(vox.clips[0].start, twin.clips[0].start);
    assert_eq!(doc.history().undo_label(), Some("Record"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_pre_roll_starts_before_the_punch_in_and_dropouts_mark_the_take() {
    let dir = temp("record-pre-roll");
    let dirs = AppDirs {
        recordings: Some(dir.clone()),
        ..AppDirs::default()
    };
    let mut doc = Document::new(dirs);
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        p.track_mut(t).unwrap().armed = true;
        p.punch_range = Some((200_000, 400_000));
        p.metronome.pre_roll = 1;
    });
    let mut processor = doc.processor(48_000, 64);
    doc.update();
    doc.start_recording(2, 0).unwrap();
    let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
    storage.input_mut(0).fill(0.25);
    processor.render(&mut storage.buffers(64));
    let bar = 96_000;
    assert_eq!(
        doc.player().position(),
        200_000 - bar + 64,
        "a bar at 120 BPM in 4/4"
    );
    doc.note_dropouts(4);
    for block in 0..1700 {
        processor.render(&mut storage.buffers(64));
        if block == 1650 {
            doc.update();
            doc.note_dropouts(5);
        }
    }
    doc.stop_recording();
    processor.render(&mut storage.buffers(64));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while doc.recording.is_some() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    let clip = &doc.project().tracks[0].clips[0];
    assert_eq!(clip.start, 200_000);
    let take = clip.take.as_ref().unwrap();
    assert_eq!(take.number, 1);
    assert_eq!(take.dropouts.len(), 1);
    assert!(take.dropouts[0] > 0 && take.dropouts[0] < clip.length);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn takes_cut_short_are_put_back_when_the_project_opens() {
    let dir = temp("recover-takes");
    let paths = ProjectPaths::in_new_folder(&dir, "Song");
    let mut project = Project::new("Song", 48_000);
    let vox = project.add_track("Vox");
    std::fs::create_dir_all(paths.audio_dir()).unwrap();
    audiostrada_core::file::save(&project, &paths).unwrap();
    let wav = paths.audio_dir().join("Vox-01.wav");
    let mut writer = audiostrada_media::WavWriter::create(&wav, 1, 48_000).unwrap();
    for _ in 0..4800 {
        writer.write_frame(&[0.1]).unwrap();
    }
    drop(writer);
    std::fs::write(
        paths.audio_dir().join("Vox-01.wav.take"),
        format!("{} 9600 48000 1", vox.0),
    )
    .unwrap();
    let doc = Document::open(&paths.file, AppDirs::default()).unwrap();
    let clip = &doc.project().track(vox).unwrap().clips[0];
    assert_eq!((clip.start, clip.length), (9600, 4800));
    assert_eq!(doc.history().undo_label(), Some("Recover takes"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn settings_not_offered_for_automation_are_edited_not_written() {
    let mut doc = Document::new(AppDirs::default());
    let mut id = None;
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        p.track_mut(t).unwrap().automation_mode = AutomationMode::Write;
        id = routing::add_insert(p, Channel::Track(t), "hardware", Default::default());
    });
    let channel = Channel::Track(doc.project().tracks[0].id);
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    doc.player_mut().engine_mut().play();
    processor.render(&mut storage.buffers(64));
    let mut written = |param: &str| {
        let target = AutomationTarget::Param {
            insert: id.unwrap(),
            param: param.into(),
        };
        doc.automation_gesture(channel, &target, Some(1.0))
    };
    assert!(!written("send") && written("return"));
}

#[test]
fn touch_writes_automation_in_one_undo_step() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Track", |p| {
        let t = p.add_track("Vox");
        p.track_mut(t).unwrap().automation_mode = AutomationMode::Touch;
    });
    let t = doc.project().tracks[0].id;
    let channel = Channel::Track(t);
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    assert!(
        !doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-3.0)),
        "stopped: static edit"
    );
    doc.player_mut().engine_mut().play();
    let mut run = |doc: &mut Document, blocks: usize| {
        for _ in 0..blocks {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
    };
    run(&mut doc, 4);
    assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-6.0)));
    run(&mut doc, 10);
    assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-12.0)));
    run(&mut doc, 10);
    assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, None));
    let lane = &doc.project().tracks[0].automation[0];
    assert_eq!(lane.target, AutomationTarget::Gain);
    assert!(lane.points.len() >= 2);
    assert_eq!(lane.points.last().unwrap().value, -12.0);
    doc.player_mut().engine_mut().stop();
    run(&mut doc, 2);
    assert_eq!(doc.history().undo_label(), Some("Write automation"));
    doc.history_mut().undo();
    assert!(
        doc.project().tracks[0]
            .automation
            .iter()
            .all(|l| l.points.is_empty())
    );
}

/// A song whose track and master are in `mode`, their gain lanes holding `points`, played
/// block by block.
struct Automated {
    doc: Document,
    track: Channel,
    processor: audiostrada_engine::EngineProcessor,
    storage: audiostrada_io::ChannelBuffers,
}

impl Automated {
    fn new(mode: AutomationMode, points: &[(u64, f32)]) -> Self {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Track", |p| {
            let id = p.add_track("Vox");
            let mut lane = AutomationLane::new(AutomationTarget::Gain);
            for &(time, value) in points {
                lane.add(time, value, CurveShape::Linear);
            }
            p.master.automation_mode = mode;
            p.master.gain_db = -9.0;
            p.master.automation.push(lane.clone());
            let track = p.track_mut(id).unwrap();
            track.gain_db = -5.0;
            track.automation_mode = mode;
            track.automation.push(lane);
        });
        let track = Channel::Track(doc.project().tracks[0].id);
        let processor = doc.processor(48_000, 64);
        let storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        Self {
            doc,
            track,
            processor,
            storage,
        }
    }

    fn run(&mut self, blocks: usize) {
        for _ in 0..blocks {
            self.processor.render(&mut self.storage.buffers(64));
            self.doc.update();
        }
    }

    fn play(&mut self) {
        self.doc.player_mut().engine_mut().play();
    }

    fn stop(&mut self) {
        self.doc.player_mut().engine_mut().stop();
        self.run(3);
    }

    fn gain(&mut self, value: Option<f32>) -> bool {
        let gain = &AutomationTarget::Gain;
        self.doc.automation_gesture(self.track, gain, value)
    }

    fn shown(&self) -> Option<f32> {
        let gain = &AutomationTarget::Gain;
        self.doc.automation_value(self.track, gain)
    }

    fn at(&self, time: u64) -> f32 {
        let lane = &self.doc.project().tracks[0].automation[0];
        lane.value_at(time).expect("points")
    }
}

#[test]
fn latch_keeps_the_last_value_until_playback_stops() {
    let mut s = Automated::new(AutomationMode::Latch, &[(0, 0.0), (96_000, 0.0)]);
    s.play();
    s.run(4);
    assert!(s.gain(Some(-6.0)) && s.gain(None));
    s.run(40);
    assert_eq!(s.shown(), Some(-6.0));
    s.stop();
    assert!((s.at(2_000) + 6.0).abs() < 0.01, "after the release");
    assert_eq!(s.at(96_000), 0.0, "what follows is left");
}

#[test]
fn trim_moves_the_curve_by_as_much_as_the_control() {
    let mut s = Automated::new(AutomationMode::Trim, &[(0, 0.0), (9_600, -10.0)]);
    s.play();
    s.run(4);
    let from = s.shown().unwrap();
    assert!(s.gain(Some(from)));
    assert!(s.gain(Some(from - 3.0)));
    s.run(40);
    assert!(s.gain(None));
    s.stop();
    let line = |time: f32| -10.0 * time / 9_600.0;
    assert!(
        (s.at(2_000) - line(2_000.0) + 3.0).abs() < 0.1,
        "{}",
        s.at(2_000)
    );
    assert!((s.at(9_600) + 10.0).abs() < 0.01);
}

#[test]
fn write_records_every_lane_from_the_start_of_playback() {
    // Empty lanes too, the master's as the track's: at what their controls are set to.
    let mut s = Automated::new(AutomationMode::Write, &[]);
    s.play();
    s.run(20);
    s.stop();
    assert_eq!(s.at(600), -5.0);
    let master = &s.doc.project().master.automation[0];
    assert_eq!(master.value_at(600), Some(-9.0));
    let mut s = Automated::new(AutomationMode::Write, &[(0, -2.0), (9_600, -20.0)]);
    s.play();
    s.run(40);
    s.stop();
    assert!((s.at(2_000) + 2.0).abs() < 0.2, "the value at the start");
    assert_eq!(s.at(9_600), -20.0);
}

#[test]
fn read_lets_a_control_be_held_then_goes_back_to_its_curve() {
    let mut s = Automated::new(AutomationMode::Read, &[(0, -4.0)]);
    s.run(1);
    assert!(s.gain(Some(-15.0)), "held, not written");
    assert_eq!(s.shown(), Some(-15.0));
    assert!(s.gain(None) && !s.gain(None));
    assert_eq!(s.shown(), Some(-4.0));
    assert_eq!(s.at(0), -4.0);
}

#[test]
fn a_control_set_by_hand_is_clamped_and_read_back() {
    let mut s = Automated::new(AutomationMode::Off, &[(0, -4.0)]);
    let (doc, track) = (&mut s.doc, s.track);
    let mut bus = None;
    doc.history_mut().edit("Send", |p| {
        let room = p.add_track("Room");
        p.track_mut(room).unwrap().kind = audiostrada_core::TrackKind::Bus;
        routing::add_send(p, p.tracks[0].id, room).unwrap();
        bus = Some(room);
    });
    let send = AutomationTarget::Send(bus.unwrap());
    for (channel, target, set, now) in [
        (track, AutomationTarget::Gain, -7.0, -7.0),
        (track, AutomationTarget::Pan, 3.0, 1.0),
        (track, send, -12.0, -12.0),
        (Channel::Master, AutomationTarget::Gain, 2.0, 2.0),
    ] {
        assert!(!doc.automation_gesture(channel, &target, Some(set)));
        doc.set_static(channel, &target, set);
        assert_eq!(doc.control_value(channel, &target), Some(now), "{target:?}");
    }
    doc.set_static(track, &AutomationTarget::Mute, 1.0);
    assert!(doc.project().tracks[0].mute);
}

/// A device that reports no rate (an ASIO driver before one is set) on the way to another:
/// the media are not resampled to nothing, and play on the next device.
#[test]
fn a_device_without_rate_leaves_the_media_playable() {
    let dir = temp("no-rate");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    drop(doc.processor(48_000, 256));
    drop(doc.processor(0, 256));
    assert_eq!(doc.player().engine().sample_rate(), 48_000);
    // Time for a resampling to fail, as the user picks the next device.
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let mut processor = doc.processor(44_100, 256);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    doc.update();
    assert!(doc.missing().is_empty(), "{:?}", doc.missing());
    doc.player_mut().engine_mut().play();
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 256);
    let mut peak = 0.0f32;
    for _ in 0..40 {
        processor.render(&mut storage.buffers(256));
        peak = storage.output(0).iter().fold(peak, |p, s| p.max(s.abs()));
    }
    assert!(peak > 0.1, "silent on the next device");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exports_without_the_master_effects_when_asked_and_leaves_them_in_the_project() {
    let dir = temp("export-master-fx");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(&[take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    doc.history_mut().edit("utility", |p| {
        let id = audiostrada_core::routing::add_insert(
            p,
            Channel::Master,
            "utility",
            Default::default(),
        );
        let insert = p.master.inserts.iter_mut().find(|i| Some(i.id) == id);
        insert.unwrap().gain_db = -20.0;
    });
    let mut peak = |without_master_fx: bool, name: &str| {
        let settings = ExportSettings {
            tail: 0.0,
            without_master_fx,
            ..ExportSettings::default()
        };
        doc.start_export(settings, &dir.join(name)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let mix = audiostrada_media::load(&dir.join(name)).unwrap();
        mix.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()))
    };
    let with = peak(false, "with.wav");
    let without = peak(true, "without.wav");
    assert!((with / without - 0.1).abs() < 0.01, "{with} vs {without}");
    assert!(!doc.project().master.fx_off);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exports_mix_and_stems_then_freezes() {
    let dir = temp("export");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.import(&[take.clone(), take.clone()]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let settings = ExportSettings {
        format: audiostrada_media::FileFormat::Flac24,
        normalize: Normalize::Peak(-6.0206),
        tail: 0.1,
        stems: true,
        ..ExportSettings::default()
    };
    doc.start_export(settings, &dir.join("Song.wav")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    let mix = audiostrada_media::load(&dir.join("Song.flac")).unwrap();
    assert_eq!(mix.frames(), 9600 + 4800);
    let peak = mix.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.001, "normalized to -6 dB: {peak}");
    assert!(dir.join("Song - take.flac").exists(), "stems");
    assert!(
        doc.take_messages()
            .iter()
            .any(|m| m.starts_with("Exported 3"))
    );

    let t = doc.project().tracks[0].id;
    doc.freeze(t).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    let frozen = doc.project().tracks[0].frozen.expect("frozen");
    assert!(doc.project().sources.contains_key(&frozen.source));
    assert_eq!(doc.history().undo_label(), Some("Freeze track"));
    doc.unfreeze(t);
    assert!(doc.project().tracks[0].frozen.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn render_queue_keeps_the_project_as_queued() {
    let dir = temp("queue");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let wav = ExportSettings {
        format: audiostrada_media::FileFormat::Wav24,
        tail: 0.0,
        ..ExportSettings::default()
    };
    doc.queue_export(wav.clone(), &dir.join("Loud")).unwrap();
    let t = doc.project().tracks[0].id;
    doc.history_mut()
        .edit("Quieter", |p| p.track_mut(t).unwrap().gain_db = -6.0206);
    let flac = ExportSettings {
        format: audiostrada_media::FileFormat::Flac16,
        ..wav
    };
    doc.queue_export(flac, &dir.join("Quiet")).unwrap();
    assert_eq!(doc.queued_exports().len(), 2);
    doc.render_queue().unwrap();
    assert!(doc.queued_exports().is_empty());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    let peak = |name: &str| {
        let audio = audiostrada_media::load(&dir.join(name)).unwrap();
        audio.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()))
    };
    assert!((peak("Loud.wav") - 0.25).abs() < 0.01);
    assert!((peak("Quiet.flac") - 0.125).abs() < 0.01);
    assert!(doc.render_queue().is_err(), "empty queue");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A controller learned on an effect's parameter turns it in the next project too, on the
/// effect of that kind of the armed track.
#[test]
fn a_controller_learned_on_an_effect_turns_it_in_every_project() {
    let project = |name: &str| {
        let mut doc = Document::new(AppDirs::default());
        let mut insert = None;
        doc.history_mut().edit(name, |p| {
            let t = p.add_track(name);
            insert = audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
            p.track_mut(t).unwrap().armed = true;
        });
        let channel = Channel::Track(doc.project().tracks[0].id);
        (doc, channel, insert.unwrap())
    };
    let turn = |doc: &mut Document, data: [u8; 3]| {
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        doc.player().live_midi().push(data, 0);
        processor.render(&mut storage.buffers(64));
        doc.update();
    };
    let (mut first, channel, insert) = project("Keys");
    let macro1 = AutomationTarget::Param {
        insert,
        param: "macro1".into(),
    };
    first.learn(channel, macro1.clone(), 0.0, 100.0);
    turn(&mut first, [0xB0, 21, 10]);
    assert!(
        first.project().midi_map.is_empty(),
        "kept for every project"
    );
    let (mut second, channel, insert) = project("Lead");
    let macro1 = AutomationTarget::Param {
        insert,
        param: "macro1".into(),
    };
    assert_eq!(second.mapping(channel, &macro1), Some((0, 21)));
    // The first message tells where the controller is, the next moves the macro by as
    // much as it turned.
    turn(&mut second, [0xB0, 21, 0]);
    assert_eq!(
        second.project().tracks[0].inserts[0].params.get("macro1"),
        None
    );
    turn(&mut second, [0xB0, 21, 127]);
    assert_eq!(
        second.project().tracks[0].inserts[0].params.get("macro1"),
        Some(&100.0)
    );
    second.forget_mapping(channel, &macro1);
    assert_eq!(second.mapping(channel, &macro1), None);
    // A time turns along the knob's curve: down to the bottom, then a step up is barely a
    // millisecond, half a turn the middle of the knob.
    let release = AutomationTarget::Param {
        insert,
        param: "release".into(),
    };
    second.learn(channel, release, 1.0, 8000.0);
    turn(&mut second, [0xB0, 22, 127]);
    turn(&mut second, [0xB0, 22, 0]);
    let release_now = |doc: &Document| doc.project().tracks[0].inserts[0].params["release"];
    assert_eq!(release_now(&second), 1.0);
    turn(&mut second, [0xB0, 22, 1]);
    assert!(release_now(&second) < 1.2, "{}", release_now(&second));
    turn(&mut second, [0xB0, 22, 64]);
    assert!((80.0..100.0).contains(&release_now(&second)));
}

#[test]
fn an_endless_encoder_moves_a_control_from_its_value_without_a_jump() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        p.track_mut(t).unwrap().gain_db = -30.0;
    });
    let t = doc.project().tracks[0].id;
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    let live = doc.player().live_midi();
    let mut turn = |doc: &mut Document, value: u8| {
        live.push([0xB0, 7, value], 0);
        processor.render(&mut storage.buffers(64));
        doc.update();
    };
    doc.learn(Channel::Track(t), AutomationTarget::Gain, -60.0, 12.0);
    turn(&mut doc, 100);
    // The encoder was left far from the fader: it moves the fader by its own turn.
    turn(&mut doc, 101);
    let gain = doc.project().tracks[0].gain_db;
    assert!((gain - (-30.0 + 72.0 / 127.0)).abs() < 1e-3, "{gain}");
    turn(&mut doc, 91);
    let gain = doc.project().tracks[0].gain_db;
    assert!((gain - (-30.0 - 9.0 * 72.0 / 127.0)).abs() < 1e-3, "{gain}");
}

#[test]
fn a_learnt_button_and_a_program_change_step_the_presets() {
    let mut doc = Document::new(AppDirs::default());
    let mut insert = None;
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        insert = audiostrada_core::routing::add_insert(
            p,
            Channel::Track(t),
            "synth",
            Default::default(),
        );
        p.track_mut(t).unwrap().armed = true;
    });
    let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
    let channel = Channel::Track(t);
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    let live = doc.player().live_midi();
    let mut run = |doc: &mut Document| {
        processor.render(&mut storage.buffers(64));
        doc.update();
    };
    let next = AutomationTarget::Param {
        insert,
        param: PresetStep::NEXT.to_owned(),
    };
    doc.learn(channel, next.clone(), 0.0, 1.0);
    live.push([0xB0, 20, 127], 0);
    run(&mut doc);
    assert_eq!(doc.mapping(channel, &next), Some((0, 20)));
    assert!(doc.take_preset_steps().is_empty(), "learning steps nothing");
    // Pressed and let go, then pressed again: two steps, and nothing set as a value.
    for value in [0, 127, 0, 127] {
        live.push([0xB0, 20, value], 0);
        run(&mut doc);
    }
    assert_eq!(
        doc.take_preset_steps(),
        [(channel, insert, PresetStep::Next); 2]
    );
    assert!(
        !doc.project().tracks[0].inserts[0]
            .params
            .contains_key(PresetStep::NEXT)
    );
    // A program change picks the preset of the armed instrument.
    live.push([0xC0, 5, 0], 0);
    run(&mut doc);
    assert_eq!(
        doc.take_preset_steps(),
        [(channel, insert, PresetStep::Number(5))]
    );
}

#[test]
fn records_midi_and_learns_controllers() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        audiostrada_core::routing::add_insert(p, Channel::Track(t), "synth", Default::default());
        p.track_mut(t).unwrap().armed = true;
    });
    let t = doc.project().tracks[0].id;
    assert!(doc.is_instrument_track(t));
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    doc.start_recording(0, 0).unwrap();
    let live = doc.player().live_midi();
    let mut run = |doc: &mut Document, blocks: usize| {
        for _ in 0..blocks {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
    };
    run(&mut doc, 10);
    live.push([0x90, 60, 100], 1000);
    live.push([0x80, 60, 0], 3000);
    live.push([0x90, 64, 90], 3200);
    run(&mut doc, 60);
    doc.stop_recording();
    run(&mut doc, 2);
    let clip = doc.project().tracks[0]
        .clips
        .first()
        .expect("MIDI clip")
        .clone();
    let notes = clip.notes.unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(
        (notes[0].key, notes[0].start, notes[0].length),
        (60, 1000, 2000)
    );
    assert_eq!(notes[1].key, 64, "held note closed at the stop");

    doc.learn(Channel::Track(t), AutomationTarget::Gain, -60.0, 12.0);
    live.push([0xB0, 7, 10], 0);
    run(&mut doc, 1);
    assert_eq!(
        doc.mapping(Channel::Track(t), &AutomationTarget::Gain),
        Some((0, 7))
    );
    live.push([0xB0, 7, 127], 0);
    run(&mut doc, 1);
    assert_eq!(doc.project().tracks[0].gain_db, 12.0);
}

#[test]
fn an_armed_instrument_meters_what_it_plays_not_the_input() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Tracks", |p| {
        let keys = p.add_track("Keys");
        audiostrada_core::routing::add_insert(p, Channel::Track(keys), "synth", Default::default());
        let voice = p.add_track("Voice");
        for t in [keys, voice] {
            p.track_mut(t).unwrap().armed = true;
        }
    });
    let (keys, voice) = (doc.project().tracks[0].id, doc.project().tracks[1].id);
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
    storage.input_mut(0).fill(0.5);
    for _ in 0..20 {
        processor.render(&mut storage.buffers(64));
        doc.update();
        std::thread::sleep(std::time::Duration::from_millis(5));
        doc.update_levels();
    }
    assert!(
        doc.track_level(voice).level[0] > -10.0,
        "the audio track shows its input"
    );
    assert!(
        doc.track_level(keys).level[0] < -50.0,
        "the instrument does not"
    );
}

#[test]
fn notes_played_on_the_instruments_keyboard_are_recorded() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        audiostrada_core::routing::add_insert(p, Channel::Track(t), "synth", Default::default());
        p.track_mut(t).unwrap().armed = true;
    });
    let t = doc.project().tracks[0].id;
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    doc.start_recording(0, 0).unwrap();
    let mut run = |doc: &mut Document, blocks: usize| {
        for _ in 0..blocks {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
    };
    run(&mut doc, 10);
    assert!(doc.player().play_key(t, [0x90, 67, 100]));
    run(&mut doc, 20);
    assert!(doc.player().play_key(t, [0x80, 67, 0]));
    run(&mut doc, 10);
    doc.stop_recording();
    run(&mut doc, 2);
    let clip = doc.project().tracks[0]
        .clips
        .first()
        .expect("MIDI clip")
        .clone();
    let notes = clip.notes.unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].key, 67);
    assert!(notes[0].length > 1000, "{}", notes[0].length);
}

#[test]
fn keyboard_knobs_turn_the_synth_of_armed_tracks() {
    let mut doc = Document::new(AppDirs::default());
    let mut insert = None;
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        insert = audiostrada_core::routing::add_insert(
            p,
            Channel::Track(t),
            "synth",
            Default::default(),
        );
    });
    let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    let live = doc.player().live_midi();
    let mut turn = |doc: &mut Document, cc: u8, value: u8| {
        live.push([0xB0, cc, value], 0);
        processor.render(&mut storage.buffers(64));
        doc.update();
    };
    let param =
        |doc: &Document, id: &str| doc.project().tracks[0].inserts[0].params.get(id).copied();
    turn(&mut doc, 74, 127);
    assert_eq!(param(&doc, "cutoff"), None, "not armed");
    doc.history_mut()
        .edit("Arm", |p| p.track_mut(t).unwrap().armed = true);
    // From where the knob was, as much as it turns.
    turn(&mut doc, 74, 0);
    assert_eq!(param(&doc, "cutoff"), Some(40.0));
    turn(&mut doc, 74, 127);
    assert_eq!(param(&doc, "cutoff"), Some(18_000.0));
    turn(&mut doc, 71, 0);
    assert_eq!(
        param(&doc, "resonance"),
        None,
        "a first message moves nothing"
    );
    turn(&mut doc, 71, 127);
    assert_eq!(param(&doc, "resonance"), Some(95.0));
    // A controller mapped by MIDI learn does only what it was mapped to.
    let target = AutomationTarget::Param {
        insert,
        param: "detune".into(),
    };
    doc.learn(Channel::Track(t), target, 0.0, 50.0);
    turn(&mut doc, 73, 0);
    turn(&mut doc, 73, 127);
    assert_eq!(param(&doc, "detune"), Some(50.0));
    assert_eq!(param(&doc, "attack"), None);
}

/// Times importing the file in AUDIOSTRADA_BENCH_WAV.
#[test]
fn import_speed() {
    let Some(file) = std::env::var_os("AUDIOSTRADA_BENCH_WAV") else {
        return;
    };
    let mut doc = Document::new(AppDirs::default());
    let rate = std::env::var("AUDIOSTRADA_BENCH_RATE").map_or(48_000, |r| r.parse().unwrap());
    let _processor = doc.processor(rate, 256);
    let started = std::time::Instant::now();
    doc.import(&[PathBuf::from(file)]);
    assert!(doc.wait_loaded(Duration::from_secs(120)));
    eprintln!("imported in {:?}", started.elapsed());
}

#[test]
fn loop_recording_overdubs_each_pass() {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        audiostrada_core::routing::add_insert(p, Channel::Track(t), "synth", Default::default());
        p.track_mut(t).unwrap().armed = true;
        p.loop_range = Some((0, 9600));
    });
    let mut processor = doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    doc.update();
    doc.start_recording(0, 0).unwrap();
    let live = doc.player().live_midi();
    let mut run = |doc: &mut Document, blocks: usize| {
        for _ in 0..blocks {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
    };
    run(&mut doc, 10);
    live.push([0x90, 60, 100], 1000);
    live.push([0x80, 60, 0], 2000);
    run(&mut doc, 160);
    let notes = |doc: &Document| {
        let clips = &doc.project().tracks[0].clips;
        assert_eq!(clips.len(), 1, "one clip over the loop");
        assert_eq!((clips[0].start, clips[0].length), (0, 9600));
        clips[0]
            .notes
            .as_ref()
            .unwrap()
            .iter()
            .map(|n| (n.key, n.start))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        notes(&doc),
        vec![(60, 1000)],
        "first pass plays on the second"
    );
    live.push([0x90, 64, 90], 5000);
    live.push([0x80, 64, 0], 6000);
    run(&mut doc, 150);
    assert_eq!(notes(&doc), vec![(60, 1000), (64, 5000)]);
    live.push([0x90, 67, 90], 300);
    run(&mut doc, 20);
    doc.stop_recording();
    run(&mut doc, 2);
    assert_eq!(notes(&doc), vec![(67, 300), (60, 1000), (64, 5000)]);
    assert!(
        doc.take_messages()
            .iter()
            .any(|m| m.contains("3 MIDI note"))
    );
    doc.history_mut().undo();
    assert!(doc.project().tracks[0].clips.is_empty(), "one undo step");
}

#[test]
fn normalizes_bounces_and_exports_one_track() {
    let dir = temp("bounce");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.import(&[take.clone(), take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let clip = doc.project().tracks[0].clips[0].id;
    doc.normalize_clips(&[clip], -6.0206);
    let gain = doc.project().tracks[0].clips[0].gain_db;
    assert!((gain - 6.0206).abs() < 0.01, "0.25 peak up to 0.5: {gain}");
    let run = |doc: &mut Document| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
    };
    let t = doc.project().tracks[0].id;
    let settings = ExportSettings {
        tail: 0.0,
        ..ExportSettings::default()
    };
    doc.export_track(t, settings, &dir.join("one.wav")).unwrap();
    run(&mut doc);
    let one = audiostrada_media::load(&dir.join("one.wav")).unwrap();
    let peak = one.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(
        (peak - 0.5).abs() < 0.01,
        "only the normalized track: {peak}"
    );

    doc.bounce(t).unwrap();
    run(&mut doc);
    let tracks = &doc.project().tracks;
    assert_eq!(tracks.len(), 3);
    assert!(tracks[0].mute, "original muted");
    assert_eq!(tracks[1].name, "take (bounce)");
    assert_eq!(tracks[1].clips.len(), 1);
}

#[test]
fn strips_heals_consolidates_and_reverses() {
    let dir = temp("clip-ops");
    let take = dir.join("take.wav");
    // Loud, silent, quiet: 0.1 s each at 48 kHz, then the silence twice as long.
    let mut samples = vec![0.0f32; 19_200];
    samples[..4800].fill(0.5);
    samples[14_400..].fill(0.2);
    write_wav(&take, &AudioData::new(vec![samples], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let t = doc.project().tracks[0].id;
    let clip = doc.project().tracks[0].clips[0].id;
    let settings = StripSettings {
        pad_before_ms: 0.0,
        pad_after_ms: 0.0,
        ..StripSettings::default()
    };
    let found = doc.find_sound(&[clip], &settings);
    assert_eq!(found[0].1, [(0, 4800), (14_400, 19_200)]);
    doc.strip_silence(&found, audiostrada_core::edit::StripMode::Strip);
    assert_eq!(doc.project().tracks[0].clips.len(), 2);
    assert_eq!(doc.heal(&[t], 0, 19_200), 1);
    assert_eq!(doc.project().tracks[0].clips[0].length, 19_200);

    let run = |doc: &mut Document| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
    };
    doc.history_mut().edit("Split", |p| {
        audiostrada_core::edit::split(p, 9600, &[]);
    });
    doc.consolidate(&[(t, 0, 19_200)]).unwrap();
    run(&mut doc);
    let clips = &doc.project().tracks[0].clips;
    assert_eq!(clips.len(), 1, "one clip in place of two");
    assert_eq!((clips[0].start, clips[0].length), (0, 19_200));
    let source = clips[0].source;
    let id = clips[0].id;
    assert!(
        doc.project().sources[&source]
            .path
            .to_string_lossy()
            .contains("consolidated")
    );

    doc.process_clips(&[id], &Process::Reverse).unwrap();
    run(&mut doc);
    let c = &doc.project().tracks[0].clips[0];
    assert_ne!(c.source, source);
    let path = doc.project().sources[&c.source].path.clone();
    let reversed = audiostrada_media::load(&path).unwrap();
    let level = |i: usize| reversed.channel(0)[i].abs();
    assert!(
        (level(100) - 0.2).abs() < 0.01,
        "quiet part first: {}",
        level(100)
    );
    assert!((level(19_100) - 0.5).abs() < 0.01, "loud part last");
}

#[test]
fn two_mono_tracks_become_one_stereo_track() {
    let dir = temp("make-stereo");
    let (left, right) = (dir.join("OH L.wav"), dir.join("OH R.wav"));
    write_wav(&left, &AudioData::new(vec![vec![0.5; 9600]], 48_000)).unwrap();
    write_wav(&right, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    // The right one first: the names decide, not the order.
    doc.import(&[right, left]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let ids: Vec<TrackId> = doc.project().tracks.iter().map(|t| t.id).collect();
    doc.make_stereo(ids[0], ids[1]).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    let tracks = &doc.project().tracks;
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].name, "OH");
    assert!(tracks[0].stereo);
    let clip = &tracks[0].clips[0];
    let source = &doc.project().sources[&clip.source];
    let audio = audiostrada_media::load(&doc.resolve(&source.path)).unwrap();
    let (l, r) = (audio.channel(0)[4800], audio.channel(1)[4800]);
    assert!((l - 0.5).abs() < 1e-3 && (r - 0.25).abs() < 1e-3, "{l} {r}");
    assert_eq!(
        doc.history_mut().undo().as_deref(),
        Some("Convert to a stereo track")
    );
    assert_eq!(doc.project().tracks.len(), 2);
    assert!(!doc.project().tracks[0].stereo, "mono files, mono tracks");
    // A stereo file makes a stereo track.
    let both = dir.join("pair.wav");
    write_wav(&both, &AudioData::new(vec![vec![0.1; 4800]; 2], 48_000)).unwrap();
    doc.import(std::slice::from_ref(&both));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    assert!(doc.project().tracks.last().unwrap().stereo);
}

#[test]
fn track_names_tell_the_side() {
    use super::export::name_side as side;
    assert_eq!(side("Overhead Left"), Some((true, "Overhead".into())));
    assert_eq!(side("OH_R"), Some((false, "OH".into())));
    assert_eq!(side("Room (G)"), Some((true, "Room".into())));
    assert_eq!(side("Snare"), None);
    assert_eq!(side("Bell"), None);
}

#[test]
fn stretched_clips_play_their_rendered_variant() {
    let dir = temp("stretch");
    let take = dir.join("tone.wav");
    let tone: Vec<f32> = (0..24_000)
        .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin())
        .collect();
    write_wav(&take, &AudioData::new(vec![tone], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let clip = doc.project().tracks[0].clips[0].id;
    doc.history_mut().edit("Stretch", |p| {
        audiostrada_core::edit::stretch_clip(p, clip, 48_000)
    });
    let mut processor = doc.processor(48_000, 480);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let c = doc.project().tracks[0].clips[0].clone();
    let path = audiostrada_engine::project::clip_media(doc.project(), None, &c).unwrap();
    while doc.media().audio(&path).is_none() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(doc.media().audio(&path).unwrap().frames(), 48_000);
    doc.update();
    doc.player_mut().locate(36_000);
    doc.player_mut().engine_mut().play();
    let mut energy = 0.0;
    for _ in 0..10 {
        processor.render(&mut storage.buffers(480));
        doc.update();
        energy += storage.output(0).iter().map(|s| s * s).sum::<f32>();
    }
    assert!(energy > 1.0, "plays past the original end: {energy}");
}

#[test]
fn folders_freeze_with_their_content() {
    let dir = temp("folder-freeze");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.import(&[take.clone(), take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let (a, b) = (doc.project().tracks[0].id, doc.project().tracks[1].id);
    let mut folder = None;
    doc.history_mut().edit("Folder", |p| {
        let f = audiostrada_core::routing::add_bus(p, "Drums");
        audiostrada_core::routing::set_parent(p, a, Some(f)).unwrap();
        audiostrada_core::routing::set_parent(p, b, Some(f)).unwrap();
        folder = Some(f);
    });
    let folder = folder.unwrap();
    doc.freeze(folder).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    let frozen = doc
        .project()
        .track(folder)
        .unwrap()
        .frozen
        .expect("frozen folder");
    let source = &doc.project().sources[&frozen.source];
    let audio = audiostrada_media::load(&doc.resolve(&source.path)).unwrap();
    let peak = audio.channel(0).iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.01, "both children rendered: {peak}");
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let mut processor = doc.processor(48_000, 480);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
    doc.update();
    doc.player_mut().engine_mut().play();
    for _ in 0..4 {
        processor.render(&mut storage.buffers(480));
        doc.update();
    }
    let level = storage.output(0).iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(
        (level - 0.5).abs() < 0.01,
        "children silent while frozen: {level}"
    );
}

#[test]
fn previews_files_without_the_transport() {
    let dir = temp("preview");
    let file = dir.join("hit.wav");
    write_wav(&file, &AudioData::new(vec![vec![0.4; 4800]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    let mut processor = doc.processor(48_000, 480);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
    doc.preview(Some(&file));
    assert_eq!(doc.previewing(), Some(file.as_path()));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut heard = 0.0f32;
    while std::time::Instant::now() < deadline && heard == 0.0 {
        doc.update();
        processor.render(&mut storage.buffers(480));
        heard = storage.output(1).iter().fold(0.0, |m, s| m.max(s.abs()));
    }
    assert!((heard - 0.4).abs() < 1e-3, "mono to both sides: {heard}");
    assert!(!doc.player().engine().playing(), "transport untouched");
    for _ in 0..12 {
        processor.render(&mut storage.buffers(480));
    }
    assert!(
        storage.output(0).iter().all(|&s| s == 0.0),
        "stops at the end"
    );
    assert_eq!(doc.previewing(), None);
}

#[test]
fn effect_files_are_copied_and_loaded() {
    let dir = temp("nam");
    let model = dir.join("amp.nam");
    std::fs::write(
        &model,
        r#"{"version": "0.5.4", "architecture": "WaveNet",
            "config": {"layers": [{"input_size": 1, "condition_size": 1, "channels": 1,
            "head_size": 1, "kernel_size": 1, "dilations": [1], "activation": "ReLU",
            "gated": false, "head_bias": false}], "head": null, "head_scale": 1.0},
            "weights": [1.0, 2.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0]}"#,
    )
    .unwrap();
    let mut doc = Document::new(AppDirs::default());
    let paths = ProjectPaths::in_new_folder(&dir, "Amp");
    doc.save_as(paths.clone()).unwrap();
    let mut insert = None;
    doc.history_mut().edit("Guitar", |p| {
        let t = p.add_track("Guitar");
        insert = audiostrada_core::routing::add_insert(
            p,
            Channel::Track(t),
            "amp_rig",
            Default::default(),
        );
    });
    let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
    doc.set_effect_file(Channel::Track(t), insert, "amp", Some(&model))
        .unwrap();
    assert!(paths.models_dir().join("amp.nam").exists());
    let stored = &doc.project().tracks[0].inserts[0].files["amp"];
    assert_eq!(stored, std::path::Path::new("Models/amp.nam"));
    let _processor = doc.processor(48_000, 256);
    doc.update();
    assert!(matches!(
        doc.player().effect_file(insert, "amp"),
        Some(Ok(_))
    ));
    doc.set_effect_file(Channel::Track(t), insert, "amp", None)
        .unwrap();
    assert!(doc.project().tracks[0].inserts[0].files.is_empty());
}

#[test]
fn exports_and_imports_midi_files() {
    let mut doc = Document::new(AppDirs::default());
    let note = Note {
        start: 24_000,
        length: 12_000,
        key: 62,
        velocity: 99,
        channel: 0,
        ..Default::default()
    };
    doc.history_mut().edit("Keys", |p| {
        let t = p.add_track("Keys");
        p.add_midi_clip(t, 48_000, 96_000, vec![note]);
    });
    let path = temp("midi").join("keys.mid");
    assert!(doc.export_midi(&path, Some(TrackId(9999))).is_err());
    doc.export_midi(&path, None).unwrap();
    assert_eq!(doc.import_midi(&path), Ok(1));
    let track = &doc.project().tracks[1];
    assert_eq!(track.name, "Keys");
    assert_eq!(track.inserts[0].effect, "synth");
    let notes = track.clips[0].notes.clone().unwrap();
    assert_eq!(
        (
            notes[0].start,
            notes[0].length,
            notes[0].key,
            notes[0].velocity
        ),
        (72_000, 12_000, 62, 99)
    );
}

#[test]
fn a_midi_file_lands_on_the_chosen_instrument_track_only() {
    let mut doc = Document::new(AppDirs::default());
    let note = |key| Note {
        start: 0,
        length: 12_000,
        key,
        velocity: 90,
        channel: 0,
        ..Default::default()
    };
    doc.history_mut().edit("Parts", |p| {
        let keys = p.add_track("Keys");
        p.add_midi_clip(keys, 0, 48_000, vec![note(60)]);
        let bass = p.add_track("Bass");
        p.add_midi_clip(bass, 0, 48_000, vec![note(36)]);
    });
    let path = temp("midi-onto").join("parts.mid");
    doc.export_midi(&path, None).unwrap();
    let (mut piano, mut plain) = (TrackId(0), TrackId(0));
    doc.history_mut().edit("Targets", |p| {
        piano = p.add_track("Piano");
        audiostrada_core::routing::add_insert(
            p,
            Channel::Track(piano),
            "tines",
            Default::default(),
        );
        plain = p.add_track("Plain");
    });
    let tracks = doc.project().tracks.len();
    assert_eq!(doc.import_midi_at(&path, Some(piano), 96_000), Ok(2));
    assert_eq!(doc.project().tracks.len(), tracks, "no new track");
    let clip = &doc.project().track(piano).unwrap().clips[0];
    assert_eq!(clip.start, 96_000);
    let mut keys: Vec<u8> = clip
        .notes
        .iter()
        .flat_map(|n| n.iter())
        .map(|n| n.key)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, vec![36, 60], "both parts in one clip");
    // A track without an instrument gets new instrument tracks instead.
    assert_eq!(doc.import_midi_at(&path, Some(plain), 0), Ok(2));
    assert_eq!(doc.project().tracks.len(), tracks + 2);
    assert!(doc.project().track(plain).unwrap().clips.is_empty());
}

#[test]
fn missing_media_can_be_relinked() {
    let dir = temp("relink");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.1; 480]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(std::slice::from_ref(&take));
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let paths = ProjectPaths::in_new_folder(&dir, "Song");
    doc.save_as(paths.clone()).unwrap();
    std::fs::remove_file(paths.audio_dir().join("take.wav")).unwrap();

    let mut doc = Document::open(&paths.file, AppDirs::default()).unwrap();
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let missing = doc.missing();
    assert_eq!(missing.len(), 1);
    doc.relink(missing[0].0, &take);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    assert!(doc.missing().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_reference_is_measured_and_matched_to_the_mix() {
    let dir = temp("reference");
    let song = dir.join("song.wav");
    let sine: Vec<f32> = (0..96_000)
        .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin())
        .collect();
    write_wav(&song, &AudioData::new(vec![sine], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    assert_eq!(doc.reference_gain(), 0.0);
    doc.set_reference(Some(&song));
    assert_eq!(doc.history().undo_label(), Some("Reference track"));
    assert!(doc.project().reference.as_ref().unwrap().matched);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while doc.reference_loudness().is_none() && std::time::Instant::now() < deadline {
        doc.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    let lufs = doc.reference_loudness().expect("measured");
    assert!((-12.0..-3.0).contains(&lufs), "{lufs}");
    assert_eq!(doc.reference_gain(), 0.0, "no mix loudness yet");
    doc.set_reference_matched(false);
    assert!(!doc.project().reference.as_ref().unwrap().matched);
    doc.set_reference(Some(&song));
    assert!(
        !doc.project().reference.as_ref().unwrap().matched,
        "a new file keeps the choice"
    );
    doc.player_mut().set_reference_listening(true);
    doc.set_reference(None);
    assert!(doc.project().reference.is_none());
    assert!(!doc.player().reference_listening());
    doc.update();
    assert_eq!(doc.reference_loudness(), None);
    assert_eq!(
        doc.history_mut().undo().as_deref(),
        Some("Remove reference track")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn tracks_are_selected_alone_toggled_or_extended() {
    let mut doc = Document::new(AppDirs::default());
    let mut ids = Vec::new();
    doc.history_mut().edit("Tracks", |p| {
        ids = ["A", "B", "C", "D"].map(|n| p.add_track(n)).to_vec();
    });
    assert_eq!(doc.focused_track(), None);
    doc.select_track(ids[1], SelectMode::Only);
    doc.select_track(ids[3], SelectMode::Extend);
    assert_eq!(doc.selected_tracks(), [ids[1], ids[2], ids[3]]);
    assert_eq!(doc.focused_track(), Some(ids[3]));
    doc.select_track(ids[2], SelectMode::Toggle);
    assert!(!doc.is_track_selected(ids[2]));
    doc.select_track(ids[0], SelectMode::Toggle);
    assert_eq!(doc.focused_track(), Some(ids[0]));
    doc.select_track(ids[2], SelectMode::Extend);
    assert_eq!(doc.selected_tracks(), [ids[1], ids[3], ids[0], ids[2]]);
    doc.set_track_selection(Vec::new());
    doc.select_track(ids[2], SelectMode::Extend);
    assert_eq!(doc.selected_tracks(), [ids[2]], "nothing to extend from");
    use eframe::egui::Modifiers;
    assert_eq!(
        SelectMode::from_modifiers(Modifiers::COMMAND),
        SelectMode::Toggle
    );
    assert_eq!(
        SelectMode::from_modifiers(Modifiers::SHIFT),
        SelectMode::Extend
    );
    assert_eq!(
        SelectMode::from_modifiers(Modifiers::NONE),
        SelectMode::Only
    );
    assert_eq!(doc.title(), "Untitled *");
    doc.notify("hello".into());
    assert_eq!(doc.take_messages(), ["hello"]);
    assert!(doc.take_messages().is_empty());
}

#[test]
fn stems_of_tracks_with_one_name_get_a_file_each() {
    let dir = temp("same-stems");
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs::default());
    doc.import(&[take.clone(), take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let settings = ExportSettings {
        stems: true,
        mix: false,
        tail: 0.0,
        ..ExportSettings::default()
    };
    doc.start_export(settings, &dir.join("Song.wav")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    assert!(dir.join("Song - take.wav").exists());
    assert!(dir.join("Song - take (2).wav").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn save_as_takes_the_effect_files_along() {
    let dir = temp("save-as-models");
    let (one, two) = (dir.join("one"), dir.join("two"));
    for (folder, bytes) in [(&one, b"1"), (&two, b"2")] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("cab.wav"), bytes).unwrap();
    }
    let mut doc = Document::new(AppDirs::default());
    doc.save_as(ProjectPaths::in_new_folder(&dir, "First"))
        .unwrap();
    let mut ids = Vec::new();
    doc.history_mut().edit("Effects", |p| {
        let channel = Channel::Track(p.add_track("Guitar"));
        let parallel = routing::add_parallel(p, channel, 0).unwrap();
        for branch in 0..2 {
            let id = routing::add_insert(p, channel, "amp_rig", Default::default()).unwrap();
            routing::move_within(p, channel, id, (Some((parallel, branch)), 0)).unwrap();
            ids.push((channel, id));
        }
    });
    for (&(channel, id), folder) in ids.iter().zip([&one, &two]) {
        let file = folder.join("cab.wav");
        doc.set_effect_file(channel, id, "cab", Some(&file))
            .unwrap();
    }
    let paths = ProjectPaths::in_new_folder(&dir, "Second");
    doc.save_as(paths.clone()).unwrap();
    std::fs::remove_dir_all(dir.join("First")).unwrap();
    for (&(channel, id), bytes) in ids.iter().zip([b"1", b"2"]) {
        let insert = routing::find_insert(doc.project(), channel, id).unwrap();
        let file = paths.resolve(&insert.files["cab"]);
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn files_imported_into_a_saved_project_are_copied_in_order_under_their_own_names() {
    use audiostrada_media::{AudioData, write_wav};
    let dir = audiostrada_core::scratch::dir("import-copies");
    let (a, b) = (dir.join("a"), dir.join("b"));
    for (folder, level) in [(&a, 0.25), (&b, 0.5)] {
        std::fs::create_dir_all(folder).unwrap();
        let audio = AudioData::new(vec![vec![level; 4_800]], 48_000);
        write_wav(&folder.join("kick.wav"), &audio).unwrap();
    }
    let mut doc = Document::new(AppDirs::default());
    let paths = ProjectPaths::in_new_folder(&dir, "Song");
    doc.save_as(paths.clone()).unwrap();
    doc.import(&[a.join("kick.wav"), a.join("gone.wav"), b.join("kick.wav")]);
    assert_eq!(doc.importing(), 3);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let project = doc.project();
    let stored: Vec<PathBuf> = project
        .tracks
        .iter()
        .map(|t| project.sources[&t.clips[0].source].path.clone())
        .collect();
    assert_eq!(
        stored,
        [
            PathBuf::from("Audio Files/kick.wav"),
            PathBuf::from("Audio Files/kick (2).wav")
        ]
    );
    let messages = doc.take_messages();
    assert!(
        messages.iter().any(|m| m.contains("gone.wav")),
        "{messages:?}"
    );
}

/// A device of 4 outputs and 2 inputs in real time, outputs 3-4 cabled to the inputs at half the
/// level, 600 samples late.
fn gear(
    mut processor: EngineProcessor,
) -> (
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stopped = std::sync::Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        let mut line: std::collections::VecDeque<[f32; 2]> =
            std::iter::repeat_n([0.0; 2], 600).collect();
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 4, 256);
        while !stopped.load(Ordering::Relaxed) {
            for i in 0..256 {
                let x = line.pop_front().unwrap_or_default();
                for (ch, x) in x.into_iter().enumerate() {
                    storage.input_mut(ch)[i] = x;
                }
            }
            processor.render(&mut storage.buffers(256));
            line.extend((0..256).map(|i| [2, 3].map(|ch| storage.output(ch)[i] * 0.5)));
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    (stop, handle)
}

#[test]
fn a_hardware_insert_is_measured_then_frozen_through_the_gear() {
    let dir = temp("hardware");
    let take = dir.join("take.wav");
    let mut samples = vec![0.0; 9600];
    samples[4000] = 0.8;
    write_wav(&take, &AudioData::new(vec![samples], 48_000)).unwrap();
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.import(&[take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let _ = doc.take_messages();
    let t = doc.project().tracks[0].id;
    let mut id = None;
    doc.history_mut().edit("Gear", |p| {
        id = routing::add_insert(p, Channel::Track(t), "hardware", Default::default());
    });
    let id = id.unwrap();
    assert!(
        doc.measure_hardware(Channel::Track(t), id).is_err(),
        "not plugged"
    );
    doc.history_mut().edit("Plug", |p| {
        routing::set_insert_param(p, Channel::Track(t), id, "output", 3.0);
        routing::set_insert_param(p, Channel::Track(t), id, "input", 1.0);
    });
    let wait = |doc: &mut Document| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while doc.export_progress().is_some() || doc.hardware_busy() {
            assert!(std::time::Instant::now() < deadline);
            doc.update();
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    // Without a device, no render pretends it went through.
    doc.freeze(t).unwrap();
    wait(&mut doc);
    assert!(doc.project().tracks[0].frozen.is_none());
    let told = doc.take_messages();
    assert_eq!(told.len(), 1, "{told:?}");

    let (stop, device) = gear(doc.player_mut().processor(48_000, 256));
    doc.set_stream(StreamShape {
        inputs: 2,
        outputs: 4,
        buffer_ms: 5.0,
        dropouts: 0,
    });
    doc.measure_hardware(Channel::Track(t), id).unwrap();
    assert!(doc.start_recording(2, 0).is_err(), "the interface is taken");
    wait(&mut doc);
    let params = &routing::find_insert(doc.project(), Channel::Track(t), id)
        .unwrap()
        .params;
    assert_eq!((params["delay"], params["buffer"]), (12.5, 5.0));

    // A dropout of the device leaves a hole: the render is not kept.
    doc.freeze(t).unwrap();
    while !doc.hardware_busy() {
        doc.update();
    }
    doc.set_stream(StreamShape {
        dropouts: 1,
        ..doc.stream()
    });
    wait(&mut doc);
    assert!(doc.project().tracks[0].frozen.is_none());
    assert!(!doc.take_messages().is_empty());

    doc.freeze(t).unwrap();
    wait(&mut doc);
    let _ = doc.take_messages();
    let frozen = doc.project().tracks[0].frozen.unwrap();
    let path = &doc.project().sources[&frozen.source].path;
    let audio = audiostrada_media::load(path).unwrap();
    let heard = audio.channel(0);
    let top = (0..heard.len())
        .max_by(|&a, &b| heard[a].abs().total_cmp(&heard[b].abs()))
        .unwrap();
    assert_eq!(top, 4000, "in time");
    doc.unfreeze(t);
    doc.update();

    // The device goes away in the middle.
    doc.freeze(t).unwrap();
    doc.update();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    device.join().unwrap();
    wait(&mut doc);
    assert!(doc.project().tracks[0].frozen.is_none());
    let told = doc.take_messages();
    assert_eq!(told.len(), 1, "{told:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A document whose first track plays a take through the test plugin, its two other outputs
/// on strips of their own: the take inverted, and a quarter of it.
fn with_plugin_outputs(name: &str) -> (PathBuf, Document, [TrackId; 3]) {
    use audiostrada_core::routing::{self, Channel};
    let dir = temp(name);
    let take = dir.join("take.wav");
    write_wav(&take, &AudioData::new(vec![vec![0.5; 9600]], 48_000)).unwrap();
    let library =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    std::fs::copy(library, dir.join("test-gain.clap")).unwrap();
    let mut database = audiostrada_plugins::scan::Database::default();
    database.refresh(std::slice::from_ref(&dir), audiostrada_plugins::scan_file);
    let mut doc = Document::new(AppDirs {
        recordings: Some(dir.join("recordings")),
        ..AppDirs::default()
    });
    doc.set_plugins(database);
    doc.import(&[take]);
    assert!(doc.wait_loaded(Duration::from_secs(10)));
    let track = doc.project().tracks[0].id;
    let mut insert = None;
    doc.history_mut().edit("Insert", |p| {
        let key = "clap:com.audiostrada.test-gain";
        insert = routing::add_insert(p, Channel::Track(track), key, Default::default());
    });
    doc.update();
    let insert = insert.unwrap();
    let outputs = doc
        .player_mut()
        .plugin_outputs(Channel::Track(track), insert)
        .to_vec();
    assert_eq!(outputs.len(), 2);
    for output in &outputs {
        doc.set_plugin_output(track, insert, output, true);
    }
    let ids = [0, 1, 2].map(|i| doc.project().tracks[i].id);
    assert_eq!(doc.project().tracks[1].name, "Aux");
    assert_eq!(doc.project().tracks[2].name, "Mono");
    (dir, doc, ids)
}

fn finish_renders(doc: &mut Document) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
        doc.update();
    }
    assert!(doc.export_progress().is_none());
}

#[test]
fn an_output_of_a_plugin_on_a_bus_is_rendered_as_long_as_what_plays_into_it() {
    let (dir, mut doc, [track, aux, _]) = with_plugin_outputs("bus-outputs");
    doc.history_mut().edit("Bus", |p| {
        let insert = p.track(track).unwrap().inserts[0].id;
        let bus = routing::add_bus(p, "Bus");
        routing::place_insert(
            p,
            (Channel::Track(track), insert),
            (Channel::Track(bus), false, 0),
            false,
        );
        routing::set_parent(p, track, Some(bus)).unwrap();
    });
    assert!(routing::output_source(doc.project(), aux).is_some_and(|s| s != track));
    doc.freeze(aux).unwrap();
    finish_renders(&mut doc);
    let frozen = doc.project().track(aux).unwrap().frozen.expect("frozen");
    let level = middle(&doc.resolve(&doc.project().sources[&frozen.source].path));
    assert!((level + 0.5).abs() < 0.001, "{level}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a file plays in its middle.
fn middle(path: &std::path::Path) -> f32 {
    audiostrada_media::load(path).unwrap().channel(0)[4800]
}

#[test]
fn an_instrument_is_frozen_with_its_other_outputs() {
    let (dir, mut doc, [track, aux, mono]) = with_plugin_outputs("freeze-outputs");
    let render = |doc: &Document, id| {
        let frozen = doc.project().track(id).unwrap().frozen.expect("frozen");
        middle(&doc.resolve(&doc.project().sources[&frozen.source].path))
    };
    // Muted or not, as any track.
    doc.history_mut()
        .edit("Mute", |p| p.track_mut(track).unwrap().mute = true);
    doc.freeze(track).unwrap();
    finish_renders(&mut doc);
    for (id, value) in [(track, 0.5), (aux, -0.5), (mono, 0.125)] {
        let level = render(&doc, id);
        assert!((level - value).abs() < 0.001, "{value}: {level}");
    }
    let said = doc.take_messages();
    assert_eq!(said.iter().filter(|m| *m == "Track frozen").count(), 1);
    // One undo step for all of them.
    doc.history_mut().undo();
    assert!(doc.project().tracks.iter().all(|t| t.frozen.is_none()));
    doc.history_mut().redo();
    assert!(doc.project().tracks.iter().all(|t| t.frozen.is_some()));
    // One of its outputs unfrozen: the instrument plays again, and all of them.
    doc.unfreeze(aux);
    assert!(doc.project().tracks.iter().all(|t| t.frozen.is_none()));
    // An output added while it renders: nothing is frozen without it.
    let output = doc.project().track(aux).unwrap().plugin_output.unwrap();
    doc.history_mut().edit("Out", |p| {
        routing::remove_output(p, output.insert, output.channel)
    });
    let _ = doc.take_messages();
    doc.freeze(track).unwrap();
    doc.history_mut().undo();
    finish_renders(&mut doc);
    assert!(doc.project().tracks.iter().all(|t| t.frozen.is_none()));
    assert_eq!(doc.take_messages().len(), 1);
    // An output frozen alone.
    doc.freeze(aux).unwrap();
    finish_renders(&mut doc);
    assert!((render(&doc, aux) + 0.5).abs() < 0.001);
    assert!(doc.project().track(track).unwrap().frozen.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_instruments_outputs_are_bounced_and_exported_each_to_its_file() {
    let (dir, mut doc, [track, aux, _]) = with_plugin_outputs("stem-outputs");
    let settings = ExportSettings {
        stems: true,
        mix: true,
        tail: 0.0,
        ..ExportSettings::default()
    };
    let ext = settings.format.extension();
    doc.start_export(settings, &dir.join("Song.wav")).unwrap();
    finish_renders(&mut doc);
    let name = doc.project().track(track).unwrap().name.clone();
    for (file, value) in [
        ("Song".to_owned(), 0.125),
        (format!("Song - {name}"), 0.5),
        ("Song - Aux".to_owned(), -0.5),
        ("Song - Mono".to_owned(), 0.125),
    ] {
        let level = middle(&dir.join(format!("{file}.{ext}")));
        assert!((level - value).abs() < 0.01, "{file}: {level}");
    }
    // An output muted stays so.
    doc.history_mut()
        .edit("Mute", |p| p.track_mut(aux).unwrap().mute = true);
    doc.bounce(track).unwrap();
    finish_renders(&mut doc);
    let muted: Vec<bool> = doc
        .project()
        .tracks
        .iter()
        .filter(|t| t.name.ends_with("(bounce)"))
        .map(|t| t.mute)
        .collect();
    assert_eq!(muted.iter().filter(|m| **m).count(), 1);
    let bounced = |doc: &Document| {
        let tracks = doc.project().tracks.iter();
        tracks.filter(|t| t.name.ends_with("(bounce)")).count()
    };
    assert_eq!(bounced(&doc), 3);
    doc.history_mut().undo();
    assert_eq!(bounced(&doc), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
