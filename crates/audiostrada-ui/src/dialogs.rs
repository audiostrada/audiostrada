//! Native file dialogs. They run on a thread of their own: waiting for them on the interface
//! thread froze the window, and the system offered to kill AudioStrada.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use eframe::egui;
#[cfg(windows)]
use raw_window_handle::Win32WindowHandle;
#[cfg(all(unix, not(target_os = "macos")))]
use raw_window_handle::XlibWindowHandle;
#[cfg(not(target_os = "macos"))]
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, WindowHandle,
};

use audiostrada_core::ProjectPaths;
use audiostrada_core::file::EXTENSION;

use crate::i18n::tr;

pub(crate) const AUDIO_EXTENSIONS: [&str; 19] = [
    "wav", "wave", "aif", "aiff", "aifc", "flac", "mp3", "mp2", "ogg", "oga", "caf", "m4a", "m4b",
    "aac", "mp4", "mov", "mka", "mkv", "webm",
];

type Slot<T> = Arc<Mutex<Receiver<Option<T>>>>;

/// File dialogs open now.
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// Whether a file dialog is open: floating windows then stay at the normal level, under it.
pub fn any_open() -> bool {
    OPEN.load(Ordering::Relaxed) > 0
}

thread_local! {
    /// The window the dialog of this thread was asked from, 0 for the main one.
    static OPENER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// One of AudioStrada's windows, as the parent of the system's dialogs.
#[cfg(not(target_os = "macos"))]
struct Parent(RawWindowHandle);

#[cfg(not(target_os = "macos"))]
impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the system refuses a window closed meanwhile.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

#[cfg(not(target_os = "macos"))]
impl HasDisplayHandle for Parent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

/// A file dialog that belongs to the window it is asked from: never behind it, and the focus
/// goes back to it. Not on macOS, whose panels are already above every window and would become sheets.
pub(crate) fn file_dialog() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(not(target_os = "macos"))]
    if let Some(parent) = parent_window() {
        return dialog.set_parent(&parent);
    }
    dialog
}

#[cfg(not(target_os = "macos"))]
fn opener() -> u64 {
    match OPENER.get() {
        0 => audiostrada_plugins::window::parent(),
        window => window,
    }
}

#[cfg(windows)]
fn parent_window() -> Option<Parent> {
    let hwnd = std::num::NonZeroIsize::new(opener() as isize)?;
    Some(Parent(Win32WindowHandle::new(hwnd).into()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parent_window() -> Option<Parent> {
    let window = opener();
    (window != 0).then(|| Parent(XlibWindowHandle::new(window as _).into()))
}

/// The system's window of the viewport running, 0 for the main one.
fn current_window(ctx: &egui::Context) -> u64 {
    #[cfg(not(target_os = "macos"))]
    if ctx.viewport_id() != egui::ViewportId::ROOT && !ctx.embed_viewports() {
        return crate::windowing::title_of(ctx, ctx.viewport_id())
            .and_then(|title| audiostrada_plugins::window::window_titled(&title))
            .unwrap_or(0);
    }
    let _ = ctx;
    0
}

fn key(id: impl Hash + Debug) -> egui::Id {
    egui::Id::unique(("file-dialog", id))
}

/// Set once a panel of macOS closed: it took the releases of the keys held.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Default)]
struct KeysToLetGo;

/// Notes every key as let go of after a panel of macOS, at the start of the next pass. egui, told
/// that the window lost the keyboard once it has it again, kept them held: the next Cmd+S passed
/// for a repeat and saved nothing. Not during the pass of the panel: egui opens again, empty, a
/// window closed meanwhile whose input is asked for.
#[cfg(any(target_os = "macos", test))]
pub fn let_go_of_keys(ctx: &egui::Context, raw_input: &egui::RawInput) {
    let after = ctx.data_mut(|d| d.remove_temp::<KeysToLetGo>(egui::Id::NULL));
    if after.is_none() {
        return;
    }
    for &window in raw_input.viewports.keys() {
        ctx.input_mut_for(window, |i| {
            i.keys_down.clear();
            i.modifiers = egui::Modifiers::NONE;
        });
    }
}

/// Opens `dialog` (a blocking rfd call) without blocking the interface, unless one with the
/// same `id` is already open.
pub fn start<T: Send + 'static>(
    ctx: &egui::Context,
    id: impl Hash + Debug,
    dialog: impl FnOnce() -> Option<T> + Send + 'static,
) {
    let key = key(id);
    // An answer nobody took (its window was closed) is dropped.
    let open = ctx
        .data(|d| d.get_temp::<Slot<T>>(key))
        .is_some_and(|slot| {
            slot.lock()
                .is_ok_and(|rx| matches!(rx.try_recv(), Err(TryRecvError::Empty)))
        });
    if open {
        return;
    }
    let (tx, rx) = channel();
    ctx.data_mut(|d| d.insert_temp::<Slot<T>>(key, Arc::new(Mutex::new(rx))));
    // Tests have no screen: a dialog gets the answer waiting for it, or is cancelled.
    #[cfg(test)]
    if true {
        let _ = tx.send(tests::answered());
        return;
    }
    // macOS shows its panels from the main thread only, and keeps the window alive meanwhile.
    if cfg!(target_os = "macos") {
        #[cfg(target_os = "macos")]
        audiostrada_plugins::window::stop_floating();
        let _ = tx.send(dialog());
        #[cfg(target_os = "macos")]
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, KeysToLetGo));
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        return;
    }
    OPEN.fetch_add(1, Ordering::Relaxed);
    for id in [
        egui::ViewportId::ROOT,
        ctx.viewport_id(),
        ctx.parent_viewport_id(),
    ] {
        ctx.request_repaint_of(id);
    }
    let window = current_window(ctx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        OPENER.set(window);
        // The floating windows go down first: GNOME opens a new window under an "always on
        // top" one of the application. Plugin hosts look every 200 ms.
        let wait = if cfg!(windows) { 200 } else { 350 };
        std::thread::sleep(std::time::Duration::from_millis(wait));
        let chosen = dialog();
        OPEN.fetch_sub(1, Ordering::Relaxed);
        let _ = tx.send(chosen);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        ctx.request_repaint();
    });
}

/// The answer of the dialog `id` once closed: `Some(None)` when cancelled.
pub fn answer<T: Send + 'static>(ctx: &egui::Context, id: impl Hash + Debug) -> Option<Option<T>> {
    let key = key(id);
    let slot = ctx.data(|d| d.get_temp::<Slot<T>>(key))?;
    let answer = slot.lock().ok()?.try_recv().ok()?;
    ctx.data_mut(|d| d.remove::<Slot<T>>(key));
    Some(answer)
}

/// For widgets drawn every frame: opens the dialog when `open`, and gives what was chosen.
pub fn ask<T: Send + 'static>(
    ctx: &egui::Context,
    id: impl Hash + Debug + Copy,
    open: bool,
    dialog: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    if open {
        start(ctx, id, dialog);
    }
    answer(ctx, id).flatten()
}

fn folders_file() -> Option<PathBuf> {
    crate::config_dir().map(|d| d.join("audiostrada").join("folders.json"))
}

/// The folders files were last picked from, by kind, kept in `folders.json`.
fn folders() -> BTreeMap<String, PathBuf> {
    folders_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn last_folder(kind: &str) -> Option<PathBuf> {
    folders().remove(kind).filter(|d| d.is_dir())
}

/// `dialog` opening where files of `kind` were last picked or saved.
pub fn in_last_folder(dialog: rfd::FileDialog, kind: &str) -> rfd::FileDialog {
    match last_folder(kind) {
        Some(dir) => dialog.set_directory(dir),
        None => dialog,
    }
}

/// Remembers the folder of `picked` for the next dialog of `kind`, and gives it back.
pub fn remembered(kind: &str, picked: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(file) = &picked {
        remember_folder(kind, file);
    }
    picked
}

/// Remembers the folder `dir` itself, picked as a folder, for the next dialog of `kind`.
pub fn remembered_dir(kind: &str, picked: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(dir) = &picked {
        store_folder(kind, dir);
    }
    picked
}

pub(crate) fn remember_folder(kind: &str, picked: &Path) {
    if let Some(dir) = picked.parent() {
        store_folder(kind, dir);
    }
}

fn store_folder(kind: &str, dir: &Path) {
    let Some(file) = folders_file() else {
        return;
    };
    let mut all = folders();
    all.insert(kind.to_owned(), dir.to_path_buf());
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&all) {
        let _ = std::fs::write(file, json);
    }
}

fn audio_dialog(title: &str) -> rfd::FileDialog {
    let dialog = file_dialog()
        .set_title(title)
        .add_filter(tr("Audio"), &AUDIO_EXTENSIONS);
    in_last_folder(dialog, "audio")
}

pub fn pick_audio_file() -> Option<PathBuf> {
    let file = audio_dialog(tr("Locate audio file")).pick_file()?;
    remember_folder("audio", &file);
    Some(file)
}

pub fn pick_audio_files() -> Option<Vec<PathBuf>> {
    let files = audio_dialog(tr("Import audio")).pick_files()?;
    if let Some(first) = files.first() {
        remember_folder("audio", first);
    }
    Some(files)
}

pub fn pick_project() -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Open project"))
        .add_filter(tr("AudioStrada project"), &[EXTENSION])
        .add_filter(tr("Project of another DAW"), &OTHER_DAWS);
    // A project sits in a folder of its own: the next one is offered from the folder above.
    let file = in_last_folder(dialog, "project").pick_file()?;
    remember_folder("project", file.parent().unwrap_or(&file));
    Some(file)
}

/// What `audiostrada_interchange` reads: DAWproject (Bitwig, Studio One, Cubase…) and Reaper.
const OTHER_DAWS: [&str; 2] = ["dawproject", "rpp"];

pub fn pick_other_project() -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Open a project of another DAW"))
        .add_filter(tr("DAWproject or Reaper project"), &OTHER_DAWS);
    remembered(
        "other-project",
        in_last_folder(dialog, "other-project").pick_file(),
    )
}

pub fn save_dawproject(name: &str) -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Export as DAWproject"))
        .set_file_name(format!("{name}.dawproject"))
        .add_filter("DAWproject", &["dawproject"]);
    remembered(
        "other-project",
        in_last_folder(dialog, "other-project").save_file(),
    )
}

pub fn save_project(name: &str) -> Option<ProjectPaths> {
    let dialog = file_dialog()
        .set_title(tr("Save project"))
        .add_filter(tr("AudioStrada project"), &[EXTENSION])
        .set_file_name(format!("{name}.{EXTENSION}"))
        .set_can_create_directories(true);
    let chosen = in_last_folder(dialog, "project").save_file()?;
    let location = project_location(&chosen);
    // Where the project's folder was made, for the next one.
    if let Some(folder) = location.file.parent() {
        remember_folder("project", folder);
    }
    Some(location)
}

/// Where a project chosen as `chosen` is stored: in a folder of its own name, unless the user
/// already picked a location inside such a folder.
pub fn project_location(chosen: &Path) -> ProjectPaths {
    let file = chosen.with_extension(EXTENSION);
    let stem = file.file_stem().unwrap_or_default();
    let parent = file.parent().unwrap_or(Path::new("."));
    if parent.file_name() == Some(stem) {
        ProjectPaths::new(file)
    } else {
        ProjectPaths::in_new_folder(parent, &stem.to_string_lossy())
    }
}

pub fn pick_midi_file() -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Import MIDI file"))
        .add_filter(tr("MIDI file"), &["mid", "midi"]);
    remembered("midi", in_last_folder(dialog, "midi").pick_file())
}

pub fn save_midi_file(name: &str) -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Export MIDI file"))
        .set_file_name(format!("{name}.mid"))
        .add_filter(tr("MIDI file"), &["mid"]);
    remembered("midi", in_last_folder(dialog, "midi").save_file())
}

pub fn save_archive(name: &str) -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Archive project"))
        .set_file_name(format!("{name}.tar.gz"))
        .add_filter(tr("Project archive"), &["gz"]);
    remembered("archive", in_last_folder(dialog, "archive").save_file())
}

pub fn save_audio_file(name: &str, extension: &str) -> Option<PathBuf> {
    let dialog = file_dialog()
        .set_title(tr("Export track"))
        .set_file_name(format!("{name}.{extension}"))
        .add_filter(tr("Audio file"), &[extension]);
    remembered("export", in_last_folder(dialog, "export").save_file())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::any::Any;
    use std::cell::RefCell;

    thread_local! {
        static ANSWER: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
    }

    /// What the next dialog opened will be answered.
    pub(crate) fn will_answer<T: 'static>(answer: T) {
        ANSWER.with(|a| *a.borrow_mut() = Some(Box::new(answer)));
    }

    pub(super) fn answered<T: 'static>() -> Option<T> {
        let answer = ANSWER.with(RefCell::take)?;
        Some(*answer.downcast().expect("an answer to another dialog"))
    }

    #[test]
    fn the_folder_a_file_was_picked_from_is_offered_next_time() {
        let dir = audiostrada_core::scratch::dir("last-folder");
        std::fs::create_dir_all(&dir).unwrap();
        remember_folder("test-audio", &dir.join("take.wav"));
        assert_eq!(last_folder("test-audio"), Some(dir.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(last_folder("test-audio"), None);
    }

    #[test]
    fn a_key_held_as_a_dialog_opened_is_pressed_anew_after_it() {
        let ctx = egui::Context::default();
        let repeats = |dialog: bool| {
            let raw = egui::RawInput {
                events: vec![crate::dialog::key_press(
                    egui::Key::S,
                    egui::Modifiers::COMMAND,
                )],
                ..Default::default()
            };
            let mut repeats = None;
            let_go_of_keys(&ctx, &raw);
            ctx.run_ui(raw, |ui| {
                repeats = ui.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Key { repeat, .. } => Some(*repeat),
                        _ => None,
                    })
                });
                if dialog {
                    ui.data_mut(|d| d.insert_temp(egui::Id::NULL, KeysToLetGo));
                }
            })
            .drop_without_applying_deltas();
            repeats
        };
        assert_eq!(repeats(false), Some(false));
        // Its release was never seen.
        assert_eq!(repeats(true), Some(true));
        assert_eq!(repeats(false), Some(false));
    }

    #[test]
    fn projects_get_their_own_folder() {
        assert_eq!(
            project_location(Path::new("/music/Song.strada")).file,
            PathBuf::from("/music/Song/Song.strada")
        );
        assert_eq!(
            project_location(Path::new("/music/Song")).file,
            PathBuf::from("/music/Song/Song.strada")
        );
        assert_eq!(
            project_location(Path::new("/music/Song/Song.strada")).file,
            PathBuf::from("/music/Song/Song.strada")
        );
    }
}
