//! The preferences: a setting found by its name, a shortcut changed, the MIDI devices chosen.

use eframe::egui::Key;

use crate::keymap::Shortcut;

use super::*;

fn preferences(name: &str) -> Harness {
    let mut h = Harness::new(name);
    h.act(Action::Preferences);
    h.settle();
    h
}

impl Harness {
    /// The control named `text` on the line of `line`.
    fn click_on_line(&mut self, line: &str, text: &str) {
        let y = self.place(line).y;
        let band = Rect::everything_below(y - 12.0).intersect(Rect::everything_above(y + 12.0));
        let at = self
            .find_in(text, band)
            .unwrap_or_else(|| panic!("no {text} by {line}"));
        self.click_at(at.center());
        self.settle();
    }
}

#[test]
fn a_setting_is_found_by_its_name_and_opened() {
    let mut h = preferences("preferences-find");
    h.click("Find a setting");
    h.write("latency");
    h.settle();
    assert!(h.find("Plugins").is_none(), "only the pages holding it");
    h.click("Recording latency offset");
    assert!(h.find("TAKES").is_some(), "its page");
    h.click("latency");
    h.write("buffer");
    h.press(Key::Enter);
    h.settle();
    assert!(h.find("System check").is_some(), "Enter opens the first");
    h.click("buffer");
    h.write("zzzz");
    h.settle();
    assert!(h.find("No setting matches.").is_some());
}

#[test]
fn a_shortcut_is_changed_added_cleared_and_reset() {
    let mut h = preferences("preferences-keys");
    let keys = |h: &Harness, a| {
        h.app
            .prefs
            .keymap
            .shortcuts_for(a)
            .cloned()
            .collect::<Vec<_>>()
    };
    let split = keys(&h, Action::Split);
    let line = Action::Split.label();
    h.app.preferences.open_keyboard();
    h.settle();
    h.click("Search a command");
    h.write(line);
    h.settle();

    h.click_on_line(line, "Change");
    assert!(h.find("Press a key… (Esc cancels)").is_some());
    h.press(Key::Escape);
    assert_eq!(
        keys(&h, Action::Split),
        split,
        "cancelled, it keeps its key"
    );
    let f9 = Shortcut::new(false, false, false, Key::F9);
    h.click_on_line(line, "Change");
    h.press(Key::F9);
    assert_eq!(keys(&h, Action::Split), [f9]);
    let f10 = Shortcut::new(false, true, false, Key::F10);
    h.click_on_line(line, "Add");
    h.holding(egui::Modifiers::SHIFT, |h| h.press(Key::F10));
    assert_eq!(keys(&h, Action::Split).len(), 2);
    assert!(keys(&h, Action::Split).contains(&f10));
    h.click_on_line(line, "Clear");
    assert!(keys(&h, Action::Split).is_empty());
    assert!(h.find("No shortcut").is_some());
    h.click_on_line(line, "Reset");
    assert_eq!(keys(&h, Action::Split), split);

    // A key taken from another command is told.
    h.click_on_line(line, "Add");
    h.holding(egui::Modifiers::COMMAND, |h| h.press(Key::S));
    assert!(h.texts.iter().any(|t| t.0.contains("was used by")));
    assert!(keys(&h, Action::Save).is_empty());
    h.click("Reset all shortcuts");
    assert!(!keys(&h, Action::Save).is_empty());
}

#[test]
fn midi_devices_are_chosen_and_remembered() {
    const NONE: &str = "None";
    let mut h = preferences("preferences-midi");
    let inputs = ["Keyboard", "Surface In", "Clock In"];
    h.app.preferences.plug(&inputs, &["Synth", "Surface In"]);
    h.click("MIDI");
    h.settle();
    h.click_on_line("Receives from", NONE);
    h.click("Surface In");
    h.settle();
    assert_eq!(h.app.prefs.surface.input, "Surface In");
    assert_eq!(
        h.app.prefs.surface.output, "Surface In",
        "its output comes along"
    );
    h.click_on_line("Sends to", "Surface In");
    h.click("Synth");
    assert_eq!(h.app.prefs.surface.output, "Synth");

    h.scroll(h.place("Receives from"), -400.0);
    h.click_on_line("Synth", "Clock");
    assert!(
        h.app.prefs.sync.outputs[0].clock,
        "a machine gets the clock"
    );
    h.click_on_line("Synth", "Timecode");
    h.scroll(h.place("Synth"), -400.0);
    h.click("25");
    assert_eq!(
        h.app.prefs.sync.frames,
        audiostrada_midi::sync::FrameRate::ALL[1].code()
    );
    h.click_on_line("Synth", "Clock");
    h.click_on_line("Synth", "Timecode");
    assert!(
        h.app.prefs.sync.outputs.is_empty(),
        "nothing left to remember"
    );
}

#[test]
fn a_surface_gets_an_extension_unit_and_commands_on_its_buttons() {
    let mut h = preferences("preferences-surface");
    let inputs = ["Keyboard", "Surface In"];
    h.app.preferences.plug(&inputs, &["Surface In"]);
    h.click("MIDI");
    h.settle();
    h.click_on_line("Receives from", "None");
    h.click("Surface In");
    h.settle();
    h.scroll(h.place("Receives from"), -300.0);
    h.click("Add an extension unit");
    h.settle();
    h.click_on_line("Extension 1 receives from", "None");
    h.click("Keyboard");
    h.settle();
    h.click("At the left");
    let unit = h.app.prefs.surface_extensions[0].clone();
    assert_eq!((unit.input.as_str(), unit.left), ("Keyboard", true));
    let names = inputs.map(str::to_owned);
    assert_eq!(
        h.app.prefs.surface_inputs(&names),
        ["Surface In", "Keyboard"],
        "they are no keyboards to play"
    );
    h.click("Remove");
    h.settle();
    assert!(h.app.prefs.surface_extensions.is_empty());

    h.scroll(h.place("Add an extension unit"), -120.0);
    h.click_on_line("F2", Action::ShowMixer.label());
    h.settle();
    h.click("None");
    h.settle();
    assert!(h.app.prefs.surface_keys.iter().all(|k| k.0 != 1));
    h.click_on_line("F2", "None");
    h.settle();
    h.click("Markers");
    h.settle();
    h.click(Action::AddMarker.label());
    h.settle();
    assert_eq!(h.app.prefs.surface_keys[1], (1, Action::AddMarker));
}

#[test]
fn every_control_of_the_midi_preferences_answers_with_devices() {
    let mut h = preferences("preferences-midi-sweep");
    let plug = |h: &mut Harness| {
        h.app.prefs.sync.outputs = vec![crate::sync::SyncOutput {
            port: "Gone".into(),
            timecode: true,
            ..Default::default()
        }];
        h.app
            .preferences
            .plug(&["Keyboard", "Clock In"], &["Synth"]);
    };
    plug(&mut h);
    h.click("MIDI");
    h.settle();
    let from = h.place("INPUTS");
    let area = Rect::from_min_size(from - vec2(20.0, 20.0), vec2(800.0, 600.0));
    let seen = h.try_every_control(area);
    println!("midi: {seen} controls");
    assert!(seen > 20, "{seen}");
}

#[test]
fn a_theme_of_ones_own_starts_from_another_and_stays_readable() {
    use crate::ui_prefs::ThemeChoice;
    let mut h = preferences("preferences-theme");
    h.click("Appearance");
    h.settle();
    h.click("Custom");
    h.settle();
    assert!(h.find("COLORS AND SHAPES").is_some());
    h.click("Studio gray");
    h.settle();
    assert_eq!(h.app.prefs.theme, ThemeChoice::Custom);
    let from = h.app.prefs.custom;
    h.choose(&["Lights", "Ridged"]);
    assert_ne!(h.app.prefs.custom, from);
    // A middling gray can carry no text: it is moved, and told.
    h.app.prefs.custom.background = [128, 128, 128];
    h.settle();
    let told = "The background is kept clearly dark or clearly light, and lightly colored.";
    assert!(h.find(told).is_some());
    h.click("Done");
    h.settle();
    assert!(h.find("COLORS AND SHAPES").is_none());
}

#[test]
fn plugin_folders_are_added_and_removed_and_a_scan_asked_for() {
    let mut h = preferences("preferences-plugins");
    let asked = Rc::new(RefCell::new(Vec::new()));
    h.app.hooks.plugin_scan = {
        let asked = Rc::clone(&asked);
        Box::new(move |dirs, full, _| {
            asked.borrow_mut().push((dirs, full));
            std::thread::spawn(Database::default)
        })
    };
    h.click("Plugins");
    h.settle();
    h.click("Rescan everything");
    h.wait("the scan", |h| h.app.plugin_scan.is_none());
    let dir = h.dir.join("my plugins");
    crate::dialogs::tests::will_answer(dir.clone());
    h.scroll(h.place("Scan for new plugins"), -2000.0);
    h.settle();
    h.click("Add folder…");
    h.wait("the second scan", |h| h.app.plugin_scan.is_none());
    assert_eq!(h.app.prefs.plugin_dirs, std::slice::from_ref(&dir));
    assert_eq!(*asked.borrow(), [(vec![], true), (vec![dir], false)]);
    h.click("Remove");
    h.settle();
    assert!(h.app.prefs.plugin_dirs.is_empty());
    h.scroll(h.place("Add folder…"), 4000.0);
    h.settle();
    h.click("Disable third-party plugins (CLAP, VST3, VST2, LV2, AU)");
    h.settle();
    assert!(h.app.prefs.disable_plugins);
    assert!(h.find("Restart AudioStrada to apply.").is_some());
}

#[test]
fn the_sandbox_turned_on_leaves_the_plugins_of_the_other_tests_alone() {
    let mut h = preferences("preferences-sandbox");
    h.app.prefs.plugin_sandbox = false;
    h.click("Plugins");
    h.settle();
    h.click("Run each plugin in its own process (sandbox)");
    h.settle();
    assert!(h.app.prefs.plugin_sandbox);
    assert_eq!(audiostrada_plugins::sandbox_host(), None);
}

#[test]
fn an_external_device_is_followed_until_told_otherwise() {
    let mut h = preferences("preferences-leader");
    h.app.preferences.plug(&["Clock In"], &[]);
    h.app.prefs.link.on = true;
    h.click("MIDI");
    h.settle();
    h.scroll(h.place("Receives from"), -4000.0);
    h.settle();
    let title = h.place("FOLLOW AN EXTERNAL DEVICE");
    let choice = |h: &Harness, text: &str| {
        let below = Rect::everything_below(title.y);
        h.find_in(text, below).unwrap().center()
    };
    let at = choice(&h, "None");
    h.click_at(at);
    h.click("Clock In");
    h.settle();
    let sync = h.app.prefs.sync.clone();
    assert_eq!(sync.leader.as_deref(), Some("Clock In"));
    assert!(
        sync.following && !h.app.prefs.link.on,
        "one leader at a time"
    );
    let at = choice(&h, "Timecode");
    h.click_at(at);
    assert!(h.app.prefs.sync.leader_timecode);
    let at = choice(&h, "Follow");
    h.click_at(at);
    assert!(!h.app.prefs.sync.following);
    let at = choice(&h, "Clock In");
    h.click_at(at);
    h.click("None");
    assert_eq!(h.app.prefs.sync.leader, None);
}

#[test]
fn the_language_the_scale_and_the_theme_are_chosen_on_the_first_page() {
    let mut h = preferences("preferences-general");
    h.click("Light");
    assert_eq!(h.app.prefs.theme, crate::ui_prefs::ThemeChoice::Light);
    h.settle();
    h.click_on_line("Master", "At the right");
    assert!(!h.app.prefs.master_left);
    let slider = h.place("Interface scale") + vec2(330.0, 0.0);
    h.drag(slider, slider + vec2(40.0, 0.0));
    h.settle();
    let before = h.app.prefs.scale;
    h.click("Cancel");
    assert_eq!(h.app.prefs.scale, before);
    h.drag(slider, slider + vec2(40.0, 0.0));
    h.settle();
    h.click("Apply");
    assert_ne!(h.app.prefs.scale, before);
}

#[test]
fn a_scan_tells_what_is_new_and_what_cannot_be_loaded() {
    use audiostrada_plugins::{Format, PluginDescriptor};
    let mut h = preferences("preferences-scan");
    let descriptor = |name: &str| PluginDescriptor {
        format: Format::Clap,
        id: name.to_lowercase(),
        name: name.to_owned(),
        vendor: "Someone".to_owned(),
        version: "1.0".to_owned(),
        path: PathBuf::new(),
        instrument: false,
        tags: Vec::new(),
    };
    let mut known = Database::default();
    let file = |name: &str| h.dir.join(name);
    known.record(Format::Clap, file("a.clap"), Ok(vec![descriptor("Old")]));
    let mut found = known.clone();
    found.record(
        Format::Clap,
        file("b.clap"),
        Ok(["One", "Two"].map(descriptor).to_vec()),
    );
    found.record(Format::Clap, file("c.clap"), Err("it crashed".into()));
    h.app.doc.borrow_mut().set_plugins(known);
    h.app.hooks.plugin_scan = Box::new(move |_, _, _| {
        let found = found.clone();
        std::thread::spawn(move || found)
    });
    h.click("Plugins");
    h.settle();
    h.click("Scan for new plugins");
    h.wait("the scan", |h| h.app.plugin_scan.is_none());
    h.settle();
    assert!(h.find("1 file(s) could not be loaded").is_some());
    let shown = |h: &Harness, text: &str| h.texts.iter().any(|t| t.0.contains(text));
    assert!(shown(&h, "c.clap: it crashed"));
    let doc = h.app.doc.borrow();
    assert_eq!(doc.player().plugins().plugins().count(), 3);
}
