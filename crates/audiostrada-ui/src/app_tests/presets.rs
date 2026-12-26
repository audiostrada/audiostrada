//! The presets of an effect's window: browsed, heard, kept, saved, renamed and deleted.

use eframe::egui::Key;

use super::*;

/// The window of a compressor on a track of its own.
fn compressor(name: &str) -> (Harness, Channel, audiostrada_core::InsertId) {
    let mut h = Harness::new(name);
    let mut insert = None;
    h.app.doc.borrow_mut().history_mut().edit("Setup", |p| {
        let channel = Channel::Track(p.add_track("Voice"));
        let id = routing::add_insert(p, channel, "compressor", Default::default());
        insert = Some((channel, id.unwrap()));
    });
    let (channel, id) = insert.unwrap();
    h.act(Action::LayoutUncluttered);
    h.app.views.borrow_mut().mixer.show_editor(channel, id);
    h.settle();
    (h, channel, id)
}

#[test]
fn presets_are_browsed_heard_and_kept_or_given_back() {
    let (mut h, channel, id) = compressor("presets-browse");
    let params = |h: &Harness| {
        let project = h.project();
        routing::find_insert(&project, channel, id)
            .unwrap()
            .params
            .clone()
    };
    let before = params(&h);
    let steps = h.app.doc.borrow().history().revision();
    h.click("Presets");
    h.settle();
    assert!(h.find("Save as…").is_some());
    // The first one is the effect as it comes.
    for key in [Key::ArrowDown, Key::ArrowDown, Key::ArrowDown, Key::ArrowUp] {
        h.press(key);
    }
    h.settle();
    assert_ne!(params(&h), before, "heard as it is browsed");
    h.press(Key::Escape);
    h.settle();
    assert_eq!(params(&h), before, "given back");

    h.click("Presets");
    h.settle();
    h.press(Key::ArrowDown);
    h.press(Key::ArrowDown);
    h.press(Key::Enter);
    h.settle();
    let first = params(&h);
    assert_ne!(first, before);
    assert!(h.find("Save as…").is_none(), "closed on the one kept");
    assert!(h.app.doc.borrow().history().revision() > steps);
    // The arrows step from there, the panel closed.
    h.press(Key::ArrowRight);
    h.settle();
    let second = params(&h);
    assert_ne!(second, first);
    h.press(Key::ArrowLeft);
    h.settle();
    assert_eq!(params(&h), first);
    h.act(Action::Undo);
    h.settle();
    assert_eq!(params(&h), second, "each one an undo step");
}

#[test]
fn a_preset_is_saved_found_renamed_starred_and_deleted() {
    let (mut h, channel, id) = compressor("presets-own");
    h.app.doc.borrow_mut().history_mut().edit("Set", |p| {
        routing::set_insert_param(p, channel, id, "threshold", -33.0);
    });
    h.settle();
    h.click("Presets");
    h.settle();
    h.click("Save as…");
    h.settle();
    h.write("Mine: Squeezed");
    h.press(Key::Enter);
    h.settle();
    let listed = |name: &str| {
        let list = crate::presets::list(crate::presets::root().as_deref(), "compressor");
        list.into_iter().find(|p| p.name == name)
    };
    assert_eq!(listed("Mine: Squeezed").unwrap().params["threshold"], -33.0);

    // Its field shows it; the panel finds it by a part of its name.
    h.click("Squeezed");
    h.settle();
    h.click("Search presets");
    h.write("squee");
    h.settle();
    let row = h.place("Squeezed");
    h.right_click_at(row);
    h.click("Rename");
    h.settle();
    h.write("Mine: Crushed");
    h.press(Key::Enter);
    h.settle();
    assert!(listed("Mine: Squeezed").is_none());
    assert!(listed("Mine: Crushed").is_some());

    h.press(Key::Escape);
    h.settle();
    h.click("Crushed");
    h.settle();
    let row = h.place("Crushed");
    h.right_click_at(row);
    h.click("Delete");
    h.settle();
    assert!(listed("Mine: Crushed").is_none());
}
