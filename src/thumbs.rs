//! Thumbnails and icons from the Windows shell, the same images Explorer
//! shows, plus a bounded worker pool that produces them in the background and
//! a byte-capped LRU cache to keep them in.
//!
//! Everything that touches a file may block on the disk or on a third-party
//! thumbnail handler: call it from the [`ThumbPool`] workers (or another
//! worker thread initialised with [`init_sta_thread`]), never from the window
//! thread.

use crate::sys::wide;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, SHGetPropertyStoreFromParsingName, GETPROPERTYSTOREFLAGS, GPS_DEFAULT,
    GPS_FASTPROPERTIESONLY, PROPERTYKEY,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHGetImageList,
    SHFILEINFOW, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHIL_EXTRALARGE, SHIL_JUMBO,
    SHIL_LARGE, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_INCACHEONLY,
    SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

// --------------------------------------------------------------------------------------
// Images
// --------------------------------------------------------------------------------------

/// Straight (not premultiplied) RGBA, rows top-down.
#[derive(Clone, Debug, PartialEq)]
pub struct ThumbImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl ThumbImage {
    /// Memory taken by the pixels (for cache accounting).
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }
}

/// What kind of Shell image to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    /// A real thumbnail only (`SIIGBF_THUMBNAILONLY`).
    Thumbnail,
    /// The thumbnail, else the Shell icon.
    ThumbnailOrIcon,
    /// The Shell icon only (`SIIGBF_ICONONLY`).
    Icon,
}

/// How a path may be touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// An ordinary local file: anything goes.
    Local,
    /// Offline or a cloud placeholder: only Explorer's thumbnail cache
    /// (`SIIGBF_INCACHEONLY`), never hydrate the file.
    CacheOnly,
    /// A network path (or a missing file): do not touch it.
    Skip,
}

/// `FILE_ATTRIBUTE_OFFLINE`.
const ATTR_OFFLINE: u32 = 0x1000;
/// `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
/// `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`.
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// Decides how a path may be touched without slowness or cloud downloads:
/// UNC paths (`\\server\...`, `\\?\UNC\...`) and drive letters whose
/// `GetDriveTypeW` is `DRIVE_REMOTE` (cached per letter) → [`Access::Skip`];
/// otherwise `GetFileAttributesW` (which never opens the file): offline or
/// recall-on-open / recall-on-data-access → [`Access::CacheOnly`]; a missing
/// file → [`Access::Skip`]; else [`Access::Local`].
pub fn access_for(path: &str) -> Access {
    if is_network_path(path) {
        return access_from(true, None);
    }
    let w = wide(path);
    // SAFETY: `w` is NUL-terminated and outlives the call; only metadata is read.
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    access_from(false, (attrs != INVALID_FILE_ATTRIBUTES).then_some(attrs))
}

/// Pure part of [`access_for`], for tests.
pub fn access_from(is_network: bool, attributes: Option<u32>) -> Access {
    match attributes {
        _ if is_network => Access::Skip,
        None => Access::Skip,
        Some(a) if a & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 => {
            Access::CacheOnly
        }
        Some(_) => Access::Local,
    }
}

/// UNC path, or a drive letter mapped to a network share.
fn is_network_path(path: &str) -> bool {
    let p = path.replace('/', "\\");
    let upper = p.to_ascii_uppercase();
    if upper.starts_with("\\\\?\\UNC\\") {
        return true;
    }
    let rest = if let Some(r) = p
        .strip_prefix("\\\\?\\")
        .or_else(|| p.strip_prefix("\\\\.\\"))
    {
        r
    } else if p.starts_with("\\\\") {
        return true; // \\server\share
    } else {
        &p
    };
    let b = rest.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        drive_is_remote(b[0].to_ascii_uppercase())
    } else {
        false
    }
}

/// `GetDriveTypeW(X:\) == DRIVE_REMOTE`, cached per letter.
fn drive_is_remote(letter: u8) -> bool {
    static CACHE: Mutex<[Option<bool>; 26]> = Mutex::new([None; 26]);
    let i = (letter - b'A') as usize;
    if let Some(v) = CACHE.lock().map(|c| c[i]).unwrap_or(None) {
        return v;
    }
    let root = wide(&format!("{}:\\", letter as char));
    // SAFETY: `root` is NUL-terminated and outlives the call.
    let remote = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == DRIVE_REMOTE;
    if let Ok(mut c) = CACHE.lock() {
        c[i] = Some(remote);
    }
    remote
}

/// COM STA init for the calling thread (idempotent, thread-local guard).
pub fn init_sta_thread() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: initialising COM on this thread; a thread already in an
            // apartment keeps it (S_FALSE or RPC_E_CHANGED_MODE).
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            d.set(true);
        }
    });
}

/// The Shell image of a file or folder through
/// `IShellItemImageFactory::GetImage`: the same thumbnails Explorer shows
/// (its cache and every installed handler: video frames, HEIC/WebP/RAW
/// codecs, PDF, Office, fonts). Larger results are scaled down to fit `px`
/// on their longest side. `cache_only` asks only Explorer's thumbnail cache.
/// Must be called on a thread with COM initialised as STA
/// (see [`init_sta_thread`]).
pub fn shell_image(path: &str, px: u32, want: Want, cache_only: bool) -> Option<ThumbImage> {
    if px == 0 {
        return None;
    }
    init_sta_thread();
    let mut flags = SIIGBF_BIGGERSIZEOK.0;
    flags |= match want {
        Want::Thumbnail => SIIGBF_THUMBNAILONLY.0,
        Want::Icon => SIIGBF_ICONONLY.0,
        Want::ThumbnailOrIcon => 0,
    };
    if cache_only {
        flags |= SIIGBF_INCACHEONLY.0;
    }
    let w = wide(path);
    let side = px.min(i32::MAX as u32) as i32;
    // SAFETY: `w` outlives the call; the factory is released on drop and the
    // bitmap it returns is ours, deleted right after conversion.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let bmp = factory
            .GetImage(SIZE { cx: side, cy: side }, SIIGBF(flags))
            .ok()?;
        let img = hbitmap_to_rgba(bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        img.map(|i| fit(i, px))
    }
}

/// The Shell icon for a kind of file from the extension alone (no disk
/// access), from the system image list: jumbo (256) for `px > 48`,
/// extra-large (48) for `33..=48`, large (32) otherwise. Jumbo entries that
/// are only a small icon padded into the top-left corner fall back to the
/// extra-large one. Scaled down to fit `px`. Folders when `is_dir`.
pub fn type_icon(ext: &str, is_dir: bool, px: u32) -> Option<ThumbImage> {
    if px == 0 {
        return None;
    }
    init_sta_thread();
    let ext = ext.trim_start_matches('.');
    let name = if is_dir {
        "folder".to_string()
    } else if ext.is_empty() {
        "file".to_string()
    } else {
        format!("file.{ext}")
    };
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let w = wide(&name);
    let mut info = SHFILEINFOW::default();
    // SAFETY: valid string and out-structure; with USEFILEATTRIBUTES the
    // shell does not touch the disk. The returned list handle is the shared
    // system image list and must not be destroyed.
    let r = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            attrs,
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if r == 0 {
        return None;
    }
    let index = info.iIcon;
    let img = if px > 48 {
        match list_icon(SHIL_JUMBO, index) {
            Some(j) if !padded_small(&j) => Some(j),
            _ => list_icon(SHIL_EXTRALARGE, index),
        }
    } else if px > 32 {
        list_icon(SHIL_EXTRALARGE, index)
    } else {
        list_icon(SHIL_LARGE, index)
    };
    img.map(|i| fit(i, px))
}

/// One icon of a system image list.
fn list_icon(list: u32, index: i32) -> Option<ThumbImage> {
    // SAFETY: the image list is reference counted; the icon is ours and is
    // destroyed after conversion.
    unsafe {
        let list: IImageList = SHGetImageList(list as i32).ok()?;
        let icon = list.GetIcon(index, ILD_TRANSPARENT.0).ok()?;
        let img = icon_to_rgba(icon);
        let _ = DestroyIcon(icon);
        img
    }
}

/// A jumbo icon whose visible part fits in the top-left 48x48 (an old icon
/// with no large image, padded by the system).
fn padded_small(img: &ThumbImage) -> bool {
    if img.width <= 48 && img.height <= 48 {
        return false;
    }
    let (mut max_x, mut max_y, mut any) = (0u32, 0u32, false);
    for (i, p) in img.rgba.as_chunks::<4>().0.iter().enumerate() {
        if p[3] != 0 {
            let (x, y) = (i as u32 % img.width, i as u32 / img.width);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            any = true;
        }
    }
    any && max_x < 48 && max_y < 48
}

/// An `HICON` to straight RGBA (icon bitmaps carry straight alpha; icons
/// without alpha take it from the mask). Does not destroy the icon.
unsafe fn icon_to_rgba(icon: HICON) -> Option<ThumbImage> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let mut result = None;
    if !info.hbmColor.is_invalid() {
        if let Some((w, h, mut px)) = dib_bits(info.hbmColor) {
            for p in px.as_chunks_mut::<4>().0.iter_mut() {
                p.swap(0, 2);
            }
            if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                let mask = if info.hbmMask.is_invalid() {
                    None
                } else {
                    dib_bits(info.hbmMask).filter(|m| m.0 == w && m.1 >= h)
                };
                for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let transparent = mask.as_ref().map(|m| m.2[i * 4] != 0).unwrap_or(false);
                    p[3] = if transparent { 0 } else { 255 };
                }
            }
            result = Some(ThumbImage {
                width: w,
                height: h,
                rgba: px,
            });
        }
    }
    if !info.hbmColor.is_invalid() {
        let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
    }
    if !info.hbmMask.is_invalid() {
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
    }
    result
}

/// The pixels of any bitmap as 32bpp BGRA, top-down (alpha as stored).
unsafe fn dib_bits(bmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bm = BITMAP::default();
    let got = GetObjectW(
        HGDIOBJ(bmp.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    );
    if got == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
        return None;
    }
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    let dc = CreateCompatibleDC(HDC::default());
    if dc.is_invalid() {
        return None;
    }
    let lines = GetDIBits(
        dc,
        bmp,
        0,
        h as u32,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut bi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    (lines == h).then_some((w as u32, h as u32, buf))
}

/// Converts an `HBITMAP` of any depth to straight RGBA, top-down, whether
/// the source DIB is bottom-up or top-down. Shell bitmaps carry premultiplied
/// alpha: if every alpha byte is 0 the image is treated as opaque, otherwise
/// it is un-premultiplied. Does NOT delete the bitmap (the caller owns it).
///
/// # Safety
/// `bmp` must be a valid bitmap handle not selected into a device context.
pub unsafe fn hbitmap_to_rgba(bmp: HBITMAP) -> Option<ThumbImage> {
    let (width, height, mut rgba) = dib_bits(bmp)?;
    bgra_premultiplied_to_rgba(&mut rgba);
    Some(ThumbImage {
        width,
        height,
        rgba,
    })
}

/// The pixel part of [`hbitmap_to_rgba`], pure: BGRA with premultiplied
/// alpha (as GDI gives) in place → straight RGBA. All-zero alpha means
/// opaque.
pub fn bgra_premultiplied_to_rgba(px: &mut [u8]) {
    let opaque = px.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in px.as_chunks_mut::<4>().0.iter_mut() {
        p.swap(0, 2);
        if opaque {
            p[3] = 255;
            continue;
        }
        let a = p[3] as u32;
        match a {
            255 => {}
            0 => {
                p[0] = 0;
                p[1] = 0;
                p[2] = 0;
            }
            _ => {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
}

/// Scales an image down (never up) to fit `px` on its longest side,
/// filtering in premultiplied space so transparent edges stay clean.
fn fit(img: ThumbImage, px: u32) -> ThumbImage {
    let long = img.width.max(img.height);
    if long <= px || px == 0 {
        return img;
    }
    let scale = px as f64 / long as f64;
    let nw = ((img.width as f64 * scale).round() as u32).clamp(1, px);
    let nh = ((img.height as f64 * scale).round() as u32).clamp(1, px);
    let mut rgba = img.rgba;
    for p in rgba.as_chunks_mut::<4>().0.iter_mut() {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    let Some(buf) = image::RgbaImage::from_raw(img.width, img.height, rgba) else {
        return ThumbImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
    };
    let mut out =
        image::imageops::resize(&buf, nw, nh, image::imageops::FilterType::Triangle).into_raw();
    for p in out.as_chunks_mut::<4>().0.iter_mut() {
        let a = p[3] as u32;
        if a == 0 {
            p[..3].fill(0);
        } else if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    ThumbImage {
        width: nw,
        height: nh,
        rgba: out,
    }
}

// --------------------------------------------------------------------------------------
// Media properties
// --------------------------------------------------------------------------------------

/// Duration and frame size of a media file, as far as the property system knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// `System.Media.Duration`, in 100 ns units.
    pub duration_100ns: Option<u64>,
    /// Frame or image width in pixels.
    pub width: Option<u32>,
    /// Frame or image height in pixels.
    pub height: Option<u32>,
}

const fn pkey(fmtid: u128, pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(fmtid),
        pid,
    }
}

/// `System.Media.Duration`.
const PKEY_DURATION: PROPERTYKEY = pkey(0x64440490_4c8b_11d1_8b70_080036b11a03, 3);
/// `System.Video.FrameWidth`.
const PKEY_FRAME_WIDTH: PROPERTYKEY = pkey(0x64440491_4c8b_11d1_8b70_080036b11a03, 3);
/// `System.Video.FrameHeight`.
const PKEY_FRAME_HEIGHT: PROPERTYKEY = pkey(0x64440491_4c8b_11d1_8b70_080036b11a03, 4);
/// `System.Image.HorizontalSize`.
const PKEY_IMAGE_WIDTH: PROPERTYKEY = pkey(0x6444048f_4c8b_11d1_8b70_080036b11a03, 3);
/// `System.Image.VerticalSize`.
const PKEY_IMAGE_HEIGHT: PROPERTYKEY = pkey(0x6444048f_4c8b_11d1_8b70_080036b11a03, 4);

/// Duration and frame size from the property system
/// (`SHGetPropertyStoreFromParsingName`; `GPS_DEFAULT` for
/// [`Access::Local`], `GPS_FASTPROPERTIESONLY` for [`Access::CacheOnly`],
/// nothing at all for [`Access::Skip`]). Call on an STA/COM thread.
pub fn media_info(path: &str, access: Access) -> MediaInfo {
    let flags: GETPROPERTYSTOREFLAGS = match access {
        Access::Skip => return MediaInfo::default(),
        Access::Local => GPS_DEFAULT,
        Access::CacheOnly => GPS_FASTPROPERTIESONLY,
    };
    init_sta_thread();
    let w = wide(path);
    // SAFETY: `w` outlives the call; the store and values are released on drop.
    unsafe {
        let Ok(store) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(
            PCWSTR(w.as_ptr()),
            None,
            flags,
        ) else {
            return MediaInfo::default();
        };
        let get = |k: &PROPERTYKEY| -> Option<PROPVARIANT> {
            store.GetValue(k).ok().filter(|v| !v.is_empty())
        };
        let u32_of = |k: &PROPERTYKEY| {
            get(k)
                .and_then(|v| u32::try_from(&v).ok())
                .filter(|n| *n > 0)
        };
        let duration_100ns = get(&PKEY_DURATION).and_then(|v| u64::try_from(&v).ok());
        let width = u32_of(&PKEY_FRAME_WIDTH).or_else(|| u32_of(&PKEY_IMAGE_WIDTH));
        let height = u32_of(&PKEY_FRAME_HEIGHT).or_else(|| u32_of(&PKEY_IMAGE_HEIGHT));
        MediaInfo {
            duration_100ns,
            width,
            height,
        }
    }
}

/// A duration as "0:07", "4:05" or "1:02:03" (rounded to the second).
pub fn fmt_duration(d_100ns: u64) -> String {
    let s = (d_100ns + 5_000_000) / 10_000_000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// --------------------------------------------------------------------------------------
// Demo images
// --------------------------------------------------------------------------------------

/// Tiny deterministic random numbers (splitmix64).
struct Rng(u64);

impl Rng {
    fn new(seed: &str) -> Rng {
        // FNV-1a
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in seed.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Rng(h)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f()
    }
}

/// HSV (h in turns) to RGB 0..1.
fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// A horizon line made of a few sines (y in 0..1 of the height, x in 0..1).
struct Ridge {
    base: f32,
    waves: [(f32, f32, f32); 3], // amplitude, frequency, phase
}

impl Ridge {
    fn new(r: &mut Rng, base: f32, amp: f32) -> Ridge {
        let mut wave = |k: f32| {
            (
                amp * r.range(0.4, 1.0) / k,
                r.range(1.0, 3.0) * k,
                r.range(0.0, 6.3),
            )
        };
        Ridge {
            base,
            waves: [wave(1.0), wave(2.3), wave(5.1)],
        }
    }
    fn at(&self, x: f32) -> f32 {
        self.base
            - self
                .waves
                .iter()
                .map(|(a, f, p)| a * (x * f * std::f32::consts::TAU + p).sin())
                .sum::<f32>()
    }
}

/// Invented thumbnails for demo mode (never touches the disk), deterministic
/// from `seed`. `kind` 0 is a photo-like scene (sky, sun, hills, varied hue),
/// 1 a video frame (a darker cinematic dusk city or sea, with subtle
/// letterbox bars). Size `w` x `h`.
pub fn demo_image(seed: &str, kind: u8, w: u32, h: u32) -> ThumbImage {
    let mut r = Rng::new(seed);
    let (wf, hf) = (w.max(1) as f32, h.max(1) as f32);
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    let video = kind == 1;
    let hue = r.f();
    // Sky colours.
    let (sky_top, sky_low) = if video {
        (
            hsv(hue * 0.3 + 0.6, 0.6, 0.18),
            hsv(r.range(0.02, 0.1), 0.75, r.range(0.55, 0.8)),
        )
    } else {
        (
            hsv(hue * 0.2 + 0.52, r.range(0.4, 0.7), r.range(0.75, 0.95)),
            hsv(hue * 0.2 + 0.55, 0.15, 1.0),
        )
    };
    let sun = (
        r.range(0.15, 0.85),
        r.range(0.15, if video { 0.5 } else { 0.4 }),
        r.range(0.05, 0.11),
    );
    let sun_col = if video {
        [1.0, 0.62, 0.32]
    } else {
        [1.0, 0.97, 0.82]
    };
    let horizon = r.range(0.5, 0.66);
    let sea = video && r.f() < 0.5;
    // Photo: three hill layers in a hue near the seed hue. Video: a skyline
    // or a sea line.
    let ridges: Vec<(Ridge, [f32; 3])> = if video {
        Vec::new()
    } else {
        let g = r.range(0.2, 0.45) + hue * 0.15;
        (0..3)
            .map(|i| {
                let fi = i as f32;
                let ridge = Ridge::new(&mut r, horizon + fi * 0.1, 0.07 - fi * 0.015);
                (ridge, hsv(g + fi * 0.03, 0.55 + fi * 0.1, 0.7 - fi * 0.18))
            })
            .collect()
    };
    // Skyline: building columns (x start, height, window seed).
    let mut buildings = Vec::new();
    if video && !sea {
        let mut x = 0.0f32;
        while x < 1.0 {
            let bw = r.range(0.03, 0.09);
            buildings.push((x, x + bw, r.range(0.08, 0.38), r.next()));
            x += bw;
        }
    }
    let bar = if video { (hf * 0.07).round() as u32 } else { 0 };
    for y in 0..h {
        let fy = y as f32 / hf;
        for x in 0..w {
            let fx = x as f32 / wf;
            let mut c = mix(sky_top, sky_low, fy / horizon);
            // Sun with a soft glow.
            let d = ((fx - sun.0) * wf / hf).hypot(fy - sun.1);
            if d < sun.2 {
                c = sun_col;
            } else {
                c = mix(
                    c,
                    sun_col,
                    0.5 * (1.0 - (d - sun.2) / (sun.2 * 3.0)).max(0.0),
                );
            }
            if video {
                if sea {
                    if fy > horizon {
                        let depth = (fy - horizon) / (1.0 - horizon);
                        let mut s = mix(hsv(hue * 0.3 + 0.55, 0.6, 0.3), [0.02, 0.03, 0.06], depth);
                        // Glitter under the sun.
                        let glint = (1.0 - ((fx - sun.0).abs() * 6.0 / (0.3 + depth))).max(0.0);
                        let ripple =
                            ((fy * 140.0 + (fx * 30.0).sin() * 2.0).sin() * 0.5 + 0.5).powi(4);
                        s = mix(s, sun_col, glint * ripple * 0.7);
                        c = s;
                    }
                } else if let Some(b) = buildings.iter().find(|b| fx >= b.0 && fx < b.1) {
                    let top = horizon + 0.25 - b.2;
                    if fy > top {
                        c = [0.03, 0.03, 0.05];
                        // Lit windows on a grid.
                        let (gx, gy) = (
                            ((fx - b.0) * wf / 4.0) as u64,
                            ((fy - top) * hf / 5.0) as u64,
                        );
                        let cell =
                            b.3 ^ gx.wrapping_mul(0x9e37_79b9) ^ gy.wrapping_mul(0x85eb_ca6b);
                        let lit = cell.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 60 < 4;
                        let in_cell = (fx - b.0) * wf % 4.0 >= 1.5 && (fy - top) * hf % 5.0 >= 2.0;
                        if lit && in_cell {
                            c = [0.95, 0.78, 0.42];
                        }
                    }
                }
                if fy > horizon + 0.25 && !sea {
                    c = mix(
                        [0.04, 0.04, 0.06],
                        [0.01, 0.01, 0.02],
                        (fy - horizon - 0.25) * 4.0,
                    );
                }
            } else {
                for (ridge, col) in &ridges {
                    let top = ridge.at(fx);
                    if fy > top {
                        c = mix(
                            *col,
                            [col[0] * 0.6, col[1] * 0.6, col[2] * 0.6],
                            (fy - top) * 2.5,
                        );
                    }
                }
            }
            if y < bar || y >= h.saturating_sub(bar) {
                c = [0.02, 0.02, 0.02];
            }
            let i = (y as usize * w as usize + x as usize) * 4;
            rgba[i] = (c[0].clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 1] = (c[1].clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 2] = (c[2].clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 3] = 255;
        }
    }
    ThumbImage {
        width: w,
        height: h,
        rgba,
    }
}

// --------------------------------------------------------------------------------------
// Worker pool
// --------------------------------------------------------------------------------------

/// Key of one cached image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    /// Full path of the file or folder.
    pub path: String,
    /// Longest side wanted, in pixels.
    pub px: u32,
    /// What kind of image.
    pub want: Want,
    /// Changes when the file changes (e.g. `mtime ^ size << 32`).
    pub stamp: u64,
}

/// One job for the [`ThumbPool`].
#[derive(Clone, Debug)]
pub struct ThumbRequest {
    /// What to make (and the key the result comes back under).
    pub key: ThumbKey,
    /// Extension without the dot (for the type icon fallback).
    pub ext: String,
    /// The path is a folder.
    pub is_dir: bool,
    /// Demo: the file name is used as the seed, the kind comes from the extension.
    pub demo_kind: Option<u8>,
}

#[derive(Default)]
struct Queue {
    urgent: Option<ThumbRequest>,
    queue: VecDeque<ThumbRequest>,
    in_flight: HashSet<ThumbKey>,
    done: Vec<(ThumbKey, Option<ThumbImage>)>,
    done_keys: HashSet<ThumbKey>,
    stop: bool,
}

impl Queue {
    /// Already being made or made and waiting to be taken.
    fn busy(&self, k: &ThumbKey) -> bool {
        self.in_flight.contains(k) || self.done_keys.contains(k)
    }
}

struct Shared {
    q: Mutex<Queue>,
    cv: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
    demo: bool,
}

/// Bounded pool of worker threads (COM STA, below-normal priority) with a
/// cancellable priority queue.
pub struct ThumbPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThumbPool {
    /// Starts `threads` workers (clamped to 1..=6). In demo mode workers never
    /// touch the disk: requests with `demo_kind` get a [`demo_image`], others
    /// `None`. `wake` is called after results are ready (it requests a repaint).
    pub fn new(threads: usize, demo: bool, wake: Box<dyn Fn() + Send + Sync>) -> ThumbPool {
        let shared = Arc::new(Shared {
            q: Mutex::new(Queue::default()),
            cv: Condvar::new(),
            wake,
            demo,
        });
        let workers = (0..threads.clamp(1, 6))
            .filter_map(|i| {
                let s = shared.clone();
                std::thread::Builder::new()
                    .name(format!("thumbs-{i}"))
                    .spawn(move || worker(s))
                    .ok()
            })
            .collect();
        ThumbPool { shared, workers }
    }

    /// Replaces the queue of ordinary requests with `reqs` (first = most
    /// wanted). Work in flight or finished-but-not-taken is not repeated;
    /// anything no longer listed is dropped; duplicate keys are ignored.
    pub fn set_wanted(&self, reqs: Vec<ThumbRequest>) {
        let Ok(mut q) = self.shared.q.lock() else {
            return;
        };
        let mut seen = HashSet::new();
        let urgent = q.urgent.as_ref().map(|u| u.key.clone());
        let fresh: VecDeque<ThumbRequest> = reqs
            .into_iter()
            .filter(|r| {
                !q.busy(&r.key) && urgent.as_ref() != Some(&r.key) && seen.insert(r.key.clone())
            })
            .collect();
        q.queue = fresh;
        drop(q);
        self.shared.cv.notify_all();
    }

    /// A request served before every ordinary one and not dropped by
    /// [`set_wanted`](Self::set_wanted) (the preview pane). Only the newest
    /// urgent request is kept.
    pub fn urgent(&self, req: ThumbRequest) {
        let Ok(mut q) = self.shared.q.lock() else {
            return;
        };
        if q.busy(&req.key) {
            q.urgent = None;
            return;
        }
        q.queue.retain(|r| r.key != req.key);
        q.urgent = Some(req);
        drop(q);
        self.shared.cv.notify_one();
    }

    /// Finished work since the last call.
    pub fn take_done(&self) -> Vec<(ThumbKey, Option<ThumbImage>)> {
        let Ok(mut q) = self.shared.q.lock() else {
            return Vec::new();
        };
        q.done_keys.clear();
        std::mem::take(&mut q.done)
    }

    /// Queued + in flight.
    pub fn pending(&self) -> usize {
        self.shared
            .q
            .lock()
            .map(|q| q.queue.len() + q.urgent.is_some() as usize + q.in_flight.len())
            .unwrap_or(0)
    }
}

impl Drop for ThumbPool {
    /// Stops the workers: empties the queue, signals them, and joins them
    /// (giving up on a worker stuck in a shell handler after a few seconds).
    fn drop(&mut self) {
        if let Ok(mut q) = self.shared.q.lock() {
            q.stop = true;
            q.queue.clear();
            q.urgent = None;
        }
        self.shared.cv.notify_all();
        let deadline = Instant::now() + Duration::from_secs(3);
        for h in self.workers.drain(..) {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() {
                let _ = h.join();
            }
            // Otherwise detach it: it exits on its own once its call returns.
        }
    }
}

fn worker(s: Arc<Shared>) {
    init_sta_thread();
    // SAFETY: changes only the priority of the current thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    loop {
        let req = {
            let Ok(mut q) = s.q.lock() else { return };
            loop {
                if q.stop {
                    return;
                }
                let next = q.urgent.take().or_else(|| q.queue.pop_front());
                match next {
                    Some(r) if q.busy(&r.key) => continue,
                    Some(r) => {
                        q.in_flight.insert(r.key.clone());
                        break r;
                    }
                    None => match s.cv.wait(q) {
                        Ok(g) => q = g,
                        Err(_) => return,
                    },
                }
            }
        };
        let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&req, s.demo)))
            .unwrap_or(None);
        {
            let Ok(mut q) = s.q.lock() else { return };
            q.in_flight.remove(&req.key);
            if q.stop {
                return;
            }
            q.done_keys.insert(req.key.clone());
            q.done.push((req.key, img));
        }
        (s.wake)();
    }
}

/// Produces the image for one request.
fn make(req: &ThumbRequest, demo: bool) -> Option<ThumbImage> {
    let k = &req.key;
    if demo {
        let kind = req.demo_kind?;
        let name = k.path.rsplit(['\\', '/']).next().unwrap_or(&k.path);
        let (w, h) = if kind == 1 {
            (k.px, k.px * 9 / 16)
        } else {
            (k.px, k.px * 3 / 4)
        };
        return Some(demo_image(name, kind, w.max(1), h.max(1)));
    }
    let icon = || {
        (k.want != Want::Thumbnail)
            .then(|| type_icon(&req.ext, req.is_dir, k.px))
            .flatten()
    };
    match access_for(&k.path) {
        Access::Skip => icon(),
        Access::CacheOnly => shell_image(&k.path, k.px, k.want, true).or_else(icon),
        Access::Local => shell_image(&k.path, k.px, k.want, false).or_else(icon),
    }
}

// --------------------------------------------------------------------------------------
// LRU cache
// --------------------------------------------------------------------------------------

/// Least-recently-used map with a cap on the total of the entries' byte sizes.
pub struct Lru<K: Eq + Hash + Clone, V> {
    map: HashMap<K, (V, usize, u64)>,
    order: BTreeMap<u64, K>,
    tick: u64,
    total: usize,
    cap: usize,
}

impl<K: Eq + Hash + Clone, V> Lru<K, V> {
    /// An empty cache holding at most `cap_bytes` (by the sizes given to `insert`).
    pub fn new(cap_bytes: usize) -> Self {
        Lru {
            map: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            total: 0,
            cap: cap_bytes,
        }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// Inserts (replacing), then evicts least recently used entries until the
    /// total is within the cap (never the one just inserted). Returns the
    /// evicted keys.
    pub fn insert(&mut self, k: K, v: V, bytes: usize) -> Vec<K> {
        let t = self.next_tick();
        if let Some((_, b, old)) = self.map.insert(k.clone(), (v, bytes, t)) {
            self.order.remove(&old);
            self.total -= b;
        }
        self.order.insert(t, k.clone());
        self.total += bytes;
        let mut evicted = Vec::new();
        while self.total > self.cap {
            let Some((&oldest, _)) = self.order.first_key_value() else {
                break;
            };
            if oldest == t {
                break;
            }
            if let Some(key) = self.order.remove(&oldest) {
                if let Some((_, b, _)) = self.map.remove(&key) {
                    self.total -= b;
                }
                evicted.push(key);
            }
        }
        evicted
    }

    /// The value, marked as recently used.
    pub fn get(&mut self, k: &K) -> Option<&V> {
        let t = self.next_tick();
        let e = self.map.get_mut(k)?;
        let old = std::mem::replace(&mut e.2, t);
        if let Some(key) = self.order.remove(&old) {
            self.order.insert(t, key);
        }
        Some(&e.0)
    }

    /// The value, without touching its recency.
    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k).map(|e| &e.0)
    }

    /// Is the key cached?
    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Removes one entry.
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let (v, b, t) = self.map.remove(k)?;
        self.order.remove(&t);
        self.total -= b;
        Some(v)
    }

    /// Removes every entry whose key matches; returns how many.
    pub fn remove_where(&mut self, mut f: impl FnMut(&K) -> bool) -> usize {
        let keys: Vec<K> = self.map.keys().filter(|k| f(k)).cloned().collect();
        for k in &keys {
            self.remove(k);
        }
        keys.len()
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// No entries?
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Total of the entries' byte sizes.
    pub fn bytes(&self) -> usize {
        self.total
    }

    /// Removes everything.
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.total = 0;
    }
}

// --------------------------------------------------------------------------------------
// Tests
// --------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFOHEADER};

    #[test]
    fn lru_evicts_by_recency_and_bytes() {
        let mut l = Lru::new(30);
        assert!(l.insert("a", 1, 10).is_empty());
        assert!(l.insert("b", 2, 10).is_empty());
        assert!(l.insert("c", 3, 10).is_empty());
        assert_eq!(l.bytes(), 30);
        // get refreshes "a": "b" is now the oldest.
        assert_eq!(l.get(&"a"), Some(&1));
        assert_eq!(l.insert("d", 4, 10), vec!["b"]);
        assert!(!l.contains(&"b") && l.contains(&"a"));
        // peek does not refresh: "c" goes next, then "a".
        assert_eq!(l.peek(&"c"), Some(&3));
        assert_eq!(l.insert("e", 5, 20), vec!["c", "a"]);
        assert_eq!(l.len(), 2);
        assert_eq!(l.bytes(), 30);
        // Larger than the cap on its own: kept, everything else goes.
        assert_eq!(l.insert("big", 6, 100), vec!["d", "e"]);
        assert_eq!(l.len(), 1);
        assert_eq!(l.bytes(), 100);
        l.clear();
        assert!(l.is_empty());
        assert_eq!(l.bytes(), 0);
    }

    #[test]
    fn lru_replace_remove_and_remove_where() {
        let mut l = Lru::new(100);
        l.insert(1, "x", 10);
        l.insert(1, "y", 25);
        assert_eq!(l.len(), 1);
        assert_eq!(l.bytes(), 25);
        assert_eq!(l.peek(&1), Some(&"y"));
        for k in 2..6 {
            l.insert(k, "z", 5);
        }
        assert_eq!(l.remove_where(|k| k % 2 == 0), 2);
        assert_eq!(l.len(), 3);
        assert_eq!(l.bytes(), 35);
        assert_eq!(l.remove(&1), Some("y"));
        assert_eq!(l.remove(&1), None);
        assert_eq!(l.bytes(), 10);
        // Order still consistent after removals.
        assert_eq!(l.insert(9, "w", 95), vec![3]);
        assert_eq!(l.len(), 2);
        assert_eq!(l.bytes(), 100);
    }

    #[test]
    fn premultiplied_pixels() {
        // All alpha 0: opaque, only the channel order changes.
        let mut px = vec![1, 2, 3, 0, 10, 20, 30, 0];
        bgra_premultiplied_to_rgba(&mut px);
        assert_eq!(px, vec![3, 2, 1, 255, 30, 20, 10, 255]);
        // Half-transparent red (premultiplied 128 at a=128), opaque blue,
        // and fully transparent with junk colour.
        let mut px = vec![0, 0, 128, 128, 255, 0, 0, 255, 9, 9, 9, 0, 32, 64, 0, 128];
        bgra_premultiplied_to_rgba(&mut px);
        assert_eq!(&px[0..4], &[255, 0, 0, 128]);
        assert_eq!(&px[4..8], &[0, 0, 255, 255]);
        assert_eq!(&px[8..12], &[0, 0, 0, 0]);
        assert_eq!(&px[12..16], &[0, 128, 64, 128]);
    }

    /// A 2x2 DIB section; `fill` gets the bits and the row stride.
    fn dib(bits: u16, top_down: bool, fill: impl FnOnce(&mut [u8], usize)) -> HBITMAP {
        let stride = ((2 * bits as usize / 8) + 3) & !3;
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 2,
                biHeight: if top_down { -2 } else { 2 },
                biPlanes: 1,
                biBitCount: bits,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut p: *mut c_void = std::ptr::null_mut();
        // SAFETY: a fresh DIB section; its bits are `stride * 2` bytes.
        unsafe {
            let bmp = CreateDIBSection(
                HDC::default(),
                &bi,
                DIB_RGB_COLORS,
                &mut p,
                windows::Win32::Foundation::HANDLE::default(),
                0,
            )
            .unwrap();
            fill(
                std::slice::from_raw_parts_mut(p as *mut u8, stride * 2),
                stride,
            );
            bmp
        }
    }

    #[test]
    fn hbitmaps_of_both_orientations() {
        for top_down in [false, true] {
            // Memory row of the top / bottom picture row.
            let (top, bottom) = if top_down { (0, 1) } else { (1, 0) };
            let bmp = dib(32, top_down, |b, s| {
                // Top row: opaque red, then red at half alpha (premultiplied).
                b[top * s..top * s + 8].copy_from_slice(&[0, 0, 255, 255, 0, 0, 128, 128]);
                // Bottom row: opaque blue.
                b[bottom * s..bottom * s + 8].copy_from_slice(&[255, 0, 0, 255, 255, 0, 0, 255]);
            });
            // SAFETY: a valid bitmap we created; deleted afterwards.
            let img = unsafe {
                let img = hbitmap_to_rgba(bmp);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                img.unwrap()
            };
            assert_eq!((img.width, img.height), (2, 2));
            assert_eq!(
                &img.rgba[0..8],
                &[255, 0, 0, 255, 255, 0, 0, 128],
                "top_down={top_down}"
            );
            assert_eq!(
                &img.rgba[8..16],
                &[0, 0, 255, 255, 0, 0, 255, 255],
                "top_down={top_down}"
            );
        }
        // 24 bits: no alpha at all, so opaque.
        let bmp = dib(24, false, |b, s| {
            b[s..s + 6].copy_from_slice(&[0, 0, 255, 0, 255, 0]); // top: red, green
            b[..6].copy_from_slice(&[255, 0, 0, 255, 255, 255]); // bottom: blue, white
        });
        // SAFETY: as above.
        let img = unsafe {
            let img = hbitmap_to_rgba(bmp);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            img.unwrap()
        };
        assert_eq!(
            img.rgba,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]
        );
    }

    #[test]
    fn access_cases() {
        assert_eq!(access_from(true, Some(0x20)), Access::Skip);
        assert_eq!(access_from(false, None), Access::Skip);
        assert_eq!(access_from(false, Some(0x20)), Access::Local);
        assert_eq!(access_from(false, Some(0x10)), Access::Local);
        assert_eq!(access_from(false, Some(0x1000 | 0x20)), Access::CacheOnly);
        assert_eq!(access_from(false, Some(0x40_0000)), Access::CacheOnly);
        assert_eq!(access_from(false, Some(0x4_0000)), Access::CacheOnly);
        // Network paths are recognised without touching them.
        assert_eq!(access_for(r"\\server\share\a.jpg"), Access::Skip);
        assert_eq!(access_for(r"\\?\UNC\server\share\a.jpg"), Access::Skip);
        assert_eq!(access_for("//server/share/a.jpg"), Access::Skip);
        assert!(!is_network_path(r"\\?\C:\x"));
    }

    #[test]
    fn durations() {
        let s = 10_000_000u64;
        assert_eq!(fmt_duration(0), "0:00");
        assert_eq!(fmt_duration(7 * s), "0:07");
        assert_eq!(fmt_duration(245 * s), "4:05");
        assert_eq!(fmt_duration(3723 * s), "1:02:03");
        assert_eq!(fmt_duration(2 * s - 1), "0:02");
    }

    #[test]
    fn demo_images_are_deterministic() {
        let a = demo_image("beach.jpg", 0, 64, 48);
        assert_eq!((a.width, a.height, a.bytes()), (64, 48, 64 * 48 * 4));
        assert_eq!(a, demo_image("beach.jpg", 0, 64, 48));
        assert_ne!(a, demo_image("forest.jpg", 0, 64, 48));
        let v = demo_image("clip.mp4", 1, 64, 36);
        assert_eq!((v.width, v.height), (64, 36));
        // Letterbox bar at the top is near black; the frame is darker than the photo.
        assert!(v.rgba[..4 * 64].chunks(4).all(|p| p[0] < 10 && p[3] == 255));
        let mean =
            |i: &ThumbImage| i.rgba.iter().map(|&b| b as u64).sum::<u64>() / i.rgba.len() as u64;
        assert!(mean(&v) < mean(&a));
        assert!(a.rgba.chunks(4).any(|p| p != &a.rgba[..4]));
    }

    #[test]
    fn fit_scales_down_only() {
        let img = ThumbImage {
            width: 300,
            height: 200,
            rgba: vec![200; 300 * 200 * 4],
        };
        let small = fit(img.clone(), 150);
        assert_eq!((small.width, small.height), (150, 100));
        assert_eq!(small.rgba.len(), 150 * 100 * 4);
        assert_eq!(fit(img.clone(), 400), img);
    }

    /// A scratch folder on D:, removed on drop.
    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new(tag: &str) -> Temp {
            let d = std::path::PathBuf::from(format!(
                r"D:\forge-target\thumbtest-{tag}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Temp(d)
        }
        fn file(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn gradient_png(path: &str) {
        let img = image::RgbImage::from_fn(300, 200, |x, y| {
            image::Rgb([(x * 255 / 299) as u8, (y * 255 / 199) as u8, 128])
        });
        img.save(path).unwrap();
    }

    fn not_uniform(i: &ThumbImage) -> bool {
        i.rgba.chunks(4).any(|p| p != &i.rgba[..4])
    }

    #[test]
    fn shell_images_and_icons() {
        let t = Temp::new("shell");
        let png = t.file("gradient.png");
        gradient_png(&png);
        init_sta_thread();
        assert_eq!(access_for(&png), Access::Local);
        assert_eq!(access_for(&t.file("missing.png")), Access::Skip);

        let th = shell_image(&png, 256, Want::Thumbnail, false).expect("png thumbnail");
        let long = th.width.max(th.height);
        assert!(long > 0 && long <= 256, "{}x{}", th.width, th.height);
        assert_eq!(th.rgba.len(), (th.width * th.height * 4) as usize);
        assert!(not_uniform(&th));
        let small = shell_image(&png, 64, Want::Thumbnail, false).expect("small thumbnail");
        assert!(small.width.max(small.height) <= 64);

        let txt = type_icon("txt", false, 256).expect("txt icon");
        assert!(txt.width.max(txt.height) <= 256 && txt.width > 0);
        assert!(txt.rgba.chunks(4).any(|p| p[3] > 0));
        let dir = type_icon("", true, 48).expect("folder icon");
        assert!(dir.width.max(dir.height) <= 48 && dir.width > 0);
        assert!(type_icon(".txt", false, 16).unwrap().width <= 16);

        let folder = t.0.to_string_lossy().into_owned();
        let fi = shell_image(&folder, 96, Want::ThumbnailOrIcon, false).expect("folder image");
        assert!(fi.width.max(fi.height) <= 96 && fi.width > 0);

        let m = media_info(&png, Access::Local);
        assert_eq!(m.duration_100ns, None);
        if let (Some(w), Some(h)) = (m.width, m.height) {
            assert_eq!((w, h), (300, 200));
        }
        assert_eq!(media_info(&png, Access::Skip), MediaInfo::default());
    }

    #[test]
    fn video_thumbnail_and_duration() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let has_ffmpeg = std::process::Command::new("ffmpeg")
            .arg("-version")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !has_ffmpeg {
            println!("SKIPPED video case: ffmpeg not on PATH");
            return;
        }
        let t = Temp::new("video");
        let mp4 = t.file("out.mp4");
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=25",
            ])
            .args(["-t", "2", "-pix_fmt", "yuv420p", &mp4])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok || !std::path::Path::new(&mp4).exists() {
            println!("SKIPPED video case: ffmpeg could not make the test clip");
            return;
        }
        init_sta_thread();
        match shell_image(&mp4, 256, Want::Thumbnail, false) {
            Some(i) => {
                assert!(i.width.max(i.height) <= 256 && i.width > 0);
                assert!(not_uniform(&i));
                println!("video thumbnail: {}x{}", i.width, i.height);
            }
            None => {
                println!("SKIPPED video thumbnail: Windows gave no thumbnail for MP4 (no handler?)")
            }
        }
        let m = media_info(&mp4, Access::Local);
        println!("video media info: {m:?}");
        if let Some(d) = m.duration_100ns {
            assert!((15_000_000..=25_000_000).contains(&d), "duration {d}");
            assert_eq!(fmt_duration(d), "0:02");
        }
        if let (Some(w), Some(h)) = (m.width, m.height) {
            assert_eq!((w, h), (320, 240));
        }
    }

    fn req(path: &str, px: u32, want: Want, demo_kind: Option<u8>) -> ThumbRequest {
        ThumbRequest {
            key: ThumbKey {
                path: path.into(),
                px,
                want,
                stamp: 1,
            },
            ext: path.rsplit('.').next().unwrap_or("").into(),
            is_dir: false,
            demo_kind,
        }
    }

    fn wait_done(pool: &ThumbPool, n: usize) -> Vec<(ThumbKey, Option<ThumbImage>)> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut all = Vec::new();
        while all.len() < n && Instant::now() < deadline {
            all.extend(pool.take_done());
            std::thread::sleep(Duration::from_millis(10));
        }
        all
    }

    #[test]
    fn pool_makes_real_thumbnails() {
        let t = Temp::new("pool");
        let png = t.file("gradient.png");
        gradient_png(&png);
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w2 = woken.clone();
        let pool = ThumbPool::new(
            2,
            false,
            Box::new(move || {
                w2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
        );
        let missing = t.file("missing.txt");
        pool.set_wanted(vec![
            req(&png, 128, Want::Thumbnail, None),
            req(&png, 128, Want::Thumbnail, None), // duplicate, ignored
            req(&missing, 32, Want::ThumbnailOrIcon, None),
        ]);
        let done = wait_done(&pool, 2);
        assert_eq!(done.len(), 2);
        let png_img = done
            .iter()
            .find(|d| d.0.path == png)
            .unwrap()
            .1
            .as_ref()
            .unwrap();
        assert!(png_img.width.max(png_img.height) <= 128);
        // A missing file is skipped but still gets its type icon.
        assert!(done
            .iter()
            .find(|d| d.0.path == missing)
            .unwrap()
            .1
            .is_some());
        // The wake-up and the bookkeeping follow the result by a moment.
        let deadline = Instant::now() + Duration::from_secs(5);
        while (woken.load(std::sync::atomic::Ordering::SeqCst) < 2 || pool.pending() != 0)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(woken.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        assert_eq!(pool.pending(), 0);
        drop(pool);
    }

    #[test]
    fn pool_demo_and_cancellation() {
        let pool = ThumbPool::new(1, true, Box::new(|| {}));
        // Paths that do not exist: demo mode must never look at them.
        let many: Vec<_> = (0..2000)
            .map(|i| {
                req(
                    &format!(r"Z:\nowhere\photo{i}.jpg"),
                    256,
                    Want::Thumbnail,
                    Some(0),
                )
            })
            .collect();
        pool.set_wanted(many);
        let before = pool.pending();
        pool.set_wanted(vec![
            req(r"Z:\nowhere\clip.mp4", 64, Want::Thumbnail, Some(1)),
            req(r"Z:\nowhere\notes.txt", 64, Want::Thumbnail, None),
        ]);
        let after = pool.pending();
        assert!(
            after < before && after <= 4,
            "before {before}, after {after}"
        );
        pool.urgent(req(r"Z:\nowhere\preview.jpg", 32, Want::Thumbnail, Some(0)));
        let mut got = HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !(got.contains_key(r"Z:\nowhere\clip.mp4")
            && got.contains_key(r"Z:\nowhere\notes.txt")
            && got.contains_key(r"Z:\nowhere\preview.jpg"))
            && Instant::now() < deadline
        {
            for (k, v) in pool.take_done() {
                got.insert(k.path, v);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let clip = got[r"Z:\nowhere\clip.mp4"].as_ref().unwrap();
        assert_eq!((clip.width, clip.height), (64, 36));
        assert_eq!(clip, &demo_image("clip.mp4", 1, 64, 36));
        assert!(got[r"Z:\nowhere\notes.txt"].is_none());
        assert_eq!(got[r"Z:\nowhere\preview.jpg"].as_ref().unwrap().width, 32);
    }
}
