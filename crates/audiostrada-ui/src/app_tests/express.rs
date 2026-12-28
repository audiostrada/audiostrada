//! Express Mix as it is used: a band checked, grouped, adjusted track by track and applied.

use super::*;

/// A band whose tracks all hold the song's tone, in its Express Mix window, measured.
fn band(name: &str) -> (Harness, Vec<audiostrada_core::TrackId>) {
    const NAMES: [&str; 6] = ["Kick", "Snare", "Vocals", "Guitar L", "Guitar R", "Thing"];
    let mut h = Harness::with_song(name);
    h.wait("the tone", |h| {
        h.project().tracks.iter().any(|t| t.name == "tone")
    });
    let tone = named(&h.app.doc.borrow(), &["tone"])[0];
    h.app.doc.borrow_mut().history_mut().edit("Band", |p| {
        for name in NAMES {
            let track = audiostrada_core::edit::duplicate_track(p, tone).unwrap();
            p.track_mut(track).unwrap().name = name.to_owned();
        }
    });
    let tracks = named(&h.app.doc.borrow(), &NAMES);
    h.app.doc.borrow_mut().set_track_selection(tracks.clone());
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    assert!(h.app.prepare.ready(), "the tracks are measured");
    h.settle();
    (h, tracks)
}

#[test]
fn a_band_is_checked_grouped_and_applied() {
    let (mut h, tracks) = band("express-band");
    assert!(h.find("Check the tracks").is_some());
    let warning = "1 tracks without an instrument will be prepared as something else";
    assert!(h.find(warning).is_some());
    h.choose(&["Choose the instrument", "A cajón"]);
    assert!(h.find("Every instrument is known.").is_some());
    let row = h.find("Thing").unwrap();
    let letter = |h: &Harness, l: &str| {
        let line = Rect::everything_right_of(row.right()).intersect(Rect::from_x_y_ranges(
            0.0..=f32::INFINITY,
            row.y_range().expand(4.0),
        ));
        h.find_in(l, line).unwrap().center()
    };
    h.click_at(letter(&h, "M"));
    assert!(h.project().track(tracks[5]).unwrap().mute);
    h.click_at(letter(&h, "M"));
    h.click_at(letter(&h, "S"));
    assert!(h.project().track(tracks[5]).unwrap().solo);
    h.click_at(letter(&h, "S"));
    h.click("Group into buses");
    h.click("Continue");

    // The list of tracks, under their buses.
    h.click("Tracks");
    h.settle();
    assert!(h.find("6 of 6 included").is_some());
    h.click("Snare");
    assert!(h.find("Include this track").is_some());
    let include = h.find("Include this track").unwrap();
    h.click_at(include.right_center() + vec2(22.0, 0.0));
    assert!(h.find("5 of 6 included").is_some());
    h.click("Before");
    assert!(h.project().track(tracks[2]).unwrap().prepared.is_none());
    h.click("After");
    h.settle();
    assert!(h.project().track(tracks[2]).unwrap().prepared.is_some());

    h.click("Apply to 5 tracks");
    h.settle();
    let project = h.project();
    assert_eq!(h.last_step().as_deref(), Some("Express Mix"));
    assert!(
        project.track(tracks[1]).unwrap().prepared.is_none(),
        "left out"
    );
    let (left, right) = (
        project.track(tracks[3]).unwrap(),
        project.track(tracks[4]).unwrap(),
    );
    assert!(left.prepared.is_some() && left.parent.is_some());
    assert_eq!(left.parent, right.parent, "the guitars share a bus");

    // Opened again it goes straight to the mix, the instruments being known.
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    h.settle();
    assert!(h.find("Check the tracks").is_none() && h.find("Tracks").is_some());
    h.click("Cancel");
    assert_eq!(h.project(), project);
}

/// The band in its list of tracks, grouped: drums (kick, snare) and guitars (left, right).
fn grouped_band(name: &str) -> (Harness, Vec<audiostrada_core::TrackId>) {
    let (mut h, tracks) = band(name);
    if h.find("The tracks stay where they are.").is_some() {
        h.click("Group into buses");
    }
    h.click("Continue");
    h.click("Tracks");
    wait_prepared(&mut h);
    h.settle();
    assert!(h.find("2 bus(es): Drums, Guitars").is_some());
    (h, tracks)
}

/// The place of a track or a bus in the list.
fn listed(h: &Harness, name: &str) -> Pos2 {
    let top = h.find("6 of 6 included").unwrap();
    let list = Rect::from_x_y_ranges(0.0..=top.right() + 8.0, top.bottom()..=f32::INFINITY);
    h.find_in(name, list).expect(name).center()
}

/// The names of a bus's tracks, in the project's order.
fn held(h: &Harness, bus: &str) -> Vec<String> {
    let project = h.project();
    let within = |t: &audiostrada_core::Track| {
        let parent = t.parent.and_then(|id| project.track(id));
        parent.is_some_and(|b| b.name == bus)
    };
    let tracks = project.tracks.iter().filter(|t| within(t));
    tracks.map(|t| t.name.clone()).collect()
}

#[test]
fn tracks_are_dragged_from_a_bus_to_another_and_applied() {
    let (mut h, tracks) = grouped_band("express-drag");
    assert_eq!(held(&h, "Drums"), ["Kick", "Snare"]);

    // Above the snare, then above the kick, in the same bus.
    h.drag(listed(&h, "Guitar R"), listed(&h, "Snare"));
    wait_prepared(&mut h);
    h.settle();
    assert_eq!(held(&h, "Drums"), ["Kick", "Guitar R", "Snare"]);
    assert_eq!(held(&h, "Guitars"), ["Guitar L"], "kept with one track");
    h.drag(listed(&h, "Snare"), listed(&h, "Kick"));
    wait_prepared(&mut h);
    h.settle();
    assert_eq!(held(&h, "Drums"), ["Snare", "Kick", "Guitar R"]);

    // A track alone, on the bottom of a bus's name: first in it.
    h.drag(listed(&h, "Vocals"), listed(&h, "Guitars") + vec2(0.0, 6.0));
    wait_prepared(&mut h);
    h.settle();
    assert_eq!(held(&h, "Guitars"), ["Vocals", "Guitar L"]);

    let label = format!("Apply to {} tracks", tracks.len());
    h.click(&label);
    h.settle();
    assert_eq!(h.last_step().as_deref(), Some("Express Mix"));
    assert_eq!(held(&h, "Drums"), ["Snare", "Kick", "Guitar R"]);
    assert_eq!(held(&h, "Guitars"), ["Vocals", "Guitar L"]);
    let project = h.project();
    let bus = project.tracks.iter().find(|t| t.name == "Guitars").unwrap();
    assert_eq!(
        bus.prepared.as_ref().unwrap().instrument,
        "electric_guitar",
        "prepared as guitars, whatever its first track"
    );
}

#[test]
fn a_bus_emptied_by_hand_takes_tracks_again() {
    let (mut h, tracks) = grouped_band("express-drag-out");
    let before = h.project();
    for name in ["Guitar L", "Guitar R"] {
        h.drag(listed(&h, name), listed(&h, "Thing"));
        wait_prepared(&mut h);
        h.settle();
    }
    assert!(h.find("1 bus(es): Drums").is_some());
    assert!(h.find("Empty: drop a track here").is_some());
    let project = h.project();
    assert!(project.tracks.iter().all(|t| t.name != "Guitars"));
    assert_eq!(project.track(tracks[3]).unwrap().parent, None);

    h.drag(
        listed(&h, "Guitar R"),
        listed(&h, "Guitars") + vec2(0.0, 6.0),
    );
    wait_prepared(&mut h);
    h.settle();
    assert_eq!(held(&h, "Guitars"), ["Guitar R"]);
    h.drag(listed(&h, "Guitar L"), listed(&h, "Guitar R"));
    wait_prepared(&mut h);
    h.settle();
    assert_eq!(held(&h, "Guitars").len(), 2);

    // Dropped outside the list, nothing moves.
    let there = h.project();
    h.drag(listed(&h, "Kick"), h.place("Cancel"));
    h.settle();
    assert_eq!(held(&h, "Drums"), ["Kick", "Snare"]);
    assert_eq!(h.project().tracks.len(), there.tracks.len());
    assert_eq!(there.tracks.len(), before.tracks.len());
    h.click("Cancel");
    assert!(held(&h, "Drums").is_empty(), "as it was");
}

/// The band's tracks out of the buses and its buses, in the project's order.
fn on_top(h: &Harness, tracks: &[audiostrada_core::TrackId]) -> Vec<String> {
    let project = h.project();
    let ours = |t: &audiostrada_core::Track| {
        let holds = |id: &audiostrada_core::TrackId| {
            project.track(*id).is_some_and(|c| c.parent == Some(t.id))
        };
        t.parent.is_none() && (tracks.contains(&t.id) || tracks.iter().any(holds))
    };
    let top = project.tracks.iter().filter(|t| ours(t));
    top.map(|t| t.name.clone()).collect()
}

#[test]
fn tracks_out_of_the_buses_and_buses_are_dragged_into_any_order() {
    let (mut h, tracks) = grouped_band("express-drag-top");
    let before = h.project();
    assert_eq!(on_top(&h, &tracks), ["Thing", "Drums", "Guitars", "Vocals"]);
    let go = |h: &mut Harness, from: &str, to: &str, down: f32| {
        h.drag(listed(h, from), listed(h, to) + vec2(0.0, down));
        wait_prepared(h);
        h.settle();
    };
    // Under the vocals, then between the two buses: on the top of the second one's name.
    go(&mut h, "Thing", "Vocals", 24.0);
    assert_eq!(on_top(&h, &tracks), ["Drums", "Guitars", "Vocals", "Thing"]);
    go(&mut h, "Thing", "Guitars", -6.0);
    assert_eq!(on_top(&h, &tracks), ["Drums", "Thing", "Guitars", "Vocals"]);
    // A track taken out of its bus, right there.
    go(&mut h, "Kick", "Thing", 0.0);
    assert_eq!(
        on_top(&h, &tracks),
        ["Drums", "Kick", "Thing", "Guitars", "Vocals"]
    );
    assert_eq!(held(&h, "Drums"), ["Snare"]);
    // A bus, with its tracks, above a track.
    go(&mut h, "Guitars", "Kick", 0.0);
    let last = ["Drums", "Guitars", "Kick", "Thing", "Vocals"];
    assert_eq!(on_top(&h, &tracks), last);

    h.click("Apply to 6 tracks");
    h.settle();
    assert_eq!(on_top(&h, &tracks), last);
    h.app.doc.borrow_mut().history_mut().undo();
    let order = |p: &audiostrada_core::Project| -> Vec<_> {
        let ours = p.tracks.iter().filter(|t| tracks.contains(&t.id));
        ours.map(|t| t.name.clone()).collect()
    };
    let names = order(&h.project());
    assert_eq!(
        names,
        ["Thing", "Guitar R", "Guitar L", "Vocals", "Snare", "Kick"]
    );
    assert_ne!(names, order(&before), "the preview had its own order");
}

#[test]
fn a_bus_proposed_is_renamed_in_the_list() {
    let (mut h, tracks) = grouped_band("express-rename");
    let bus = |h: &Harness| {
        let project = h.project();
        let parent = project.track(tracks[0]).unwrap().parent.unwrap();
        project.track(parent).unwrap().name.clone()
    };
    h.double_click_at(listed(&h, "Drums"));
    h.settle();
    h.write("Batterie live");
    h.press(egui::Key::Enter);
    h.settle();
    assert_eq!(bus(&h), "Batterie live");
    assert!(h.find("2 bus(es): Batterie live, Guitars").is_some());

    // Escape keeps the name, nothing typed gives the family's back.
    h.double_click_at(listed(&h, "Guitars"));
    h.settle();
    h.write("No");
    h.press(egui::Key::Escape);
    h.settle();
    assert!(h.find("2 bus(es): Batterie live, Guitars").is_some());
    h.double_click_at(listed(&h, "Batterie live"));
    h.settle();
    h.write(" ");
    h.press(egui::Key::Enter);
    h.settle();
    assert_eq!(bus(&h), "Drums");
    h.double_click_at(listed(&h, "Drums"));
    h.settle();
    h.write("Batterie live");
    h.press(egui::Key::Enter);
    h.settle();

    h.click("Apply to 6 tracks");
    h.settle();
    assert_eq!(bus(&h), "Batterie live");
}

#[test]
fn every_control_of_the_check_of_the_tracks_answers() {
    let (mut h, _) = band("express-check-sweep");
    let area = Rect::from_two_pos(h.place("Check the tracks"), h.place("Continue"));
    let seen = h.try_every_control(area.expand(20.0));
    println!("check: {seen} controls");
    assert!(seen > 30, "{seen}");
}

#[test]
fn every_control_of_the_list_of_tracks_answers() {
    let (mut h, _) = band("express-tracks-sweep");
    h.click("Group into buses");
    h.click("Continue");
    h.click("Tracks");
    let area = Rect::from_two_pos(h.place("Group into buses"), h.place("Cancel"));
    let seen = h.try_every_control(area.expand2(vec2(60.0, 16.0)));
    println!("tracks: {seen} controls");
    assert!(seen > 40, "{seen}");
}

#[test]
fn buses_already_there_are_prepared_as_what_they_hold() {
    use audiostrada_core::TrackKind;
    let mut h = Harness::with_song("express-buses");
    h.wait("the tone", |h| {
        h.project().tracks.iter().any(|t| t.name == "tone")
    });
    let tone = named(&h.app.doc.borrow(), &["tone"])[0];
    // Told by its own name, by its tracks' names, and by nothing.
    let wanted = [
        ("Drum bus", ["Hit A", "Hit B"], Some("drums")),
        (
            "Group 1",
            ["Vocals", "Backing vocals"],
            Some("backing_vocals"),
        ),
        ("Group 2", ["Thing A", "Thing B"], None),
    ];
    h.app.doc.borrow_mut().history_mut().edit("Buses", |p| {
        for (bus, names, _) in &wanted {
            let parent = p.add_track(bus);
            p.track_mut(parent).unwrap().kind = TrackKind::Bus;
            for name in names {
                let track = audiostrada_core::edit::duplicate_track(p, tone).unwrap();
                let track = p.track_mut(track).unwrap();
                track.name = (*name).to_owned();
                track.parent = Some(parent);
            }
        }
    });
    let mut tracks = named(&h.app.doc.borrow(), &["Drum bus", "Group 1", "Group 2"]);
    for (_, names, _) in &wanted {
        tracks.extend(named(&h.app.doc.borrow(), names));
    }
    h.app.doc.borrow_mut().set_track_selection(tracks.clone());
    h.act(Action::PrepareTracks);
    // The buses are measured once their tracks are heard as proposed.
    h.wait("the tracks", |h| h.app.prepare.prepared_as().len() >= 6);
    h.settle();
    h.click("Continue");
    wait_prepared(&mut h);
    let found = h.app.prepare.prepared_as();
    for ((name, _, family), bus) in wanted.iter().zip(&tracks) {
        let (_, id) = found.iter().find(|(t, _)| t == bus).expect(name);
        assert_eq!(*id, family.unwrap_or("other"), "{name}");
    }
}
