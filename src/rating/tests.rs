use super::*;
use crate::engine::{self, Engine, EngineConfig, RootSpec, SearchRequest};
use crate::index::Excludes;
use crate::query::{SearchOptions, SortKey};
use std::path::{Path, PathBuf};

#[test]
fn the_first_pass_needs_no_time_before_the_pc_started() {
    assert!(pass_due(None));
    assert!(!pass_due(Some(Duration::from_secs(5))));
    assert!(pass_due(Some(Duration::from_secs(21))));
}

#[test]
fn stars_follow_file_explorer() {
    assert_eq!(stars(0), 0);
    assert_eq!(stars(1), 1);
    assert_eq!(stars(12), 1);
    assert_eq!(stars(13), 2);
    assert_eq!(stars(25), 2);
    assert_eq!(stars(50), 3);
    assert_eq!(stars(75), 4);
    assert_eq!(stars(87), 4);
    assert_eq!(stars(88), 5);
    assert_eq!(stars(99), 5);
    for s in 0..=5 {
        assert_eq!(stars(value_for_stars(s)), s);
    }
    assert_eq!(value_for_stars(9), 99);
    assert_eq!(path_key("C:\\Photos\\A.JPG"), path_key("c:\\photos\\a.jpg"));
    assert_ne!(path_key("C:\\a.jpg"), path_key("C:\\b.jpg"));
}

#[test]
fn demo_ratings_are_invented_and_stable() {
    let r = Ratings::demo();
    assert!(r.can_have_rating("jpg"));
    assert!(r.can_have_rating("mp3"));
    assert!(!r.can_have_rating("txt"));
    assert!(!r.can_have_rating(""));
    let path = "C:\\Users\\Alex\\Pictures\\Lisbon-0042.jpg";
    let a = r.lookup(path, "jpg", false, 10, 20);
    let b = r.lookup(path, "jpg", false, 10, 20);
    assert_eq!(a, b);
    assert!(matches!(a, Lookup::Known(_)));
    assert_eq!(r.lookup(path, "txt", false, 10, 20), Lookup::NotApplicable);
    assert_eq!(r.lookup("C:\\Users", "", true, 0, 0), Lookup::NotApplicable);
    // Some of many invented photos are rated, some are not.
    let values: Vec<u8> = (0..200)
        .map(|i| demo_value(&format!("C:\\P\\IMG_{i:04}.jpg")))
        .collect();
    assert!(values.contains(&0) && values.contains(&99) && values.contains(&25));
    // A demo write sticks (nothing on disk changes).
    r.demo_set(path, 10, 20, 1);
    assert_eq!(r.lookup(path, "jpg", false, 10, 20), Lookup::Known(1));
    assert!(r.write_stars(&[path.to_string()], 3).is_empty());
    assert_eq!(r.lookup(path, "jpg", false, 10, 20), Lookup::Known(50));
    assert_eq!(r.write_stars(&["C:\\x.txt".to_string()], 3).len(), 1);
}

#[test]
fn the_cache_is_saved_and_loaded() {
    let dir = test_root().join(format!("cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let r = Ratings::files(Some(dir.clone()));
        r.store(path_key("D:\\x\\a.jpg"), 100, 2000, 75);
        r.store(path_key("D:\\x\\b.jpg"), 101, 3000, 0);
        r.save();
    }
    let r = Ratings::files(Some(dir.clone()));
    assert_eq!(r.cached("D:\\X\\A.jpg", 100, 2000), Some(75));
    assert_eq!(r.cached("D:\\x\\b.jpg", 101, 3000), Some(0));
    // A different date or size means the file changed: not valid any more.
    assert_eq!(r.cached("D:\\x\\a.jpg", 102, 2000), None);
    assert_eq!(r.cached("D:\\x\\a.jpg", 100, 2001), None);
    r.invalidate("D:\\x\\a.jpg");
    assert!(!r.has_entry("D:\\x\\a.jpg"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------------------------
// Real files, written and read through the Windows property system. Only
// files this test creates, in its own folder, are ever touched.
// ------------------------------------------------------------------------------------

/// Where the tests make their throwaway folders: `FINDFORGE_TEST_DIR`, or the
/// temp folder.
pub(crate) fn test_root() -> PathBuf {
    std::env::var_os("FINDFORGE_TEST_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// A small, valid JPEG.
pub(crate) fn make_jpeg(path: &Path, shade: u8) {
    let img = image::RgbImage::from_fn(32, 24, |x, y| {
        image::Rgb([shade, (x * 8) as u8, (y * 10) as u8])
    });
    img.save_with_format(path, image::ImageFormat::Jpeg)
        .unwrap();
}

/// A short, valid MP3: an ID3v2 header and a few silent MPEG-1 Layer III
/// frames (128 kbit/s, 44.1 kHz).
pub(crate) fn make_mp3(path: &Path) {
    let mut data = Vec::new();
    // ID3v2.3 header with an empty tag (size 0).
    data.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x00");
    for _ in 0..40 {
        // 417-byte frame: header FF FB 90 64, then silence.
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        data.extend_from_slice(&frame);
    }
    std::fs::write(path, data).unwrap();
}

struct TempTree(PathBuf);

impl Drop for TempTree {
    fn drop(&mut self) {
        // Read-only files would stop the removal.
        if let Ok(list) = std::fs::read_dir(&self.0) {
            for e in list.flatten() {
                if let Ok(meta) = e.metadata() {
                    let mut p = meta.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = std::fs::set_permissions(e.path(), p);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tree(name: &str) -> TempTree {
    let dir = test_root().join(format!("findforge-rating-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    TempTree(dir)
}

fn p(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

fn request(text: &str, sort: SortKey, ascending: bool) -> SearchRequest {
    SearchRequest {
        id: 1,
        text: text.to_string(),
        filter: None,
        options: SearchOptions::default(),
        sort,
        ascending,
        then_by: Vec::new(),
    }
}

fn names(index: &Index, hits: &[Hit]) -> Vec<String> {
    hits.iter().map(|h| index.name(*h).to_string()).collect()
}

#[cfg(windows)]
#[test]
fn ratings_are_written_read_searched_and_sorted() {
    let t = tree("files");
    let dir = &t.0;
    make_jpeg(&dir.join("alpha.jpg"), 10);
    make_jpeg(&dir.join("bravo.jpg"), 60);
    make_jpeg(&dir.join("charlie.jpg"), 120);
    make_jpeg(&dir.join("sub\\delta.jpg"), 200);
    make_mp3(&dir.join("song.mp3"));
    std::fs::write(dir.join("notes.txt"), b"plain text cannot carry a rating").unwrap();

    let r = Ratings::files(None);
    assert!(
        r.can_have_rating("jpg"),
        "no rating handler for .jpg on this PC"
    );
    assert!(!r.can_have_rating("txt"));
    // Writing, through the same API File Explorer uses.
    let failed = r.write_stars(&[p(dir, "alpha.jpg"), p(dir, "sub\\delta.jpg")], 5);
    assert!(failed.is_empty(), "{failed:?}");
    assert!(r.write_stars(&[p(dir, "bravo.jpg")], 2).is_empty());
    let mp3_ok = r.can_have_rating("mp3") && r.write_stars(&[p(dir, "song.mp3")], 4).is_empty();
    eprintln!("mp3 rating written: {mp3_ok}");
    // Reading back: the raw values File Explorer uses.
    assert_eq!(win::read(&p(dir, "alpha.jpg")).unwrap(), 99);
    assert_eq!(win::read(&p(dir, "bravo.jpg")).unwrap(), 25);
    assert_eq!(win::read(&p(dir, "charlie.jpg")).unwrap(), 0);
    if mp3_ok {
        assert_eq!(win::read(&p(dir, "song.mp3")).unwrap(), 75);
    }
    // Removing a rating (0 stars).
    assert!(r.write_stars(&[p(dir, "sub\\delta.jpg")], 0).is_empty());
    assert_eq!(win::read(&p(dir, "sub\\delta.jpg")).unwrap(), 0);
    assert!(r.write_stars(&[p(dir, "sub\\delta.jpg")], 3).is_empty());

    // Errors: a type that cannot store one, a read-only file, a locked file.
    let e = r.write_stars(&[p(dir, "notes.txt")], 3);
    assert_eq!(e.len(), 1);
    assert!(e[0].1.contains("cannot store a rating"), "{e:?}");
    make_jpeg(&dir.join("locked-ro.jpg"), 90);
    let ro = p(dir, "locked-ro.jpg");
    let mut perm = std::fs::metadata(&ro).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&ro, perm).unwrap();
    let e = r.write_stars(std::slice::from_ref(&ro), 3);
    assert!(e.len() == 1 && e[0].1.contains("read-only"), "{e:?}");
    make_jpeg(&dir.join("locked.jpg"), 30);
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _hold = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(dir.join("locked.jpg"))
            .unwrap();
        let e = r.write_stars(&[p(dir, "locked.jpg")], 3);
        assert_eq!(e.len(), 1, "a locked file must not be written");
        assert!(!e[0].1.is_empty());
    }
    assert_eq!(win::read(&p(dir, "locked.jpg")).unwrap(), 0);

    // Searching and sorting the folder.
    let cancel = AtomicBool::new(false);
    let store = crate::walk::walk_volume(
        &dir.to_string_lossy(),
        false,
        &Excludes::default(),
        &|_| {},
        &cancel,
    )
    .unwrap();
    let index = Index {
        volumes: vec![store],
        epoch: 1,
        ..Default::default()
    };
    let fresh = Ratings::files(None);
    let run = |text: &str| {
        let res = engine::search_now_with(&index, &request(text, SortKey::Name, true), &fresh);
        assert!(res.error.is_none(), "{text}: {:?}", res.error);
        names(&index, &res.hits)
    };
    let song_rated: Vec<&str> = if mp3_ok { vec!["song.mp3"] } else { vec![] };
    assert_eq!(run("rating:5"), ["alpha.jpg"]);
    let mut want = vec!["alpha.jpg", "bravo.jpg", "delta.jpg"];
    want.extend(&song_rated);
    want.sort();
    assert_eq!(run("rated:"), want);
    let mut want = vec!["alpha.jpg"];
    want.extend(&song_rated);
    assert_eq!(run("rating:>=4"), want);
    assert_eq!(run("rating:2..3"), ["bravo.jpg", "delta.jpg"]);
    assert_eq!(run("rating:3..5 sub\\"), ["delta.jpg"]);
    let mut none = vec!["charlie.jpg", "locked-ro.jpg", "locked.jpg", "notes.txt"];
    if !mp3_ok {
        none.push("song.mp3");
    }
    none.sort();
    assert_eq!(run("rating:none"), none);
    assert_eq!(
        run("rating:0 ext:jpg"),
        ["charlie.jpg", "locked-ro.jpg", "locked.jpg"]
    );
    // The second time everything comes from the cache.
    let res = engine::search_now_with(&index, &request("rated:", SortKey::Name, true), &fresh);
    let stats = res.rating.unwrap();
    assert_eq!(stats.read, 0);
    assert_eq!(stats.unread, 0);
    // Only the types that can carry a rating are candidates: not notes.txt,
    // not the folder.
    assert_eq!(
        stats.candidates,
        if fresh.can_have_rating("mp3") { 7 } else { 6 }
    );

    // Sorted by rating: most stars first, unrated last, ties by name.
    let sorted = |asc: bool| {
        let res = engine::search_now_with(&index, &request("", SortKey::Rating, asc), &fresh);
        names(&index, &res.hits)
    };
    let desc = sorted(false);
    let mut expect: Vec<&str> = vec!["alpha.jpg"];
    expect.extend(&song_rated);
    expect.extend(["delta.jpg", "bravo.jpg"]);
    let unrated_files = if mp3_ok {
        vec!["charlie.jpg", "locked-ro.jpg", "locked.jpg", "notes.txt"]
    } else {
        vec![
            "charlie.jpg",
            "locked-ro.jpg",
            "locked.jpg",
            "notes.txt",
            "song.mp3",
        ]
    };
    expect.extend(&unrated_files);
    // The folder `sub` sorts with the unrated items, by name.
    expect.push("sub");
    assert_eq!(desc, expect);
    let asc = sorted(true);
    let mut expect: Vec<&str> = vec!["bravo.jpg", "delta.jpg"];
    expect.extend(&song_rated);
    expect.push("alpha.jpg");
    expect.extend(&unrated_files);
    expect.push("sub");
    assert_eq!(asc, expect);

    // Stopping the reads: nothing more is read, unknown files count as unrated.
    let cold = Ratings::files(None);
    let hits = crate::query::search(
        &index,
        &crate::query::parse("ext:jpg", None, &SearchOptions::default(), now()).unwrap(),
        &cancel,
    );
    let mut job = rating_job(&cold, &index, &hits);
    assert_eq!(job.to_read(), hits.len());
    let stop = AtomicBool::new(true);
    let stats = job.run(&cold, &cancel, &stop);
    assert_eq!(stats.read, 0);
    assert_eq!(stats.unread, hits.len());
    assert!(job.filter(hits.clone(), &[(1, 5)]).0.is_empty());
}

fn now() -> crate::query::Now {
    crate::query::Now {
        unix: crate::sys::now_unix() as i64,
        utc_offset_secs: 0,
    }
}

#[cfg(windows)]
#[test]
fn a_changed_file_is_read_again() {
    let t = tree("watch");
    let dir = &t.0;
    make_jpeg(&dir.join("photo.jpg"), 40);
    make_jpeg(&dir.join("other.jpg"), 80);
    let photo = p(dir, "photo.jpg");
    {
        let r = Ratings::files(None);
        assert!(r.write_stars(std::slice::from_ref(&photo), 2).is_empty());
    }
    let root = dir.to_string_lossy().trim_end_matches('\\').to_string();
    let (label, fs, serial) = crate::volumes::drive_root_of(&root)
        .and_then(|d| crate::volumes::volume_information(&d))
        .unwrap_or_default();
    let config = EngineConfig {
        roots: vec![RootSpec {
            root,
            is_drive: false,
            fs,
            label,
            serial,
        }],
        excludes: Excludes::default(),
        rescan_minutes: 30,
        data_dir: None,
        elevated: false,
        refresh_loaded: true,
        follow_drives: None,
    };
    let engine = Engine::start(config, Box::new(|| {}));
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for {what}");
    };
    let search = |text: &str| -> Vec<String> {
        let idx = engine.index().read().unwrap();
        let res =
            engine::search_now_with(&idx, &request(text, SortKey::Name, true), engine.ratings());
        names(&idx, &res.hits)
    };
    wait("the index", &|| search("photo").len() == 1);
    assert_eq!(search("rating:2"), ["photo.jpg"]);
    assert!(engine.ratings().has_entry(&photo));
    // Change the file behind FindForge's back (as another program would):
    // the change notice from the folder watcher drops the cached rating…
    win::write(&photo, value_for_stars(5) as u32).unwrap();
    wait("the cached rating to be dropped", &|| {
        !engine.ratings().has_entry(&photo)
    });
    // …so the next search reads the new one.
    assert_eq!(search("rating:5"), ["photo.jpg"]);
    assert!(search("rating:2").is_empty());
    engine.shutdown();
}

/// `cargo test --lib bench_ratings -- --ignored --nocapture`: a generated
/// tree of pictures (some rated) and plain files, sorted and filtered by
/// rating cold (every picture read) and warm (from the cache).
#[cfg(windows)]
#[test]
#[ignore]
fn bench_ratings() {
    let t = tree("bench");
    let dir = &t.0;
    let pictures = 2000;
    let plain = 50_000;
    let started = Instant::now();
    for i in 0..pictures {
        let sub = dir.join(format!("sub\\set{:02}", i % 20));
        std::fs::create_dir_all(&sub).unwrap();
        make_jpeg(&sub.join(format!("img_{i:05}.jpg")), (i % 250) as u8);
    }
    for i in 0..plain {
        let sub = dir.join(format!("plain{:02}", i % 50));
        if i < 50 {
            std::fs::create_dir_all(&sub).unwrap();
        }
        std::fs::write(sub.join(format!("note_{i:06}.txt")), b"x").unwrap();
    }
    let writer = Ratings::files(None);
    let rated: Vec<String> = (0..pictures)
        .filter(|i| i % 3 == 0)
        .map(|i| p(dir, &format!("sub\\set{:02}\\img_{i:05}.jpg", i % 20)))
        .collect();
    for (k, path) in rated.iter().enumerate() {
        assert!(writer
            .write_stars(std::slice::from_ref(path), (k % 5 + 1) as u8)
            .is_empty());
    }
    println!(
        "generated {pictures} pictures ({} rated) and {plain} plain files in {:.1} s",
        rated.len(),
        started.elapsed().as_secs_f64()
    );
    let cancel = AtomicBool::new(false);
    let store = crate::walk::walk_volume(
        &dir.to_string_lossy(),
        false,
        &Excludes::default(),
        &|_| {},
        &cancel,
    )
    .unwrap();
    let index = Index {
        volumes: vec![store],
        epoch: 1,
        ..Default::default()
    };
    let r = Ratings::files(None);
    let time = |label: &str, text: &str, sort: SortKey| {
        let started = Instant::now();
        let res = engine::search_now_with(&index, &request(text, sort, false), &r);
        let s = res.rating.unwrap_or_default();
        println!(
            "{label:<34} {:>7} hits  {:>8.1} ms  (candidates {}, read {})",
            res.hits.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            s.candidates,
            s.read
        );
        res.hits.len()
    };
    time("name search (no ratings)", "note", SortKey::Name);
    time("sort all by rating, cold", "", SortKey::Rating);
    time("sort all by rating, warm", "", SortKey::Rating);
    assert_eq!(time("rated:, warm", "rated:", SortKey::Name), rated.len());
    time(
        "rating:>=4 set07\\, warm",
        "rating:>=4 set07\\",
        SortKey::Name,
    );
    time("name search again", "note", SortKey::Name);
    // Cold again with an empty cache, now that the new files have settled
    // (just after creating 52,000 files, virus scanning slows every read).
    let r2 = Ratings::files(None);
    let started = Instant::now();
    let res = engine::search_now_with(&index, &request("", SortKey::Rating, false), &r2);
    println!(
        "{:<34} {:>7} hits  {:>8.1} ms  (read {})",
        "sort all by rating, cold again",
        res.hits.len(),
        started.elapsed().as_secs_f64() * 1000.0,
        res.rating.unwrap().read
    );
}

/// `cargo test --release --lib bench_read_flags -- --ignored --nocapture`:
/// how long one rating read takes with different property store flags.
#[cfg(windows)]
#[test]
#[ignore]
fn bench_read_flags() {
    use windows::Win32::UI::Shell::PropertiesSystem::*;
    let t = tree("flags");
    let dir = &t.0;
    let n = 300;
    let paths: Vec<String> = (0..n)
        .map(|i| {
            let f = dir.join(format!("img_{i:04}.jpg"));
            make_jpeg(&f, i as u8);
            f.to_string_lossy().into_owned()
        })
        .collect();
    let w = Ratings::files(None);
    for p in paths.iter().step_by(3) {
        assert!(w.write_stars(std::slice::from_ref(p), 4).is_empty());
    }
    let flags = [
        ("GPS_DEFAULT", GPS_DEFAULT),
        ("GPS_DEFAULT (again)", GPS_DEFAULT),
        ("GPS_HANDLERPROPERTIESONLY", GPS_HANDLERPROPERTIESONLY),
        (
            "HANDLERPROPERTIESONLY|NO_OPLOCK",
            GPS_HANDLERPROPERTIESONLY | GPS_NO_OPLOCK,
        ),
        ("GPS_FASTPROPERTIESONLY", GPS_FASTPROPERTIESONLY),
        ("GPS_BESTEFFORT", GPS_BESTEFFORT),
    ];
    for (label, f) in flags {
        let started = Instant::now();
        let mut rated = 0;
        let mut errors = 0;
        for p in &paths {
            match win::read_with(p, f) {
                Ok(v) if v > 0 => rated += 1,
                Ok(_) => {}
                Err(_) => errors += 1,
            }
        }
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "{label:<34} {:>7.2} ms/file  rated {rated:>3}  errors {errors}",
            ms / n as f64
        );
    }
    // In parallel, on the rating threads.
    for (label, f) in [
        ("parallel GPS_DEFAULT", GPS_DEFAULT),
        ("parallel HANDLERONLY", GPS_HANDLERPROPERTIESONLY),
    ] {
        let started = Instant::now();
        let rated: usize = pool().install(|| {
            paths
                .par_iter()
                .map(|p| (win::read_with(p, f).unwrap_or(0) > 0) as usize)
                .sum()
        });
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "{label:<34} {:>7.2} ms/file  rated {rated:>3}",
            ms / n as f64
        );
    }
}
