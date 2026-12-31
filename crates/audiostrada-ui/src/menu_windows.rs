//! Menus in windows of their own, which no floating window or plugin window can cover. egui
//! still runs each menu inside its window: this shows what it drew in a small window exactly
//! over it, and hands the pointer back to it.
//!
//! These windows never take the focus. With transparency (X11 with a compositor, macOS) they
//! show the menu's shadow and round corners, and the menu is no longer drawn underneath; on
//! Windows, where surfaces are opaque, they cover the menu, their corners cut by the system.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use audiostrada_plugins::window::MENU_TITLE;
use eframe::egui;
use egui::emath::TSTransform;
use egui::epaint::{ClippedShape, Shape};

use crate::windowing::{self, Area};

/// What one menu window shows.
#[derive(Default)]
struct Copied {
    shapes: Vec<ClippedShape>,
    /// Keeps the textures of `shapes`.
    textures: Vec<egui::TextureHandle>,
    /// The window's corner in the window the menu belongs to, whose scale is `scale`.
    corner: egui::Vec2,
    scale: f32,
    /// Behind the menu, without transparency.
    fill: Option<egui::Color32>,
    /// It has drawn at least once.
    shown: bool,
    /// The system's window was put at its place, off the screen (Windows).
    placed: bool,
    /// Placed then drawn, it may be seen (Windows).
    seen: bool,
    /// Its title, and its place on the desktop.
    place: (String, Area),
}

/// The pointer's events over the menu windows, for the windows the menus belong to.
type Pointer = Arc<Mutex<HashMap<egui::ViewportId, Vec<egui::Event>>>>;

struct MenuWindows {
    transparent: bool,
    copies: HashMap<egui::ViewportId, (egui::ViewportId, Arc<Mutex<Copied>>)>,
    pointer: Pointer,
    /// The windows the pointer left while they show a menu, not told yet.
    left: HashSet<egui::ViewportId>,
    /// The windows that had the focus on their last pass.
    focused: HashSet<egui::ViewportId>,
    /// The last click in a menu window.
    clicked: Option<Instant>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Not on Wayland itself, where a window cannot be placed: there the windows over a menu step
/// aside (see [`windowing`]). Nor for the captures, which save the main window with its menus.
pub(crate) fn enabled() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| {
        #[cfg(target_os = "linux")]
        let possible = crate::screens::x11();
        #[cfg(not(target_os = "linux"))]
        let possible = cfg!(any(windows, target_os = "macos"));
        let capture = |name: &str| {
            name.starts_with("AUDIOSTRADA_SCREENSHOT") || name.starts_with("AUDIOSTRADA_RECORD")
        };
        possible
            && !cfg!(test)
            && !std::env::vars_os().any(|(name, _)| capture(&name.to_string_lossy()))
    });
    *ON
}

/// The surfaces turned out to be opaque, whatever the compositor.
static OPAQUE: AtomicBool = AtomicBool::new(false);

/// Before the first frame: some drivers have no transparent surface under a compositor.
pub(crate) fn check_surface(cc: &eframe::CreationContext<'_>) {
    use eframe::wgpu::{CompositeAlphaMode, SurfaceTargetUnsafe};
    use raw_window_handle::{HasDisplayHandle as _, HasWindowHandle as _};
    if !transparent() {
        return;
    }
    let (Some(state), Ok(display), Ok(window)) = (
        &cc.wgpu_render_state,
        cc.display_handle(),
        cc.window_handle(),
    ) else {
        return;
    };
    let target = SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(display.as_raw()),
        raw_window_handle: window.as_raw(),
    };
    // SAFETY: the window outlives this surface, dropped at the end.
    if let Ok(surface) = unsafe { state.instance.create_surface_unsafe(target) } {
        let modes = surface.get_capabilities(&state.adapter).alpha_modes;
        let through = [
            CompositeAlphaMode::PreMultiplied,
            CompositeAlphaMode::PostMultiplied,
        ];
        OPAQUE.store(
            !modes.iter().any(|m| through.contains(m)),
            Ordering::Relaxed,
        );
    }
}

/// AudioStrada is in front, though its window showing a menu may not have the focus: on macOS
/// a click may open a menu without making the window key.
fn application_active() -> bool {
    #[cfg(target_os = "macos")]
    return !cfg!(test) && audiostrada_plugins::window::application_active();
    #[cfg(not(target_os = "macos"))]
    false
}

/// The menu windows are transparent: the application's surfaces must allow it.
pub(crate) fn transparent() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| {
        #[cfg(target_os = "linux")]
        let composited = audiostrada_plugins::window::composited();
        #[cfg(not(target_os = "linux"))]
        let composited = cfg!(target_os = "macos");
        enabled() && composited
    });
    *ON && !OPAQUE.load(Ordering::Relaxed)
}

pub(crate) fn install(ctx: &egui::Context) {
    if enabled() {
        ctx.add_plugin(MenuWindows::new(transparent()));
    }
}

/// The main window's handle, once known.
#[cfg(windows)]
static MAIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Puts the menu windows open at their places, at each pass of the main window `main`.
#[cfg(windows)]
pub(crate) fn place(ctx: &egui::Context, main: u64) {
    MAIN.store(main, Ordering::Relaxed);
    ctx.with_plugin(|menus: &mut MenuWindows| menus.place(ctx));
}

/// The menus shown by the current window, submenus and their tooltips included, from the back
/// to the front. Not the messages, which take no click, nor what a dialog dims its window with.
fn open_menus(ctx: &egui::Context) -> Vec<(egui::LayerId, egui::Rect)> {
    if !ctx.any_popup_open() {
        return Vec::new();
    }
    let content = ctx.content_rect();
    let mut layers: Vec<(egui::LayerId, egui::Rect)> = ctx.memory(|m| {
        let visible = m.areas().visible_layer_ids();
        // Areas just opened are not in the order yet.
        let known: Vec<egui::LayerId> = m.layer_ids().collect();
        let new = visible.iter().copied().filter(|l| !known.contains(l));
        (known.iter().copied())
            .filter(|l| visible.contains(l))
            .chain(new)
            .filter(|l| matches!(l.order, egui::Order::Foreground | egui::Order::Tooltip))
            .filter_map(|l| Some((l, m.area_rect(l.id)?)))
            .filter(|(_, r)| r.width() >= 1.0 && r.height() >= 1.0 && !r.contains_rect(content))
            .collect()
    });
    layers.retain(|(l, _)| {
        l.order == egui::Order::Tooltip
            || egui::AreaState::load(ctx, l.id).is_some_and(|a| a.interactable)
    });
    layers.sort_by_key(|(l, _)| l.order);
    layers
}

/// Closes the menus of the current window alone. egui's `close_all` closes those of every window:
/// on a busy machine, the one just opened in the window clicked.
fn close_menus(ctx: &egui::Context) {
    let shown: Vec<egui::Id> = ctx.memory(|m| {
        let areas = m.areas().visible_layer_ids();
        areas.into_iter().map(|l| l.id).collect()
    });
    for id in shown {
        egui::Popup::close_id(ctx, id);
    }
}

impl MenuWindows {
    fn new(transparent: bool) -> Self {
        Self {
            transparent,
            copies: HashMap::new(),
            pointer: Pointer::default(),
            left: HashSet::new(),
            focused: HashSet::new(),
            clicked: None,
        }
    }

    /// Whether `owner` just lost the focus to a click elsewhere: its menus close, as the
    /// system's do. Hidden but still open, they would take the next click on their title to
    /// close. Not after a click in the menu: a list of effects stays open behind the editor
    /// opened from it.
    fn left_for_another(&mut self, owner: egui::ViewportId, focused: bool) -> bool {
        if focused {
            self.focused.insert(owner);
            return false;
        }
        let from_menu = |at: Instant| at.elapsed() < Duration::from_secs(1);
        self.focused.remove(&owner) && !self.clicked.is_some_and(from_menu)
    }

    /// Puts the menu windows at their places. A new one is made hidden, placed off the screen,
    /// shown there, drawn, then seen: Windows would show it large and framed first. The steps
    /// go on in the passes of the window showing the menu, which would hold back the main one's
    /// while the menu appears.
    #[cfg(windows)]
    fn place(&self, ctx: &egui::Context) {
        use audiostrada_plugins::window::{MenuPlace, place_menu_windows};
        let open: Vec<&(egui::ViewportId, Arc<Mutex<Copied>>)> = (self.copies.values())
            .filter(|(_, copy)| Arc::strong_count(copy) > 1)
            .collect();
        let places: Vec<MenuPlace> = open
            .iter()
            .map(|(_, copy)| {
                let mut copy = locked(copy);
                copy.seen = copy.placed && copy.shown;
                MenuPlace {
                    title: copy.place.0.clone(),
                    place: copy.place.1.map(|v| v.round() as i32),
                    drawn: copy.seen,
                }
            })
            .collect();
        let placed = place_menu_windows(MAIN.load(Ordering::Relaxed), &places);
        for (owner, copy) in open {
            let mut copy = locked(copy);
            if !copy.placed {
                copy.placed = placed.contains(&copy.place.0);
                ctx.request_repaint_of(*owner);
            }
        }
    }

    fn showing(&self, owner: egui::ViewportId) -> bool {
        self.copies
            .values()
            .any(|(o, copy)| *o == owner && Arc::strong_count(copy) > 1)
    }
}

impl egui::Plugin for MenuWindows {
    fn debug_name(&self) -> &'static str {
        "audiostrada-menu-windows"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let focused = ctx.input(|i| i.focused);
        if self.left_for_another(ctx.viewport_id(), focused) {
            close_menus(ctx);
        }
        #[cfg(windows)]
        if self.showing(ctx.viewport_id()) {
            self.place(ctx);
        }
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let owner = ctx.viewport_id();
        // The windows closed since.
        self.copies
            .retain(|_, (_, copy)| Arc::strong_count(copy) > 1);
        if ctx.embed_viewports() || self.copies.contains_key(&owner) {
            return;
        }
        // Nothing lowers these windows behind another application: without the focus, they go.
        let active = application_active();
        let inner = ctx.input(|i| i.viewport().inner_rect.filter(|_| i.focused || active));
        let Some(inner) = inner else {
            return;
        };
        let visuals = ctx.global_style().visuals.clone();
        let (margin, fill) = if self.transparent {
            (visuals.popup_shadow.margin(), None)
        } else {
            (egui::epaint::MarginF32::ZERO, Some(visuals.window_fill))
        };
        for (layer, rect) in open_menus(&ctx) {
            let shapes: Vec<ClippedShape> = ctx.graphics(|g| {
                g.get(layer)
                    .map(|list| list.all_entries().cloned().collect())
                    .unwrap_or_default()
            });
            if shapes.is_empty() {
                continue;
            }
            let rect = rect + margin;
            let id = egui::ViewportId::from_hash_of(("menu-window", owner, layer.id));
            let title = format!("{MENU_TITLE}{:x}", id.0.value());
            let (_, copy) = self
                .copies
                .entry(id)
                .or_insert_with(|| (owner, Arc::default()));
            let (shown, placed) = {
                let mut copy = locked(copy);
                copy.textures = textures(&ctx, &shapes);
                copy.shapes = shapes;
                copy.corner = rect.min.to_vec2();
                copy.scale = ctx.pixels_per_point();
                copy.fill = fill;
                copy.place = (title.clone(), windowing::on_desktop(&ctx, inner, rect));
                (copy.shown, copy.placed)
            };
            if self.transparent && shown {
                ctx.graphics_mut(|g| *g.entry(layer) = Default::default());
            }
            let mut builder = egui::ViewportBuilder::default()
                .with_title(title)
                .with_decorations(false)
                .with_resizable(false)
                .with_transparent(self.transparent)
                .with_has_shadow(false)
                .with_taskbar(false)
                .with_active(false)
                .with_override_redirect(true)
                .with_window_type(egui::X11WindowType::PopupMenu)
                .with_position(inner.min + rect.min.to_vec2())
                .with_inner_size(rect.size());
            // Elsewhere, override-redirect windows are above all.
            if cfg!(any(windows, target_os = "macos")) {
                builder = builder.with_always_on_top();
            }
            // See `MenuWindows::place`.
            if cfg!(windows) {
                builder = builder.with_visible(placed);
            }
            let (copy, pointer) = (Arc::clone(copy), Arc::clone(&self.pointer));
            ctx.show_viewport_deferred(id, builder, move |ui, _| {
                show(ui, owner, &copy, &pointer);
            });
            if cfg!(windows) && !placed {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_of(id);
            }
        }
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        let owner = input.viewport_id;
        #[cfg(target_os = "macos")]
        if self.showing(owner)
            && let Some(at) = audiostrada_plugins::window::pointer()
        {
            put_moves_back(input, egui::Pos2::from(at) / _ctx.zoom_factor());
        }
        let events = locked(&self.pointer).remove(&owner);
        if let Some(events) = events {
            let click = |e: &egui::Event| matches!(e, egui::Event::PointerButton { .. });
            if events.iter().any(click) {
                self.clicked = Some(Instant::now());
            }
            // What was over the menu comes first: the pointer may be back in the window since.
            input.events.splice(0..0, events);
        }
        // Going from a window to its menu leaves it: it is told once the menu is closed, if
        // the pointer has not come back since.
        let showing = self.showing(owner);
        if !showing && !self.left.contains(&owner) {
            return;
        }
        for event in &input.events {
            match event {
                egui::Event::PointerGone => {
                    self.left.insert(owner);
                }
                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } => {
                    self.left.remove(&owner);
                }
                _ => {}
            }
        }
        input
            .events
            .retain(|e| !matches!(e, egui::Event::PointerGone));
        if !showing && self.left.remove(&owner) {
            input.events.push(egui::Event::PointerGone);
        }
    }
}

/// The moves told to a window showing a menu, where the pointer is: `at` on the desktop, in
/// egui's points. As it enters a submenu's window, macOS may tell the other window of a move in
/// the submenu's coordinates: that was over "File", which opened in place of the submenu.
#[cfg(any(target_os = "macos", test))]
fn put_moves_back(input: &mut egui::RawInput, at: egui::Pos2) {
    let Some(inner) = input.viewport().inner_rect else {
        return;
    };
    for event in &mut input.events {
        if let egui::Event::PointerMoved(pos) = event {
            *pos = at - inner.min.to_vec2();
        }
    }
}

/// The textures `shapes` are painted with, kept as long as these handles. egui frees those of a
/// colour picker's gradients once a pass goes without them, and the pass of the menu's window
/// is one.
fn textures(ctx: &egui::Context, shapes: &[ClippedShape]) -> Vec<egui::TextureHandle> {
    let mut used = HashSet::new();
    shapes
        .iter()
        .for_each(|s| add_textures(&s.shape, &mut used));
    let manager = ctx.tex_manager();
    {
        let mut manager = manager.write();
        used.retain(|&id| manager.meta(id).is_some());
        used.iter().for_each(|&id| manager.retain(id));
    }
    used.into_iter()
        .map(|id| egui::TextureHandle::new(Arc::clone(&manager), id))
        .collect()
}

fn add_textures(shape: &Shape, to: &mut HashSet<egui::TextureId>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| add_textures(s, to)),
        _ => {
            to.insert(shape.texture_id());
        }
    }
}

/// A menu window's pass: the copy drawn, the pointer handed to the menu's own window.
fn show(ui: &mut egui::Ui, owner: egui::ViewportId, copy: &Mutex<Copied>, pointer: &Pointer) {
    let ctx = ui.ctx().clone();
    let mut copy = locked(copy);
    let first = !std::mem::replace(&mut copy.shown, true);
    if cfg!(windows) && !copy.seen {
        ctx.request_repaint_of(owner);
    }
    #[cfg(target_os = "macos")]
    if first {
        audiostrada_plugins::window::dress_menu_window(&copy.place.0);
        // The menu under this window goes, and its shadow with it.
        ctx.request_repaint_of(owner);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = first;
    // The same size in pixels, should this window be on a screen of another scale.
    let scale = copy.scale / ctx.pixels_per_point();
    let to_window = TSTransform::new(-copy.corner * scale, scale);
    let painter = ctx.layer_painter(egui::LayerId::background());
    if let Some(fill) = copy.fill {
        painter.rect_filled(ctx.content_rect(), 0.0, fill);
    }
    for ClippedShape {
        clip_rect, shape, ..
    } in &copy.shapes
    {
        let mut shape = shape.clone();
        shape.transform(to_window);
        painter.with_clip_rect(to_window * *clip_rect).add(shape);
    }
    // The keyboard stays with the other window: so do the keys held.
    let held = ctx.input_for(owner, |i| i.modifiers);
    let events: Vec<egui::Event> = ctx.input(|i| {
        let events = i.raw.events.iter().cloned();
        events
            .filter_map(|e| for_owner(e, to_window.inverse(), held))
            .collect()
    });
    if !events.is_empty() {
        locked(pointer).entry(owner).or_default().extend(events);
        ctx.request_repaint_of(owner);
    }
}

/// An event over a menu window as the window the menu belongs to must get it.
fn for_owner(event: egui::Event, to: TSTransform, held: egui::Modifiers) -> Option<egui::Event> {
    match event {
        egui::Event::PointerMoved(at) => Some(egui::Event::PointerMoved(to * at)),
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            ..
        } => Some(egui::Event::PointerButton {
            pos: to * pos,
            button,
            pressed,
            modifiers: held,
        }),
        egui::Event::MouseWheel {
            unit,
            delta,
            phase,
            source,
            ..
        } => Some(egui::Event::MouseWheel {
            unit,
            delta,
            phase,
            source,
            modifiers: held,
        }),
        egui::Event::PointerGone => Some(egui::Event::PointerGone),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use egui::{Event, Pos2, Rect, ViewportId, pos2, vec2};

    use super::*;

    /// A window at (100, 50) on the desktop with a menu open at (20, 30), as `raw` finds it.
    struct Fixture {
        ctx: egui::Context,
        hovered: bool,
        /// The menu holds a colour picker.
        color: Option<egui::Color32>,
    }

    impl Fixture {
        fn new(transparent: bool) -> Self {
            let ctx = egui::Context::default();
            ctx.set_embed_viewports(false);
            ctx.add_plugin(MenuWindows::new(transparent));
            Self {
                ctx,
                hovered: false,
                color: None,
            }
        }

        fn frame(&mut self, focused: bool, open: bool, events: Vec<Event>) -> egui::FullOutput {
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                focused,
                events,
                ..Default::default()
            };
            raw.viewports.get_mut(&ViewportId::ROOT).unwrap().inner_rect =
                Some(Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0)));
            let mut output = self.ctx.clone().run_ui(raw, |ui| {
                let at = egui::PopupAnchor::Position(pos2(20.0, 30.0));
                let id = egui::Id::unique("menu");
                egui::Popup::new(id, ui.ctx().clone(), at, ui.layer_id())
                    .open(open)
                    .show(|ui| {
                        self.hovered = ui.button("An entry of the menu").hovered();
                        if let Some(color) = &mut self.color {
                            let alpha = egui::color_picker::Alpha::Opaque;
                            egui::color_picker::color_picker_color32(ui, color, alpha);
                        }
                    });
            });
            output.textures_delta.clear();
            output
        }

        /// The second pass on: the first one only measures the menu.
        fn open(&mut self, focused: bool) -> Vec<egui::ViewportOutput> {
            self.frame(focused, true, Vec::new());
            let output = self.frame(focused, true, Vec::new());
            output
                .viewport_output
                .into_iter()
                .filter(|(id, _)| *id != ViewportId::ROOT)
                .map(|(_, v)| v)
                .collect()
        }
    }

    #[test]
    fn a_menu_opens_a_window_over_it_that_leaves_the_focus() {
        let windows = Fixture::new(false).open(true);
        assert_eq!(windows.len(), 1);
        let builder = &windows[0].builder;
        assert!(builder.title.as_ref().unwrap().starts_with(MENU_TITLE));
        assert_eq!(builder.active, Some(false));
        let at = builder.position.unwrap();
        assert!(
            at.distance(pos2(120.0, 80.0)) < 8.0,
            "over the menu, on the desktop: {at:?}"
        );
    }

    #[test]
    fn a_transparent_menu_window_leaves_room_for_the_shadow() {
        let size = |transparent| {
            let windows = Fixture::new(transparent).open(true);
            windows[0].builder.inner_size.unwrap()
        };
        let (plain, shadow) = (size(false), size(true));
        assert!(shadow.x > plain.x && shadow.y > plain.y);
    }

    #[test]
    fn a_colour_picker_keeps_its_gradients_while_its_window_draws() {
        let mut f = Fixture::new(false);
        f.color = Some(egui::Color32::from_rgb(30, 33, 38));
        f.open(true);
        let (window, shapes) = f
            .ctx
            .with_plugin(|m: &mut MenuWindows| {
                let (id, (_, copy)) = m.copies.iter().next().unwrap();
                (*id, locked(copy).shapes.clone())
            })
            .unwrap();
        let mut used = HashSet::new();
        shapes
            .iter()
            .for_each(|s| add_textures(&s.shape, &mut used));
        assert!(used.len() > 2, "the font and the gradients: {used:?}");
        // The passes of the menu's own window, where the picker itself is not run.
        for _ in 0..3 {
            let raw = egui::RawInput {
                viewport_id: window,
                viewports: [ViewportId::ROOT, window]
                    .map(|id| (id, egui::ViewportInfo::default()))
                    .into_iter()
                    .collect(),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0))),
                ..Default::default()
            };
            f.ctx.clone().run_ui(raw, |_| {}).textures_delta.clear();
        }
        let manager = f.ctx.tex_manager();
        let manager = manager.read();
        let gone = used.iter().filter(|id| manager.meta(**id).is_none());
        assert_eq!(gone.count(), 0, "textures freed while they are shown");
    }

    #[test]
    fn menu_windows_go_with_the_focus_and_with_the_menu() {
        assert!(Fixture::new(false).open(false).is_empty());
        let mut f = Fixture::new(false);
        assert_eq!(f.open(true).len(), 1);
        let output = f.frame(true, false, Vec::new());
        assert_eq!(output.viewport_output.len(), 1, "only the window itself");
    }

    #[test]
    fn menus_close_when_a_click_elsewhere_takes_the_focus() {
        let window = ViewportId::ROOT;
        let mut menus = MenuWindows::new(false);
        assert!(!menus.left_for_another(window, false), "never had it");
        assert!(!menus.left_for_another(window, true));
        assert!(menus.left_for_another(window, false));
        assert!(!menus.left_for_another(window, false), "once");
        // An editor opened from the list takes the focus: the list stays.
        menus.left_for_another(window, true);
        menus.clicked = Some(Instant::now());
        assert!(!menus.left_for_another(window, false));
    }

    #[test]
    fn a_window_left_closes_its_menus_and_not_the_one_opened_elsewhere() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        ctx.add_plugin(MenuWindows::new(false));
        let (main, effect) = (ViewportId::ROOT, ViewportId::from_hash_of("effect"));
        let pass = |window: ViewportId, focused: bool, opens: bool| {
            let raw = egui::RawInput {
                viewport_id: window,
                viewports: [(main, Default::default()), (effect, Default::default())]
                    .into_iter()
                    .collect(),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                focused,
                ..Default::default()
            };
            let mut open = false;
            let mut output = ctx.run_ui(raw, |ui| {
                let id = egui::Id::unique(("menu", window));
                if opens {
                    egui::Popup::open_id(ui.ctx(), id);
                }
                let at = egui::PopupAnchor::Position(pos2(20.0, 30.0));
                open = egui::Popup::new(id, ui.ctx().clone(), at, ui.layer_id())
                    .open_memory(None)
                    .show(|ui| ui.label("An entry"))
                    .is_some();
            });
            output.textures_delta.clear();
            open
        };
        assert!(pass(effect, true, true));
        // The click in the main window opens its menu before the effect knows it lost the focus.
        assert!(pass(main, false, true));
        assert!(!pass(effect, false, false), "its own closes");
        assert!(pass(main, true, false), "the one just opened stays");
        assert!(!pass(main, false, false));
    }

    #[test]
    fn the_pointer_over_a_menu_window_reaches_the_menu() {
        let mut f = Fixture::new(false);
        f.open(true);
        let over = pos2(45.0, 45.0);
        let pointer = f
            .ctx
            .with_plugin(|m: &mut MenuWindows| Arc::clone(&m.pointer))
            .unwrap();
        locked(&pointer).insert(ViewportId::ROOT, vec![Event::PointerMoved(over)]);
        // Leaving the window for its menu is not leaving the menu.
        f.frame(true, true, vec![Event::PointerGone]);
        f.frame(true, true, vec![Event::PointerGone]);
        assert!(f.hovered);
        // It is told once the menu is closed.
        f.frame(true, false, Vec::new());
        f.frame(true, false, Vec::new());
        f.frame(true, false, Vec::new());
        assert_eq!(f.ctx.input(|i| i.pointer.latest_pos()), None);
    }

    #[test]
    fn a_pointer_back_in_the_window_is_not_sent_back_to_the_menu() {
        let mut f = Fixture::new(false);
        f.open(true);
        let pointer = f
            .ctx
            .with_plugin(|m: &mut MenuWindows| Arc::clone(&m.pointer))
            .unwrap();
        let over = Event::PointerMoved(pos2(45.0, 45.0));
        locked(&pointer).insert(ViewportId::ROOT, vec![over, Event::PointerGone]);
        let back = pos2(500.0, 400.0);
        f.frame(true, true, vec![Event::PointerMoved(back)]);
        assert_eq!(f.ctx.input(|i| i.pointer.latest_pos()), Some(back));
    }

    #[test]
    fn only_menus_get_windows_from_the_back_to_the_front() {
        let ctx = egui::Context::default();
        let ids = ["first", "second", "third"].map(egui::Id::unique);
        let mut found = Vec::new();
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                let ctx = ui.ctx().clone();
                let area = |id, click: bool, at: Pos2| {
                    egui::Area::new(id)
                        .order(egui::Order::Foreground)
                        .interactable(click)
                        .fixed_pos(at)
                };
                area(egui::Id::unique("message"), false, pos2(600.0, 500.0))
                    .show(&ctx, |ui| ui.label("Saved"));
                area(egui::Id::unique("backdrop"), true, Pos2::ZERO).show(&ctx, |ui| {
                    ui.allocate_space(vec2(800.0, 600.0));
                });
                for (i, id) in ids.into_iter().enumerate() {
                    let at = egui::PopupAnchor::Position(pos2(20.0 + 30.0 * i as f32, 30.0));
                    egui::Popup::new(id, ctx.clone(), at, ui.layer_id())
                        .open(true)
                        .show(|ui| ui.button("An entry"));
                }
                ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, ids[0]));
                found = open_menus(&ctx).into_iter().map(|(l, _)| l.id).collect();
            });
            output.textures_delta.clear();
        }
        assert_eq!(found, [ids[1], ids[2], ids[0]]);
    }

    #[test]
    fn a_move_told_in_the_coordinates_of_a_submenu_is_put_back_where_the_pointer_is() {
        let mut input = egui::RawInput::default();
        let window = Rect::from_min_size(pos2(0.0, 62.0), vec2(3008.0, 1540.0));
        let root = input.viewports.entry(ViewportId::ROOT).or_default();
        root.inner_rect = Some(window);
        input.events = vec![Event::PointerMoved(pos2(42.0, 6.0)), Event::Copy];
        put_moves_back(&mut input, pos2(436.0, 107.0));
        let expected = [Event::PointerMoved(pos2(436.0, 45.0)), Event::Copy];
        assert_eq!(input.events, expected);
    }

    #[test]
    fn events_are_placed_in_the_window_of_the_menu() {
        // A menu 200 points right and 100 down, shown at half the scale.
        let to_window = TSTransform::new(-vec2(200.0, 100.0) * 0.5, 0.5);
        let ctrl = egui::Modifiers::CTRL;
        let moved = for_owner(
            Event::PointerMoved(pos2(10.0, 5.0)),
            to_window.inverse(),
            ctrl,
        );
        assert_eq!(moved, Some(Event::PointerMoved(pos2(220.0, 110.0))));
        let copy = for_owner(Event::Copy, to_window.inverse(), ctrl);
        assert_eq!(copy, None, "the keyboard is not theirs");
    }
}
