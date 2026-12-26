//! Projects opened, saved, recovered, and files brought in and out, through their dialogs.

use super::*;
use crate::dialogs::{project_location, tests::will_answer};

fn names(h: &Harness) -> Vec<String> {
    h.project().tracks.iter().map(|t| t.name.clone()).collect()
}

fn change(h: &Harness, name: &str) {
    let mut doc = h.app.doc.borrow_mut();
    doc.history_mut().edit("Change", |p| {
        p.add_track(name);
    });
}

/// A project of one track, saved.
fn saved(name: &str) -> (Harness, PathBuf) {
    let mut h = Harness::new(name);
    change(&h, "First");
    let paths = project_location(&h.dir.join("Song"));
    let file = paths.file.clone();
    will_answer(paths);
    h.act(Action::Save);
    h.settle();
    assert!(file.exists());
    (h, file)
}

#[test]
fn unsaved_changes_are_saved_dropped_or_kept_before_a_new_project() {
    let (mut h, file) = saved("files-unsaved");
    change(&h, "Second");
    h.act(Action::NewProject);
    h.settle();
    assert!(h.find("Unsaved changes").is_some());
    h.click("Cancel");
    h.settle();
    assert_eq!(names(&h), ["First", "Second"], "nothing happened");
    h.act(Action::NewProject);
    h.settle();
    h.click("Save");
    h.settle();
    assert!(names(&h).is_empty(), "the new project");
    will_answer(file.clone());
    h.act(Action::OpenProject);
    h.settle();
    assert_eq!(names(&h), ["First", "Second"], "they were saved");
    change(&h, "Third");
    h.act(Action::NewProject);
    h.settle();
    h.click("Don't save");
    h.settle();
    assert!(names(&h).is_empty());
    will_answer(file);
    h.act(Action::OpenProjectInTab);
    h.settle();
    assert_eq!(names(&h), ["First", "Second"], "the third was dropped");
}

#[test]
fn saving_first_asks_where_and_a_cancelled_dialog_stops_everything() {
    let mut h = Harness::new("files-cancel");
    change(&h, "Mine");
    h.act(Action::NewProject);
    h.settle();
    h.click("Save");
    h.settle();
    assert_eq!(names(&h), ["Mine"], "no place given: still there");
    let paths = project_location(&h.dir.join("Kept"));
    let file = paths.file.clone();
    h.act(Action::NewProject);
    h.settle();
    will_answer(paths);
    h.click("Save");
    h.settle();
    assert!(file.exists() && names(&h).is_empty());

    let broken = h.dir.join("broken.strada");
    std::fs::write(&broken, "not a project").unwrap();
    will_answer(broken);
    h.act(Action::OpenProject);
    h.settle();
    assert!(h.app.error.as_ref().unwrap().starts_with("Cannot open"));
}

#[test]
fn work_never_saved_is_offered_again_after_a_crash() {
    for (recover, expected) in [(true, vec!["First", "Lost"]), (false, vec!["First"])] {
        let (mut h, file) = saved("files-recovery");
        change(&h, "Lost");
        // The application gone without closing its project, a while after its last save.
        let autosave = audiostrada_core::ProjectPaths::new(&file).autosave();
        std::thread::sleep(Duration::from_millis(20));
        let bytes = audiostrada_core::file::to_json(&h.project()).unwrap();
        std::fs::write(&autosave, bytes).unwrap();
        let fresh = Document::new(h.app.dirs.clone());
        h.app.replace(fresh);
        let path = file.clone();
        h.frame_with(Vec::new(), |app, ctx| app.open(ctx, path, false));
        h.settle();
        assert!(h.find("Recover unsaved work?").is_some());
        h.click(if recover { "Recover" } else { "Discard" });
        h.settle();
        assert_eq!(names(&h), expected);
    }
}

#[test]
fn files_come_in_and_go_out_through_their_dialogs() {
    let (mut h, _) = saved("files-dialogs");
    let wav = h.dir.join("hit.wav");
    let hit = vec![0.4; 24_000];
    write_wav(&wav, &AudioData::new(vec![hit], 48_000)).unwrap();
    // Onto the selected track, else on a new one.
    let first = named(&h.app.doc.borrow(), &["First"])[0];
    h.app.doc.borrow_mut().set_track_selection(vec![first]);
    will_answer(vec![wav.clone()]);
    h.act(Action::ImportAudio);
    h.settle();
    assert_eq!(names(&h), ["First"]);
    assert_eq!(h.project().tracks[0].clips.len(), 1);
    h.app.doc.borrow_mut().set_track_selection(Vec::new());
    will_answer(vec![wav]);
    h.act(Action::ImportAudio);
    h.settle();
    assert_eq!(names(&h), ["First", "hit"]);

    h.app.doc.borrow_mut().history_mut().edit("Notes", |p| {
        let keys = p.add_track("Keys");
        let note = Note {
            start: 0,
            length: 6_000,
            key: 60,
            velocity: 100,
            channel: 0,
            probability: 100,
            muted: false,
        };
        p.add_midi_clip(keys, 0, 24_000, vec![note]);
    });
    let midi = h.dir.join("notes.mid");
    will_answer(midi.clone());
    h.act(Action::ExportMidi);
    h.settle();
    assert!(midi.exists());
    h.app.doc.borrow_mut().set_track_selection(Vec::new());
    let tracks = names(&h).len();
    will_answer(midi);
    h.act(Action::ImportMidi);
    h.settle();
    assert!(names(&h).len() > tracks);
    will_answer(h.dir.join("nothing.mid"));
    h.act(Action::ImportMidi);
    h.settle();
    assert!(h.app.error.take().unwrap().starts_with("Cannot import"));

    let daw = h.dir.join("song.dawproject");
    will_answer(daw.clone());
    h.act(Action::ExportDawProject);
    h.wait("the DAWproject written", |_| daw.exists());

    h.act(Action::Save);
    h.settle();
    let archive = h.dir.join("song.tar.gz");
    will_answer(h.dir.join("song.zip"));
    h.act(Action::ArchiveProject);
    h.wait("the archive written", |_| archive.exists());
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Harness {
    /// Files let go over the window at `at`.
    fn drop_files(&mut self, files: &[&PathBuf], at: Pos2) {
        self.move_to(at);
        let input = RawInput {
            dropped_files: files
                .iter()
                .map(|f| Arc::new(Dropped(f.to_path_buf())) as egui::DroppedFileHandle)
                .collect(),
            ..Default::default()
        };
        self.frame_from(input, |_, _| {});
        self.settle();
    }

    /// The system asks the window to close.
    fn ask_to_close(&mut self) {
        let mut input = RawInput::default();
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
        self.frame_from(input, |_, _| {});
        self.settle();
    }
}

#[test]
fn files_dropped_on_the_window_go_where_they_belong() {
    let (mut h, _) = saved("files-dropped");
    let wav = h.dir.join("hit.wav");
    write_wav(&wav, &AudioData::new(vec![vec![0.4; 24_000]], 48_000)).unwrap();
    let first = named(&h.app.doc.borrow(), &["First"])[0];
    let on_first = h.app.views.borrow().timeline.spot(first, 48_000, 0.5);
    h.drop_files(&[&wav], on_first);
    let clips = h.project().track(first).unwrap().clips.clone();
    assert_eq!(clips.len(), 1);
    assert!(
        clips[0].start.abs_diff(48_000) < 2_000,
        "{}",
        clips[0].start
    );
    // Away from the tracks: on one of its own.
    h.drop_files(&[&wav], Pos2::new(5.0, 5.0));
    assert_eq!(names(&h), ["First", "hit"]);

    let broken = h.dir.join("broken.mid");
    std::fs::write(&broken, "no music").unwrap();
    h.drop_files(&[&broken], Pos2::new(5.0, 5.0));
    let error = h.app.error.take().expect("an error");
    assert!(error.starts_with("Cannot import"), "{error}");
    let license = h.dir.join("license.txt");
    std::fs::write(&license, "-----BEGIN AUDIOSTRADA LICENSE-----\nnothing").unwrap();
    h.drop_files(&[&license], Pos2::new(5.0, 5.0));
    assert!(h.find("License").is_some(), "its window opens");
    assert_eq!(names(&h).len(), 2, "it is no media");
}

#[test]
fn closing_the_window_asks_about_what_is_not_saved() {
    let (mut h, file) = saved("files-closing");
    change(&h, "Second");
    h.ask_to_close();
    assert!(h.find("Unsaved changes").is_some());
    h.click("Cancel");
    h.settle();
    assert!(!h.app.quitting);
    h.ask_to_close();
    h.click("Save");
    h.settle();
    assert!(h.app.quitting);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Second"));
}

#[test]
fn the_browser_lists_filters_and_imports_the_files_of_a_folder() {
    let (mut h, _) = saved("files-browser");
    let dir = h.dir.join("sounds");
    std::fs::create_dir_all(dir.join("drums")).unwrap();
    for name in ["kick.wav", "snare.wav", "drums/hat.wav"] {
        write_wav(
            &dir.join(name),
            &AudioData::new(vec![vec![0.3; 9_600]], 48_000),
        )
        .unwrap();
    }
    std::fs::write(dir.join("notes.txt"), "no sound").unwrap();
    layout::set_visible(&mut h.app.tree, Pane::Browser, true);
    h.app.views.borrow_mut().browser.enter(dir);
    h.settle();
    assert!(h.find("kick.wav").is_some() && h.find("snare.wav").is_some());
    assert!(h.find("notes.txt").is_none());
    h.app.doc.borrow_mut().set_track_selection(Vec::new());
    h.click("snare.wav");
    let foot = Rect::everything_below(h.place("snare.wav").y);
    h.click_at(h.find_in("Import", foot).unwrap().center());
    h.settle();
    assert_eq!(names(&h), ["First", "snare"]);
    h.app.doc.borrow_mut().set_track_selection(Vec::new());
    let kick = h.place("kick.wav");
    h.double_click_at(kick);
    h.settle();
    assert_eq!(names(&h).len(), 3);
    // Dragged onto the timeline, at the time under the pointer.
    let first = named(&h.app.doc.borrow(), &["First"])[0];
    let to = h.app.views.borrow().timeline.spot(first, 6_000, 0.5);
    let from = h.place("kick.wav");
    h.drag(from, to);
    h.settle();
    let clips = h.project().track(first).unwrap().clips.clone();
    assert_eq!(clips.len(), 1);
    assert!(clips[0].start.abs_diff(6_000) < 2_500, "{clips:?}");
    h.click("📁 drums");
    h.settle();
    assert!(h.find("hat.wav").is_some() && h.find("kick.wav").is_none());
    h.click("⬆");
    h.settle();
    assert!(h.find("kick.wav").is_some());
}

#[test]
fn exports_wait_in_the_queue_until_they_are_rendered() {
    let (mut h, _) = saved("files-queue");
    let wav = h.dir.join("hit.wav");
    write_wav(&wav, &AudioData::new(vec![vec![0.4; 24_000]], 48_000)).unwrap();
    h.app.doc.borrow_mut().import(&[wav]);
    h.settle();
    h.act(Action::Export);
    h.settle();
    let target = |h: &Harness, name: &str| h.dir.join(name);
    for name in ["two.wav", "one.wav"] {
        will_answer(target(&h, name));
        h.click("Add to queue…");
        h.settle();
    }
    assert!(h.find("Render queue (2)").is_some());
    h.click("Remove");
    h.settle();
    h.click("Render queue (1)");
    h.wait("the render", |h| target(h, "two.wav").exists());
    h.wait("its end", |h| {
        h.app.doc.borrow().export_progress().is_none()
    });
    assert!(!target(&h, "one.wav").exists(), "taken off the queue");
    h.wait("the settings again", |h| h.find("Export…").is_some());
    will_answer(target(&h, "three.wav"));
    h.click("Export…");
    h.wait("the export", |h| {
        target(h, "three.wav").exists() && h.app.doc.borrow().export_progress().is_none()
    });
}
