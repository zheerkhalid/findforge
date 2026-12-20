//! The tooltip of a result: its name, its full path (wrapped, cut in the
//! middle only when it is extremely long) and its size and date.
//!
//! The text is only ever drawn: it is not logged, copied or sent anywhere.

use crate::engine::Row;
use crate::util;
use eframe::egui::{self, RichText, Ui};

/// Characters per path line before it wraps (about 420 points at 12.5 pt).
pub const LINE_CHARS: usize = 64;
/// Longer paths than this (in characters) are cut in the middle.
pub const EXTREME_CHARS: usize = 640;

/// What a result's tooltip says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathTip {
    /// The name, on the first line.
    pub name: String,
    /// The full path, wrapped into lines.
    pub path_lines: Vec<String>,
    /// `12.4 MB · Modified 2026-05-01 14:22`, `Folder · …`, when known.
    pub details: Option<String>,
}

/// Builds the tooltip text of a result.
pub fn build(row: &Row, utc_offset_secs: i32) -> PathTip {
    let path = row.full_path();
    let path_lines = wrap_path(&middle_ellipsis(&path, EXTREME_CHARS), LINE_CHARS);
    let details = if !row.exists {
        Some("No longer exists".to_string())
    } else {
        let what = if row.is_dir {
            "Folder".to_string()
        } else {
            util::fmt_size(row.size)
        };
        let when = util::fmt_time(row.mtime, utc_offset_secs);
        Some(if when.is_empty() {
            what
        } else {
            format!("{what}  ·  Modified {when}")
        })
    };
    PathTip {
        name: row.name.clone(),
        path_lines,
        details,
    }
}

/// Cuts `s` in the middle when it has more than `max` characters, keeping
/// more of the end (where the name is) than of the start.
pub fn middle_ellipsis(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max || max < 8 {
        return s.to_string();
    }
    let keep = max - 1;
    let head = keep * 2 / 5;
    let tail = keep - head;
    let start: String = s.chars().take(head).collect();
    let end: String = s.chars().skip(n - tail).collect();
    format!("{start}…{end}")
}

/// Splits a path into lines of at most `width` characters, breaking after
/// backslashes where it can and inside a folder name only when that name
/// alone is longer than a line.
pub fn wrap_path(path: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    // Pieces that end with a backslash (the last one may not).
    let mut pieces: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in path.chars() {
        cur.push(c);
        if c == '\\' {
            pieces.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut line_len = 0;
    for piece in pieces {
        let len = piece.chars().count();
        if line_len + len <= width {
            line.push_str(&piece);
            line_len += len;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            line_len = 0;
        }
        if len <= width {
            line = piece;
            line_len = len;
        } else {
            // A very long name: hard breaks.
            let chars: Vec<char> = piece.chars().collect();
            for chunk in chars.chunks(width) {
                if chunk.len() == width {
                    lines.push(chunk.iter().collect());
                } else {
                    line = chunk.iter().collect();
                    line_len = chunk.len();
                }
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// A path line as drawn: when it has right-to-left folder names, a
/// left-to-right mark goes on each side of every backslash, so the folders
/// stay in path order (left to right) while each name reads right to left,
/// instead of neighbouring right-to-left names swapping places.
pub fn display_line(line: &str) -> String {
    if !super::bidi::needs_native(line) {
        return line.to_string();
    }
    line.replace('\\', "\u{200E}\\\u{200E}")
}

/// Draws the tooltip. Right-to-left names and folders are drawn by Windows
/// (see `bidi`), so they come out in the right order and joined.
pub fn show(ui: &mut Ui, tip: &PathTip) {
    let p = super::theme::pal(ui);
    ui.set_max_width(460.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    super::bidi::label(ui, &tip.name, 13.5, true, p.text);
    ui.add_space(2.0);
    for line in &tip.path_lines {
        super::bidi::label(ui, &display_line(line), 12.5, false, p.muted);
    }
    if let Some(d) = &tip.details {
        ui.add_space(3.0);
        ui.add(egui::Label::new(RichText::new(d).size(12.0).color(p.faint)).truncate());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(dir: &str, name: &str, is_dir: bool) -> Row {
        Row {
            name: name.into(),
            dir: dir.into(),
            size: 1536,
            mtime: 1_767_225_600, // 2026-01-01 00:00 UTC
            is_dir,
            exists: true,
            ..Default::default()
        }
    }

    #[test]
    fn name_first_then_full_path_then_details() {
        let t = build(&row("C:\\Docs\\2026", "report.pdf", false), 0);
        assert_eq!(t.name, "report.pdf");
        assert_eq!(t.path_lines, vec!["C:\\Docs\\2026\\report.pdf"]);
        assert_eq!(
            t.details.as_deref(),
            Some("1.5 KB  ·  Modified 2026-01-01 00:00")
        );
        // The local time zone is applied.
        let t = build(&row("C:\\Docs", "a.txt", false), 3 * 3600);
        assert!(t.details.unwrap().ends_with("2026-01-01 03:00"));
        // Folders say so instead of a size; unknown dates are left out.
        let mut r = row("D:\\", "Music", true);
        r.mtime = 0;
        let t = build(&r, 0);
        assert_eq!(t.path_lines, vec!["D:\\Music"]);
        assert_eq!(t.details.as_deref(), Some("Folder"));
        let mut r = row("C:\\x", "gone.txt", false);
        r.exists = false;
        assert_eq!(build(&r, 0).details.as_deref(), Some("No longer exists"));
    }

    #[test]
    fn long_paths_wrap_at_backslashes() {
        let path = "C:\\Projects\\Customer archive 2026\\Quarterly reports\\Northern region\\Final versions\\summary.xlsx";
        let lines = wrap_path(path, 40);
        assert!(lines.iter().all(|l| l.chars().count() <= 40));
        assert_eq!(lines.concat(), path, "wrapping never loses characters");
        assert!(lines[..lines.len() - 1].iter().all(|l| l.ends_with('\\')));
        assert_eq!(lines.last().unwrap(), "Final versions\\summary.xlsx");
        // A single name longer than a line is broken inside.
        let long = format!("C:\\{}\\x.txt", "a".repeat(100));
        let lines = wrap_path(&long, 40);
        assert!(lines.iter().all(|l| l.chars().count() <= 40));
        assert_eq!(lines.concat(), long);
        // Short paths stay on one line.
        assert_eq!(wrap_path("C:\\a.txt", 64), vec!["C:\\a.txt"]);
        assert!(wrap_path("", 64).is_empty());
    }

    #[test]
    fn only_extreme_paths_are_cut_in_the_middle() {
        let ok = format!("C:\\{}\\end.txt", "folder\\".repeat(60));
        assert_eq!(middle_ellipsis(&ok, 640), ok);
        let huge = format!("C:\\{}\\end.txt", "deep folder\\".repeat(200));
        let cut = middle_ellipsis(&huge, 640);
        assert_eq!(cut.chars().count(), 640);
        assert!(cut.starts_with("C:\\deep folder\\"));
        assert!(cut.ends_with("\\end.txt"));
        assert_eq!(cut.matches('…').count(), 1);
        let t = build(&row(&huge[..huge.len() - 8], "end.txt", false), 0);
        assert!(
            t.path_lines
                .iter()
                .map(|l| l.chars().count())
                .sum::<usize>()
                <= 640
        );
        assert!(t.path_lines.iter().all(|l| l.chars().count() <= LINE_CHARS));
    }

    #[test]
    fn right_to_left_names_are_kept_whole() {
        let t = build(&row("C:\\بەڵگەکان\\ڕاپۆرت", "ڕاپۆرتی ساڵانە.pdf", false), 0);
        assert_eq!(t.name, "ڕاپۆرتی ساڵانە.pdf");
        assert_eq!(
            t.path_lines,
            vec!["C:\\بەڵگەکان\\ڕاپۆرت\\ڕاپۆرتی ساڵانە.pdf"]
        );
        // Wrapping keeps folder names whole, so Windows can shape each one.
        let lines = wrap_path("C:\\بەڵگەکان\\ڕاپۆرت\\ڕاپۆرتی ساڵانە.pdf", 18);
        assert_eq!(
            lines,
            vec!["C:\\بەڵگەکان\\", "ڕاپۆرت\\", "ڕاپۆرتی ساڵانە.pdf"]
        );
        // Drawn with left-to-right marks around the backslashes; plain
        // paths are drawn as they are.
        assert_eq!(
            display_line("C:\\بەڵگە\\a.pdf"),
            "C:\u{200E}\\\u{200E}بەڵگە\u{200E}\\\u{200E}a.pdf"
        );
        assert_eq!(display_line("C:\\Docs\\a.pdf"), "C:\\Docs\\a.pdf");
    }
}
