//! Templates of projects and of tracks: the user's, each in a folder with the files of its
//! effects, and the built-in ones.

use std::path::{Path, PathBuf};

use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{Project, ProjectPaths, TrackId, TrackKind, file, names, template};

use crate::document::{AppDirs, Document};
use crate::i18n::tr;
use crate::trf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Project,
    Tracks,
}

/// A template of the list. Its key names it in the preferences and in the commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub name: String,
    /// What a built-in one is for.
    pub detail: &'static str,
    pub builtin: bool,
}

/// Key of the empty project.
pub const EMPTY: &str = "builtin:empty";
const BUILTIN: &str = "builtin:";
const USER: &str = "user:";

type Builtin = (&'static str, &'static str, &'static str, fn() -> Project);

const PROJECTS: [Builtin; 4] = [
    (
        "empty",
        "Empty project",
        "No track, ready for anything",
        Project::default,
    ),
    (
        "band",
        "Band recording",
        "A miked drum kit on inputs 1 to 8, bass, guitars, voices and a reverb",
        band,
    ),
    (
        "vocals",
        "Vocals over a backing track",
        "A lead, its double and a harmony, ready to mix, with a reverb and an echo",
        vocals,
    ),
    (
        "mastering",
        "Mastering",
        "One stereo track, and on the master what a mix needs to be released",
        mastering,
    ),
];

pub fn root() -> Option<PathBuf> {
    crate::config_dir().map(|d| d.join("audiostrada").join("templates"))
}

fn folder(root: &Path, kind: Kind) -> PathBuf {
    root.join(match kind {
        Kind::Project => "projects",
        Kind::Tracks => "tracks",
    })
}

fn paths(root: &Path, kind: Kind, name: &str) -> ProjectPaths {
    ProjectPaths::in_new_folder(&folder(root, kind), &names::clean(name))
}

/// The built-in templates, then the user's by name.
pub fn list(root: Option<&Path>, kind: Kind) -> Vec<Entry> {
    let builtin = match kind {
        Kind::Project => PROJECTS.as_slice(),
        Kind::Tracks => &[],
    };
    let mut user: Vec<Entry> = root
        .and_then(|r| std::fs::read_dir(folder(r, kind)).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| root.is_some_and(|r| paths(r, kind, name).file.is_file()))
        .map(|name| Entry {
            key: format!("{USER}{name}"),
            name,
            detail: "",
            builtin: false,
        })
        .collect();
    user.sort_by_key(|e| e.name.to_lowercase());
    builtin
        .iter()
        .map(|b| Entry {
            key: format!("{BUILTIN}{}", b.0),
            name: tr(b.1).to_owned(),
            detail: tr(b.2),
            builtin: true,
        })
        .chain(user)
        .collect()
}

/// The template `key`, the files of its effects as absolute paths.
pub fn load(root: Option<&Path>, kind: Kind, key: &str) -> Result<Project, String> {
    if let Some(id) = key.strip_prefix(BUILTIN) {
        return PROJECTS
            .iter()
            .find(|b| b.0 == id && kind == Kind::Project)
            .map(|b| b.3())
            .ok_or_else(|| tr("this template does not exist").into());
    }
    let (Some(root), Some(name)) = (root, key.strip_prefix(USER)) else {
        return Err(tr("this template does not exist").into());
    };
    let paths = paths(root, kind, name);
    let mut project = file::load(&paths.file).map_err(|e| e.to_string())?;
    project.for_each_insert_mut(&mut |insert| {
        for file in insert.files.values_mut() {
            *file = paths.resolve(file);
        }
    });
    Ok(project)
}

/// The template of that name, whatever its case, as typed or as its folder is named. The
/// user's come before the built-in ones.
pub fn named(root: Option<&Path>, kind: Kind, name: &str) -> Result<Project, String> {
    let wanted = [
        name.trim().to_lowercase(),
        names::clean(name).to_lowercase(),
    ];
    let entries = list(root, kind);
    let is = |e: &&Entry| wanted.contains(&e.name.to_lowercase());
    (entries.iter().filter(|e| !e.builtin).find(is))
        .or_else(|| entries.iter().find(is))
        .ok_or_else(|| format!("no template {name} (see list_templates)"))
        .and_then(|e| load(root, kind, &e.key))
}

/// In the folder of a template removed while a project used its files.
const REMOVED: &str = ".removed";

/// Deletes the folders left by [`remove`] for the projects then open.
pub fn sweep(root: &Path) {
    for kind in [Kind::Project, Kind::Tracks] {
        let entries = std::fs::read_dir(folder(root, kind)).into_iter().flatten();
        for dir in entries.flatten().map(|e| e.path()) {
            if dir.join(REMOVED).is_file() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

/// Removes one of the user's templates, with its folder; `used`, the files of its effects stay
/// until the next start.
pub fn remove(root: &Path, kind: Kind, key: &str, used: bool) -> Result<(), String> {
    let name = key.strip_prefix(USER).unwrap_or_default();
    if name.is_empty() || names::clean(name) != name {
        return Err(tr("this template does not exist").into());
    }
    let paths = paths(root, kind, name);
    let removed = if used {
        std::fs::write(paths.dir().join(REMOVED), b"")
            .and_then(|()| std::fs::remove_file(&paths.file))
    } else {
        std::fs::remove_dir_all(paths.dir())
    };
    removed.map_err(|e| e.to_string())
}

/// "12 tracks, 3 buses", for the list.
pub fn summary(kind: Kind, project: &Project) -> String {
    let own = template::own_tracks(project);
    let buses = own
        .iter()
        .filter_map(|&t| project.track(t))
        .filter(|t| t.kind == TrackKind::Bus)
        .count();
    let tracks = trf!("{count} track(s)", count = own.len() - buses);
    let used = match kind {
        Kind::Project => buses,
        Kind::Tracks => buses + project.tracks.len() - own.len(),
    };
    if used == 0 {
        tracks
    } else {
        format!("{tracks}, {}", trf!("{count} bus(es)", count = used))
    }
}

impl Document {
    /// A new project, not saved yet, made from a template.
    pub fn from_template(mut template: Project, dirs: AppDirs) -> Self {
        template.name = Project::default().name;
        Self::with(template, None, dirs, false)
    }

    /// Saves the project's settings, or those of `tracks`, as the template `name`, replacing
    /// one of that name. Returns the name it got.
    pub fn save_template(
        &mut self,
        root: &Path,
        name: &str,
        tracks: Option<&[TrackId]>,
    ) -> Result<String, String> {
        let name = names::clean(name);
        if name.is_empty() {
            return Err(tr("give the template a name").into());
        }
        let project = self.with_plugin_states();
        let (kind, mut saved) = match tracks {
            None => (Kind::Project, template::of_project(&project)),
            Some(ids) => (Kind::Tracks, template::of_tracks(&project, ids)),
        };
        if kind == Kind::Tracks && saved.tracks.is_empty() {
            return Err(tr("select the tracks to save first").into());
        }
        let paths = paths(root, kind, &name);
        file::collect_media(&saved, &paths, self.paths())
            .map_err(|e| e.to_string())?
            .apply(&mut saved);
        saved.for_each_insert_mut(&mut |insert| {
            for file in insert.files.values_mut() {
                *file = paths.relativize(file);
            }
        });
        saved.name = name.clone();
        let bytes = file::to_json(&saved).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(paths.dir()).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(paths.dir().join(REMOVED));
        file::write_atomic(&paths.file, &bytes).map_err(|e| e.to_string())?;
        Ok(name)
    }

    /// Adds the tracks of a template beside a track, else at the end, and selects them.
    pub fn add_template(
        &mut self,
        mut template: Project,
        at: Option<(TrackId, bool)>,
    ) -> Result<Vec<TrackId>, String> {
        // The project keeps the files of its effects in its own folder.
        if let Some(paths) = self.paths().cloned() {
            file::collect_media(&template, &paths, None)
                .map_err(|e| e.to_string())?
                .apply(&mut template);
        }
        let mut added = Vec::new();
        self.history_mut()
            .edit(tr("Add tracks from a template"), |p| {
                added = template::add_tracks(p, &template, at);
            });
        self.set_track_selection(added.clone());
        Ok(added)
    }
}

fn track(p: &mut Project, name: &'static str, input: u16, stereo: bool) -> TrackId {
    let id = p.add_track(tr(name));
    if let Some(t) = p.track_mut(id) {
        t.input = input;
        t.stereo = stereo;
    }
    id
}

/// An effect set by one of its factory presets.
fn effect(p: &mut Project, channel: Channel, id: &str, preset: &'static str, set: &[(&str, f32)]) {
    let mut params = crate::presets::factory_presets(id)
        .into_iter()
        .find(|(name, _)| name == tr(preset))
        .map(|(_, params)| params)
        .unwrap_or_default();
    params.extend(set.iter().map(|&(k, v)| (k.to_owned(), v)));
    routing::add_insert(p, channel, id, params);
}

/// A bus the tracks send to, its effect heard alone.
fn space(p: &mut Project, name: &'static str, id: &str, preset: &'static str) -> TrackId {
    let bus = routing::add_bus(p, tr(name));
    effect(p, Channel::Track(bus), id, preset, &[("mix", 100.0)]);
    bus
}

fn send(p: &mut Project, from: TrackId, to: TrackId, gain_db: f32) {
    if routing::add_send(p, from, to).is_ok()
        && let Some(send) = p
            .track_mut(from)
            .and_then(|t| t.sends.iter_mut().find(|s| s.target == to))
    {
        send.gain_db = gain_db;
    }
}

fn band() -> Project {
    let mut p = Project::default();
    let kit = [
        ("Kick", 0, false),
        ("Snare", 1, false),
        ("Hi-hat", 2, false),
        ("Tom 1", 3, false),
        ("Tom 2", 4, false),
        ("Floor tom", 5, false),
        ("Overheads", 6, true),
    ]
    .map(|(name, input, stereo)| track(&mut p, name, input, stereo));
    track(&mut p, "Bass", 0, false);
    let guitars = ["Guitar 1", "Guitar 2"].map(|name| track(&mut p, name, 0, false));
    let lead = track(&mut p, "Lead vocal", 0, false);
    let backing = track(&mut p, "Backing vocals", 0, false);
    let _ = routing::new_bus(&mut p, &kit, tr("Drums"));
    let _ = routing::new_bus(&mut p, &guitars, tr("Guitars"));
    let _ = routing::new_bus(&mut p, &[lead, backing], tr("Vocals"));
    let reverb = space(&mut p, "Reverb", "reverb", "Drums: Live room");
    for (from, gain) in [(kit[1], -18.0), (lead, -16.0), (backing, -12.0)] {
        send(&mut p, from, reverb, gain);
    }
    for (guitar, pan) in guitars.into_iter().zip([-0.6, 0.6]) {
        if let Some(t) = p.track_mut(guitar) {
            t.pan = pan;
        }
    }
    p
}

fn vocals() -> Project {
    let mut p = Project::default();
    track(&mut p, "Backing track", 0, true);
    let voices = ["Lead vocal", "Double", "Harmony"].map(|name| track(&mut p, name, 0, false));
    let _ = routing::new_bus(&mut p, &voices, tr("Vocals"));
    let reverb = space(&mut p, "Reverb", "reverb", "Vocal: Plate");
    let echo = space(&mut p, "Echo", "delay", "Vocal: Dark 1/8 echo");
    for (k, &voice) in voices.iter().enumerate() {
        let channel = Channel::Track(voice);
        let (eq, compressor) = if k == 0 {
            ("Vocal: Presence", "Vocal: Gentle")
        } else {
            ("Vocal: Backing, sit behind", "Vocal: Backing, tucked in")
        };
        effect(&mut p, channel, "eq", eq, &[]);
        effect(&mut p, channel, "compressor", compressor, &[]);
        send(&mut p, voice, reverb, -14.0);
    }
    send(&mut p, voices[0], echo, -20.0);
    p
}

fn mastering() -> Project {
    let mut p = Project::default();
    track(&mut p, "Mix", 0, true);
    for (id, preset) in [
        ("eq", "Master: Mono lows below 120 Hz"),
        ("mb_comp", "Master: Gentle glue"),
        ("maximizer", "Master: Streaming -1 dBTP"),
    ] {
        effect(&mut p, Channel::Master, id, preset, &[]);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = audiostrada_core::scratch::dir(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_built_in_templates_find_their_presets_and_their_buses() {
        for (id, ..) in PROJECTS {
            let p = load(None, Kind::Project, &format!("{BUILTIN}{id}")).unwrap();
            let own = p.tracks.iter().flat_map(|t| &t.inserts);
            for insert in own.chain(&p.master.inserts) {
                assert!(
                    insert.params.len() > 1,
                    "{id}: {} has no preset",
                    insert.effect
                );
            }
            for t in &p.tracks {
                assert!(t.sends.iter().all(|s| p.track(s.target).is_some()));
                if t.kind == TrackKind::Bus {
                    let used = |o: &audiostrada_core::Track| {
                        o.parent == Some(t.id) || o.sends.iter().any(|s| s.target == t.id)
                    };
                    assert!(
                        p.tracks.iter().any(|o| used(o)),
                        "{id}: {} is unused",
                        t.name
                    );
                }
            }
            assert_eq!(
                p,
                load(None, Kind::Project, &format!("{BUILTIN}{id}")).unwrap()
            );
        }
    }

    #[test]
    fn the_files_of_a_template_deleted_stay_for_the_project_using_them() {
        let dir = temp("templates-used");
        let root = dir.join("templates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cab.wav"), b"cab").unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Guitar", |p| {
            let t = p.add_track("Guitar");
            let i = routing::add_insert(p, Channel::Track(t), "amp_rig", Default::default());
            let insert = routing::find_insert_mut(p, Channel::Track(t), i.unwrap()).unwrap();
            insert.files.insert("ir".into(), dir.join("cab.wav"));
        });
        assert_eq!(doc.save_template(&root, "A/B", None).unwrap(), "A_B");
        // Found as typed, and before a built-in one of its name.
        assert!(named(Some(&root), Kind::Project, "a/b").is_ok());
        doc.save_template(&root, tr("Mastering"), None).unwrap();
        let mine = named(Some(&root), Kind::Project, tr("Mastering")).unwrap();
        assert_eq!(mine.tracks[0].name, "Guitar");

        let key = "user:A_B";
        let used = load(Some(&root), Kind::Project, key).unwrap();
        let file = used.tracks[0].inserts[0].files["ir"].clone();
        remove(&root, Kind::Project, key, true).unwrap();
        assert!(load(Some(&root), Kind::Project, key).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"cab");
        sweep(&root);
        assert!(!file.exists());
        assert!(named(Some(&root), Kind::Project, tr("Mastering")).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_template_takes_the_effect_files_along_and_gives_them_to_projects() {
        let dir = temp("templates");
        let root = dir.join("templates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cab.wav"), b"cab").unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.save_as(ProjectPaths::in_new_folder(&dir, "Song"))
            .unwrap();
        let mut ids = None;
        doc.history_mut().edit("Guitar", |p| {
            let t = p.add_track("Guitar");
            let channel = Channel::Track(t);
            ids = routing::add_insert(p, channel, "amp_rig", Default::default()).map(|i| (t, i));
        });
        let (guitar, insert) = ids.unwrap();
        doc.set_effect_file(
            Channel::Track(guitar),
            insert,
            "ir",
            Some(&dir.join("cab.wav")),
        )
        .unwrap();
        doc.save_template(&root, "My: project", None).unwrap();
        doc.save_template(&root, "Guitar", Some(&[guitar])).unwrap();
        assert!(doc.save_template(&root, " ", None).is_err());
        assert!(doc.save_template(&root, "None", Some(&[])).is_err());
        drop(doc);
        std::fs::remove_dir_all(dir.join("Song")).unwrap();
        std::fs::remove_file(dir.join("cab.wav")).unwrap();

        let projects = list(Some(&root), Kind::Project);
        let mine = projects.iter().find(|e| !e.builtin).unwrap();
        assert_eq!(mine.name, "My_ project");
        let template = load(Some(&root), Kind::Project, &mine.key).unwrap();
        assert_eq!(summary(Kind::Project, &template), "1 track(s)");
        let mut doc = Document::from_template(template, AppDirs::default());
        assert!(doc.is_blank() && doc.paths().is_none());
        assert_eq!(doc.project().name, Project::default().name);
        let cab = |doc: &Document, t: usize| {
            let insert = &doc.project().tracks[t].inserts[0];
            std::fs::read(doc.resolve(&insert.files["ir"])).unwrap()
        };
        assert_eq!(cab(&doc, 0), b"cab");
        doc.save_as(ProjectPaths::in_new_folder(&dir, "Next"))
            .unwrap();

        let tracks = list(Some(&root), Kind::Tracks);
        let template = load(Some(&root), Kind::Tracks, &tracks[0].key).unwrap();
        let added = doc.add_template(template, None).unwrap();
        assert_eq!(doc.selected_tracks(), added);
        for (kind, key) in [(Kind::Project, &mine.key), (Kind::Tracks, &tracks[0].key)] {
            remove(&root, kind, key, false).unwrap();
            assert!(load(Some(&root), kind, key).is_err());
        }
        assert_eq!(
            (cab(&doc, 0), cab(&doc, 1)),
            (b"cab".to_vec(), b"cab".to_vec())
        );
        assert!(remove(&root, Kind::Project, "user:../projects", false).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
