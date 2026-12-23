//! The preview pane: facts about the focused result and a look inside:
//! pictures the program decodes itself at full quality, the Windows
//! thumbnail (the same as File Explorer's: video frames, PDF, Office, HEIC,
//! RAW… whatever handlers are installed) for everything else, text files,
//! and the length and frame size of videos. Files are read on one
//! background thread that always works on the newest selection; in demo
//! mode nothing is read at all and invented content is shown instead.

use super::app::{App, Msg};
use super::icons;
use super::theme::{pal, regular, Icon};
use super::widgets;
use crate::engine::Row;
use crate::util;
use eframe::egui::{
    self, vec2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Rect, RichText, Sense,
    Stroke, TextureHandle, Ui,
};
use std::sync::mpsc::Sender;

const MAX_IMAGE_BYTES: u64 = 40 << 20;
const MAX_TEXT_BYTES: usize = 64 << 10;
const MAX_SIDE: u32 = 1024;
/// Size the Windows thumbnail is asked for, in pixels.
const THUMB_PX: u32 = 768;

/// What a background load produced.
pub struct Loaded {
    path: String,
    content: Content,
}

enum Content {
    Image {
        size: [usize; 2],
        rgba: Vec<u8>,
        /// Size of the picture itself (0 x 0 when not known, e.g. the
        /// thumbnail of a document).
        original: (u32, u32),
        /// Extra facts: ("Length", "1:02:03"), ("Frame size", "1920 × 1080").
        facts: Vec<(String, String)>,
    },
    Text {
        text: String,
        truncated: bool,
    },
    Nothing(String),
}

#[derive(Default)]
pub struct Preview {
    /// The path the pane currently shows (or is loading).
    path: String,
    loading: bool,
    texture: Option<(TextureHandle, (u32, u32))>,
    facts: Vec<(String, String)>,
    text: Option<(String, bool)>,
    note: String,
    worker: Option<Worker>,
}

/// What the background thread is asked to load.
struct Job {
    path: String,
    ext: String,
    size: u64,
    thumbnails: bool,
}

/// The one preview thread: it takes the newest job only, so holding an
/// arrow key never piles up work.
struct Worker {
    slot: std::sync::Arc<(std::sync::Mutex<Option<Job>>, std::sync::Condvar)>,
}

impl Worker {
    fn start(tx: Sender<Msg>, ctx: egui::Context) -> Option<Worker> {
        let slot: std::sync::Arc<(std::sync::Mutex<Option<Job>>, std::sync::Condvar)> =
            Default::default();
        let s = slot.clone();
        std::thread::Builder::new()
            .name("findforge-preview".into())
            .spawn(move || {
                crate::thumbs::init_sta_thread();
                loop {
                    let job = {
                        let (m, cv) = &*s;
                        let mut g = m.lock().unwrap();
                        loop {
                            if let Some(j) = g.take() {
                                break j;
                            }
                            g = cv.wait(g).unwrap();
                        }
                    };
                    if job.path.is_empty() {
                        return; // asked to stop
                    }
                    let content = load(&job.path, &job.ext, job.size, job.thumbnails);
                    if tx
                        .send(Msg::Preview(Loaded {
                            path: job.path,
                            content,
                        }))
                        .is_err()
                    {
                        return;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Worker { slot })
    }

    fn ask(&self, job: Job) {
        let (m, cv) = &*self.slot;
        *m.lock().unwrap() = Some(job);
        cv.notify_one();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.ask(Job {
            path: String::new(),
            ext: String::new(),
            size: 0,
            thumbnails: false,
        });
    }
}

/// Videos get their length and frame size from Windows.
fn is_video_ext(ext: &str) -> bool {
    icons::kind_of(ext, false) == icons::Kind::Video
}

/// Length and frame size (videos) or dimensions (pictures) as facts.
fn media_facts(info: &crate::thumbs::MediaInfo, video: bool) -> Vec<(String, String)> {
    let mut facts = Vec::new();
    if let Some(d) = info.duration_100ns.filter(|d| *d > 0) {
        facts.push(("Length".to_string(), crate::thumbs::fmt_duration(d)));
    }
    if let (Some(w), Some(h)) = (info.width, info.height) {
        if w > 0 && h > 0 {
            let label = if video { "Frame size" } else { "Dimensions" };
            facts.push((label.to_string(), format!("{w} × {h}")));
        }
    }
    facts
}

/// Decodes a picture at full quality, turned the way its EXIF says.
fn decode(path: &str) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    let mut dec = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = dec.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(dec).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img)
}

/// The Windows thumbnail of any file, with the facts the property system
/// knows. Network paths are left alone; cloud placeholders only show what
/// is already in Explorer's cache (nothing is downloaded).
fn shell_preview(path: &str, ext: &str) -> Option<Content> {
    use crate::thumbs::{access_for, media_info, shell_image, Access, Want};
    let access = access_for(path);
    if access == Access::Skip {
        return None;
    }
    let img = shell_image(path, THUMB_PX, Want::Thumbnail, access == Access::CacheOnly)?;
    let video = is_video_ext(ext);
    let info = media_info(path, access);
    let original = match (info.width, info.height) {
        (Some(w), Some(h)) if !video => (w, h),
        _ => (0, 0),
    };
    let mut facts = media_facts(&info, video);
    if original != (0, 0) {
        facts.retain(|f| f.0 != "Dimensions");
    }
    Some(Content::Image {
        size: [img.width as usize, img.height as usize],
        rgba: img.rgba,
        original,
        facts,
    })
}

pub fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "jpe" | "jfif" | "bmp" | "gif" | "ico"
    )
}

pub fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "log"
            | "csv"
            | "json"
            | "xml"
            | "ini"
            | "cfg"
            | "conf"
            | "toml"
            | "yaml"
            | "yml"
            | "rs"
            | "py"
            | "js"
            | "ts"
            | "tsx"
            | "css"
            | "html"
            | "htm"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "java"
            | "bat"
            | "cmd"
            | "ps1"
            | "sh"
            | "sql"
            | "gitignore"
            | "srt"
            | "tex"
            | "lua"
            | "go"
            | "php"
            | "rb"
            | "kt"
            | "swift"
    )
}

fn load(path: &str, ext: &str, size: u64, thumbnails: bool) -> Content {
    let access = crate::thumbs::access_for(path);
    if access == crate::thumbs::Access::CacheOnly && (is_image_ext(ext) || is_text_ext(ext)) {
        // Kept online only (OneDrive): opening it would download it.
        return thumbnails
            .then(|| shell_preview(path, ext))
            .flatten()
            .unwrap_or_else(|| {
                Content::Nothing("This file is kept online. Open it to download it.".into())
            });
    }
    if is_image_ext(ext) {
        let decoded = if size > MAX_IMAGE_BYTES {
            None
        } else {
            decode(path)
        };
        return match decoded {
            Some(img) => {
                let original = (img.width(), img.height());
                let img = if img.width() > MAX_SIDE || img.height() > MAX_SIDE {
                    img.thumbnail(MAX_SIDE, MAX_SIDE)
                } else {
                    img
                };
                let rgba = img.into_rgba8();
                Content::Image {
                    size: [rgba.width() as usize, rgba.height() as usize],
                    rgba: rgba.into_raw(),
                    original,
                    facts: Vec::new(),
                }
            }
            // Too large, or a kind the decoder does not know: Windows may.
            None => thumbnails
                .then(|| shell_preview(path, ext))
                .flatten()
                .unwrap_or_else(|| {
                    Content::Nothing(if size > MAX_IMAGE_BYTES {
                        "This picture is too large to preview.".into()
                    } else {
                        "This picture could not be read.".into()
                    })
                }),
        };
    }
    if is_text_ext(ext) {
        use std::io::Read;
        let mut buf = vec![0u8; MAX_TEXT_BYTES + 1];
        let read = std::fs::File::open(path).and_then(|mut f| {
            let mut n = 0;
            loop {
                let got = f.read(&mut buf[n..])?;
                if got == 0 {
                    break;
                }
                n += got;
                if n == buf.len() {
                    break;
                }
            }
            Ok(n)
        });
        return match read {
            Ok(n) => {
                let truncated = n > MAX_TEXT_BYTES;
                let bytes = &buf[..n.min(MAX_TEXT_BYTES)];
                if bytes.contains(&0) {
                    Content::Nothing("This file does not contain plain text.".into())
                } else {
                    Content::Text {
                        text: String::from_utf8_lossy(bytes).replace('\r', ""),
                        truncated,
                    }
                }
            }
            Err(_) => Content::Nothing("This file could not be read.".into()),
        };
    }
    if thumbnails {
        if let Some(c) = shell_preview(path, ext) {
            return c;
        }
    }
    if is_video_ext(ext) || icons::kind_of(ext, false) == icons::Kind::Picture {
        // No picture, but the facts may still be known.
        if access != crate::thumbs::Access::Skip {
            let facts = media_facts(&crate::thumbs::media_info(path, access), is_video_ext(ext));
            if !facts.is_empty() {
                return Content::Image {
                    size: [0, 0],
                    rgba: Vec::new(),
                    original: (0, 0),
                    facts,
                };
            }
        }
    }
    Content::Nothing(String::new())
}

/// An invented picture for the demo: a sky, a sun and two rows of hills.
fn demo_picture(seed: u32) -> Content {
    let (w, h) = (640usize, 400usize);
    let mut rgba = vec![0u8; w * h * 4];
    let hue = (seed % 5) as f32;
    let sun = (
        120.0 + (seed % 7) as f32 * 60.0,
        90.0 + (seed % 3) as f32 * 30.0,
    );
    for y in 0..h {
        for x in 0..w {
            let t = y as f32 / h as f32;
            // Sky gradient.
            let mut c = [
                70.0 + 150.0 * t + hue * 6.0,
                130.0 + 80.0 * t,
                210.0 - 40.0 * t - hue * 8.0,
            ];
            let d = ((x as f32 - sun.0).powi(2) + (y as f32 - sun.1).powi(2)).sqrt();
            if d < 34.0 {
                c = [255.0, 236.0, 170.0];
            } else if d < 90.0 {
                let g = 1.0 - (d - 34.0) / 56.0;
                c = [c[0] + 90.0 * g, c[1] + 60.0 * g, c[2] + 10.0 * g];
            }
            let xf = x as f32 / w as f32;
            let far = 0.62 + 0.07 * (xf * 7.0 + hue).sin() + 0.03 * (xf * 19.0).sin();
            let near = 0.78 + 0.06 * (xf * 4.0 + 1.7 + hue).sin() + 0.02 * (xf * 23.0).cos();
            if t > near {
                c = [34.0, 92.0 - 20.0 * (t - near), 70.0];
            } else if t > far {
                c = [62.0, 120.0, 128.0];
            }
            let i = (y * w + x) * 4;
            rgba[i] = c[0].clamp(0.0, 255.0) as u8;
            rgba[i + 1] = c[1].clamp(0.0, 255.0) as u8;
            rgba[i + 2] = c[2].clamp(0.0, 255.0) as u8;
            rgba[i + 3] = 255;
        }
    }
    Content::Image {
        size: [w, h],
        rgba,
        original: (4032, 2520),
        facts: Vec::new(),
    }
}

/// An invented video frame for the demo, with an invented length.
fn demo_video(name: &str, size: u64) -> Content {
    let img = crate::thumbs::demo_image(name, 1, 640, 360);
    let secs = 60 + (size / 1_000_000) % 5400;
    Content::Image {
        size: [img.width as usize, img.height as usize],
        rgba: img.rgba,
        original: (0, 0),
        facts: vec![
            (
                "Length".into(),
                crate::thumbs::fmt_duration(secs * 10_000_000),
            ),
            ("Frame size".into(), "1920 × 1080".into()),
        ],
    }
}

fn demo_text(name: &str) -> Content {
    let title = name.rsplit_once('.').map(|(n, _)| n).unwrap_or(name);
    let text = format!(
        "{title}\n{}\n\nSummary\n  Revenue grew in every region, led by\n  the northern stores. Costs stayed\n  within the plan.\n\nNext steps\n  1. Review the figures.\n  2. Publish the summary.\n  3. Archive last year's drafts.\n\nNotes\n  Invented sample text for the demo.\n  Nothing was read from a disk.\n",
        "=".repeat(title.chars().count().min(40))
    );
    Content::Text {
        text,
        truncated: false,
    }
}

impl Preview {
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Makes the pane show `row` (starts loading if it is a different file).
    pub fn show(
        &mut self,
        row: &Row,
        demo: bool,
        thumbnails: bool,
        tx: &Sender<Msg>,
        ctx: &egui::Context,
    ) {
        let path = row.full_path();
        if path == self.path {
            return;
        }
        self.path = path.clone();
        self.texture = None;
        self.facts.clear();
        self.text = None;
        self.note.clear();
        self.loading = false;
        if row.is_dir {
            return;
        }
        let ext = row.ext.clone();
        if demo {
            // Invented content, made right here: nothing touches the disk.
            let content =
                if is_image_ext(&ext) || icons::kind_of(&ext, false) == icons::Kind::Picture {
                    demo_picture(row.name.len() as u32 + row.size as u32 % 97)
                } else if is_video_ext(&ext) && thumbnails {
                    demo_video(&row.name, row.size)
                } else if is_text_ext(&ext) {
                    demo_text(&row.name)
                } else {
                    Content::Nothing(String::new())
                };
            self.loaded(ctx, Loaded { path, content });
            return;
        }
        let media = matches!(
            icons::kind_of(&ext, false),
            icons::Kind::Picture | icons::Kind::Video
        );
        if !thumbnails && !is_image_ext(&ext) && !is_text_ext(&ext) && !media {
            return;
        }
        if self.worker.is_none() {
            self.worker = Worker::start(tx.clone(), ctx.clone());
        }
        if let Some(w) = &self.worker {
            self.loading = true;
            w.ask(Job {
                path,
                ext,
                size: row.size,
                thumbnails,
            });
        }
    }

    pub fn clear(&mut self) {
        let worker = self.worker.take();
        *self = Preview::default();
        self.worker = worker;
    }

    /// Shows the file again from scratch next time (it changed on disk,
    /// or the thumbnail setting changed).
    pub fn forget(&mut self) {
        self.path.clear();
    }

    /// Like [`Preview::forget`], when `path` is the file shown.
    pub fn forget_path(&mut self, path: &str) {
        if self.path.eq_ignore_ascii_case(path) {
            self.path.clear();
        }
    }

    /// Takes what the background thread produced (ignored if the pane has
    /// moved on to another file meanwhile).
    pub fn loaded(&mut self, ctx: &egui::Context, l: Loaded) {
        if l.path != self.path {
            return;
        }
        self.loading = false;
        match l.content {
            Content::Image {
                size,
                rgba,
                original,
                facts,
            } => {
                if size[0] > 0 && size[1] > 0 && rgba.len() == size[0] * size[1] * 4 {
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                    let tex = ctx.load_texture("preview", image, egui::TextureOptions::LINEAR);
                    self.texture = Some((tex, original));
                }
                self.facts = facts;
            }
            Content::Text { text, truncated } => self.text = Some((text, truncated)),
            Content::Nothing(note) => self.note = note,
        }
    }
}

/// Most matches marked in one preview (a file full of them stays quick).
const MARK_LIMIT: usize = 400;

/// The preview text with every occurrence of `terms` in the `mark` colour
/// (letter case is ignored).
fn marked_text(
    text: &str,
    terms: &[String],
    font: FontId,
    color: Color32,
    mark: Color32,
) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let plain = TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    let hot = TextFormat {
        font_id: font,
        color: mark,
        underline: Stroke::new(1.0_f32, mark),
        ..Default::default()
    };
    // Lower-casing can change byte lengths, so match per character.
    let hay: Vec<(usize, char)> = text
        .char_indices()
        .map(|(i, c)| (i, c.to_lowercase().next().unwrap_or(c)))
        .collect();
    let needles: Vec<Vec<char>> = terms
        .iter()
        .map(|t| {
            t.chars()
                .map(|c| c.to_lowercase().next().unwrap_or(c))
                .collect::<Vec<char>>()
        })
        .filter(|n| !n.is_empty())
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < hay.len() && !needles.is_empty() && ranges.len() < MARK_LIMIT {
        let found = needles.iter().find(|n| {
            hay.len() - i >= n.len()
                && hay[i..i + n.len()]
                    .iter()
                    .map(|h| h.1)
                    .eq(n.iter().copied())
        });
        match found {
            Some(n) => {
                let end = hay.get(i + n.len()).map(|h| h.0).unwrap_or(text.len());
                ranges.push((hay[i].0, end));
                i += n.len();
            }
            None => i += 1,
        }
    }
    let mut job = LayoutJob::default();
    let mut at = 0;
    for (a, b) in ranges {
        if a > at {
            job.append(&text[at..a], 0.0, plain.clone());
        }
        job.append(&text[a..b], 0.0, hot.clone());
        at = b;
    }
    if at < text.len() {
        job.append(&text[at..], 0.0, plain);
    }
    job
}

impl App {
    /// The focused result, if any.
    pub(super) fn focused_row(&mut self) -> Option<Row> {
        let idx = self.cursor?;
        let hit = *self.results.as_ref()?.hits.get(idx)?;
        self.engine.rows(&[hit]).pop().filter(|r| r.exists)
    }

    pub(super) fn preview_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let Some(row) = self.focused_row() else {
            self.preview.clear();
            widgets::empty_state(
                ui,
                Icon::PREVIEW,
                p.muted,
                "Nothing selected",
                "Select a result to see its details and a preview here.",
            );
            return;
        };
        let ctx = ui.ctx().clone();
        self.preview.show(
            &row,
            self.demo,
            self.settings.show_thumbnails,
            &self.tx,
            &ctx,
        );
        let content_terms = self
            .results
            .as_ref()
            .and_then(|r| r.query.as_ref())
            .map(|q| q.content_terms())
            .unwrap_or_default();
        let path = row.full_path();

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
            match self
                .icons
                .get(&row.ext, row.is_dir, (!self.demo).then_some(path.as_str()))
            {
                Some(tex) => {
                    ui.painter().image(
                        tex.id(),
                        rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => icons::paint_glyph(ui, rect, &row.ext, row.is_dir),
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                super::bidi::label(ui, &row.name, 15.5, true, p.text);
                ui.label(
                    RichText::new(self.type_name(&row.ext, row.is_dir))
                        .size(12.5)
                        .color(p.muted),
                );
            });
        });
        ui.add_space(6.0);

        // The preview itself.
        let avail = ui.available_width();
        if let Some((tex, original)) = &self.preview.texture {
            let size = tex.size_vec2();
            let scale = (avail / size.x).min(300.0 / size.y).min(1.0);
            let shown = size * scale;
            Frame::new()
                .fill(p.bg)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(avail - 12.0);
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui
                            .allocate_exact_size(shown - vec2(12.0, 12.0) * scale, Sense::hover());
                        ui.painter().image(
                            tex.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    });
                });
            if original.0 > 0 && original.1 > 0 {
                ui.label(
                    RichText::new(format!("{} × {} pixels", original.0, original.1))
                        .size(12.0)
                        .color(p.faint),
                );
            }
        } else if let Some((text, truncated)) = &self.preview.text {
            Frame::new()
                .fill(p.bg)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(avail - 20.0);
                    egui::ScrollArea::vertical()
                        .id_salt("preview-text")
                        .max_height(270.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            // Text that `content:` looked for is marked.
                            let job = marked_text(
                                text,
                                &content_terms,
                                FontId::new(12.5, FontFamily::Monospace),
                                p.text,
                                p.accent,
                            );
                            ui.add(egui::Label::new(job).wrap());
                        });
                });
            if *truncated {
                ui.label(
                    RichText::new("Only the beginning of the file is shown.")
                        .size(12.0)
                        .color(p.faint),
                );
            }
        } else if self.preview.loading {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(p.accent));
                ui.label(RichText::new("Loading the preview…").color(p.muted));
            });
        } else if !self.preview.note.is_empty() {
            ui.label(RichText::new(&self.preview.note).color(p.muted));
        }
        ui.add_space(8.0);
        widgets::divider(ui);
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("preview-facts")
            .show(ui, |ui| {
                if !row.is_dir {
                    widgets::field(
                        ui,
                        "Size",
                        &format!(
                            "{} ({} bytes)",
                            util::fmt_size(row.size),
                            util::fmt_count(row.size)
                        ),
                    );
                }
                widgets::field(
                    ui,
                    "Date modified",
                    &util::fmt_time(row.mtime, self.utc_offset),
                );
                widgets::field(
                    ui,
                    "Date created",
                    &util::fmt_time(row.ctime, self.utc_offset),
                );
                for (label, value) in &self.preview.facts {
                    widgets::field(ui, label, value);
                }
                widgets::field(ui, "Folder", &row.dir);
                let mut attrs = Vec::new();
                use crate::index::flags;
                if row.flags & flags::HIDDEN != 0 {
                    attrs.push("Hidden");
                }
                if row.flags & flags::SYSTEM != 0 {
                    attrs.push("System");
                }
                if row.flags & flags::READONLY != 0 {
                    attrs.push("Read-only");
                }
                if row.flags & flags::REPARSE != 0 {
                    attrs.push("Link");
                }
                if !attrs.is_empty() {
                    widgets::field(ui, "Attributes", &attrs.join(", "));
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::ghost_button(ui, &Icon::OPEN.with("Open")).clicked() {
                        self.open_selected();
                    }
                    if widgets::ghost_button(ui, &Icon::FOLDER_OPEN.with("Show in folder"))
                        .clicked()
                    {
                        self.reveal_selected();
                    }
                    if widgets::ghost_button(ui, &Icon::COPY.with("Copy path")).clicked() {
                        self.copy_paths();
                    }
                });
            });
        let _ = regular(1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searched_text_is_marked_in_the_preview() {
        let font = FontId::new(12.5, FontFamily::Monospace);
        let text = "Total due: 40\nTOTAL paid: 10\nڕاپۆرتی ساڵانە";
        let job = marked_text(
            text,
            &["total".to_string(), "ساڵانە".to_string()],
            font.clone(),
            Color32::WHITE,
            Color32::RED,
        );
        assert_eq!(job.text, text);
        let marked: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == Color32::RED)
            .map(|s| &text[s.byte_range.clone()])
            .collect();
        assert_eq!(marked, ["Total", "TOTAL", "ساڵانە"]);
        // Nothing to mark: one plain section.
        let job = marked_text(text, &[], font.clone(), Color32::WHITE, Color32::RED);
        assert_eq!(job.sections.len(), 1);
        let job = marked_text("", &["x".to_string()], font, Color32::WHITE, Color32::RED);
        assert!(job.sections.is_empty());
    }

    #[test]
    fn previewable_kinds() {
        assert!(is_image_ext("png") && is_image_ext("jpg") && !is_image_ext("cr3"));
        assert!(is_text_ext("txt") && is_text_ext("rs") && !is_text_ext("pdf"));
    }

    #[test]
    fn loads_text_and_refuses_binary_from_a_temp_folder() {
        let dir =
            std::env::temp_dir().join(format!("findforge-preview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("a.txt");
        std::fs::write(&text, "line one\r\nline two\r\n").unwrap();
        match load(&text.to_string_lossy(), "txt", 20, false) {
            Content::Text { text, truncated } => {
                assert_eq!(text, "line one\nline two\n");
                assert!(!truncated);
            }
            _ => panic!("expected text"),
        }
        let big = dir.join("big.log");
        std::fs::write(&big, vec![b'a'; MAX_TEXT_BYTES + 500]).unwrap();
        match load(&big.to_string_lossy(), "log", 0, false) {
            Content::Text { text, truncated } => {
                assert_eq!(text.len(), MAX_TEXT_BYTES);
                assert!(truncated);
            }
            _ => panic!("expected text"),
        }
        let bin = dir.join("b.txt");
        std::fs::write(&bin, [1u8, 0, 2, 0]).unwrap();
        assert!(
            matches!(load(&bin.to_string_lossy(), "txt", 4, false), Content::Nothing(n) if !n.is_empty())
        );
        // Marked as kept online: never opened by the preview.
        let online = dir.join("online.txt");
        std::fs::write(&online, "secret").unwrap();
        let wide: Vec<u16> = online.to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated path of this test's own file.
        unsafe {
            windows::Win32::Storage::FileSystem::SetFileAttributesW(
                windows::core::PCWSTR(wide.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_OFFLINE,
            )
            .unwrap();
        }
        assert!(
            matches!(load(&online.to_string_lossy(), "txt", 6, false), Content::Nothing(n) if n.contains("online"))
        );
        // A tiny PNG made on the spot.
        let png = dir.join("p.png");
        image::save_buffer(
            &png,
            &[255u8, 0, 0, 255, 0, 255, 0, 255],
            2,
            1,
            image::ColorType::Rgba8,
        )
        .unwrap();
        match load(&png.to_string_lossy(), "png", 100, false) {
            Content::Image {
                size,
                rgba,
                original,
                ..
            } => {
                assert_eq!(size, [2, 1]);
                assert_eq!(original, (2, 1));
                assert_eq!(rgba.len(), 8);
            }
            _ => panic!("expected an image"),
        }
        assert!(matches!(
            load(&png.to_string_lossy(), "png", MAX_IMAGE_BYTES + 1, false),
            Content::Nothing(_)
        ));
        assert!(matches!(
            load(&dir.join("missing.txt").to_string_lossy(), "txt", 1, false),
            Content::Nothing(_)
        ));
        assert!(
            matches!(load(&text.to_string_lossy(), "zip", 1, false), Content::Nothing(n) if n.is_empty())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn demo_content_is_made_up_without_a_disk() {
        assert!(matches!(
            demo_picture(3),
            Content::Image {
                size: [640, 400],
                ..
            }
        ));
        match demo_text("Report notes.txt") {
            Content::Text { text, .. } => assert!(text.starts_with("Report notes\n")),
            _ => panic!(),
        }
    }
}
