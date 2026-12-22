//! Reaper's `.rpp` projects: nested `<TAG …>` blocks of text lines. Tracks, folders (as buses),
//! audio and MIDI items, fades, play rate, volume, pan, mute, solo, receives, plugins (CLAP, VST2
//! and VST3, with the settings of VST2 and VST3 ones), volume and pan envelopes, tempo, time
//! signature and markers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use audiostrada_core::automation::AutomationTarget;
use audiostrada_core::file::ProjectPaths;
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::tempo::{TempoMap, TempoPoint, TimeSignature};
use audiostrada_core::{Clip, FadeShape, Marker, Note, Project, TrackId, TrackKind, TrackSend};
use audiostrada_core::{base64, vst3_id};

use crate::{Build, Warning, db};

#[derive(Clone, Debug, Default)]
struct Block {
    tag: String,
    args: Vec<String>,
    lines: Vec<Vec<String>>,
    children: Vec<Block>,
    /// How many of `lines` come before each child.
    lines_before: Vec<usize>,
}

impl Block {
    fn push(&mut self, child: Block) {
        self.children.push(child);
        self.lines_before.push(self.lines.len());
    }

    fn line(&self, key: &str) -> Option<&[String]> {
        self.lines
            .iter()
            .find(|l| l.first().is_some_and(|k| k == key))
            .map(|l| &l[1..])
    }

    fn lines_of<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a [String]> + 'a {
        self.lines
            .iter()
            .filter(move |l| l.first().is_some_and(|k| k == key))
            .map(|l| &l[1..])
    }

    fn blocks<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Block> + 'a {
        self.children.iter().filter(move |b| b.tag == tag)
    }

    fn num(&self, key: &str, i: usize) -> Option<f64> {
        self.line(key)?
            .get(i)?
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite())
    }
}

/// Splits a line into words, quoted ones (`"`, `'`, `` ` ``) kept whole.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut word = String::new();
        if matches!(c, '"' | '\'' | '`') {
            chars.next();
            for ch in chars.by_ref() {
                if ch == c {
                    break;
                }
                word.push(ch);
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                word.push(ch);
                chars.next();
            }
        }
        out.push(word);
    }
    out
}

fn parse(text: &str) -> Option<Block> {
    let mut stack: Vec<Block> = Vec::new();
    let mut root = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('<') {
            let mut w = words(rest);
            let tag = if w.is_empty() {
                String::new()
            } else {
                w.remove(0)
            };
            stack.push(Block {
                tag,
                args: w,
                ..Block::default()
            });
        } else if line == ">" {
            let done = stack.pop()?;
            match stack.last_mut() {
                Some(parent) => parent.push(done),
                None => root = Some(done),
            }
        } else if let Some(top) = stack.last_mut()
            && !line.is_empty()
        {
            top.lines.push(words(line));
        }
    }
    while let Some(done) = stack.pop() {
        match stack.last_mut() {
            Some(parent) => parent.push(done),
            None => root = Some(done),
        }
    }
    root.filter(|r| r.tag == "REAPER_PROJECT")
}

pub(crate) fn import(
    path: &Path,
    paths: &ProjectPaths,
    name: &str,
) -> Result<(Project, Vec<Warning>), String> {
    let text = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&text);
    let root = parse(&text).ok_or("not a Reaper project")?;
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let rate = root
        .num("SAMPLERATE", 0)
        .filter(|r| *r >= 8000.0)
        .map_or(48_000, |r| r as u32);
    let mut build = Build::new(paths, name, rate);

    let bpm = root.num("TEMPO", 0).unwrap_or(120.0);
    let numerator = root.num("TEMPO", 1).map_or(4, |v| v as u32);
    let denominator = root.num("TEMPO", 2).map_or(4, |v| v as u32);
    let mut tempos = Vec::new();
    let mut signatures = Vec::new();
    if let Some(env) = root.blocks("TEMPOENVEX").next() {
        // Points in seconds: their beats follow from the tempos before them.
        let mut beat = 0.0;
        let mut last = (0.0, bpm);
        let mut bars = crate::Bars::new(numerator, denominator);
        for p in env.lines_of("PT") {
            let (Some(t), Some(v)) = (
                p.first().and_then(|v| v.parse::<f64>().ok()),
                p.get(1).and_then(|v| v.parse::<f64>().ok()),
            ) else {
                continue;
            };
            beat += (t - last.0) * last.1 / 60.0;
            tempos.push(TempoPoint { beat, bpm: v });
            if let Some(sig) = p
                .get(3)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|s| *s > 0)
            {
                let (n, d) = (sig & 0xFFFF, sig >> 16);
                if n > 0 && d > 0 {
                    signatures.push(bars.change(beat, n, d));
                }
            }
            last = (t, v);
        }
    }
    tempos.push(TempoPoint { beat: 0.0, bpm });
    signatures.push(TimeSignature {
        bar: 0,
        numerator,
        denominator,
    });
    let tempo = TempoMap::new(tempos, signatures);
    build.project.tempo = tempo.clone();
    let samples = |s: f64| (s.max(0.0) * f64::from(rate)).round() as u64;

    if let Some(v) = root.num("MASTER_VOLUME", 0) {
        build.project.master.gain_db = db(v);
    }

    let mut ids = Vec::new();
    let mut folders: Vec<TrackId> = Vec::new();
    let mut receives = Vec::new();
    for t in root.blocks("TRACK") {
        let name = t
            .line("NAME")
            .and_then(|n| n.first())
            .cloned()
            .unwrap_or_default();
        let id = build
            .project
            .add_track(if name.is_empty() { "Track" } else { &name });
        ids.push(id);
        let folder = t.num("ISBUS", 0).unwrap_or(0.0) as i32;
        let depth = t.num("ISBUS", 1).unwrap_or(0.0) as i32;
        if let Some(track) = build.project.track_mut(id) {
            track.parent = folders.last().copied();
            if let Some(v) = t.num("VOLPAN", 0) {
                track.gain_db = db(v);
            }
            if let Some(p) = t.num("VOLPAN", 1) {
                track.pan = p.clamp(-1.0, 1.0) as f32;
            }
            track.mute = t.num("MUTESOLO", 0).is_some_and(|m| m > 0.0);
            track.solo = t.num("MUTESOLO", 1).is_some_and(|s| s > 0.0);
            track.stereo = t.num("NCHAN", 0).is_none_or(|n| n >= 2.0);
            if let Some(c) = t
                .num("PEAKCOL", 0)
                .map(|c| c as i64)
                .filter(|c| c & 0x0100_0000 != 0)
            {
                track.color = [
                    (c & 0xFF) as u8,
                    ((c >> 8) & 0xFF) as u8,
                    ((c >> 16) & 0xFF) as u8,
                ];
            }
            if folder == 1 {
                track.kind = TrackKind::Bus;
            }
        }
        if folder == 1 {
            folders.push(id);
        } else if folder == 2 {
            for _ in 0..depth.unsigned_abs() {
                folders.pop();
            }
        }
        for r in t.lines_of("AUXRECV") {
            let src = r.first().and_then(|v| v.parse::<usize>().ok());
            let mode = r.get(1).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let vol = r.get(2).and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0);
            let mute = r.get(4).is_some_and(|m| m == "1");
            if let Some(src) = src {
                receives.push((src, id, db(vol), mode != 0, mute));
            }
        }
        if let Some(chain) = t.blocks("FXCHAIN").next() {
            fx(&mut build, chain, Channel::Track(id));
        }
        for env in t
            .children
            .iter()
            .filter(|b| b.tag == "VOLENV2" || b.tag == "VOLENV")
        {
            let points = envelope(env, &samples, db);
            build.automate(Some(id), AutomationTarget::Gain, points);
        }
        for env in t
            .children
            .iter()
            .filter(|b| b.tag == "PANENV2" || b.tag == "PANENV")
        {
            let points = envelope(env, &samples, |v| (-v).clamp(-1.0, 1.0) as f32);
            build.automate(Some(id), AutomationTarget::Pan, points);
        }
        for item in t.blocks("ITEM") {
            self::item(&mut build, &dir, item, id, &tempo, rate);
        }
    }
    for (src, to, level, pre, mute) in receives {
        let Some(&from) = ids.get(src) else {
            continue;
        };
        if let Some(t) = build.project.track_mut(to)
            && t.clips.is_empty()
        {
            t.kind = TrackKind::Bus;
        }
        if let Some(t) = build.project.track_mut(from) {
            t.sends.push(TrackSend {
                target: to,
                gain_db: level,
                pre_fader: pre,
                mute,
            });
        }
    }
    if let Some(chain) = root.blocks("MASTERFXLIST").next() {
        fx(&mut build, chain, Channel::Master);
    }

    for m in root.lines_of("MARKER") {
        let (Some(t), Some(name)) = (m.get(1).and_then(|v| v.parse::<f64>().ok()), m.get(2)) else {
            continue;
        };
        // A region is two lines, its start named, its end not.
        if name.is_empty() && m.get(3).is_some_and(|f| f == "1") {
            continue;
        }
        let id = build.project.new_marker_id();
        build.project.markers.push(Marker {
            id,
            position: samples(t),
            name: name.clone(),
        });
    }
    Ok((build.project, build.warnings))
}

/// Envelope points (`PT time value shape`), values converted by `value`.
fn envelope(
    env: &Block,
    samples: &dyn Fn(f64) -> u64,
    value: impl Fn(f64) -> f32,
) -> Vec<(u64, f32, bool)> {
    if env.num("ACT", 0) == Some(0.0) {
        return Vec::new();
    }
    env.lines_of("PT")
        .filter_map(|p| {
            let t: f64 = p.first()?.parse().ok()?;
            let v: f64 = p.get(1)?.parse().ok()?;
            let step = p.get(2).is_some_and(|s| s == "1");
            Some((samples(t), value(v), step))
        })
        .collect()
}

/// The plugins of an FX chain; Reaper's own effects and JS scripts stay out.
fn fx(build: &mut Build, chain: &Block, channel: Channel) {
    let mut seen = 0;
    for (b, &before) in chain.children.iter().zip(&chain.lines_before) {
        // Each plugin follows its BYPASS line; the other blocks (its envelopes...) do not.
        let own = chain.lines[seen..before]
            .iter()
            .rfind(|l| l.first().is_some_and(|k| k == "BYPASS"));
        seen = before;
        if own.is_none() && !matches!(b.tag.as_str(), "VST" | "CLAP" | "JS" | "AU" | "DX" | "LV2") {
            continue;
        }
        let bypass = own.is_some_and(|l| l.get(1).is_some_and(|v| v == "1"));
        let label = b.args.first().cloned().unwrap_or_default();
        let key = match b.tag.as_str() {
            "CLAP" => b.args.get(1).map(|id| format!("clap:{id}")),
            "VST" if label.starts_with("VST3") => b.args.iter().find_map(|a| {
                let inner = a.split_once('{')?.1.trim_end_matches('}');
                (inner.len() == 32 && inner.chars().all(|c| c.is_ascii_hexdigit()))
                    .then(|| format!("vst3:{}", vst3_id::from_canonical(inner)))
            }),
            // The plugin's id as a number, before Reaper's own id of it: `2019639636<…>`.
            "VST" if label.starts_with("VST:") || label.starts_with("VSTi:") => b
                .args
                .get(4)
                .and_then(|a| a.split('<').next()?.parse::<i64>().ok())
                .map(|id| format!("vst2:{:08X}", id as u32)),
            _ => None,
        };
        let shown = label
            .split_once(": ")
            .map_or(label.as_str(), |(_, n)| n)
            .to_owned();
        match key {
            Some(key) if !label.contains("(Cockos)") => {
                let state = if key.starts_with("vst3:") {
                    vst3_state(b)
                } else if key.starts_with("vst2:") {
                    vst2_state(b)
                } else {
                    None
                };
                if state.is_none() {
                    build.warn(Warning::NoSettings(shown.clone()));
                }
                if let Some(id) =
                    routing::add_insert(&mut build.project, channel, &key, BTreeMap::new())
                    && let Some(i) = routing::find_insert_mut(&mut build.project, channel, id)
                {
                    i.bypass = bypass;
                    i.name = Some(shown);
                    i.state = state.map(|s| base64::encode(&s));
                }
            }
            _ => build.warn(Warning::Left(if shown.is_empty() {
                b.tag.clone()
            } else {
                shown
            })),
        }
    }
}

/// A little-endian `i32` at `at`, as a size or a count.
fn int(d: &[u8], at: usize) -> Option<usize> {
    usize::try_from(i32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?)).ok()
}

/// The data Reaper keeps for a VST, and whether it is the plugin's own chunk (rather than
/// its parameter values). Its base64 lines hold a header (plugin id, magic, the pins, the
/// data size, that kind), the data, then the program name.
fn vst_data(b: &Block) -> Option<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut size = None;
    for line in b.lines.iter().filter_map(|l| l.first()) {
        bytes.extend(base64::decode(line)?);
        if size.is_none() && bytes.len() >= 12 {
            if bytes.get(4..8)? != [0xEE, 0x5E, 0xED, 0xFE] {
                return None;
            }
            let outs_at = 12 + 8 * int(&bytes, 8)?;
            // The header may run over several lines.
            if let Some(outs) = int(&bytes, outs_at) {
                let size_at = outs_at + 4 + 8 * outs;
                if bytes.len() >= size_at + 12 {
                    size = Some((size_at + 12, int(&bytes, size_at)?));
                }
            }
        }
        if let Some((start, size)) = size
            && bytes.len() >= start + size
        {
            let chunk = int(&bytes, start - 8)? == 1;
            return Some((bytes[start..start + size].to_vec(), chunk));
        }
    }
    None
}

/// A VST2's settings as Reaper keeps them, in AudioStrada's form: the plugin's chunk, or
/// its parameter values after a magic number.
fn vst2_state(b: &Block) -> Option<Vec<u8>> {
    let (data, chunk) = vst_data(b)?;
    if chunk {
        return Some([b"AS2C".as_slice(), &data].concat());
    }
    let values = data.strip_prefix(&[0xEF, 0xBE, 0xAD, 0xDE, 0x0D, 0xF0, 0xAD, 0xDE])?;
    // The current program, then the values.
    Some([b"AS2P".as_slice(), &0i32.to_le_bytes(), values].concat())
}

/// A VST3's settings as Reaper keeps them, in AudioStrada's form (see `vstpreset`): the
/// component state then the controller state, each after its size and a flag.
fn vst3_state(b: &Block) -> Option<Vec<u8>> {
    let (data, _) = vst_data(b)?;
    let size = data.len();
    let component = int(&data, 0)?;
    if int(&data, 4)? != 1 {
        return None;
    }
    let controller = int(&data, 8 + component)?;
    let end = 16 + component + controller;
    if end > size {
        return None;
    }
    let mut out = b"SV3\0".to_vec();
    out.extend_from_slice(&u32::try_from(component).ok()?.to_le_bytes());
    out.extend_from_slice(&data[8..8 + component]);
    out.extend_from_slice(&data[16 + component..end]);
    Some(out)
}

/// An item as its active take plays it: the first take comes with the item's own lines, the
/// others each after a `TAKE` line, `TAKE SEL` for the active one.
fn active_take(item: &Block) -> Block {
    let is_take = |l: &Vec<String>| l.first().is_some_and(|k| k == "TAKE");
    let first = item.lines.iter().position(is_take);
    let first = first.unwrap_or(item.lines.len());
    let selected = item
        .lines
        .iter()
        .position(|l| is_take(l) && l[1..].iter().any(|w| w == "SEL"));
    let children = |from: usize, to: usize| {
        item.children
            .iter()
            .zip(&item.lines_before)
            .filter(move |(_, at)| (from..=to).contains(*at))
            .map(|(b, _)| b.clone())
            .collect()
    };
    let Some(selected) = selected else {
        return Block {
            lines: item.lines[..first].to_vec(),
            children: children(0, first),
            ..Block::default()
        };
    };
    let end = item.lines[selected + 1..]
        .iter()
        .position(is_take)
        .map_or(item.lines.len(), |n| selected + 1 + n);
    let mut lines = Vec::new();
    for l in &item.lines[selected + 1..end] {
        let mut l = l.clone();
        // `TAKEVOLPAN pan volume law`, as the first take's `VOLPAN trim pan volume law`.
        if l.first().is_some_and(|k| k == "TAKEVOLPAN") {
            l.splice(0..1, ["VOLPAN".to_owned(), "1".to_owned()]);
        }
        lines.push(l);
    }
    // The item's own lines, without those of its first take.
    let of_take = ["NAME", "VOLPAN", "SOFFS", "PLAYRATE"];
    lines.extend(
        item.lines[..first]
            .iter()
            .filter(|l| l.first().is_none_or(|k| !of_take.contains(&k.as_str())))
            .cloned(),
    );
    Block {
        lines,
        children: children(selected + 1, end),
        ..Block::default()
    }
}

fn item(build: &mut Build, dir: &Path, item: &Block, track: TrackId, tempo: &TempoMap, rate: u32) {
    let item = &active_take(item);
    let samples = |s: f64| (s.max(0.0) * f64::from(rate)).round() as u64;
    let position = item.num("POSITION", 0).unwrap_or(0.0);
    let length = item.num("LENGTH", 0).unwrap_or(0.0);
    if length <= 0.0 {
        return;
    }
    let start = samples(position);
    let len = samples(position + length).saturating_sub(start).max(1);
    let muted = item.num("MUTE", 0).is_some_and(|m| m > 0.0);
    let name = item.line("NAME").and_then(|n| n.first()).cloned();
    let fade = |key: &str| samples(item.num(key, 1).unwrap_or(0.0));
    let Some(source) = item.children.iter().find(|b| b.tag == "SOURCE") else {
        return;
    };
    // Sections and reversed sources wrap the real one.
    let source = match source.args.first().map(String::as_str) {
        Some("SECTION") => source
            .children
            .iter()
            .find(|b| b.tag == "SOURCE")
            .unwrap_or(source),
        _ => source,
    };
    let kind = source.args.first().map(String::as_str).unwrap_or("");
    if kind == "MIDI" {
        let ppq = source
            .num("HASDATA", 1)
            .filter(|p| *p > 0.0)
            .unwrap_or(960.0);
        let start_beat = tempo.seconds_to_beat(position);
        let mut ticks = 0.0;
        let mut open: BTreeMap<(u8, u8), (u64, u8)> = BTreeMap::new();
        let mut notes = Vec::new();
        for l in source
            .lines
            .iter()
            .filter(|l| l.first().is_some_and(|k| k == "E" || k == "e"))
        {
            let Some(delta) = l.get(1).and_then(|d| d.parse::<f64>().ok()) else {
                continue;
            };
            ticks += delta;
            let byte = |i: usize| l.get(i).and_then(|b| u8::from_str_radix(b, 16).ok());
            let (Some(status), Some(key), Some(vel)) = (byte(2), byte(3), byte(4)) else {
                continue;
            };
            let at = tempo
                .beat_to_sample(start_beat + ticks / ppq, rate)
                .saturating_sub(start);
            let channel = status & 0x0F;
            match status & 0xF0 {
                0x90 if vel > 0 => {
                    open.insert((channel, key), (at, vel));
                }
                0x80 | 0x90 => {
                    if let Some((from, velocity)) = open.remove(&(channel, key))
                        && from < len
                    {
                        notes.push(Note {
                            start: from,
                            length: at.min(len).saturating_sub(from).max(1),
                            key: key.min(127),
                            velocity: velocity.min(127),
                            channel,
                            ..Note::default()
                        });
                    }
                }
                _ => {}
            }
        }
        notes.sort_by_key(|n| (n.start, n.key));
        if build
            .project
            .track(track)
            .is_some_and(|t| t.inserts.is_empty())
        {
            routing::add_insert(
                &mut build.project,
                Channel::Track(track),
                "synth",
                BTreeMap::new(),
            );
        }
        if let Some(clip) = build.project.add_midi_clip(track, start, len, notes)
            && let Some(t) = build.project.track_mut(track)
            && let Some(c) = t.clips.iter_mut().find(|c| c.id == clip)
        {
            c.muted = muted;
            if let Some(n) = name {
                c.name = n;
            }
        }
        return;
    }
    let Some(file) = source.line("FILE").and_then(|f| f.first()) else {
        return;
    };
    let path = PathBuf::from(file.replace('\\', "/"));
    let path = if path.is_absolute() {
        path
    } else {
        dir.join(path)
    };
    let Some(src) = build.source(&path) else {
        return;
    };
    let speed = item.num("PLAYRATE", 0).filter(|r| *r > 0.0).unwrap_or(1.0);
    let stretch = if (speed - 1.0).abs() < 1e-6 {
        1.0
    } else {
        1.0 / speed
    };
    let offset = item.num("SOFFS", 0).unwrap_or(0.0).max(0.0);
    let gain = item.num("VOLPAN", 2).map_or(0.0, db);
    let duration = build
        .project
        .sources
        .get(&src)
        .filter(|s| s.sample_rate > 0)
        .map_or(0.0, |s| s.frames as f64 / f64::from(s.sample_rate));
    let looped = item.num("LOOP", 0).is_some_and(|l| l > 0.0);
    let template = Clip {
        id: build.project.new_clip_id(),
        source: src,
        name: name.unwrap_or_else(|| {
            path.file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
        }),
        start,
        offset: (offset * stretch * f64::from(rate)).round() as u64,
        length: len,
        gain_db: gain,
        fade_in: fade("FADEIN").min(len),
        fade_out: fade("FADEOUT").min(len),
        fade_shape: FadeShape::default(),
        fade_out_shape: None,
        muted,
        stretch,
        pitch: 0.0,
        controls: None,
        notes: None,
        variations: Vec::new(),
        variation_names: BTreeMap::new(),
        take: None,
        inserts: Vec::new(),
        automation: Vec::new(),
        edits: None,
    };
    let clips = if looped && duration > 0.0 && offset + length * speed > duration {
        let fades = (
            item.num("FADEIN", 1).unwrap_or(0.0),
            item.num("FADEOUT", 1).unwrap_or(0.0),
        );
        looped_pieces(offset, length, speed, duration, fades)
            .into_iter()
            .filter_map(|p| {
                let start = samples(position + p.at);
                let len = samples(position + p.at + p.length).saturating_sub(start);
                (len > 0).then(|| Clip {
                    id: build.project.new_clip_id(),
                    start,
                    offset: (p.offset * stretch * f64::from(rate)).round() as u64,
                    length: len,
                    fade_in: samples(p.fade_in).min(len),
                    fade_out: samples(p.fade_out).min(len),
                    ..template.clone()
                })
            })
            .collect()
    } else {
        vec![template]
    };
    if let Some(t) = build.project.track_mut(track) {
        t.clips.extend(clips);
        t.clips.sort_by_key(|c| (c.start, c.id));
    }
}

/// A part of a looping item, in seconds: where it starts in the item, where it reads in the
/// source, and its share of the item's fades.
#[derive(Debug, PartialEq)]
struct Piece {
    at: f64,
    offset: f64,
    length: f64,
    fade_in: f64,
    fade_out: f64,
}

/// A looping item as Reaper plays it: its source read from `offset` (taken within the source)
/// to its end, then again from its start, until the item ends. Each part keeps the stretch of
/// the item's fades that falls on it.
fn looped_pieces(
    offset: f64,
    length: f64,
    speed: f64,
    duration: f64,
    (fade_in, fade_out): (f64, f64),
) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut at = 0.0;
    let mut from = offset % duration;
    // A source of a few samples looped over minutes is left at its first round.
    while at < length && pieces.len() < 256 {
        let part = ((duration - from) / speed).min(length - at);
        let end = at + part;
        pieces.push(Piece {
            at,
            offset: from,
            length: part,
            fade_in: (fade_in - at).clamp(0.0, part),
            fade_out: (end - (length - fade_out).max(at)).clamp(0.0, part),
        });
        at = end;
        from = 0.0;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpp_blocks_and_quoted_words_are_read() {
        let root = parse(
            "<REAPER_PROJECT 0.1 \"7.0\" 1\n  TEMPO 100 3 4\n  <TRACK {A}\n    NAME \"Lead vocal\"\n    VOLPAN 0.5 -0.25 -1\n  >\n>\n",
        )
        .unwrap();
        assert_eq!(root.num("TEMPO", 0), Some(100.0));
        let track = root.blocks("TRACK").next().unwrap();
        assert_eq!(track.line("NAME").unwrap()[0], "Lead vocal");
        assert_eq!(track.num("VOLPAN", 1), Some(-0.25));
        assert!(parse("<OTHER\n>").is_none());
    }

    #[test]
    fn a_looping_item_reads_its_source_round_and_round() {
        // Read from past the end of a 10 s source: Reaper takes it within, then loops.
        let pieces = looped_pieces(28.0, 15.0, 1.0, 10.0, (3.0, 4.0));
        let round = |p: &Piece| [p.at, p.offset, p.length, p.fade_in, p.fade_out];
        let got: Vec<_> = pieces.iter().map(round).collect();
        assert_eq!(
            got,
            [
                [0.0, 8.0, 2.0, 2.0, 0.0],
                [2.0, 0.0, 10.0, 1.0, 1.0],
                [12.0, 0.0, 3.0, 0.0, 3.0],
            ]
        );
        // Twice as fast, the source lasts half as long in the item.
        let fast = looped_pieces(0.0, 8.0, 2.0, 10.0, (0.0, 0.0));
        assert_eq!(
            fast.iter().map(|p| p.length).collect::<Vec<_>>(),
            [5.0, 3.0]
        );
    }

    #[test]
    fn a_vst3_keeps_its_settings_from_reaper() {
        let int = |v: i32| v.to_le_bytes().to_vec();
        // Header: id, magic, two inputs and two outputs with their masks, data size, flags.
        let mut header = [int(1361804350), vec![0xEE, 0x5E, 0xED, 0xFE], int(2)].concat();
        header.extend([0u8; 16]);
        header.extend(int(2));
        header.extend([0u8; 16]);
        let data = [
            int(5),
            int(1),
            b"comp!".to_vec(),
            int(3),
            int(0),
            b"ctl".to_vec(),
        ]
        .concat();
        header.extend(int(data.len() as i32));
        header.extend([1, 0, 0, 0, 0xFF, 0xFF, 0x10, 0]);
        let (first, second) = data.split_at(10);
        let text = format!(
            "<REAPER_PROJECT\n<VST \"VST3: X\" x.vst3 0 \"\" 1{{00}} \"\"\n{}\n{}\n{}\n{}\n>\n>",
            base64::encode(&header),
            base64::encode(first),
            base64::encode(second),
            base64::encode(b"\0Program 1\0\x10\0\0\0"),
        );
        let root = parse(&text).unwrap();
        let mut want = b"SV3\0".to_vec();
        want.extend(5u32.to_le_bytes());
        want.extend(b"comp!ctl");
        assert_eq!(vst3_state(&root.children[0]), Some(want));
        // Anything else stays at its defaults.
        let other = parse("<REAPER_PROJECT\n<VST x\nAAAA\n>\n>").unwrap();
        assert_eq!(vst3_state(&other.children[0]), None);
    }

    #[test]
    fn a_vst2_keeps_its_settings_from_reaper() {
        let int = |v: i32| v.to_le_bytes().to_vec();
        // One input, eighteen outputs: the header runs over two lines.
        let block = |data: &[u8], chunk: i32| {
            let mut header = [int(2019639636), vec![0xEE, 0x5E, 0xED, 0xFE], int(1)].concat();
            header.extend([0u8; 8]);
            header.extend(int(18));
            header.extend([0u8; 18 * 8]);
            header.extend(int(data.len() as i32));
            header.extend(int(chunk));
            header.extend([0, 0, 0x10, 0]);
            let (first, second) = header.split_at(96);
            format!(
                "<VST \"VST: Addictive Trigger (XLN Audio)\" \"Addictive Trigger.dll\" 0 \"\" \
                 2019639636<56535478614154616464696374697665> \"\"\n{}\n{}\n{}\nAAAQAAAA\n>",
                base64::encode(first),
                base64::encode(second),
                base64::encode(data),
            )
        };
        let text = format!("<REAPER_PROJECT\n{}\n>", block(b"COTTstate", 1));
        let root = parse(&text).unwrap();
        assert_eq!(vst2_state(&root.children[0]).unwrap(), b"AS2CCOTTstate");
        let values = [
            vec![0xEF, 0xBE, 0xAD, 0xDE, 0x0D, 0xF0, 0xAD, 0xDE],
            0.5f32.to_le_bytes().to_vec(),
        ]
        .concat();
        let text = format!("<REAPER_PROJECT\n{}\n>", block(&values, 0));
        let root = parse(&text).unwrap();
        let mut want = b"AS2P".to_vec();
        want.extend(int(0));
        want.extend(0.5f32.to_le_bytes());
        assert_eq!(vst2_state(&root.children[0]), Some(want));
    }

    #[test]
    fn the_selected_take_of_an_item_plays() {
        let text = "<REAPER_PROJECT\n<ITEM\nPOSITION 2\nLENGTH 1\nNAME first\nVOLPAN 1 0 0.5 -1\nSOFFS 3\n<SOURCE WAVE\nFILE \"a.wav\"\n>\nTAKE SEL\nNAME second\nTAKEVOLPAN 0 0.25 -1\nSOFFS 7\n<SOURCE WAVE\nFILE \"b.wav\"\n>\nTAKE\nNAME third\n<SOURCE WAVE\nFILE \"c.wav\"\n>\n>\n>";
        let root = parse(text).unwrap();
        let item = root.blocks("ITEM").next().unwrap();
        let take = active_take(item);
        assert_eq!(take.line("NAME").unwrap()[0], "second");
        assert_eq!(
            (take.num("POSITION", 0), take.num("SOFFS", 0)),
            (Some(2.0), Some(7.0))
        );
        assert_eq!(take.num("VOLPAN", 2), Some(0.25));
        assert_eq!(take.children.len(), 1);
        assert_eq!(take.children[0].line("FILE").unwrap()[0], "b.wav");
        let first = active_take(&parse(&text.replace("TAKE SEL", "TAKE")).unwrap().children[0]);
        assert_eq!(first.line("NAME").unwrap()[0], "first");
        assert_eq!(first.children[0].line("FILE").unwrap()[0], "a.wav");
    }

    #[test]
    fn envelopes_between_plugins_do_not_shift_their_bypass() {
        let text = "<REAPER_PROJECT\n<FXCHAIN\nBYPASS 0 0 0\n<CLAP \"CLAP: A\" a.b\n>\n<PARMENV 1 0 1 0.5\n>\nBYPASS 1 0 0\n<CLAP \"CLAP: B\" c.d\n>\n>\n>";
        let root = parse(text).unwrap();
        let paths = ProjectPaths::new("/tmp/x/x.strada");
        let mut build = Build::new(&paths, "x", 48_000);
        let track = Channel::Track(build.project.add_track("a"));
        fx(&mut build, &root.children[0], track);
        let bypass: Vec<bool> = routing::inserts(&build.project, track)
            .iter()
            .map(|i| i.bypass)
            .collect();
        assert_eq!(bypass, [false, true]);
        assert!(
            build
                .warnings
                .iter()
                .all(|w| !matches!(w, Warning::Left(_)))
        );
    }

    #[test]
    fn bars_are_counted_from_the_signature_before() {
        let mut bars = crate::Bars::new(4, 4);
        assert_eq!(bars.change(8.0, 3, 4).bar, 2);
        assert_eq!(bars.change(14.0, 4, 4).bar, 4);
    }
}
