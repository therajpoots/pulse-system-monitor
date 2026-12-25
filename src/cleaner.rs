//! Disk cleaner: finds the junk other programs leave behind (temporary files,
//! browser and application caches, shader caches, crash dumps, Windows Update
//! leftovers, the Recycle Bin, old installers) and duplicate files, then removes
//! what the user ticked. Everything runs on its own thread; the scan is read-only
//! and the clean step only ever touches files inside the listed folders, never a
//! junction or a file that is in use. Junk goes away for good (it is cache);
//! duplicates and installers go to the Recycle Bin.

use std::collections::HashMap;
use std::hash::Hasher;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::sources::junk::{describe, downloads, empty_recycle_bin, is_installer, is_ours, is_reparse, recycle_bin, roots, system_owned, system_root, user_folders};
#[cfg(windows)]
pub use crate::sources::junk::open_tool;
pub use crate::sources::junk::recycle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Risk {
    /// Safe to remove at any time (caches, temporary files).
    Safe,
    /// Safe, but something is lost (the ability to roll back an update, logs).
    Careful,
    /// The user must decide file by file (installers, duplicates).
    Review,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Temp,
    Browser,
    Apps,
    Shader,
    Dumps,
    Windows,
    RecycleBin,
    Installers,
    Duplicates,
}

/// What cleaning by itself (`autoclean`) removes unless the user changes it: caches that
/// rebuild themselves. The Recycle Bin is left out, it is a safety net.
pub fn scheduled_default() -> Vec<String> {
    [Kind::Temp, Kind::Browser, Kind::Apps, Kind::Shader].iter().map(|k| k.key().to_string()).collect()
}

impl Kind {
    #[cfg(windows)]
    pub const ALL: [Kind; 9] = [Kind::Temp, Kind::Browser, Kind::Apps, Kind::Shader, Kind::Dumps, Kind::Windows, Kind::RecycleBin, Kind::Installers, Kind::Duplicates];
    /// What the system itself keeps belongs to root and to the package manager.
    #[cfg(not(windows))]
    pub const ALL: [Kind; 8] = [Kind::Temp, Kind::Browser, Kind::Apps, Kind::Shader, Kind::Dumps, Kind::RecycleBin, Kind::Installers, Kind::Duplicates];
    /// Name in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Temp => "temp",
            Kind::Browser => "browser",
            Kind::Apps => "apps",
            Kind::Shader => "shader",
            Kind::Dumps => "dumps",
            Kind::Windows => "windows",
            Kind::RecycleBin => "recycle",
            Kind::Installers => "installers",
            Kind::Duplicates => "duplicates",
        }
    }
    pub fn from_key(key: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.key() == key)
    }
    /// May go without anybody looking: nothing that a person has to decide about.
    pub fn may_go_by_itself(self) -> bool {
        self.risk() == Risk::Safe
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Temp => "Temporary files",
            Kind::Browser => "Browser caches",
            Kind::Apps => "App caches",
            Kind::Shader => "Shader caches",
            Kind::Dumps => "Crash dumps · error reports",
            Kind::Windows => "Windows leftovers",
            Kind::RecycleBin => crate::words::BIN,
            Kind::Installers => "Old installers in Downloads",
            Kind::Duplicates => "Duplicate files",
        }
    }
    pub fn describe(self) -> &'static str {
        describe(self)
    }
    pub fn risk(self) -> Risk {
        match self {
            Kind::Temp | Kind::Browser | Kind::Apps | Kind::Shader | Kind::RecycleBin => Risk::Safe,
            Kind::Dumps | Kind::Windows => Risk::Careful,
            Kind::Installers | Kind::Duplicates => Risk::Review,
        }
    }
    /// Ticked by default.
    pub fn default_on(self) -> bool {
        matches!(self, Kind::Temp | Kind::Browser | Kind::Apps | Kind::Shader | Kind::Dumps | Kind::RecycleBin)
    }
}

/// One file found by the scan.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: f64,
    /// Group index for duplicates (files with identical content share it).
    pub group: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Category {
    pub bytes: u64,
    pub files: u32,
    /// Folders that could not be read: need administrator rights.
    pub locked_roots: Vec<String>,
    /// Folders that were counted but can only be cleaned with administrator rights.
    pub admin_roots: Vec<String>,
    /// Individual files (installers, duplicates) for per-file selection; junk only keeps the count.
    pub entries: Vec<Entry>,
    /// Hidden detail for junk: files kept internally for the clean step.
    pub(crate) files_list: Vec<Entry>,
    /// Root folders that contributed, with their byte totals (for the detail view).
    pub roots: Vec<(String, u64, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: String,
    pub current: String,
    pub files_seen: u64,
    pub bytes_found: u64,
    /// 0..1 across the whole scan or clean.
    pub fraction: f32,
}

#[derive(Clone, Debug, Default)]
pub struct CleanResult {
    pub freed: u64,
    pub removed: u32,
    pub skipped_in_use: u32,
    pub failed: u32,
    pub seconds: f64,
    /// Per category: freed bytes, removed files.
    pub per_kind: Vec<(Kind, u64, u32)>,
}

#[derive(Default)]
pub struct State {
    pub scanning: bool,
    pub cleaning: bool,
    pub progress: Progress,
    pub categories: HashMap<Kind, Category>,
    pub scanned_at: f64,
    pub scan_seconds: f64,
    /// Files looked at by the last scan.
    pub scan_files: u64,
    pub last_clean: Option<CleanResult>,
    pub error: String,
    pub cancel: Arc<AtomicBool>,
    /// Ticked file paths for the per-file categories.
    pub picked: std::collections::HashSet<PathBuf>,
    /// Ticked categories.
    pub on: HashMap<Kind, bool>,
    pub log: Vec<String>,
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    let mut s = State::default();
    for k in Kind::ALL {
        s.on.insert(k, k.default_on());
    }
    Arc::new(Mutex::new(s))
}

fn now_unix() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A file or folder as the page writes it.
pub fn shown(path: impl AsRef<Path>) -> String {
    let words = path.as_ref().display().to_string();
    #[cfg(feature = "samples")]
    let words = crate::sources::demo::shown(words);
    words
}

fn modified_unix(meta: &std::fs::Metadata) -> f64 {
    meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Walks a folder (no junctions, bounded depth) and calls `f` for every file.
fn walk(root: &Path, max_depth: usize, cancel: &AtomicBool, locked: &mut bool, f: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied && depth == 0 {
                    *locked = true;
                }
                continue;
            }
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if is_reparse(&meta) {
                continue; // junctions and symlinks are never followed
            }
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if depth < max_depth && name != ".git" && name != "node_modules" {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() {
                f(&path, &meta);
            }
        }
    }
}

fn excluded(path: &Path) -> bool {
    // never Pulse's own data, never anything under a Pulse benchmark folder
    let s = path.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
    if s.contains("pulse-data") || s.contains("pulse-bench") {
        return true;
    }
    // never anything that holds a login, even inside a cache tree (Steam's embedded
    // browser keeps its cookies under htmlcache, Chromium its session data next to it)
    for dir in ["\\local storage\\", "\\session storage\\", "\\indexeddb\\", "\\sessions\\", "\\network\\", "\\leveldb\\", "\\websockets\\"] {
        if s.contains(dir) {
            return true;
        }
    }
    // never an e-mail attachment that is open and being edited (Outlook and Word keep the
    // working copy inside the internet cache), nor Office's recovered documents
    for dir in ["\\content.outlook\\", "\\content.word\\", "\\unsavedfiles\\"] {
        if s.contains(dir) {
            return true;
        }
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(
        name.as_str(),
        "cookies" | "cookies-journal" | "login data" | "login data-journal" | "web data" | "web data-journal" | "preferences" | "secure preferences" | "local state" | "logins.json" | "key4.db" | "cookies.sqlite" | "cert9.db" | "places.sqlite" | "prefs" | "loginusers.vdf" | "config.vdf" | "settings.json" | "state.json"
    )
}

/// The Recycle Bin for the page: counted beside the window at most every ten seconds, because
/// Windows walks through all its files for the answer. Nothing before the first count.
pub fn recycle_bin_now(ctx: &egui::Context) -> Option<(u64, u64)> {
    #[derive(Default)]
    struct Seen {
        at: Option<Instant>,
        counting: bool,
        found: Option<(u64, u64)>,
    }
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let mut guard = SEEN.lock().ok()?;
    let seen = guard.get_or_insert_with(Seen::default);
    if !seen.counting && seen.at.is_none_or(|at| at.elapsed() > Duration::from_secs(10)) {
        seen.counting = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = recycle_bin();
            if let Some(seen) = SEEN.lock().ok().as_mut().and_then(|g| g.as_mut()) {
                seen.at = Some(Instant::now());
                seen.counting = false;
                seen.found = Some(found);
            }
            ctx.request_repaint();
        });
    }
    seen.found
}

/// Content hash of a file: the whole file for same-size candidates (SipHash, chunked).
fn hash_file(path: &Path, limit: Option<u64>, cancel: &AtomicBool) -> Option<u64> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.write(&buf[..n]);
        total += n as u64;
        if let Some(l) = limit {
            if total >= l {
                break;
            }
        }
    }
    Some(hasher.finish())
}

/// Test hook: with `PULSE_CLEAN_ROOT` there is nothing but a folder of throwaway files.
fn is_trial() -> bool {
    std::env::var_os("PULSE_CLEAN_ROOT").is_some()
}

/// Starts a scan (ignored while one runs).
pub fn start_scan(hub: &Hub, ctx: egui::Context) {
    start_scan_of(hub, ctx, Kind::ALL.to_vec());
}

/// The same for some kinds of junk.
pub fn start_scan_of(hub: &Hub, ctx: egui::Context, kinds: Vec<Kind>) {
    let cancel = {
        let mut s = hub.lock().unwrap();
        if s.scanning || s.cleaning {
            return;
        }
        s.scanning = true;
        s.error.clear();
        s.cancel = Arc::new(AtomicBool::new(false));
        s.progress = Progress { phase: "starting".to_owned(), ..Default::default() };
        s.categories.clear();
        s.picked.clear();
        s.log.clear();
        Arc::clone(&s.cancel)
    };
    let hub = Arc::clone(hub);
    let elevated = crate::sources::etw::is_elevated();
    let _ = std::thread::Builder::new().name("pulse-clean-scan".into()).spawn(move || {
        let started = Instant::now();
        let now = now_unix();
        let mut last_paint = Instant::now();
        let mut report = |hub: &Hub, phase: &str, current: &str, files: u64, bytes: u64, fraction: f32, force: bool| {
            if force || last_paint.elapsed() > Duration::from_millis(60) {
                last_paint = Instant::now();
                if let Ok(mut s) = hub.lock() {
                    s.progress = Progress { phase: phase.to_owned(), current: current.to_owned(), files_seen: files, bytes_found: bytes, fraction };
                }
                ctx.request_repaint();
            }
        };
        let mut files_seen = 0u64;
        let mut bytes_found = 0u64;
        for (ki, kind) in kinds.iter().enumerate().filter(|(_, kind)| !is_trial() || **kind == Kind::Temp) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let base_fraction = ki as f32 / kinds.len() as f32;
            let mut cat = Category::default();
            match kind {
                Kind::RecycleBin => {
                    let (bytes, items) = recycle_bin();
                    cat.bytes = bytes;
                    cat.files = items as u32;
                    bytes_found += bytes;
                    report(&hub, kind.label(), "", files_seen, bytes_found, base_fraction, true);
                }
                Kind::Installers => {
                    if let Some(down) = downloads() {
                        let mut locked = false;
                        walk(&down, 2, &cancel, &mut locked, &mut |path, meta| {
                            if !is_installer(path) {
                                return;
                            }
                            let age = now - modified_unix(meta);
                            if age < 30.0 * 86_400.0 || meta.len() < 1 << 20 {
                                return;
                            }
                            files_seen += 1;
                            cat.entries.push(Entry { path: path.to_path_buf(), bytes: meta.len(), modified: modified_unix(meta), group: 0 });
                            cat.bytes += meta.len();
                            cat.files += 1;
                        });
                        cat.entries.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                        bytes_found += cat.bytes;
                        report(&hub, kind.label(), &shown(&down), files_seen, bytes_found, base_fraction, true);
                    }
                }
                Kind::Duplicates => {
                    // pass 1: sizes; pass 2: quick hash of same-size files; pass 3: full hash
                    let mut by_size: HashMap<u64, Vec<(PathBuf, f64)>> = HashMap::new();
                    let folders = user_folders();
                    let mut count = 0u64;
                    for folder in &folders {
                        let mut locked = false;
                        walk(folder, 12, &cancel, &mut locked, &mut |path, meta| {
                            count += 1;
                            if meta.len() >= 1 << 20 && meta.len() <= 8 << 30 && !excluded(path) {
                                by_size.entry(meta.len()).or_default().push((path.to_path_buf(), modified_unix(meta)));
                            }
                            if count % 500 == 0 {
                                report(&hub, "Duplicate files · listing", &shown(&path), files_seen + count, bytes_found, base_fraction, false);
                            }
                        });
                    }
                    files_seen += count;
                    let candidates: Vec<(u64, Vec<(PathBuf, f64)>)> = by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();
                    let total_candidates: usize = candidates.iter().map(|(_, v)| v.len()).sum();
                    let mut done = 0usize;
                    let mut group = 0u32;
                    for (size, files) in candidates {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let mut quick: HashMap<u64, Vec<(PathBuf, f64)>> = HashMap::new();
                        for (path, modified) in files {
                            done += 1;
                            report(&hub, "Duplicate files · comparing", &shown(&path), files_seen, bytes_found, base_fraction + 0.1 * done as f32 / total_candidates.max(1) as f32, false);
                            if let Some(h) = hash_file(&path, Some(1 << 20), &cancel) {
                                quick.entry(h).or_default().push((path, modified));
                            }
                        }
                        for (_, same) in quick.into_iter().filter(|(_, v)| v.len() > 1) {
                            let mut full: HashMap<u64, Vec<(PathBuf, f64)>> = HashMap::new();
                            for (path, modified) in same {
                                let h = if size <= 1 << 20 { Some(0) } else { hash_file(&path, None, &cancel) };
                                if let Some(h) = h {
                                    full.entry(h).or_default().push((path, modified));
                                }
                            }
                            for (_, mut g) in full.into_iter().filter(|(_, v)| v.len() > 1) {
                                g.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                                for (path, modified) in g {
                                    cat.entries.push(Entry { path, bytes: size, modified, group });
                                }
                                // the extra copies count as reclaimable
                                cat.bytes += size * (cat.entries.iter().filter(|e| e.group == group).count() as u64 - 1);
                                group += 1;
                            }
                        }
                    }
                    cat.files = cat.entries.len() as u32;
                    cat.entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.group.cmp(&b.group)).then(a.modified.partial_cmp(&b.modified).unwrap_or(std::cmp::Ordering::Equal)));
                    bytes_found += cat.bytes;
                }
                _ => {
                    for (root, min_age, what) in roots(*kind) {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let mut locked = false;
                        let mut root_bytes = 0u64;
                        let mut root_files = 0u32;
                        if root.is_file() {
                            if let Ok(meta) = std::fs::metadata(&root) {
                                root_bytes += meta.len();
                                root_files += 1;
                                cat.files_list.push(Entry { path: root.clone(), bytes: meta.len(), modified: modified_unix(&meta), group: 0 });
                            }
                        } else {
                            walk(&root, 24, &cancel, &mut locked, &mut |path, meta| {
                                if excluded(path) || !is_ours(meta) {
                                    return;
                                }
                                let age = now - modified_unix(meta);
                                if age < min_age as f64 || age < 600.0 {
                                    return; // being written right now
                                }
                                files_seen += 1;
                                root_bytes += meta.len();
                                root_files += 1;
                                cat.files_list.push(Entry { path: path.to_path_buf(), bytes: meta.len(), modified: modified_unix(meta), group: 0 });
                                if files_seen % 400 == 0 {
                                    report(&hub, kind.label(), &shown(&path), files_seen, bytes_found + root_bytes, base_fraction, false);
                                }
                            });
                        }
                        if locked {
                            cat.locked_roots.push(format!("{} ({what})", shown(&root)));
                        } else if root_files > 0 && !elevated && system_owned(&root) {
                            cat.admin_roots.push(format!("{} ({what})", shown(&root)));
                        }
                        if root_files > 0 {
                            cat.roots.push((format!("{} · {what}", shown(&root)), root_bytes, root_files));
                        }
                        cat.bytes += root_bytes;
                        cat.files += root_files;
                        bytes_found += root_bytes;
                        report(&hub, kind.label(), &shown(&root), files_seen, bytes_found, base_fraction, true);
                    }
                    cat.roots.sort_by(|a, b| b.1.cmp(&a.1));
                }
            }
            if let Ok(mut s) = hub.lock() {
                s.categories.insert(*kind, cat);
            }
        }
        let mut s = hub.lock().unwrap();
        s.scanning = false;
        s.scanned_at = now_unix();
        s.scan_seconds = started.elapsed().as_secs_f64();
        s.scan_files = files_seen;
        s.progress.phase = if cancel.load(Ordering::Relaxed) { "stopped".to_owned() } else { "done".to_owned() };
        s.progress.fraction = 1.0;
        s.progress.files_seen = files_seen;
        s.progress.bytes_found = bytes_found;
        ctx.request_repaint();
    });
}

/// Bytes the current selection would free.
pub fn selected_bytes(s: &State) -> u64 {
    let mut total = 0u64;
    for (kind, cat) in &s.categories {
        match kind.risk() {
            Risk::Review => {
                total += cat.entries.iter().filter(|e| s.picked.contains(&e.path)).map(|e| e.bytes).sum::<u64>();
            }
            _ => {
                if s.on.get(kind).copied().unwrap_or(false) {
                    total += cat.bytes;
                }
            }
        }
    }
    total
}

/// Removes the ticked categories and files (ignored while a scan or clean runs). `by_hand`: it is
/// written into the list of cleanings here.
pub fn start_clean(hub: &Hub, ctx: egui::Context, by_hand: bool) {
    let (cancel, plan) = {
        let mut s = hub.lock().unwrap();
        if s.scanning || s.cleaning {
            return;
        }
        // (kind, files to delete for good, files to recycle, empty recycle bin)
        let mut plan: Vec<(Kind, Vec<Entry>, Vec<Entry>, bool)> = Vec::new();
        for kind in Kind::ALL.into_iter().filter(|kind| !is_trial() || *kind == Kind::Temp) {
            let Some(cat) = s.categories.get(&kind) else { continue };
            match kind {
                Kind::RecycleBin => {
                    if s.on.get(&kind).copied().unwrap_or(false) && cat.bytes > 0 {
                        plan.push((kind, Vec::new(), Vec::new(), true));
                    }
                }
                Kind::Installers | Kind::Duplicates => {
                    let picked: Vec<Entry> = cat.entries.iter().filter(|e| s.picked.contains(&e.path)).cloned().collect();
                    if !picked.is_empty() {
                        plan.push((kind, Vec::new(), picked, false));
                    }
                }
                _ => {
                    if s.on.get(&kind).copied().unwrap_or(false) && !cat.files_list.is_empty() {
                        plan.push((kind, cat.files_list.clone(), Vec::new(), false));
                    }
                }
            }
        }
        if plan.is_empty() {
            return;
        }
        s.cleaning = true;
        s.cancel = Arc::new(AtomicBool::new(false));
        s.progress = Progress { phase: "cleaning".to_owned(), ..Default::default() };
        s.log.clear();
        (Arc::clone(&s.cancel), plan)
    };
    let hub = Arc::clone(hub);
    let _ = std::thread::Builder::new().name("pulse-clean".into()).spawn(move || {
        let started = Instant::now();
        let total_files: usize = plan.iter().map(|(_, a, b, bin)| a.len() + b.len() + usize::from(*bin)).sum();
        let mut done = 0usize;
        let mut result = CleanResult::default();
        let mut last_paint = Instant::now();
        let mut touched_dirs: Vec<PathBuf> = Vec::new();
        for (kind, delete, recycle_list, bin) in plan {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let mut freed = 0u64;
            let mut removed = 0u32;
            if bin {
                let (bytes, items) = recycle_bin();
                if empty_recycle_bin() {
                    freed += bytes;
                    removed += items as u32;
                } else {
                    result.failed += 1;
                }
                done += 1;
            }
            for e in &delete {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                done += 1;
                // a file that changed since the scan is left alone
                let fresh = std::fs::metadata(&e.path).ok();
                let Some(meta) = fresh else { continue };
                if (modified_unix(&meta) - e.modified).abs() > 1.0 || is_reparse(&meta) {
                    result.skipped_in_use += 1;
                    continue;
                }
                match std::fs::remove_file(&e.path) {
                    Ok(()) => {
                        freed += e.bytes;
                        removed += 1;
                        if let Some(parent) = e.path.parent() {
                            if touched_dirs.last().map(|d| d != parent).unwrap_or(true) {
                                touched_dirs.push(parent.to_path_buf());
                            }
                        }
                    }
                    Err(err) => {
                        if matches!(err.kind(), std::io::ErrorKind::PermissionDenied) || err.raw_os_error() == Some(32) || err.raw_os_error() == Some(33) {
                            result.skipped_in_use += 1;
                        } else {
                            result.failed += 1;
                        }
                    }
                }
                if last_paint.elapsed() > Duration::from_millis(60) {
                    last_paint = Instant::now();
                    if let Ok(mut s) = hub.lock() {
                        s.progress = Progress {
                            phase: format!("cleaning · {}", kind.label()),
                            current: shown(&e.path),
                            files_seen: done as u64,
                            bytes_found: result.freed + freed,
                            fraction: done as f32 / total_files.max(1) as f32,
                        };
                    }
                    ctx.request_repaint();
                }
            }
            for e in &recycle_list {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                done += 1;
                if recycle(&e.path) {
                    freed += e.bytes;
                    removed += 1;
                } else {
                    result.failed += 1;
                }
                if let Ok(mut s) = hub.lock() {
                    s.progress = Progress {
                        phase: format!("recycling · {}", kind.label()),
                        current: shown(&e.path),
                        files_seen: done as u64,
                        bytes_found: result.freed + freed,
                        fraction: done as f32 / total_files.max(1) as f32,
                    };
                }
                ctx.request_repaint();
            }
            result.freed += freed;
            result.removed += removed;
            result.per_kind.push((kind, freed, removed));
        }
        // empty cache folders left behind go too (deepest first); the roots themselves stay
        touched_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        touched_dirs.dedup();
        let keep: Vec<PathBuf> = Kind::ALL.iter().flat_map(|k| roots(*k)).map(|(p, _, _)| p).collect();
        for d in touched_dirs {
            if keep.iter().any(|k| k == &d) {
                continue;
            }
            let _ = std::fs::remove_dir(&d);
        }
        result.seconds = started.elapsed().as_secs_f64();
        if by_hand && result.removed > 0 {
            crate::autoclean::note(&result, false);
        }
        let mut s = hub.lock().unwrap();
        s.cleaning = false;
        s.progress.phase = "done".to_owned();
        s.progress.fraction = 1.0;
        s.progress.bytes_found = result.freed;
        // the scan is stale now: drop what was removed
        let picked = s.picked.clone();
        for (kind, _, _) in &result.per_kind {
            if let Some(cat) = s.categories.get_mut(kind) {
                match kind {
                    Kind::Installers | Kind::Duplicates => {
                        cat.entries.retain(|e| !picked.contains(&e.path) || e.path.exists());
                        cat.bytes = cat.entries.iter().map(|e| e.bytes).sum();
                        cat.files = cat.entries.len() as u32;
                    }
                    _ => {
                        cat.files_list.retain(|e| e.path.exists());
                        cat.bytes = cat.files_list.iter().map(|e| e.bytes).sum();
                        cat.files = cat.files_list.len() as u32;
                        cat.roots.clear();
                    }
                }
            }
        }
        s.picked.clear();
        s.last_clean = Some(result);
        ctx.request_repaint();
    });
}

/// Free / total bytes of the drive that holds `path` (the system drive by default).
pub fn drive_space(path: Option<&Path>) -> Option<(u64, u64)> {
    let root = path.map_or_else(system_root, Path::to_path_buf);
    crate::sources::win::drive_room(&root.to_string_lossy())
}
