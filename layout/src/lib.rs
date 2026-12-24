// SPDX-License-Identifier: GPL-3.0-or-later
//! The panes of a tab, as a tree.
//!
//! A tab is either one pane or a split into two halves, and each half is again
//! a pane or a split:
//!
//! ```text
//!   +-------+-------+         Split(Right)
//!   |       |   2   |         /          \
//!   |   1   +-------+     Pane(1)    Split(Down)
//!   |       |   3   |                /         \
//!   +-------+-------+            Pane(2)     Pane(3)
//! ```
//!
//! The tree only knows shares, not pixels. [`Layout::arrange`] turns it into
//! rectangles for a window of a given size, so windows of different sizes can
//! show the same tab.
//!
//! What a pane is, is left open: a layout file has one full of commands to
//! run, and the daemon turns it into one full of running panes.

use serde::{Deserialize, Serialize};

/// The smallest share that dragging or a shortcut can give to one half.
const MIN_RATIO: f32 = 0.05;
/// How much a shortcut moves a divider, as a share of the split.
const STEP: f32 = 0.05;

/// Where the second half of a split is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// Beside the first one.
    Right,
    /// Below the first one.
    Down,
}

/// A direction on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Right,
            Self::Up | Self::Down => Axis::Down,
        }
    }

    /// Whether it leads to larger coordinates.
    fn is_forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

/// The tree. See the documentation of this crate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Layout<T> {
    /// A single pane.
    Pane(T),
    /// Two halves.
    Split(Box<Split<T>>),
}

/// Two halves with a divider between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split<T> {
    axis: Axis,
    /// The share of the first half, from 0 to 1.
    ratio: f32,
    first: Layout<T>,
    second: Layout<T>,
}

/// A rectangle, in whatever unit the caller uses.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A line between two halves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    /// Names the split for [`Layout::set_ratio`].
    pub index: usize,
    /// Where the second half is.
    pub axis: Axis,
    /// The line itself.
    pub line: Rect,
    /// Everything it divides.
    pub whole: Rect,
}

/// Where everything is in a window.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement<T> {
    /// The panes, first halves before second ones.
    pub panes: Vec<(T, Rect)>,
    /// The lines between them.
    pub dividers: Vec<Divider>,
}

impl<T> Layout<T> {
    /// Joins two layouts. `ratio` is the share of the first.
    pub fn split(axis: Axis, ratio: f32, first: Self, second: Self) -> Self {
        Self::Split(Box::new(Split { axis, ratio: limit(ratio), first, second }))
    }

    /// Replaces every pane, for example a command by the pane that runs it.
    ///
    /// # Errors
    ///
    /// Gives the first error of `change`.
    pub fn try_map<U, E>(self, change: &mut impl FnMut(T) -> Result<U, E>) -> Result<Layout<U>, E> {
        Ok(match self {
            Self::Pane(pane) => Layout::Pane(change(pane)?),
            Self::Split(split) => {
                let Split { axis, ratio, first, second } = *split;
                Layout::split(axis, ratio, first.try_map(change)?, second.try_map(change)?)
            }
        })
    }

    /// All panes, first halves before second ones.
    pub fn panes(&self) -> Vec<&T> {
        match self {
            Self::Pane(pane) => vec![pane],
            Self::Split(split) => {
                let mut panes = split.first.panes();
                panes.extend(split.second.panes());
                panes
            }
        }
    }

    /// The split with a number. The numbers go from the outside in.
    fn nth_split(&mut self, index: &mut usize) -> Option<&mut Split<T>> {
        let Self::Split(split) = self else { return None };
        if *index == 0 {
            return Some(split);
        }
        *index -= 1;
        // The borrow checker does not see that the first call borrows nothing
        // when it finds nothing, so ask the first half for its size instead.
        let in_first = split.first.panes().len() - 1;
        if *index < in_first {
            split.first.nth_split(index)
        } else {
            *index -= in_first;
            split.second.nth_split(index)
        }
    }

    /// Moves a divider, named by [`Divider::index`].
    pub fn set_ratio(&mut self, divider: usize, ratio: f32) {
        if let Some(split) = self.nth_split(&mut { divider }) {
            split.ratio = limit(ratio);
        }
    }
}

impl<T: Copy + PartialEq> Layout<T> {
    /// Splits a pane in half and puts another one in the second half.
    pub fn split_pane(&mut self, pane: T, axis: Axis, new: T) {
        match self {
            Self::Pane(found) if *found == pane => {
                *self = Self::split(axis, 0.5, Self::Pane(pane), Self::Pane(new));
            }
            Self::Pane(_) => {}
            Self::Split(split) => {
                split.first.split_pane(pane, axis, new);
                split.second.split_pane(pane, axis, new);
            }
        }
    }

    /// Takes a pane out. Its neighbour gets the space.
    ///
    /// Returns what is left, with the pane that should get the focus, or `None`
    /// if there was no other pane.
    pub fn remove(self, pane: T) -> Option<(Self, T)> {
        let Self::Split(split) = self else { return None };
        let Split { axis, ratio, first, second } = *split;
        if first == Self::Pane(pane) {
            let next = *second.panes()[0];
            return Some((second, next));
        }
        if second == Self::Pane(pane) {
            let next = **first.panes().last()?;
            return Some((first, next));
        }
        if first.panes().contains(&&pane) {
            let (first, next) = first.remove(pane)?;
            return Some((Self::split(axis, ratio, first, second), next));
        }
        let (second, next) = second.remove(pane)?;
        Some((Self::split(axis, ratio, first, second), next))
    }

    /// Calculates where everything is in `area`.
    ///
    /// Dividers are one `pixel` thick, and every edge is a multiple of `pixel`
    /// away from the corner, because text between two pixels looks blurred.
    pub fn arrange(&self, area: Rect, pixel: f64) -> Arrangement<T> {
        let mut result = Arrangement { panes: Vec::new(), dividers: Vec::new() };
        self.arrange_into(area, pixel, &mut result);
        result
    }

    fn arrange_into(&self, area: Rect, pixel: f64, result: &mut Arrangement<T>) {
        let split = match self {
            Self::Pane(pane) => {
                result.panes.push((*pane, area));
                return;
            }
            Self::Split(split) => split,
        };
        let length = match split.axis {
            Axis::Right => area.width,
            Axis::Down => area.height,
        };
        let share = (length - pixel) * f64::from(split.ratio);
        let share = ((share / pixel).round() * pixel).max(0.0);
        let rest = (length - pixel - share).max(0.0);
        let (first, line, second) = match split.axis {
            Axis::Right => (
                Rect { width: share, ..area },
                Rect { x: area.x + share, width: pixel, ..area },
                Rect { x: area.x + share + pixel, width: rest, ..area },
            ),
            Axis::Down => (
                Rect { height: share, ..area },
                Rect { y: area.y + share, height: pixel, ..area },
                Rect { y: area.y + share + pixel, height: rest, ..area },
            ),
        };
        // The same order as in `nth_split`: this split, then the first half.
        let index = result.dividers.len();
        result.dividers.push(Divider { index, axis: split.axis, line, whole: area });
        split.first.arrange_into(first, pixel, result);
        split.second.arrange_into(second, pixel, result);
    }

    /// The pane next to `pane` in a direction: of all that touch its edge, the
    /// one that shares most of it.
    pub fn neighbour(&self, pane: T, direction: Direction) -> Option<T> {
        // The unit does not matter here, only what is next to what.
        let area = Rect { x: 0.0, y: 0.0, width: 1e6, height: 1e6 };
        let panes = self.arrange(area, 1.0).panes;
        let from = panes.iter().find(|(other, _)| *other == pane)?.1;
        let shared = |to: Rect| match direction.axis() {
            Axis::Right => (from.y + from.height).min(to.y + to.height) - from.y.max(to.y),
            Axis::Down => (from.x + from.width).min(to.x + to.width) - from.x.max(to.x),
        };
        let touches = |to: Rect| {
            let gap = match direction {
                Direction::Left => from.x - (to.x + to.width),
                Direction::Right => to.x - (from.x + from.width),
                Direction::Up => from.y - (to.y + to.height),
                Direction::Down => to.y - (from.y + from.height),
            };
            (gap - 1.0).abs() < 0.5 && shared(to) > 0.0
        };
        let beside = panes.iter().filter(|(_, to)| touches(*to));
        // On a tie, `max_by` takes the last; reversed, that is the first.
        beside.rev().max_by(|a, b| shared(a.1).total_cmp(&shared(b.1))).map(|(pane, _)| *pane)
    }

    /// Moves the nearest divider beside a pane in a direction: the one at its
    /// right or lower edge, or if there is none, the one at the opposite edge.
    /// So the arrow always points to where the divider goes, as in tmux.
    pub fn grow(&mut self, pane: T, direction: Direction) {
        let step = if direction.is_forward() { STEP } else { -STEP };
        let axis = direction.axis();
        if !self.move_divider(pane, axis, step, true) {
            self.move_divider(pane, axis, step, false);
        }
    }

    /// Moves the innermost divider on `axis` that has the pane in its first or
    /// second half. Returns false if there is none.
    fn move_divider(&mut self, pane: T, axis: Axis, step: f32, pane_is_first: bool) -> bool {
        let Self::Split(split) = self else { return false };
        let in_first = split.first.panes().contains(&&pane);
        let half = if in_first { &mut split.first } else { &mut split.second };
        if !half.panes().contains(&&pane) {
            return false;
        }
        if half.move_divider(pane, axis, step, pane_is_first) {
            return true;
        }
        let found = split.axis == axis && in_first == pane_is_first;
        if found {
            split.ratio = limit(split.ratio + step);
        }
        found
    }
}

/// Keeps both halves visible, whatever arrives from outside.
fn limit(ratio: f32) -> f32 {
    if ratio.is_nan() { 0.5 } else { ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, width: 101.0, height: 61.0 };

    /// The picture in the documentation of this crate.
    fn example() -> Layout<u32> {
        let mut layout = Layout::Pane(1);
        layout.split_pane(1, Axis::Right, 2);
        layout.split_pane(2, Axis::Down, 3);
        layout
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    #[test]
    fn splits_share_the_space_and_leave_room_for_dividers() {
        let arranged = example().arrange(AREA, 1.0);
        assert_eq!(
            arranged.panes,
            [
                (1, rect(0.0, 0.0, 50.0, 61.0)),
                (2, rect(51.0, 0.0, 50.0, 30.0)),
                (3, rect(51.0, 31.0, 50.0, 30.0)),
            ]
        );
        let lines: Vec<_> = arranged.dividers.iter().map(|d| (d.index, d.line)).collect();
        assert_eq!(lines, [(0, rect(50.0, 0.0, 1.0, 61.0)), (1, rect(51.0, 30.0, 50.0, 1.0))]);
    }

    #[test]
    fn edges_lie_on_physical_pixels() {
        let pixel = 1.0 / 1.25;
        let mut layout = example();
        layout.set_ratio(0, 0.333);
        layout.set_ratio(1, 0.777);
        for (_, rect) in layout.arrange(rect(0.0, 0.0, 800.0, 600.0), pixel).panes {
            for edge in [rect.x, rect.y] {
                let pixels = edge / pixel;
                assert!((pixels - pixels.round()).abs() < 1e-6, "{edge}");
            }
        }
    }

    #[test]
    fn every_divider_can_be_moved_by_its_number() {
        let mut layout = example();
        layout.split_pane(1, Axis::Down, 4);
        layout.split_pane(3, Axis::Right, 5);
        for index in 0..4 {
            let mut moved = layout.clone();
            moved.set_ratio(index, 0.25);
            let Divider { axis, line, whole, .. } = moved.arrange(AREA, 1.0).dividers[index];
            let share = match axis {
                Axis::Right => (line.x - whole.x) / whole.width,
                Axis::Down => (line.y - whole.y) / whole.height,
            };
            assert!((share - 0.25).abs() < 0.03, "divider {index} is at {share}");
        }
        layout.set_ratio(99, 0.1);
        layout.set_ratio(0, f32::NAN);
        assert_eq!(layout.arrange(AREA, 1.0).dividers[0].line.x, 50.0);
    }

    #[test]
    fn a_removed_pane_leaves_its_space_to_the_neighbour() {
        let (layout, next) = example().remove(2).expect("others are left");
        assert_eq!((layout.panes(), next), (vec![&1, &3], 3));
        let (layout, next) = layout.remove(3).expect("one is left");
        assert_eq!((layout.clone(), next), (Layout::Pane(1), 1));
        assert_eq!(layout.remove(1), None);

        let (layout, next) = example().remove(1).expect("others are left");
        assert_eq!((layout.panes(), next), (vec![&2, &3], 2));
    }

    #[test]
    fn the_focus_moves_to_what_is_beside() {
        let layout = example();
        assert_eq!(layout.neighbour(1, Direction::Right), Some(2));
        assert_eq!(layout.neighbour(2, Direction::Left), Some(1));
        assert_eq!(layout.neighbour(3, Direction::Left), Some(1));
        assert_eq!(layout.neighbour(2, Direction::Down), Some(3));
        assert_eq!(layout.neighbour(3, Direction::Up), Some(2));
        assert_eq!(layout.neighbour(1, Direction::Left), None);
        assert_eq!(layout.neighbour(2, Direction::Up), None);

        // The larger neighbour wins.
        let mut layout = example();
        layout.set_ratio(1, 0.2);
        assert_eq!(layout.neighbour(1, Direction::Right), Some(3));
    }

    #[test]
    fn resizing_moves_the_divider_where_the_arrow_points() {
        let first_ratio = |layout: &Layout<u32>, index: usize| {
            let Divider { axis, line, whole, .. } = layout.arrange(AREA, 1.0).dividers[index];
            if axis == Axis::Right { line.x / whole.width } else { line.y / whole.height }
        };
        // Pane 1 has the divider at its right, pane 3 at its left.
        for pane in [1, 3] {
            let mut layout = example();
            let before = first_ratio(&layout, 0);
            layout.grow(pane, Direction::Right);
            assert!(first_ratio(&layout, 0) > before);
            layout.grow(pane, Direction::Left);
            layout.grow(pane, Direction::Left);
            assert!(first_ratio(&layout, 0) < before);
        }
        // There is nothing above or below pane 1.
        let mut layout = example();
        layout.grow(1, Direction::Down);
        assert_eq!(layout, example());
        // However long the key is held, both halves stay visible.
        (0..100).for_each(|_| layout.grow(2, Direction::Down));
        assert!(first_ratio(&layout, 1) < 0.96);
    }

    #[test]
    fn commands_turn_into_panes() {
        let plan = Layout::split(Axis::Right, 0.3, Layout::Pane("vim"), Layout::Pane("make"));
        let mut next = 0;
        let running = plan.clone().try_map(&mut |_| {
            next += 1;
            Ok::<_, ()>(next)
        });
        let wanted = Layout::split(Axis::Right, 0.3, Layout::Pane(1), Layout::Pane(2));
        assert_eq!(running, Ok(wanted));
        assert_eq!(
            plan.try_map(&mut |name| if name == "vim" { Ok(1) } else { Err(name) }),
            Err("make")
        );
    }
}
