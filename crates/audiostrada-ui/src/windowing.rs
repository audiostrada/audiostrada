//! What the windows besides the main one must do that egui cannot tell the system by itself:
//! where menus have no windows of their own (see [`crate::menu_windows`]), the menus open in
//! each window, which the floating windows over them step aside for, as egui draws a menu inside
//! its window and no system lets it rise above another window.
//!
//! The rules are kept apart from the systems' calls ([`stepping_aside`]) so that they are
//! tested everywhere; each system applies them in its own way (see AGENTS.md, Windowing).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui;

/// A rectangle on the desktop in the system's units (pixels on Windows and X11, points from
/// the top left of the main screen on macOS): left, top, right, bottom.
pub(crate) type Area = [f32; 4];

/// The menus open in one window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Menus {
    pub(crate) viewport: egui::ViewportId,
    /// The window's title, which finds it among the system's windows; `None` for the main one.
    pub(crate) title: Option<String>,
    pub(crate) areas: Vec<Area>,
}

static MENUS: Mutex<Vec<Menus>> = Mutex::new(Vec::new());

/// A floating window's title as given to the system, which finds the window by it.
struct Titled {
    wanted: String,
    title: String,
    seen: Instant,
}

thread_local! {
    static TITLES: RefCell<HashMap<egui::ViewportId, Titled>> = RefCell::new(HashMap::new());
}

/// The title of the window `id` asking for `wanted`: numbered while another open window has
/// it (two equalizers on one track), as the system's windows are told apart by title. Kept as
/// long as the window is open.
pub(crate) fn give_title(ctx: &egui::Context, id: egui::ViewportId, wanted: &str) -> String {
    let open: Vec<egui::ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    TITLES.with(|t| {
        let mut titles = t.borrow_mut();
        // A window just opened is not in the list of viewports yet.
        titles.retain(|v, t| {
            *v == id || open.contains(v) || t.seen.elapsed() < Duration::from_secs(1)
        });
        let kept = titles
            .get(&id)
            .filter(|t| t.wanted == wanted)
            .map(|t| t.title.clone());
        let title = kept.unwrap_or_else(|| {
            unique_title(wanted, |title| {
                titles.iter().any(|(v, t)| *v != id && t.title == title)
            })
        });
        titles.insert(
            id,
            Titled {
                wanted: wanted.to_owned(),
                title: title.clone(),
                seen: Instant::now(),
            },
        );
        title
    })
}

/// `wanted`, or its first free number: "Bass: Strada-EQ (2) — AudioStrada".
fn unique_title(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(wanted) {
        return wanted.to_owned();
    }
    let (name, app) = wanted
        .rfind(" — ")
        .map_or((wanted, ""), |at| wanted.split_at(at));
    (2..)
        .map(|n| format!("{name} ({n}){app}"))
        .find(|title| !taken(title))
        .unwrap_or_else(|| wanted.to_owned())
}

/// The title of a window besides the main one, as given to the system. winit reports none on
/// X11, where egui's own stays empty.
pub(crate) fn title_of(ctx: &egui::Context, id: egui::ViewportId) -> Option<String> {
    TITLES
        .with(|t| t.borrow().get(&id).map(|t| t.title.clone()))
        .or_else(|| ctx.input_for(id, |i| i.viewport().title.clone()))
}

/// Watches every window's passes for open menus (once, at startup).
pub(crate) fn install(ctx: &egui::Context) {
    crate::menu_windows::install(ctx);
    #[cfg(all(unix, not(target_os = "macos")))]
    ctx.on_begin_pass(
        "audiostrada-window-used",
        std::sync::Arc::new(|ui: &mut egui::Ui| note_used(ui.ctx())),
    );
    // With windows of their own, menus are never covered: nothing steps aside.
    if crate::menu_windows::enabled() {
        return;
    }
    ctx.on_end_pass(
        "audiostrada-menus",
        std::sync::Arc::new(|ui: &mut egui::Ui| note_menus(ui.ctx())),
    );
}

/// Linux: a click or a key makes the current window the last one used, which has the focus
/// back once a window opened from it closes.
#[cfg(all(unix, not(target_os = "macos")))]
fn note_used(ctx: &egui::Context) {
    let pressed = |e: &egui::Event| {
        matches!(
            e,
            egui::Event::PointerButton { pressed: true, .. }
                | egui::Event::Key { pressed: true, .. }
        )
    };
    if !ctx.input(|i| i.raw.events.iter().any(pressed)) {
        return;
    }
    let main = audiostrada_plugins::window::parent();
    let viewport = ctx.viewport_id();
    if viewport == egui::ViewportId::ROOT {
        audiostrada_plugins::window::window_used(main, None);
    } else if let Some(title) = title_of(ctx, viewport) {
        audiostrada_plugins::window::window_used(main, Some(&title));
    }
}

/// The menus open in every window, as of their last pass.
pub(crate) fn menus() -> Vec<Menus> {
    MENUS
        .lock()
        .map_or_else(|e| e.into_inner().clone(), |m| m.clone())
}

/// Each window's pass: the menus it shows, on the desktop. A change wakes the main window,
/// whose pass applies the windows' places.
fn note_menus(ctx: &egui::Context) {
    let viewport = ctx.viewport_id();
    let areas = if ctx.any_popup_open() {
        menu_areas(ctx)
    } else {
        Vec::new()
    };
    let title = (viewport != egui::ViewportId::ROOT)
        .then(|| title_of(ctx, viewport))
        .flatten();
    let mut all = MENUS.lock().unwrap_or_else(|e| e.into_inner());
    let before = all.iter().position(|m| m.viewport == viewport);
    let changed = match before {
        Some(k) if areas.is_empty() => {
            all.remove(k);
            true
        }
        Some(k) if all[k].areas == areas => false,
        Some(k) => {
            all[k].areas = areas;
            true
        }
        None if areas.is_empty() => false,
        None => {
            all.push(Menus {
                viewport,
                title,
                areas,
            });
            true
        }
    };
    drop(all);
    if changed {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// The areas shown above the window's content (menus and their submenus, lists of choices),
/// on the desktop.
fn menu_areas(ctx: &egui::Context) -> Vec<Area> {
    let Some(inner) = ctx.input(|i| i.viewport().inner_rect) else {
        return Vec::new();
    };
    let layers: Vec<egui::LayerId> = ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| l.order == egui::Order::Foreground)
            .collect()
    });
    layers
        .into_iter()
        .filter_map(|l| ctx.memory(|m| m.area_rect(l.id)))
        .map(|r| on_desktop(ctx, inner, r))
        .collect()
}

/// A rectangle of the current window, whose content is at `inner`, on the desktop.
pub(crate) fn on_desktop(ctx: &egui::Context, inner: egui::Rect, rect: egui::Rect) -> Area {
    let scale = native_scale(ctx);
    let r = rect.translate(inner.min.to_vec2());
    [r.min.x, r.min.y, r.max.x, r.max.y].map(|v| v * scale)
}

/// From egui's points to the system's units: pixels, or points with the interface's zoom on
/// macOS.
fn native_scale(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") {
        ctx.zoom_factor()
    } else {
        ctx.pixels_per_point()
    }
}

/// A window's outer rectangle on the desktop, in the system's units. From this pass's input:
/// `input_for` would open again a window closed during the pass.
pub(crate) fn outer_area(ctx: &egui::Context, viewport: egui::ViewportId) -> Option<Area> {
    let (rect, native) = ctx.input(|i| {
        let window = i.raw.viewports.get(&viewport)?;
        Some((window.outer_rect?, window.native_pixels_per_point))
    })?;
    let scale = if cfg!(target_os = "macos") {
        ctx.zoom_factor()
    } else {
        ctx.zoom_factor() * native.unwrap_or(1.0)
    };
    Some([
        rect.min.x * scale,
        rect.min.y * scale,
        rect.max.x * scale,
        rect.max.y * scale,
    ])
}

pub(crate) fn overlap(a: &Area, b: &Area) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Which of the floating windows `windows` (an id and its rectangle) must step aside: those
/// over a menu of another window, which then shows it above them. A window never steps aside
/// for its own menus, nor for those of a window it covers no part of the menu of.
pub(crate) fn stepping_aside<K: Copy + PartialEq>(
    windows: &[(K, Area)],
    menus: &[(K, Vec<Area>)],
) -> Vec<(K, K)> {
    let mut aside = Vec::new();
    for &(window, rect) in windows {
        for (owner, areas) in menus {
            if *owner != window && areas.iter().any(|a| overlap(a, &rect)) {
                aside.push((window, *owner));
                break;
            }
        }
    }
    aside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_wanting_the_same_title_are_numbered() {
        let open = [
            "Bass: Strada-EQ — AudioStrada",
            "Bass: Strada-EQ (2) — AudioStrada",
        ];
        let title = |wanted: &str, open: &[&str]| unique_title(wanted, |t| open.contains(&t));
        assert_eq!(title(open[0], &[]), open[0]);
        assert_eq!(title(open[0], &open[..1]), open[1]);
        assert_eq!(title(open[0], &open), "Bass: Strada-EQ (3) — AudioStrada");
        assert_eq!(title("About", &["About"]), "About (2)");
    }

    #[test]
    fn a_window_keeps_its_title_while_it_is_open() {
        let ctx = egui::Context::default();
        let [first, second] = ["a", "b"].map(egui::ViewportId::from_hash_of);
        let wanted = "Voice: Strada-Comp — AudioStrada";
        let numbered = "Voice: Strada-Comp (2) — AudioStrada";
        assert_eq!(give_title(&ctx, first, wanted), wanted);
        assert_eq!(give_title(&ctx, second, wanted), numbered);
        assert_eq!(give_title(&ctx, first, wanted), wanted);
        assert_eq!(give_title(&ctx, second, wanted), numbered);
        assert_eq!(title_of(&ctx, second).as_deref(), Some(numbered));
    }

    /// A list closed in a dialog, whose pass is over before the main window's is.
    #[test]
    fn a_window_closed_during_the_pass_is_not_opened_again_by_asking_where_it_is() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let [dialog, list] = ["dialog", "list"].map(egui::ViewportId::from_hash_of);
        let input = move |id| {
            let info = egui::ViewportInfo {
                native_pixels_per_point: Some(2.0),
                outer_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(10.0, 20.0),
                    egui::vec2(30.0, 40.0),
                )),
                ..Default::default()
            };
            egui::RawInput {
                viewport_id: id,
                viewports: [egui::ViewportId::ROOT, dialog, list]
                    .map(|v| (v, info.clone()))
                    .into_iter()
                    .collect(),
                ..Default::default()
            }
        };
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let mut output = ctx.run_ui(input(viewport.ids.this), |ui| {
                (viewport.viewport_ui_cb)(ui);
            });
            output.textures_delta.clear();
        });
        let mut found = None;
        let mut pass = |open: bool| {
            let mut output = ctx.run_ui(input(egui::ViewportId::ROOT), |ui| {
                let builder = egui::ViewportBuilder::default();
                ui.show_viewport_immediate(dialog, builder.clone(), |ui, _| {
                    if open {
                        ui.show_viewport_deferred(list, builder.clone(), |_, _| {});
                    }
                });
                found = outer_area(ui.ctx(), list);
            });
            output.textures_delta.clear();
            output.viewport_output.contains_key(&list)
        };
        assert!(pass(true));
        assert!(!pass(false));
        // In points on macOS, in pixels elsewhere.
        let scale = if cfg!(target_os = "macos") { 1.0 } else { 2.0 };
        assert_eq!(found, Some([10.0, 20.0, 40.0, 60.0].map(|v| v * scale)));
    }

    #[test]
    fn only_the_windows_over_a_menu_step_aside_for_it() {
        // The main window (0) shows a menu at its top left; an editor (1) covers it, another
        // (2) is elsewhere on the screen, a third (3) on the other screen.
        let menus = [(0, vec![[10.0, 30.0, 210.0, 400.0]])];
        let windows = [
            (1, [100.0, 100.0, 700.0, 500.0]),
            (2, [900.0, 100.0, 1500.0, 500.0]),
            (3, [2000.0, 100.0, 2600.0, 500.0]),
        ];
        assert_eq!(stepping_aside(&windows, &menus), vec![(1, 0)]);
    }

    #[test]
    fn a_window_never_steps_aside_for_its_own_menus() {
        let menus = [(1, vec![[100.0, 100.0, 300.0, 300.0]])];
        let windows = [(1, [0.0, 0.0, 800.0, 600.0])];
        assert!(stepping_aside(&windows, &menus).is_empty());
    }

    #[test]
    fn a_window_steps_aside_for_a_submenu_too() {
        let menus = [(
            0,
            vec![[0.0, 0.0, 100.0, 100.0], [100.0, 40.0, 300.0, 200.0]],
        )];
        let windows = [(1, [250.0, 150.0, 600.0, 600.0])];
        assert_eq!(stepping_aside(&windows, &menus), vec![(1, 0)]);
    }

    #[test]
    fn windows_side_by_side_do_not_overlap() {
        assert!(!overlap(
            &[0.0, 0.0, 100.0, 100.0],
            &[100.0, 0.0, 200.0, 100.0]
        ));
        assert!(overlap(
            &[0.0, 0.0, 100.0, 100.0],
            &[99.0, 99.0, 200.0, 200.0]
        ));
    }
}
