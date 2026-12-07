//! Split-pane layout of a tab: a binary tree whose leaves are terminal panes.

use egui::{Pos2, Rect, pos2};

pub type PaneId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    /// Side by side (divider is vertical).
    Horizontal,
    /// Stacked (divider is horizontal).
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    Pane(PaneId),
    Split {
        dir: SplitDir,
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// A draggable divider; `path` addresses the split node (false = a, true = b at each level).
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub path: Vec<bool>,
    pub dir: SplitDir,
    pub rect: Rect,
    /// The rect of the whole split, to convert a drag position into a ratio.
    pub parent: Rect,
}

pub const DIVIDER: f32 = 6.0;

impl Layout {
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Layout::Pane(id) => out.push(*id),
            Layout::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Layout::Pane(p) => *p == id,
            Layout::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    /// Splits pane `target`, putting `new` after it. Returns whether `target` was found.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: SplitDir) -> bool {
        match self {
            Layout::Pane(id) if *id == target => {
                *self = Layout::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Layout::Pane(target)),
                    b: Box::new(Layout::Pane(new)),
                };
                true
            }
            Layout::Pane(_) => false,
            Layout::Split { a, b, .. } => a.split(target, new, dir) || b.split(target, new, dir),
        }
    }

    /// Puts `other` (a whole layout, e.g. another tab's) beside pane `target`: after it, or
    /// before it (left or above) when `before`. Returns whether `target` was found.
    pub fn insert(&mut self, target: PaneId, other: Layout, dir: SplitDir, before: bool) -> bool {
        match self {
            Layout::Pane(id) if *id == target => {
                let here = Box::new(Layout::Pane(target));
                let there = Box::new(other);
                let (a, b) = if before { (there, here) } else { (here, there) };
                *self = Layout::Split { dir, ratio: 0.5, a, b };
                true
            }
            Layout::Pane(_) => false,
            Layout::Split { a, b, .. } => {
                if a.contains(target) {
                    a.insert(target, other, dir, before)
                } else {
                    b.insert(target, other, dir, before)
                }
            }
        }
    }

    /// Removes a pane, letting its sibling take its space. Returns false if it is the last pane
    /// (the caller closes the tab instead) or was not found.
    pub fn remove(&mut self, target: PaneId) -> bool {
        let Layout::Split { a, b, .. } = self else {
            return false;
        };
        if matches!(**a, Layout::Pane(id) if id == target) {
            *self = std::mem::replace(&mut **b, Layout::Pane(0));
            return true;
        }
        if matches!(**b, Layout::Pane(id) if id == target) {
            *self = std::mem::replace(&mut **a, Layout::Pane(0));
            return true;
        }
        a.remove(target) || b.remove(target)
    }

    /// Pane rectangles and dividers for the given area.
    pub fn arrange(&self, rect: Rect) -> (Vec<(PaneId, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        self.arrange_into(rect, &mut Vec::new(), &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn arrange_into(
        &self,
        rect: Rect,
        path: &mut Vec<bool>,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        match self {
            Layout::Pane(id) => panes.push((*id, rect)),
            Layout::Split { dir, ratio, a, b } => {
                let (ra, div, rb) = split_rect(rect, *dir, *ratio);
                dividers.push(Divider {
                    path: path.clone(),
                    dir: *dir,
                    rect: div,
                    parent: rect,
                });
                path.push(false);
                a.arrange_into(ra, path, panes, dividers);
                path.pop();
                path.push(true);
                b.arrange_into(rb, path, panes, dividers);
                path.pop();
            }
        }
    }

    /// Sets the ratio of the split at `path`.
    pub fn set_ratio(&mut self, path: &[bool], value: f32) {
        let mut node = self;
        for &side in path {
            match node {
                Layout::Split { a, b, .. } => node = if side { b } else { a },
                Layout::Pane(_) => return,
            }
        }
        if let Layout::Split { ratio, .. } = node
            && value.is_finite()
        {
            *ratio = value.clamp(0.08, 0.92);
        }
    }

    /// The same panes stacked: every side-by-side split laid one above the other (same tree, so
    /// its dividers address the same splits). Shown while a page beside the panes needs room.
    pub fn stacked(&self) -> Layout {
        match self {
            Layout::Pane(id) => Layout::Pane(*id),
            Layout::Split { ratio, a, b, .. } => Layout::Split {
                dir: SplitDir::Vertical,
                ratio: *ratio,
                a: Box::new(a.stacked()),
                b: Box::new(b.stacked()),
            },
        }
    }

    /// Has panes side by side.
    pub fn has_columns(&self) -> bool {
        match self {
            Layout::Pane(_) => false,
            Layout::Split { dir, a, b, .. } => *dir == SplitDir::Horizontal || a.has_columns() || b.has_columns(),
        }
    }

    /// The pane after (or before) `current` in reading order, wrapping around.
    pub fn neighbor(&self, current: PaneId, forward: bool) -> PaneId {
        let panes = self.panes();
        let idx = panes.iter().position(|p| *p == current).unwrap_or(0);
        let n = panes.len();
        panes[if forward {
            (idx + 1) % n
        } else {
            (idx + n - 1) % n
        }]
    }
}

fn split_rect(rect: Rect, dir: SplitDir, ratio: f32) -> (Rect, Rect, Rect) {
    let ratio = if ratio.is_finite() { ratio.clamp(0.05, 0.95) } else { 0.5 };
    let half = DIVIDER / 2.0;
    match dir {
        SplitDir::Horizontal => {
            let x = (rect.left() + rect.width() * ratio).round();
            let a_max = (x - half).clamp(rect.left(), rect.right());
            let b_min = (x + half).clamp(a_max, rect.right());
            (
                Rect::from_min_max(rect.min, pos2(a_max, rect.bottom())),
                Rect::from_min_max(pos2(a_max, rect.top()), pos2(b_min, rect.bottom())),
                Rect::from_min_max(pos2(b_min, rect.top()), rect.max),
            )
        }
        SplitDir::Vertical => {
            let y = (rect.top() + rect.height() * ratio).round();
            let a_max = (y - half).clamp(rect.top(), rect.bottom());
            let b_min = (y + half).clamp(a_max, rect.bottom());
            (
                Rect::from_min_max(rect.min, pos2(rect.right(), a_max)),
                Rect::from_min_max(pos2(rect.left(), a_max), pos2(rect.right(), b_min)),
                Rect::from_min_max(pos2(rect.left(), b_min), rect.max),
            )
        }
    }
}

/// Ratio for a divider dragged to `pos`.
pub fn ratio_at(divider: &Divider, pos: Pos2) -> f32 {
    let p = divider.parent;
    match divider.dir {
        SplitDir::Horizontal => (pos.x - p.left()) / p.width().max(1.0),
        SplitDir::Vertical => (pos.y - p.top()) / p.height().max(1.0),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tab_dropped_beside_a_pane_becomes_a_split() {
        // Tab A: 1 | 2. Tab B (3 over 4) dropped left of pane 2.
        let mut a = Layout::Pane(1);
        a.split(1, 2, SplitDir::Horizontal);
        let mut b = Layout::Pane(3);
        b.split(3, 4, SplitDir::Vertical);
        assert!(a.insert(2, b.clone(), SplitDir::Horizontal, true));
        assert_eq!(a.panes(), [1, 3, 4, 2]);
        // Below pane 1.
        let mut c = Layout::Pane(1);
        assert!(c.insert(1, Layout::Pane(9), SplitDir::Vertical, false));
        assert_eq!(c.panes(), [1, 9]);
        assert!(matches!(c, Layout::Split { dir: SplitDir::Vertical, .. }));
        assert!(!c.insert(42, Layout::Pane(5), SplitDir::Vertical, false));
    }

    use super::*;

    #[test]
    fn split_remove_and_arrange() {
        let mut l = Layout::Pane(1);
        assert!(l.split(1, 2, SplitDir::Horizontal));
        assert!(l.split(2, 3, SplitDir::Vertical));
        assert_eq!(l.panes(), [1, 2, 3]);
        let (panes, dividers) = l.arrange(Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)));
        assert_eq!(panes.len(), 3);
        assert_eq!(dividers.len(), 2);
        assert!(panes[0].1.right() <= 48.0 && panes[1].1.left() >= 52.0);
        assert!(panes[1].1.bottom() <= 48.0 && panes[2].1.top() >= 52.0);

        l.set_ratio(&dividers[1].path, 0.25);
        let (panes, _) = l.arrange(Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)));
        assert!(panes[1].1.bottom() < 25.0);

        assert_eq!(l.neighbor(3, true), 1);
        assert_eq!(l.neighbor(1, false), 3);
        assert!(l.remove(2));
        assert_eq!(l.panes(), [1, 3]);
        assert!(l.remove(1));
        assert_eq!(l, Layout::Pane(3));
        assert!(!l.remove(3), "last pane is not removed");
    }

    #[test]
    fn stacked_lays_columns_as_rows_with_the_same_dividers() {
        let mut l = Layout::Pane(1);
        l.split(1, 2, SplitDir::Horizontal);
        l.split(2, 3, SplitDir::Vertical);
        assert!(l.has_columns());
        let s = l.stacked();
        assert!(!s.has_columns());
        assert_eq!(s.panes(), [1, 2, 3]);
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let (panes, dividers) = s.arrange(area);
        // One column, top to bottom, each the whole width.
        assert!(panes.iter().all(|(_, r)| r.width() == 100.0));
        assert!(panes[0].1.bottom() <= panes[1].1.top() && panes[1].1.bottom() <= panes[2].1.top());
        // Its dividers address the same splits as the side-by-side layout's.
        let (_, original) = l.arrange(area);
        assert_eq!(dividers.iter().map(|d| d.path.clone()).collect::<Vec<_>>(), original.iter().map(|d| d.path.clone()).collect::<Vec<_>>());
        assert!(!Layout::Pane(4).has_columns());
    }

    #[test]
    fn nan_ratio_and_tiny_area_never_corrupt_layout() {
        let mut l = Layout::Pane(1);
        l.split(1, 2, SplitDir::Horizontal);
        l.set_ratio(&[], f32::NAN);
        l.set_ratio(&[], f32::INFINITY);
        let tiny = Rect::from_min_max(pos2(0.0, 0.0), pos2(2.0, 2.0));
        let (panes, dividers) = l.arrange(tiny);
        for (_, r) in panes {
            assert!(r.width().is_finite() && r.width() >= 0.0);
            assert!(r.height().is_finite() && r.height() >= 0.0);
        }
        for d in dividers {
            assert!(d.rect.width().is_finite() && d.rect.width() >= 0.0);
        }
    }
}
