//! What goes through the web: reports, updates, and the captures of TONE3000, the web being
//! what the test says it answers.

use crate::test_net::{INSTALL, answer, asked};
use crate::updates::Install;

use super::*;

impl Harness {
    /// Types `text` in the field at the right of `label`.
    fn fill(&mut self, label: &str, text: &str) {
        let label = self.find(label).expect("the field's label");
        self.click_at(Pos2::new(label.left() + 260.0, label.center().y));
        self.write(text);
    }
}

#[test]
fn a_report_is_sent_as_it_was_written() {
    let mut h = Harness::new("feedback");
    h.act(Action::ReportIssue);
    h.click("An idea");
    h.fill("Title", "Louder");
    h.click("Send the message");
    assert!(h.find("Sent. Thank you!").is_none(), "not without details");
    h.fill("Details", "One more notch");
    h.fill("Your email", "ada@example.org");
    let to = audiostrada_license::link("report/feedback");
    answer(&to, 500, "");
    h.click("Send the message");
    let refused = "Not sent: the server answered 500 Internal Server Error";
    h.wait("the refusal", |h| h.find(refused).is_some());
    answer(&to, 200, "");
    h.click("Send the message");
    h.wait("the thanks", |h| h.find("Sent. Thank you!").is_some());
    let (_, sent) = asked(&to).pop().unwrap();
    let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(sent["kind"], "idea");
    assert_eq!(
        (&sent["title"], &sent["text"]),
        (&"Louder".into(), &"One more notch".into())
    );
    assert_eq!(sent["email"], "ada@example.org");
    assert!(sent["details"].as_str().unwrap().contains("System: "));
}

#[test]
fn an_update_is_downloaded_checked_and_refused_when_altered() {
    INSTALL.set(Some(Install::AppImage));
    let mut h = Harness::new("update");
    let link = audiostrada_license::link;
    h.app.updates.found = Some(crate::updates::Release {
        version: "99.1.0".into(),
        date: "2099-01-01".into(),
        url: link("download"),
    });
    h.app.update_window.open();
    h.settle();
    assert!(h.find("Version 99.1.0 available").is_some());

    answer(
        &link("get/checksums"),
        200,
        "00  AudioStrada-99.1.0.AppImage\n",
    );
    answer(&link("get/appimage"), 200, "the new version");
    h.click("Download and install");
    let refused = "The download does not match the release: it was not kept";
    h.wait("the refusal", |h| h.find(refused).is_some());

    let sum =
        audiostrada_license::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(b"the new version"));
    let sums = format!("{sum}  AudioStrada-99.1.0.AppImage\n");
    answer(&link("get/checksums"), 200, sums);
    h.click("Try again");
    h.wait("the download", |h| {
        h.find("Downloaded and checked.").is_some()
    });
    let kept = audiostrada_core::scratch::dir("update").join("AudioStrada-99.1.0.AppImage");
    assert_eq!(std::fs::read(kept).unwrap(), b"the new version");
    // The tests run from no AppImage: nothing to replace.
    h.click("Update and restart");
    assert!(
        h.find("AudioStrada does not run from an AppImage")
            .is_some()
    );

    // The packages are updated by the system.
    for (install, text) in [
        (Install::Deb(true), "sudo apt update && sudo apt upgrade"),
        (Install::Rpm(true), "sudo dnf upgrade --refresh audiostrada"),
        (Install::Deb(false), "Download"),
        (Install::Other, "Open the download page"),
        (Install::Windows, "Download in the browser"),
        (Install::MacOs, "Download in the browser"),
    ] {
        INSTALL.set(Some(install));
        h.app.update_window = Default::default();
        h.app.update_window.open();
        h.settle();
        assert!(h.find(text).is_some(), "{install:?}");
    }
    INSTALL.set(None);
}

#[test]
fn new_versions_are_looked_for_once_agreed_and_on_demand() {
    INSTALL.set(Some(Install::AppImage));
    let mut h = Harness::new("update-check");
    h.app.prefs.check_updates = None;
    h.settle();
    let latest = audiostrada_license::link("releases/latest.json");
    let release = |version: &str| {
        let page = audiostrada_license::link("download");
        format!(r#"{{"version": "{version}", "date": "2099-01-01", "url": "{page}"}}"#)
    };
    answer(&latest, 200, release("99.2.0"));
    assert!(asked(&latest).is_empty(), "not before the user agrees");
    h.click("Check once a day");
    assert_eq!(h.app.prefs.check_updates, Some(true));
    h.wait("the check", |h| h.app.updates.found.is_some());
    assert!(
        h.find("Download and install").is_none(),
        "told in the menu bar only"
    );
    h.act(Action::CheckUpdates);
    h.wait("the window", |h| h.find("Download and install").is_some());
    h.press(egui::Key::Escape);
    h.app.update_window = Default::default();

    let told = |h: &Harness, text: &str| h.texts.iter().any(|t| t.0.contains(text));
    answer(&latest, 200, release("0.0.1"));
    h.act(Action::CheckUpdates);
    h.wait("the news", |h| told(h, "is up to date"));
    // A page elsewhere than on the site is not believed.
    let elsewhere = release("99.3.0").replace("https://", "https://not-");
    answer(&latest, 200, elsewhere);
    h.act(Action::CheckUpdates);
    h.wait("the failure", |h| told(h, "Could not check for updates"));
    INSTALL.set(None);
}

/// A NAM capture the rig can play.
pub const CAPTURE: &str = r#"{"version": "0.5.4", "architecture": "WaveNet",
    "config": {"layers": [{"input_size": 1, "condition_size": 1, "channels": 1,
    "head_size": 1, "kernel_size": 1, "dilations": [1], "activation": "ReLU",
    "gated": false, "head_bias": false}], "head": null, "head_scale": 1.0},
    "weights": [1.0, 2.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0]}"#;

#[test]
fn captures_are_browsed_downloaded_and_loaded_where_they_belong() {
    const API: &str = "https://www.tone3000.com/api/v1/";
    let _alone = crate::test_net::alone();
    crate::tone3000::sign_out();
    let mut h = Harness::new("captures");
    let mut rig = None;
    let track = {
        let mut doc = h.app.doc.borrow_mut();
        let mut track = None;
        doc.history_mut().edit("Guitar", |p| {
            let t = p.add_track("Guitar");
            rig = routing::add_insert(p, Channel::Track(t), "amp_rig", Default::default());
            track = Some(t);
        });
        track.unwrap()
    };
    let (channel, rig) = (Channel::Track(track), rig.unwrap());
    h.settle();
    h.app.views.borrow_mut().mixer.show_editor(channel, rig);
    h.settle();
    h.click("Browse TONE3000…");
    h.settle();

    answer(
        &format!("{API}oauth/token"),
        200,
        r#"{"access_token": "one"}"#,
    );
    let tone = |id: i64, title: &str, gear: &str, format: &str| {
        format!(
            r#"{{"id": {id}, "title": "{title}", "gear": "{gear}", "format": "{format}",
                "license": "cc-by", "models_count": {id}, "downloads_count": 12000,
                "user": {{"username": "jo"}}}}"#
        )
    };
    let page = |tones: &[String]| format!(r#"{{"data": [{}]}}"#, tones.join(","));
    let trending = format!("{API}tones/trending?gear=");
    answer(&trending, 200, page(&[]));
    answer(
        &format!("{trending}amp"),
        200,
        page(&[tone(1, "Twin", "amp", "nam")]),
    );
    let rigs = page(&[tone(2, "Plexi rig", "amp-cab", "nam")]);
    answer(&format!("{trending}amp-cab"), 200, rigs);
    let pedals = page(&[
        tone(3, "Fuzz", "pedal", "nam"),
        tone(4, "Screamer", "pedal", "nam"),
    ]);
    answer(&format!("{trending}pedal"), 200, pedals);
    answer(
        &format!("{trending}cab"),
        200,
        page(&[tone(5, "Room", "cab", "ir")]),
    );
    answer(&format!("{API}user"), 200, r#"{"display_name": "Ada"}"#);
    for id in 1..=5 {
        let ext = if id == 5 { "wav" } else { "nam" };
        let models = format!(
            r#"{{"data": [{{"id": {id}, "name": "one",
                "model_url": "https://captures.example.org/{id}.{ext}"}}]}}"#
        );
        answer(&format!("{API}models?tone_id={id}"), 200, models);
        answer(&format!("https://captures.example.org/{id}."), 200, CAPTURE);
    }
    let wav = h.dir.join("room.wav");
    write_wav(
        &wav,
        &AudioData::new(vec![vec![1.0, 0.5, 0.25, 0.0]], 48_000),
    )
    .unwrap();
    let impulse = std::fs::read(wav).unwrap();
    answer("https://captures.example.org/5.", 200, impulse);

    // Signing in goes through the browser, which comes back to AudioStrada.
    h.click("Sign in to TONE3000…");
    h.wait("the browser", |h| {
        h.find("TONE3000: finish in your browser…").is_some()
    });
    let opened = h.opened.clone().expect("the browser is asked for");
    let state = opened.split("&state=").nth(1).unwrap().to_owned();
    {
        use std::io::{Read, Write};
        let mut page = std::net::TcpStream::connect("127.0.0.1:47803").unwrap();
        write!(page, "GET /callback?code=1&state={state} HTTP/1.1\r\n\r\n").unwrap();
        let _ = page.read_to_string(&mut String::new());
    }
    h.wait("both gears of amps", |h| {
        h.find("Twin").is_some() && h.find("Plexi rig").is_some()
    });
    h.wait("the user", |h| h.find("Ada").is_some());

    let files = |h: &Harness| {
        let project = h.project();
        let insert = routing::find_insert(&project, channel, rig).unwrap();
        (insert.files.clone(), insert.params.clone())
    };
    h.click("Twin");
    h.wait("the amp", |h| files(h).0.contains_key("amp"));
    assert_eq!(files(&h).1.get("amp"), Some(&0.0), "the capture plays");
    h.click("Effects");
    h.wait("the pedals", |h| h.find("Fuzz").is_some());
    h.click("Filter this list by name or creator…");
    h.write("fuz");
    assert!(h.find("Screamer").is_none() && h.find("Fuzz").is_some());
    h.click("Fuzz");
    h.wait("the pedal", |h| {
        files(h).0.keys().any(|k| k.starts_with("pedal"))
    });
    h.click("fuz");
    h.holding(egui::Modifiers::COMMAND, |h| h.press(egui::Key::A));
    h.press(egui::Key::Backspace);
    h.click("Cabs");
    h.wait("the cabinets", |h| h.find("Room").is_some());
    h.click("Room");
    h.wait("the cabinet", |h| files(h).0.contains_key("ir"));

    h.click("My favorites");
    h.wait("an answer", |h| {
        h.texts
            .iter()
            // The system tells why in its own language.
            .any(|t| t.0.contains("127.0.0.1") || t.0.contains("proxy") || t.0.contains("os error"))
    });
    h.click("Sign out");
    assert!(h.find("Sign in to TONE3000…").is_some());
    crate::tone3000::sign_out();
}

#[test]
fn an_assistant_is_given_audiostrada_and_loses_it_from_its_window() {
    let mut h = Harness::new("assistants-window");
    let cursor = crate::config_dir().unwrap().join(".cursor/mcp.json");
    std::fs::create_dir_all(cursor.parent().unwrap()).unwrap();
    let served = || std::fs::read_to_string(&cursor).unwrap_or_default();
    h.act(Action::Assistants);
    // It grows for some frames, more of them when the path of this executable is long.
    h.wait("the window at its size", |h| h.find("Done").is_some());
    h.settle();
    let beside = |h: &Harness, text: &str| {
        let line = h.find("Cursor").expect("listed");
        let line = Rect::from_x_y_ranges(0.0..=f32::INFINITY, line.y_range().expand(6.0));
        h.find_in(text, line).map(|r| r.center())
    };
    assert!(beside(&h, "● Not added").is_some());
    h.click_at(beside(&h, "Add").unwrap());
    h.settle();
    h.place("Added to Cursor: restart it to load AudioStrada.");
    assert!(served().contains("--connect"), "{}", served());
    // Files changed under the window are read again on demand.
    let other = served().replace("--connect", "--elsewhere");
    std::fs::write(&cursor, other).unwrap();
    h.click("Check again");
    h.settle();
    assert!(beside(&h, "● Added for another port: update it").is_some());
    h.click_at(beside(&h, "Update").unwrap());
    h.settle();
    assert!(beside(&h, "● Added").is_some());
    h.click_at(beside(&h, "Remove").unwrap());
    h.settle();
    assert!(h.find("Removed from Cursor.").is_some());
    assert!(!served().contains("--connect"));
    std::fs::write(&cursor, "not json").unwrap();
    h.click("Check again");
    h.settle();
    assert!(beside(&h, "● Its settings cannot be read").is_some());
    std::fs::remove_dir_all(cursor.parent().unwrap()).unwrap();
}
