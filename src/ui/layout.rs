//! Pure geometry of the result views (no egui state): where every item of a
//! grid goes, which items a viewport shows, 2D keyboard movement, the
//! Ctrl+wheel zoom, and the header-click state machine of multi-level sorting.
//! Kept apart from the drawing so it can be tested.

use crate::settings::{ViewMode, ICON_SIZE_MAX, ICON_SIZE_MIN};
use std::ops::Range;

/// The layout of the items of one view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Size of one cell, in points.
    pub cell_w: f32,
    pub cell_h: f32,
    /// Cells across (row-major) — or, for column-major layouts, cells down.
    pub lanes: usize,
    /// `true` for List: items fill a column, then the next (scrolls sideways).
    pub column_major: bool,
    /// Items in the view.
    pub n: usize,
    /// Visible size of the viewport, in points.
    pub view_w: f32,
    pub view_h: f32,
}

/// Size of the cells of a mode at an icon size, before stretching.
pub fn cell_size(mode: ViewMode, icon: f32) -> (f32, f32) {
    match mode {
        ViewMode::Details => (0.0, 30.0),
        ViewMode::List => (260.0, 26.0),
        ViewMode::SmallIcons => (230.0, 26.0),
        ViewMode::Tiles => (300.0, 84.0),
        ViewMode::Content => (0.0, 76.0),
        // Icon grids: the picture plus two lines of name.
        _ => {
            let w = (icon + 28.0).max(86.0);
            (w, icon + 52.0)
        }
    }
}

impl Grid {
    /// Lays `n` items out in a viewport of `view_w` x `view_h` points.
    pub fn new(mode: ViewMode, icon: f32, n: usize, view_w: f32, view_h: f32) -> Grid {
        let (w, h) = cell_size(mode, icon);
        let view_w = view_w.max(1.0);
        let view_h = view_h.max(1.0);
        match mode {
            ViewMode::Details | ViewMode::Content => Grid {
                cell_w: view_w,
                cell_h: h,
                lanes: 1,
                column_major: false,
                n,
                view_w,
                view_h,
            },
            ViewMode::List => Grid {
                cell_w: w,
                cell_h: h,
                lanes: ((view_h / h).floor() as usize).max(1),
                column_major: true,
                n,
                view_w,
                view_h,
            },
            _ => {
                let lanes = ((view_w / w).floor() as usize).max(1);
                Grid {
                    // Spare room is shared out between the cells.
                    cell_w: (view_w / lanes as f32).max(w.min(view_w)),
                    cell_h: h,
                    lanes,
                    column_major: false,
                    n,
                    view_w,
                    view_h,
                }
            }
        }
    }

    /// Lines of cells: rows (row-major) or columns (List).
    pub fn lines(&self) -> usize {
        self.n.div_ceil(self.lanes)
    }

    /// Size of all the content, in points.
    pub fn content_size(&self) -> (f32, f32) {
        if self.column_major {
            (
                self.lines() as f32 * self.cell_w,
                self.lanes as f32 * self.cell_h,
            )
        } else {
            (
                self.lanes as f32 * self.cell_w,
                self.lines() as f32 * self.cell_h,
            )
        }
    }

    /// (line, lane) of an item.
    pub fn place(&self, index: usize) -> (usize, usize) {
        (index / self.lanes, index % self.lanes)
    }

    /// Top-left corner of an item in content coordinates.
    pub fn pos(&self, index: usize) -> (f32, f32) {
        let (line, lane) = self.place(index);
        if self.column_major {
            (line as f32 * self.cell_w, lane as f32 * self.cell_h)
        } else {
            (lane as f32 * self.cell_w, line as f32 * self.cell_h)
        }
    }

    /// The item under a point in content coordinates, if any.
    pub fn index_at(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (col, row) = ((x / self.cell_w) as usize, (y / self.cell_h) as usize);
        let (line, lane) = if self.column_major {
            (col, row)
        } else {
            (row, col)
        };
        if lane >= self.lanes {
            return None;
        }
        let i = line * self.lanes + lane;
        (i < self.n).then_some(i)
    }

    /// Items at least partly inside the viewport scrolled to `offset`
    /// (along the scrolling axis), plus `margin` lines either side.
    pub fn visible(&self, offset: f32, margin: usize) -> Range<usize> {
        let (step, extent) = if self.column_major {
            (self.cell_w, self.view_w)
        } else {
            (self.cell_h, self.view_h)
        };
        let first = ((offset.max(0.0) / step).floor() as usize).saturating_sub(margin);
        let last = (((offset.max(0.0) + extent) / step).ceil() as usize + margin).min(self.lines());
        (first * self.lanes).min(self.n)..(last * self.lanes).min(self.n)
    }

    /// Items whose cells meet a rectangle in content coordinates (rubber band).
    pub fn in_rect(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<usize> {
        let (x0, x1) = (x0.min(x1).max(0.0), x0.max(x1));
        let (y0, y1) = (y0.min(y1).max(0.0), y0.max(y1));
        let c0 = (x0 / self.cell_w) as usize;
        let c1 = (x1 / self.cell_w) as usize;
        let r0 = (y0 / self.cell_h) as usize;
        let r1 = (y1 / self.cell_h) as usize;
        let mut out = Vec::new();
        for c in c0..=c1 {
            for r in r0..=r1 {
                let (line, lane) = if self.column_major { (c, r) } else { (r, c) };
                if lane >= self.lanes {
                    continue;
                }
                let i = line * self.lanes + lane;
                if i < self.n {
                    out.push(i);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Lines that fit in the viewport (for Page Up / Page Down).
    pub fn lines_per_page(&self) -> usize {
        let (step, extent) = if self.column_major {
            (self.cell_w, self.view_w)
        } else {
            (self.cell_h, self.view_h)
        };
        ((extent / step).floor() as usize).max(1)
    }

    /// The scroll offset that brings an item fully into view, if it is not.
    pub fn scroll_to(&self, index: usize, offset: f32) -> Option<f32> {
        let (x, y) = self.pos(index);
        let (start, step, extent) = if self.column_major {
            (x, self.cell_w, self.view_w)
        } else {
            (y, self.cell_h, self.view_h)
        };
        if start < offset {
            Some(start)
        } else if start + step > offset + extent {
            Some((start + step - extent).max(0.0))
        } else {
            None
        }
    }
}

/// A key that moves the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Where the cursor goes from `cur` (or from nothing) when `key` is pressed.
pub fn navigate(g: &Grid, cur: Option<usize>, key: Nav) -> Option<usize> {
    let n = g.n;
    if n == 0 {
        return None;
    }
    let last = n - 1;
    let Some(c) = cur.filter(|c| *c < n) else {
        // From nothing: End goes to the last item, anything else to the first.
        return Some(if key == Nav::End { last } else { 0 });
    };
    let lanes = g.lanes;
    let page = g.lines_per_page() * lanes;
    // Along the lanes (inside a row; inside a column for List) and across
    // the lines.
    let (prev_lane, next_lane, prev_line, next_line) = if g.column_major {
        (Nav::Up, Nav::Down, Nav::Left, Nav::Right)
    } else {
        (Nav::Left, Nav::Right, Nav::Up, Nav::Down)
    };
    let to = if key == Nav::Home {
        0
    } else if key == Nav::End {
        last
    } else if lanes == 1 && !g.column_major && matches!(key, Nav::Left | Nav::Right) {
        // One column (Details, Content): left and right do nothing.
        c
    } else if key == prev_lane {
        c.saturating_sub(1)
    } else if key == next_lane {
        (c + 1).min(last)
    } else if key == prev_line {
        if c >= lanes {
            c - lanes
        } else {
            c
        }
    } else if key == next_line {
        if c + lanes <= last {
            c + lanes
        } else if g.place(c).0 < g.place(last).0 {
            // The line below is shorter: go to its last item, like Explorer.
            last
        } else {
            c
        }
    } else if key == Nav::PageUp {
        c.saturating_sub(page)
    } else {
        // Page down: same lane, a page further, or the end.
        let t = c + page;
        if t <= last {
            t
        } else {
            last
        }
    };
    Some(to)
}

/// Ctrl+wheel (and Ctrl+Plus / Ctrl+Minus): `steps` > 0 makes items bigger.
/// The order is File Explorer's: Details → List → Small icons → Medium →
/// Large → Extra large icons. Inside the icon grids the size changes
/// continuously; past either end of them the view steps to the next mode.
/// Tiles and Content step up to Medium icons and down to Details.
pub fn zoom(mode: ViewMode, size: f32, steps: f32) -> (ViewMode, f32) {
    if steps == 0.0 {
        return (mode, size);
    }
    if mode.is_icon_grid() {
        let next = size * (1.0 + 0.12 * steps).max(0.3);
        if next < ICON_SIZE_MIN && steps < 0.0 {
            return (ViewMode::SmallIcons, size.max(ICON_SIZE_MIN));
        }
        let s = next.clamp(ICON_SIZE_MIN, ICON_SIZE_MAX);
        return (ViewMode::for_icon_size(s), s);
    }
    let up = steps > 0.0;
    match (mode, up) {
        (ViewMode::SmallIcons, true) => (ViewMode::MediumIcons, 48.0),
        (ViewMode::SmallIcons, false) => (ViewMode::List, size),
        (ViewMode::List, true) => (ViewMode::SmallIcons, size),
        (ViewMode::List, false) => (ViewMode::Details, size),
        (ViewMode::Details, true) => (ViewMode::List, size),
        (ViewMode::Tiles | ViewMode::Content, true) => (ViewMode::MediumIcons, 48.0),
        (ViewMode::Tiles | ViewMode::Content, false) => (ViewMode::Details, size),
        (m, _) => (m, size),
    }
}

/// The zoom as one number for the status-bar slider: Details 0, List 1,
/// Small icons 2, then the icon sizes from 3 (32 pt) to 10 (256 pt).
/// Tiles and Content count as Details.
pub const ZOOM_MAX: f32 = 10.0;

pub fn zoom_level(mode: ViewMode, size: f32) -> f32 {
    match mode {
        ViewMode::List => 1.0,
        ViewMode::SmallIcons => 2.0,
        m if m.is_icon_grid() => {
            3.0 + (size.clamp(ICON_SIZE_MIN, ICON_SIZE_MAX) - ICON_SIZE_MIN)
                / (ICON_SIZE_MAX - ICON_SIZE_MIN)
                * (ZOOM_MAX - 3.0)
        }
        _ => 0.0,
    }
}

/// The view and size for a slider position.
pub fn from_zoom_level(level: f32) -> (ViewMode, f32) {
    let v = level.clamp(0.0, ZOOM_MAX);
    if v < 0.5 {
        (ViewMode::Details, 96.0)
    } else if v < 1.5 {
        (ViewMode::List, 96.0)
    } else if v < 2.5 {
        (ViewMode::SmallIcons, 96.0)
    } else {
        let t = ((v - 3.0).max(0.0)) / (ZOOM_MAX - 3.0);
        let s = ICON_SIZE_MIN + t * (ICON_SIZE_MAX - ICON_SIZE_MIN);
        (ViewMode::for_icon_size(s), s)
    }
}

/// The direction a column sorts in when it is first picked: sizes, dates
/// and ratings biggest / newest / most stars first.
pub fn default_ascending(id: &str) -> bool {
    !matches!(id, "size" | "modified" | "created" | "rating")
}

/// A click on a column header, on the sort levels `levels` (main one first,
/// each `(column id, ascending)`):
/// - a plain click sorts by that column alone (a second click on the only
///   or main column flips its direction and keeps the other levels);
/// - Shift+click adds the column as the next level, or flips it if it is a
///   level already;
/// - Ctrl+Shift+click removes it (the last level always stays).
pub fn header_click(levels: &mut Vec<(String, bool)>, id: &str, shift: bool, ctrl: bool) {
    let at = levels.iter().position(|(k, _)| k == id);
    if shift && ctrl {
        if let Some(i) = at {
            if levels.len() > 1 {
                levels.remove(i);
            }
        }
        return;
    }
    if shift {
        match at {
            Some(i) => levels[i].1 = !levels[i].1,
            None => {
                if levels.len() < crate::query::MAX_SORT_LEVELS {
                    levels.push((id.to_string(), default_ascending(id)));
                }
            }
        }
        return;
    }
    match at {
        Some(0) => levels[0].1 = !levels[0].1,
        _ => {
            levels.clear();
            levels.push((id.to_string(), default_ascending(id)));
        }
    }
}

/// The size, in physical pixels, a thumbnail is asked for: one of a few
/// steps, so a continuous zoom does not ask for a new image every frame.
pub fn thumb_bucket(px: f32) -> u32 {
    const STEPS: [u32; 10] = [32, 48, 64, 96, 128, 192, 256, 384, 512, 768];
    STEPS
        .iter()
        .copied()
        .find(|s| *s as f32 >= px)
        .unwrap_or(768)
}

/// Splits a name over two lines: the longest beginning that `fits` on the
/// first line (broken after a space when possible, else anywhere), and the
/// rest (which the caller cuts with an ellipsis). Works on the logical
/// order, so right-to-left names wrap the way they read.
pub fn split_two_lines(text: &str, fits: impl Fn(&str) -> bool) -> (String, Option<String>) {
    if text.is_empty() || fits(text) {
        return (text.to_string(), None);
    }
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .skip(1)
        .chain(std::iter::once(text.len()))
        .collect();
    // After a space (or before a dot / dash / underscore) first.
    let soft: Vec<usize> = bounds
        .iter()
        .copied()
        .filter(|&b| {
            b < text.len()
                && (text[..b].ends_with(char::is_whitespace)
                    || text[b..].starts_with(['.', '-', '_', '(']))
        })
        .collect();
    let best_soft = soft.iter().rev().find(|&&b| fits(text[..b].trim_end()));
    let cut = match best_soft {
        Some(&b) => b,
        None => {
            // Binary search for the longest prefix that fits (at least one char).
            let (mut lo, mut hi) = (0usize, bounds.len());
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if fits(&text[..bounds[mid - 1]]) {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            bounds[lo.max(1) - 1]
        }
    };
    let first = text[..cut].trim_end().to_string();
    let rest = text[cut..].trim_start().to_string();
    if rest.is_empty() {
        (first, None)
    } else {
        (first, Some(rest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(mode: ViewMode, n: usize) -> Grid {
        // 96 pt icons: 124 x 148 cells; 1000 x 600 viewport → 8 across.
        Grid::new(mode, 96.0, n, 1000.0, 600.0)
    }

    #[test]
    fn icon_grid_math() {
        let g = grid(ViewMode::LargeIcons, 100);
        assert_eq!(g.lanes, 8);
        assert!((g.cell_w - 125.0).abs() < 0.01, "{}", g.cell_w);
        assert_eq!(g.lines(), 13);
        assert_eq!(g.place(17), (2, 1));
        assert_eq!(g.pos(17), (125.0, 2.0 * 148.0));
        assert_eq!(g.index_at(130.0, 300.0), Some(17));
        assert_eq!(g.index_at(-1.0, 3.0), None);
        // Past the last item of the last (short) row.
        assert_eq!(g.index_at(999.0, 12.5 * 148.0), None);
        let (w, h) = g.content_size();
        assert_eq!((w, h), (1000.0, 13.0 * 148.0));
        // Visible: rows 0..=4 (600 / 148 = 4.05) → 5 rows of 8.
        assert_eq!(g.visible(0.0, 0), 0..40);
        assert_eq!(g.visible(148.0, 1), 0..56);
        assert_eq!(g.visible(10_000.0, 0), 100..100);
        assert_eq!(g.lines_per_page(), 4);
        assert_eq!(g.scroll_to(0, 0.0), None);
        assert_eq!(g.scroll_to(40, 0.0), Some(5.0 * 148.0 - 600.0 + 148.0));
        assert_eq!(g.scroll_to(0, 300.0), Some(0.0));
        // Rubber band over the first two cells of rows 0 and 1.
        assert_eq!(g.in_rect(10.0, 10.0, 200.0, 160.0), vec![0, 1, 8, 9]);
        // A huge result set stays cheap: only the visible range is touched.
        let big = grid(ViewMode::MediumIcons, 1_000_000);
        let r = big.visible(5_000_000.0, 1);
        assert!(r.len() < 200, "{r:?}");
        // Narrower than one cell: still one lane.
        let thin = Grid::new(ViewMode::ExtraLargeIcons, 256.0, 5, 100.0, 400.0);
        assert_eq!(thin.lanes, 1);
    }

    #[test]
    fn list_is_column_major() {
        let g = grid(ViewMode::List, 100);
        // 600 / 26 → 23 rows per column.
        assert_eq!(g.lanes, 23);
        assert!(g.column_major);
        assert_eq!(g.pos(24), (260.0, 26.0));
        assert_eq!(g.index_at(265.0, 30.0), Some(24));
        assert_eq!(g.lines(), 5);
        assert_eq!(g.content_size(), (5.0 * 260.0, 23.0 * 26.0));
        // 1000 / 260 → columns 0..=3 visible.
        assert_eq!(g.visible(0.0, 0), 0..92);
    }

    #[test]
    fn details_and_content_are_one_column() {
        let g = grid(ViewMode::Details, 50);
        assert_eq!((g.lanes, g.cell_h, g.cell_w), (1, 30.0, 1000.0));
        assert_eq!(g.visible(60.0, 0), 2..22);
        let c = grid(ViewMode::Content, 3);
        assert_eq!(c.lanes, 1);
        assert_eq!(c.index_at(500.0, 80.0), Some(1));
    }

    #[test]
    fn keyboard_moves_in_two_dimensions() {
        let g = grid(ViewMode::LargeIcons, 20); // 8 across: rows of 8, 8, 4
        let nav = |c: usize, k: Nav| navigate(&g, Some(c), k).unwrap();
        assert_eq!(nav(0, Nav::Right), 1);
        assert_eq!(nav(0, Nav::Left), 0);
        assert_eq!(nav(9, Nav::Up), 1);
        assert_eq!(nav(1, Nav::Up), 1);
        assert_eq!(nav(1, Nav::Down), 9);
        // Below 13 there is nothing in the short last row: go to the last item.
        assert_eq!(nav(13, Nav::Down), 19);
        assert_eq!(nav(17, Nav::Down), 17);
        assert_eq!(nav(19, Nav::Right), 19);
        assert_eq!(nav(5, Nav::Home), 0);
        assert_eq!(nav(5, Nav::End), 19);
        // A page is 4 rows of 8.
        assert_eq!(nav(2, Nav::PageDown), 19);
        let big = grid(ViewMode::LargeIcons, 1000);
        assert_eq!(navigate(&big, Some(3), Nav::PageDown), Some(35));
        assert_eq!(navigate(&big, Some(35), Nav::PageUp), Some(3));
        assert_eq!(navigate(&big, Some(3), Nav::PageUp), Some(0));
        // From nothing.
        assert_eq!(navigate(&g, None, Nav::Down), Some(0));
        assert_eq!(navigate(&g, None, Nav::End), Some(19));
        assert_eq!(
            navigate(&grid(ViewMode::LargeIcons, 0), None, Nav::Down),
            None
        );
        // List: up/down inside a column, left/right across columns.
        let l = grid(ViewMode::List, 100); // 23 per column
        assert_eq!(navigate(&l, Some(0), Nav::Down), Some(1));
        assert_eq!(navigate(&l, Some(0), Nav::Right), Some(23));
        assert_eq!(navigate(&l, Some(30), Nav::Left), Some(7));
        assert_eq!(navigate(&l, Some(80), Nav::Right), Some(99));
        // Details: left / right do nothing.
        let d = grid(ViewMode::Details, 100);
        assert_eq!(navigate(&d, Some(4), Nav::Right), Some(4));
        assert_eq!(navigate(&d, Some(4), Nav::Down), Some(5));
        assert_eq!(navigate(&d, Some(4), Nav::PageDown), Some(4 + 20));
    }

    #[test]
    fn ctrl_wheel_zoom() {
        let (m, s) = zoom(ViewMode::LargeIcons, 96.0, 1.0);
        assert_eq!(m, ViewMode::LargeIcons);
        assert!(s > 96.0 && s < 120.0);
        let (m, s) = zoom(ViewMode::LargeIcons, 250.0, 3.0);
        assert_eq!((m, s), (ViewMode::ExtraLargeIcons, 256.0));
        assert_eq!(zoom(ViewMode::ExtraLargeIcons, 256.0, 1.0).1, 256.0);
        let (m, _) = zoom(ViewMode::MediumIcons, 33.0, -1.0);
        assert_eq!(m, ViewMode::SmallIcons);
        assert_eq!(zoom(ViewMode::Tiles, 40.0, 1.0).0, ViewMode::MediumIcons);
        assert_eq!(zoom(ViewMode::Content, 40.0, -1.0).0, ViewMode::Details);
        assert_eq!(zoom(ViewMode::Details, 40.0, -1.0).0, ViewMode::Details);
        assert_eq!(zoom(ViewMode::Details, 40.0, 0.0).0, ViewMode::Details);
    }

    /// Wheel up from Details goes through every view to Extra large icons
    /// in Explorer's order, smoothly inside the icon range, and wheel down
    /// comes back the same way to Details.
    #[test]
    fn zoom_step_sequence() {
        let (mut m, mut s) = (ViewMode::Details, 96.0);
        let mut seen = vec![m];
        for _ in 0..80 {
            let (nm, ns) = zoom(m, s, 1.0);
            if m.is_icon_grid() && nm.is_icon_grid() {
                // Smooth: small steps of the size.
                assert!(ns >= s && ns - s <= s * 0.13 + 0.01, "{s} -> {ns}");
            }
            (m, s) = (nm, ns);
            if seen.last() != Some(&m) {
                seen.push(m);
            }
        }
        assert_eq!(
            seen,
            [
                ViewMode::Details,
                ViewMode::List,
                ViewMode::SmallIcons,
                ViewMode::MediumIcons,
                ViewMode::LargeIcons,
                ViewMode::ExtraLargeIcons
            ]
        );
        assert_eq!(s, ICON_SIZE_MAX);
        let mut back = vec![m];
        for _ in 0..80 {
            (m, s) = zoom(m, s, -1.0);
            if back.last() != Some(&m) {
                back.push(m);
            }
        }
        seen.reverse();
        assert_eq!(back, seen);
        assert_eq!(m, ViewMode::Details);
    }

    #[test]
    fn zoom_slider_levels() {
        assert_eq!(zoom_level(ViewMode::Details, 96.0), 0.0);
        assert_eq!(zoom_level(ViewMode::List, 96.0), 1.0);
        assert_eq!(zoom_level(ViewMode::SmallIcons, 96.0), 2.0);
        assert_eq!(zoom_level(ViewMode::MediumIcons, 32.0), 3.0);
        assert_eq!(zoom_level(ViewMode::ExtraLargeIcons, 256.0), ZOOM_MAX);
        for (m, s) in [
            (ViewMode::Details, 96.0),
            (ViewMode::List, 96.0),
            (ViewMode::SmallIcons, 96.0),
            (ViewMode::MediumIcons, 48.0),
            (ViewMode::LargeIcons, 96.0),
            (ViewMode::ExtraLargeIcons, 256.0),
        ] {
            let (m2, s2) = from_zoom_level(zoom_level(m, s));
            assert_eq!(m2, m);
            if m.is_icon_grid() {
                assert!((s2 - s).abs() < 0.01);
            }
        }
    }

    #[test]
    fn header_clicks_build_sort_levels() {
        let lv = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|(k, a)| (k.to_string(), *a)).collect()
        };
        let mut levels = lv(&[("name", true)]);
        header_click(&mut levels, "name", false, false);
        assert_eq!(levels, lv(&[("name", false)]));
        header_click(&mut levels, "rating", false, false);
        assert_eq!(levels, lv(&[("rating", false)]));
        // Shift adds the next level (size: biggest first), then flips it.
        header_click(&mut levels, "size", true, false);
        assert_eq!(levels, lv(&[("rating", false), ("size", false)]));
        header_click(&mut levels, "size", true, false);
        assert_eq!(levels, lv(&[("rating", false), ("size", true)]));
        header_click(&mut levels, "name", true, false);
        assert_eq!(
            levels,
            lv(&[("rating", false), ("size", true), ("name", true)])
        );
        // A plain click on the main column flips it and keeps the rest.
        header_click(&mut levels, "rating", false, false);
        assert_eq!(levels[0], ("rating".to_string(), true));
        assert_eq!(levels.len(), 3);
        // Ctrl+Shift removes a level, never the last one.
        header_click(&mut levels, "size", true, true);
        assert_eq!(levels, lv(&[("rating", true), ("name", true)]));
        header_click(&mut levels, "path", true, true);
        assert_eq!(levels.len(), 2);
        header_click(&mut levels, "rating", true, true);
        header_click(&mut levels, "name", true, true);
        assert_eq!(levels, lv(&[("name", true)]));
        // No more than five levels.
        for id in ["path", "size", "modified", "created", "type", "rating"] {
            header_click(&mut levels, id, true, false);
        }
        assert_eq!(levels.len(), crate::query::MAX_SORT_LEVELS);
        // A plain click on another column starts over.
        header_click(&mut levels, "type", false, false);
        assert_eq!(levels, lv(&[("type", true)]));
    }

    #[test]
    fn names_wrap_to_two_lines() {
        let fits = |n: usize| move |s: &str| s.chars().count() <= n;
        assert_eq!(
            split_two_lines("short.txt", fits(20)),
            ("short.txt".into(), None)
        );
        assert_eq!(
            split_two_lines("Annual report 2026.pdf", fits(14)),
            ("Annual report".into(), Some("2026.pdf".into()))
        );
        // No space: broken before the extension, or anywhere.
        assert_eq!(
            split_two_lines("IMG_20260412_101500.jpg", fits(20)),
            ("IMG_20260412_101500".into(), Some(".jpg".into()))
        );
        assert_eq!(
            split_two_lines("abcdefghij", fits(4)),
            ("abcd".into(), Some("efghij".into()))
        );
        // Right-to-left names split on character boundaries, in reading order.
        let (a, b) = split_two_lines("ڕاپۆرتی ساڵانەی کۆمپانیا.pdf", fits(15));
        assert_eq!(a, "ڕاپۆرتی ساڵانەی");
        assert_eq!(b.as_deref(), Some("کۆمپانیا.pdf"));
        let (a, b) = split_two_lines("ڕاپۆرتیساڵانە", fits(5));
        assert_eq!(a.chars().count(), 5);
        assert_eq!(format!("{a}{}", b.unwrap()), "ڕاپۆرتیساڵانە");
        // Even a first character that does not fit makes a line.
        assert_eq!(split_two_lines("xyz", fits(0)).0, "x");
    }

    #[test]
    fn thumbnail_sizes_come_in_steps() {
        assert_eq!(thumb_bucket(10.0), 32);
        assert_eq!(thumb_bucket(96.0), 96);
        assert_eq!(thumb_bucket(97.0), 128);
        assert_eq!(thumb_bucket(5000.0), 768);
    }
}
