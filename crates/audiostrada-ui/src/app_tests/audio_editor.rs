//! The audio editor, used as someone cleaning up a voice does.

use audiostrada_core::ClipId;
use audiostrada_core::audio_edit::{Entry, Kind, Level, REMOVED_DB};
use eframe::egui::Modifiers;

use super::*;

const RATE: usize = 48_000;

/// A voice: three phrases of different levels over a soft background, with a breath before the
/// second one, a sibilant in the third, a click in a pause and a clipped peak.
fn voice() -> Vec<f32> {
    let mut noise = 1u32;
    let mut random = move || {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        noise as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    let mut out: Vec<f32> = (0..8 * RATE).map(|_| random() * 0.001).collect();
    let mut add = |from: f32, to: f32, level: f32, tone: &mut dyn FnMut(f32) -> f32| {
        let (a, b) = ((from * RATE as f32) as usize, (to * RATE as f32) as usize);
        for (i, s) in out.iter_mut().enumerate().take(b).skip(a) {
            let (t, left) = ((i - a) as f32, (b - i) as f32);
            let fade = (t.min(left) / 480.0).min(1.0);
            *s += tone(i as f32 / RATE as f32) * level * fade;
        }
    };
    let mut sung = |t: f32| {
        (1..12)
            .map(|k| (t * 180.0 * k as f32 * std::f32::consts::TAU).sin() / k as f32)
            .sum::<f32>()
            * 0.5
            * (0.75 + 0.25 * (t * 4.0 * std::f32::consts::TAU).sin())
    };
    add(0.5, 2.0, 0.5, &mut sung);
    add(3.0, 4.5, 0.2, &mut sung);
    add(5.5, 6.0, 0.35, &mut sung);
    add(6.15, 7.2, 0.35, &mut sung);
    let (mut soft, mut last) = (0.0, 0.0);
    add(2.6, 2.9, 0.1, &mut |_| {
        soft += (random() - soft) * 0.15;
        soft
    });
    add(6.0, 6.15, 0.25, &mut |_| {
        let now = random();
        let high = now - last;
        last = now;
        high
    });
    out[(4.9 * RATE as f32) as usize] = 0.6;
    for i in 0..30 {
        out[RATE + i] = 0.99;
    }
    out
}

/// The editor open on a clip.
struct Editor {
    h: Harness,
    clip: ClipId,
    /// The waveform.
    lane: Rect,
}

impl Editor {
    /// Open on a voice, its analysis done.
    fn on_a_voice(name: &str) -> Self {
        let mut h = Harness::new(name);
        let clip = import(&mut h, "voice", voice());
        Self::on(h, clip)
    }

    fn on(mut h: Harness, clip: ClipId) -> Self {
        h.app.views.borrow_mut().timeline.selection = vec![clip];
        h.act(Action::AudioEditor);
        h.wait("the analysis", |h| {
            h.find("Phrases").is_some() && h.find("…").is_none()
        });
        let bar = h.find("Phrases").unwrap().bottom();
        let lane = h.canvas(Rect::from_min_max(
            Pos2::new(100.0, bar),
            Pos2::new(1500.0, 860.0),
        ));
        Self { h, clip, lane }
    }

    fn clip(&self) -> audiostrada_core::Clip {
        let project = self.h.project();
        audiostrada_core::edit::clip(&project, self.clip)
            .unwrap()
            .clone()
    }

    /// The retouches of the clip, those switched off too.
    fn entries(&self) -> Vec<Entry> {
        let clip = self.clip();
        clip.edits.map_or_else(Vec::new, |e| e.entries.clone())
    }

    /// The only retouch there is.
    #[track_caller]
    fn only(&self) -> Entry {
        let entries = self.entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        entries.into_iter().next().unwrap()
    }

    /// The place of `seconds` in the view fitting the clip, at a height from 0 (the top) to 1.
    fn at(&self, seconds: f32, height: f32) -> Pos2 {
        let length = self.clip().length as f32 / RATE as f32 * 1.04;
        Pos2::new(
            self.lane.left() + seconds / length * self.lane.width(),
            self.lane.top() + height * self.lane.height(),
        )
    }

    /// A level line at rest, over the waveform at `seconds`.
    fn line(&self, seconds: f32) -> Pos2 {
        let mut at = self.at(seconds, 0.0);
        at.y += 16.0 + 0.28 * (self.lane.height() - 32.0);
        at
    }

    /// Shows or hides what a chip stands for.
    fn chip(&mut self, name: &str) {
        self.h.click(name);
    }

    /// Chooses `item` in the menu of a chip.
    fn chip_menu(&mut self, name: &str, item: &str) {
        let chip = self.h.find(name).expect("the chip");
        let right = Rect::from_min_max(
            Pos2::new(chip.right(), chip.top() - 5.0),
            Pos2::new(chip.right() + 60.0, chip.bottom() + 5.0),
        );
        let arrow = self.h.find_in("▾", right).expect("its arrow");
        self.h.click_at(arrow.center());
        self.h.click(item);
        self.h.move_to(self.lane.left_top());
        self.h.pause();
    }

    /// Chooses `item` in the menu of what is at `at`.
    fn menu(&mut self, at: Pos2, item: &str) {
        self.h.right_click_at(at);
        self.h.click(item);
    }

    fn undo(&mut self) {
        self.h.act(Action::Undo);
    }
}

fn import(h: &mut Harness, name: &str, audio: Vec<f32>) -> ClipId {
    let wav = h.dir.join(format!("{name}.wav"));
    write_wav(&wav, &AudioData::new(vec![audio], RATE as u32)).unwrap();
    h.app.doc.borrow_mut().import(&[wav]);
    let clip = |h: &Harness| {
        let project = h.project();
        let track = project.tracks.iter().find(|t| t.name == name)?;
        track.clips.first().map(|c| c.id)
    };
    h.wait("the audio imported", |h| clip(h).is_some());
    clip(h).unwrap()
}

#[test]
fn what_the_analysis_found_is_retouched_from_its_menu() {
    let mut e = Editor::on_a_voice("ae-chips");

    e.chip_menu("Background", "Lower by 12 dB");
    let Kind::Background { regions, db, .. } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    assert_eq!((regions.len(), db), (4, -12.0));
    e.chip_menu("Background", "Remove");
    assert_eq!(e.only().kind.db(), Some(REMOVED_DB), "the same retouch");
    e.chip_menu("Background", "Switch off");
    assert!(!e.only().on);
    e.chip_menu("Background", "Switch on");
    assert!(e.only().on);
    e.chip_menu("Background", "Take back");
    assert!(e.entries().is_empty());

    e.chip_menu("Background", "Shorten every pause to 0.5 s");
    let Kind::Shorten { regions, keep } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    assert_eq!((regions.len(), keep), (4, 24_000));
    e.chip_menu("Background", "Pauses back to their length");
    assert!(e.entries().is_empty());

    e.chip_menu("Phrases", "Bring them all to the same level");
    let Kind::Phrases { regions } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    let levels: Vec<f32> = regions.iter().map(|r| r.db.unwrap_or(0.0)).collect();
    assert_eq!(levels.len(), 3);
    assert!(
        levels[0] < 0.0 && levels[1] > 0.0 && levels[2] == 0.0,
        "the loudest down and the softest up to the middle one: {levels:?}"
    );
    e.undo();

    e.chip_menu("Breaths", "Lower by 9 dB");
    let Kind::Breaths { regions, db } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    assert_eq!((regions.len(), db), (1, -9.0));
    e.undo();
    e.chip_menu("Sibilants", "Soften by 6 dB");
    assert!(
        matches!(e.only().kind, Kind::Sibilants { regions, db } if regions.len() == 1 && db == -6.0)
    );
    e.undo();
    e.chip_menu("Clicks", "Repair them all");
    let Kind::Clicks { regions } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    let click = 49 * RATE as u64 / 10;
    assert!(regions[0].start <= click && click < regions[0].end);
    e.undo();
    e.chip_menu("Clipping", "Redraw them all");
    assert!(matches!(e.only().kind, Kind::Clipping { regions } if regions.len() == 1));
    e.undo();
    assert!(e.entries().is_empty());
}

#[test]
fn a_level_line_is_pulled_for_all_or_for_one() {
    let mut e = Editor::on_a_voice("ae-lines");
    e.chip("Background");
    let down = vec2(0.0, 60.0);
    // All the pauses together.
    let line = e.line(2.4);
    e.h.drag(line, line + down);
    let kind = e.only().kind;
    let all = kind.db().unwrap();
    assert!(all < -5.0, "{all}");
    assert!(kind.regions().iter().all(|r| r.db.is_none()));
    // One of them with Alt, from where the line is now.
    e.h.holding(Modifiers::ALT, |h| h.drag(line + down, line + down * 2.0));
    let regions = e.only().kind.regions();
    let own: Vec<f32> = regions.iter().filter_map(|r| r.db).collect();
    assert_eq!(own.len(), 1, "{regions:?}");
    assert!(own[0] < all);
    // Back with the others by a double click.
    e.h.holding(Modifiers::ALT, |h| h.double_click_at(line + down * 2.0));
    assert!(e.only().kind.regions().iter().all(|r| r.db.is_none()));
    // Down to the bottom: removed.
    e.h.drag(line + down, e.at(2.4, 0.999));
    assert_eq!(e.only().kind.db(), Some(REMOVED_DB));
    e.chip_menu("Background", "Take back");
    e.chip("Background");

    // A phrase has a level of its own, without Alt.
    e.chip("Phrases");
    let line = e.line(3.8);
    e.h.drag(line, line - down / 2.0);
    let raised: Vec<Option<f32>> = e.only().kind.regions().iter().map(|r| r.db).collect();
    assert!(raised[1].is_some_and(|db| db > 1.0), "{raised:?}");
    assert_eq!((raised[0], raised[2]), (None, None));
}

#[test]
fn edges_pauses_and_the_threshold_are_pulled() {
    let mut e = Editor::on_a_voice("ae-edges");
    e.chip("Background");
    let pause = |e: &Editor| match &e.only().kind {
        Kind::Background { regions, .. } => regions[1],
        other => panic!("{other:?}"),
    };
    // The pause between the first two phrases starts later.
    e.h.click_at(e.at(2.4, 0.6));
    let before = e.at(2.0, 0.6);
    let start = (0..60)
        .map(|i| before + vec2(i as f32 - 20.0, 0.0))
        .find(|at| {
            e.h.move_to(*at);
            e.h.frame(Vec::new());
            e.h.find("Pull the edge to where the region should start or end")
                .is_some()
        })
        .expect("the edge of the pause");
    e.h.drag(start, e.at(2.3, 0.6));
    let moved = pause(&e).start as f32 / RATE as f32;
    assert!((moved - 2.3).abs() < 0.05, "{moved}");
    e.undo();

    // The handle at the foot of a pause squeezes them all; with Alt, this one.
    let regions: Vec<_> = {
        e.chip_menu("Background", "Bring out by 6 dB");
        let regions = e.only().kind.regions();
        e.undo();
        regions
    };
    let middle = (regions[1].start + regions[1].end) as f32 / 2.0 / RATE as f32;
    let handle = Pos2::new(e.at(middle, 0.0).x, e.lane.bottom() - 8.0);
    e.h.drag(handle, handle + vec2(30.0, 0.0));
    let Kind::Shorten { keep, regions } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    let whole = regions[1].end - regions[1].start;
    assert!(keep < whole, "{keep} of {whole}");
    assert!(regions.iter().all(|r| r.keep.is_none()));
    e.undo();
    e.h.holding(Modifiers::ALT, |h| h.drag(handle, handle + vec2(30.0, 0.0)));
    let Kind::Shorten { regions, .. } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    assert_eq!(regions.iter().filter(|r| r.keep.is_some()).count(), 1);
    e.undo();

    // The threshold raised: what was lowered already follows it.
    e.chip_menu("Background", "Lower by 12 dB");
    let Kind::Background { threshold_db, .. } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    let tab = Pos2::new(e.lane.left() + 60.0, e.lane.bottom() - 17.0);
    e.h.drag(tab, tab - vec2(0.0, 40.0));
    let Kind::Background {
        threshold_db: raised,
        ..
    } = e.only().kind
    else {
        panic!("{:?}", e.only());
    };
    assert!(raised > threshold_db, "{raised} over {threshold_db}");
    assert_eq!(e.h.last_step().as_deref(), Some("Set the threshold"));
}

#[test]
fn a_part_selected_is_retouched_from_its_menu_and_the_loop_follows() {
    let mut e = Editor::on_a_voice("ae-selection");
    let select = |e: &mut Editor| {
        e.h.drag(e.at(3.2, 0.7), e.at(4.0, 0.7));
        let looped = e.h.project().loop_range.expect("the loop on the selection");
        let (a, b) = (looped.0 as f32 / RATE as f32, looped.1 as f32 / RATE as f32);
        assert!(
            (a - 3.2).abs() < 0.02 && (b - 4.0).abs() < 0.02,
            "{a} to {b}"
        );
    };
    let inside = e.at(3.6, 0.7);
    let gain = |e: &Editor| match e.only().kind {
        Kind::Gain { regions, db } => {
            assert_eq!(regions.len(), 1);
            db
        }
        other => panic!("{other:?}"),
    };
    select(&mut e);
    e.menu(inside, "Lower by 6 dB");
    assert_eq!(gain(&e), -6.0);
    assert_eq!(e.h.project().loop_range, None, "gone with the selection");
    // The part has a menu of its own.
    e.menu(inside, "Remove this one");
    assert_eq!(e.only().kind.regions()[0].db, Some(REMOVED_DB));
    e.menu(inside, "Back to its own level");
    assert_eq!(e.only().kind.regions()[0].db, None);
    e.menu(inside, "Set it aside");
    assert!(e.entries().is_empty());

    select(&mut e);
    e.menu(inside, "Bring up to the voice's level");
    assert!(gain(&e) > 0.0, "the soft phrase comes up");
    e.undo();
    select(&mut e);
    e.menu(inside, "Normalize to -1 dB peak");
    assert!(matches!(
        e.only().kind,
        Kind::Normalize {
            level: Level::Peak(-1.0),
            ..
        }
    ));
    e.undo();
    select(&mut e);
    e.menu(inside, "Remove");
    assert_eq!(gain(&e), REMOVED_DB);
    e.undo();
    select(&mut e);
    e.menu(inside, "Deselect");
    assert_eq!(e.h.project().loop_range, None);

    // Its line pulled makes it a part, Delete removes it, Escape lets go of it.
    select(&mut e);
    let line = e.line(3.6);
    e.h.drag(line, line + vec2(0.0, 40.0));
    assert!(gain(&e) < -2.0);
    e.undo();
    select(&mut e);
    e.h.move_to(inside);
    e.h.press(egui::Key::Delete);
    assert_eq!(gain(&e), REMOVED_DB);
    e.undo();
    select(&mut e);
    e.h.press(egui::Key::Escape);
    assert_eq!(e.h.project().loop_range, None);
    assert!(e.h.app.views.borrow().timeline.audio_editor_open());

    // A double click takes the whole phrase; Ctrl+A the whole clip.
    e.h.double_click_at(inside);
    let (a, b) = e.h.project().loop_range.expect("the phrase");
    let (a, b) = (a as f32 / RATE as f32, b as f32 / RATE as f32);
    assert!(
        (a - 3.0).abs() < 0.15 && (b - 4.5).abs() < 0.15,
        "{a} to {b}"
    );
    e.h.holding(Modifiers::COMMAND, |h| h.press(egui::Key::A));
    assert_eq!(e.h.project().loop_range, Some((0, 8 * RATE as u64)));
    // A click elsewhere deselects and moves the playhead.
    e.h.click_at(e.at(7.6, 0.7));
    assert_eq!(e.h.project().loop_range, None);
    e.h.wait("the playhead there", |h| {
        let position = h.app.doc.borrow().player().position() as f32 / RATE as f32;
        (position - 7.6).abs() < 0.05
    });
}

#[test]
fn the_eraser_removes_what_it_crosses_and_sets_regions_aside() {
    let mut e = Editor::on_a_voice("ae-eraser");
    e.h.press(egui::Key::E);
    e.h.drag(e.at(4.7, 0.7), e.at(5.1, 0.7));
    let Kind::Gain { regions, db } = e.only().kind else {
        panic!("{:?}", e.only());
    };
    assert_eq!(db, REMOVED_DB);
    let from = regions[0].start as f32 / RATE as f32;
    assert!((from - 4.7).abs() < 0.02, "{from}");
    e.undo();
    // A click on a pause: it is no longer proposed.
    e.chip("Background");
    e.h.click_at(e.at(5.2, 0.7));
    e.chip_menu("Background", "Lower by 12 dB");
    assert_eq!(e.only().kind.regions().len(), 3);
    // Nor kept in the retouch.
    e.h.click_at(e.at(2.4, 0.7));
    assert_eq!(e.only().kind.regions().len(), 2);
}

#[test]
fn a_click_and_a_clipped_peak_are_repaired_by_their_marks() {
    let mut e = Editor::on_a_voice("ae-marks");
    e.chip("Clicks");
    e.chip("Clipping");
    let mark = |e: &Editor, t: f32| Pos2::new(e.at(t, 0.0).x, e.lane.top() + 9.0);
    e.h.click_at(mark(&e, 4.9));
    assert!(matches!(&e.only().kind, Kind::Clicks { regions } if regions.len() == 1));
    e.h.click_at(mark(&e, 1.0));
    assert_eq!(e.entries().len(), 2);
    // Clicked again, as recorded.
    e.h.click_at(mark(&e, 4.9));
    e.h.click_at(mark(&e, 1.0));
    assert!(e.entries().is_empty(), "{:?}", e.entries());
}

/// A drum hit every half second, from `first`, as loud as `level` (negative: upside down).
fn drum(first: f32, level: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; 4 * RATE];
    for k in 0..7 {
        let start = ((first + k as f32 * 0.5) * RATE as f32) as usize;
        for i in 0..RATE / 5 {
            let t = i as f32 / RATE as f32;
            let tone = (t * 90.0 * std::f32::consts::TAU).sin() + (t * 2_100.0).sin() * 0.4;
            out[start + i] += tone * (-t * 25.0).exp() * level;
        }
    }
    out
}

/// The editor on a drum `late` seconds after the one of another track, put under it.
fn over_another_track(name: &str, late: f32, level: f32) -> Editor {
    let mut h = Harness::new(name);
    import(&mut h, "Kick", drum(0.1, 0.8));
    let clip = import(&mut h, "Bass", drum(0.1 + late, level));
    let mut e = Editor::on(h, clip);
    e.h.click("No track");
    // The last one painted is the menu's, over the timeline.
    e.h.click("Kick");
    e.h.wait("the hits of both", |h| h.find("Line up ▾").is_some());
    for _ in 0..20 {
        e.h.frame(Vec::new());
    }
    e
}

/// How far each hit of the clip was moved, in milliseconds.
fn moved(e: &Editor) -> Vec<f32> {
    let hits = e.entries().into_iter().find_map(|e| match e.kind {
        Kind::Moves { hits } => Some(hits),
        _ => None,
    });
    let by = |h: &audiostrada_core::audio_edit::Moved| h.to as f32 - h.at as f32;
    hits.iter()
        .flatten()
        .map(|h| by(h) * 1000.0 / RATE as f32)
        .collect()
}

#[test]
fn hits_line_up_with_the_track_under_the_clip() {
    let mut e = over_another_track("ae-under", 0.03, 0.8);
    e.h.click("Line up ▾");
    e.h.click("Every hit onto Kick");
    e.h.frame(Vec::new());
    let by = moved(&e);
    assert!(
        by.iter().filter(|ms| (**ms + 30.0).abs() < 4.0).count() >= 6,
        "{by:?}"
    );
    assert_eq!(e.h.last_step().as_deref(), Some("Line up the hits"));
    e.chip_menu("Hits", "Every hit onto Kick");
    assert_eq!(moved(&e), by, "in place already");
    e.chip_menu("Hits", "Hits back in place");
    assert!(moved(&e).is_empty());

    // One hit alone, by its menu, there and back.
    let hit = e.at(0.75, 0.3);
    e.menu(hit, "Onto the nearest hit of Kick");
    let far = |e: &Editor| moved(e).iter().filter(|ms| ms.abs() > 20.0).count();
    assert_eq!(far(&e), 1, "{:?}", moved(&e));
    e.menu(hit, "Back in place");
    assert_eq!(far(&e), 0, "{:?}", moved(&e));
    // Slid by hand, free of the magnet; a double click puts it back.
    e.h.holding(Modifiers::COMMAND, |h| h.drag(hit, hit + vec2(20.0, 0.0)));
    let by = moved(&e);
    assert_eq!(by.iter().filter(|ms| **ms > 20.0).count(), 1, "{by:?}");
    e.h.double_click_at(hit + vec2(20.0, 0.0));
    assert_eq!(far(&e), 0, "{:?}", moved(&e));
}

#[test]
fn a_clip_lines_up_as_a_whole_and_its_polarity_turns() {
    let mut e = over_another_track("ae-whole", -0.012, -0.8);
    e.h.click("Line up ▾");
    e.h.click("The whole clip");
    let start = |e: &Editor| e.clip().start;
    assert_eq!(e.h.last_step().as_deref(), Some("Line up the clip"));
    assert!((540..=612).contains(&start(&e)), "12 ms: {}", start(&e));
    let said = |t: &str| t.starts_with("Lined up") && t.contains("opposite polarity");
    assert!(e.h.texts.iter().any(|(t, _)| said(t)), "{:?}", e.h.texts);
    e.h.click("Ø");
    let inverted = |e: &Editor| {
        let project = e.h.project();
        project
            .tracks
            .iter()
            .find(|t| t.name == "Bass")
            .unwrap()
            .invert
    };
    assert!(inverted(&e));
    e.h.click("Ø");
    assert!(!inverted(&e));
    // Moved by hand with Alt.
    let from = e.at(1.9, 0.3);
    e.h.holding(Modifiers::ALT, |h| h.drag(from, from + vec2(60.0, 0.0)));
    assert!(start(&e) > 4_000, "{}", start(&e));
}

#[test]
fn hits_snap_to_the_grid_and_as_many_as_asked_are_found() {
    let mut h = Harness::new("ae-grid");
    let clip = import(&mut h, "Clap", drum(0.02, 0.8));
    let mut e = Editor::on(h, clip);
    e.chip_menu("Hits", "Every hit onto the grid");
    let by = moved(&e);
    assert!(
        by.iter().filter(|ms| (**ms + 20.0).abs() < 4.0).count() >= 6,
        "{by:?}"
    );
    e.chip_menu("Hits", "Switch off");
    assert!(!e.only().on);
}

#[test]
fn the_view_zooms_and_the_original_is_heard_without_losing_the_retouches() {
    let mut e = Editor::on_a_voice("ae-view");
    e.chip_menu("Background", "Lower by 12 dB");
    let kept = e.entries();
    e.h.click("Original");
    assert!(e.entries().is_empty());
    // Closed meanwhile, the clip plays with them again.
    e.h.click("Retouched");
    assert_eq!(e.entries(), kept);
    e.h.click("Original");
    e.h.press(egui::Key::Escape);
    e.h.frame(Vec::new());
    assert!(!e.h.app.views.borrow().timeline.audio_editor_open());
    assert_eq!(e.entries(), kept);
    e.h.act(Action::AudioEditor);
    for _ in 0..5 {
        e.h.frame(Vec::new());
    }

    let ruler = |e: &Editor| {
        let bar = e.lane.top() - 40.0;
        let area = Rect::from_min_max(Pos2::new(e.lane.left(), bar), e.lane.right_top());
        e.h.texts
            .iter()
            .filter(|(_, r)| area.contains(r.center()))
            .cloned()
            .collect::<Vec<_>>()
    };
    let fitted = ruler(&e);
    let wheel = |y, modifiers| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers,
    };
    let middle = e.at(4.0, 0.5);
    e.h.move_to(middle);
    for keys in [Modifiers::COMMAND, Modifiers::ALT, Modifiers::NONE] {
        e.h.holding(keys, |h| {
            for _ in 0..8 {
                h.frame(vec![wheel(2.0, keys)]);
            }
        });
    }
    assert_ne!(ruler(&e), fitted);
    e.h.press(egui::Key::F);
    e.h.frame(Vec::new());
    assert_eq!(ruler(&e), fitted, "the clip fits again");
    // The zoom tool: a closer look at the part crossed.
    e.h.press(egui::Key::Z);
    e.h.drag(e.at(3.0, 0.5), e.at(4.0, 0.5));
    e.h.frame(Vec::new());
    assert_ne!(ruler(&e), fitted);
}
