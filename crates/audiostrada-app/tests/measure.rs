//! The measuring commands of the real binary: consoles, effects, instruments and the plugin
//! built with the tests, fingerprinted then compared on their pages.

use std::path::{Path, PathBuf};
use std::process::Command;

use audiostrada_media::{AudioData, write_wav};

/// A folder of its own, which is also the user's home for the program.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = audiostrada_core::scratch::dir(&format!("measure-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("clap")).expect("a temporary folder");
        Self(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().expect("a plain name").to_owned()
    }

    fn write(&self, name: &str, text: &str) -> String {
        std::fs::write(self.0.join(name), text).expect("written");
        self.path(name)
    }

    /// Runs the program: whether it succeeded, and all it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let output = Command::new(Path::new(env!("CARGO_BIN_EXE_audiostrada")))
            .args(args)
            .current_dir(&self.0)
            .env("AUDIOSTRADA_LOG", "warn")
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("CLAP_PATH", self.0.join("clap"))
            .env_remove("VST_PATH")
            .env_remove("LV2_PATH")
            .output()
            .expect("the program runs");
        let said = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        (output.status.success(), said)
    }

    fn done(&self, args: &[&str]) -> String {
        let (ok, said) = self.run(args);
        assert!(ok, "{args:?}: {said}");
        said
    }

    fn refused(&self, args: &[&str], why: &str) {
        let (ok, said) = self.run(args);
        assert!(!ok && said.contains(why), "{args:?}: {said}");
    }

    fn json(&self, name: &str) -> serde_json::Value {
        let text = std::fs::read_to_string(self.0.join(name)).expect(name);
        serde_json::from_str(&text).expect(name)
    }
}

fn hit(home: &Home, name: &str, hz: f32) {
    let samples: Vec<f32> = (0..24_000)
        .map(|i| (i as f32 * hz * 0.000_130_9).sin() * 0.5 * (-(i as f32) / 4000.0).exp())
        .collect();
    write_wav(&home.0.join(name), &AudioData::new(vec![samples], 48_000)).expect("written");
}

#[test]
fn consoles_and_effects_are_fingerprinted_and_compared() {
    let home = Home::new("consoles");
    let model = audiostrada_dsp::console::MODELS[0];
    let said = home.done(&[
        "measure",
        "--console",
        model,
        "--amount",
        "80",
        "--bus",
        "--noise",
        "--out",
        "one.json",
    ]);
    assert!(said.contains("80% bus"), "{said}");
    let file = home.write(
        "references.toml",
        &format!(
            "[[reference]]\nname = \"Desk, a little\"\nconsole = \"{model}\"\namount = 20\n\
             [[reference]]\nname = \"Drive\"\neffect = \"drive\"\ninput_db = 6\nparams = {{ mix = 50 }}\n"
        ),
    );
    let said = home.done(&["measure", &file, "--out", "prints"]);
    assert!(said.contains("THD 100 Hz"), "{said}");
    assert_eq!(
        home.json("prints/desk-a-little.json")["name"],
        "Desk, a little"
    );
    let thd = |name: &str| home.json(name)["tones"][0]["thd_db"].as_f64();
    assert!(thd("prints/drive.json").is_some() && thd("one.json").is_some());
    home.done(&[
        "measure-report",
        "prints",
        "one.json",
        "--output",
        "page.html",
    ]);
    let page = std::fs::read_to_string(home.0.join("page.html")).expect("the page");
    assert!(page.contains("Desk, a little") && page.contains("<polyline"));

    home.refused(&["measure", "--console", "No such desk"], "no console");
    let wrong = home.write(
        "wrong.toml",
        "[[reference]]\nname = \"A\"\neffect = \"none\"\n\
         [[reference]]\nname = \"B\"\neffect = \"drive\"\nparams = { wobble = 1 }\n\
         [[reference]]\nname = \"C\"\n\
         [[reference]]\nname = \"D\"\nplugin = \"none\"\n",
    );
    home.refused(
        &["measure", &wrong, "--out", "prints"],
        "4 reference(s) not measured",
    );
    home.refused(
        &["measure-report", &wrong, "--output", "page.html"],
        "not a fingerprint",
    );
}

#[test]
fn dynamics_are_measured_as_set() {
    let home = Home::new("dynamics");
    let file = home.write(
        "references.toml",
        "[[reference]]\nname = \"Squeeze\"\neffect = \"compressor\"\n\
         params = { threshold = -30, ratio = 4 }\n\
         [[reference]]\nname = \"Curve\"\neffect = \"eq\"\neq = true\n\
         [[reference]]\nname = \"Tape\"\neffect = \"delay\"\necho = true\nparams = { mix = 100 }\n",
    );
    let said = home.done(&["measure-dynamics", &file, "--out", "prints"]);
    assert!(said.contains("repeats"), "{said}");
    let squeeze = home.json("prints/squeeze.json");
    assert_eq!(squeeze["settings"][0][0], "Ratio");
    assert!(squeeze["steps"].as_array().is_some_and(|s| !s.is_empty()));
    let curve = home.json("prints/curve.json");
    assert!(
        curve["steps"].as_array().is_some_and(Vec::is_empty),
        "its curve only"
    );
    assert!(home.json("prints/tape.json")["repeats"].is_array());
    let wrong = home.write(
        "wrong.toml",
        "[[reference]]\nname = \"A\"\neffect = \"eq\"\nparams = { wobble = 1 }\n",
    );
    home.refused(&["measure-dynamics", &wrong], "no parameter 'wobble'");
}

#[test]
fn factory_presets_are_dumped_and_measured_on_their_sounds() {
    let home = Home::new("presets");
    let dump = home.done(&["measure-presets", "--dump", "gate"]);
    let presets: serde_json::Value = serde_json::from_str(&dump).expect("a presets file");
    assert!(presets["gate"].as_array().is_some_and(|p| p.len() > 1));
    let file = home.write("presets.json", &dump);

    std::fs::create_dir(home.0.join("audio")).unwrap();
    for (name, hz) in [
        ("mix", 440.0),
        ("kick", 60.0),
        ("snare", 200.0),
        ("vocal", 300.0),
    ] {
        hit(&home, &format!("audio/{name}.wav"), hz);
    }
    let said = home.done(&[
        "measure-presets",
        "--audio",
        "audio",
        "gate",
        "--presets",
        &file,
        "--write",
        "heard",
    ]);
    for preset in presets["gate"].as_array().unwrap() {
        let name = preset[0].as_str().unwrap();
        let start: String = name.chars().take(20).collect();
        assert!(said.contains(&start), "{name}: {said}");
    }
    assert!(
        std::fs::read_dir(home.0.join("heard/gate"))
            .unwrap()
            .count()
            > 1
    );
    let said = home.done(&[
        "measure-presets",
        "--audio",
        "audio",
        "compressor",
        "--set",
        "ratio=8",
        "--source",
        "kick",
    ]);
    assert!(said.contains("(given settings)"), "{said}");
    // Pads and keys are played by the synth when no recording is given.
    home.done(&[
        "measure-presets",
        "--audio",
        "audio",
        "gate",
        "--set",
        "range=-20",
        "--source",
        "pad",
    ]);
    home.done(&[
        "measure-presets",
        "--audio",
        "audio",
        "gate",
        "--set",
        "range=-20",
        "--source",
        "keys",
    ]);

    home.refused(
        &[
            "measure-presets",
            "--audio",
            "audio",
            "gate",
            "--set",
            "wobble=1",
        ],
        "which is no parameter",
    );
    home.refused(&["measure-presets", "--audio", "nowhere", "gate"], "no ");
}

#[test]
fn instruments_are_fingerprinted_note_by_note() {
    let home = Home::new("instruments");
    let args = [
        "measure-instrument",
        "synth",
        "--keys",
        "60,72",
        "--velocities",
        "40,110",
        "--hold",
        "0.5",
        "--out",
        "prints",
        "--wav",
        "heard",
    ];
    home.done(&[&args[..], &["--name", "Both sides"]].concat());
    home.done(&[&args[..], &["--name", "Left", "--channel", "left"]].concat());
    let print = home.json("prints/both-sides.json");
    let notes = print["notes"].as_array().expect("notes");
    let read: Vec<_> = notes
        .iter()
        .map(|n| (n["key"].as_u64(), n["velocity"].as_u64()))
        .collect();
    let both = |k, v| (Some(k), Some(v));
    assert_eq!(
        read,
        [both(60, 40), both(60, 110), both(72, 40), both(72, 110)]
    );
    let f0 = notes[0]["f0"].as_f64().unwrap();
    assert!((f0 - 261.6).abs() < 8.0, "middle C, not {f0} Hz");
    for heard in ["both-sides-notes.wav", "both-sides-phrase.wav"] {
        assert!(home.0.join("heard").join(heard).exists(), "{heard}");
    }
    home.done(&[
        "measure-instrument-report",
        "prints",
        "--output",
        "page.html",
    ]);
    let page = std::fs::read_to_string(home.0.join("page.html")).expect("the page");
    assert!(page.contains("Both sides") && page.contains("Left"));

    home.refused(&["measure-instrument", "reverb"], "neither a project nor");
    home.refused(
        &["measure-instrument", "synth", "--set", "wobble=1"],
        "no parameter",
    );
}

/// The plugin folders are looked for under the home given on Linux; elsewhere they are the
/// system's.
#[test]
#[cfg(target_os = "linux")]
fn plugins_are_listed_measured_and_taken_as_references() {
    let home = Home::new("plugins");
    let library =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    std::fs::copy(library, home.0.join("clap/gain.clap")).unwrap();
    std::fs::write(home.0.join("clap/broken.clap"), "nothing").unwrap();
    let said = home.done(&["plugins", "--rescan"]);
    assert!(
        said.contains("Test Gain") && said.contains("1 plugin(s), 1 file(s) failed"),
        "{said}"
    );
    let said = home.done(&["plugin-params", "test", "gain"]);
    assert!(
        said.contains("com.audiostrada.test-gain") && said.contains("Gain"),
        "{said}"
    );
    home.refused(&["plugin-params", "none"], "no plugin 'none'");

    let file = home.write(
        "references.toml",
        "[[reference]]\nname = \"Half\"\nplugin = \"test gain\"\nparams = { Gain = -6 }\n",
    );
    let said = home.done(&["measure", &file, "--out", "prints"]);
    assert!(said.contains("Half: Gain = "), "{said}");
    let gain = home.json("prints/half.json")["tones"][0]["gain_db"]
        .as_f64()
        .unwrap();
    assert!((gain + 6.0).abs() < 0.1, "{gain}");

    hit(&home, "mix.wav", 440.0);
    let folder = home.path("");
    let said = home.done(&[
        "measure-presets",
        "--audio",
        &folder,
        "--plugin",
        "Test Gain",
        "--set",
        "Gain=-6",
        "--write",
        "heard",
    ]);
    assert!(said.contains("Test Gain"), "{said}");
    let heard = audiostrada_media::load(&home.0.join("heard/Test_Gain_mix.wav")).unwrap();
    let peak = heard.channel(0).iter().fold(0f32, |p, s| p.max(s.abs()));
    assert!((0.2..0.26).contains(&peak), "half of 0.5, not {peak}");

    // Set by hand in a project, then by its parameter, then by what the plugin shows for it.
    let project = home.write(
        "song.strada",
        r#"{"project":{"tracks":[{"inserts":[{"effect":"eq"}]}],
            "master":{"inserts":[{"effect":"clap:com.audiostrada.test-gain","state":"AAAAAAAAGMA="}]}}}"#,
    );
    let file = home.write(
        "dynamics.toml",
        &format!(
            "[[reference]]\nname = \"Shown\"\nplugin = \"Test Gain\"\neq = true\nresend = true\nshown = {{ Gain = -12 }}\n\
             [[reference]]\nname = \"Set\"\nplugin = \"Test Gain\"\neq = true\nparams = {{ Gain = -3 }}\n\
             [[reference]]\nname = \"By hand\"\nplugin = \"Test Gain\"\neq = true\nstate = '{project}'\n"
        ),
    );
    home.done(&["measure-dynamics", &file, "--out", "prints"]);
    for (name, want) in [("shown", -12.0), ("set", -3.0), ("by-hand", -6.0)] {
        let print = home.json(&format!("prints/{name}.json"));
        let at = print["response_quiet"][3][1].as_f64().unwrap();
        assert!((at - want).abs() < 0.2, "{name}: {at}");
    }
    let file = home.write(
        "wrong.toml",
        "[[reference]]\nname = \"A\"\nplugin = \"Test Gain\"\nstate = \"nowhere.strada\"\n",
    );
    home.refused(&["measure-dynamics", &file], "nowhere.strada");
}
