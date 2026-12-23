//! The engine: owns the index, builds it, keeps it live and answers searches.
//!
//! One manager thread drives everything about the index (loading saved
//! indexes, scans, journal polling, change notifications, saving); one search
//! thread runs queries so the window never waits. The user interface talks to
//! both through [`Engine`].

use crate::index::{Applied, Change, Excludes, Hit, Index, VolumeKind, VolumeStore};
use crate::ntfs::{self, Journal};
use crate::query::{self, Now, SearchOptions, SortKey};
use crate::rating::{self, RatingStats, Ratings};
use crate::settings::Settings;
use crate::watch::{WatchEvent, Watcher};
use crate::{sys, volumes, walk};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// --------------------------------------------------------------------------------------
// Configuration
// --------------------------------------------------------------------------------------

/// Something to index: a drive or a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSpec {
    /// `C:` or a folder path without a trailing backslash.
    pub root: String,
    pub is_drive: bool,
    pub fs: String,
    pub label: String,
    pub serial: u32,
}

impl RootSpec {
    pub fn is_ntfs(&self) -> bool {
        self.fs.eq_ignore_ascii_case("NTFS")
    }
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub roots: Vec<RootSpec>,
    pub excludes: Excludes,
    pub rescan_minutes: u32,
    /// Where saved indexes live; `None` = never read or write them.
    pub data_dir: Option<PathBuf>,
    /// Use the master file table and the change journal where possible.
    pub elevated: bool,
    /// Rescan volumes whose saved index cannot be brought up to date from the
    /// change journal. False = use saved indexes as they are (quick command
    /// line searches).
    pub refresh_loaded: bool,
    /// Works the roots out again when drives come and go; `None` = the roots
    /// are fixed.
    pub follow_drives: Option<RootSource>,
}

/// See [`EngineConfig::follow_drives`].
#[derive(Clone)]
pub struct RootSource {
    /// The drive letters present ([`volumes::mask`]): when it changes, the
    /// roots are worked out again.
    pub drives: fn() -> u32,
    pub roots: Arc<dyn Fn() -> Vec<RootSpec> + Send + Sync>,
}

impl std::fmt::Debug for RootSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RootSource")
    }
}

/// Works out what to index from the settings and the drives present.
pub fn roots_from_settings(s: &Settings) -> Vec<RootSpec> {
    let mut roots: Vec<RootSpec> = Vec::new();
    for v in volumes::list() {
        let wanted = match v.kind {
            volumes::DriveKind::Fixed => s.index_fixed_drives,
            volumes::DriveKind::Removable => s.index_removable,
            _ => false,
        };
        let skipped = s
            .skip_volumes
            .iter()
            .any(|x| x.trim_end_matches('\\').eq_ignore_ascii_case(&v.root));
        if wanted && !skipped && !v.fs.is_empty() {
            roots.push(RootSpec {
                root: v.root.clone(),
                is_drive: true,
                fs: v.fs.clone(),
                label: v.label.clone(),
                serial: v.serial,
            });
        }
    }
    // Shorter paths first: a folder inside another listed one is covered by
    // it, in whatever order the two were added.
    let mut folders: Vec<String> = s
        .folders
        .iter()
        .map(|f| f.trim().trim_end_matches('\\').to_string())
        .filter(|f| !f.is_empty())
        .collect();
    folders.sort_by_key(|f| f.len());
    for folder in folders {
        let lower = folder.to_lowercase();
        let covered = roots.iter().any(|r| {
            let root = r.root.to_lowercase();
            lower == root || lower.starts_with(&format!("{root}\\"))
        });
        if covered {
            continue;
        }
        let (label, fs, serial) = volumes::drive_root_of(&folder)
            .and_then(|d| volumes::volume_information(&d))
            .unwrap_or_default();
        roots.push(RootSpec {
            root: folder,
            is_drive: false,
            fs,
            label,
            serial,
        });
    }
    roots
}

pub fn config_from_settings(s: &Settings, data_dir: Option<PathBuf>) -> EngineConfig {
    EngineConfig {
        roots: roots_from_settings(s),
        excludes: Excludes::new(&s.exclude_folders, &s.exclude_names),
        rescan_minutes: s.rescan_minutes,
        data_dir,
        elevated: sys::is_elevated(),
        refresh_loaded: true,
        follow_drives: Some(RootSource {
            drives: volumes::mask,
            roots: {
                let s = s.clone();
                Arc::new(move || roots_from_settings(&s))
            },
        }),
    }
}

// --------------------------------------------------------------------------------------
// Status
// --------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VolState {
    /// Reading the saved index.
    Loading,
    /// First scan; `found` entries so far.
    Scanning {
        found: u64,
    },
    Ready,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct VolStatus {
    pub root: String,
    pub label: String,
    pub fs: String,
    pub kind: VolumeKind,
    pub state: VolState,
    /// A rescan is running behind an index that is already usable.
    pub refreshing: bool,
    pub entries: usize,
    pub memory_bytes: usize,
    /// Changes arrive as they happen (journal or notifications).
    pub live: bool,
    /// When the index of this volume last changed (Unix seconds; 0 = never).
    pub last_update_unix: u64,
    /// When the last full scan finished and how long it took.
    pub scanned_unix: u64,
    pub scan_ms: u32,
    /// The index shown came from disk rather than from a scan in this run.
    pub from_disk: bool,
    /// Anything the user should know ("standard rights: folder walk").
    pub note: String,
}

#[derive(Clone, Debug, Default)]
pub struct EngineStatus {
    pub volumes: Vec<VolStatus>,
    pub total_entries: usize,
    pub memory_bytes: usize,
    pub elevated: bool,
    /// Some volume is still loading or doing its first scan.
    pub busy: bool,
    pub last_save_unix: u64,
}

// --------------------------------------------------------------------------------------
// Searching
// --------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SearchRequest {
    /// Chosen by the caller; echoed in the results.
    pub id: u64,
    pub text: String,
    /// Query of the active filter, if any.
    pub filter: Option<String>,
    pub options: SearchOptions,
    pub sort: SortKey,
    pub ascending: bool,
    /// Further sort levels after `sort` ("then by size"); usually empty.
    pub then_by: Vec<query::SortLevel>,
}

impl SearchRequest {
    /// Every sort level, the main one first.
    pub fn levels(&self) -> Vec<query::SortLevel> {
        let mut v = vec![query::SortLevel::new(self.sort, self.ascending)];
        v.extend(self.then_by.iter().copied());
        query::clean_levels(&v)
    }

    /// Whether any sort level is by rating.
    pub fn sorts_by_rating(&self) -> bool {
        self.sort == SortKey::Rating || self.then_by.iter().any(|l| l.key == SortKey::Rating)
    }
}

#[derive(Clone, Debug)]
pub struct SearchResults {
    pub id: u64,
    pub hits: Arc<Vec<Hit>>,
    /// Index epoch the hits belong to.
    pub epoch: u64,
    /// Index layout the hits belong to (see [`Index::layout`]).
    pub layout: u64,
    pub took: Duration,
    /// Parse error, if the query could not be understood.
    pub error: Option<String>,
    /// Sum of the sizes of all hits.
    pub total_bytes: u64,
    /// The parsed query (for highlighting); `None` on a parse error.
    pub query: Option<Arc<query::Query>>,
    /// How many files were read, when the query looks inside files (`content:`).
    pub content: Option<query::ContentStats>,
    /// How the ratings were read, when the query filters or sorts by rating.
    pub rating: Option<RatingStats>,
    /// An early answer while files are still being read (ratings): the
    /// list as far as it is known; the final results follow.
    pub provisional: bool,
}

/// Display data of one result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// Folder that contains it.
    pub dir: String,
    pub size: u64,
    pub mtime: u32,
    pub ctime: u32,
    pub is_dir: bool,
    /// Lower-case extension without the dot.
    pub ext: String,
    pub flags: u16,
    /// False when the entry has been deleted since the search ran.
    pub exists: bool,
}

impl Row {
    pub fn full_path(&self) -> String {
        if self.dir.is_empty() {
            self.name.clone()
        } else if self.dir.ends_with('\\') {
            format!("{}{}", self.dir, self.name)
        } else {
            format!("{}\\{}", self.dir, self.name)
        }
    }
}

/// Reads the display data of a hit.
pub fn row_of(index: &Index, hit: Hit) -> Row {
    let (vol, entry) = (index.volumes.get(hit.vol as usize), index.entry(hit));
    match vol.zip(entry) {
        Some((vol, e)) => Row {
            name: vol.name_of(e).to_string(),
            dir: vol.parent_path(hit.slot),
            size: e.size,
            mtime: e.mtime,
            ctime: e.ctime,
            is_dir: e.is_dir(),
            ext: vol.ext_of(e).to_string(),
            flags: e.flags,
            exists: true,
        },
        None => Row::default(),
    }
}

struct SearchSlot {
    state: Mutex<SearchState>,
    wake: Condvar,
    cancel: AtomicBool,
    /// The user stopped the rating reads: finish with what is known.
    rating_stop: AtomicBool,
}

#[derive(Default)]
struct SearchState {
    request: Option<SearchRequest>,
    results: Option<SearchResults>,
    stop: bool,
}

struct Shared {
    status: Mutex<EngineStatus>,
    epoch: AtomicU64,
    layout: AtomicU64,
    wake: Box<dyn Fn() + Send + Sync>,
    /// Whether `content:` searches may read files. Off for an engine over a
    /// fixed index (the demo), whose files are invented.
    read_files: AtomicBool,
    ratings: Arc<Ratings>,
    /// Paths of files that changed since the window last asked (for its
    /// thumbnail cache); collected only while `track_changes` is set.
    changed: Mutex<ChangedPaths>,
    track_changes: AtomicBool,
}

/// Paths the live updates touched; past a limit only "many" is remembered.
#[derive(Default)]
struct ChangedPaths {
    paths: Vec<String>,
    overflow: bool,
}

const CHANGED_LIMIT: usize = 4096;

impl Shared {
    /// The index changed: tells whoever compares epochs. With `renumbered`,
    /// hits from before are void.
    fn bump(&self, index: &mut Index, renumbered: bool) {
        index.epoch += 1;
        if renumbered {
            index.layout += 1;
            self.layout.store(index.layout, Ordering::Relaxed);
        }
        self.epoch.store(index.epoch, Ordering::Relaxed);
    }

    fn note_changed(&self, path: String) {
        let mut c = self.changed.lock().unwrap();
        if c.paths.len() >= CHANGED_LIMIT {
            c.overflow = true;
        } else {
            c.paths.push(path);
        }
    }
}

/// Handle to the running engine.
pub struct Engine {
    index: Arc<RwLock<Index>>,
    shared: Arc<Shared>,
    tx: Mutex<Option<Sender<Msg>>>,
    search: Arc<SearchSlot>,
    /// A second, independent search for the quick search popup, so it
    /// never disturbs the main window's results.
    quick: Arc<SearchSlot>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

fn now() -> Now {
    Now {
        unix: sys::now_unix() as i64,
        utc_offset_secs: sys::local_utc_offset(),
    }
}

/// The first part of a search: everything the index can answer by itself.
enum Begun {
    /// Finished (`None` when it was cancelled).
    Done(Option<SearchResults>),
    /// Files have to be read (`content:`, ratings) before the search can
    /// finish.
    Slow {
        query: query::Query,
        hits: Vec<Hit>,
        content: Option<query::ContentJob>,
        started: Instant,
        /// Epoch and layout of the index the hits were found in.
        at: (u64, u64),
    },
}

/// Does this search need the ratings of its results?
fn needs_ratings(query: &query::Query, req: &SearchRequest) -> bool {
    query.has_rating() || req.sorts_by_rating()
}

fn begin_search(index: &Index, req: &SearchRequest, cancel: &AtomicBool) -> Begun {
    let started = Instant::now();
    let query = match query::parse(&req.text, req.filter.as_deref(), &req.options, now()) {
        Ok(q) => q,
        Err(e) => {
            return Begun::Done(Some(SearchResults {
                id: req.id,
                hits: Arc::new(Vec::new()),
                epoch: index.epoch,
                layout: index.layout,
                took: started.elapsed(),
                error: Some(e),
                total_bytes: 0,
                query: None,
                content: None,
                rating: None,
                provisional: false,
            }))
        }
    };
    let at = (index.epoch, index.layout);
    let hits = query::search(index, &query, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Begun::Done(None);
    }
    if query.has_content() {
        let job = query::content_job(index, &query, hits);
        return Begun::Slow {
            query,
            hits: Vec::new(),
            content: Some(job),
            started,
            at,
        };
    }
    if needs_ratings(&query, req) {
        return Begun::Slow {
            query,
            hits,
            content: None,
            started,
            at,
        };
    }
    Begun::Done(finish_search(
        index,
        req,
        query,
        hits,
        Extra::default(),
        started,
        at,
        cancel,
    ))
}

/// What the slow part of a search found out.
#[derive(Default)]
struct Extra {
    content: Option<query::ContentStats>,
    rating: Option<RatingStats>,
    /// Stars of every hit, in order, when they were read.
    stars: Option<Vec<u8>>,
}

/// Runs a closure with the index at hand (taking the lock just for that).
type WithIndex<'a> = dyn Fn(&mut dyn FnMut(&Index)) + 'a;

/// The slow part of a search: reading files (`content:`) and ratings. The
/// index is only held (through `with_index`) for the moments it is needed,
/// so it keeps following the drives and the window stays quick.
#[allow(clippy::too_many_arguments)]
fn complete_search(
    with_index: &WithIndex,
    req: &SearchRequest,
    query: query::Query,
    hits: Vec<Hit>,
    content: Option<query::ContentJob>,
    started: Instant,
    at: (u64, u64),
    read_files: bool,
    ratings: &Ratings,
    cancel: &AtomicBool,
    stop: &AtomicBool,
    publish: &dyn Fn(SearchResults),
) -> Option<SearchResults> {
    let mut extra = Extra::default();
    let mut hits = match content {
        Some(job) => {
            let (hits, stats) = if read_files {
                job.run(cancel)
            } else {
                job.skip()
            };
            extra.content = Some(stats);
            hits
        }
        None => hits,
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if needs_ratings(&query, req) {
        let mut job = None;
        with_index(&mut |idx| job = Some(rating::rating_job(ratings, idx, &hits)));
        let mut job = job?;
        if job.to_read() > 0 {
            // Reading can take long: show the list at once with what is
            // already known (unread files count as unrated, or are left out
            // of rating: filters), so typing never waits for the disk.
            let (early_hits, early_stars) = if query.has_rating() {
                job.filter(hits.clone(), query.rating_ranges())
            } else {
                (hits.clone(), job.stars())
            };
            let early = Extra {
                content: extra.content,
                rating: None,
                stars: Some(early_stars),
            };
            let mut out = None;
            let q = query.clone();
            let mut parts = Some((q, early_hits, early));
            with_index(&mut |idx| {
                if let Some((q, h, x)) = parts.take() {
                    out = finish_search(idx, req, q, h, x, started, at, cancel);
                }
            });
            if let Some(mut r) = out {
                r.provisional = true;
                publish(r);
            }
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
        }
        let stats = job.run(ratings, cancel, stop);
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let stars = if query.has_rating() {
            let (kept, stars) = job.filter(hits, query.rating_ranges());
            hits = kept;
            stars
        } else {
            job.stars()
        };
        extra.rating = Some(stats);
        extra.stars = Some(stars);
    }
    let mut query = Some(query);
    let mut hits = Some(hits);
    let mut extra = Some(extra);
    let mut out = None;
    with_index(&mut |idx| {
        if let (Some(q), Some(h), Some(x)) = (query.take(), hits.take(), extra.take()) {
            out = finish_search(idx, req, q, h, x, started, at, cancel);
        }
    });
    out
}

/// The last part of a search: totals and sorting. `at` is the epoch and the
/// layout of the index when the hits were found.
#[allow(clippy::too_many_arguments)]
fn finish_search(
    index: &Index,
    req: &SearchRequest,
    query: query::Query,
    mut hits: Vec<Hit>,
    mut extra: Extra,
    started: Instant,
    at: (u64, u64),
    cancel: &AtomicBool,
) -> Option<SearchResults> {
    if index.epoch != at.0 {
        // The index moved on while files were being read: files that are
        // gone (or whose slot was given to another file) are left out.
        let alive: Vec<bool> = hits.iter().map(|h| index.entry(*h).is_some()).collect();
        let mut keep = alive.iter();
        hits.retain(|_| *keep.next().unwrap_or(&false));
        if let Some(stars) = &mut extra.stars {
            let mut keep = alive.iter();
            stars.retain(|_| *keep.next().unwrap_or(&false));
        }
    }
    let total_bytes = {
        use rayon::prelude::*;
        hits.par_iter()
            .map(|h| index.entry(*h).map(|e| e.size).unwrap_or(0))
            .sum()
    };
    let levels = req.levels();
    if levels.len() > 1 {
        query::sort_levels(index, &mut hits, &levels, extra.stars.as_deref(), cancel)
    } else {
        match (&extra.stars, req.sort) {
            (Some(stars), SortKey::Rating) => {
                query::sort_by_rating(index, &mut hits, stars, req.ascending, cancel)
            }
            _ => query::sort(index, &mut hits, req.sort, req.ascending, cancel),
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    Some(SearchResults {
        id: req.id,
        hits: Arc::new(hits),
        epoch: at.0,
        layout: at.1,
        took: started.elapsed(),
        error: None,
        total_bytes,
        query: Some(Arc::new(query)),
        content: extra.content,
        rating: extra.rating,
        provisional: false,
    })
}

fn run_search(
    index: &Index,
    req: &SearchRequest,
    ratings: &Ratings,
    cancel: &AtomicBool,
) -> Option<SearchResults> {
    match begin_search(index, req, cancel) {
        Begun::Done(results) => results,
        Begun::Slow {
            query,
            hits,
            content,
            started,
            at,
        } => {
            let stop = AtomicBool::new(false);
            complete_search(
                &|f| f(index),
                req,
                query,
                hits,
                content,
                started,
                at,
                !ratings.is_demo(),
                ratings,
                cancel,
                &stop,
                &|_| {},
            )
        }
    }
}

/// Runs one search right now on the calling thread (command line, tests).
/// Ratings come from the files, through a cache shared by such searches.
pub fn search_now(index: &Index, req: &SearchRequest) -> SearchResults {
    search_now_with(index, req, Ratings::shared())
}

/// [`search_now`] with ratings from `ratings`.
pub fn search_now_with(index: &Index, req: &SearchRequest, ratings: &Ratings) -> SearchResults {
    let cancel = AtomicBool::new(false);
    run_search(index, req, ratings, &cancel).expect("not cancelled")
}

fn search_thread(index: Arc<RwLock<Index>>, slot: Arc<SearchSlot>, shared: Arc<Shared>) {
    loop {
        let req = {
            let mut st = slot.state.lock().unwrap();
            loop {
                if st.stop {
                    return;
                }
                if let Some(r) = st.request.take() {
                    slot.cancel.store(false, Ordering::SeqCst);
                    slot.rating_stop.store(false, Ordering::SeqCst);
                    break r;
                }
                st = slot.wake.wait(st).unwrap();
            }
        };
        let begun = {
            let idx = index.read().unwrap();
            begin_search(&idx, &req, &slot.cancel)
        };
        let results = match begun {
            Begun::Done(results) => results,
            Begun::Slow {
                query,
                hits,
                content,
                started,
                at,
            } => {
                // Reading files can take long: the index is not held meanwhile,
                // so it keeps following the drives and the window stays quick.
                let with_index = |f: &mut dyn FnMut(&Index)| f(&index.read().unwrap());
                let publish = |r: SearchResults| {
                    let mut st = slot.state.lock().unwrap();
                    if st.request.is_none() {
                        st.results = Some(r);
                        drop(st);
                        (shared.wake)();
                    }
                };
                complete_search(
                    &with_index,
                    &req,
                    query,
                    hits,
                    content,
                    started,
                    at,
                    shared.read_files.load(Ordering::SeqCst),
                    &shared.ratings,
                    &slot.cancel,
                    &slot.rating_stop,
                    &publish,
                )
            }
        };
        if let Some(results) = results {
            let mut st = slot.state.lock().unwrap();
            // A newer request makes these results stale: drop them.
            if st.request.is_none() {
                st.results = Some(results);
                drop(st);
                (shared.wake)();
            }
        }
    }
}

impl Engine {
    /// Starts indexing according to `config`. `wake` is called (from
    /// background threads) whenever there is something new to show.
    pub fn start(config: EngineConfig, wake: Box<dyn Fn() + Send + Sync>) -> Engine {
        let ratings = Arc::new(Ratings::files(config.data_dir.clone()));
        let engine = Engine::build(Index::default(), wake, ratings);
        engine.shared.read_files.store(true, Ordering::SeqCst);
        let (tx, rx) = channel();
        let manager = Manager {
            index: engine.index.clone(),
            shared: engine.shared.clone(),
            tx: tx.clone(),
            config,
            vols: Vec::new(),
            last_save: Instant::now(),
            last_save_unix: 0,
            next_gen: 1,
            recheck: Vec::new(),
            recheck_at: Instant::now(),
            drives: 0,
            drives_seen: Instant::now(),
        };
        let handle = std::thread::Builder::new()
            .name("findforge-index".into())
            .spawn(move || manager.run(rx))
            .expect("spawn index thread");
        *engine.tx.lock().unwrap() = Some(tx);
        engine.threads.lock().unwrap().push(handle);
        engine
    }

    /// An engine over a fixed index: nothing is read from or written to disk
    /// (demo mode, tests).
    /// Ratings are invented (see [`Ratings::demo`]).
    pub fn with_index(index: Index, wake: Box<dyn Fn() + Send + Sync>) -> Engine {
        Engine::build(index, wake, Arc::new(Ratings::demo()))
    }

    /// An engine over a fixed index whose ratings come from `ratings`.
    pub fn with_index_and_ratings(
        index: Index,
        wake: Box<dyn Fn() + Send + Sync>,
        ratings: Arc<Ratings>,
    ) -> Engine {
        Engine::build(index, wake, ratings)
    }

    fn build(index: Index, wake: Box<dyn Fn() + Send + Sync>, ratings: Arc<Ratings>) -> Engine {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::from(wake);
        {
            let wake = wake.clone();
            ratings.set_wake(Box::new(move || wake()));
        }
        let shared = Arc::new(Shared {
            status: Mutex::new(EngineStatus::default()),
            epoch: AtomicU64::new(index.epoch),
            layout: AtomicU64::new(index.layout),
            wake: Box::new(move || wake()),
            read_files: AtomicBool::new(false),
            ratings: ratings.clone(),
            changed: Mutex::new(ChangedPaths::default()),
            track_changes: AtomicBool::new(false),
        });
        let index = Arc::new(RwLock::new(index));
        ratings.start_threads(index.clone());
        let slot = || {
            Arc::new(SearchSlot {
                state: Mutex::new(SearchState::default()),
                wake: Condvar::new(),
                cancel: AtomicBool::new(false),
                rating_stop: AtomicBool::new(false),
            })
        };
        let (search, quick) = (slot(), slot());
        let spawn = |name: &str, slot: &Arc<SearchSlot>| {
            let (index, slot, shared) = (index.clone(), slot.clone(), shared.clone());
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || search_thread(index, slot, shared))
                .expect("spawn search thread")
        };
        let handles = vec![
            spawn("findforge-search", &search),
            spawn("findforge-quick", &quick),
        ];
        Engine {
            index,
            shared,
            tx: Mutex::new(None),
            search,
            quick,
            threads: Mutex::new(handles),
        }
    }

    /// Replaces the status shown for a fixed index (demo mode).
    pub fn set_status(&self, status: EngineStatus) {
        *self.shared.status.lock().unwrap() = status;
    }

    pub fn index(&self) -> &Arc<RwLock<Index>> {
        &self.index
    }

    /// Counter that changes whenever the index changes.
    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::Relaxed)
    }

    /// Counter that changes whenever hits from before became void (a drive
    /// was scanned again, added or removed): search again at once.
    pub fn layout(&self) -> u64 {
        self.shared.layout.load(Ordering::Relaxed)
    }

    /// Finds items by full path in a result list: `(position in hits,
    /// position in paths)`. For keeping a selection when hits became void.
    pub fn locate(&self, hits: &[Hit], paths: &[String]) -> Vec<(usize, usize)> {
        use rayon::prelude::*;
        let mut by_name: std::collections::HashMap<&str, Vec<usize>> = Default::default();
        for (i, p) in paths.iter().enumerate() {
            by_name
                .entry(p.rsplit('\\').next().unwrap_or(p))
                .or_default()
                .push(i);
        }
        let idx = self.index.read().unwrap();
        hits.par_iter()
            .enumerate()
            .filter_map(|(pos, h)| {
                let same_name = by_name.get(idx.name(*h))?;
                let path = idx.path(*h);
                let i = same_name.iter().find(|i| paths[**i] == path)?;
                Some((pos, *i))
            })
            .collect()
    }

    pub fn status(&self) -> EngineStatus {
        self.shared.status.lock().unwrap().clone()
    }

    /// Queues a search; an unfinished earlier one is abandoned.
    pub fn submit(&self, request: SearchRequest) {
        Self::submit_to(&self.search, request);
    }

    /// Queues a search of the quick search popup (its own slot and thread).
    pub fn submit_quick(&self, request: SearchRequest) {
        Self::submit_to(&self.quick, request);
    }

    /// Takes the newest finished results of the popup's search.
    pub fn poll_quick(&self) -> Option<SearchResults> {
        self.quick.state.lock().unwrap().results.take()
    }

    fn submit_to(slot: &SearchSlot, request: SearchRequest) {
        let mut st = slot.state.lock().unwrap();
        st.request = Some(request);
        slot.cancel.store(true, Ordering::SeqCst);
        drop(st);
        slot.wake.notify_one();
    }

    /// Starts (or stops) collecting the paths that live updates change.
    pub fn track_changes(&self, on: bool) {
        self.shared.track_changes.store(on, Ordering::Relaxed);
        if !on {
            *self.shared.changed.lock().unwrap() = ChangedPaths::default();
        }
    }

    /// Paths changed, moved or deleted since the last call, and whether
    /// there were too many to list (then assume anything may have changed).
    pub fn take_changed(&self) -> (Vec<String>, bool) {
        let c = std::mem::take(&mut *self.shared.changed.lock().unwrap());
        (c.paths, c.overflow)
    }

    /// The rating cache and readers of this engine.
    pub fn ratings(&self) -> &Arc<Ratings> {
        &self.shared.ratings
    }

    /// `(done, total)` while the running search reads ratings.
    pub fn rating_progress(&self) -> Option<(usize, usize)> {
        self.shared.ratings.progress()
    }

    /// Stops the rating reads of the running search: it finishes with the
    /// ratings read so far (the rest count as unrated).
    pub fn stop_rating_reads(&self) {
        self.search.rating_stop.store(true, Ordering::SeqCst);
    }

    /// Takes the newest finished results, if any arrived since the last call.
    pub fn poll_results(&self) -> Option<SearchResults> {
        self.search.state.lock().unwrap().results.take()
    }

    /// Display data for some hits (one short read lock).
    pub fn rows(&self, hits: &[Hit]) -> Vec<Row> {
        let idx = self.index.read().unwrap();
        hits.iter().map(|h| row_of(&idx, *h)).collect()
    }

    /// Sum of the sizes of some hits.
    pub fn total_size(&self, hits: impl IntoIterator<Item = Hit>) -> u64 {
        let idx = self.index.read().unwrap();
        hits.into_iter()
            .map(|h| idx.entry(h).map(|e| e.size).unwrap_or(0))
            .sum()
    }

    /// Full paths of some hits; deleted entries are left out.
    pub fn paths(&self, hits: &[Hit]) -> Vec<String> {
        let idx = self.index.read().unwrap();
        hits.iter()
            .map(|h| idx.path(*h))
            .filter(|p| !p.is_empty())
            .collect()
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(msg);
        }
    }

    /// Rescans one root (`C:`) or, with `None`, everything.
    pub fn rescan(&self, root: Option<String>) {
        self.send(Msg::Rescan(root));
    }

    /// Applies new settings: adds / removes volumes, rescans if the exclude
    /// lists changed.
    pub fn reconfigure(&self, config: EngineConfig) {
        self.send(Msg::Configure(config));
    }

    /// Writes changed indexes to disk now.
    pub fn save_now(&self) {
        self.send(Msg::Save);
    }

    /// Tells the engine that `path` was probably deleted or moved away, so
    /// results update at once even on volumes that are only rescanned
    /// periodically. An item that still exists stays in the index (it is
    /// looked at again for a few seconds: Explorer may still be working).
    pub fn note_removed(&self, path: &str) {
        self.send(Msg::Removed(path.to_string()));
    }

    /// Tells the engine that the program renamed `from` to `to` (full paths
    /// in the same folder).
    pub fn note_renamed(&self, from: &str, to: &str) {
        self.send(Msg::Renamed {
            from: from.to_string(),
            to: to.to_string(),
        });
    }

    /// Stops all threads, saving changed indexes first. Blocks briefly.
    pub fn shutdown(&self) {
        let tx = self.tx.lock().unwrap().take();
        if let Some(tx) = tx {
            let (done_tx, done_rx) = channel();
            if tx.send(Msg::Shutdown(done_tx)).is_ok() {
                let _ = done_rx.recv_timeout(Duration::from_secs(20));
            }
        }
        for slot in [&self.search, &self.quick] {
            {
                let mut st = slot.state.lock().unwrap();
                st.stop = true;
                slot.cancel.store(true, Ordering::SeqCst);
            }
            slot.wake.notify_all();
        }
        let handles: Vec<JoinHandle<()>> = self.threads.lock().unwrap().drain(..).collect();
        for h in handles {
            let _ = h.join();
        }
        self.shared.ratings.shutdown();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// --------------------------------------------------------------------------------------
// The manager thread
// --------------------------------------------------------------------------------------

enum Msg {
    Configure(EngineConfig),
    Rescan(Option<String>),
    Save,
    Removed(String),
    Renamed {
        from: String,
        to: String,
    },
    Shutdown(Sender<()>),
    Loaded {
        root: String,
        gen: u64,
        store: Option<Box<VolumeStore>>,
    },
    Progress {
        root: String,
        gen: u64,
        found: u64,
    },
    ScanDone {
        root: String,
        gen: u64,
        kind: VolumeKind,
        result: Result<Box<VolumeStore>, String>,
        ms: u32,
    },
    Watch {
        root: String,
        event: WatchEvent,
    },
}

struct Vol {
    spec: RootSpec,
    /// Bumped whenever the volume is (re)started; older messages are ignored.
    gen: u64,
    state: VolState,
    desired: VolumeKind,
    scan_cancel: Option<Arc<AtomicBool>>,
    /// Changes that arrived while a scan was running (replayed onto its result).
    pending: Vec<Change>,
    journal: Option<Journal>,
    watcher: Option<Watcher>,
    dirty: bool,
    last_update: u64,
    last_scan: Instant,
    from_disk: bool,
    /// Shown on the Index page until the next full scan succeeds.
    note: String,
    /// Why the slower method is in use; stays until it is tried again.
    method_note: String,
    rescan_wanted: bool,
}

struct Manager {
    index: Arc<RwLock<Index>>,
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    config: EngineConfig,
    vols: Vec<Vol>,
    last_save: Instant,
    last_save_unix: u64,
    /// Never the same for two scans, so that late messages of a drive that
    /// was removed and added again are recognised.
    next_gen: u64,
    /// Paths reported as removed that still existed, and until when to look.
    recheck: Vec<(String, Instant)>,
    recheck_at: Instant,
    /// Drive letters present, and when they were last looked at.
    drives: u32,
    drives_seen: Instant,
}

/// Changed indexes are written on exit and, as a safety net, once an hour:
/// a large index is tens of megabytes, too much to rewrite every few minutes.
const AUTOSAVE: Duration = Duration::from_secs(3600);
const TICK: Duration = Duration::from_millis(400);
/// How often plugged and unplugged drives are looked for.
const DRIVES_EVERY: Duration = Duration::from_secs(3);
/// How long a reported removal is waited for.
const RECHECK_FOR: Duration = Duration::from_secs(15);
/// Most paths looked at again and again.
const RECHECK_MAX: usize = 200;

/// File name of the saved index of a root.
pub fn index_file_name(root: &str) -> String {
    let safe: String = root
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    let hash = root
        .to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("index-{safe}-{:08x}.ffi", hash as u32)
}

fn same_root(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl Manager {
    fn desired_kind(&self, spec: &RootSpec) -> VolumeKind {
        if !spec.is_ntfs() {
            VolumeKind::Walk
        } else if self.config.elevated && spec.is_drive {
            VolumeKind::NtfsMft
        } else {
            VolumeKind::NtfsWalk
        }
    }

    fn file_for(&self, root: &str) -> Option<PathBuf> {
        self.config
            .data_dir
            .as_ref()
            .map(|d| d.join(index_file_name(root)))
    }

    fn run(mut self, rx: Receiver<Msg>) {
        if let Some(source) = &self.config.follow_drives {
            self.drives = (source.drives)();
        }
        let roots = self.config.roots.clone();
        for spec in roots {
            self.add_volume(spec);
        }
        self.publish();
        loop {
            match rx.recv_timeout(TICK) {
                Ok(Msg::Shutdown(done)) => return self.stop(done),
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Drain whatever else is waiting before doing periodic work.
            while let Ok(msg) = rx.try_recv() {
                if let Msg::Shutdown(done) = msg {
                    return self.stop(done);
                }
                self.handle(msg);
            }
            self.tick();
        }
    }

    /// Stops scans and watchers and saves what changed.
    fn stop(mut self, done: Sender<()>) {
        for v in &mut self.vols {
            if let Some(c) = v.scan_cancel.take() {
                c.store(true, Ordering::SeqCst);
            }
            v.watcher = None;
            v.journal = None;
        }
        self.save_dirty();
        let _ = done.send(());
    }

    fn new_gen(&mut self) -> u64 {
        self.next_gen += 1;
        self.next_gen
    }

    fn vol_pos(&self, root: &str) -> Option<usize> {
        self.vols.iter().position(|v| same_root(&v.spec.root, root))
    }

    fn store_pos(index: &Index, root: &str) -> Option<usize> {
        index
            .volumes
            .iter()
            .position(|v| same_root(&v.meta.root, root))
    }

    fn add_volume(&mut self, spec: RootSpec) {
        let desired = self.desired_kind(&spec);
        let root = spec.root.clone();
        let gen = self.new_gen();
        self.vols.push(Vol {
            spec,
            gen,
            state: VolState::Loading,
            desired,
            scan_cancel: None,
            pending: Vec::new(),
            journal: None,
            watcher: None,
            dirty: false,
            last_update: 0,
            last_scan: Instant::now(),
            from_disk: false,
            note: String::new(),
            method_note: String::new(),
            rescan_wanted: false,
        });
        let (tx, file) = (self.tx.clone(), self.file_for(&root));
        std::thread::spawn(move || {
            let store = file.and_then(|f| VolumeStore::load(&f).ok()).map(Box::new);
            let _ = tx.send(Msg::Loaded { root, gen, store });
        });
    }

    fn remove_volume(&mut self, root: &str) {
        if let Some(i) = self.vol_pos(root) {
            let v = self.vols.remove(i);
            if let Some(c) = v.scan_cancel {
                c.store(true, Ordering::SeqCst);
            }
        }
        {
            let mut idx = self.index.write().unwrap();
            if let Some(i) = Self::store_pos(&idx, root) {
                idx.volumes.remove(i);
                self.shared.bump(&mut idx, true);
            }
        }
        if let Some(f) = self.file_for(root) {
            let _ = std::fs::remove_file(f);
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Shutdown(_) => {}
            Msg::Configure(config) => self.configure(config),
            Msg::Rescan(root) => {
                let targets: Vec<usize> = match root {
                    Some(r) => self.vol_pos(&r).into_iter().collect(),
                    None => (0..self.vols.len()).collect(),
                };
                for i in targets {
                    // A manual rescan retries the fast method too.
                    self.vols[i].desired = self.desired_kind(&self.vols[i].spec.clone());
                    self.vols[i].note.clear();
                    self.vols[i].method_note.clear();
                    self.start_scan(i);
                }
            }
            Msg::Save => self.save_dirty(),
            Msg::Removed(path) => self.removed(path),
            Msg::Renamed { from, to } => self.renamed(&from, &to),
            Msg::Loaded { root, gen, store } => self.loaded(&root, gen, store),
            Msg::Progress { root, gen, found } => {
                if let Some(i) = self.vol_pos(&root) {
                    let v = &mut self.vols[i];
                    if v.gen == gen {
                        if let VolState::Scanning { found: f } = &mut v.state {
                            *f = found;
                        }
                    }
                }
            }
            Msg::ScanDone {
                root,
                gen,
                kind,
                result,
                ms,
            } => self.scan_done(&root, gen, kind, result, ms),
            Msg::Watch { root, event } => self.watch_event(&root, event),
        }
        self.publish();
    }

    fn configure(&mut self, config: EngineConfig) {
        let excludes_changed = config.excludes != self.config.excludes;
        let elevated_changed = config.elevated != self.config.elevated;
        self.config = config;
        // A drive letter that now belongs to another disk is a new volume.
        let gone: Vec<String> = self
            .vols
            .iter()
            .filter(|v| {
                !self.config.roots.iter().any(|r| {
                    same_root(&r.root, &v.spec.root) && (r.serial == v.spec.serial || !r.is_drive)
                })
            })
            .map(|v| v.spec.root.clone())
            .collect();
        for root in gone {
            self.remove_volume(&root);
        }
        for spec in self.config.roots.clone() {
            match self.vol_pos(&spec.root) {
                None => self.add_volume(spec),
                Some(i) => {
                    // (Nothing is known about a share that is offline now.)
                    if !spec.fs.is_empty() {
                        self.vols[i].spec = spec;
                    }
                    if excludes_changed || elevated_changed {
                        self.vols[i].method_note.clear();
                        self.vols[i].desired = self.desired_kind(&self.vols[i].spec.clone());
                        self.start_scan(i);
                    }
                }
            }
        }
    }

    fn install(&mut self, i: usize, mut store: VolumeStore) {
        store.excludes = self.config.excludes.clone();
        store.restamp();
        let mut idx = self.index.write().unwrap();
        match Self::store_pos(&idx, &self.vols[i].spec.root) {
            Some(p) => idx.volumes[p] = store,
            None => idx.volumes.push(store),
        }
        self.shared.bump(&mut idx, true);
        drop(idx);
        self.vols[i].state = VolState::Ready;
    }

    fn loaded(&mut self, root: &str, gen: u64, store: Option<Box<VolumeStore>>) {
        let Some(i) = self.vol_pos(root) else { return };
        if self.vols[i].gen != gen {
            return;
        }
        let spec = self.vols[i].spec.clone();
        let usable =
            store.filter(|s| same_root(&s.meta.root, &spec.root) && s.meta.serial == spec.serial);
        let Some(store) = usable else {
            self.start_scan(i);
            return;
        };
        let (kind, journal_id, next_usn) =
            (store.meta.kind, store.meta.journal_id, store.meta.next_usn);
        self.vols[i].from_disk = true;
        self.vols[i].last_update = store.meta.scanned_unix;
        self.install(i, *store);
        if self.vols[i].desired == VolumeKind::NtfsMft && kind == VolumeKind::NtfsMft {
            // Continue from where the saved index stopped, if the journal still
            // has those records.
            let resumed = Journal::open(&spec.root).and_then(|j| {
                let info = j.info()?;
                if info.journal_id == journal_id
                    && next_usn >= info.first_usn
                    && next_usn <= info.next_usn
                {
                    Ok(j)
                } else {
                    Err("The change journal no longer covers the saved index.".into())
                }
            });
            match resumed {
                Ok(j) => {
                    self.vols[i].journal = Some(j);
                }
                Err(_) if self.config.refresh_loaded => self.start_scan(i),
                Err(_) => {}
            }
        } else if self.config.refresh_loaded {
            // Show the saved index at once and refresh it behind the scenes.
            self.start_scan(i);
        } else {
            self.vols[i].last_scan = Instant::now();
        }
    }

    fn start_scan(&mut self, i: usize) {
        if let Some(c) = self.vols[i].scan_cancel.take() {
            c.store(true, Ordering::SeqCst);
        }
        let has_store = {
            let idx = self.index.read().unwrap();
            Self::store_pos(&idx, &self.vols[i].spec.root).is_some()
        };
        let kind = self.vols[i].desired;
        let root = self.vols[i].spec.root.clone();
        // Start listening before the walk so nothing that happens during it is lost.
        if kind == VolumeKind::NtfsWalk && self.vols[i].watcher.is_none() {
            let (tx, r) = (self.tx.clone(), root.clone());
            let started = Watcher::start(
                &root,
                Box::new(move |event| {
                    let _ = tx.send(Msg::Watch {
                        root: r.clone(),
                        event,
                    });
                }),
            );
            self.vols[i].watcher = started.ok();
        }
        if kind != VolumeKind::NtfsWalk {
            self.vols[i].watcher = None;
        }
        let gen = self.new_gen();
        let v = &mut self.vols[i];
        v.gen = gen;
        v.pending.clear();
        v.rescan_wanted = false;
        v.journal = None;
        v.last_scan = Instant::now();
        if !has_store {
            v.state = VolState::Scanning { found: 0 };
        }
        let cancel = Arc::new(AtomicBool::new(false));
        v.scan_cancel = Some(cancel.clone());
        let (tx, excludes) = (self.tx.clone(), self.config.excludes.clone());
        std::thread::Builder::new()
            .name("findforge-scan".into())
            .spawn(move || {
                let started = Instant::now();
                let last = Mutex::new(Instant::now());
                let progress = |found: u64| {
                    let mut l = last.lock().unwrap();
                    if l.elapsed() > Duration::from_millis(150) {
                        *l = Instant::now();
                        let _ = tx.send(Msg::Progress {
                            root: root.clone(),
                            gen,
                            found,
                        });
                    }
                };
                let result = match kind {
                    VolumeKind::NtfsMft => ntfs::scan_volume(&root, &excludes, &progress, &cancel),
                    VolumeKind::NtfsWalk => {
                        walk::walk_volume(&root, true, &excludes, &progress, &cancel)
                    }
                    VolumeKind::Walk => {
                        walk::walk_volume(&root, false, &excludes, &progress, &cancel)
                    }
                };
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let _ = tx.send(Msg::ScanDone {
                    root: root.clone(),
                    gen,
                    kind,
                    result: result.map(Box::new),
                    ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
                });
            })
            .expect("spawn scan thread");
    }

    fn scan_done(
        &mut self,
        root: &str,
        gen: u64,
        kind: VolumeKind,
        result: Result<Box<VolumeStore>, String>,
        ms: u32,
    ) {
        let Some(i) = self.vol_pos(root) else { return };
        if self.vols[i].gen != gen {
            return;
        }
        self.vols[i].scan_cancel = None;
        self.vols[i].last_scan = Instant::now();
        match result {
            Err(e) => {
                if kind == VolumeKind::NtfsMft {
                    // No rights (or an unusual volume): fall back to the walk.
                    self.vols[i].desired = VolumeKind::NtfsWalk;
                    self.vols[i].method_note = format!(
                        "Fast indexing was not possible ({e}) Using the folder walk instead."
                    );
                    self.start_scan(i);
                    return;
                }
                let has_store = {
                    let idx = self.index.read().unwrap();
                    Self::store_pos(&idx, root).is_some()
                };
                if has_store {
                    self.vols[i].note = format!("The last rescan failed: {e}");
                } else {
                    self.vols[i].state = VolState::Failed(e);
                }
            }
            Ok(store) => {
                let mut store = *store;
                let spec = self.vols[i].spec.clone();
                store.meta.label = spec.label.clone();
                store.meta.fs = spec.fs.clone();
                store.meta.serial = spec.serial;
                store.meta.scanned_unix = sys::now_unix();
                store.meta.scan_ms = ms;
                store.excludes = self.config.excludes.clone();
                let pending = std::mem::take(&mut self.vols[i].pending);
                for c in &pending {
                    store.apply(c);
                }
                if store.needs_sweep() {
                    store.sweep_orphans();
                }
                self.install(i, store);
                let v = &mut self.vols[i];
                v.from_disk = false;
                v.dirty = true;
                v.last_update = sys::now_unix();
                // Whatever went wrong before is over.
                v.note.clear();
                if kind == VolumeKind::NtfsMft {
                    match Journal::open(root) {
                        Ok(j) => v.journal = Some(j),
                        Err(e) => v.note = format!("Live updates are off: {e}"),
                    }
                }
                self.save_volume(i);
            }
        }
    }

    /// Applies changes to the store of `root`. Returns whether anything changed.
    fn apply_changes(&mut self, i: usize, changes: &[Change]) -> bool {
        self.apply_changes_noting_new_folders(i, changes, None)
    }

    /// Like `apply_changes`; the paths of folders that were newly created are
    /// appended to `new_folders`.
    fn apply_changes_noting_new_folders(
        &mut self,
        i: usize,
        changes: &[Change],
        mut new_folders: Option<&mut Vec<String>>,
    ) -> bool {
        if changes.is_empty() {
            return false;
        }
        let root = self.vols[i].spec.root.clone();
        let mut changed = false;
        let ratings = self.shared.ratings.clone();
        let track_ratings = !ratings.is_empty();
        let track_changes = self.shared.track_changes.load(Ordering::Relaxed);
        {
            let mut idx = self.index.write().unwrap();
            if let Some(p) = Self::store_pos(&idx, &root) {
                let store = &mut idx.volumes[p];
                for c in changes {
                    // A file that changed, moved or went away is read again
                    // the next time its rating is needed.
                    if track_ratings {
                        invalidate_ratings(&ratings, store, c);
                    }
                    if track_changes {
                        if let Some(p) = changed_path(store, c) {
                            self.shared.note_changed(p);
                        }
                    }
                    let applied = store.apply(c);
                    if track_changes {
                        if let Change::Upsert { frn, .. } = c {
                            if let Some(slot) = store.slot_of(*frn) {
                                self.shared.note_changed(store.path(slot));
                            }
                        }
                    }
                    if track_ratings {
                        if let Change::Upsert { frn, .. } = c {
                            if let Some(slot) = store.slot_of(*frn) {
                                ratings.invalidate(&store.path(slot));
                            }
                        }
                    }
                    match applied {
                        Applied::Ignored => {}
                        Applied::Created(slot) => {
                            changed = true;
                            if let Some(list) = new_folders.as_deref_mut() {
                                if store.entry(slot).map(|e| e.is_dir()).unwrap_or(false) {
                                    list.push(store.path(slot));
                                }
                            }
                        }
                        _ => changed = true,
                    }
                }
                if store.needs_sweep() {
                    store.sweep_orphans();
                }
                if changed {
                    self.shared.bump(&mut idx, false);
                }
            }
        }
        if self.vols[i].scan_cancel.is_some() {
            self.vols[i].pending.extend_from_slice(changes);
        }
        if changed {
            self.vols[i].dirty = true;
            self.vols[i].last_update = sys::now_unix();
            self.shared.ratings.index_changed();
            (self.shared.wake)();
        }
        changed
    }

    fn watch_event(&mut self, root: &str, event: WatchEvent) {
        let Some(i) = self.vol_pos(root) else { return };
        match event {
            WatchEvent::Changes(changes) => {
                let mut new_folders = Vec::new();
                self.apply_changes_noting_new_folders(i, &changes, Some(&mut new_folders));
                // A folder moved in from outside the watched tree arrives as a
                // single "added" notice: list what it brought along.
                for folder in new_folders.iter().take(64) {
                    let inside = walk::tree_changes(folder, 200_000);
                    self.apply_changes(i, &inside);
                }
            }
            WatchEvent::Overflow => self.vols[i].rescan_wanted = true,
            WatchEvent::Closed(why) => {
                self.vols[i].watcher = None;
                self.vols[i].note = format!("Live updates stopped: {why}");
            }
        }
    }

    /// The entry of `path` on a volume that does not report changes by
    /// itself: (number of the volume in `vols`, in the index, slot).
    fn find_unwatched(&self, idx: &Index, path: &str) -> Option<(usize, usize, u32)> {
        self.vols.iter().enumerate().find_map(|(i, v)| {
            if v.journal.is_some() || v.watcher.is_some() {
                return None;
            }
            let p = Self::store_pos(idx, &v.spec.root)?;
            let slot = idx.volumes[p].resolve_path(path)?;
            (slot != 0).then_some((i, p, slot))
        })
    }

    fn removed(&mut self, path: String) {
        self.removed_until(path, Instant::now() + RECHECK_FOR);
    }

    /// `path` was reported as deleted or moved away: drop it from volumes
    /// that would only notice at the next rescan, once it really is gone.
    fn removed_until(&mut self, path: String, until: Instant) {
        self.shared.ratings.invalidate(&path);
        let index = self.index.clone();
        let found = self.find_unwatched(&index.read().unwrap(), &path);
        let Some((i, p, slot)) = found else { return };
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                if self.recheck.len() < RECHECK_MAX {
                    self.recheck.push((path, until));
                }
                return;
            }
        }
        {
            let mut idx = index.write().unwrap();
            idx.volumes[p].remove_slot(slot);
            self.shared.bump(&mut idx, false);
        }
        if self.vols[i].scan_cancel.is_some() {
            self.vols[i].pending.push(Change::DeletePath { path });
        }
        self.vols[i].dirty = true;
        (self.shared.wake)();
    }

    /// The program renamed a file: show the new name at once, also on
    /// volumes that would only notice at the next rescan.
    fn renamed(&mut self, from: &str, to: &str) {
        self.shared.ratings.invalidate(from);
        let index = self.index.clone();
        let found = self.find_unwatched(&index.read().unwrap(), from);
        let (Some((i, p, slot)), Some(name)) = (found, to.rsplit('\\').next()) else {
            return;
        };
        {
            let mut idx = index.write().unwrap();
            idx.volumes[p].rename_slot(slot, name);
            self.shared.bump(&mut idx, false);
        }
        // A scan that is running may have read the old name already.
        if self.vols[i].scan_cancel.is_some() {
            self.vols[i].rescan_wanted = true;
        }
        self.vols[i].dirty = true;
        (self.shared.wake)();
    }

    /// Indexes drives that were plugged in and drops those that are gone.
    fn follow_drives(&mut self) {
        let Some(source) = self.config.follow_drives.clone() else {
            return;
        };
        if self.drives_seen.elapsed() < DRIVES_EVERY {
            return;
        }
        self.drives_seen = Instant::now();
        let mask = (source.drives)();
        if mask == self.drives {
            return;
        }
        self.drives = mask;
        let config = EngineConfig {
            roots: (source.roots)(),
            ..self.config.clone()
        };
        self.configure(config);
        self.publish();
    }

    fn tick(&mut self) {
        let mut publish = false;
        self.follow_drives();
        if self.recheck_at.elapsed() > Duration::from_millis(1500) {
            self.recheck_at = Instant::now();
            for (path, until) in std::mem::take(&mut self.recheck) {
                if Instant::now() < until {
                    self.removed_until(path, until);
                }
            }
        }
        for i in 0..self.vols.len() {
            // Change journal.
            if self.vols[i].journal.is_some() && self.vols[i].scan_cancel.is_none() {
                publish |= self.poll_journal(i);
            }
            let v = &self.vols[i];
            if v.scan_cancel.is_some() || matches!(v.state, VolState::Loading) {
                continue;
            }
            let live = v.journal.is_some() || v.watcher.is_some();
            let due = !live
                && v.last_scan.elapsed()
                    > Duration::from_secs(self.config.rescan_minutes.max(1) as u64 * 60);
            if v.rescan_wanted || (due && !matches!(v.state, VolState::Failed(_))) {
                self.start_scan(i);
                publish = true;
            }
        }
        if self.last_save.elapsed() > AUTOSAVE {
            self.save_dirty();
            publish = true;
        }
        if publish {
            self.publish();
        }
    }

    fn poll_journal(&mut self, i: usize) -> bool {
        let root = self.vols[i].spec.root.clone();
        let (journal_id, from) = {
            let idx = self.index.read().unwrap();
            match Self::store_pos(&idx, &root) {
                Some(p) => (idx.volumes[p].meta.journal_id, idx.volumes[p].meta.next_usn),
                None => return false,
            }
        };
        let mut events = Vec::new();
        let read = self.vols[i]
            .journal
            .as_mut()
            .map(|j| j.read(journal_id, from, &mut events));
        let next = match read {
            Some(Ok(next)) => next,
            Some(Err(_)) => {
                // The journal was recreated or wrapped: start over.
                self.vols[i].journal = None;
                self.start_scan(i);
                return true;
            }
            None => return false,
        };
        if next == from && events.is_empty() {
            return false;
        }
        let (changes, stat_frns) = ntfs::changes_from_events(&events);
        let changed = self.apply_changes(i, &changes);
        // Sizes and times are not in the journal: look them up.
        let mut targets: Vec<(u64, String)> = Vec::new();
        {
            let idx = self.index.read().unwrap();
            if let Some(p) = Self::store_pos(&idx, &root) {
                let store = &idx.volumes[p];
                for frn in stat_frns {
                    if let Some(slot) = store.slot_of(frn) {
                        targets.push((frn, store.path(slot)));
                    }
                }
            }
        }
        let metas: Vec<Change> = targets
            .into_iter()
            .filter_map(|(frn, path)| walk::stat(&path).map(|(_, meta)| Change::Meta { frn, meta }))
            .collect();
        let changed = self.apply_changes(i, &metas) || changed;
        {
            let mut idx = self.index.write().unwrap();
            if let Some(p) = Self::store_pos(&idx, &root) {
                idx.volumes[p].meta.next_usn = next;
            }
        }
        if !changed && !events.is_empty() {
            // The position moved: worth saving eventually, nothing to redraw.
            self.vols[i].dirty = true;
        }
        changed
    }

    fn save_volume(&mut self, i: usize) {
        let root = self.vols[i].spec.root.clone();
        let Some(file) = self.file_for(&root) else {
            self.vols[i].dirty = false;
            return;
        };
        // Tidy up first if a lot of garbage has piled up.
        let needs_compact = {
            let idx = self.index.read().unwrap();
            Self::store_pos(&idx, &root)
                .map(|p| idx.volumes[p].garbage_ratio() > 0.2)
                .unwrap_or(false)
        };
        if needs_compact {
            let mut idx = self.index.write().unwrap();
            if let Some(p) = Self::store_pos(&idx, &root) {
                idx.volumes[p].compact();
                idx.volumes[p].restamp();
                self.shared.bump(&mut idx, true);
            }
            drop(idx);
            (self.shared.wake)();
        }
        let idx = self.index.read().unwrap();
        if let Some(p) = Self::store_pos(&idx, &root) {
            match idx.volumes[p].save(&file) {
                Ok(()) => {
                    drop(idx);
                    self.vols[i].dirty = false;
                    self.last_save_unix = sys::now_unix();
                }
                Err(e) => {
                    drop(idx);
                    self.vols[i].note = e;
                }
            }
        }
    }

    fn save_dirty(&mut self) {
        self.last_save = Instant::now();
        for i in 0..self.vols.len() {
            if self.vols[i].dirty && self.vols[i].scan_cancel.is_none() {
                self.save_volume(i);
            }
        }
    }

    fn publish(&self) {
        let idx = self.index.read().unwrap();
        let mut status = EngineStatus {
            elevated: self.config.elevated,
            last_save_unix: self.last_save_unix,
            ..Default::default()
        };
        for v in &self.vols {
            let store = Self::store_pos(&idx, &v.spec.root).map(|p| &idx.volumes[p]);
            let entries = store.map(|s| s.live_count().saturating_sub(1)).unwrap_or(0);
            let memory = store.map(|s| s.memory_bytes()).unwrap_or(0);
            status.total_entries += entries;
            status.memory_bytes += memory;
            status.busy |= matches!(v.state, VolState::Loading | VolState::Scanning { .. });
            status.volumes.push(VolStatus {
                root: v.spec.root.clone(),
                label: v.spec.label.clone(),
                fs: v.spec.fs.clone(),
                kind: store.map(|s| s.meta.kind).unwrap_or(v.desired),
                state: v.state.clone(),
                refreshing: v.scan_cancel.is_some() && store.is_some(),
                entries,
                memory_bytes: memory,
                live: v.journal.is_some() || v.watcher.is_some(),
                last_update_unix: v.last_update,
                scanned_unix: store.map(|s| s.meta.scanned_unix).unwrap_or(0),
                scan_ms: store.map(|s| s.meta.scan_ms).unwrap_or(0),
                from_disk: v.from_disk,
                note: [v.method_note.as_str(), v.note.as_str()]
                    .into_iter()
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
        }
        drop(idx);
        *self.shared.status.lock().unwrap() = status;
        (self.shared.wake)();
    }
}

/// Forgets the cached rating of the file a change is about (as it was before
/// the change).
fn invalidate_ratings(ratings: &Ratings, store: &VolumeStore, change: &Change) {
    let slot = match change {
        Change::Upsert { frn, .. } | Change::Delete { frn } | Change::Meta { frn, .. } => {
            store.slot_of(*frn)
        }
        Change::DeletePath { path } => {
            ratings.invalidate(path);
            None
        }
    };
    if let Some(slot) = slot {
        ratings.invalidate(&store.path(slot));
    }
}

/// The path a change is about, as it was before the change.
fn changed_path(store: &VolumeStore, change: &Change) -> Option<String> {
    match change {
        Change::Upsert { frn, .. } | Change::Delete { frn } | Change::Meta { frn, .. } => {
            store.slot_of(*frn).map(|s| store.path(s))
        }
        Change::DeletePath { path } => Some(path.clone()),
    }
}

/// Loads every saved index found in `dir` (command line searches).
pub fn load_saved(dir: &Path) -> Index {
    let mut index = Index::default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return index;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "ffi").unwrap_or(false))
        .collect();
    files.sort();
    for f in files {
        if let Ok(store) = VolumeStore::load(&f) {
            index.volumes.push(store);
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{attr, Meta, VolumeBuilder, VolumeMeta};

    fn tiny_index() -> Index {
        let mut b = VolumeBuilder::new(VolumeMeta::new("C:", VolumeKind::NtfsWalk));
        b.set_root_frn(5);
        b.push(10, 5, "Photos", attr::DIRECTORY, Meta::default());
        b.push(
            11,
            10,
            "beach.jpg",
            0,
            Meta {
                size: 100,
                mtime: 5,
                ctime: 4,
            },
        );
        b.push(
            12,
            10,
            "city.jpg",
            0,
            Meta {
                size: 200,
                mtime: 6,
                ctime: 4,
            },
        );
        Index {
            volumes: vec![b.finish(&Excludes::default(), true)],
            epoch: 7,
            ..Default::default()
        }
    }

    fn request(id: u64, text: &str) -> SearchRequest {
        SearchRequest {
            id,
            text: text.into(),
            filter: None,
            options: SearchOptions::default(),
            sort: SortKey::Name,
            ascending: true,
            then_by: Vec::new(),
        }
    }

    #[test]
    fn search_thread_answers_and_rows_resolve() {
        let woken = Arc::new(AtomicU64::new(0));
        let w = woken.clone();
        let engine = Engine::with_index(
            tiny_index(),
            Box::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
        );
        engine.submit(request(1, "jpg"));
        let started = Instant::now();
        let results = loop {
            if let Some(r) = engine.poll_results() {
                break r;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no results");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(results.id, 1);
        assert_eq!(results.epoch, 7);
        assert_eq!(results.hits.len(), 2);
        assert_eq!(results.total_bytes, 300);
        assert!(woken.load(Ordering::SeqCst) >= 1);
        let rows = engine.rows(&results.hits);
        assert_eq!(rows[0].name, "beach.jpg");
        assert_eq!(rows[0].dir, "C:\\Photos");
        assert_eq!(rows[0].full_path(), "C:\\Photos\\beach.jpg");
        assert_eq!(rows[0].ext, "jpg");
        assert!(rows[0].exists && !rows[0].is_dir);
        assert_eq!(
            engine.paths(&results.hits),
            vec!["C:\\Photos\\beach.jpg", "C:\\Photos\\city.jpg"]
        );
        // A stale hit resolves to a row that does not exist.
        let gone = engine.rows(&[Hit {
            vol: 0,
            slot: 9999,
            gen: 0,
        }]);
        assert!(!gone[0].exists);
        engine.shutdown();
    }

    fn wait_for(engine: &Engine, id: u64) -> SearchResults {
        let started = Instant::now();
        loop {
            if let Some(r) = engine.poll_results() {
                if r.id == id && !r.provisional {
                    return r;
                }
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no results");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 1.2 bug: after a search that went wrong (bad syntax, nothing found,
    /// looking inside files, a rating sort), clearing the box must list
    /// everything again at once.
    #[test]
    fn clearing_the_box_after_any_search_shows_everything() {
        let engine = Engine::with_index(tiny_index(), Box::new(|| {}));
        let mut id = 0;
        let mut run = |text: &str, sort: SortKey| {
            id += 1;
            let mut r = request(id, text);
            r.sort = sort;
            engine.submit(r);
            wait_for(&engine, id)
        };
        let everything = run("", SortKey::Name).hits.len();
        assert_eq!(everything, 3);
        for (bad, sort) in [
            ("size:abc", SortKey::Name),
            ("rating:9", SortKey::Name),
            ("\"unclosed", SortKey::Name),
            ("regex:(", SortKey::Name),
            ("content:invoice", SortKey::Name),
            ("zebra quarterly", SortKey::Name),
            ("<a|b", SortKey::Name),
            ("jpg", SortKey::Rating),
            ("", SortKey::Rating),
        ] {
            let _ = run(bad, sort);
            let cleared = run("", SortKey::Name);
            assert!(
                cleared.error.is_none(),
                "after {bad:?}: {:?}",
                cleared.error
            );
            assert_eq!(cleared.hits.len(), everything, "after {bad:?}");
        }
        // Typing fast: only the newest search counts.
        for (k, t) in ["b", "be", "bea", "beac", "beach"].iter().enumerate() {
            engine.submit(request(100 + k as u64, t));
        }
        let last = wait_for(&engine, 104);
        assert_eq!(last.hits.len(), 1);
        engine.shutdown();
    }

    /// 1.2 bug: a search sorted by rating waited for every rating to be read
    /// before showing anything. Now the list comes at once (provisional,
    /// with what is known) and the final one follows.
    #[test]
    fn rating_sorts_answer_before_the_ratings_are_read() {
        // A drive letter that does not exist: reading fails fast and no
        // real file is touched.
        let mut b = VolumeBuilder::new(VolumeMeta::new("Q:", VolumeKind::NtfsWalk));
        b.set_root_frn(5);
        b.push(10, 5, "Photos", attr::DIRECTORY, Meta::default());
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            b.push(
                11 + i as u64,
                10,
                n,
                0,
                Meta {
                    size: 10,
                    mtime: 1,
                    ctime: 1,
                },
            );
        }
        let index = Index {
            volumes: vec![b.finish(&Excludes::default(), true)],
            epoch: 1,
            ..Default::default()
        };
        let ratings = Ratings::files(None);
        let mut req = request(1, "");
        req.sort = SortKey::Rating;
        req.ascending = false;
        req.then_by = vec![query::SortLevel::new(SortKey::Name, true)];
        let cancel = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let Begun::Slow {
            query,
            hits,
            content,
            started,
            at,
        } = begin_search(&index, &req, &cancel)
        else {
            panic!("a rating sort reads ratings");
        };
        let early = std::cell::RefCell::new(Vec::new());
        let done = complete_search(
            &|f| f(&index),
            &req,
            query,
            hits,
            content,
            started,
            at,
            true,
            &ratings,
            &cancel,
            &stop,
            &|r| early.borrow_mut().push(r),
        )
        .unwrap();
        let early = early.into_inner();
        assert_eq!(early.len(), 1, "one early answer");
        assert!(early[0].provisional);
        assert_eq!(early[0].hits.len(), 4, "everything is listed at once");
        assert!(!done.provisional);
        assert_eq!(done.hits.len(), 4);
    }

    /// Files that go away while ratings are read leave the list together
    /// with their stars, and the results say which index they belong to.
    #[test]
    fn slow_searches_drop_files_that_went_away_meanwhile() {
        let mut index = tiny_index();
        let hits = search_now(&index, &request(1, "jpg")).hits.to_vec();
        let at = (index.epoch, index.layout);
        index.volumes[0].remove_slot(hits[0].slot);
        index.epoch += 1;
        let mut req = request(1, "jpg");
        req.sort = SortKey::Rating;
        let query = query::parse("jpg", None, &req.options, now()).unwrap();
        let extra = Extra {
            stars: Some(vec![5, 3]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let r = finish_search(
            &index,
            &req,
            query,
            hits.clone(),
            extra,
            started,
            at,
            &cancel,
        );
        let r = r.unwrap();
        assert_eq!(*r.hits, hits[1..]);
        assert_eq!((r.epoch, r.layout), at);
    }

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("findforge-engine-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wait(what: &str, ok: impl Fn() -> bool) {
        let started = Instant::now();
        while !ok() {
            assert!(
                started.elapsed() < Duration::from_secs(40),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A folder indexed the way a FAT or network drive is: no live updates.
    fn unwatched(dir: &Path) -> RootSpec {
        RootSpec {
            root: dir.to_string_lossy().into_owned(),
            is_drive: false,
            fs: "FAT32".into(),
            label: String::new(),
            serial: 7,
        }
    }

    fn config(roots: Vec<RootSpec>) -> EngineConfig {
        EngineConfig {
            roots,
            excludes: Excludes::default(),
            rescan_minutes: 600,
            data_dir: None,
            elevated: false,
            refresh_loaded: true,
            follow_drives: None,
        }
    }

    fn find(engine: &Engine, text: &str) -> Vec<Hit> {
        let idx = engine.index().read().unwrap();
        search_now(&idx, &request(1, text)).hits.to_vec()
    }

    /// Selecting a file and pressing Del after the drive was scanned again
    /// must never reach another file that got the same slot number.
    #[test]
    fn hits_from_before_a_rescan_never_name_another_file() {
        let dir = temp("rescan");
        for n in ["b.txt", "c.txt", "d.txt"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let engine = Engine::start(config(vec![unwatched(&dir)]), Box::new(|| {}));
        wait("first scan", || find(&engine, "txt").len() == 3);
        let old = find(&engine, "txt");
        let paths = engine.paths(&old);
        let layout = engine.layout();
        // The new scan finds one more file, first in the folder.
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        engine.rescan(None);
        wait("the rescan", || find(&engine, "txt").len() == 4);
        assert_ne!(engine.layout(), layout, "the window must search again");
        assert!(engine.paths(&old).is_empty());
        assert!(engine.rows(&old).iter().all(|r| !r.exists));
        // The same files are found again by path.
        let new = find(&engine, "txt");
        let mut found: Vec<String> = engine
            .locate(&new, &paths)
            .into_iter()
            .map(|(pos, i)| {
                assert_eq!(engine.paths(&[new[pos]]), [paths[i].clone()]);
                paths[i].clone()
            })
            .collect();
        found.sort();
        assert_eq!(found, paths);
        engine.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removals_and_renames_show_at_once_on_drives_without_live_updates() {
        let dir = temp("removed");
        for n in ["keep.txt", "bin.txt", "old name.doc"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        let engine = Engine::start(config(vec![unwatched(&dir)]), Box::new(|| {}));
        wait("first scan", || find(&engine, "file:").len() == 3);
        assert!(!engine.status().volumes[0].live);
        // Reported as deleted, but the user cancelled: it stays.
        engine.note_removed(&p("keep.txt"));
        std::fs::remove_file(p("bin.txt")).unwrap();
        engine.note_removed(&p("bin.txt"));
        wait("the deletion", || find(&engine, "bin").is_empty());
        assert_eq!(find(&engine, "keep").len(), 1, "it still exists");
        // Explorer finishes a moment later: noticed too.
        std::fs::remove_file(p("keep.txt")).unwrap();
        wait("the late deletion", || find(&engine, "keep").is_empty());
        // Renamed: the new name, extension included, and the same hit.
        let hit = find(&engine, "old");
        std::fs::rename(p("old name.doc"), p("new name.pdf")).unwrap();
        engine.note_renamed(&p("old name.doc"), &p("new name.pdf"));
        wait("the new name", || {
            find(&engine, "\"new name\" ext:pdf").len() == 1
        });
        assert!(find(&engine, "old").is_empty());
        assert_eq!(engine.paths(&hit), [p("new name.pdf")]);
        engine.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_rescan_is_forgotten_once_one_succeeds() {
        let dir = temp("note");
        let away = dir.with_extension("away");
        let _ = std::fs::remove_dir_all(&away);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let engine = Engine::start(config(vec![unwatched(&dir)]), Box::new(|| {}));
        wait("first scan", || find(&engine, "a.txt").len() == 1);
        std::fs::rename(&dir, &away).unwrap();
        engine.rescan(None);
        wait("the failure", || {
            !engine.status().volumes[0].note.is_empty()
        });
        assert_eq!(find(&engine, "a.txt").len(), 1, "the old index stays");
        std::fs::rename(&away, &dir).unwrap();
        // (Not through `rescan`, which clears the note by itself.)
        let mut c = config(vec![unwatched(&dir)]);
        c.excludes = Excludes::new(&[], &["*.bak".to_string()]);
        engine.reconfigure(c);
        wait("the success", || engine.status().volumes[0].note.is_empty());
        engine.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn drives_plugged_in_later_are_indexed_and_unplugged_ones_dropped() {
        static DRIVES: AtomicU64 = AtomicU64::new(1);
        let (a, b) = (temp("drive-a"), temp("drive-b"));
        std::fs::write(a.join("on a.txt"), "a").unwrap();
        std::fs::write(b.join("on b.txt"), "b").unwrap();
        let (sa, sb) = (unwatched(&a), unwatched(&b));
        let mut c = config(vec![sa.clone()]);
        c.follow_drives = Some(RootSource {
            drives: || DRIVES.load(Ordering::SeqCst) as u32,
            roots: Arc::new(move || match DRIVES.load(Ordering::SeqCst) {
                3 => vec![sa.clone(), sb.clone()],
                _ => vec![sb.clone()],
            }),
        });
        let engine = Engine::start(c, Box::new(|| {}));
        wait("the first drive", || find(&engine, "txt").len() == 1);
        DRIVES.store(3, Ordering::SeqCst);
        wait("the second drive", || find(&engine, "txt").len() == 2);
        let on_b = find(&engine, "\"on b\"");
        DRIVES.store(2, Ordering::SeqCst);
        wait("the first to go", || find(&engine, "txt").len() == 1);
        // The other drive moved up in the index: old hits must not follow.
        assert_eq!(find(&engine, "\"on b\"").len(), 1);
        assert!(engine.paths(&on_b).is_empty());
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_folder_inside_another_listed_one_is_indexed_once() {
        let s = Settings {
            index_fixed_drives: false,
            folders: vec![
                "Q:\\Work\\Reports".into(),
                "Q:\\Workshop".into(),
                "q:\\work\\".into(),
            ],
            ..Default::default()
        };
        let roots: Vec<String> = roots_from_settings(&s)
            .into_iter()
            .map(|r| r.root)
            .collect();
        assert_eq!(roots, ["q:\\work", "Q:\\Workshop"]);
    }

    #[test]
    fn file_names_are_safe_and_distinct() {
        let a = index_file_name("C:");
        let b = index_file_name("D:");
        let c = index_file_name("\\\\server\\share\\Folder With Spaces");
        assert_ne!(a, b);
        for n in [&a, &b, &c] {
            assert!(n.ends_with(".ffi"));
            assert!(n
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "-_.".contains(ch)));
        }
        assert_eq!(index_file_name("c:"), index_file_name("c:"));
    }

    #[test]
    fn row_paths() {
        let r = Row {
            name: "a.txt".into(),
            dir: "C:\\".into(),
            ..Default::default()
        };
        assert_eq!(r.full_path(), "C:\\a.txt");
    }
}
