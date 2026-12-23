//! File ratings: the Windows `System.Rating` property (0–99, shown as 0–5
//! stars the way File Explorer does).
//!
//! The index only knows names, sizes and dates, so ratings are read from the
//! files through the Windows property system, on worker threads:
//!
//! * for the rows on screen (the Rating column), lazily, one at a time;
//! * for a whole result set when it is sorted by rating or filtered with
//!   `rating:` (a [`RatingJob`], with progress and a way to stop);
//! * ahead of time, at low priority, for the folders the user chose to keep
//!   in the index ([`Ratings::set_keep_folders`]).
//!
//! Whatever is read lands in one cache, keyed by the (case-folded) path and
//! valid for the size and date modified the file had when it was read. The
//! index updater calls [`Ratings::invalidate`] for every file the change
//! journal or the folder watcher reports, so a changed file is read again.
//!
//! Only file types that can carry a rating are ever read: folders and types
//! without a property handler for `System.Rating` count as unrated without
//! touching the disk.

#[cfg(windows)]
pub mod win;

use crate::index::{Hit, Index, EXT_OTHER};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// Stars (0–5) for a raw rating (0–99), as File Explorer shows them.
pub fn stars(value: u8) -> u8 {
    match value {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

/// The raw rating File Explorer writes for a number of stars (0 = none).
pub fn value_for_stars(stars: u8) -> u8 {
    [0, 1, 25, 50, 75, 99][stars.min(5) as usize]
}

/// File types that can carry `System.Rating` with the handlers that come
/// with Windows (and Office). A type is only read when a property handler is
/// registered for it as well.
pub const RATING_TYPES: &[&str] = &[
    // Pictures (EXIF / XMP)
    "jpg", "jpeg", "jpe", "jfif", "tif", "tiff", "heic", "heif", "hif", "avif", "jxr", "wdp", "hdp",
    "dng", "cr2", "cr3", "nef", "nrw", "arw", "orf", "rw2", "raf", "pef", "srw",
    // Audio and video (tags)
    "mp3", "wma", "wmv", "asf", "m4a", "m4b", "m4v", "mp4", "mov", "3gp", "3g2", "aac", "flac",
    // Documents
    "doc", "docx", "docm", "dot", "dotx", "xls", "xlsx", "xlsm", "ppt", "pptx", "pptm", "pps",
    "ppsx", "vsd", "vsdx", "pub", "xps", "oxps",
];

/// FNV-1a over the case-folded path: the cache key.
pub fn path_key(path: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |c: u32| {
        for b in c.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    if path.is_ascii() {
        for b in path.bytes() {
            eat(b.to_ascii_lowercase() as u32);
        }
    } else {
        for c in path.chars().flat_map(|c| c.to_lowercase()) {
            eat(c as u32);
        }
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cached {
    mtime: u32,
    size: u64,
    /// Raw rating, 0–99 (0 = none).
    value: u8,
}

/// What the Rating column knows about a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Raw rating, 0–99 (0 = none).
    Known(u8),
    /// Not read yet (it has been asked for).
    Pending,
    /// A folder, or a type that cannot carry a rating.
    NotApplicable,
}

/// Where ratings come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The files, through the Windows property system.
    Files,
    /// Invented from the name (the demo, whose files do not exist).
    Demo,
}

/// Progress of the rating reads of the running search.
#[derive(Default)]
struct Progress {
    active: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
}

#[derive(Default)]
struct LazyQueue {
    /// Most recently asked for last.
    items: Vec<(u64, String, u32, u64)>,
    queued: HashSet<u64>,
    stop: bool,
}

/// State of the background reader for the folders kept in the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeepStatus {
    /// Files of a rateable type in the chosen folders.
    pub files: usize,
    /// Of those, how many have a known rating.
    pub known: usize,
    /// How many of them are rated (one star or more).
    pub rated: usize,
    /// Reading right now.
    pub running: bool,
    pub paused: bool,
}

#[derive(Default)]
struct Keep {
    folders: Vec<String>,
    paused: bool,
    stop: bool,
    /// Something changed: look again soon.
    poke: bool,
    status: KeepStatus,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The rating cache and the readers around it. One per engine.
pub struct Ratings {
    source: Source,
    cache: RwLock<HashMap<u64, Cached>>,
    /// Extension (lower case) to "can carry a rating".
    exts: Mutex<HashMap<String, bool>>,
    progress: Progress,
    lazy: Mutex<LazyQueue>,
    lazy_cv: Condvar,
    keep: Mutex<Keep>,
    keep_cv: Condvar,
    wake: RwLock<Option<Wake>>,
    /// Where the cache is saved between runs (`None`: never saved).
    file: Option<PathBuf>,
    dirty: AtomicBool,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

/// The rating of a demo file: invented from its path, so it never changes.
fn demo_value(path: &str) -> u8 {
    let h = path_key(path).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    match (h >> 40) % 20 {
        0..=6 => 0,
        7 => 1,
        8..=9 => 25,
        10..=12 => 50,
        13..=16 => 75,
        _ => 99,
    }
}

/// Threads that read ratings for searches: in the multithreaded COM
/// apartment, a few at a time (the work is mostly waiting for the disk).
fn pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let n = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8);
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("findforge-rating-{i}"))
            .start_handler(|_| {
                #[cfg(windows)]
                win::ensure_com();
            })
            .build()
            .expect("rating thread pool")
    })
}

const CACHE_MAGIC: &[u8; 8] = b"FFRATE01";
/// More cached ratings than this are not saved (the cache stays usable).
const SAVE_LIMIT: usize = 4_000_000;

/// Whether the kept folders may be looked through again: at once the first
/// time, then not more often than every 20 seconds.
fn pass_due(since_last: Option<Duration>) -> bool {
    since_last.is_none_or(|d| d > Duration::from_secs(20))
}

impl Ratings {
    fn with_source(source: Source, file: Option<PathBuf>) -> Ratings {
        Ratings {
            source,
            cache: RwLock::new(HashMap::new()),
            exts: Mutex::new(HashMap::new()),
            progress: Progress::default(),
            lazy: Mutex::new(LazyQueue::default()),
            lazy_cv: Condvar::new(),
            keep: Mutex::new(Keep::default()),
            keep_cv: Condvar::new(),
            wake: RwLock::new(None),
            file,
            dirty: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }

    /// Ratings read from the files. With `dir`, the cache is loaded from and
    /// saved to `ratings.bin` there.
    pub fn files(dir: Option<PathBuf>) -> Ratings {
        let r = Ratings::with_source(Source::Files, dir.map(|d| d.join("ratings.bin")));
        r.load();
        r
    }

    /// Invented ratings for the demo index: nothing is read or written.
    pub fn demo() -> Ratings {
        Ratings::with_source(Source::Demo, None)
    }

    /// The ratings used by one-off searches (command line, self-test).
    pub fn shared() -> &'static Ratings {
        static SHARED: OnceLock<Ratings> = OnceLock::new();
        SHARED.get_or_init(|| Ratings::files(None))
    }

    pub fn is_demo(&self) -> bool {
        self.source == Source::Demo
    }

    /// Called (from worker threads) when new ratings are known.
    pub fn set_wake(&self, wake: Box<dyn Fn() + Send + Sync>) {
        *self.wake.write().unwrap() = Some(Arc::from(wake));
    }

    fn wake(&self) {
        let w = self.wake.read().unwrap().clone();
        if let Some(w) = w {
            w();
        }
    }

    // ---------------------------------------------------------------------------------
    // Types
    // ---------------------------------------------------------------------------------

    /// Can files with this extension (lower case, no dot) carry a rating?
    pub fn can_have_rating(&self, ext: &str) -> bool {
        if ext.is_empty() {
            return false;
        }
        if let Some(v) = self.exts.lock().unwrap().get(ext) {
            return *v;
        }
        let known = RATING_TYPES.contains(&ext);
        let v = match self.source {
            Source::Demo => known,
            #[cfg(windows)]
            Source::Files => {
                win::has_property_handler(ext) && (known || win::type_lists_rating(ext))
            }
            #[cfg(not(windows))]
            Source::Files => false,
        };
        self.exts.lock().unwrap().insert(ext.to_string(), v);
        v
    }

    // ---------------------------------------------------------------------------------
    // The cache
    // ---------------------------------------------------------------------------------

    /// The cached raw rating of a file, if it was read since it last changed.
    pub fn cached(&self, path: &str, mtime: u32, size: u64) -> Option<u8> {
        self.cached_key(path_key(path), mtime, size)
    }

    fn cached_key(&self, key: u64, mtime: u32, size: u64) -> Option<u8> {
        let c = *self.cache.read().unwrap().get(&key)?;
        (c.mtime == mtime && c.size == size).then_some(c.value)
    }

    fn store(&self, key: u64, mtime: u32, size: u64, value: u8) {
        self.cache
            .write()
            .unwrap()
            .insert(key, Cached { mtime, size, value });
        self.dirty.store(true, Ordering::Relaxed);
    }

    /// Whether anything is cached (the index updater skips work when not).
    pub fn is_empty(&self) -> bool {
        self.cache.read().unwrap().is_empty()
    }

    pub fn len(&self) -> usize {
        self.cache.read().unwrap().len()
    }

    /// Forgets the rating of a file (it changed, moved or was deleted).
    pub fn invalidate(&self, path: &str) {
        if self.source == Source::Demo {
            return;
        }
        let key = path_key(path);
        if self.cache.write().unwrap().remove(&key).is_some() {
            self.dirty.store(true, Ordering::Relaxed);
        }
    }

    /// Is a rating for this exact path in the cache, whatever its date?
    pub fn has_entry(&self, path: &str) -> bool {
        self.cache.read().unwrap().contains_key(&path_key(path))
    }

    /// Reads one file (or invents its demo rating) and caches the result.
    /// `mtime` and `size` are what the index knows about the file. Files
    /// that cannot be read count as unrated (and are cached as such).
    pub fn read_now(&self, path: &str, mtime: u32, size: u64) -> Result<u8, String> {
        let key = path_key(path);
        if let Some(v) = self.cached_key(key, mtime, size) {
            return Ok(v);
        }
        let result = match self.source {
            Source::Demo => Ok(demo_value(path)),
            #[cfg(windows)]
            Source::Files => win::read(path).map(|v| v as u8),
            #[cfg(not(windows))]
            Source::Files => Err("ratings need Windows".to_string()),
        };
        self.store(key, mtime, size, *result.as_ref().unwrap_or(&0));
        result
    }

    // ---------------------------------------------------------------------------------
    // The Rating column: lazy reads of what is on screen
    // ---------------------------------------------------------------------------------

    /// The rating to show for a row, asking for it to be read when it is
    /// not known yet. Never blocks.
    pub fn lookup(&self, path: &str, ext: &str, is_dir: bool, mtime: u32, size: u64) -> Lookup {
        if is_dir || !self.can_have_rating(ext) {
            return Lookup::NotApplicable;
        }
        let key = path_key(path);
        if let Some(v) = self.cached_key(key, mtime, size) {
            return Lookup::Known(v);
        }
        if self.source == Source::Demo {
            // Invented on the spot: nothing to wait for.
            let v = demo_value(path);
            self.store(key, mtime, size, v);
            return Lookup::Known(v);
        }
        let mut q = self.lazy.lock().unwrap();
        if q.queued.insert(key) {
            q.items.push((key, path.to_string(), mtime, size));
            // Rows scrolled past long ago are not worth reading first.
            if q.items.len() > 400 {
                let gone: Vec<u64> = q.items.drain(..100).map(|i| i.0).collect();
                for k in gone {
                    q.queued.remove(&k);
                }
            }
            self.lazy_cv.notify_one();
        }
        Lookup::Pending
    }

    fn lazy_thread(self: Arc<Self>) {
        #[cfg(windows)]
        win::ensure_com();
        loop {
            let item = {
                let mut q = self.lazy.lock().unwrap();
                loop {
                    if q.stop {
                        return;
                    }
                    if let Some(it) = q.items.pop() {
                        break it;
                    }
                    q = self.lazy_cv.wait(q).unwrap();
                }
            };
            let (key, path, mtime, size) = item;
            let _ = self.read_now(&path, mtime, size);
            self.lazy.lock().unwrap().queued.remove(&key);
            self.wake();
        }
    }

    // ---------------------------------------------------------------------------------
    // Searches: progress
    // ---------------------------------------------------------------------------------

    /// `(done, total)` while a search is reading ratings.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.progress.active.load(Ordering::Relaxed).then(|| {
            (
                self.progress.done.load(Ordering::Relaxed),
                self.progress.total.load(Ordering::Relaxed),
            )
        })
    }

    // ---------------------------------------------------------------------------------
    // Writing
    // ---------------------------------------------------------------------------------

    /// Sets the rating of files (0 stars removes it). Blocks: call it from a
    /// worker thread. Returns the files that failed, with the reason.
    pub fn write_stars(&self, paths: &[String], stars: u8) -> Vec<(String, String)> {
        let value = value_for_stars(stars);
        let mut failed = Vec::new();
        for path in paths {
            let ext = crate::util::extension(path).to_lowercase();
            let result = match self.source {
                Source::Demo => {
                    if self.can_have_rating(&ext) {
                        Ok(())
                    } else {
                        Err("this type of file cannot store a rating".to_string())
                    }
                }
                #[cfg(windows)]
                Source::Files => {
                    if !self.can_have_rating(&ext) && !win::has_property_handler(&ext) {
                        Err("this type of file cannot store a rating".to_string())
                    } else {
                        win::write(path, value as u32)
                    }
                }
                #[cfg(not(windows))]
                Source::Files => Err("ratings need Windows".to_string()),
            };
            match result {
                Ok(()) => {
                    if self.source == Source::Demo {
                        // The demo index never changes, so the entry stays valid.
                        let key = path_key(path);
                        let mut cache = self.cache.write().unwrap();
                        if let Some(c) = cache.get_mut(&key) {
                            c.value = value;
                        }
                    } else {
                        self.invalidate(path);
                    }
                }
                Err(e) => failed.push((path.clone(), e)),
            }
        }
        self.wake();
        failed
    }

    /// Demo only: remembers a rating for a file the way a write would, with
    /// the date and size the index has for it.
    pub fn demo_set(&self, path: &str, mtime: u32, size: u64, stars: u8) {
        if self.source == Source::Demo {
            self.store(path_key(path), mtime, size, value_for_stars(stars));
        }
    }

    // ---------------------------------------------------------------------------------
    // Folders kept in the index
    // ---------------------------------------------------------------------------------

    /// Chooses the folders whose ratings are read ahead of time.
    pub fn set_keep_folders(&self, folders: &[String], paused: bool) {
        let mut k = self.keep.lock().unwrap();
        let folders: Vec<String> = folders
            .iter()
            .map(|f| f.trim().trim_end_matches('\\').to_string())
            .filter(|f| !f.is_empty())
            .collect();
        if k.folders != folders || k.paused != paused {
            k.folders = folders;
            k.paused = paused;
            k.status.paused = paused;
            k.poke = true;
            self.keep_cv.notify_all();
        }
    }

    pub fn keep_status(&self) -> KeepStatus {
        self.keep.lock().unwrap().status.clone()
    }

    /// The index changed: the kept folders may have new files.
    pub fn index_changed(&self) {
        let mut k = self.keep.lock().unwrap();
        if !k.folders.is_empty() {
            k.poke = true;
            self.keep_cv.notify_all();
        }
    }

    fn keep_thread(self: Arc<Self>, index: Arc<RwLock<Index>>) {
        #[cfg(windows)]
        {
            win::ensure_com();
            // Low CPU and I/O priority: this must never get in the way.
            win::background_priority();
        }
        let mut last_pass: Option<Instant> = None;
        loop {
            let (folders, paused) = {
                let mut k = self.keep.lock().unwrap();
                loop {
                    if k.stop {
                        return;
                    }
                    let due = k.poke && pass_due(last_pass.map(|t| t.elapsed()));
                    if due && !k.paused && !k.folders.is_empty() {
                        k.poke = false;
                        break (k.folders.clone(), k.paused);
                    }
                    k = self
                        .keep_cv
                        .wait_timeout(k, Duration::from_secs(5))
                        .unwrap()
                        .0;
                }
            };
            debug_assert!(!paused);
            last_pass = Some(Instant::now());
            let candidates = {
                let idx = index.read().unwrap();
                self.files_in(&idx, &folders)
            };
            let total = candidates.len();
            let mut known = 0usize;
            let mut rated = 0usize;
            let mut todo = Vec::new();
            for c in candidates {
                match self.cached_key(c.0, c.2, c.3) {
                    Some(v) => {
                        known += 1;
                        rated += (v > 0) as usize;
                    }
                    None => todo.push(c),
                }
            }
            let set_status = |known: usize, rated: usize, running: bool| {
                let mut k = self.keep.lock().unwrap();
                k.status.files = total;
                k.status.known = known;
                k.status.rated = rated;
                k.status.running = running;
            };
            set_status(known, rated, !todo.is_empty());
            self.wake();
            let mut since_wake = Instant::now();
            for (_, path, mtime, size) in todo {
                {
                    let mut k = self.keep.lock().unwrap();
                    // Paused: wait here, keeping our place.
                    while k.paused && !k.stop {
                        k.status.running = false;
                        k = self
                            .keep_cv
                            .wait_timeout(k, Duration::from_secs(5))
                            .unwrap()
                            .0;
                    }
                    if k.stop {
                        return;
                    }
                    if k.folders != folders {
                        break;
                    }
                    k.status.running = true;
                }
                if let Ok(v) = self.read_now(&path, mtime, size) {
                    rated += (v > 0) as usize;
                }
                known += 1;
                if since_wake.elapsed() > Duration::from_millis(500) {
                    set_status(known, rated, true);
                    self.wake();
                    since_wake = Instant::now();
                }
            }
            set_status(known, rated, false);
            self.save();
            self.wake();
        }
    }

    /// Files of a rateable type under any of `folders`:
    /// `(key, path, mtime, size)`.
    fn files_in(&self, index: &Index, folders: &[String]) -> Vec<(u64, String, u32, u64)> {
        let prefixes: Vec<String> = folders
            .iter()
            .map(|f| format!("{}\\", f.to_lowercase()))
            .collect();
        let mut out = Vec::new();
        for vol in &index.volumes {
            let root = vol.meta.root.to_lowercase();
            let root = root.trim_end_matches('\\');
            // Only volumes that can hold one of the folders.
            if !prefixes.iter().any(|p| {
                p.starts_with(&format!("{root}\\")) || format!("{root}\\").starts_with(p.as_str())
            }) {
                continue;
            }
            let ok = self.ext_table(vol);
            let mut path = String::new();
            for (slot, e) in vol.entries().iter().enumerate() {
                if !e.is_live() || e.is_dir() || !self.entry_ok(vol, e, &ok) {
                    continue;
                }
                path.clear();
                vol.path_into(slot as u32, &mut path);
                let lower = path.to_lowercase();
                if prefixes.iter().any(|p| lower.starts_with(p.as_str())) {
                    out.push((path_key(&path), path.clone(), e.mtime, e.size));
                }
            }
        }
        out
    }

    fn ext_table(&self, vol: &crate::index::VolumeStore) -> Vec<bool> {
        vol.exts()
            .iter()
            .map(|e| self.can_have_rating(&e.to_lowercase()))
            .collect()
    }

    fn entry_ok(
        &self,
        vol: &crate::index::VolumeStore,
        e: &crate::index::Entry,
        table: &[bool],
    ) -> bool {
        if e.ext == EXT_OTHER {
            let ext = crate::util::extension(vol.name_of(e)).to_lowercase();
            self.can_have_rating(&ext)
        } else {
            table.get(e.ext as usize).copied().unwrap_or(false)
        }
    }

    // ---------------------------------------------------------------------------------
    // Threads and saving
    // ---------------------------------------------------------------------------------

    /// Starts the reader for the Rating column and the reader for the kept
    /// folders.
    pub fn start_threads(self: &Arc<Self>, index: Arc<RwLock<Index>>) {
        let mut threads = self.threads.lock().unwrap();
        if !threads.is_empty() {
            return;
        }
        let me = self.clone();
        threads.push(
            std::thread::Builder::new()
                .name("findforge-rating-view".into())
                .spawn(move || me.lazy_thread())
                .expect("spawn rating thread"),
        );
        if self.source == Source::Files {
            let me = self.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("findforge-rating-keep".into())
                    .spawn(move || me.keep_thread(index))
                    .expect("spawn rating thread"),
            );
        }
    }

    /// Stops the threads and saves the cache.
    pub fn shutdown(&self) {
        self.lazy.lock().unwrap().stop = true;
        self.lazy_cv.notify_all();
        self.keep.lock().unwrap().stop = true;
        self.keep_cv.notify_all();
        let handles: Vec<_> = self.threads.lock().unwrap().drain(..).collect();
        for h in handles {
            // A thread stuck in a slow property handler is left behind
            // rather than holding up the exit.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
        self.save();
    }

    /// Writes the cache to disk if it changed.
    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        if !self.dirty.swap(false, Ordering::Relaxed) {
            return;
        }
        let cache = self.cache.read().unwrap();
        let mut out = Vec::with_capacity(16 + cache.len().min(SAVE_LIMIT) * 21);
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&(cache.len().min(SAVE_LIMIT) as u64).to_le_bytes());
        for (k, c) in cache.iter().take(SAVE_LIMIT) {
            out.extend_from_slice(&k.to_le_bytes());
            out.extend_from_slice(&c.mtime.to_le_bytes());
            out.extend_from_slice(&c.size.to_le_bytes());
            out.push(c.value);
        }
        drop(cache);
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, &out).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }

    fn load(&self) {
        let Some(file) = &self.file else { return };
        let Ok(data) = std::fs::read(file) else {
            return;
        };
        if data.len() < 16 || &data[..8] != CACHE_MAGIC {
            return;
        }
        let n = u64::from_le_bytes(data[8..16].try_into().unwrap()) as usize;
        let body = &data[16..];
        if body.len() != n.saturating_mul(21) {
            return;
        }
        let mut cache = self.cache.write().unwrap();
        cache.reserve(n);
        for rec in body.as_chunks::<21>().0 {
            let key = u64::from_le_bytes(rec[0..8].try_into().unwrap());
            let mtime = u32::from_le_bytes(rec[8..12].try_into().unwrap());
            let size = u64::from_le_bytes(rec[12..20].try_into().unwrap());
            cache.insert(
                key,
                Cached {
                    mtime,
                    size,
                    value: rec[20].min(99),
                },
            );
        }
    }
}

// ------------------------------------------------------------------------------------
// Reading the ratings of a whole result set
// ------------------------------------------------------------------------------------

/// How the rating reads of one search went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RatingStats {
    /// Files of a type that can carry a rating.
    pub candidates: usize,
    /// Of those, read from the disk now (the rest came from the cache).
    pub read: usize,
    /// Could not be read (counted as unrated).
    pub failed: usize,
    /// Left unread because the reading was stopped.
    pub unread: usize,
}

struct Item {
    key: u64,
    /// Set for files that must still be read.
    path: Option<String>,
    mtime: u32,
    size: u64,
    /// Raw rating, once known.
    value: Option<u8>,
}

/// The ratings one search needs: made while the index is at hand, so the
/// (slow) reading can run without holding it.
pub struct RatingJob {
    items: Vec<Item>,
    candidates: usize,
}

/// Prepares the ratings of `hits`. Folders and types that cannot carry a
/// rating are settled at once (unrated); cached ratings are taken from the
/// cache; only the rest is left to read.
pub fn rating_job(ratings: &Ratings, index: &Index, hits: &[Hit]) -> RatingJob {
    let tables: Vec<Vec<bool>> = index.volumes.iter().map(|v| ratings.ext_table(v)).collect();
    let items: Vec<Item> = hits
        .par_iter()
        .map(|h| {
            let none = Item {
                key: 0,
                path: None,
                mtime: 0,
                size: 0,
                value: Some(0),
            };
            let Some(vol) = index.volumes.get(h.vol as usize) else {
                return none;
            };
            let Some(e) = index.entry(*h).filter(|e| !e.is_dir()) else {
                return none;
            };
            if !ratings.entry_ok(vol, e, &tables[h.vol as usize]) {
                return none;
            }
            let path = vol.path(h.slot);
            let key = path_key(&path);
            match ratings.cached_key(key, e.mtime, e.size) {
                Some(v) => Item {
                    key,
                    path: None,
                    mtime: e.mtime,
                    size: e.size,
                    value: Some(v),
                },
                None => Item {
                    key,
                    path: Some(path),
                    mtime: e.mtime,
                    size: e.size,
                    value: None,
                },
            }
        })
        .collect();
    let candidates = items.iter().filter(|i| i.key != 0).count();
    RatingJob { items, candidates }
}

impl RatingJob {
    /// How many files still have to be read.
    pub fn to_read(&self) -> usize {
        self.items.iter().filter(|i| i.path.is_some()).count()
    }

    /// Reads what is not known yet, on the rating threads. `cancel`
    /// abandons the search; `stop` ends the reading early and keeps what was
    /// read (the rest counts as unrated).
    pub fn run(
        &mut self,
        ratings: &Ratings,
        cancel: &AtomicBool,
        stop: &AtomicBool,
    ) -> RatingStats {
        let total = self.to_read();
        let p = &ratings.progress;
        p.done.store(0, Ordering::Relaxed);
        p.total.store(total, Ordering::Relaxed);
        p.active.store(total > 0, Ordering::Relaxed);
        let read = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let last_wake = Mutex::new(Instant::now());
        if total > 0 {
            // Only the files to read go to the threads, a few at a time, so
            // they share the work evenly however the files are spread.
            let todo: Vec<&mut Item> = self.items.iter_mut().filter(|i| i.path.is_some()).collect();
            pool().install(|| {
                todo.into_par_iter().with_max_len(4).for_each(|it| {
                    let Some(path) = &it.path else { return };
                    if cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                        return;
                    }
                    match ratings.read_now(path, it.mtime, it.size) {
                        Ok(v) => it.value = Some(v),
                        Err(_) => {
                            it.value = Some(0);
                            failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    read.fetch_add(1, Ordering::Relaxed);
                    p.done.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut t) = last_wake.try_lock() {
                        if t.elapsed() > Duration::from_millis(100) {
                            *t = Instant::now();
                            ratings.wake();
                        }
                    }
                });
            });
        }
        p.active.store(false, Ordering::Relaxed);
        let unread = self.items.iter().filter(|i| i.value.is_none()).count();
        RatingStats {
            candidates: self.candidates,
            read: read.into_inner(),
            failed: failed.into_inner(),
            unread,
        }
    }

    /// Stars of every hit, in order (0 = unrated or unknown).
    pub fn stars(&self) -> Vec<u8> {
        self.items
            .iter()
            .map(|i| stars(i.value.unwrap_or(0)))
            .collect()
    }

    /// Keeps the hits (and their stars) whose stars are within every range.
    /// Hits whose rating was left unread are dropped.
    pub fn filter(&self, hits: Vec<Hit>, ranges: &[(u8, u8)]) -> (Vec<Hit>, Vec<u8>) {
        let mut kept = Vec::new();
        let mut kept_stars = Vec::new();
        for (h, it) in hits.into_iter().zip(&self.items) {
            let Some(v) = it.value else { continue };
            let s = stars(v);
            if ranges.iter().all(|(lo, hi)| s >= *lo && s <= *hi) {
                kept.push(h);
                kept_stars.push(s);
            }
        }
        (kept, kept_stars)
    }
}

#[cfg(test)]
mod tests;
