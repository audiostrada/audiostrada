//! Projects of other DAWs: DAWproject (Bitwig, Studio One, Cubase…) read and written, Reaper's
//! `.rpp` read. An imported project becomes an AudioStrada project in a folder of its own next
//! to the file, its media copied in or referenced where they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use audiostrada_core::automation::{AutomationLane, AutomationPoint, AutomationTarget, CurveShape};
use audiostrada_core::file::{self, ProjectPaths};
use audiostrada_core::tempo::TimeSignature;
use audiostrada_core::{Project, Source, SourceId, TrackId, names};

pub mod dawproject;
mod reaper;
mod vstpreset;
mod zip;

/// Something of the other project AudioStrada could not take as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Warning {
    /// An effect or instrument of the other DAW, left out.
    Left(String),
    /// A plugin kept without its settings.
    NoSettings(String),
    /// A media file that was not found.
    Missing(PathBuf),
}

#[derive(Debug)]
pub struct Imported {
    /// The AudioStrada project written.
    pub file: PathBuf,
    pub warnings: Vec<Warning>,
}

/// A file this module reads.
pub fn is_foreign(path: &Path) -> bool {
    matches!(extension(path).as_str(), "dawproject" | "rpp")
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Reads a project of another DAW and writes it as an AudioStrada project, in a new folder
/// next to it.
pub fn import(path: &Path) -> Result<Imported, String> {
    let stem = path.file_stem().map_or_else(
        || "Imported".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let parent = path.parent().unwrap_or(Path::new("."));
    let mut name = stem.clone();
    let mut n = 2;
    while parent.join(&name).exists() {
        name = format!("{stem} {n}");
        n += 1;
    }
    let paths = ProjectPaths::in_new_folder(parent, &name);
    std::fs::create_dir_all(paths.audio_dir()).map_err(|e| e.to_string())?;
    let result = match extension(path).as_str() {
        "dawproject" => dawproject::import(path, &paths, &name),
        "rpp" => reaper::import(path, &paths, &name),
        other => Err(format!("unknown project format .{other}")),
    };
    let (project, warnings) = match result {
        Ok(done) => done,
        Err(e) => {
            let _ = std::fs::remove_dir_all(paths.dir());
            return Err(e);
        }
    };
    file::save(&project, &paths).map_err(|e| e.to_string())?;
    Ok(Imported {
        file: paths.file,
        warnings,
    })
}

/// Bars counted from one signature change to the next, given in order.
struct Bars {
    beat: f64,
    bar: u32,
    per_bar: f64,
}

impl Bars {
    fn new(numerator: u32, denominator: u32) -> Self {
        Self {
            beat: 0.0,
            bar: 0,
            per_bar: f64::from(numerator.max(1)) * 4.0 / f64::from(denominator.max(1)),
        }
    }

    /// The change at `beat` to a new signature, on the nearest bar.
    fn change(&mut self, beat: f64, numerator: u32, denominator: u32) -> TimeSignature {
        let bars = ((beat - self.beat) / self.per_bar).round().max(0.0);
        let bar = self.bar.saturating_add(bars as u32);
        *self = Self {
            beat: self.beat + bars * self.per_bar,
            bar,
            ..Self::new(numerator, denominator)
        };
        TimeSignature {
            bar,
            numerator,
            denominator,
        }
    }
}

/// A project being built from another one.
struct Build {
    project: Project,
    paths: ProjectPaths,
    warnings: Vec<Warning>,
    sources: BTreeMap<PathBuf, SourceId>,
}

impl Build {
    fn new(paths: &ProjectPaths, name: &str, rate: u32) -> Self {
        Self {
            project: Project::new(name, rate),
            paths: paths.clone(),
            warnings: Vec::new(),
            sources: BTreeMap::new(),
        }
    }

    /// The source of the audio file at `path`, read once.
    fn source(&mut self, path: &Path) -> Option<SourceId> {
        if let Some(&id) = self.sources.get(path) {
            return Some(id);
        }
        let Ok((channels, sample_rate, frames)) = audiostrada_media::probe(path) else {
            self.warn(Warning::Missing(path.to_path_buf()));
            return None;
        };
        let id = self.project.add_source(Source {
            path: self.paths.relativize(path),
            channels,
            sample_rate,
            frames,
        });
        self.sources.insert(path.to_path_buf(), id);
        Some(id)
    }

    /// Writes `data` into the project's audio folder as `name` (made unique) and gives its path.
    fn store(&self, name: &str, data: &[u8]) -> Option<PathBuf> {
        let base = Path::new(name).file_name()?.to_string_lossy();
        let target = names::free(&self.paths.audio_dir(), |n| names::numbered(&base, n));
        std::fs::write(&target, data).ok()?;
        Some(target)
    }

    fn warn(&mut self, warning: Warning) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Adds automation points to a track's (or the master's) lane for `target`.
    fn automate(
        &mut self,
        track: Option<TrackId>,
        target: AutomationTarget,
        points: Vec<(u64, f32, bool)>,
    ) {
        if points.is_empty() {
            return;
        }
        let lanes = match track {
            Some(t) => match self.project.track_mut(t) {
                Some(t) => &mut t.automation,
                None => return,
            },
            None => &mut self.project.master.automation,
        };
        let mut lane = AutomationLane::new(target);
        for (time, value, step) in points {
            let shape = if step {
                CurveShape::Step
            } else {
                CurveShape::Linear
            };
            lane.points.retain(|p| p.time != time);
            lane.points.push(AutomationPoint::new(time, value, shape));
        }
        lane.points.sort_by_key(|p| p.time);
        lanes.push(lane);
    }
}

/// Linear gain to decibels.
fn db(gain: f64) -> f32 {
    if gain <= 1e-6 {
        -144.0
    } else {
        (20.0 * gain.log10()) as f32
    }
}

fn gain(db: f32) -> f64 {
    if db <= -144.0 {
        0.0
    } else {
        10f64.powf(f64::from(db) / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiostrada_core::routing::Channel;
    use audiostrada_core::tempo::{TempoMap, TempoPoint, TimeSignature};
    use audiostrada_core::{Marker, Note, TrackKind, TrackSend};

    #[test]
    fn a_project_exported_as_dawproject_comes_back_the_same() {
        let dir = audiostrada_core::scratch::dir("dawproject-round-trip");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("tone.wav");
        let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        audiostrada_media::write_wav(
            &wav,
            &audiostrada_media::AudioData::new(vec![tone.clone(), tone], 48_000),
        )
        .unwrap();

        let mut p = Project::new("Song", 48_000);
        p.tempo = TempoMap::new(
            vec![TempoPoint {
                beat: 0.0,
                bpm: 100.0,
            }],
            vec![TimeSignature {
                bar: 0,
                numerator: 3,
                denominator: 4,
            }],
        );
        let bus = p.add_track("Drums");
        let kick = p.add_track("Kick");
        let keys = p.add_track("Keys");
        let verb = p.add_track("Reverb");
        let source = p.add_source(Source {
            path: wav.clone(),
            channels: 2,
            sample_rate: 48_000,
            frames: 48_000,
        });
        p.add_clip(kick, source, 96_000);
        p.add_midi_clip(
            keys,
            48_000,
            96_000,
            vec![Note {
                start: 24_000,
                length: 12_000,
                key: 60,
                velocity: 100,
                ..Note::default()
            }],
        );
        audiostrada_core::routing::add_insert(
            &mut p,
            Channel::Track(keys),
            "synth",
            BTreeMap::new(),
        );
        for (id, kind) in [(bus, TrackKind::Bus), (verb, TrackKind::Bus)] {
            p.track_mut(id).unwrap().kind = kind;
        }
        let k = p.track_mut(kick).unwrap();
        k.parent = Some(bus);
        k.gain_db = -6.0;
        k.pan = -0.5;
        k.sends.push(TrackSend {
            target: verb,
            gain_db: -12.0,
            pre_fader: false,
            mute: false,
        });
        let mut lane = AutomationLane::new(AutomationTarget::Gain);
        lane.points = vec![
            AutomationPoint::new(0, 0.0, CurveShape::Linear),
            AutomationPoint::new(48_000, -12.0, CurveShape::Linear),
        ];
        k.automation.push(lane);
        let id = p.new_marker_id();
        p.markers.push(Marker {
            id,
            position: 144_000,
            name: "Chorus".into(),
        });

        let out = dir.join("song.dawproject");
        let warnings = dawproject::export(&p, None, &out).unwrap();
        assert_eq!(warnings, [Warning::Left("synth".into())]);
        let imported = import(&out).unwrap();
        let q = file::load(&imported.file).unwrap();

        assert_eq!(q.name, "Song");
        assert!((q.tempo.bpm_at_beat(0.0) - 100.0).abs() < 1e-6);
        assert_eq!(q.tempo.signatures()[0].numerator, 3);
        let names: Vec<&str> = q.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Drums", "Kick", "Keys", "Reverb"]);
        let by = |n: &str| q.tracks.iter().find(|t| t.name == n).unwrap();
        let (qbus, qkick, qkeys, qverb) = (by("Drums"), by("Kick"), by("Keys"), by("Reverb"));
        assert_eq!(qbus.kind, TrackKind::Bus);
        assert_eq!(qkick.parent, Some(qbus.id));
        assert!((qkick.gain_db + 6.0).abs() < 0.01 && (qkick.pan + 0.5).abs() < 1e-4);
        assert_eq!(qkick.sends.len(), 1);
        assert_eq!(qkick.sends[0].target, qverb.id);
        assert!((qkick.sends[0].gain_db + 12.0).abs() < 0.01);
        let clip = &qkick.clips[0];
        assert_eq!((clip.start, clip.length), (96_000, 48_000));
        let s = &q.sources[&clip.source];
        assert_eq!((s.channels, s.frames), (2, 48_000));
        let notes = qkeys.clips[0].notes.as_ref().unwrap();
        assert_eq!(
            (qkeys.clips[0].start, notes[0].start, notes[0].key),
            (48_000, 24_000, 60)
        );
        assert_eq!(qkeys.inserts[0].effect, "synth");
        let gain = &qkick.automation[0];
        assert_eq!(gain.target, AutomationTarget::Gain);
        assert!((gain.points[1].value + 12.0).abs() < 0.01);
        assert_eq!(q.markers[0].position, 144_000);
    }

    /// What a DAW wrote: `xml` as its project, a tone of a second beside and inside the archive.
    fn from_daw(name: &str, xml: &str, more: &[(&str, &[u8])]) -> (Project, Vec<Warning>) {
        let dir = audiostrada_core::scratch::dir(&format!("dawproject-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("beside.wav");
        let tone = audiostrada_media::AudioData::new(vec![vec![0.1; 48_000]], 48_000);
        audiostrada_media::write_wav(&wav, &tone).unwrap();
        let out = dir.join("Song.dawproject");
        let mut zip = crate::zip::Writer::new(std::fs::File::create(&out).unwrap());
        zip.add("project.xml", xml.as_bytes(), true).unwrap();
        zip.add("audio/in.wav", &std::fs::read(&wav).unwrap(), false)
            .unwrap();
        for (name, data) in more {
            zip.add(name, data, true).unwrap();
        }
        zip.finish().unwrap();
        let imported = import(&out).unwrap();
        (file::load(&imported.file).unwrap(), imported.warnings)
    }

    #[test]
    fn the_devices_of_another_daw_become_ours_or_are_told() {
        let mut state = b"SV3\0".to_vec();
        state.extend_from_slice(&3u32.to_le_bytes());
        state.extend_from_slice(b"abcde");
        let guid = "00112233445566778899AABBCCDDEEFF";
        let preset = vstpreset::to_preset(guid, &state).unwrap();
        let xml = format!(
            r##"<Project version="1.0"><Structure>
  <Track contentType="notes" id="t1" name="Keys" color="#0a14ff80">
    <Channel role="regular" audioChannels="1" id="c1" solo="true"><Devices>
      <Vst3Plugin deviceID="{guid}" deviceName="Three"><State path="plugins/a.vstpreset"/></Vst3Plugin>
      <Vst2Plugin deviceID="73796E65" deviceName="Two"/>
      <AuPlugin deviceID="aufx:abcd:Some" name="Unit"/>
      <ClapPlugin deviceID="org.someone.amp" deviceName="Amp">
        <Enabled value="false"/><State external="true" path="gone.preset"/></ClapPlugin>
      <ClapPlugin deviceName="Nameless"/>
      <BuiltinDevice deviceName="Bitcrusher"/>
      <Equalizer>
        <Band type="highShelf" order="2">
          <Freq unit="hertz" value="8000"/><Gain unit="decibel" value="-3"/><Q value="0.7"/>
          <Enabled value="false"/></Band>
        <Band type="wobble"/>
        <Band type="bell"/>
      </Equalizer>
      <Compressor><Threshold unit="decibel" value="-18"/><Ratio value="4"/>
        <Attack unit="seconds" value="0.01"/><OutputGain unit="linear" value="2"/></Compressor>
      <NoiseGate><Threshold unit="linear" value="0.01"/></NoiseGate>
      <Limiter><Threshold unit="decibel" value="-1"/></Limiter>
    </Devices><Volume unit="decibel" value="-3"/><Pan unit="percent" value="25"/></Channel>
  </Track>
  <Track name="Group" id="g1" contentType="tracks"><Channel role="submix" id="c2"/>
    <Track name="Inside" id="t2" contentType="audio"/></Track>
  <Track name="Riders" id="t3"><Channel role="vca" id="c3"/></Track>
  <Channel role="vca" name="Lone VCA" color="ff0000" id="c4"/>
  <Channel role="master" id="m"><Volume value="0.5"/></Channel>
  <Note/>
</Structure></Project>"##
        );
        let (p, warnings) = from_daw("devices", &xml, &[("plugins/a.vstpreset", &preset)]);
        let by = |n: &str| p.tracks.iter().find(|t| t.name == n).unwrap();
        let keys = by("Keys");
        assert_eq!(
            (keys.color, keys.stereo, keys.solo),
            ([10, 20, 255], false, true)
        );
        assert_eq!((keys.gain_db, keys.pan), (-3.0, -0.5));
        let effects: Vec<_> = keys.inserts.iter().map(|i| i.effect.as_str()).collect();
        let vst3 = format!("vst3:{}", audiostrada_core::vst3_id::from_canonical(guid));
        let ours = ["eq", "compressor", "gate", "limiter"];
        let theirs = [
            &vst3,
            "vst2:73796E65",
            "au:aufx:abcd:Some",
            "clap:org.someone.amp",
        ];
        assert_eq!(
            effects,
            [theirs, ours].concat(),
            "a plugin plays: no synth added"
        );
        assert_eq!(
            keys.inserts[0].state.as_deref(),
            Some(audiostrada_core::base64::encode(&state).as_str())
        );
        assert!(keys.inserts[3].bypass && !keys.inserts[0].bypass);
        let eq = &keys.inserts[4].params;
        for (id, value) in [
            ("b1_used", 1.0),
            ("b1_type", 2.0),
            ("b1_freq", 8000.0),
            ("b1_gain", -3.0),
            ("b1_slope", 1.0),
            ("b1_bypass", 1.0),
            ("b3_type", 0.0),
        ] {
            assert_eq!(eq.get(id), Some(&value), "{id}");
        }
        assert!(!eq.contains_key("b2_used"), "an unknown band is left out");
        let comp = &keys.inserts[5].params;
        assert_eq!(
            (comp["threshold"], comp["ratio"], comp["attack"]),
            (-18.0, 4.0, 10.0)
        );
        assert!((comp["makeup"] - 6.02).abs() < 0.01);
        assert!((keys.inserts[6].params["threshold"] + 40.0).abs() < 0.01);
        assert_eq!(keys.inserts[7].params["ceiling"], -1.0);
        for told in [
            Warning::NoSettings("Two".into()),
            Warning::NoSettings("Unit".into()),
            Warning::NoSettings("Amp".into()),
            Warning::Left("Nameless".into()),
            Warning::Left("Bitcrusher".into()),
        ] {
            assert!(warnings.contains(&told), "{told:?} in {warnings:?}");
        }
        assert_eq!(warnings.len(), 5);

        assert_eq!(by("Group").kind, TrackKind::Bus);
        assert_eq!(by("Inside").parent, Some(by("Group").id));
        assert_eq!(by("Riders").kind, TrackKind::Vca);
        let lone = by("Lone VCA");
        assert_eq!((lone.kind, lone.color), (TrackKind::Vca, [255, 0, 0]));
        assert!((p.master.gain_db + 6.02).abs() < 0.01);
    }

    #[test]
    fn clips_counted_in_beats_warped_nested_or_shared_fall_in_place() {
        let xml = r#"<Project version="1.0">
<Transport><Tempo unit="bpm" value="120"/><TimeSignature numerator="4" denominator="4"/></Transport>
<Structure>
  <Track contentType="audio" id="t1" name="Audio"><Channel role="regular" id="c1">
    <Volume id="v1" value="1"/><Pan id="p1" value="0.5"/><Mute id="m1" value="false"/></Channel></Track>
  <Track contentType="notes" id="t2" name="Notes"><Channel role="regular" id="c2"/></Track>
</Structure>
<Arrangement>
  <Lanes timeUnit="beats">
    <Lanes track="t1">
      <Clips>
        <Clip time="4" duration="4" fadeInTime="0.5" fadeOutTime="1" enable="false" name="Slow">
          <Warps timeUnit="beats" contentTimeUnit="seconds">
            <Audio><File path="audio/in.wav"/></Audio>
            <Warp time="0" contentTime="0"/><Warp time="4" contentTime="1"/></Warps></Clip>
        <Clip time="12" duration="2" playStart="1" contentTimeUnit="beats">
          <Audio><File path="audio/in.wav"/></Audio></Clip>
        <Clip time="16" contentTimeUnit="seconds" playStart="0.25" playStop="1">
          <Audio><File external="true" path="beside.wav"/></Audio></Clip>
        <Clip time="20" duration="2">
          <Clips><Clip time="0" duration="1"><Audio><File path="audio/in.wav"/></Audio></Clip>
            <Clip time="1.5" duration="4"><Audio><File path="audio/in.wav"/></Audio></Clip>
            <Clip time="3" duration="1"><Audio><File path="audio/in.wav"/></Audio></Clip></Clips></Clip>
        <Clip time="24" duration="2"><Lanes><Clips>
          <Clip time="1" duration="1"><Audio><File path="audio/in.wav"/></Audio></Clip></Clips></Lanes></Clip>
        <Clip time="28" duration="1"><Audio><File path="audio/gone.wav"/></Audio></Clip>
        <Clip time="29" duration="1"><Audio/></Clip>
        <Clip time="30" duration="1"><Video/></Clip>
        <Clip time="31" duration="1"/>
        <Clip time="32"><Audio><File path="audio/in.wav"/></Audio></Clip>
        <Clip/>
      </Clips>
      <Points unit="decibel" timeUnit="seconds"><Target parameter="v1"/>
        <RealPoint time="0" value="-6"/><RealPoint time="1" value="0" interpolation="hold"/>
        <RealPoint value="0"/><BoolPoint time="3" value="true"/></Points>
      <Points><Target parameter="p1"/><RealPoint time="2" value="1"/></Points>
      <Points><Target parameter="m1"/><BoolPoint time="2" value="true"/></Points>
      <Points><Target parameter="unknown"/><RealPoint time="2" value="1"/></Points>
    </Lanes>
    <Lanes track="t2"><Clips>
      <Clip time="0" duration="4" name="Riff" enable="false"><Notes id="n1">
        <Note time="1" duration="1" key="60" vel="0.5" channel="2"/><Note time="3" duration="9" key="62"/>
        <Note time="8" duration="1" key="64"/><Note time="1" duration="1" key="high"/></Notes></Clip>
      <Clip time="8" duration="4" reference="n1"/>
    </Clips></Lanes>
  </Lanes>
  <Markers timeUnit="seconds"><Marker time="3" name="Verse"/><Marker name="nowhere"/></Markers>
  <TempoAutomation timeUnit="seconds"><RealPoint time="30" value="60"/><RealPoint value="9"/></TempoAutomation>
  <TimeSignatureAutomation><TimeSignaturePoint time="60" numerator="3" denominator="4"/>
    <TimeSignaturePoint time="70" numerator="x" denominator="4"/></TimeSignatureAutomation>
</Arrangement></Project>"#;
        let meta = b"<MetaData><Title> Their song </Title></MetaData>";
        let (p, warnings) = from_daw("beats", xml, &[("metadata.xml", meta)]);
        assert_eq!(p.name, "Their song");
        assert_eq!(warnings, [Warning::Missing("audio/gone.wav".into())]);
        assert_eq!(p.tempo.bpm_at_beat(59.0), 120.0);
        assert_eq!(p.tempo.bpm_at_beat(61.0), 60.0);
        let signatures = p.tempo.signatures();
        assert_eq!((signatures.len(), signatures[1].bar), (2, 15));
        assert_eq!((p.markers.len(), p.markers[0].position), (1, 144_000));

        let audio = &p.tracks[0];
        // A beat is 24 000 samples.
        let places: Vec<_> = audio
            .clips
            .iter()
            .map(|c| (c.start, c.length, c.offset))
            .collect();
        assert_eq!(
            places,
            [
                (96_000, 96_000, 0),
                (288_000, 48_000, 24_000),
                (384_000, 36_000, 12_000),
                (480_000, 24_000, 0),
                (516_000, 12_000, 0),
                (600_000, 24_000, 0),
            ]
        );
        let slow = &audio.clips[0];
        assert_eq!(
            (slow.stretch, slow.muted, slow.name.as_str()),
            (2.0, true, "Slow")
        );
        assert_eq!((slow.fade_in, slow.fade_out), (12_000, 24_000));
        assert_eq!(audio.clips[1].name, "in");
        assert_eq!(
            p.sources.len(),
            2,
            "the archive's file, and the one beside it"
        );
        let lane = |target| {
            audio
                .automation
                .iter()
                .find(|l| l.target == target)
                .unwrap()
        };
        let gain = &lane(AutomationTarget::Gain).points;
        let read: Vec<_> = gain.iter().map(|p| (p.time, p.value, p.shape)).collect();
        assert_eq!(
            read,
            [
                (0, -6.0, CurveShape::Linear),
                (48_000, 0.0, CurveShape::Step)
            ]
        );
        assert_eq!(lane(AutomationTarget::Pan).points[0].value, 1.0);
        assert_eq!(lane(AutomationTarget::Mute).points[0].value, 1.0);
        assert_eq!(audio.automation.len(), 3);

        let notes = &p.tracks[1];
        assert_eq!(notes.inserts[0].effect, "synth");
        let starts: Vec<_> = notes.clips.iter().map(|c| c.start).collect();
        assert_eq!(starts, [0, 192_000]);
        assert!(notes.clips[0].muted && notes.clips[0].name == "Riff");
        for clip in &notes.clips {
            let notes = clip.notes.as_ref().unwrap();
            let read: Vec<_> = notes
                .iter()
                .map(|n| (n.start, n.length, n.key, n.velocity, n.channel))
                .collect();
            assert_eq!(
                read,
                [(24_000, 24_000, 60, 64, 2), (72_000, 24_000, 62, 102, 0)]
            );
        }
    }

    #[test]
    fn tracks_inside_the_master_and_lone_bus_channels_are_imported() {
        let dir = audiostrada_core::scratch::dir("dawproject-nested");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("tone.wav");
        let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        audiostrada_media::write_wav(
            &wav,
            &audiostrada_media::AudioData::new(vec![tone.clone(), tone], 48_000),
        )
        .unwrap();
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project version="1.0">
  <Transport><Tempo unit="bpm" value="120"/></Transport>
  <Structure>
    <Track contentType="audio notes" id="t0" name="Master">
      <Channel role="master" audioChannels="2" id="c0"/>
      <Track contentType="audio" id="t1" name="Guitar">
        <Channel role="regular" audioChannels="2" destination="c0" id="c1">
          <Sends><Send destination="c2"><Volume unit="linear" value="0.5"/></Send></Sends>
        </Channel>
      </Track>
    </Track>
    <Channel role="effect" audioChannels="2" name="Reverb" id="c2"/>
  </Structure>
  <Arrangement>
    <Lanes timeUnit="seconds">
      <Lanes track="t1">
        <Clips>
          <Clip time="1" duration="1">
            <Audio channels="2" duration="1" sampleRate="48000">
              <File path="audio/tone.wav"/>
            </Audio>
          </Clip>
        </Clips>
      </Lanes>
    </Lanes>
  </Arrangement>
</Project>"#;
        let out = dir.join("nested.dawproject");
        let mut zip = crate::zip::Writer::new(std::fs::File::create(&out).unwrap());
        zip.add("project.xml", xml.as_bytes(), true).unwrap();
        zip.add("audio/tone.wav", &std::fs::read(&wav).unwrap(), false)
            .unwrap();
        zip.finish().unwrap();

        let imported = import(&out).unwrap();
        let q = file::load(&imported.file).unwrap();
        let names: Vec<&str> = q.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Guitar", "Reverb"]);
        let (guitar, reverb) = (&q.tracks[0], &q.tracks[1]);
        assert_eq!((guitar.parent, reverb.kind), (None, TrackKind::Bus));
        assert_eq!(guitar.clips.len(), 1, "its audio");
        assert_eq!(guitar.clips[0].start, 48_000);
        assert_eq!(guitar.sends.len(), 1);
        assert_eq!(guitar.sends[0].target, reverb.id);
    }
}
