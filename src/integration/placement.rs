//! Where the quick search popup goes: next to the taskbar of the monitor the
//! mouse is on, like the Start menu, at the size the user left it, scaled
//! for that monitor's DPI.
//!
//! Pure arithmetic in physical pixels; the Windows calls that gather the
//! rectangles live in `popup_win`.

/// A rectangle in physical (device) pixels, as Windows gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PxRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn inside(&self, outer: &PxRect) -> bool {
        self.left >= outer.left
            && self.top >= outer.top
            && self.right <= outer.right
            && self.bottom <= outer.bottom
    }
    fn intersects(&self, o: &PxRect) -> bool {
        self.left < o.right && o.left < self.right && self.top < o.bottom && o.top < self.bottom
    }
}

/// The side of the monitor the taskbar is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

/// Default popup size in points (scaled by the monitor's DPI).
pub const DEFAULT_POPUP: [f32; 2] = [640.0, 500.0];
pub const MIN_POPUP: [f32; 2] = [440.0, 300.0];
pub const MAX_POPUP: [f32; 2] = [1600.0, 1400.0];
/// Gap between the popup and the taskbar / screen edges, in points.
pub const MARGIN: f32 = 12.0;

/// Keeps a remembered size sensible (also repairs a hand-edited file).
pub fn clamp_popup_size(size: [f32; 2]) -> [f32; 2] {
    let fix = |v: f32, i: usize| {
        if v.is_finite() {
            v.clamp(MIN_POPUP[i], MAX_POPUP[i])
        } else {
            DEFAULT_POPUP[i]
        }
    };
    [fix(size[0], 0), fix(size[1], 1)]
}

/// The taskbar's side on a monitor and how thick it is there.
///
/// A taskbar that is always shown takes space from the work area, which
/// tells its side. An auto-hiding one does not; `taskbar` (the primary
/// taskbar's rectangle, when known) is then used if it lies on this monitor.
/// Without either, the bottom is assumed (the Windows default).
pub fn taskbar_edge(monitor: PxRect, work: PxRect, taskbar: Option<PxRect>) -> (Edge, i32) {
    let gaps = [
        (Edge::Bottom, monitor.bottom - work.bottom),
        (Edge::Top, work.top - monitor.top),
        (Edge::Left, work.left - monitor.left),
        (Edge::Right, monitor.right - work.right),
    ];
    // The largest gap wins (other app bars may take a little room too).
    let best = gaps.iter().copied().max_by_key(|(_, g)| *g);
    if let Some((edge, gap)) = best.filter(|(_, g)| *g > 0) {
        return (edge, gap);
    }
    if let Some(t) = taskbar.filter(|t| t.intersects(&monitor)) {
        let horizontal = t.width() >= t.height();
        let edge = if horizontal {
            if (t.top + t.bottom) / 2 >= (monitor.top + monitor.bottom) / 2 {
                Edge::Bottom
            } else {
                Edge::Top
            }
        } else if (t.left + t.right) / 2 >= (monitor.left + monitor.right) / 2 {
            Edge::Right
        } else {
            Edge::Left
        };
        // An auto-hidden taskbar slides in over the work area: stay clear
        // of it (it is a couple of pixels thick while hidden).
        let thick = if horizontal { t.height() } else { t.width() };
        return (edge, thick.max(0));
    }
    (Edge::Bottom, 0)
}

/// What the popup is placed against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub monitor: PxRect,
    pub work: PxRect,
    pub edge: Edge,
    /// Room the taskbar takes beyond the work area (auto-hide), in pixels.
    pub overlap: i32,
    /// Monitor DPI / 96.
    pub scale: f32,
    /// Where along the taskbar to centre the popup (the mouse, when the
    /// popup was opened from a taskbar button); `None` centres it (bottom /
    /// top taskbar) or puts it at the start (left / right taskbar).
    pub along: Option<i32>,
}

/// The popup's rectangle for a size in points.
pub fn place(p: &Placement, size_pt: [f32; 2]) -> PxRect {
    let size = clamp_popup_size(size_pt);
    let scale = if p.scale.is_finite() && p.scale > 0.25 {
        p.scale
    } else {
        1.0
    };
    let margin = (MARGIN * scale).round() as i32;
    // The usable area: the work area, minus an auto-hidden taskbar.
    let mut area = p.work;
    match p.edge {
        Edge::Bottom => area.bottom = area.bottom.min(p.monitor.bottom - p.overlap),
        Edge::Top => area.top = area.top.max(p.monitor.top + p.overlap),
        Edge::Left => area.left = area.left.max(p.monitor.left + p.overlap),
        Edge::Right => area.right = area.right.min(p.monitor.right - p.overlap),
    }
    let max_w = (area.width() - 2 * margin).max(1);
    let max_h = (area.height() - 2 * margin).max(1);
    let w = ((size[0] * scale).round() as i32).min(max_w);
    let h = ((size[1] * scale).round() as i32).min(max_h);
    let clamp = |v: i32, lo: i32, hi: i32| if hi < lo { lo } else { v.clamp(lo, hi) };
    let (x, y) = match p.edge {
        Edge::Bottom | Edge::Top => {
            let centre = p.along.unwrap_or((area.left + area.right) / 2);
            let x = clamp(centre - w / 2, area.left + margin, area.right - margin - w);
            let y = if p.edge == Edge::Bottom {
                area.bottom - margin - h
            } else {
                area.top + margin
            };
            (x, y)
        }
        Edge::Left | Edge::Right => {
            let y = match p.along {
                Some(c) => clamp(c - h / 2, area.top + margin, area.bottom - margin - h),
                None => area.top + margin,
            };
            let x = if p.edge == Edge::Left {
                area.left + margin
            } else {
                area.right - margin - w
            };
            (x, y)
        }
    };
    PxRect::new(x, y, x + w, y + h)
}

/// The popup's size in points for a rectangle in pixels (to remember it).
pub fn size_in_points(rect: PxRect, scale: f32) -> [f32; 2] {
    let s = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    clamp_popup_size([rect.width() as f32 / s, rect.height() as f32 / s])
}

/// Is the mouse on the taskbar (outside the work area but on the monitor)?
/// Then the popup was opened from a taskbar button and lines up with it.
pub fn along_from_cursor(
    p_monitor: PxRect,
    work: PxRect,
    edge: Edge,
    cursor: (i32, i32),
) -> Option<i32> {
    if !p_monitor.contains(cursor.0, cursor.1) || work.contains(cursor.0, cursor.1) {
        return None;
    }
    Some(match edge {
        Edge::Bottom | Edge::Top => cursor.0,
        Edge::Left | Edge::Right => cursor.1,
    })
}

/// Which corner of the popup has the resize grip: the one away from the
/// taskbar, so the popup stays put against the taskbar while it grows.
/// `(right, bottom)`: true for the right / bottom side.
pub fn grip_corner(edge: Edge) -> (bool, bool) {
    match edge {
        Edge::Bottom => (true, false),
        Edge::Top | Edge::Left => (true, true),
        Edge::Right => (false, true),
    }
}

/// The popup's rectangle while its grip is dragged by `(dx, dy)` pixels
/// from `start`. The opposite corner stays where it is; the size stays
/// between the smallest and largest popup sizes at `scale`.
pub fn resize(start: PxRect, edge: Edge, dx: i32, dy: i32, scale: f32) -> PxRect {
    let s = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let min_w = (MIN_POPUP[0] * s).round() as i32;
    let min_h = (MIN_POPUP[1] * s).round() as i32;
    let max_w = (MAX_POPUP[0] * s).round() as i32;
    let max_h = (MAX_POPUP[1] * s).round() as i32;
    let (right, bottom) = grip_corner(edge);
    let mut r = start;
    if right {
        r.right = start.left + (start.width() + dx).clamp(min_w, max_w);
    } else {
        r.left = start.right - (start.width() - dx).clamp(min_w, max_w);
    }
    if bottom {
        r.bottom = start.top + (start.height() + dy).clamp(min_h, max_h);
    } else {
        r.top = start.bottom - (start.height() - dy).clamp(min_h, max_h);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: PxRect = PxRect::new(0, 0, 1920, 1080);

    fn placement(work: PxRect, scale: f32, along: Option<i32>) -> Placement {
        let (edge, gap) = taskbar_edge(MON, work, None);
        Placement {
            monitor: MON,
            work,
            edge,
            overlap: if work == MON { gap } else { 0 },
            scale,
            along,
        }
    }

    #[test]
    fn finds_the_taskbar_on_every_edge() {
        assert_eq!(
            taskbar_edge(MON, PxRect::new(0, 0, 1920, 1032), None),
            (Edge::Bottom, 48)
        );
        assert_eq!(
            taskbar_edge(MON, PxRect::new(0, 48, 1920, 1080), None),
            (Edge::Top, 48)
        );
        assert_eq!(
            taskbar_edge(MON, PxRect::new(62, 0, 1920, 1080), None),
            (Edge::Left, 62)
        );
        assert_eq!(
            taskbar_edge(MON, PxRect::new(0, 0, 1858, 1080), None),
            (Edge::Right, 62)
        );
        // Another app bar takes a sliver too: the bigger gap is the taskbar.
        assert_eq!(
            taskbar_edge(MON, PxRect::new(0, 20, 1920, 1032), None).0,
            Edge::Bottom
        );
        // Auto-hide: work area = monitor; the taskbar rectangle tells.
        let hidden_left = PxRect::new(0, 0, 2, 1080);
        assert_eq!(taskbar_edge(MON, MON, Some(hidden_left)), (Edge::Left, 2));
        let shown_top = PxRect::new(0, 0, 1920, 48);
        assert_eq!(taskbar_edge(MON, MON, Some(shown_top)), (Edge::Top, 48));
        // The primary taskbar on another monitor says nothing about this one.
        let elsewhere = PxRect::new(-1920, 1032, 0, 1080);
        assert_eq!(taskbar_edge(MON, MON, Some(elsewhere)), (Edge::Bottom, 0));
        assert_eq!(taskbar_edge(MON, MON, None), (Edge::Bottom, 0));
    }

    #[test]
    fn sits_above_a_bottom_taskbar_centred() {
        let p = placement(PxRect::new(0, 0, 1920, 1032), 1.0, None);
        let r = place(&p, [640.0, 500.0]);
        assert_eq!(r, PxRect::new(640, 1032 - 12 - 500, 1280, 1032 - 12));
        assert!(r.inside(&p.work));
    }

    #[test]
    fn every_edge_at_every_scale_stays_in_the_work_area() {
        let works = [
            PxRect::new(0, 0, 1920, 1032),
            PxRect::new(0, 48, 1920, 1080),
            PxRect::new(62, 0, 1920, 1080),
            PxRect::new(0, 0, 1858, 1080),
        ];
        for work in works {
            for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
                for along in [None, Some(0), Some(960), Some(5000), Some(-50)] {
                    let p = placement(work, scale, along);
                    let r = place(&p, [640.0, 500.0]);
                    assert!(r.inside(&work), "{work:?} {scale} {along:?} -> {r:?}");
                    assert!(r.width() > 0 && r.height() > 0);
                    // Next to the taskbar, one margin away.
                    let m = (MARGIN * scale).round() as i32;
                    match p.edge {
                        Edge::Bottom => assert_eq!(r.bottom, work.bottom - m),
                        Edge::Top => assert_eq!(r.top, work.top + m),
                        Edge::Left => assert_eq!(r.left, work.left + m),
                        Edge::Right => assert_eq!(r.right, work.right - m),
                    }
                }
            }
        }
    }

    #[test]
    fn scales_with_dpi_and_shrinks_to_fit() {
        let work = PxRect::new(0, 0, 1920, 1032);
        let r = place(&placement(work, 1.5, None), [640.0, 500.0]);
        assert_eq!((r.width(), r.height()), (960, 750));
        // At 300 % the height does not fit: it is cut to the work area.
        let r = place(&placement(work, 3.0, None), [640.0, 500.0]);
        assert_eq!(r.height(), 1032 - 2 * 36);
        assert_eq!(r.width(), 1920 - 2 * 36);
        // The remembered size round-trips through pixels.
        let r = place(&placement(work, 1.25, None), [700.0, 520.0]);
        assert_eq!(size_in_points(r, 1.25), [700.0, 520.0]);
        // Nonsense scale or size falls back to something usable.
        let r = place(&placement(work, f32::NAN, None), [f32::NAN, 1.0]);
        assert_eq!((r.width(), r.height()), (640, 300));
    }

    #[test]
    fn lines_up_with_a_taskbar_button() {
        let work = PxRect::new(0, 0, 1920, 1032);
        // Clicked at x = 300 on the taskbar.
        let along = along_from_cursor(MON, work, Edge::Bottom, (300, 1060));
        assert_eq!(along, Some(300));
        let r = place(&placement(work, 1.0, along), [640.0, 500.0]);
        assert_eq!(r.left, 12, "pushed back inside the screen");
        let along = along_from_cursor(MON, work, Edge::Bottom, (1500, 1060));
        let r = place(&placement(work, 1.0, along), [640.0, 500.0]);
        assert_eq!(r.left, 1500 - 320);
        // The mouse in the work area (hotkey): centred.
        assert_eq!(along_from_cursor(MON, work, Edge::Bottom, (300, 500)), None);
        // A left taskbar: lined up vertically with the button.
        let work = PxRect::new(62, 0, 1920, 1080);
        let along = along_from_cursor(MON, work, Edge::Left, (30, 700));
        let r = place(&placement(work, 1.0, along), [640.0, 500.0]);
        assert_eq!((r.left, r.top), (74, 450));
        // Hotkey with a left taskbar: at the top, like the Start menu.
        let r = place(&placement(work, 1.0, None), [640.0, 500.0]);
        assert_eq!(r.top, 12);
    }

    #[test]
    fn second_monitor_left_of_the_primary() {
        // A 150 % monitor to the left, with negative coordinates.
        let mon = PxRect::new(-2880, 0, 0, 1620);
        let work = PxRect::new(-2880, 0, 0, 1548);
        let (edge, _) = taskbar_edge(mon, work, Some(PxRect::new(0, 1032, 1920, 1080)));
        assert_eq!(edge, Edge::Bottom);
        let p = Placement {
            monitor: mon,
            work,
            edge,
            overlap: 0,
            scale: 1.5,
            along: along_from_cursor(mon, work, edge, (-100, 1600)),
        };
        let r = place(&p, [640.0, 500.0]);
        assert!(r.inside(&work), "{r:?}");
        assert_eq!(r.right, -18, "pushed inside, one margin from the right");
        assert_eq!(r.bottom, 1548 - 18);
    }

    #[test]
    fn auto_hidden_taskbar_is_kept_clear() {
        let t = PxRect::new(0, 1032, 1920, 1080);
        let (edge, overlap) = taskbar_edge(MON, MON, Some(t));
        let p = Placement {
            monitor: MON,
            work: MON,
            edge,
            overlap,
            scale: 1.0,
            along: None,
        };
        let r = place(&p, [640.0, 500.0]);
        assert_eq!(r.bottom, 1080 - 48 - 12);
    }

    #[test]
    fn remembered_sizes_are_repaired() {
        assert_eq!(
            clamp_popup_size([10.0, 99999.0]),
            [MIN_POPUP[0], MAX_POPUP[1]]
        );
        assert_eq!(
            clamp_popup_size([f32::INFINITY, 600.0]),
            [DEFAULT_POPUP[0], 600.0]
        );
    }

    #[test]
    fn resizing_keeps_the_taskbar_side_in_place() {
        let start = PxRect::new(640, 520, 1280, 1020);
        // Bottom taskbar: the grip is top-right; dragging up and right grows.
        let r = resize(start, Edge::Bottom, 100, -80, 1.0);
        assert_eq!(r, PxRect::new(640, 440, 1380, 1020));
        // Top and left taskbars: bottom-right grip.
        assert_eq!(
            resize(start, Edge::Top, 10, 20, 1.0),
            PxRect::new(640, 520, 1290, 1040)
        );
        assert_eq!(
            resize(start, Edge::Left, -10, -20, 1.0),
            PxRect::new(640, 520, 1270, 1000)
        );
        // Right taskbar: bottom-left grip; the right side stays.
        assert_eq!(
            resize(start, Edge::Right, -60, 0, 1.0),
            PxRect::new(580, 520, 1280, 1020)
        );
        // Never smaller than the minimum (scaled).
        let r = resize(start, Edge::Bottom, -2000, 2000, 1.5);
        assert_eq!((r.width(), r.height()), (660, 450));
        assert_eq!((r.left, r.bottom), (640, 1020));
        assert_eq!(grip_corner(Edge::Bottom), (true, false));
    }
}
