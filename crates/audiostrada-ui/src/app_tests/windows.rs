//! The smaller windows: adding tracks, the license, the properties.

use audiostrada_core::TrackKind;
use audiostrada_license::{License, Plan, Status};

use super::*;

#[test]
fn tracks_are_added_with_their_effects_sends_and_output() {
    let mut h = Harness::new("add-tracks");
    h.app.doc.borrow_mut().history_mut().edit("Setup", |p| {
        routing::add_bus(p, "Room");
        routing::add_bus(p, "Choirs");
    });
    h.act(Action::AddTracks);
    h.settle();
    h.click("Audio");
    h.write("Voice");
    h.click("Ready to record");
    h.click("+ Effect");
    h.click("Dynamics");
    let effect = h.place("Strada-Comp");
    h.click_at(effect);
    h.settle();
    h.choose(&["+ Send", "Room"]);
    h.settle();
    let output = h.place("Output");
    h.click_at(output + vec2(217.0, 0.0));
    h.click("Choirs");
    h.settle();
    h.click("Add");
    h.settle();
    let project = h.project();
    let voices: Vec<_> = project
        .tracks
        .iter()
        .filter(|t| t.name.starts_with("Voice"))
        .collect();
    assert_eq!(voices.len(), 4);
    let bus = |name: &str| project.tracks.iter().find(|t| t.name == name).unwrap().id;
    for voice in voices {
        assert!(voice.armed);
        assert_eq!(voice.inserts[0].effect, "compressor");
        assert_eq!(voice.sends[0].target, bus("Room"));
        assert_eq!(voice.parent, Some(bus("Choirs")));
    }

    // Opened again as it was left; a set brings its own names and its own bus.
    h.act(Action::AddTracks);
    h.settle();
    assert!(h.find("Voice").is_some() || h.find("Strada-Comp  ×").is_some());
    h.click("Strada-Comp  ×");
    h.click("Room  ×");
    h.click("Guitar");
    h.click("Add");
    h.settle();
    let project = h.project();
    let amp = project
        .tracks
        .iter()
        .find(|t| t.name == "Guitar amp")
        .unwrap();
    assert!(amp.inserts.is_empty() && amp.sends.is_empty());
    let bus = project.track(amp.parent.unwrap()).unwrap();
    assert_eq!((bus.name.as_str(), bus.kind), ("Guitar", TrackKind::Bus));
}

fn license(until: &str) -> License {
    License {
        id: "lic_1".into(),
        name: "Ada".into(),
        email: "ada@example.org".into(),
        updates_until: until.into(),
        issued: "2026-11-01".into(),
        plan: Plan::Commercial,
    }
}

#[test]
fn a_license_is_shown_refused_and_removed_in_its_window() {
    // Never the user's own license.
    audiostrada_license::set_dir(crate::config_dir().unwrap());
    let mut h = Harness::new("license-window");
    h.app.license = Status::Evaluation;
    h.act(Action::License);
    h.settle();
    assert!(h.find("ENTER A LICENSE").is_some());
    h.click("-----BEGIN AUDIOSTRADA LICENSE-----");
    h.write("not a license");
    h.click("Activate");
    h.settle();
    assert!(h.find("This build cannot check licenses.").is_some());
    let file = h.dir.join("license.txt");
    std::fs::write(&file, "neither is this").unwrap();
    crate::dialogs::tests::will_answer(file);
    h.click("Open a file…");
    h.settle();
    assert!(h.find("neither is this").is_some(), "read into the field");
    h.click("Buy a license");
    assert!(h.opened.take().unwrap().contains("buy"));

    for (status, shown) in [
        (Status::Lapsed(license("2026-01-01")), "Ended on 2026-01-01"),
        (Status::Licensed(license("9999-12-31")), "Licensed for life"),
        (
            Status::Licensed(license("2027-11-01")),
            "Updates included until 2027-11-01.",
        ),
    ] {
        h.app.license = status;
        h.settle();
        assert!(h.find(shown).is_some(), "{shown}");
    }
    assert!(h.find("Commercial license").is_some());
    h.click("Remove the license");
    h.click("Keep it");
    assert!(h.app.license.license().is_some());
    h.click("Remove the license");
    h.click("Remove");
    assert!(h.app.license.license().is_none());
    h.click("Close");
    h.settle();

    h.app.license = Status::Licensed(license("2027-11-01"));
    h.act(Action::About);
    h.settle();
    assert!(h.find("Commercial license of Ada").is_some());
}

#[test]
fn the_properties_change_the_clip_the_track_and_the_master() {
    let mut h = Harness::with_song("properties");
    h.wait("the tone imported", |h| {
        h.project()
            .tracks
            .iter()
            .any(|t| t.name == "tone" && !t.clips.is_empty())
    });
    let tone = named(&h.app.doc.borrow(), &["tone"])[0];
    let clip = h.project().track(tone).unwrap().clips[0].id;
    h.app.doc.borrow_mut().set_track_selection(vec![tone]);
    h.app.views.borrow_mut().timeline.selection = vec![clip];
    h.act(Action::ShowInspector);
    h.settle();
    // The clip's name comes first, then the track's.
    let first = h.texts.iter().filter(|t| t.0 == "Name");
    let line = first
        .min_by(|a, b| a.1.top().total_cmp(&b.1.top()))
        .unwrap()
        .1;
    let name = Rect::from_x_y_ranges(line.right()..=line.right() + 300.0, line.y_range());
    h.click_at(h.find_in("tone", name).unwrap().center());
    h.write("Renamed");
    let now = |h: &Harness| h.project().track(tone).unwrap().clips[0].clone();
    assert_eq!(now(&h).name, "Renamed");

    h.app.views.borrow_mut().timeline.selection.clear();
    h.settle();
    assert!(h.find("Select a clip to see its properties.").is_some());

    h.app.doc.borrow_mut().select_master();
    h.settle();
    assert!(h.find("0 in the mix, 0 for monitoring only").is_some());
    h.click("Bypass the master's inserts");
    assert!(h.project().master.fx_off);
    let volume = h.place("Volume") + vec2(70.0, 0.0);
    h.drag(volume, volume + vec2(-40.0, 0.0));
    assert!(h.project().master.gain_db < 0.0);
}

#[test]
fn an_earlier_version_is_brought_back_and_undone() {
    let mut h = Harness::new("versions");
    h.act(Action::ProjectVersions);
    h.settle();
    assert!(
        h.find("Save the project once to start keeping versions.")
            .is_some()
    );
    let add = |h: &Harness, name: &str| {
        let mut doc = h.app.doc.borrow_mut();
        doc.history_mut().edit("Change", |p| {
            p.add_track(name);
        });
    };
    add(&h, "First");
    crate::dialogs::tests::will_answer(crate::dialogs::project_location(&h.dir.join("Song")));
    h.act(Action::Save);
    h.settle();
    let none = "No earlier version yet: they appear from the second save.";
    assert!(h.find(none).is_some());
    for name in ["Second", "Third"] {
        add(&h, name);
        h.act(Action::Save);
    }
    h.settle();
    assert!(h.find("2 versions kept").is_some());
    let tracks = |h: &Harness| h.project().tracks.len();
    h.click("Restore");
    assert_eq!(tracks(&h), 3, "none chosen yet");
    h.click("Version 1");
    h.click("Restore version 1");
    h.settle();
    assert_eq!(tracks(&h), 1);
    h.act(Action::Undo);
    assert_eq!(tracks(&h), 3);
    h.double_click_at(h.place("Version 2"));
    h.settle();
    assert_eq!(tracks(&h), 2);
    h.click("Close");
    h.settle();
    assert!(h.find("Version 2").is_none());
}

#[test]
fn the_reference_is_chosen_heard_and_taken_away() {
    let mut h = Harness::with_song("reference-window");
    h.act(Action::ReferenceTrack);
    h.settle();
    let song = h.dir.join("tone.wav");
    crate::dialogs::tests::will_answer(song.clone());
    h.click("Choose a song…");
    h.settle();
    let project = h.project();
    assert!(
        project
            .reference
            .as_ref()
            .is_some_and(|r| r.path.ends_with("tone.wav"))
    );
    h.wait("its loudness", |h| h.find("Measuring…").is_none());
    let listening = |h: &Harness| h.app.doc.borrow().player().reference_listening();
    h.click("Hear the reference");
    assert!(listening(&h));
    h.settle();
    assert!(h.find("You hear the reference").is_some());
    h.click("Back to the mix");
    assert!(!listening(&h));
    let matched = |h: &Harness| h.project().reference.as_ref().unwrap().matched;
    let before = matched(&h);
    h.click("Play the reference as loud as the mix");
    assert_ne!(matched(&h), before);
    h.settle();
    h.click("Remove");
    h.settle();
    assert!(h.project().reference.is_none());
    assert!(h.find("Choose a song…").is_some());
}

#[test]
fn the_metronome_is_set_in_its_window() {
    let mut h = Harness::new("metronome-window");
    h.app.doc.borrow_mut().history_mut().edit("Setup", |p| {
        p.tempo = audiostrada_core::tempo::TempoMap::constant(120.0, 7, 8);
    });
    h.act(Action::MetronomeSettings);
    h.settle();
    let click = |h: &Harness| h.project().metronome.clone();
    // Until the window has found its height.
    h.settle();
    let line = Rect::from_center_size(h.place("Clicks per beat"), vec2(900.0, 24.0));
    let three = h.find_in("3", line).expect("three clicks");
    h.click_at(three.center());
    h.choose(&["2+3+2", "Only while recording"]);
    let set = click(&h);
    assert_eq!((set.subdivision, set.groups.as_str()), (3, "2+3+2"));
    assert!(set.recording_only);
    h.settle();
    assert!(h.find("Triplets").is_some());
    // The field, before the button of the same text.
    let field = h.texts.iter().find(|t| t.0 == "2+3+2").unwrap().1;
    h.click_at(field.center());
    h.write("4");
    h.settle();
    let wrong = "The groups must add up to 7 beats, the bar of 7/8.";
    assert!(h.find(wrong).is_some());
    h.click("Clear");
    assert!(click(&h).groups.is_empty());
}

#[test]
fn a_crash_is_reported_or_forgotten_as_the_user_chooses() {
    let mut h = Harness::new("crash-offer");
    let offer = |h: &Harness, names: &[&str], always| {
        let files: Vec<_> = names.iter().map(|n| h.dir.join(n)).collect();
        files
            .iter()
            .for_each(|f| std::fs::write(f, "where it broke").unwrap());
        (crate::report::CrashOffer::of(files.clone(), always), files)
    };
    let (crashes, files) = offer(&h, &["crash-1.txt", "crash-2.txt"], false);
    h.app.crashes = crashes;
    h.settle();
    assert!(
        h.texts
            .iter()
            .any(|t| t.0.contains("stopped on an error 2 times"))
    );
    h.click("What is sent");
    h.settle();
    assert!(h.find("where it broke").is_some());
    h.click("Don't send");
    h.settle();
    assert!(files.iter().all(|f| !f.exists()));
    assert_eq!(h.app.prefs.send_crash_reports, None);

    let (crashes, files) = offer(&h, &["crash-3.txt"], false);
    h.app.crashes = crashes;
    h.settle();
    h.click("Optional: what you did just before");
    h.write("Cutting a take");
    h.click("Always send crash reports without asking");
    let to = audiostrada_license::link("report/crash");
    crate::test_net::answer(&to, 503, "");
    h.click("Send the report");
    h.wait("the refusal", |h| {
        h.texts
            .iter()
            .any(|t| t.0.starts_with("Not sent: the server answered 503"))
    });
    assert!(files[0].exists(), "kept until it is sent");
    crate::test_net::answer(&to, 200, "");
    h.app.prefs.send_crash_reports = None;
    h.click("Send the report");
    h.wait("the report sent", |_| !files[0].exists());
    assert_eq!(h.app.prefs.send_crash_reports, Some(true));
    let (_, sent) = crate::test_net::asked(&to).pop().unwrap();
    assert!(
        sent.contains("Cutting a take") && sent.contains("where it broke"),
        "{sent}"
    );

    // From now on without a window.
    let (crashes, files) = offer(&h, &["crash-4.txt"], true);
    h.app.crashes = crashes;
    h.frame(Vec::new());
    assert!(h.find("Send the report").is_none());
    h.wait("the next one sent", |_| !files[0].exists());
}

#[test]
fn the_end_of_the_updates_is_told_once_with_the_command_keeping_a_version() {
    crate::test_net::INSTALL.set(Some(crate::updates::Install::Deb(true)));
    let mut h = Harness::new("updates-end");
    let soon = audiostrada_license::days_after(&audiostrada_license::today(), 10).unwrap();
    h.app.license = Status::Licensed(license(&soon));
    h.settle();
    assert!(h.find(&format!("Your updates end on {soon}")).is_some());
    assert!(h.find("sudo apt-mark hold audiostrada").is_some());
    h.click("Close");
    h.settle();
    assert_eq!(
        h.app.prefs.updates_end_noted.as_deref(),
        Some(soon.as_str())
    );
    assert!(h.find("sudo apt-mark hold audiostrada").is_none());

    // The system updated it past them.
    let index = r#"[{"version": "1.2.0", "date": "2026-02-01"},
        {"version": "1.1.0", "date": "2025-12-01"}]"#;
    crate::test_net::answer(
        &audiostrada_license::link("releases/index.json"),
        200,
        index,
    );
    h.app.license = Status::Lapsed(license("2026-01-01"));
    h.wait("the way back", |h| {
        h.texts.iter().any(|t| t.0.contains("audiostrada=1.1.0-1"))
    });
    h.settle();
    h.click("Close");
    h.settle();
    assert_eq!(
        h.app.prefs.lapsed_noted.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    crate::test_net::INSTALL.set(None);
}

#[cfg(target_os = "linux")]
#[test]
fn an_appimage_is_installed_when_asked_then_taken_off_in_the_preferences() {
    let mut h = Harness::new("appimage-window");
    let file = h.dir.join("AudioStrada.AppImage");
    std::fs::write(&file, "a program").unwrap();
    let home = audiostrada_core::scratch::dir("appimage-home");
    crate::appimage::tests::RUNNING.set(Some(file));
    h.app.prefs.check_updates = Some(false);
    h.app.prefs.appimage_asked = false;
    h.settle();
    h.click("Not now");
    h.settle();
    assert!(h.app.prefs.appimage_asked && h.find("Not now").is_none());
    assert!(!home.join(".local/bin/audiostrada").exists());
    h.app.prefs.appimage_asked = false;
    h.settle();
    h.click("Install");
    h.settle();
    assert!(home.join(".local/bin/audiostrada").exists());
    let said = "AudioStrada is installed: start it from the applications menu";
    assert!(h.find(said).is_some());

    h.act(Action::Preferences);
    h.settle();
    h.click("General");
    h.settle();
    h.click("Uninstall");
    h.settle();
    assert!(!home.join(".local/bin/audiostrada").exists());
    h.click("Install");
    h.settle();
    assert!(home.join(".local/bin/audiostrada").exists());
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_midi_device_unplugged_is_told_once() {
    let mut h = Harness::new("midi-unplugged");
    let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
    let gone = vec!["Old keyboard".to_owned()];
    h.app.midi_ports = (long_ago, gone.clone(), gone);
    h.settle();
    let said = "MIDI device disconnected: Old keyboard";
    let count = h.texts.iter().filter(|t| t.0 == said).count();
    assert_eq!(count, 1, "its input and its output share a name");
}

#[test]
fn floating_windows_step_behind_the_main_one_for_a_dialog_but_not_for_a_clips_editor() {
    let mut h = Harness::with_song("editor-under-windows");
    let keys = named(&h.app.doc.borrow(), &["Keys"])[0];
    let clip = h.project().track(keys).unwrap().clips[0].id;
    h.app.views.borrow_mut().timeline.selection = vec![clip];
    h.act(Action::NoteEditor);
    h.settle();
    assert!(h.app.views.borrow().timeline.note_editor_open());
    assert!(!crate::covered_by_dialog(&h.ctx));
    h.act(Action::CommandPalette);
    h.settle();
    assert!(crate::covered_by_dialog(&h.ctx));
}
