//! The hands and eyes of a user: finds texts and controls on the screen and uses the mouse and
//! the keyboard on them.

use std::collections::HashSet;

use eframe::egui::{Key, Modifiers, Order, PointerButton, Sense, Shape, epaint::ClippedShape};

use super::*;

/// The texts painted, from the back to the front, each with the part of it not cut off.
pub(super) fn painted(shapes: &[ClippedShape]) -> Vec<(String, Rect)> {
    fn add(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| add(s, clip, out)),
            Shape::Text(text) => {
                let rect = text.visual_bounding_rect().intersect(clip);
                if rect.is_positive() {
                    out.push((text.galley.text().to_owned(), rect));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        add(&s.shape, s.clip_rect, &mut out);
    }
    out
}

/// A control on the screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Control {
    pub id: egui::Id,
    pub rect: Rect,
    pub sense: Sense,
    pub order: Order,
}

impl Harness {
    /// The controls on the screen that can be reached, from the back to the front.
    pub fn controls(&self) -> Vec<Control> {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0));
        self.ctx.viewport(|v| {
            v.prev_pass
                .widgets
                .layers()
                .flat_map(|(_, widgets)| widgets)
                .filter(|w| w.enabled && w.sense.interactive())
                .map(|w| Control {
                    id: w.id,
                    rect: w.interact_rect.intersect(screen),
                    sense: w.sense,
                    order: w.layer_id.order,
                })
                .filter(|c| c.rect.is_positive())
                .collect()
        })
    }

    /// The biggest control that can be dragged within `area`: a canvas.
    pub fn canvas(&self, area: Rect) -> Rect {
        self.controls()
            .into_iter()
            .filter(|c| c.sense.senses_drag() && area.contains_rect(c.rect))
            .map(|c| c.rect)
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("a canvas")
    }

    /// Where `text` is painted, the frontmost one.
    pub fn find(&self, text: &str) -> Option<Rect> {
        self.find_in(text, Rect::EVERYTHING)
    }

    /// Where `text` is painted within `area`, the frontmost one.
    pub fn find_in(&self, text: &str, area: Rect) -> Option<Rect> {
        self.texts
            .iter()
            .rev()
            .find(|(t, r)| t.trim() == text && area.contains(r.center()))
            .map(|(_, r)| *r)
    }

    /// The place of `text`, which must be on the screen.
    pub fn place(&self, text: &str) -> Pos2 {
        match self.find(text) {
            Some(rect) => rect.center(),
            None => panic!(
                "{text:?} is not on the screen, which shows {:?}",
                self.texts.iter().map(|(t, _)| t).collect::<Vec<_>>()
            ),
        }
    }

    /// Lets time pass, so that the next click is not a double one.
    pub fn pause(&mut self) {
        self.clock += 1.0;
        self.frame(Vec::new());
    }

    pub fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = self.modifiers;
        self.frame(vec![Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }]);
    }

    fn press_and_release(&mut self, at: Pos2, button: PointerButton) {
        self.button(at, button, true);
        self.button(at, button, false);
    }

    pub fn move_to(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
    }

    pub fn click_at(&mut self, at: Pos2) {
        self.pause();
        self.move_to(at);
        self.press_and_release(at, PointerButton::Primary);
        self.frame(Vec::new());
    }

    pub fn double_click_at(&mut self, at: Pos2) {
        self.pause();
        self.move_to(at);
        self.press_and_release(at, PointerButton::Primary);
        self.press_and_release(at, PointerButton::Primary);
        self.frame(Vec::new());
    }

    /// A right click, and the menu it opens.
    pub fn right_click_at(&mut self, at: Pos2) {
        self.pause();
        self.move_to(at);
        self.press_and_release(at, PointerButton::Secondary);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// A drag from a place to another, by way of the middle.
    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        self.pause();
        self.move_to(from);
        self.button(from, PointerButton::Primary, true);
        for t in [0.1, 0.5, 0.9, 1.0] {
            self.move_to(from + (to - from) * t);
        }
        self.button(to, PointerButton::Primary, false);
        self.frame(Vec::new());
    }

    /// Turns the wheel over `at`: down when `points` is negative.
    pub fn scroll(&mut self, at: Pos2, points: f32) {
        self.move_to(at);
        self.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, points),
            phase: egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }]);
        for _ in 0..20 {
            self.frame(Vec::new());
        }
    }

    /// `act` with `modifiers` held.
    pub fn holding(&mut self, modifiers: Modifiers, act: impl FnOnce(&mut Self)) {
        self.modifiers = modifiers;
        act(self);
        self.modifiers = Modifiers::NONE;
        self.frame(Vec::new());
    }

    /// Clicks on `text`, which must be on the screen.
    pub fn click(&mut self, text: &str) {
        self.click_at(self.place(text));
        self.frame(Vec::new());
    }

    /// Clicks on each of `texts` in turn: a menu, then its items.
    pub fn choose(&mut self, texts: &[&str]) {
        for text in texts {
            self.click(text);
        }
    }

    pub fn press(&mut self, key: Key) {
        let modifiers = self.modifiers;
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.frame(Vec::new());
    }

    /// Types `text` over what the field with the keyboard holds.
    pub fn write(&mut self, text: &str) {
        self.holding(Modifiers::COMMAND, |h| h.press(Key::A));
        self.frame(vec![Event::Text(text.to_owned())]);
        self.frame(Vec::new());
    }

    /// Draws frames until `done`, for at most three minutes: the CI's Windows is slow.
    pub fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while !done(self) {
            assert!(
                std::time::Instant::now() < deadline,
                "still waiting: {what}; the screen shows {:?}",
                self.texts.iter().map(|(t, _)| t).collect::<Vec<_>>()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.frame(Vec::new());
        }
    }

    /// The label of the last undo step.
    pub fn last_step(&self) -> Option<String> {
        let doc = self.app.doc.borrow();
        doc.history().undo_label().map(str::to_owned)
    }

    /// Clicks every control within `area`, drags those that move, opens every menu and chooses
    /// its items (one in four in light sweeps). What each one changed is undone, so that the
    /// next one finds the project as it was.
    pub fn try_every_control(&mut self, area: Rect) -> usize {
        self.try_controls(HashSet::new(), area, |_| {})
    }

    /// The same for the controls `open` brings: those of a window, not of what is behind it.
    /// A window closed by one of its buttons is opened again.
    pub fn try_every_new_control(&mut self, open: impl Fn(&mut Self)) -> usize {
        self.settle();
        let known = self.controls().iter().map(|c| c.id).collect();
        open(self);
        self.try_controls(known, Rect::EVERYTHING, open)
    }

    pub fn settle(&mut self) {
        // Files come in through threads, however fast the frames are.
        if self.app.doc.borrow().importing() > 0 {
            self.wait("the files imported", |h| {
                h.app.doc.borrow().importing() == 0
            });
        }
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    fn try_controls(
        &mut self,
        mut tried: HashSet<egui::Id>,
        area: Rect,
        open: impl Fn(&mut Self),
    ) -> usize {
        self.settle();
        let before = tried.len();
        // What a click shows is tried too, a few times over.
        for _ in 0..6 {
            let new: Vec<Control> = self
                .controls()
                .into_iter()
                .filter(|c| area.contains(c.rect.center()) && tried.insert(c.id))
                .collect();
            if new.is_empty() {
                break;
            }
            for control in new {
                if !self.is_there(control.id) {
                    open(self);
                }
                self.try_control(control);
            }
        }
        tried.len() - before
    }

    fn is_there(&self, id: egui::Id) -> bool {
        self.controls().iter().any(|c| c.id == id)
    }

    fn try_control(&mut self, control: Control) {
        // It may have moved, or gone.
        let Some(now) = self.controls().into_iter().find(|c| c.id == control.id) else {
            return;
        };
        let at = now.rect.center();
        if now.sense.senses_click() {
            for button in [PointerButton::Primary, PointerButton::Secondary] {
                self.try_menu(at, button);
            }
        }
        if now.sense.senses_drag() {
            let before = self.project();
            self.drag(at, at + vec2(18.0, -9.0));
            self.give_back(&before);
        }
    }

    /// Clicks at `at`; when a menu opens, chooses each of its items in turn, those of its
    /// submenus too.
    fn try_menu(&mut self, at: Pos2, button: PointerButton) {
        let project = self.project();
        let mut paths = vec![Vec::new()];
        let mut left = 60;
        while let Some(path) = paths.pop() {
            let mut seen: HashSet<_> = self.controls().iter().map(|c| c.id).collect();
            self.pause();
            self.move_to(at);
            self.press_and_release(at, button);
            self.frame(Vec::new());
            let mut items = self.menu_items(&mut seen);
            for &item in &path {
                let Some(chosen) = items.get::<usize>(item) else {
                    items.clear();
                    break;
                };
                self.click_at(chosen.rect.center());
                items = self.menu_items(&mut seen);
            }
            if egui::Popup::is_any_open(&self.ctx) {
                for (i, item) in items.iter().enumerate() {
                    // A submenu opens under the mouse.
                    self.move_to(item.rect.center());
                    self.frame(Vec::new());
                    let sub = !self.menu_items(&mut seen.clone()).is_empty();
                    if left > 0 && (sub || i % crate::test_sweep::sample() == 0) {
                        left -= 1;
                        paths.push([path.as_slice(), &[i]].concat());
                    }
                }
            }
            for _ in 0..4 {
                if egui::Popup::is_any_open(&self.ctx) {
                    self.press(Key::Escape);
                }
            }
            self.give_back(&project);
        }
    }

    /// The items a menu just brought, noted in `seen`.
    fn menu_items(&self, seen: &mut HashSet<egui::Id>) -> Vec<Control> {
        self.controls()
            .into_iter()
            .filter(|c| c.order == Order::Foreground && c.sense.senses_click())
            .filter(|c| seen.insert(c.id))
            .collect()
    }

    /// The project as it stands.
    pub fn project(&self) -> audiostrada_core::Project {
        self.app.doc.borrow().project().clone()
    }

    /// Undoes what changed since `project`, or puts it back as it was.
    fn give_back(&mut self, project: &audiostrada_core::Project) {
        let mut doc = self.app.doc.borrow_mut();
        for _ in 0..4 {
            if doc.project() == project || doc.history_mut().undo().is_none() {
                break;
            }
        }
        if doc.project() != project {
            doc.history_mut().replace(project.clone(), true);
        }
    }
}
