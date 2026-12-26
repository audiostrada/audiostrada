//! An editor under the tests' hands: its parameters, its screen, and a mouse finding what is
//! written on it.

use audiostrada_dsp::EffectInfo;
use egui::{Color32, Event, PointerButton, Pos2, RawInput, Rect, Response, Ui, pos2};

use crate::controls::EditorParams;

/// An effect's parameters, as an editor sees them.
pub(crate) struct Values {
    info: &'static EffectInfo,
    pub values: Vec<f32>,
    /// The undo steps made at once.
    pub steps: Vec<String>,
    /// Why the stages' full settings are closed, and the one asked for.
    pub closed: Option<String>,
    pub wanted: Option<String>,
}

impl Values {
    pub fn new(info: &'static EffectInfo) -> Self {
        Self {
            info,
            values: info.params.iter().map(|p| p.default).collect(),
            steps: Vec::new(),
            closed: None,
            wanted: None,
        }
    }

    pub fn put(&mut self, id: &str, value: f32) {
        let i = self.info.params.iter().position(|p| p.id == id);
        self.values[i.unwrap_or_else(|| panic!("no parameter {id}"))] = value;
    }
}

impl EditorParams for Values {
    fn info(&self) -> &'static EffectInfo {
        self.info
    }
    fn get(&self, id: &str) -> f32 {
        let i = self.info.params.iter().position(|p| p.id == id);
        i.map_or(0.0, |i| self.values[i])
    }
    fn change(&mut self, id: &str, changed: Option<f32>, _: &Response) {
        // Held within its range, as AudioStrada does.
        let param = self.info.params.iter().find(|p| p.id == id);
        if let (Some(v), Some(p)) = (changed, param) {
            self.put(id, v.clamp(p.min, p.max));
        }
    }
    fn set_with(&mut self, id: &str, c: Option<f32>, r: &Response, _: &mut dyn FnMut(&mut Ui)) {
        self.change(id, c, r);
    }
    fn edit_many(&mut self, label: &str, changes: &[(String, f32)]) {
        self.steps.push(label.to_owned());
        for (id, value) in changes {
            self.put(id, *value);
        }
    }
    fn sample_rate(&self) -> u32 {
        48_000
    }
    fn tempo(&self) -> f64 {
        120.0
    }
    fn stage_access(&self, _: &str) -> Result<(), String> {
        self.closed.clone().map_or(Ok(()), Err)
    }
    fn get_stage(&mut self, effect: &str) {
        self.wanted = Some(effect.to_owned());
    }
}

/// A window showing one editor.
pub(crate) struct Screen<F> {
    ctx: egui::Context,
    time: f64,
    texts: Vec<(String, Rect)>,
    circles: Vec<(Pos2, f32, Color32)>,
    draw: F,
}

impl<F: FnMut(&mut Ui, &mut Values)> Screen<F> {
    pub fn new(draw: F) -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 0.0,
            texts: Vec::new(),
            circles: Vec::new(),
            draw,
        }
    }

    /// A frame, a thirtieth of a second after the last one.
    pub fn frame(&mut self, values: &mut Values, events: Vec<Event>) {
        self.time += 1.0 / 30.0;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 900.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let output = self.ctx.run_ui(input, |ui| (self.draw)(ui, values));
        self.texts.clear();
        self.circles.clear();
        for shape in &output.shapes {
            self.read(&shape.shape);
        }
        output.drop_without_applying_deltas();
    }

    pub fn find(&self, text: &str) -> Option<Rect> {
        let found = self.texts.iter().rev().find(|(t, _)| t.contains(text));
        found.map(|(_, r)| *r)
    }

    /// The handle ringed in `color` on a display.
    pub fn handle(&self, color: [u8; 3]) -> Pos2 {
        let color = Color32::from_rgb(color[0], color[1], color[2]);
        let found = self.circles.iter().rev().find(|(.., c)| *c == color);
        found.expect("a handle of this color").0
    }

    /// The dot number `n` of this radius, from the first painted.
    pub fn dot(&self, radius: f32, n: usize) -> Pos2 {
        let dots = self.circles.iter().filter(|(_, r, _)| *r == radius);
        dots.map(|c| c.0).nth(n).expect("a dot")
    }

    fn read(&mut self, shape: &egui::Shape) {
        match shape {
            egui::Shape::Text(t) => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                self.texts.push((t.galley.text().to_owned(), rect));
            }
            egui::Shape::Circle(c) => self.circles.push((c.center, c.radius, c.stroke.color)),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| self.read(s)),
            _ => {}
        }
    }

    /// The first text painted that is exactly `text`.
    pub fn first(&self, text: &str) -> Option<Rect> {
        let found = self.texts.iter().find(|(t, _)| t == text);
        found.map(|(_, r)| *r)
    }

    pub fn click(&mut self, values: &mut Values, text: &str) {
        let at = self.find(text).unwrap_or_else(|| {
            let shown: Vec<_> = self.texts.iter().map(|(t, _)| t).collect();
            panic!("{text:?} is not among {shown:?}")
        });
        self.drag(values, at.center(), at.center());
    }

    /// Presses `button` `times` in a row at `at`.
    pub fn press(&mut self, values: &mut Values, at: Pos2, button: PointerButton, times: usize) {
        self.time += 1.0;
        self.frame(values, vec![Event::PointerMoved(at)]);
        for _ in 0..times {
            for pressed in [true, false] {
                let event = Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Default::default(),
                };
                self.frame(values, vec![event]);
            }
        }
        self.frame(values, Vec::new());
    }

    pub fn double_click(&mut self, values: &mut Values, at: Pos2) {
        self.press(values, at, PointerButton::Primary, 2);
    }

    pub fn drag(&mut self, values: &mut Values, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.time += 1.0;
        self.frame(values, vec![Event::PointerMoved(from)]);
        self.frame(values, vec![button(from, true)]);
        if from != to {
            self.frame(values, vec![Event::PointerMoved(from + (to - from) * 0.5)]);
            self.frame(values, vec![Event::PointerMoved(to)]);
        }
        self.frame(values, vec![button(to, false)]);
        self.frame(values, vec![Event::PointerMoved(pos2(0.0, 0.0))]);
        self.frame(values, Vec::new());
    }
}
