//! Control by agents and scripts: tools that read and change the open project, a Model Context
//! Protocol server (JSON-RPC over stdio) that offers them, and a local channel to reach a
//! running AudioStrada.
//!
//! Positions and lengths are in seconds, or `{"samples": n}`. Tracks are named by id or name,
//! "master" for the master.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use audiostrada_core::edit::{self, StripMode};
use audiostrada_core::model::{MAX_INPUT, Monitoring};
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::tempo::TempoMap;
use audiostrada_core::{ClipId, InsertId, ProjectPaths, TrackId, TrackKind};
use audiostrada_media::FileFormat;
use serde_json::{Value, json};

use crate::document::{AppDirs, Document, ExportSettings, Normalize, Process, StripSettings};
use crate::i18n::tr;
use crate::trf;

/// Longest a headless render or import may take.
const WAIT: Duration = Duration::from_secs(if cfg!(test) { 20 } else { 600 });

pub(crate) fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
    })
}

/// The tools, with their parameters (JSON Schema).
pub fn tool_definitions(live: bool) -> Vec<Value> {
    let track = json!({"description": "track id or name, or \"master\""});
    let time = json!({"description": "seconds, or {\"samples\": n}"});
    let mut tools = vec![
        tool(
            "inspect_project",
            "The project as JSON: tempo, tracks (clips, inserts, sends, level), master, markers.",
            json!({"detail": {"type": "string", "enum": ["summary", "full"]}}),
            &[],
        ),
        tool(
            "list_effects",
            "Built-in effects and instruments with their parameters (id, range, default).",
            json!({}),
            &[],
        ),
        tool(
            "import_audio",
            "Import audio files (WAV, AIFF, FLAC, MP3, OGG, AAC/M4A, ALAC, CAF, audio of MP4/MOV/WebM), each on a new track, or on `track` at `at`.",
            json!({"paths": {"type": "array", "items": {"type": "string"}}, "track": track, "at": time}),
            &["paths"],
        ),
        tool(
            "add_track",
            "Add a track: audio, instrument (MIDI with the built-in synth), bus (tracks are routed to it, sends feed it) or vca.",
            json!({"name": {"type": "string"}, "kind": {"type": "string", "enum": ["audio", "instrument", "bus", "vca"]}}),
            &[],
        ),
        tool(
            "set_track",
            "Change a track's name, level (dB), pan (-1 to 1), mute or solo; for an audio track also its hardware `input` (from 1), `stereo` (that input and the next), `arm`, and `monitor`, when it hears its input: auto (while armed), input (always) or off. Hearing a microphone or a looped cable can howl.",
            json!({"track": track, "name": {"type": "string"}, "gain_db": {"type": "number"}, "pan": {"type": "number"}, "mute": {"type": "boolean"}, "solo": {"type": "boolean"}, "input": {"type": "integer", "minimum": 1, "maximum": MAX_INPUT}, "stereo": {"type": "boolean"}, "arm": {"type": "boolean"}, "monitor": {"type": "string", "enum": ["auto", "input", "off"]}}),
            &["track"],
        ),
        tool(
            "delete_track",
            "Delete a track.",
            json!({"track": track}),
            &["track"],
        ),
        tool(
            "add_insert",
            "Add a built-in effect (see list_effects) at the end of a track's inserts, with optional parameters. Returns its id. `track` may be {\"clip\": id}: the clip's own effects, played on it alone.",
            json!({"track": track, "effect": {"type": "string"}, "params": {"type": "object"}}),
            &["track", "effect"],
        ),
        tool(
            "set_insert",
            "Change an insert's parameters or bypass it.",
            json!({"track": track, "insert": {"type": "integer"}, "params": {"type": "object"}, "bypass": {"type": "boolean"}}),
            &["track", "insert"],
        ),
        tool(
            "load_insert_file",
            "Load a file into an insert's slot (see `files` in list_effects): for amp_rig, `amp` or `pedal1`... take a Neural Amp Modeler capture (.nam, or a folder of captures of one amp), `ir` an impulse response; the rig is set to use it. No `path` removes the file.",
            json!({"track": track, "insert": {"type": "integer"}, "slot": {"type": "string"}, "path": {"type": "string"}}),
            &["track", "insert", "slot"],
        ),
        tool(
            "list_captures",
            "The amp captures and impulse responses of AudioStrada's library (TONE3000 downloads included), to load with load_insert_file.",
            json!({"query": {"type": "string"}, "category": {"type": "string", "enum": ["amp", "full_rig", "effect", "cab", "other"]}}),
            &[],
        ),
        tool(
            "remove_insert",
            "Remove an insert.",
            json!({"track": track, "insert": {"type": "integer"}}),
            &["track", "insert"],
        ),
        tool(
            "plugin_outputs",
            "The outputs of a plugin besides its main one (a drum machine's, a sampler's) and the bus each is heard on. With `heard`, the names of those to give a bus of their own in the mixer, the others losing theirs.",
            json!({"track": track, "insert": {"type": "integer"}, "heard": {"type": "array", "items": {"type": "string"}}}),
            &["track", "insert"],
        ),
        tool(
            "add_send",
            "Send a track to another (a bus).",
            json!({"from": track, "to": track}),
            &["from", "to"],
        ),
        tool(
            "set_tempo",
            "Set a constant tempo and time signature.",
            json!({"bpm": {"type": "number"}, "numerator": {"type": "integer"}, "denominator": {"type": "integer"}}),
            &["bpm"],
        ),
        tool(
            "add_marker",
            "Add a marker.",
            json!({"at": time, "name": {"type": "string"}}),
            &["at"],
        ),
        tool(
            "split",
            "Split the clips under a position (on one track, or all).",
            json!({"at": time, "track": track}),
            &["at"],
        ),
        tool(
            "delete_range",
            "Remove what tracks play between two positions; `ripple` closes the gap.",
            json!({"start": time, "end": time, "tracks": {"type": "array"}, "ripple": {"type": "boolean"}}),
            &["start", "end"],
        ),
        tool(
            "strip_silence",
            "Remove (or keep only, or cut at) the silences of a track's clips.",
            json!({"track": track, "threshold_db": {"type": "number"}, "min_silence_ms": {"type": "number"}, "pad_before_ms": {"type": "number"}, "pad_after_ms": {"type": "number"}, "mode": {"type": "string", "enum": ["strip", "extract", "separate"]}}),
            &["track"],
        ),
        tool(
            "heal",
            "Join clips of a track cut from the same audio that are still in place.",
            json!({"track": track, "start": time, "end": time}),
            &["track"],
        ),
        tool(
            "consolidate",
            "Render what a track plays between two positions to one new clip.",
            json!({"track": track, "start": time, "end": time}),
            &["track", "start", "end"],
        ),
        tool(
            "process_clips",
            "Render a track's clips through a process: \"normalize\" (to peak_db), \"reverse\", or a built-in effect id with params.",
            json!({"track": track, "process": {"type": "string"}, "params": {"type": "object"}, "peak_db": {"type": "number"}, "tail": {"type": "boolean"}}),
            &["track", "process"],
        ),
        tool(
            "export_mix",
            "Render the mix (and stems) to a file: wav16, wav24, wav32, flac16, flac24, mp3 or opus; optional loudness (LUFS) or peak (dB) normalization.",
            json!({"path": {"type": "string"}, "format": {"type": "string"}, "lufs": {"type": "number"}, "peak_db": {"type": "number"}, "stems": {"type": "boolean"}}),
            &["path"],
        ),
        tool("undo", "Undo the last change.", json!({}), &[]),
        tool("redo", "Redo the last undone change.", json!({}), &[]),
        tool(
            "move_clips",
            "Move clips (audio or MIDI) by `by` seconds (negative goes earlier), or so the earliest starts at `to`, and/or onto another `track`. As on the timeline, a clip moved over another covers it (the part underneath goes; undo brings it back) and clips that come to overlap crossfade.",
            json!({"clips": {"type": "array", "items": {"type": "integer"}}, "by": {"description": "signed seconds, or {\"samples\": n}"}, "to": time, "track": track}),
            &["clips"],
        ),
        tool(
            "trim_clip",
            "Trim a clip: `start` moves its start (its end stays), `end` moves its end, within the material it has.",
            json!({"clip": {"type": "integer"}, "start": time, "end": time}),
            &["clip"],
        ),
        tool(
            "duplicate_clips",
            "Duplicate clips right after themselves, or starting at `at`.",
            json!({"clips": {"type": "array", "items": {"type": "integer"}}, "at": time}),
            &["clips"],
        ),
        tool(
            "delete_clips",
            "Delete clips; `ripple` pulls the later clips of their tracks back by the gap.",
            json!({"clips": {"type": "array", "items": {"type": "integer"}}, "ripple": {"type": "boolean"}}),
            &["clips"],
        ),
        tool(
            "set_clip",
            "Change clips: gain_db, fade_in and fade_out (seconds), fade_shape (equal_power, linear, fast, slow, s_curve), muted, name, stretch_to (new length in seconds, audio stretched without changing its pitch), pitch (semitones, audio).",
            json!({"clips": {"type": "array", "items": {"type": "integer"}}, "gain_db": {"type": "number"}, "fade_in": {"type": "number"}, "fade_out": {"type": "number"}, "fade_shape": {"type": "string", "enum": ["equal_power", "linear", "fast", "slow", "s_curve"]}, "muted": {"type": "boolean"}, "name": {"type": "string"}, "stretch_to": {"type": "number"}, "pitch": {"type": "number"}}),
            &["clips"],
        ),
        tool(
            "set_crossfade",
            "Set the crossfade between two neighbouring clips of a track (`left` then `right`) to `length` seconds; 0 removes it.",
            json!({"left": {"type": "integer"}, "right": {"type": "integer"}, "length": {"type": "number"}}),
            &["left", "right", "length"],
        ),
        tool(
            "read_midi_clip",
            "The notes of a MIDI clip, in beats from the clip's start (the clip's place and length too); on a Strada-Drums track, which key plays which drum. Clip ids are in inspect_project with detail \"full\".",
            json!({"clip": {"type": "integer"}}),
            &["clip"],
        ),
        tool(
            "write_midi_clip",
            "Write the notes of a MIDI clip: `replace` (the default) swaps the notes it shows for these, `add` keeps them. Each note: {beat (from the clip's start), length (beats, default 0.25), key (60 = C4; drums: see read_midi_clip), velocity (1-127, default 100), probability (percent, optional)}, or [beat, length, key, velocity] as read_midi_clip gives. The clip lengthens to its last note. One undo step.",
            json!({"clip": {"type": "integer"}, "notes": {"type": "array"}, "mode": {"type": "string", "enum": ["replace", "add"]}}),
            &["clip", "notes"],
        ),
        tool(
            "add_midi_clip",
            "Add a MIDI clip on a track at `at`, `bars` long (default 4), with notes as in write_midi_clip (optional).",
            json!({"track": track, "at": time, "bars": {"type": "number"}, "notes": {"type": "array"}}),
            &["track", "at"],
        ),
        tool(
            "export_midi_file",
            "Write the notes of a track (or of every track) to a standard MIDI file at `path`.",
            json!({"path": {"type": "string"}, "track": track}),
            &["path"],
        ),
        tool(
            "import_midi_file",
            "Import a standard MIDI file: one instrument track per track of the file, at the playhead.",
            json!({"path": {"type": "string"}}),
            &["path"],
        ),
        tool(
            "analyze_audio",
            "Listen to a track (alone, after its effects) or the master (the mix), rendered offline: loudness (LUFS, true peak, range), dynamics over time, stereo image, share of energy per frequency band, resonances, rhythm, and notes on problems. Use it before and after changing the mix.",
            json!({"track": track, "start": time, "end": time}),
            &[],
        ),
        tool(
            "render_spectrum",
            "A picture of the frequency spectrum (20 Hz to 20 kHz) of up to three tracks or the master, rendered offline, drawn over each other: see which frequencies dominate, where sounds overlap, resonances.",
            json!({"tracks": {"type": "array", "items": track, "maxItems": 3, "description": "default: the master"}, "start": time, "end": time}),
            &[],
        ),
        tool(
            "render_spectrogram",
            "A picture of how the frequencies of a track or the master change over time (lighter is louder).",
            json!({"track": track, "start": time, "end": time}),
            &[],
        ),
        tool(
            "render_waveform",
            "A picture of the waveform of a track or the master (clipping in orange) above its short-term loudness over time.",
            json!({"track": track, "start": time, "end": time}),
            &[],
        ),
        tool(
            "compare_audio",
            "Compare two tracks (or a track and the master), each rendered offline: differences of loudness, peaks and frequency balance, and the frequency ranges where they compete (masking).",
            json!({"a": track, "b": track, "start": time, "end": time}),
            &["a", "b"],
        ),
    ];
    tools.extend(crate::mix_tools::definitions(live));
    tools.extend(crate::song_tools::definitions());
    if live {
        tools.push(tool(
            "show",
            "Show something in the window: select tracks and clips, and zoom the timeline on a stretch (`start`, `end`) or on the clips.",
            json!({"tracks": {"type": "array"}, "clips": {"type": "array", "items": {"type": "integer"}}, "start": time, "end": time}),
            &[],
        ));
        tools.push(tool(
            "list_actions",
            "Commands of the menus and shortcuts, by name.",
            json!({}),
            &[],
        ));
        tools.push(tool(
            "run_action",
            "Run a menu command by name, as if chosen in the menu (see list_actions).",
            json!({"name": {"type": "string"}}),
            &["name"],
        ));
    } else {
        tools.push(tool(
            "new_project",
            "Start an empty project, or one from a template.",
            json!({"name": {"type": "string"}, "sample_rate": {"type": "integer"}, "template": {"type": "string", "description": "a project template, from list_templates"}}),
            &[],
        ));
        tools.push(tool(
            "open_project",
            "Open a .strada project.",
            json!({"path": {"type": "string"}}),
            &["path"],
        ));
    }
    tools.push(tool(
        "save_project",
        "Save the project, to `path` (a .strada file) the first time.",
        json!({"path": {"type": "string"}}),
        &[],
    ));
    tools
}

pub(crate) fn seconds_to_samples(value: Option<&Value>, rate: u32) -> Option<u64> {
    let v = value?;
    if let Some(n) = v.get("samples").and_then(Value::as_u64) {
        return Some(n);
    }
    v.as_f64()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| (s * f64::from(rate)).round() as u64)
}

pub(crate) fn track_ref(doc: &Document, value: Option<&Value>) -> Result<Channel, String> {
    let value = value.ok_or("a track is needed")?;
    if let Some(id) = value.get("clip").and_then(Value::as_u64) {
        let clip = ClipId(id);
        return audiostrada_core::edit::clip(doc.project(), clip)
            .map(|_| Channel::Clip(clip))
            .ok_or_else(|| format!("no clip {id}"));
    }
    if value
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("master"))
    {
        return Ok(Channel::Master);
    }
    let project = doc.project();
    let found = match value {
        Value::Number(n) => n
            .as_u64()
            .and_then(|id| project.tracks.iter().find(|t| t.id.0 == id)),
        Value::String(name) => project.tracks.iter().find(|t| t.name == *name).or_else(|| {
            project
                .tracks
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(name))
        }),
        _ => None,
    };
    found
        .map(|t| Channel::Track(t.id))
        .ok_or_else(|| format!("no track {value}"))
}

pub(crate) fn track_id(doc: &Document, value: Option<&Value>) -> Result<TrackId, String> {
    match track_ref(doc, value)? {
        Channel::Track(t) => Ok(t),
        Channel::Master => Err("the master has no clips".into()),
        Channel::Clip(_) => Err("a track is needed here, not a clip".into()),
    }
}

fn track_clips(doc: &Document, track: TrackId) -> Vec<ClipId> {
    doc.project()
        .track(track)
        .map(|t| t.clips.iter().map(|c| c.id).collect())
        .unwrap_or_default()
}

pub(crate) fn params_map(value: Option<&Value>) -> std::collections::BTreeMap<String, f32> {
    value
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_f64().map(|v| (k.clone(), v as f32)))
                .collect()
        })
        .unwrap_or_default()
}

/// Waits for imports, media loading and renders to finish.
fn wait_idle(doc: &mut Document) -> Result<(), String> {
    let end = Instant::now() + WAIT;
    // A project just opened asks for its media at its first update.
    doc.update();
    while doc.busy() || doc.export_progress().is_some() {
        doc.update();
        if Instant::now() > end {
            return Err("timed out waiting for media or a render".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    doc.update();
    Ok(())
}

/// Lets imports, media loading and renders finish, failing on their errors (headless use).
fn settle(doc: &mut Document) -> Result<(), String> {
    wait_idle(doc)?;
    let errors: Vec<String> = doc
        .take_messages()
        .into_iter()
        .filter(|m| crate::i18n::is_error(m))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// The project as JSON.
pub fn inspect(doc: &Document, full: bool) -> Value {
    let project = doc.project();
    let rate = f64::from(project.sample_rate.max(1));
    let secs = |s: u64| (s as f64 / rate * 1000.0).round() / 1000.0;
    let inserts = |list: &[audiostrada_core::Insert]| -> Vec<Value> {
        list.iter()
            .map(|i| {
                let mut v = json!({"id": i.id.0, "effect": i.effect, "bypass": i.bypass});
                if !i.files.is_empty() {
                    v["files"] = json!(i.files);
                }
                if full {
                    v["params"] = json!(i.params);
                }
                v
            })
            .collect()
    };
    let tempo = project.tempo.tempos().first().map_or(120.0, |t| t.bpm);
    let signature = project.tempo.signatures().first().copied();
    let tracks: Vec<Value> = project
        .tracks
        .iter()
        .map(|t| {
            let kind = match t.kind {
                TrackKind::Vca => "vca",
                TrackKind::Bus => "bus",
                TrackKind::Audio if doc.is_instrument_track(t.id) => "instrument",
                TrackKind::Audio => "audio",
            };
            let mut v = json!({
                "id": t.id.0,
                "name": t.name,
                "kind": kind,
                "gain_db": t.gain_db,
                "pan": t.pan,
                "mute": t.mute,
                "solo": t.solo,
                "parent": t.parent.map(|p| p.0),
                "clips": t.clips.len(),
                "inserts": inserts(&t.inserts),
                "sends": t.sends.iter().map(|s| json!({"to": s.target.0, "gain_db": s.gain_db})).collect::<Vec<_>>(),
            });
            if let Some(source) = routing::output_source(project, t.id) {
                v["plugin_output_of"] = json!(source.0);
            }
            if kind == "audio" {
                v["input"] = json!(u32::from(t.input) + 1);
                v["stereo"] = json!(t.stereo);
                v["armed"] = json!(t.armed);
                v["monitor"] = json!(match t.monitor {
                    Monitoring::Auto => "auto",
                    Monitoring::Input => "input",
                    Monitoring::Off => "off",
                });
            }
            if let Some(p) = &t.prepared {
                v["express_mix"] = json!(p.instrument);
            }
            if full {
                v["clips"] = json!(t
                    .clips
                    .iter()
                    .map(|c| {
                        let mut clip = json!({
                            "id": c.id.0,
                            "name": c.name,
                            "start": secs(c.start),
                            "length": secs(c.length),
                            "gain_db": c.gain_db,
                            "fade_in": secs(c.fade_in),
                            "fade_out": secs(c.fade_out),
                            "muted": c.muted,
                            "midi": c.notes.is_some(),
                        });
                        if !c.inserts.is_empty() {
                            clip["inserts"] = json!(inserts(&c.inserts));
                        }
                        clip
                    })
                    .collect::<Vec<_>>());
            }
            v
        })
        .collect();
    json!({
        "name": project.name,
        "file": doc.paths().map(|p| p.file.display().to_string()),
        "sample_rate": project.sample_rate,
        "tempo": tempo,
        "signature": signature.map(|s| format!("{}/{}", s.numerator, s.denominator)),
        "length": secs(project.length()),
        "tracks": tracks,
        "master": {"gain_db": project.master.gain_db, "inserts": inserts(&project.master.inserts)},
        "markers": project.markers.iter().map(|m| json!({"id": m.id.0, "name": m.name, "at": secs(m.position)})).collect::<Vec<_>>(),
        "groups": project.groups.iter().enumerate().map(|(i, g)| json!({"index": i, "name": g.name})).collect::<Vec<_>>(),
        "console": {"model": format!("{:?}", project.console.model).to_lowercase(), "amount": project.console.amount, "off": project.console_off},
        "loop": project.loop_range.filter(|_| !project.loop_off).map(|(a, b)| json!([secs(a), secs(b)])),
        "can_undo": doc.history().undo_label(),
    })
}

fn effects() -> Value {
    json!(audiostrada_dsp::EFFECTS
        .iter()
        .map(|e| json!({
            "files": e.files.iter().map(|f| json!({"slot": f.id, "name": f.name, "extensions": f.extensions})).collect::<Vec<_>>(),
            "id": e.id,
            "name": e.name,
            "category": e.category,
            "instrument": e.instrument,
            "description": e.description,
            "params": e.params.iter().map(|p| {
                let mut v = json!({"id": p.id, "name": p.name, "min": p.min, "max": p.max, "default": p.default, "unit": p.unit});
                if !p.choices.is_empty() {
                    v["choices"] = json!(p.choices);
                }
                v
            }).collect::<Vec<_>>(),
        }))
        .collect::<Vec<_>>())
}

/// Lets the media load before an analysis: live, its messages stay for the window to show.
pub(crate) fn loaded(doc: &mut Document, live: bool) -> Result<(), String> {
    if live {
        wait_idle(doc).or(Ok(()))
    } else {
        settle(doc)
    }
}

fn format(name: Option<&str>) -> Result<FileFormat, String> {
    Ok(match name.unwrap_or("wav24") {
        "wav16" => FileFormat::Wav16,
        "wav24" | "wav" => FileFormat::Wav24,
        "wav32" => FileFormat::Wav32Float,
        "flac16" => FileFormat::Flac16,
        "flac24" | "flac" => FileFormat::Flac24,
        "mp3" => FileFormat::Mp3,
        "opus" => FileFormat::Opus,
        other => return Err(format!("unknown format {other}")),
    })
}

fn category_id(category: crate::captures::Category) -> &'static str {
    use crate::captures::Category;
    match category {
        Category::Amp => "amp",
        Category::FullRig => "full_rig",
        Category::Effect => "effect",
        Category::Cab => "cab",
        Category::Other => "other",
    }
}

/// Whether a slot can take this file, or this folder of files.
fn accepts(slot: &audiostrada_dsp::FileSlot, path: &Path) -> bool {
    let known = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| slot.extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
    };
    if path.is_dir() {
        return slot.kind == audiostrada_dsp::FileKind::Pack
            && std::fs::read_dir(path)
                .is_ok_and(|files| files.flatten().any(|f| known(&f.path())));
    }
    path.is_file() && known(path)
}

/// Gives an insert a file, and sets the rig to play through it as its window does.
fn load_insert_file(doc: &mut Document, live: bool, args: &Value) -> Result<Value, String> {
    let string = |k: &str| args.get(k).and_then(Value::as_str);
    let channel = track_ref(doc, args.get("track"))?;
    let insert = InsertId(
        args.get("insert")
            .and_then(Value::as_u64)
            .ok_or("`insert` id is needed")?,
    );
    let effect = routing::find_insert(doc.project(), channel, insert)
        .map(|i| i.effect.clone())
        .ok_or_else(|| format!("no insert {} there", insert.0))?;
    let slots = audiostrada_dsp::info(&effect).map_or(&[][..], |e| e.files);
    let wanted = string("slot").ok_or("`slot` is needed")?;
    let slot = slots.iter().find(|s| s.id == wanted).ok_or_else(|| {
        let ids: Vec<&str> = slots.iter().map(|s| s.id).collect();
        format!("{effect} has no slot {wanted} (it has: {})", ids.join(", "))
    })?;
    let Some(path) = string("path").map(PathBuf::from) else {
        doc.set_effect_file(channel, insert, slot.id, None)?;
        return Ok(json!("removed"));
    };
    if !path.exists() {
        return Err(format!("no file {}", path.display()));
    }
    // A downloaded cabinet is a folder of impulses.
    let path = match slot.id {
        "ir" => crate::captures::first_impulse(&path).unwrap_or(path),
        _ => path,
    };
    if !accepts(slot, &path) {
        return Err(format!(
            "slot {} takes {} files",
            slot.id,
            slot.extensions.join(", ")
        ));
    }
    let mut params = Vec::new();
    if effect == "amp_rig" {
        params = audiostrada_dsp::rig::file_params(slot.id);
        // A full rig already has its cabinet.
        if slot.id == "amp" && crate::captures::has_cab(&path) {
            params.push(("cab".into(), audiostrada_dsp::rig::DIRECT as f32));
        }
    }
    // An import ending meanwhile would be the edit taken back below.
    loaded(doc, live)?;
    let edited = doc.set_effect_file_with(channel, insert, slot.id, Some(&path), &params)?;
    let waited = loaded(doc, live);
    let error = match doc.player().effect_file(insert, slot.id) {
        Some(Ok(text)) => return Ok(json!({"loaded": text, "file": path})),
        Some(Err(e)) => e.clone(),
        None => match waited {
            Ok(()) => return Ok(json!({"loaded": null, "file": path})),
            Err(e) => e,
        },
    };
    if edited {
        doc.history_mut().withdraw();
    }
    Err(format!("cannot load {}: {error}", path.display()))
}

/// Runs a tool on `doc`. `live` is a running AudioStrada: renders and imports go on in the
/// background there, while headless calls wait for them.
pub fn call_tool(
    doc: &mut Document,
    live: bool,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let rate = doc.project().sample_rate;
    let arg = |k: &str| args.get(k);
    let string = |k: &str| args.get(k).and_then(Value::as_str);
    let time = |k: &str| seconds_to_samples(args.get(k), rate);
    let wait = |doc: &mut Document| if live { Ok(()) } else { settle(doc) };
    // Headless, nothing else brings the player up to the project between two calls: an insert
    // added would not be there for the next one (a plugin's parameters...).
    if !live {
        doc.update();
    }
    if let Some(answer) = crate::mix_tools::call(doc, name, args) {
        return answer;
    }
    if let Some(answer) = crate::song_tools::call(doc, live, name, args) {
        return answer;
    }
    match name {
        "inspect_project" => Ok(inspect(doc, string("detail") == Some("full"))),
        "list_effects" => Ok(effects()),
        "import_audio" => {
            let paths: Vec<PathBuf> = arg("paths")
                .and_then(Value::as_array)
                .ok_or("`paths` is a list of files")?
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect();
            if let Some(missing) = paths.iter().find(|p| !p.exists()) {
                return Err(format!("no file {}", missing.display()));
            }
            match arg("track") {
                Some(t) => {
                    let track = track_id(doc, Some(t))?;
                    doc.import_at(&paths, Some(track), time("at").unwrap_or(0));
                }
                None => doc.import(&paths),
            }
            wait(doc)?;
            Ok(inspect(doc, false)["tracks"].clone())
        }
        "add_track" => {
            let kind = string("kind").unwrap_or("audio");
            let n = doc.project().tracks.len() + 1;
            let mut created = None;
            doc.history_mut().edit(tr("Add track"), |p| {
                created = Some(match kind {
                    "vca" => routing::add_vca(p, string("name").unwrap_or("VCA")),
                    "bus" => routing::add_bus(p, string("name").unwrap_or(&trf!("Bus {n}", n = n))),
                    "instrument" => {
                        let t =
                            p.add_track(string("name").unwrap_or(&trf!("Instrument {n}", n = n)));
                        routing::add_insert(p, Channel::Track(t), "synth", Default::default());
                        t
                    }
                    _ => p.add_track(string("name").unwrap_or(&trf!("Audio {n}", n = n))),
                });
            });
            Ok(json!({"id": created.map(|t| t.0)}))
        }
        "set_track" => {
            let channel = track_ref(doc, arg("track"))?;
            let gain = arg("gain_db")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| {
                    (v as f32).clamp(
                        audiostrada_core::model::MIN_GAIN_DB,
                        audiostrada_core::model::MAX_TRACK_GAIN_DB,
                    )
                });
            let pan = arg("pan")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(-1.0, 1.0));
            let mute = arg("mute").and_then(Value::as_bool);
            let solo = arg("solo").and_then(Value::as_bool);
            let name = string("name").map(str::to_owned);
            let input = match arg("input") {
                Some(v) => Some(
                    v.as_u64()
                        .filter(|n| (1..=u64::from(MAX_INPUT)).contains(n))
                        .map(|n| n as u16 - 1)
                        .ok_or_else(|| format!("`input` goes from 1 to {MAX_INPUT}"))?,
                ),
                None => None,
            };
            let stereo = arg("stereo").and_then(Value::as_bool);
            let arm = arg("arm").and_then(Value::as_bool);
            let monitor = match string("monitor") {
                Some("auto") => Some(Monitoring::Auto),
                Some("input") => Some(Monitoring::Input),
                Some("off") => Some(Monitoring::Off),
                Some(_) => return Err("`monitor` is auto, input or off".into()),
                None => None,
            };
            if input.is_some() || stereo.is_some() || arm.is_some() || monitor.is_some() {
                let audio = matches!(channel, Channel::Track(id)
                    if !doc.is_instrument_track(id)
                        && doc.project().track(id).is_some_and(|t| t.kind == TrackKind::Audio));
                if !audio {
                    return Err("only an audio track has a hardware input".into());
                }
            }
            doc.history_mut()
                .edit(tr("Change track"), |p| match channel {
                    Channel::Master => {
                        if let Some(g) = gain {
                            p.master.gain_db = g;
                        }
                    }
                    Channel::Track(id) => {
                        if let Some(t) = p.track_mut(id) {
                            if let Some(g) = gain {
                                t.gain_db = g;
                            }
                            if let Some(v) = pan {
                                t.pan = v;
                            }
                            if let Some(v) = mute {
                                t.mute = v;
                            }
                            if let Some(v) = solo {
                                t.solo = v;
                            }
                            if let Some(n) = name {
                                t.name = n;
                            }
                            if let Some(n) = input {
                                t.input = n;
                            }
                            if let Some(v) = stereo {
                                t.stereo = v;
                            }
                            if let Some(v) = monitor {
                                t.monitor = v;
                            }
                        }
                    }
                    Channel::Clip(_) => {}
                });
            // Arming is not an edit of the song, as with the R buttons.
            if let (Some(on), Channel::Track(id)) = (arm, channel) {
                doc.history_mut().modify_unrecorded(|p| {
                    audiostrada_core::groups::set_switch(
                        p,
                        id,
                        audiostrada_core::groups::Link::Arm,
                        on,
                    );
                });
            }
            Ok(json!("ok"))
        }
        "delete_track" => {
            let id = track_id(doc, arg("track"))?;
            doc.history_mut().edit(tr("Delete track"), |p| {
                p.remove_track(id);
                p.prune_sources();
            });
            Ok(json!("ok"))
        }
        "add_insert" => {
            let channel = track_ref(doc, arg("track"))?;
            let effect = string("effect").ok_or("`effect` is needed")?;
            let plugin = audiostrada_plugins::parse_key(effect).is_some()
                && doc.player().plugins().find(effect).is_some();
            if audiostrada_dsp::info(effect).is_none() && !plugin {
                return Err(format!(
                    "no built-in effect or installed plugin {effect} (see list_effects, list_plugins)"
                ));
            }
            let params = params_map(arg("params"));
            let mut added = None;
            doc.history_mut().edit(tr("Add insert"), |p| {
                added = routing::add_insert(p, channel, effect, params);
            });
            added
                .map(|i| json!({"insert": i.0}))
                .ok_or_else(|| "cannot add it there".into())
        }
        "set_insert" | "remove_insert" => {
            let channel = track_ref(doc, arg("track"))?;
            let insert = InsertId(
                arg("insert")
                    .and_then(Value::as_u64)
                    .ok_or("`insert` id is needed")?,
            );
            if routing::find_insert(doc.project(), channel, insert).is_none() {
                return Err(format!("no insert {} there", insert.0));
            }
            if name == "remove_insert" {
                doc.history_mut().edit(tr("Remove insert"), |p| {
                    routing::remove_insert(p, channel, insert)
                });
                return Ok(json!("ok"));
            }
            let params = params_map(arg("params"));
            let bypass = arg("bypass").and_then(Value::as_bool);
            doc.history_mut().edit(tr("Change insert"), |p| {
                for (k, v) in &params {
                    routing::set_insert_param(p, channel, insert, k, *v);
                }
                if let Some(b) = bypass {
                    routing::set_bypass(p, channel, insert, b);
                }
            });
            Ok(json!("ok"))
        }
        "plugin_outputs" => {
            let track = track_id(doc, arg("track"))?;
            let insert = InsertId(
                arg("insert")
                    .and_then(Value::as_u64)
                    .ok_or("`insert` id is needed")?,
            );
            let outputs = doc
                .player_mut()
                .plugin_outputs(Channel::Track(track), insert)
                .to_vec();
            if let Some(heard) = arg("heard").and_then(Value::as_array) {
                let unknown = heard
                    .iter()
                    .find(|h| outputs.iter().all(|o| h.as_str() != Some(o.name.as_str())));
                if let Some(unknown) = unknown {
                    return Err(format!("no output {unknown}"));
                }
                for output in &outputs {
                    let on = heard
                        .iter()
                        .any(|h| h.as_str() == Some(output.name.as_str()));
                    doc.set_plugin_output(track, insert, output, on);
                }
            }
            let strip = |channel| {
                let mut tracks = doc.project().tracks.iter();
                tracks.find_map(|t| {
                    let o = t.plugin_output?;
                    ((o.insert, o.channel) == (insert, channel)).then_some(t.id.0)
                })
            };
            Ok(json!(
                outputs
                    .iter()
                    .map(|o| json!({"name": o.name, "stereo": o.stereo, "bus": strip(o.channel)}))
                    .collect::<Vec<_>>()
            ))
        }
        "load_insert_file" => load_insert_file(doc, live, args),
        "list_captures" => {
            let query = string("query").unwrap_or("").to_lowercase();
            let wanted = string("category");
            Ok(json!(
                crate::captures::library()
                    .iter()
                    .map(|p| (p, category_id(p.category)))
                    .filter(|(p, c)| {
                        wanted.is_none_or(|w| w == *c)
                            && format!("{} {}", p.title, p.detail)
                                .to_lowercase()
                                .contains(&query)
                    })
                    .map(|(p, c)| json!({
                        "title": p.title,
                        "detail": p.detail,
                        "category": c,
                        "captures": p.count,
                        "gain": p.gain,
                        "favorite": p.favorite,
                        "path": p.path,
                    }))
                    .collect::<Vec<_>>()
            ))
        }
        "add_send" => {
            let from = track_id(doc, arg("from"))?;
            let to = track_id(doc, arg("to"))?;
            let mut result = Ok(());
            doc.history_mut()
                .edit(tr("Add send"), |p| result = routing::add_send(p, from, to));
            result.map_err(|e| e.to_string())?;
            Ok(json!("ok"))
        }
        "set_tempo" => {
            let bpm = arg("bpm")
                .and_then(Value::as_f64)
                .filter(|b| (10.0..=999.0).contains(b));
            let bpm = bpm.ok_or("`bpm` between 10 and 999")?;
            let numerator = arg("numerator")
                .and_then(Value::as_u64)
                .unwrap_or(4)
                .clamp(1, 32) as u32;
            let denominator = arg("denominator").and_then(Value::as_u64).unwrap_or(4) as u32;
            if ![1, 2, 4, 8, 16].contains(&denominator) {
                return Err("`denominator` is 1, 2, 4, 8 or 16".into());
            }
            if !doc.change_tempo(tr("Tempo"), None, None, |_| {
                TempoMap::constant(bpm, numerator, denominator)
            }) {
                return Err("the tempo cannot change while recording".into());
            }
            Ok(json!("ok"))
        }
        "add_marker" => {
            let at = time("at").ok_or("`at` is needed")?;
            let name = string("name").map(str::to_owned);
            doc.history_mut().edit(tr("Add marker"), |p| {
                let id = edit::add_marker(p, at);
                if let (Some(n), Some(m)) = (name, p.markers.iter_mut().find(|m| m.id == id)) {
                    m.name = n;
                }
            });
            Ok(json!("ok"))
        }
        "split" => {
            let at = time("at").ok_or("`at` is needed")?;
            let ids: Vec<ClipId> = match arg("track") {
                Some(t) => {
                    let track = track_id(doc, Some(t))?;
                    let ids = track_clips(doc, track);
                    // No ids would split every track.
                    if ids.is_empty() {
                        return Ok(json!({"new_clips": 0}));
                    }
                    ids
                }
                None => Vec::new(),
            };
            let mut created = Vec::new();
            doc.history_mut()
                .edit(tr("Split"), |p| created = edit::split(p, at, &ids));
            Ok(json!({"new_clips": created.len()}))
        }
        "delete_range" => {
            let (start, end) = (time("start").ok_or("`start`")?, time("end").ok_or("`end`")?);
            let tracks: Vec<TrackId> = match arg("tracks").and_then(Value::as_array) {
                Some(list) => list
                    .iter()
                    .map(|t| track_id(doc, Some(t)))
                    .collect::<Result<_, _>>()?,
                None => doc.project().tracks.iter().map(|t| t.id).collect(),
            };
            let ripple = arg("ripple").and_then(Value::as_bool).unwrap_or(false);
            doc.history_mut().edit(tr("Delete range"), |p| {
                edit::delete_range(p, &tracks, start, end, ripple)
            });
            Ok(json!("ok"))
        }
        "strip_silence" => {
            let track = track_id(doc, arg("track"))?;
            let number = |k: &str, default: f32| {
                arg(k).and_then(Value::as_f64).map_or(default, |v| v as f32)
            };
            let base = StripSettings::default();
            let settings = StripSettings {
                threshold_db: number("threshold_db", base.threshold_db),
                min_silence_ms: number("min_silence_ms", base.min_silence_ms),
                pad_before_ms: number("pad_before_ms", base.pad_before_ms),
                pad_after_ms: number("pad_after_ms", base.pad_after_ms),
            };
            let mode = match string("mode").unwrap_or("strip") {
                "extract" => StripMode::Extract,
                "separate" => StripMode::Separate,
                _ => StripMode::Strip,
            };
            loaded(doc, live)?;
            let clips: Vec<ClipId> = track_clips(doc, track);
            let found = doc.find_sound(&clips, &settings);
            let left = doc.strip_silence(&found, mode);
            Ok(json!({"clips": left.len()}))
        }
        "heal" => {
            let track = track_id(doc, arg("track"))?;
            let start = time("start").unwrap_or(0);
            let end = time("end").unwrap_or(u64::MAX);
            Ok(json!({"joined": doc.heal(&[track], start, end)}))
        }
        "consolidate" => {
            let track = track_id(doc, arg("track"))?;
            let (start, end) = (time("start").ok_or("`start`")?, time("end").ok_or("`end`")?);
            doc.consolidate(&[(track, start, end)])?;
            wait(doc)?;
            Ok(json!("ok"))
        }
        "process_clips" => {
            let track = track_id(doc, arg("track"))?;
            let process = match string("process").ok_or("`process` is needed")? {
                "normalize" => {
                    Process::Normalize(arg("peak_db").and_then(Value::as_f64).unwrap_or(-1.0) as f32)
                }
                "reverse" => Process::Reverse,
                effect if audiostrada_dsp::info(effect).is_some() => Process::Effect {
                    id: effect.to_owned(),
                    params: params_map(arg("params")),
                    tail: arg("tail").and_then(Value::as_bool).unwrap_or(false),
                },
                other => return Err(format!("unknown process {other}")),
            };
            let clips: Vec<ClipId> = track_clips(doc, track);
            doc.process_clips(&clips, &process)?;
            wait(doc)?;
            Ok(json!("ok"))
        }
        "export_mix" => {
            let path = PathBuf::from(string("path").ok_or("`path` is needed")?);
            let normalize = match (
                arg("lufs").and_then(Value::as_f64),
                arg("peak_db").and_then(Value::as_f64),
            ) {
                (Some(l), _) => Normalize::Loudness(l as f32),
                (None, Some(p)) => Normalize::Peak(p as f32),
                _ => Normalize::Off,
            };
            let settings = ExportSettings {
                format: format(string("format"))?,
                normalize,
                stems: arg("stems").and_then(Value::as_bool).unwrap_or(false),
                ..ExportSettings::default()
            };
            let written = path.with_extension(settings.format.extension());
            loaded(doc, live)?;
            doc.start_export(settings, &path)?;
            wait(doc)?;
            Ok(json!({"file": written.display().to_string()}))
        }
        "move_clips" => {
            let ids = crate::clip_tools::ids(args)?;
            let target = match arg("track") {
                Some(v) => match track_ref(doc, Some(v))? {
                    Channel::Track(t) => Some(t),
                    Channel::Master | Channel::Clip(_) => {
                        return Err("clips go on tracks, not the master".into());
                    }
                },
                None => None,
            };
            let by = crate::clip_tools::signed(arg("by"), rate);
            crate::clip_tools::move_clips(doc, &ids, by, time("to"), target)
        }
        "trim_clip" => {
            let ids = crate::clip_tools::ids(args)?;
            crate::clip_tools::trim(doc, ids[0], time("start"), time("end"))
        }
        "duplicate_clips" => {
            let ids = crate::clip_tools::ids(args)?;
            crate::clip_tools::duplicate(doc, &ids, time("at"))
        }
        "delete_clips" => {
            let ids = crate::clip_tools::ids(args)?;
            let ripple = arg("ripple").and_then(Value::as_bool).unwrap_or(false);
            crate::clip_tools::delete(doc, &ids, ripple)
        }
        "set_clip" => {
            let ids = crate::clip_tools::ids(args)?;
            crate::clip_tools::set(doc, &ids, args)
        }
        "set_crossfade" => {
            let id = |k: &str| {
                arg(k)
                    .and_then(Value::as_u64)
                    .map(ClipId)
                    .ok_or(format!("`{k}` is needed"))
            };
            let length = time("length").ok_or("`length` is needed")?;
            crate::clip_tools::crossfade(doc, id("left")?, id("right")?, length)
        }
        "read_midi_clip" => {
            let id = arg("clip")
                .and_then(Value::as_u64)
                .ok_or("`clip` is needed")?;
            crate::midi_tools::read(doc, id)
        }
        "write_midi_clip" => {
            let id = arg("clip")
                .and_then(Value::as_u64)
                .ok_or("`clip` is needed")?;
            crate::midi_tools::write(doc, id, arg("notes"), string("mode") == Some("add"))
        }
        "add_midi_clip" => {
            let Channel::Track(track) = track_ref(doc, arg("track"))? else {
                return Err("MIDI clips go on a track, not the master".into());
            };
            let at = time("at").ok_or("`at` is needed")?;
            let bars = arg("bars").and_then(Value::as_f64).unwrap_or(4.0);
            crate::midi_tools::add_clip(doc, track, at, bars, arg("notes"))
        }
        "export_midi_file" => {
            let path = PathBuf::from(string("path").ok_or("`path` is needed")?);
            let track = match arg("track") {
                Some(v) => match track_ref(doc, Some(v))? {
                    Channel::Track(t) => Some(t),
                    Channel::Master | Channel::Clip(_) => None,
                },
                None => None,
            };
            doc.export_midi(&path, track)?;
            Ok(json!({"file": path.display().to_string()}))
        }
        "import_midi_file" => {
            let path = PathBuf::from(string("path").ok_or("`path` is needed")?);
            let tracks = doc.import_midi(&path)?;
            Ok(json!({"tracks_added": tracks}))
        }
        "analyze_audio" => {
            loaded(doc, live)?;
            let target = match arg("track") {
                Some(v) => track_ref(doc, Some(v))?,
                None => Channel::Master,
            };
            let start = time("start");
            let (report, name) = crate::listening::render(doc, target, start, time("end"))?;
            let from = start.unwrap_or(0) as f64 / f64::from(rate);
            let mut out =
                crate::listening::describe(&report, &name, target == Channel::Master, from);
            let soloed: Vec<String> = doc
                .project()
                .tracks
                .iter()
                .filter(|t| t.solo)
                .map(|t| t.name.clone())
                .collect();
            if target == Channel::Master
                && !soloed.is_empty()
                && let Some(notes) = out["notes"].as_array_mut()
            {
                notes.insert(
                    0,
                    json!(format!(
                        "only the soloed tracks are heard: {}",
                        soloed.join(", ")
                    )),
                );
            }
            Ok(out)
        }
        "render_spectrum" => {
            loaded(doc, live)?;
            let targets: Vec<Channel> = match arg("tracks").and_then(Value::as_array) {
                Some(list) if !list.is_empty() => list
                    .iter()
                    .take(3)
                    .map(|v| track_ref(doc, Some(v)))
                    .collect::<Result<_, _>>()?,
                _ => vec![Channel::Master],
            };
            let mut heard = Vec::new();
            for t in targets {
                let h = crate::listening::hear(doc, t, time("start"), time("end"))?;
                let r = audiostrada_dsp::report::report(&h.left, &h.right, h.rate);
                heard.push((h, r));
            }
            let span = heard[0].0.span();
            let sounds: Vec<(String, &audiostrada_dsp::report::Report)> =
                heard.iter().map(|(h, r)| (h.name.clone(), r)).collect();
            let png = crate::plots::spectrum(&sounds, &span);
            let text = format!(
                "Spectrum of {}, {span}, smoothed over a sixth of an octave, in dB under the loudest point; {}",
                sounds
                    .iter()
                    .map(|s| s.0.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                if sounds.len() > 1 {
                    "blue, orange and green in that order"
                } else {
                    "blue"
                }
            );
            Ok(crate::listening::picture(&png, text))
        }
        "render_spectrogram" => {
            loaded(doc, live)?;
            let target = match arg("track") {
                Some(v) => track_ref(doc, Some(v))?,
                None => Channel::Master,
            };
            let h = crate::listening::hear(doc, target, time("start"), time("end"))?;
            let (cols, rows, low, high) = (360, 160, 30.0, 16_000.0);
            let cells = audiostrada_dsp::report::spectrogram(
                &h.left, &h.right, h.rate, cols, rows, low, high,
            );
            let grid = crate::plots::Cells {
                values: &cells,
                columns: cols,
                rows,
                low,
                high,
            };
            let png = crate::plots::spectrogram(&h.name, &grid, h.from, h.seconds(), &h.span());
            Ok(crate::listening::picture(
                &png,
                format!(
                    "Spectrogram of {}, {}: time across, 30 Hz to 16 kHz up in octaves, lighter is louder (72 dB of range)",
                    h.name,
                    h.span()
                ),
            ))
        }
        "render_waveform" => {
            loaded(doc, live)?;
            let target = match arg("track") {
                Some(v) => track_ref(doc, Some(v))?,
                None => Channel::Master,
            };
            let h = crate::listening::hear(doc, target, time("start"), time("end"))?;
            let env = audiostrada_dsp::report::envelope(&h.left, &h.right, 1092);
            let lufs = audiostrada_dsp::report::loudness_curve(&h.left, &h.right, h.rate, 364);
            let reference = (target == Channel::Master).then_some(-14.0);
            let png = crate::plots::waveform(
                &h.name,
                &env,
                &lufs,
                h.from,
                h.seconds(),
                reference,
                &h.span(),
            );
            Ok(crate::listening::picture(
                &png,
                format!(
                    "Waveform of {} (blue, orange where it reaches full scale) and its short-term loudness (green), {}",
                    h.name,
                    h.span()
                ),
            ))
        }
        "compare_audio" => {
            loaded(doc, live)?;
            let (a, b) = (track_ref(doc, arg("a"))?, track_ref(doc, arg("b"))?);
            let (start, end) = (time("start"), time("end"));
            let (ra, na) = crate::listening::render(doc, a, start, end)?;
            let (rb, nb) = crate::listening::render(doc, b, start, end)?;
            Ok(crate::listening::compare(&ra, &rb, [&na, &nb]))
        }
        "undo" => Ok(json!({"undone": doc.history_mut().undo()})),
        "redo" => Ok(json!({"redone": doc.history_mut().redo()})),
        "new_project" if !live => {
            let mut fresh = Document::new(doc.dirs().clone());
            fresh.set_plugins(doc.player().plugins().clone());
            let name = string("name").unwrap_or("Untitled").to_owned();
            let rate = arg("sample_rate").and_then(Value::as_u64).map(|r| r as u32);
            let mut project = match string("template") {
                Some(t) => {
                    let root = crate::templates::root();
                    crate::templates::named(root.as_deref(), crate::templates::Kind::Project, t)?
                }
                None => audiostrada_core::Project::new(&name, 48_000),
            };
            project.name = name;
            project.sample_rate = rate.unwrap_or(project.sample_rate);
            fresh.history_mut().replace(project, false);
            *doc = fresh;
            Ok(json!("ok"))
        }
        "open_project" if !live => {
            let path = Path::new(string("path").ok_or("`path` is needed")?);
            let plugins = doc.player().plugins().clone();
            *doc = Document::open(path, doc.dirs().clone()).map_err(|e| e.to_string())?;
            doc.set_plugins(plugins);
            settle(doc)?;
            Ok(inspect(doc, false))
        }
        "save_project" => {
            match string("path") {
                Some(path) => {
                    let path =
                        PathBuf::from(path).with_extension(audiostrada_core::file::EXTENSION);
                    doc.save_as(ProjectPaths::new(path))
                        .map_err(|e| e.to_string())?
                }
                None if doc.paths().is_some() => doc.save().map_err(|e| e.to_string())?,
                None => return Err("the project has no file yet: give a `path`".into()),
            }
            Ok(json!({"file": doc.paths().map(|p| p.file.display().to_string())}))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

const INSTRUCTIONS: &str = "AudioStrada is a digital audio workstation. Inspect the project with \
inspect_project, add tracks, import audio, add built-in effects (list_effects) and change the \
mix, edit clips (split, strip_silence, heal, consolidate, process_clips) and export the mix. \
Hear what you change with analyze_audio (a track or the master) and compare_audio (masking). \
Read and write the notes of MIDI clips with read_midi_clip and write_midi_clip (drum maps included). \
Arrange with move_clips, trim_clip, duplicate_clips, delete_clips, set_clip and set_crossfade. \
Positions are seconds or {\"samples\": n}; tracks are named by id or name, or \"master\".";

/// Ready-made requests the assistant offers: (name, description, arguments, text).
type Prompt = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);
const PROMPTS: [Prompt; 4] = [
    (
        "mix_check",
        "Check the mix of the open project and list what to fix",
        &[],
        "Check the mix of my open AudioStrada project. Call inspect_project with detail full, then analyze_audio on the master and sections or analyze_sections if there are markers. Compare the tracks that share the low end and the mids with compare_audio, and look at render_spectrum of the main ones. Then tell me, most important first, what you hear: balance, masking, resonances, loudness, dynamics, stereo, problems. Propose a fix for each, but change nothing before I agree.",
    ),
    (
        "master_for_streaming",
        "Bring the master to streaming loudness without clipping",
        &[(
            "target_lufs",
            "integrated loudness to reach, -14 by default",
        )],
        "Prepare the master of my open AudioStrada project for streaming at {target_lufs} LUFS integrated (-14 if no value), with true peaks under -1 dBTP. Analyze the master first, then set its chain (a limiter or the maximizer last, with list_effects and list_presets to choose) and its levels, and analyze again until the figures are right. Keep the dynamics as musical as possible, and tell me what you changed, step by step.",
    ),
    (
        "vary_drums",
        "Vary the drum patterns from section to section",
        &[(
            "style",
            "the feel to keep or reach, for example trap, rock, house",
        )],
        "Vary the drums of my open AudioStrada project from section to section, in a {style} style. Find the drum track and its MIDI clips with inspect_project (detail full) and read_midi_clip, and the sections with the sections tool. Keep the groove and the sounds, but give each section its own pattern: sparser intro, hi-hat variations in the verses, fills on the toms before a change, a fuller last chorus. Write them with write_midi_clip, one clip at a time, and tell me what you did where.",
    ),
    (
        "write_part",
        "Write a new instrument part that fits the song",
        &[
            ("instrument", "what to write: bass line, chords, lead, pad…"),
            ("style", "the style"),
        ],
        "Write a {instrument} part in a {style} style for my open AudioStrada project. Find the key with detect_key, the tempo and sections with inspect_project and sections, and listen to what is there. Add an instrument track with a fitting preset (list_presets on the synth), then write the part with add_midi_clip, section by section. Check the balance with analyze_audio and compare_audio, then tell me what you wrote.",
    ),
];

/// What answers MCP tool calls: a document here, or a running AudioStrada.
pub trait Backend {
    fn tools(&self) -> Vec<Value>;
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String>;
}

/// A project of its own, without a window.
pub struct Headless(pub Document);

impl std::fmt::Debug for Headless {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Headless")
    }
}

impl Headless {
    pub fn new() -> Self {
        Self(Document::new(AppDirs::default()))
    }

    /// With these third-party plugins installed, for every project it opens or starts.
    pub fn with_plugins(plugins: audiostrada_plugins::scan::Database) -> Self {
        let mut doc = Document::new(AppDirs::default());
        doc.set_plugins(plugins);
        Self(doc)
    }
}

impl Default for Headless {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for Headless {
    fn tools(&self) -> Vec<Value> {
        tool_definitions(false)
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        call_tool(&mut self.0, false, name, args)
    }
}

fn result(value: Result<Value, String>) -> Value {
    match value {
        Ok(v) if v.get("image_png").is_some() => json!({
            "content": [
                {"type": "image", "data": v["image_png"], "mimeType": "image/png"},
                {"type": "text", "text": v["text"].as_str().unwrap_or("")},
            ],
            "isError": false,
        }),
        Ok(v) => {
            let text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string());
            json!({"content": [{"type": "text", "text": text}], "isError": false})
        }
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    }
}

/// Answers one JSON-RPC message (`None` for notifications).
pub fn handle(backend: &mut dyn Backend, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(json!({}));
    let answer: Result<Value, (i64, String)> = match method {
        "initialize" => {
            const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| VERSIONS.contains(v))
                .unwrap_or(VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}, "prompts": {}},
                "serverInfo": {"name": "audiostrada", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": backend.tools()})),
        "prompts/list" => Ok(
            json!({"prompts": PROMPTS.iter().map(|(name, description, arguments, _)| {
            json!({"name": name, "description": description, "arguments": arguments.iter().map(|(a, d)| json!({"name": a, "description": d, "required": false})).collect::<Vec<_>>()})
        }).collect::<Vec<_>>()}),
        ),
        "prompts/get" => {
            let wanted = params.get("name").and_then(Value::as_str).unwrap_or("");
            match PROMPTS.iter().find(|p| p.0 == wanted) {
                Some((_, description, arguments, text)) => {
                    let mut text = (*text).to_owned();
                    for (a, _) in *arguments {
                        let given = params
                            .get("arguments")
                            .and_then(|v| v.get(*a))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        text = text.replace(
                            &format!("{{{a}}}"),
                            if given.is_empty() {
                                "(your choice)"
                            } else {
                                given
                            },
                        );
                    }
                    Ok(
                        json!({"description": description, "messages": [{"role": "user", "content": {"type": "text", "text": text}}]}),
                    )
                }
                None => Err((-32602, format!("no prompt {wanted}"))),
            }
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Ok(result(backend.call(name, &args)))
        }
        "" => Err((-32600, "invalid request".into())),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match answer {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, m)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": m}})
        }
    })
}

/// Serves MCP over newline-delimited JSON until the input ends.
pub fn serve(
    backend: &mut dyn Backend,
    input: impl BufRead,
    mut out: impl Write,
) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| handle(backend, m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(message) => handle(backend, &message),
            Err(e) => Some(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}}),
            ),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// A tool call from the control channel, answered on the UI thread.
#[derive(Debug)]
pub struct Request {
    pub tool: String,
    pub args: Value,
    pub reply: std::sync::mpsc::Sender<Result<Value, String>>,
}

/// Where the control channel's token is kept (readable by the user only).
fn token_file() -> Option<PathBuf> {
    // The user's own folder, whatever the profile: `audiostrada mcp --connect` looks there. The
    // acceptance suite looks in its profile, and leaves the token of the user's window alone.
    let dir = if cfg!(test) || crate::probe::enabled() {
        crate::config_dir()
    } else {
        audiostrada_core::profile::user_config_dir()
    };
    dir.map(|d| d.join("audiostrada").join("control-token"))
}

fn write_token(token: &str) -> Result<(), String> {
    let file = token_file().ok_or("no configuration folder")?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&file).map_err(|e| e.to_string())?;
    out.write_all(token.as_bytes()).map_err(|e| e.to_string())
}

/// The control channel while it listens; dropping it closes the port.
#[derive(Debug)]
pub struct Server {
    pub requests: std::sync::mpsc::Receiver<Request>,
    pub port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Server {
    /// A server without a socket, and the sender its requests come from (tests).
    #[cfg(test)]
    pub(crate) fn for_test() -> (Self, std::sync::mpsc::Sender<Request>) {
        let (send, requests) = std::sync::mpsc::channel();
        let server = Self {
            requests,
            port: 0,
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        (server, send)
    }

    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        // Wakes the listener up, which then sees it should stop.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Listens on `127.0.0.1:port` for tool calls: one JSON object per line,
/// `{"token": ..., "tool": ..., "arguments": {...}}`, answered with `{"ok": ...}` or
/// `{"error": ...}`. The token is written to a file only this user can read.
pub fn listen(port: u16) -> Result<Server, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    write_token(&token)?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::Builder::new()
        .name("control".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let sender = sender.clone();
                let token = token.clone();
                let _ = std::thread::Builder::new()
                    .name("control-client".into())
                    .spawn(move || answer_client(stream, &token, &sender));
            }
        })
        .map_err(|e| e.to_string())?;
    tracing::info!(port, "control channel listening on 127.0.0.1");
    Ok(Server {
        requests: receiver,
        port,
        stop,
    })
}

fn answer_client(
    stream: std::net::TcpStream,
    token: &str,
    sender: &std::sync::mpsc::Sender<Request>,
) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    for line in std::io::BufReader::new(stream).lines() {
        let Ok(line) = line else {
            return;
        };
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(m) if m.get("token").and_then(Value::as_str) != Some(token) => {
                json!({"error": "wrong token"})
            }
            Ok(m) => {
                let (reply, answer) = std::sync::mpsc::channel();
                let request = Request {
                    tool: m
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    args: m.get("arguments").cloned().unwrap_or(json!({})),
                    reply,
                };
                if sender.send(request).is_err() {
                    return;
                }
                match answer.recv_timeout(WAIT) {
                    Ok(Ok(v)) => json!({"ok": v}),
                    Ok(Err(e)) => json!({"error": e}),
                    Err(_) => json!({"error": "AudioStrada did not answer"}),
                }
            }
            Err(e) => json!({"error": format!("bad request: {e}")}),
        };
        if writeln!(out, "{reply}").is_err() {
            return;
        }
    }
}

/// A running AudioStrada, reached through its control channel when a tool is called: the
/// assistant can start before AudioStrada, and keeps working when it is restarted.
struct Remote {
    port: u16,
    link: Option<Link>,
}

struct Link {
    reader: std::io::BufReader<std::net::TcpStream>,
    writer: std::net::TcpStream,
    token: String,
}

const NOT_RUNNING: &str = "AudioStrada is not open, or AI assistants are off in it (Help, AI assistants): open AudioStrada and switch them on, then try again";

impl Remote {
    fn connect(&self) -> Result<Link, String> {
        let token = token_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .ok_or(NOT_RUNNING)?;
        let writer = std::net::TcpStream::connect(("127.0.0.1", self.port))
            .map_err(|_| NOT_RUNNING.to_owned())?;
        let reader = std::io::BufReader::new(writer.try_clone().map_err(|e| e.to_string())?);
        Ok(Link {
            reader,
            writer,
            token: token.trim().to_owned(),
        })
    }

    fn exchange(link: &mut Link, request: &Value) -> Result<String, String> {
        writeln!(link.writer, "{request}").map_err(|e| e.to_string())?;
        let mut line = String::new();
        link.reader
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if line.is_empty() {
            return Err("closed".into());
        }
        Ok(line)
    }
}

impl Backend for Remote {
    fn tools(&self) -> Vec<Value> {
        tool_definitions(true)
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let mut request = json!({"tool": name, "arguments": args});
        // A link that broke (AudioStrada restarted) is made again once.
        let mut line = None;
        for _ in 0..2 {
            if self.link.is_none() {
                self.link = Some(self.connect()?);
            }
            let link = self.link.as_mut().expect("linked");
            request["token"] = json!(link.token);
            match Self::exchange(link, &request) {
                Ok(l) => {
                    line = Some(l);
                    break;
                }
                Err(_) => self.link = None,
            }
        }
        let line = line.ok_or(NOT_RUNNING)?;
        let reply: Value =
            serde_json::from_str(&line).map_err(|e| format!("AudioStrada closed: {e}"))?;
        if reply.get("error").and_then(Value::as_str) == Some("wrong token") {
            self.link = None;
        }
        match (reply.get("ok"), reply.get("error")) {
            (Some(v), _) => Ok(v.clone()),
            (_, Some(e)) => Err(e.as_str().unwrap_or("error").to_owned()),
            _ => Err("unexpected answer".into()),
        }
    }
}

/// MCP on stdio, driving the AudioStrada that listens on `port` (AI assistants switched on,
/// or started with `--control <port>`), reached at the first tool call.
pub fn serve_remote(port: u16) -> Result<(), String> {
    let mut remote = Remote { port, link: None };
    let stdin = std::io::stdin();
    serve(&mut remote, stdin.lock(), std::io::stdout()).map_err(|e| e.to_string())
}

/// Names of the actions, for `list_actions`.
pub fn actions() -> Value {
    json!(
        crate::actions::Action::ALL
            .iter()
            .map(|a| json!({"name": a.name(), "menu": a.category()}))
            .collect::<Vec<_>>()
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn call(backend: &mut Headless, name: &str, args: Value) -> Result<Value, String> {
        backend.call(name, &args)
    }

    /// A value for argument `key` of a tool, from its name and its schema.
    pub(crate) fn guess(key: &str, schema: &Value, ctx: &Guess) -> Value {
        let kind = schema
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("string");
        if let Some(first) = schema.get("enum").and_then(|e| e.get(0)) {
            return first.clone();
        }
        let one = match key {
            k if k.contains("clip") || k == "left" || k == "right" => json!(ctx.clips[0]),
            k if k.contains("track")
                || k == "to"
                || k == "target"
                || k == "from"
                || k == "reference" =>
            {
                json!(ctx.track)
            }
            k if k.contains("path") || k.contains("file") || k == "output" => json!(ctx.file),
            "start" | "at" | "position" => json!(0.25),
            "end" => json!(1.5),
            "effect" | "insert" => json!("eq"),
            "name" | "label" | "title" => json!("Test"),
            _ => match kind {
                "number" => json!(1.0),
                "integer" => json!(1),
                "boolean" => json!(true),
                "array" => json!([]),
                "object" => json!({}),
                _ => json!("A"),
            },
        };
        if kind == "array" && !one.is_array() {
            json!([one])
        } else {
            one
        }
    }

    pub(crate) struct Guess {
        pub track: String,
        pub clips: Vec<u64>,
        pub file: String,
    }

    #[test]
    fn every_tool_answers_any_arguments_without_a_panic() {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir("every-tool");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("drums.wav");
        let hits: Vec<f32> = (0..96_000)
            .map(|n| {
                if n % 12_000 < 800 {
                    ((n as f32) * 0.07).sin() * 0.8
                } else {
                    0.0
                }
            })
            .collect();
        write_wav(&wav, &AudioData::new(vec![hits], 48_000)).unwrap();
        let mut doc = Document::new(crate::document::AppDirs::default());
        doc.import(std::slice::from_ref(&wav));
        settle(&mut doc).unwrap();
        doc.history_mut().edit("MIDI", |p| {
            let t = p.add_track("Keys");
            p.add_midi_clip(t, 0, 96_000, Vec::new());
            audiostrada_core::edit::add_marker(p, 48_000);
        });
        let track = doc.project().tracks[0].name.clone();
        let clips: Vec<u64> = doc
            .project()
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.id.0))
            .collect();
        let ctx = Guess {
            track,
            clips,
            file: wav.to_string_lossy().into_owned(),
        };
        for definition in tool_definitions(false) {
            let name = definition["name"].as_str().unwrap().to_owned();
            let _ = call_tool(&mut doc, false, &name, &json!({}));
            let mut args = serde_json::Map::new();
            if let Some(props) = definition["inputSchema"]["properties"].as_object() {
                for (key, schema) in props {
                    args.insert(key.clone(), guess(key, schema, &ctx));
                }
            }
            // Files written go to the test's folder.
            for key in ["path", "file", "output"] {
                if args.contains_key(key)
                    && (name.starts_with("export") || name.starts_with("save"))
                {
                    args.insert(
                        key.into(),
                        json!(dir.join(format!("{name}.out")).to_string_lossy()),
                    );
                }
            }
            let _ = call_tool(&mut doc, false, &name, &Value::Object(args));
        }
        while doc.history_mut().undo().is_some() {}
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tools_build_and_inspect_a_mix() {
        let mut b = Headless::new();
        let id = call(&mut b, "add_track", json!({"name": "Bass"})).unwrap()["id"].clone();
        call(&mut b, "add_track", json!({"name": "Bus"})).unwrap();
        call(
            &mut b,
            "set_track",
            json!({"track": "bass", "gain_db": -4.5, "pan": -0.3}),
        )
        .unwrap();
        let insert = call(&mut b, "add_insert", json!({"track": id, "effect": "eq"})).unwrap();
        let insert = insert["insert"].as_u64().unwrap();
        call(
            &mut b,
            "set_insert",
            json!({"track": "Bass", "insert": insert, "bypass": true}),
        )
        .unwrap();
        call(&mut b, "add_send", json!({"from": "Bass", "to": "Bus"})).unwrap();
        call(
            &mut b,
            "set_tempo",
            json!({"bpm": 90, "numerator": 6, "denominator": 8}),
        )
        .unwrap();
        call(
            &mut b,
            "add_marker",
            json!({"at": {"samples": 48_000}, "name": "Verse"}),
        )
        .unwrap();
        let project = call(&mut b, "inspect_project", json!({})).unwrap();
        let bass = &project["tracks"][0];
        assert_eq!(
            (bass["gain_db"].as_f64(), bass["pan"].as_f64()),
            (Some(-4.5), Some(-0.3f32 as f64))
        );
        assert_eq!(bass["inserts"][0]["bypass"], true);
        assert_eq!(bass["sends"].as_array().unwrap().len(), 1);
        assert_eq!(project["signature"], "6/8");
        assert_eq!(project["markers"][0]["at"], 1.0);
        assert!(
            call(
                &mut b,
                "add_insert",
                json!({"track": "Bass", "effect": "nope"})
            )
            .is_err()
        );
        assert!(call(&mut b, "set_track", json!({"track": "Nobody"})).is_err());
        assert_eq!(
            call(&mut b, "undo", json!({})).unwrap()["undone"],
            "Add marker"
        );
    }

    #[test]
    fn a_rig_is_given_its_impulse_and_plays_through_it() {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir("rig-files");
        std::fs::create_dir_all(&dir).unwrap();
        let (ir, junk) = (dir.join("body.wav"), dir.join("junk.nam"));
        let decay: Vec<f32> = (0..2_000).map(|n| (-(n as f32) / 200.0).exp()).collect();
        write_wav(&ir, &AudioData::new(vec![decay], 48_000)).unwrap();
        std::fs::write(&junk, "not a capture").unwrap();
        let mut b = Headless::new();
        call(&mut b, "add_track", json!({"name": "Cello"})).unwrap();
        let rig = call(
            &mut b,
            "add_insert",
            json!({"track": "Cello", "effect": "amp_rig"}),
        )
        .unwrap()["insert"]
            .clone();
        let load = |b: &mut Headless, slot: &str, path: &Path| {
            call(
                b,
                "load_insert_file",
                json!({"track": "Cello", "insert": rig, "slot": slot, "path": path}),
            )
        };
        let before = b.0.project().tracks[0].inserts[0].clone();
        assert!(load(&mut b, "nope", &ir).unwrap_err().contains("pedal1"));
        assert!(load(&mut b, "amp", &ir).is_err());
        assert!(load(&mut b, "ir", &dir.join("missing.wav")).is_err());
        assert_eq!(b.0.project().tracks[0].inserts[0].files, before.files);

        load(&mut b, "ir", &ir).unwrap();
        let insert = &b.0.project().tracks[0].inserts[0];
        assert!(insert.files.contains_key("ir"));
        let cabs = audiostrada_dsp::rig::CABS;
        assert_eq!(cabs[insert.params["cab"] as usize], "Impulse response");
        // The file and the cabinet are one step to undo.
        call(&mut b, "undo", json!({})).unwrap();
        let insert = &b.0.project().tracks[0].inserts[0];
        assert_eq!(
            (&insert.files, &insert.params),
            (&before.files, &before.params)
        );

        // A folder of impulses gives its first one.
        load(&mut b, "ir", &dir).unwrap();
        assert!(b.0.project().tracks[0].inserts[0].files["ir"].ends_with("body.wav"));
        call(&mut b, "undo", json!({})).unwrap();

        // A broken capture is refused, and leaves the rig as it was.
        let _processor = b.0.processor(48_000, 256);
        assert!(load(&mut b, "amp", &junk).is_err());
        let insert = &b.0.project().tracks[0].inserts[0];
        assert_eq!(
            (&insert.files, &insert.params),
            (&before.files, &before.params)
        );
        assert_eq!(b.0.history().redo_label(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_capture_loaded_again_keeps_the_edit_before_it() {
        let dir = audiostrada_core::scratch::dir("rig-broken-twice");
        std::fs::create_dir_all(&dir).unwrap();
        let junk = dir.join("junk.nam");
        std::fs::write(&junk, "not a capture").unwrap();
        let mut b = Headless::new();
        call(&mut b, "add_track", json!({"name": "Cello"})).unwrap();
        let rig = call(
            &mut b,
            "add_insert",
            json!({"track": "Cello", "effect": "amp_rig"}),
        )
        .unwrap()["insert"]
            .clone();
        let _processor = b.0.processor(48_000, 256);
        // The window keeps a file it could not read in its slot.
        let id = InsertId(rig.as_u64().unwrap());
        let channel = Channel::Track(b.0.project().tracks[0].id);
        let params = audiostrada_dsp::rig::file_params("amp");
        b.0.set_effect_file_with(channel, id, "amp", Some(&junk), &params)
            .unwrap();
        call(
            &mut b,
            "set_track",
            json!({"track": "Cello", "gain_db": -6}),
        )
        .unwrap();
        for _ in 0..2 {
            let args = json!({"track": "Cello", "insert": rig, "slot": "amp", "path": junk});
            assert!(call(&mut b, "load_insert_file", args).is_err());
            let track = &b.0.project().tracks[0];
            assert_eq!(track.gain_db, -6.0);
            assert!(track.inserts[0].files.contains_key("amp"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_track_is_given_its_input_and_armed() {
        let mut b = Headless::new();
        call(&mut b, "add_track", json!({"name": "Cello"})).unwrap();
        call(&mut b, "add_track", json!({"name": "Echo", "kind": "bus"})).unwrap();
        call(
            &mut b,
            "set_track",
            json!({"track": "Cello", "input": 2, "arm": true, "monitor": "input"}),
        )
        .unwrap();
        let project = call(&mut b, "inspect_project", json!({})).unwrap();
        let cello = &project["tracks"][0];
        assert_eq!(b.0.project().tracks[0].input, 1);
        assert_eq!(
            (&cello["input"], &cello["armed"]),
            (&json!(2), &json!(true))
        );
        assert_eq!(cello["monitor"], "input");
        for wrong in [
            json!({"track": "Cello", "input": 0}),
            json!({"track": "Cello", "input": MAX_INPUT + 1}),
            json!({"track": "Cello", "input": 65_536}),
            json!({"track": "Cello", "monitor": "loud"}),
            json!({"track": "Echo", "arm": true}),
            json!({"track": "master", "input": 1}),
        ] {
            assert!(call(&mut b, "set_track", wrong).is_err());
        }
    }

    #[test]
    fn mcp_speaks_json_rpc() {
        let mut b = Headless::new();
        let input = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "nope"}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "nope"}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let mut out = Vec::new();
        serve(&mut b, input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 4, "no reply to the notification");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
        assert!(replies[1]["result"]["tools"].as_array().unwrap().len() > 20);
        assert_eq!(replies[2]["result"]["isError"], true);
        assert_eq!(replies[3]["error"]["code"], -32601);
    }

    #[test]
    fn json_rpc_batches_errors_and_pings() {
        let mut b = Headless::new();
        let input = format!(
            "{}\n\nnot json\n{}\n{}\n",
            json!([
                {"jsonrpc": "2.0", "id": 1, "method": "ping"},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
            ]),
            json!({"jsonrpc": "2.0", "id": 2}),
            json!([{"jsonrpc": "2.0", "method": "notifications/cancelled"}]),
        );
        let mut out = Vec::new();
        serve(&mut b, input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 3, "a batch of notifications gets no reply");
        assert_eq!(
            replies[0],
            json!([{"jsonrpc": "2.0", "id": 1, "result": {}}])
        );
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[2]["error"]["code"], -32600);
        let unknown =
            json!({"id": 3, "method": "initialize", "params": {"protocolVersion": "1999"}});
        let reply = handle(&mut b, &unknown).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    }

    #[test]
    fn tools_differ_live_and_headless() {
        let names = |live| -> Vec<String> {
            tool_definitions(live)
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let (live, headless) = (names(true), names(false));
        assert!(live.contains(&"run_action".into()) && !live.contains(&"open_project".into()));
        assert!(
            headless.contains(&"open_project".into()) && !headless.contains(&"run_action".into())
        );
        assert!(live.contains(&"save_project".into()) && headless.contains(&"save_project".into()));
        assert_eq!(
            actions().as_array().unwrap().len(),
            crate::actions::Action::ALL.len()
        );
        let effects = effects();
        assert!(effects.as_array().unwrap().iter().any(|e| e["id"] == "eq"));
    }

    #[test]
    fn arguments_are_read_leniently() {
        assert_eq!(seconds_to_samples(Some(&json!(1.5)), 48_000), Some(72_000));
        assert_eq!(
            seconds_to_samples(Some(&json!({"samples": 7})), 48_000),
            Some(7)
        );
        assert_eq!(seconds_to_samples(Some(&json!(-1.0)), 48_000), None);
        assert_eq!(seconds_to_samples(None, 48_000), None);
        assert_eq!(format(None), Ok(FileFormat::Wav24));
        assert_eq!(format(Some("flac")), Ok(FileFormat::Flac24));
        assert!(format(Some("aiff")).is_err());
        let params = params_map(Some(&json!({"gain": 2, "name": "x"})));
        assert_eq!(
            params.into_iter().collect::<Vec<_>>(),
            vec![("gain".into(), 2.0)]
        );

        let mut b = Headless::new();
        let id = call(&mut b, "add_track", json!({"name": "Kick"})).unwrap()["id"].as_u64();
        let doc = &b.0;
        let kick = Channel::Track(TrackId(id.unwrap()));
        assert_eq!(track_ref(doc, Some(&json!("KICK"))), Ok(kick));
        assert_eq!(track_ref(doc, Some(&json!(id))), Ok(kick));
        assert_eq!(track_ref(doc, Some(&json!("Master"))), Ok(Channel::Master));
        assert!(track_ref(doc, Some(&json!(true))).is_err());
        assert!(track_ref(doc, None).is_err());
        assert!(track_id(doc, Some(&json!("master"))).is_err());
    }

    #[test]
    fn tools_edit_tracks_clips_and_tempo() {
        let mut b = Headless::new();
        call(&mut b, "add_track", json!({"kind": "instrument"})).unwrap();
        call(&mut b, "add_track", json!({"kind": "vca"})).unwrap();
        call(&mut b, "add_track", json!({})).unwrap();
        let project = call(&mut b, "inspect_project", json!({"detail": "full"})).unwrap();
        let kinds: Vec<&str> = project["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["instrument", "vca", "audio"]);
        assert_eq!(project["tracks"][2]["name"], "Audio 3");
        assert_eq!(project["tracks"][0]["inserts"][0]["effect"], "synth");
        assert!(project["tracks"][0]["inserts"][0]["params"].is_object());

        let insert = project["tracks"][0]["inserts"][0]["id"].clone();
        call(
            &mut b,
            "remove_insert",
            json!({"track": "Instrument 1", "insert": insert}),
        )
        .unwrap();
        assert!(
            call(
                &mut b,
                "remove_insert",
                json!({"track": "Instrument 1", "insert": insert})
            )
            .is_err()
        );
        call(
            &mut b,
            "set_track",
            json!({"track": "master", "gain_db": -2.0}),
        )
        .unwrap();
        assert_eq!(b.0.project().master.gain_db, -2.0);

        assert!(call(&mut b, "set_tempo", json!({"bpm": 5})).is_err());
        assert!(call(&mut b, "set_tempo", json!({"bpm": 100, "denominator": 3})).is_err());
        call(&mut b, "set_tempo", json!({"bpm": 100})).unwrap();
        assert_eq!(
            call(&mut b, "inspect_project", json!({})).unwrap()["tempo"],
            100.0
        );

        // A track without clips splits nothing, not every track.
        let audio = b.0.project().tracks[2].id;
        b.0.history_mut().edit("Clip", |p| {
            let s = p.add_source(audiostrada_core::Source {
                path: "a.wav".into(),
                channels: 1,
                sample_rate: 48_000,
                frames: 48_000,
            });
            p.add_clip(audio, s, 0);
        });
        let split = |b: &mut Headless, args| call(b, "split", args).unwrap()["new_clips"].clone();
        assert_eq!(
            split(&mut b, json!({"at": 0.5, "track": "Instrument 1"})),
            0
        );
        assert_eq!(b.0.project().tracks[2].clips.len(), 1);
        assert_eq!(split(&mut b, json!({"at": 0.5})), 1);
        call(
            &mut b,
            "delete_range",
            json!({"start": 0.0, "end": 0.25, "tracks": ["Audio 3"]}),
        )
        .unwrap();
        assert_eq!(b.0.project().tracks[2].clips[0].start, 12_000);
        assert!(call(&mut b, "delete_range", json!({"start": 0.0})).is_err());
        assert_eq!(
            call(&mut b, "heal", json!({"track": "Audio 3"})).unwrap()["joined"],
            1
        );
        assert_eq!(b.0.project().tracks[2].clips.len(), 1);

        call(&mut b, "delete_track", json!({"track": "Audio 3"})).unwrap();
        assert_eq!(b.0.project().tracks.len(), 2);
        assert_eq!(
            call(&mut b, "undo", json!({})).unwrap()["undone"],
            "Delete track"
        );
        assert_eq!(
            call(&mut b, "redo", json!({})).unwrap()["redone"],
            "Delete track"
        );
        assert!(call(&mut b, "nope", json!({})).is_err());
    }

    #[test]
    fn projects_are_created_saved_and_opened() {
        let dir = audiostrada_core::scratch::dir("control");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut b = Headless::new();
        call(
            &mut b,
            "new_project",
            json!({"name": "Demo", "sample_rate": 44_100}),
        )
        .unwrap();
        assert_eq!(b.0.project().sample_rate, 44_100);
        assert!(
            call(&mut b, "save_project", json!({})).is_err(),
            "no file yet"
        );
        call(&mut b, "add_track", json!({"name": "Bass"})).unwrap();
        let saved = call(&mut b, "save_project", json!({"path": dir.join("demo")})).unwrap();
        let file = saved["file"].as_str().unwrap().to_owned();
        assert!(file.ends_with(audiostrada_core::file::EXTENSION));
        call(&mut b, "save_project", json!({})).unwrap();
        call(&mut b, "new_project", json!({})).unwrap();
        let opened = call(&mut b, "open_project", json!({"path": file})).unwrap();
        assert_eq!(opened["tracks"][0]["name"], "Bass");
        assert!(
            call(
                &mut b,
                "open_project",
                json!({"path": dir.join("none.strada")})
            )
            .is_err()
        );
        assert!(
            call(
                &mut b,
                "import_audio",
                json!({"paths": [dir.join("none.wav")]})
            )
            .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn agents_hear_a_track_and_the_mix() {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir("hear");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tone = |freq: f32, gain: f32| -> Vec<f32> {
            (0..4 * 48_000)
                .map(|i| gain * (i as f32 * freq * std::f32::consts::TAU / 48_000.0).sin())
                .collect()
        };
        write_wav(
            &dir.join("low.wav"),
            &AudioData::new(vec![tone(80.0, 0.5)], 48_000),
        )
        .unwrap();
        write_wav(
            &dir.join("high.wav"),
            &AudioData::new(vec![tone(3_000.0, 0.1)], 48_000),
        )
        .unwrap();
        let mut b = Headless::new();
        call(
            &mut b,
            "import_audio",
            json!({"paths": [dir.join("low.wav"), dir.join("high.wav")]}),
        )
        .unwrap();
        let low = call(&mut b, "analyze_audio", json!({"track": "low"})).unwrap();
        assert!(
            low["spectrum"]["bands_db_of_total"]["bass 60-250 Hz"]
                .as_f64()
                .unwrap()
                > -1.0,
            "{low}"
        );
        assert!(low["loudness"]["integrated_lufs"].as_f64().is_some());
        let mix = call(&mut b, "analyze_audio", json!({})).unwrap();
        assert_eq!(mix["target"], "master");
        assert!(mix["seconds"].as_f64().unwrap() > 3.9);
        let both = call(&mut b, "compare_audio", json!({"a": "low", "b": "high"})).unwrap();
        assert!(
            both["b_minus_a"]["integrated_lu"].as_f64().is_some(),
            "{both}"
        );
        assert!(call(&mut b, "analyze_audio", json!({"track": "nope"})).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Drum hits on a track "drums", in a mix of its own.
    fn hits(name: &str) -> (Headless, PathBuf) {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("drums.wav");
        let hits = (0..96_000u32).map(|n| match n % 24_000 {
            t if t < 4_000 => (n as f32 * 0.07).sin() * 0.5,
            _ => 0.0,
        });
        write_wav(&wav, &AudioData::new(vec![hits.collect()], 48_000)).unwrap();
        let mut b = Headless::new();
        call(&mut b, "import_audio", json!({"paths": [wav]})).unwrap();
        (b, dir)
    }

    fn clips(b: &mut Headless) -> Vec<Value> {
        let project = call(b, "inspect_project", json!({"detail": "full"})).unwrap();
        project["tracks"][0]["clips"].as_array().unwrap().clone()
    }

    #[test]
    fn the_song_is_looped_mapped_and_compared_by_tools() {
        let (mut b, dir) = hits("tools-song");
        let call = |b: &mut Headless, name: &str, args: Value| super::tests::call(b, name, args);
        for (args, position) in [
            (json!({"action": "locate", "at": 0.5}), 0.5),
            (json!({"action": "loop", "start": 0.25, "end": 1.0}), 0.25),
            (json!({"action": "loop_off"}), 0.25),
        ] {
            let done = call(&mut b, "transport", args).unwrap();
            assert_eq!(done["position"], position);
        }
        let project = b.0.project();
        assert_eq!(project.loop_range, Some((12_000, 48_000)));
        assert!(project.loop_off);
        assert!(
            call(
                &mut b,
                "transport",
                json!({"action": "loop", "start": 1, "end": 1})
            )
            .is_err()
        );

        // Nothing is found where no marker names the sections.
        let none = call(&mut b, "sections", json!({})).unwrap();
        assert_eq!(none["sections"], json!([]));
        assert!(call(&mut b, "analyze_sections", json!({})).is_err());
        call(&mut b, "add_marker", json!({"name": "Verse", "at": 0.0})).unwrap();
        let moved = json!({"marker": "verse", "name": "Chorus", "at": 0.5});
        call(&mut b, "set_marker", moved).unwrap();
        let marker = b.0.project().markers[0].clone();
        assert_eq!((marker.name.as_str(), marker.position), ("Chorus", 24_000));
        call(
            &mut b,
            "set_marker",
            json!({"marker": "Chorus", "delete": true}),
        )
        .unwrap();
        assert!(b.0.project().markers.is_empty());

        for wrong in [
            json!({"tempos": []}),
            json!({"tempos": [{"beat": 0}]}),
            json!({"tempos": [{"bpm": 120}]}),
            json!({"tempos": [{"beat": 0, "bpm": 120}], "signatures": [{"bar": 1, "denominator": 5}]}),
        ] {
            assert!(call(&mut b, "set_tempo_map", wrong).is_err());
        }
        let map = json!({"tempos": [{"beat": 0, "bpm": 100}, {"beat": 8, "bpm": 140}]});
        call(&mut b, "set_tempo_map", map).unwrap();
        assert_eq!(b.0.project().tempo.tempos().len(), 2);

        let file = json!({"path": dir.join("drums.wav")});
        let same = call(&mut b, "compare_to_reference", file).unwrap();
        let apart = same["b_minus_a"]["integrated_lu"].as_f64().unwrap();
        assert!(apart.abs() < 0.2, "{same}");
        assert!(
            call(
                &mut b,
                "compare_to_reference",
                json!({"path": "/nowhere.wav"})
            )
            .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clips_are_shaped_and_notes_made_human_by_tools() {
        let (mut b, dir) = hits("tools-clips");
        let id = clips(&mut b)[0]["id"].clone();
        let shaped = json!({"clips": [id], "fade_in": 0.25, "fade_shape": "s_curve", "pitch": 3});
        call(&mut b, "set_clip", shaped).unwrap();
        let clip = b.0.project().tracks[0].clips[0].clone();
        assert_eq!((clip.fade_in, clip.fade_out), (12_000, 0));
        assert_eq!(clip.fade_shape, audiostrada_core::FadeShape::SCurve);
        assert!((clip.pitch - 3.0).abs() < 1e-6);
        assert!(
            call(
                &mut b,
                "set_clip",
                json!({"clips": [id], "fade_shape": "round"})
            )
            .is_err()
        );
        assert!(call(&mut b, "set_clip", json!({"clips": []})).is_err());
        call(&mut b, "split", json!({"at": 1.0})).unwrap();
        let halves = clips(&mut b);
        let (left, right) = (halves[0]["id"].clone(), halves[1]["id"].clone());
        let over = json!({"left": left, "right": right, "length": 0.1});
        call(&mut b, "set_crossfade", over).unwrap();
        let track = b.0.project().tracks[0].clone();
        assert_eq!(track.clips[0].fade_out, track.clips[1].fade_in);
        assert!(track.clips[0].fade_out > 0);
        let away = json!({"clips": [right], "by": {"samples": 24_000}});
        call(&mut b, "move_clips", away).unwrap();
        assert!(call(&mut b, "move_clips", json!({"clips": [right]})).is_err());

        call(&mut b, "add_track", json!({"name": "Keys"})).unwrap();
        let notes = json!([[0.0, 1.0, 60, 100], [1.0, 1.0, 64, 100]]);
        let clip = json!({"track": "Keys", "at": 0.0, "length": 2.0, "notes": notes});
        let made = call(&mut b, "add_midi_clip", clip).unwrap();
        let human = json!({"clips": [made["clip"]], "velocity": {"scale": 0.5, "add": 10},
            "humanize": {"velocity": 4, "timing_ms": 5}, "length": {"scale": 0.5}});
        call(&mut b, "transform_midi", human).unwrap();
        let notes = b.0.project().tracks[1].clips[0].notes.clone().unwrap();
        for (n, at) in notes.iter().zip([0u64, 24_000]) {
            assert!((56..=64).contains(&n.velocity), "{n:?}");
            assert!(n.start.abs_diff(at) <= 240, "{n:?}");
            assert!(n.length.abs_diff(12_000) <= 1, "{n:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_mix_is_routed_and_automated_by_tools() {
        let (mut b, dir) = hits("tools-mix");
        let ok = |b: &mut Headless, tool: &str, args: Value| {
            call(b, tool, args.clone()).unwrap_or_else(|e| panic!("{tool} {args}: {e}"))
        };
        let drums = b.0.project().tracks[0].id;
        ok(&mut b, "add_track", json!({"kind": "bus", "name": "Room"}));
        ok(&mut b, "add_track", json!({"kind": "vca", "name": "All"}));
        ok(&mut b, "add_track", json!({"name": "Voice"}));
        let ids: Vec<_> = b.0.project().tracks.iter().map(|t| t.id).collect();
        let send = json!({"from": "drums", "to": "Room", "gain_db": -6.0, "pre_fader": true, "mute": true});
        ok(&mut b, "set_send", send);
        let sends = b.0.project().tracks[0].sends.clone();
        assert_eq!(
            (sends[0].gain_db, sends[0].pre_fader, sends[0].mute),
            (-6.0, true, true)
        );

        // Every target and shape is read as it was written.
        let comp = ok(
            &mut b,
            "add_insert",
            json!({"track": "drums", "effect": "compressor"}),
        );
        let comp = comp["insert"].as_u64().unwrap();
        for target in [
            json!("gain"),
            json!("pan"),
            json!("mute"),
            json!({"send": "Room"}),
            json!({"insert": comp, "param": "threshold"}),
        ] {
            let points = json!([[0.0, 0.0, "step"], {"at": 1.0, "value": 1.0, "bend": 0.5}]);
            let args = json!({"track": "drums", "target": target, "points": points});
            ok(&mut b, "write_automation", args);
            let lanes = ok(&mut b, "read_automation", json!({"track": "drums"}));
            let lane = lanes
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["target"] == target);
            let lane = lane.unwrap_or_else(|| panic!("{target} in {lanes}"));
            assert_eq!(lane["points"][0], json!([0.0, 0.0, "step"]));
            assert_eq!(lane["points"][1][3], 0.5);
        }
        let more =
            json!({"track": "drums", "target": "pan", "mode": "add", "points": [[0.5, 0.2]]});
        ok(&mut b, "write_automation", more);
        let pan = |b: &mut Headless| {
            let lanes = ok(b, "read_automation", json!({"track": "drums"}));
            let lanes = lanes.as_array().unwrap().clone();
            let pan = lanes.into_iter().find(|l| l["target"] == "pan").unwrap();
            pan["points"].as_array().unwrap().len()
        };
        assert_eq!(pan(&mut b), 3);
        ok(
            &mut b,
            "write_automation",
            json!({"track": "drums", "target": "pan", "mode": "clear"}),
        );
        assert_eq!(pan(&mut b), 0);
        ok(
            &mut b,
            "write_automation",
            json!({"track": "master", "target": "gain", "points": [[0, -3]]}),
        );
        let master = ok(&mut b, "read_automation", json!({"track": "master"}));
        assert_eq!(master[0]["target"], "gain");
        for wrong in [
            json!({"track": "drums", "target": "volume", "points": [[0, 0]]}),
            json!({"track": "drums", "target": "gain"}),
            json!({"track": "drums", "target": {"insert": 999, "param": "x"}, "points": [[0, 0]]}),
        ] {
            assert!(
                call(&mut b, "write_automation", wrong.clone()).is_err(),
                "{wrong}"
            );
        }

        ok(
            &mut b,
            "set_routing",
            json!({"track": "drums", "parent": "Room", "vca": "All"}),
        );
        let track = |b: &Headless| b.0.project().track(drums).unwrap().clone();
        assert_eq!(
            (track(&b).parent, track(&b).vca),
            (Some(ids[1]), Some(ids[2]))
        );
        ok(
            &mut b,
            "set_routing",
            json!({"track": "drums", "parent": null, "vca": null, "group": null}),
        );
        assert_eq!((track(&b).parent, track(&b).vca), (None, None));
        for wrong in [
            json!({"track": "Room", "parent": "Room"}),
            json!({"track": "drums", "vca": "Voice"}),
            json!({"track": "drums", "group": 4}),
        ] {
            assert!(
                call(&mut b, "set_routing", wrong.clone()).is_err(),
                "{wrong}"
            );
        }
        ok(
            &mut b,
            "set_sidechain",
            json!({"track": "drums", "insert": comp, "source": "Voice"}),
        );
        assert_eq!(track(&b).inserts[0].sidechain, Some(ids[3]));
        ok(
            &mut b,
            "set_sidechain",
            json!({"track": "drums", "insert": comp, "source": null}),
        );
        assert_eq!(track(&b).inserts[0].sidechain, None);
        ok(
            &mut b,
            "set_send",
            json!({"from": "drums", "to": "Room", "remove": true}),
        );
        assert!(track(&b).sends.is_empty());

        for model in ["clean", "imperial", "discrete", "velvet"] {
            ok(
                &mut b,
                "set_console",
                json!({"track": "drums", "model": model, "amount": 30}),
            );
            assert_eq!(track(&b).console.unwrap().amount, 30.0, "{model}");
        }
        ok(
            &mut b,
            "set_console",
            json!({"track": "drums", "model": "none", "off": true}),
        );
        assert!(track(&b).console.is_none() && b.0.project().console_off);
        assert!(call(&mut b, "set_console", json!({"model": "nope"})).is_err());

        ok(&mut b, "snapshot", json!({"action": "save", "name": "Dry"}));
        ok(
            &mut b,
            "set_track",
            json!({"track": "drums", "gain_db": -20.0}),
        );
        ok(
            &mut b,
            "snapshot",
            json!({"action": "recall", "name": "Dry"}),
        );
        assert_eq!(track(&b).gain_db, 0.0);
        assert!(
            call(
                &mut b,
                "snapshot",
                json!({"action": "recall", "name": "Wet"})
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn presets_templates_and_express_mix_answer_the_tools() {
        let (mut b, dir) = hits("tools-presets");
        let args =
            json!({"track": "drums", "effect": "compressor", "params": {"threshold": -31.0}});
        let comp = call(&mut b, "add_insert", args).unwrap()["insert"].clone();
        let mine = json!({"track": "drums", "insert": comp, "name": "Tool test"});
        call(&mut b, "save_preset", mine.clone()).unwrap();
        let listed = call(&mut b, "list_presets", json!({"effect": "compressor"})).unwrap();
        let listed = listed.as_array().unwrap();
        assert!(listed.contains(&json!({"name": "Tool test", "factory": false})));
        let set = json!({"track": "drums", "insert": comp, "params": {"threshold": -5.0}});
        call(&mut b, "set_insert", set).unwrap();
        call(&mut b, "load_preset", mine).unwrap();
        assert_eq!(
            b.0.project().tracks[0].inserts[0].params["threshold"],
            -31.0
        );
        let nameless = json!({"track": "drums", "insert": comp, "name": " "});
        assert!(call(&mut b, "save_preset", nameless).is_err());

        let inserts = b.0.project().tracks[0].inserts.clone();
        crate::chains::save(&crate::chains::root().unwrap(), "Tool chain", &inserts).unwrap();
        let chains = call(&mut b, "list_chains", json!({})).unwrap();
        let chain = json!("tool chain");
        let known = json!({"name": "Tool chain", "effects": ["compressor"]});
        assert!(chains.as_array().unwrap().contains(&known));
        let added = call(
            &mut b,
            "add_chain",
            json!({"track": "drums", "name": chain}),
        )
        .unwrap();
        assert!(!added["inserts"].as_array().unwrap().is_empty());
        assert!(call(&mut b, "add_chain", json!({"track": "drums", "name": "?"})).is_err());

        call(
            &mut b,
            "save_template",
            json!({"name": "Kit", "tracks": "drums"}),
        )
        .unwrap();
        call(
            &mut b,
            "save_template",
            json!({"name": "Kit 2", "tracks": ["drums"]}),
        )
        .unwrap();
        let args = json!({"name": "Kit", "after": "drums"});
        let tracks = call(&mut b, "add_from_template", args).unwrap();
        assert_eq!(tracks["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(b.0.project().tracks.len(), 2);

        for wrong in [
            json!({"style": "nope"}),
            json!({"tracks": ["master"]}),
            json!({"instruments": {"drums": "nope"}}),
        ] {
            assert!(
                call(&mut b, "express_mix", wrong.clone()).is_err(),
                "{wrong}"
            );
        }
        let all = json!({"tracks": ["drums"], "instruments": {"drums": "drums"}, "intensity": 60});
        let before = b.0.project().clone();
        let done = call(&mut b, "express_mix", all).unwrap();
        assert_ne!(*b.0.project(), before, "{done}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn audio_is_cut_processed_and_joined_by_tools() {
        let (mut b, dir) = hits("tools-audio");
        for mode in ["strip", "extract", "separate"] {
            let args = json!({"track": "drums", "mode": mode, "min_silence_ms": 50});
            let left = call(&mut b, "strip_silence", args).unwrap();
            assert!(left["clips"].as_u64().unwrap() >= 4, "{mode}: {left}");
            call(&mut b, "undo", json!({})).unwrap();
        }
        assert_eq!(clips(&mut b).len(), 1);
        call(&mut b, "split", json!({"track": "drums", "at": 1.0})).unwrap();
        assert_eq!(clips(&mut b)[1]["start"], 1.0);
        let whole = json!({"track": "drums", "start": 0.0, "end": 2.0});
        call(&mut b, "consolidate", whole).unwrap();
        assert_eq!(clips(&mut b).len(), 1);

        for args in [
            json!({"track": "drums", "process": "normalize", "peak_db": -3.0}),
            json!({"track": "drums", "process": "reverse"}),
            json!({"track": "drums", "process": "eq", "tail": true}),
        ] {
            let before = b.0.project().clone();
            call(&mut b, "process_clips", args.clone()).unwrap();
            assert_ne!(*b.0.project(), before, "{args}");
        }
        let unknown = json!({"track": "drums", "process": "nope"});
        assert!(call(&mut b, "process_clips", unknown).is_err());
        assert!(call(&mut b, "import_audio", json!({"paths": ["/nowhere.wav"]})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_mix_is_exported_in_every_format_by_tools() {
        let (mut b, dir) = hits("tools-export");
        let mut export = |args: Value| {
            let answer = call(&mut b, "export_mix", args).unwrap();
            let file = PathBuf::from(answer["file"].as_str().unwrap());
            std::fs::metadata(&file).unwrap_or_else(|e| panic!("{file:?}: {e}"))
        };
        let mix = dir.join("mix");
        for format in ["wav16", "wav24", "wav32", "flac16", "flac24", "opus"] {
            let file = export(json!({"path": mix, "format": format}));
            assert!(file.len() > 1_000, "{format}: {}", file.len());
        }
        let peak = json!({"path": dir.join("peak"), "format": "wav32", "peak_db": -1.0});
        export(peak);
        let audio = audiostrada_media::load(&dir.join("peak.wav")).unwrap();
        let top = audio.channel(0).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((20.0 * top.log10() + 1.0).abs() < 0.1, "{top}");
        assert!(
            call(
                &mut b,
                "export_mix",
                json!({"path": mix, "format": "8-track"})
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn midi_goes_to_a_file_and_back_by_tools() {
        let dir = audiostrada_core::scratch::dir("tools-midi");
        std::fs::create_dir_all(&dir).unwrap();
        let mut b = Headless::new();
        call(
            &mut b,
            "add_track",
            json!({"name": "Keys", "kind": "instrument"}),
        )
        .unwrap();
        let notes = json!([{"key": 60, "beat": 0.0, "length": 1.0}]);
        let clip = json!({"track": "Keys", "at": 0.0, "bars": 1, "notes": notes});
        call(&mut b, "add_midi_clip", clip.clone()).unwrap();
        let mut on_master = clip;
        on_master["track"] = json!("master");
        assert!(call(&mut b, "add_midi_clip", on_master).is_err());
        let file = dir.join("keys.mid");
        call(
            &mut b,
            "export_midi_file",
            json!({"path": file, "track": "Keys"}),
        )
        .unwrap();
        let added = call(&mut b, "import_midi_file", json!({"path": file})).unwrap();
        assert_eq!(added["tracks_added"], 1);
        let tracks = &b.0.project().tracks;
        assert_eq!(tracks.len(), 2);
        let key = |t: usize| tracks[t].clips[0].notes.as_ref().unwrap()[0].key;
        assert_eq!((key(0), key(1)), (60, 60));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_running_application_is_reached_again_after_a_restart() {
        let port = {
            let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            free.local_addr().unwrap().port()
        };
        let mut remote = Remote { port, link: None };
        assert_eq!(remote.call("undo", &json!({})), Err(NOT_RUNNING.into()));
        let answer = |server: Server| {
            std::thread::spawn(move || {
                let request = server.requests.recv().unwrap();
                let reply = match request.tool.as_str() {
                    "undo" => Ok(json!({"undone": request.args["steps"]})),
                    tool => Err(format!("no tool {tool}")),
                };
                request.reply.send(reply).unwrap();
                server
            })
        };
        let running = answer(listen(port).unwrap());
        let undone = remote.call("undo", &json!({"steps": 2})).unwrap();
        assert_eq!(undone["undone"], 2);
        let server = running.join().unwrap();
        assert!(listen(port).is_err(), "the port is taken");
        // Another start writes another token; an old one is refused.
        write_token("another").unwrap();
        remote.link = None;
        assert_eq!(remote.call("undo", &json!({})), Err("wrong token".into()));
        drop(server);

        let server = (0..200).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            listen(port).ok()
        });
        let running = answer(server.expect("the port is free again"));
        assert_eq!(remote.call("nope", &json!({})), Err("no tool nope".into()));
        running.join().unwrap();
        assert!(remote.tools().len() > 20);
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn prompts_are_listed_and_filled() {
        let mut b = Headless::new();
        let list = handle(
            &mut b,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/list"}),
        )
        .unwrap();
        assert_eq!(
            list["result"]["prompts"].as_array().unwrap().len(),
            PROMPTS.len()
        );
        let got = handle(
            &mut b,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/get", "params": {"name": "vary_drums", "arguments": {"style": "drill"}}}),
        )
        .unwrap();
        let text = got["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("in a drill style"));
        let names: Vec<String> = b
            .tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "a tool is defined twice");
    }
}
