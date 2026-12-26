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
