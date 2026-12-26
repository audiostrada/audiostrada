//! Whole projects of other DAWs, read as their users would open them.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use audiostrada_core::automation::{AutomationLane, AutomationPoint, AutomationTarget, CurveShape};
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::tempo::{TempoMap, TempoPoint, TimeSignature};
use audiostrada_core::{Project, Source, Track, TrackKind, base64, file};
use audiostrada_interchange::{Imported, Warning, dawproject, import, is_foreign};
use audiostrada_media::{AudioData, write_wav};

const RATE: u64 = 48_000;

/// A folder with two seconds of a tone in it.
fn folder(name: &str) -> (PathBuf, PathBuf) {
    let dir = audiostrada_core::scratch::dir(&format!("projects-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("tone.wav");
    let tone = (0..2 * RATE).map(|i| (i as f32 * 0.05).sin() * 0.5);
    write_wav(&wav, &AudioData::new(vec![tone.collect()], RATE as u32)).unwrap();
    (dir, wav)
}

fn read(imported: &Imported) -> Project {
    file::load(&imported.file).unwrap()
}

fn track<'a>(p: &'a Project, name: &str) -> &'a Track {
    let found = p.tracks.iter().find(|t| t.name == name);
    found.unwrap_or_else(|| panic!("no track {name}"))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

fn reaper(name: &str, text: &str) -> (Project, Vec<Warning>) {
    let (dir, _) = folder(name);
    let path = dir.join("Song.rpp");
    std::fs::write(&path, text).unwrap();
    let imported = import(&path).unwrap();
    assert_eq!(imported.file, dir.join("Song").join("Song.strada"));
    (read(&imported), imported.warnings)
}

#[test]
fn a_reaper_project_comes_with_its_tracks_mix_and_tempo() {
    let (p, warnings) = reaper(
        "reaper-mix",
        r#"<REAPER_PROJECT 0.1 "7.0/linux" 1700000000
  SAMPLERATE 48000 0 0
  TEMPO 120 4 4
  MASTER_VOLUME 0.5 0 -1 -1 1
  MARKER 1 2.5 Chorus 0
  MARKER 2 4 "" 1
  MARKER broken
  <TEMPOENVEX
    ACT 1 -1
    PT 0 120 1
    PT 4 60 1 262147
    PT oops
  >
  <TRACK {1}
    NAME Drums
    PEAKCOL 16777471
    VOLPAN 1 0 -1 -1 1
    ISBUS 1 1
  >
  <TRACK {2}
    NAME "Snare drum"
    VOLPAN 0.5 -0.25 -1 -1 1
    MUTESOLO 1 0 0
    NCHAN 1
    ISBUS 2 -1
    <VOLENV2
      ACT 1 -1
      PT 0 1 0
      PT 1 0 1
    >
    <PANENV2
      ACT 1 -1
      PT 0 -0.5 0
    >
    <VOLENV
      ACT 0 -1
      PT 0 0.1 0
    >
  >
  <TRACK {3}
    NAME ""
    MUTESOLO 0 1 0
  >
  <TRACK {4}
    NAME Echo
    AUXRECV 1 1 0.25 0 1 0
    AUXRECV 2 0 1 0 0 0
    AUXRECV 9 0 1 0 0 0
  >
>
"#,
    );
    assert_eq!(warnings, []);
    assert!(near(p.master.gain_db, -6.02), "{}", p.master.gain_db);
    // Four seconds at 120 are eight beats, two bars; then 3/4 at 60.
    assert!((p.tempo.bpm_at_beat(7.9) - 120.0).abs() < 1e-6);
    assert!((p.tempo.bpm_at_beat(8.1) - 60.0).abs() < 1e-6);
    let signature = p.tempo.signatures()[1];
    let read = (signature.bar, signature.numerator, signature.denominator);
    assert_eq!(read, (2, 3, 4));
    assert_eq!(p.markers.len(), 1, "a region's end is no marker");
    assert_eq!(p.markers[0].name, "Chorus");
    assert_eq!(p.markers[0].position, 5 * RATE / 2);

    let (drums, snare) = (track(&p, "Drums"), track(&p, "Snare drum"));
    let (plain, echo) = (track(&p, "Track"), track(&p, "Echo"));
    assert_eq!((drums.kind, drums.color), (TrackKind::Bus, [255, 0, 0]));
    assert_eq!(snare.parent, Some(drums.id));
    assert_eq!(plain.parent, None, "the folder ends with the snare");
    assert!(near(snare.gain_db, -6.02) && near(snare.pan, -0.25));
    assert!(snare.mute && !snare.solo && !snare.stereo);
    assert!(!plain.mute && plain.solo && plain.stereo);
    assert_eq!(echo.kind, TrackKind::Bus, "a track that only receives");
    let send = &snare.sends[0];
    assert_eq!(
        (send.target, send.pre_fader, send.mute),
        (echo.id, true, true)
    );
    assert!(near(send.gain_db, -12.04));
    assert!(!plain.sends[0].pre_fader && !plain.sends[0].mute);

    let lane = |target| {
        let lanes: Vec<_> = snare
            .automation
            .iter()
            .filter(|l| l.target == target)
            .collect();
        assert_eq!(lanes.len(), 1, "{target:?}");
        lanes[0].points.clone()
    };
    let gain = lane(AutomationTarget::Gain);
    assert_eq!((gain[0].time, gain[1].time), (0, RATE));
    assert!(near(gain[0].value, 0.0) && gain[1].value <= -100.0);
    assert_eq!(gain[1].shape, CurveShape::Step);
    assert!(
        near(lane(AutomationTarget::Pan)[0].value, 0.5),
        "Reaper's is the other way"
    );
}

#[test]
fn reaper_items_keep_their_place_fades_speed_and_notes() {
    let (p, warnings) = reaper(
        "reaper-items",
        r#"<REAPER_PROJECT 0.1 "7.0" 1
  TEMPO 120 4 4
  <TRACK {1}
    NAME Audio
    <ITEM
      POSITION 1
      LENGTH 1
      FADEIN 1 0.1
      FADEOUT 1 0.2
      MUTE 1
      SOFFS 0.5
      NAME "The tone"
      VOLPAN 1 0 0.5 -1
      <SOURCE WAVE
        FILE "tone.wav"
      >
    >
    <ITEM
      POSITION 4
      LENGTH 1
      SOFFS 1
      PLAYRATE 2 1 0
      <SOURCE SECTION
        LENGTH 2
        <SOURCE WAVE
          FILE "tone.wav"
        >
      >
    >
    <ITEM
      POSITION 10
      LENGTH 5
      LOOP 1
      <SOURCE WAVE
        FILE "tone.wav"
      >
    >
    <ITEM
      POSITION 20
      LENGTH 0
      <SOURCE WAVE
        FILE "tone.wav"
      >
    >
    <ITEM
      POSITION 21
      LENGTH 1
    >
    <ITEM
      POSITION 22
      LENGTH 1
      <SOURCE EMPTY
      >
    >
    <ITEM
      POSITION 23
      LENGTH 1
      <SOURCE WAVE
        FILE "D:\gone\away.wav"
      >
    >
  >
  <TRACK {2}
    NAME Keys
    <ITEM
      POSITION 2
      LENGTH 2
      NAME Chords
      MUTE 1
      <SOURCE MIDI
        HASDATA 1 960 QN
        E 0 90 3c 64
        e 480 80 3c 00
        E 0 91 40 7f
        E oops
        E 960 91 40 00
        E 0 b0 7b 00
        E 0 zz
        E 9600 90 43 64
        E 10 80 43 00
      >
    >
  >
>
"#,
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(matches!(&warnings[0], Warning::Missing(p) if p.ends_with("away.wav")));
    let clips = &track(&p, "Audio").clips;
    let places: Vec<_> = clips.iter().map(|c| (c.start / RATE, c.length)).collect();
    let round = 2 * RATE;
    assert_eq!(
        places,
        [(1, RATE), (4, RATE), (10, round), (12, round), (14, RATE)],
        "the loop is laid out"
    );
    let first = &clips[0];
    assert_eq!((first.fade_in, first.fade_out), (RATE / 10, RATE / 5));
    assert_eq!((first.offset, first.name.as_str()), (RATE / 2, "The tone"));
    assert!(first.muted && near(first.gain_db, -6.02));
    // Twice as fast: half as long, read from the same place of the file.
    assert_eq!((clips[1].stretch, clips[1].offset), (0.5, RATE / 2));
    assert_eq!((clips[1].name.as_str(), clips[1].muted), ("tone", false));

    let keys = track(&p, "Keys");
    assert_eq!(keys.inserts[0].effect, "synth", "something to play them");
    let clip = &keys.clips[0];
    assert_eq!(
        (clip.start, clip.length, clip.muted),
        (2 * RATE, 2 * RATE, true)
    );
    assert_eq!(clip.name, "Chords");
    let notes: Vec<_> = clip.notes.as_ref().unwrap().iter().collect();
    let read: Vec<_> = notes
        .iter()
        .map(|n| (n.start, n.length, n.key, n.velocity, n.channel))
        .collect();
    let quarter = RATE / 2;
    assert_eq!(
        read,
        [
            (0, quarter / 2, 60, 100, 0),
            (quarter / 2, quarter, 64, 127, 1)
        ],
        "nothing past the item's end"
    );
}

#[test]
fn reaper_plugins_are_found_by_their_ids_and_the_rest_is_told() {
    let (p, warnings) = reaper(
        "reaper-plugins",
        r#"<REAPER_PROJECT 0.1 "7.0" 1
  <MASTERFXLIST
    BYPASS 0 0 0
    <VST "VST3: Limiter (Someone)" limiter.vst3 0 "" 1{00112233445566778899AABBCCDDEEFF} ""
    >
  >
  <TRACK {1}
    NAME Bass
    <FXCHAIN
      BYPASS 1 0 0
      <CLAP "CLAP: Amp (Someone)" org.someone.amp ""
      >
      BYPASS 0 0 0
      <VST "VST: Old (Someone)" old.so 0 "" 1937337957<5653> ""
      >
      BYPASS 0 0 0
      <VST "VST: ReaEQ (Cockos)" reaeq.so 0 "" 1919247729<5653> ""
      >
      BYPASS 0 0 0
      <JS "loser/3BandEQ" ""
      >
      BYPASS 0 0 0
      <AU
      >
    >
  >
>
"#,
    );
    let master = &p.master.inserts[0];
    assert!(master.effect.starts_with("vst3:"), "{}", master.effect);
    assert_eq!(master.name.as_deref(), Some("Limiter (Someone)"));
    let bass = &track(&p, "Bass").inserts;
    let read: Vec<_> = bass.iter().map(|i| (i.effect.as_str(), i.bypass)).collect();
    assert_eq!(
        read,
        [("clap:org.someone.amp", true), ("vst2:73796E65", false)]
    );
    let left = |name: &str| Warning::Left(name.into());
    let bare = |name: &str| Warning::NoSettings(name.into());
    for told in [
        bare("Limiter (Someone)"),
        bare("Amp (Someone)"),
        bare("Old (Someone)"),
        left("ReaEQ (Cockos)"),
        left("loser/3BandEQ"),
        left("AU"),
    ] {
        assert!(warnings.contains(&told), "{told:?} in {warnings:?}");
    }
    assert_eq!(warnings.len(), 6);
}

#[test]
fn a_file_that_is_no_project_leaves_nothing_behind() {
    let (dir, _) = folder("not-a-project");
    assert!(is_foreign(Path::new("a.RPP")) && is_foreign(Path::new("a.dawproject")));
    assert!(!is_foreign(Path::new("a.strada")) && !is_foreign(Path::new("a")));
    for (name, text) in [
        ("bad.rpp", "hello"),
        ("bad.dawproject", "hello"),
        ("bad.als", "hello"),
        ("empty.dawproject", ""),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        assert!(import(&path).is_err(), "{name}");
    }
    assert!(import(&dir.join("missing.rpp")).is_err());
    assert!(import(&dir.join("missing.dawproject")).is_err());
    let folders = std::fs::read_dir(&dir).unwrap().flatten();
    assert_eq!(folders.filter(|e| e.path().is_dir()).count(), 0);
}

#[test]
fn a_project_imported_twice_goes_in_a_folder_of_its_own_each_time() {
    let (dir, _) = folder("twice");
    let path = dir.join("Song.rpp");
    std::fs::write(&path, "<REAPER_PROJECT 0.1 \"7.0\" 1\n>\n").unwrap();
    let files = [(); 3].map(|()| import(&path).unwrap().file);
    let folders = files.map(|f| f.parent().unwrap().file_name().unwrap().to_owned());
    assert_eq!(folders, ["Song", "Song 2", "Song 3"]);
}

/// A project with all a DAWproject carries, written then read again.
#[test]
fn everything_a_dawproject_carries_comes_back() {
    let (dir, wav) = folder("round-trip");
    let mut p = Project::new("Ro & <Co>", RATE as u32);
    p.tempo = TempoMap::new(
        vec![
            TempoPoint {
                beat: 0.0,
                bpm: 100.0,
            },
            TempoPoint {
                beat: 6.0,
                bpm: 140.0,
            },
        ],
        vec![
            TimeSignature {
                bar: 0,
                numerator: 3,
                denominator: 4,
            },
            TimeSignature {
                bar: 2,
                numerator: 4,
                denominator: 4,
            },
        ],
    );
    let (a, b) = (p.add_track("Guitar"), p.add_track("Copy"));
    let vca = routing::add_vca(&mut p, "All");
    let source = p.add_source(Source {
        path: wav,
        channels: 1,
        sample_rate: RATE as u32,
        frames: 2 * RATE,
    });
    for (t, start) in [(a, 0), (a, 10 * RATE), (b, RATE)] {
        p.add_clip(t, source, start);
    }
    {
        let t = p.track_mut(a).unwrap();
        // Half as fast, its first quarter of a second left out.
        let slow = &mut t.clips[1];
        (slow.stretch, slow.offset, slow.length) = (2.0, RATE / 4, RATE);
        t.clips[0].offset = RATE / 2;
        t.clips[0].length = RATE;
        t.clips[0].fade_in = RATE / 10;
        t.clips[0].fade_out = RATE / 5;
        t.clips[0].muted = true;
        t.mute = true;
        t.solo = true;
        t.stereo = false;
        t.color = [10, 200, 30];
        let points = |target, values: [f32; 2]| {
            let mut lane = AutomationLane::new(target);
            lane.points = vec![
                AutomationPoint::new(0, values[0], CurveShape::Step),
                AutomationPoint::new(RATE, values[1], CurveShape::Step),
            ];
            lane
        };
        t.automation
            .push(points(AutomationTarget::Pan, [-0.5, 1.0]));
        t.automation
            .push(points(AutomationTarget::Mute, [0.0, 1.0]));
    }
    let state = base64::encode(b"settings of the plugin");
    let guid = "vst3:00112233445566778899AABBCCDDEEFF";
    for effect in ["clap:org.someone.amp", guid, "vst2:73796E65", "eq"] {
        let id = routing::add_insert(&mut p, Channel::Track(a), effect, Default::default());
        let i = routing::find_insert_mut(&mut p, Channel::Track(a), id.unwrap()).unwrap();
        i.bypass = effect.starts_with("clap");
        i.name = Some(format!("My {effect}"));
    }
    let amp = p.track(a).unwrap().inserts[0].id;
    let amp = routing::find_insert_mut(&mut p, Channel::Track(a), amp).unwrap();
    amp.state = Some(state.clone());
    routing::add_insert(
        &mut p,
        Channel::Master,
        "clap:org.someone.bare",
        Default::default(),
    );

    let out = dir.join("Out.dawproject");
    let warnings = dawproject::export(&p, None, &out).unwrap();
    assert!(
        warnings.contains(&Warning::Left("eq".into())),
        "{warnings:?}"
    );
    let imported = import(&out).unwrap();
    let q = read(&imported);
    assert_eq!(q.name, "Ro & <Co>");
    let bpm = |beat| q.tempo.bpm_at_beat(beat);
    assert!((bpm(5.9) - 100.0).abs() < 1e-6 && (bpm(6.1) - 140.0).abs() < 1e-6);
    assert_eq!(q.tempo.signatures(), p.tempo.signatures());

    let (was, is) = (p.track(a).unwrap(), track(&q, "Guitar"));
    assert_eq!(
        (is.mute, is.solo, is.stereo, is.color),
        (true, true, false, was.color)
    );
    assert_eq!(track(&q, "All").kind, TrackKind::Vca, "{vca:?}");
    for (was, is) in was.clips.iter().zip(&is.clips) {
        let read = |c: &audiostrada_core::Clip| {
            (c.start, c.length, c.offset, c.fade_in, c.fade_out, c.muted)
        };
        assert_eq!(read(was), read(is));
        assert!((was.stretch - is.stretch).abs() < 1e-6);
    }
    assert_eq!(q.sources.len(), 1, "the file they share is stored once");
    for was in &was.automation {
        let is = is
            .automation
            .iter()
            .find(|l| l.target == was.target)
            .unwrap();
        for (was, is) in was.points.iter().zip(&is.points) {
            assert_eq!((was.time, was.shape), (is.time, is.shape));
            assert!(near(was.value, is.value), "{} {}", was.value, is.value);
        }
    }
    let inserts: Vec<_> = is
        .inserts
        .iter()
        .map(|i| (i.effect.as_str(), i.bypass))
        .collect();
    assert_eq!(inserts, [("clap:org.someone.amp", true), (guid, false)]);
    assert_eq!(is.inserts[0].state.as_ref(), Some(&state));
    assert_eq!(
        is.inserts[0].name.as_deref(),
        Some("My clap:org.someone.amp")
    );
    assert_eq!(q.master.inserts[0].effect, "clap:org.someone.bare");
}
