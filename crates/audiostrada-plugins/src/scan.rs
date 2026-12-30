//! Plugin discovery: standard folders per format, a database cached on disk, and scanning in a
//! child process so that a crashing plugin cannot take the application down.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Format, PluginDescriptor};

/// Subcommand of the application binary that scans one file and prints JSON.
pub const SCAN_COMMAND: &str = "plugin-scan";

fn env_dirs(var: &str) -> Vec<PathBuf> {
    std::env::var_os(var)
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default()
}

/// Standard plugin folders of `format` on this system.
pub fn default_dirs(format: Format) -> Vec<PathBuf> {
    let home = dirs_home();
    let mut out = Vec::new();
    match format {
        Format::Clap => {
            out.extend(env_dirs("CLAP_PATH"));
            if cfg!(target_os = "windows") {
                out.extend(
                    std::env::var_os("COMMONPROGRAMFILES").map(|d| PathBuf::from(d).join("CLAP")),
                );
                out.extend(
                    std::env::var_os("LOCALAPPDATA")
                        .map(|d| PathBuf::from(d).join("Programs/Common/CLAP")),
                );
            } else if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Library/Audio/Plug-Ins/CLAP"));
                out.extend(home.map(|h| h.join("Library/Audio/Plug-Ins/CLAP")));
            } else {
                out.extend(home.map(|h| h.join(".clap")));
                out.push(PathBuf::from("/usr/lib/clap"));
                out.push(PathBuf::from("/usr/local/lib/clap"));
            }
        }
        Format::Vst3 => {
            if cfg!(target_os = "windows") {
                out.extend(
                    std::env::var_os("COMMONPROGRAMFILES").map(|d| PathBuf::from(d).join("VST3")),
                );
            } else if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
                out.extend(home.map(|h| h.join("Library/Audio/Plug-Ins/VST3")));
            } else {
                out.extend(home.map(|h| h.join(".vst3")));
                out.push(PathBuf::from("/usr/lib/vst3"));
                out.push(PathBuf::from("/usr/local/lib/vst3"));
            }
        }
        Format::Vst2 => {
            out.extend(env_dirs("VST_PATH"));
            if cfg!(target_os = "windows") {
                out.extend(vst2_registry_dir());
                for var in ["PROGRAMFILES", "COMMONPROGRAMFILES"] {
                    if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                        out.push(base.join("VSTPlugins"));
                        out.push(base.join("Steinberg").join("VSTPlugins"));
                        out.push(base.join("VST2"));
                        out.push(base.join("Steinberg").join("VST2"));
                    }
                }
            } else if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Library/Audio/Plug-Ins/VST"));
                out.extend(home.map(|h| h.join("Library/Audio/Plug-Ins/VST")));
            } else {
                out.extend(home.as_ref().map(|h| h.join(".vst")));
                out.extend(home.map(|h| h.join(".lxvst")));
                out.push(PathBuf::from("/usr/lib/vst"));
                out.push(PathBuf::from("/usr/local/lib/vst"));
                out.push(PathBuf::from("/usr/lib/lxvst"));
            }
        }
        Format::Lv2 => {
            out.extend(env_dirs("LV2_PATH"));
            if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Library/Audio/Plug-Ins/LV2"));
                out.extend(home.map(|h| h.join("Library/Audio/Plug-Ins/LV2")));
            } else if !cfg!(target_os = "windows") {
                out.extend(home.map(|h| h.join(".lv2")));
                out.push(PathBuf::from("/usr/lib/lv2"));
                out.push(PathBuf::from("/usr/local/lib/lv2"));
            }
        }
        Format::Au => {
            if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Library/Audio/Plug-Ins/Components"));
                out.extend(home.map(|h| h.join("Library/Audio/Plug-Ins/Components")));
            }
        }
    }
    // Folders named twice (the registry naming a standard one) are scanned once.
    let mut seen = Vec::new();
    out.retain(|d| {
        let key = d.to_string_lossy().to_lowercase();
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    out
}

/// The VST2 folder installers write in the registry (`HKLM\SOFTWARE\VST`, `VSTPluginsPath`).
#[cfg(windows)]
fn vst2_registry_dir() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the buffer and its size in bytes live through the call.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\VST"),
            w!("VSTPluginsPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    if result.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let dir = String::from_utf16_lossy(&buffer[..len]);
    (!dir.trim().is_empty()).then(|| PathBuf::from(dir.trim()))
}

#[cfg(not(windows))]
fn vst2_registry_dir() -> Option<PathBuf> {
    None
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn extension(format: Format) -> &'static str {
    match format {
        Format::Clap => "clap",
        Format::Vst3 => "vst3",
        // A plain library, or a bundle on macOS.
        Format::Vst2 if cfg!(windows) => "dll",
        Format::Vst2 if cfg!(target_os = "macos") => "vst",
        Format::Vst2 => "so",
        Format::Lv2 => "lv2",
        Format::Au => "component",
    }
}

/// Plugin files and bundles of `format` under `dirs`, recursively.
pub fn find_files(format: Format, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let ext = extension(format);
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = dirs.iter().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                // VST2 folders hold helper libraries too; Windows tells them apart unloaded.
                if format != Format::Vst2 || crate::vst2::may_be_plugin(&path) {
                    out.push(path);
                }
            } else if path.is_dir() && depth < 6 && !(format == Format::Vst2 && is_bundle(&path)) {
                stack.push((path, depth + 1));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A plugin bundle of another format: its libraries are not VST2 plugins.
fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["vst3", "clap", "lv2", "component", "app"]
            .iter()
            .any(|b| e.eq_ignore_ascii_case(b))
    })
}

/// A file modified at `stamp` is still settling at `now` (seconds): less than `settle` ago.
/// A date in the future (a wrong clock) does not hold it back.
fn settling(stamp: u64, now: u64, settle: u64) -> bool {
    stamp <= now && now - stamp < settle
}

/// A VST3 class id (32 hex digits) with its first three fields (4, 2 and 2 bytes)
/// byte-reversed: Steinberg's canonical form, written by other hosts and on macOS and Linux,
/// against the bytes of a Windows plugin, COM style. As `audiostrada_core::vst3_id::swapped`.
fn vst3_swapped(id: &str) -> Option<String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let order = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    Some(
        order
            .iter()
            .map(|&i: &usize| id[i * 2..i * 2 + 2].to_ascii_uppercase())
            .collect(),
    )
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct FileEntry {
    format: Format,
    modified: u64,
    result: Result<Vec<PluginDescriptor>, String>,
}

/// Raised when scans learn more about plugins, so that older caches are scanned again.
const DATABASE_VERSION: u32 = 1;

/// Every plugin found, cached between runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Database {
    #[serde(default)]
    version: u32,
    files: BTreeMap<PathBuf, FileEntry>,
}

impl Database {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|d| d.version == DATABASE_VERSION)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json)
    }

    /// The plugins of `dir` alone, for the tests: those of the system, loaded in the process
    /// of the tests, would take minutes and could crash it.
    pub fn of_folder(dir: &Path) -> Self {
        let mut database = Self::default();
        for format in Format::ALL {
            for path in find_files(format, &[dir.to_path_buf()]) {
                let found = crate::scan_file(format, &path);
                database.record(format, path, found);
            }
        }
        database
    }

    pub fn plugins(&self) -> impl Iterator<Item = &PluginDescriptor> {
        self.files
            .values()
            .filter_map(|f| f.result.as_ref().ok())
            .flatten()
    }

    /// Files that could not be scanned, with the reason.
    pub fn failures(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.files
            .iter()
            .filter_map(|(p, f)| f.result.as_ref().err().map(|e| (p.as_path(), e.as_str())))
    }

    /// Finds a plugin by its project identifier (`clap:...`). A VST3 id is also found in
    /// the other byte order, for a project saved on another system or imported as written
    /// by another host.
    pub fn find(&self, key: &str) -> Option<&PluginDescriptor> {
        self.plugins().find(|p| p.key() == key).or_else(|| {
            let other = format!("vst3:{}", vst3_swapped(key.strip_prefix("vst3:")?)?);
            self.plugins().find(|p| p.key() == other)
        })
    }

    /// Files to scan: new or modified since the last scan. Removed files are forgotten.
    pub fn pending(&mut self, extra_dirs: &[PathBuf]) -> Vec<(Format, PathBuf)> {
        self.pending_settled(extra_dirs, 0)
    }

    /// As [`Self::pending`], leaving out the files modified less than `settle` seconds ago:
    /// an installer may still be writing them, and a plugin scanned half copied would fail.
    /// They are taken by a later scan.
    pub fn pending_settled(
        &mut self,
        extra_dirs: &[PathBuf],
        settle: u64,
    ) -> Vec<(Format, PathBuf)> {
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut seen = Vec::new();
        let mut pending = Vec::new();
        for format in Format::ALL {
            let mut dirs = default_dirs(format);
            dirs.extend(extra_dirs.iter().cloned());
            for path in find_files(format, &dirs) {
                let stamp = modified(&path);
                if settling(stamp, now, settle) {
                    seen.push(path);
                    continue;
                }
                // A scanner that did not start says nothing of the plugin: it is tried again.
                if self.files.get(&path).is_none_or(|f| {
                    f.modified != stamp
                        || f.format != format
                        || f.result.as_ref().is_err_and(|e| e.starts_with(NOT_STARTED))
                }) {
                    pending.push((format, path.clone()));
                }
                seen.push(path);
            }
        }
        self.files.retain(|p, _| seen.contains(p));
        pending
    }

    pub fn record(
        &mut self,
        format: Format,
        path: PathBuf,
        result: Result<Vec<PluginDescriptor>, String>,
    ) {
        let modified = modified(&path);
        self.version = DATABASE_VERSION;
        self.files.insert(
            path,
            FileEntry {
                format,
                modified,
                result,
            },
        );
    }

    /// Scans everything pending with `scan`; returns the number of files scanned.
    pub fn refresh(
        &mut self,
        extra_dirs: &[PathBuf],
        mut scan: impl FnMut(Format, &Path) -> Result<Vec<PluginDescriptor>, String>,
    ) -> usize {
        let pending = self.pending(extra_dirs);
        for (format, path) in &pending {
            let result = scan(*format, path);
            self.record(*format, path.clone(), result);
        }
        pending.len()
    }
}

/// How far a background scan is, for the interface to show while it runs.
#[derive(Debug, Default)]
pub struct Progress {
    listed: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
    current: Mutex<String>,
}

impl Progress {
    /// Files scanned and to scan; `None` while the folders are still being listed.
    pub fn counts(&self) -> Option<(usize, usize)> {
        self.listed.load(Ordering::Relaxed).then(|| {
            (
                self.done.load(Ordering::Relaxed),
                self.total.load(Ordering::Relaxed),
            )
        })
    }

    /// The file being scanned.
    pub fn current(&self) -> String {
        self.current.lock().map_or_default(|c| c.clone())
    }
}

/// Seconds a file of a background scan must have been left alone before it is scanned.
const SETTLE: u64 = 10;

/// Loads the cached database (or starts afresh when `full`), scans what changed in child
/// processes of `exe`, and saves the result to `cache`.
pub fn scan_in_background(
    cache: PathBuf,
    extra_dirs: Vec<PathBuf>,
    exe: PathBuf,
    full: bool,
    progress: Arc<Progress>,
) -> std::thread::JoinHandle<Database> {
    scan_with(cache, extra_dirs, exe, full, 0, progress)
}

/// As [`scan_in_background`] for what changed since the last scan, while AudioStrada runs
/// (at its start, or back from another application): files still being installed wait for a
/// later scan (see [`Database::pending_settled`]).
pub fn scan_new_in_background(
    cache: PathBuf,
    extra_dirs: Vec<PathBuf>,
    exe: PathBuf,
    progress: Arc<Progress>,
) -> std::thread::JoinHandle<Database> {
    scan_with(cache, extra_dirs, exe, false, SETTLE, progress)
}

fn scan_with(
    cache: PathBuf,
    extra_dirs: Vec<PathBuf>,
    exe: PathBuf,
    full: bool,
    settle: u64,
    progress: Arc<Progress>,
) -> std::thread::JoinHandle<Database> {
    std::thread::spawn(move || {
        let mut database = if full {
            Database::default()
        } else {
            Database::load(&cache)
        };
        let pending = database.pending_settled(&extra_dirs, settle);
        progress.total.store(pending.len(), Ordering::Relaxed);
        progress.listed.store(true, Ordering::Relaxed);
        for (format, path) in &pending {
            if let Ok(mut current) = progress.current.lock() {
                *current = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            let result = scan_out_of_process(&exe, *format, path, Duration::from_secs(30));
            database.record(*format, path.clone(), result);
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
        let scanned = pending.len();
        if (scanned > 0 || full)
            && let Err(e) = database.save(&cache)
        {
            tracing::warn!("cannot save the plugin list to {}: {e}", cache.display());
        }
        database
    })
}

/// The error of a scanner that could not be started (the program, not the plugin).
const NOT_STARTED: &str = "cannot start the scanner";

/// A scanner runs below everything else: loading a plugin can take seconds of processor, and
/// the scan in the background must not slow AudioStrada down, nor the audio.
fn low_priority(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let hidden = !std::io::IsTerminal::is_terminal(&std::io::stderr());
        command.creation_flags(
            BELOW_NORMAL_PRIORITY_CLASS | if hidden { CREATE_NO_WINDOW } else { 0 },
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setpriority is async-signal-safe, as `pre_exec` requires.
        unsafe {
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
    }
}

/// Runs `exe plugin-scan FORMAT PATH` and parses its output; crashes and hangs become errors.
pub fn scan_out_of_process(
    exe: &Path,
    format: Format,
    path: &Path,
    timeout: Duration,
) -> Result<Vec<PluginDescriptor>, String> {
    let mut command = Command::new(exe);
    crate::hide_console(&mut command);
    low_priority(&mut command);
    let mut child = command
        .arg(SCAN_COMMAND)
        .arg(format.prefix())
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{NOT_STARTED}: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("no scanner output")?;
    let mut stderr = child.stderr.take().ok_or("no scanner output")?;
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("scanning took more than {} s", timeout.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        let reason = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned();
        return Err(if reason.is_empty() {
            format!("the plugin crashed the scanner ({status})")
        } else {
            reason
        });
    }
    serde_json::from_str(&out).map_err(|e| format!("invalid scanner output: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_still_being_installed_wait_for_a_later_scan() {
        let now = 1_000_000;
        assert!(settling(now - 3, now, 10), "written 3 s ago: waits");
        assert!(!settling(now - 10, now, 10), "left alone 10 s: scanned");
        assert!(
            !settling(now + 60, now, 10),
            "a date in the future does not hold it back"
        );
        assert!(!settling(now, now, 0), "nothing waits without a delay");
    }

    #[test]
    fn a_plugin_just_copied_is_scanned_once_it_has_settled() {
        let dir = audiostrada_core::scratch::dir("scan-settle");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fresh.clap");
        std::fs::write(&file, b"").unwrap();
        let mut db = Database::default();
        let extra = std::slice::from_ref(&dir);
        assert!(
            !db.pending_settled(extra, SETTLE)
                .iter()
                .any(|(_, p)| *p == file),
            "just copied: left for later"
        );
        assert!(
            db.pending(extra).iter().any(|(_, p)| *p == file),
            "without a delay: taken"
        );
    }

    #[cfg(unix)]
    #[test]
    fn scanner_failures_become_errors() {
        let path = Path::new("x.clap");
        let timeout = Duration::from_secs(5);
        let crashed = scan_out_of_process(Path::new("false"), Format::Clap, path, timeout);
        assert!(crashed.unwrap_err().contains("crashed the scanner"));
        let garbage = scan_out_of_process(Path::new("echo"), Format::Clap, path, timeout);
        assert!(garbage.unwrap_err().contains("invalid scanner output"));
        let missing = scan_out_of_process(Path::new("/nonexistent"), Format::Clap, path, timeout);
        assert!(missing.unwrap_err().contains("cannot start"));
    }

    #[test]
    fn every_format_has_folders_and_an_extension() {
        for format in [Format::Clap, Format::Vst3] {
            assert!(!default_dirs(format).is_empty());
        }
        assert_eq!(extension(Format::Au), "component");
        assert!(find_files(Format::Lv2, &[PathBuf::from("/nonexistent")]).is_empty());
    }

    #[test]
    fn database_tracks_files_and_failures() {
        let dir = audiostrada_core::scratch::dir("scan");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("vendor")).unwrap();
        std::fs::write(dir.join("vendor/good.clap"), b"").unwrap();
        std::fs::write(dir.join("bad.clap"), b"").unwrap();
        std::fs::write(dir.join("notes.txt"), b"").unwrap();
        let mut db = Database::default();
        let scanned = db.refresh(std::slice::from_ref(&dir), |format, path| {
            if path.ends_with("bad.clap") {
                return Err("broken".into());
            }
            Ok(vec![PluginDescriptor {
                format,
                id: "org.example.good".into(),
                name: "Good".into(),
                vendor: "Example".into(),
                version: "1".into(),
                path: path.to_path_buf(),
                instrument: false,
                tags: Vec::new(),
            }])
        });
        assert!(scanned >= 2);
        assert!(db.find("clap:org.example.good").is_some());
        assert_eq!(
            db.failures()
                .filter(|(p, _)| p.ends_with("bad.clap"))
                .count(),
            1
        );
        assert_eq!(
            db.refresh(std::slice::from_ref(&dir), |_, _| unreachable!()),
            0,
            "cached"
        );
        // A scanner that could not start is no verdict: the file is scanned again.
        let good = dir.join("vendor/good.clap");
        db.record(
            Format::Clap,
            good.clone(),
            Err(format!("{NOT_STARTED}: gone")),
        );
        let retried = db.pending(std::slice::from_ref(&dir));
        assert!(retried.iter().any(|(_, p)| *p == good));
        assert!(!retried.iter().any(|(_, p)| p.ends_with("bad.clap")));
        let file = dir.join("db.json");
        db.save(&file).unwrap();
        assert_eq!(Database::load(&file), db);
        std::fs::remove_file(dir.join("bad.clap")).unwrap();
        db.pending(std::slice::from_ref(&dir));
        assert_eq!(
            db.failures()
                .filter(|(p, _)| p.ends_with("bad.clap"))
                .count(),
            0
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
