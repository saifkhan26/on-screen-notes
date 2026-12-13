//! New media beside the selection. A picture, GIF or video dropped,
//! pasted or inserted while one is selected comes in at that one's
//! height (or width) and lands right next to it, instead of at its own
//! size wherever it fell — so a row of references grows one even piece
//! at a time. Or it stacks: the same height (or width), centred on top
//! of it. What it matches and where it goes are settings
//! (`AppConfig::beside_fit`, `beside_side`), saved with the config.
//!
//! A row that reaches the edge of the view goes on below, under its
//! start, as text does (`AppConfig::beside_wrap`): nothing already placed
//! moves, and the row can be added to without going back to pack it.
//!
//! Pure geometry: `place` says how to scale and move the new objects;
//! the app picks the selected object they go beside and applies it.
//! `Landing` is what a slide remembers of where that was, for pictures
//! sent to it while it isn't open or nothing on it is selected.

use serde::{Deserialize, Serialize};

use crate::tools::arrange::{in_way, Bounds};

/// What a new object takes from the selected picture, GIF or video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BesideFit {
    /// Nothing: it comes in at its own size, where it was dropped.
    Off,
    /// Its height, so the two sit in a row.
    #[default]
    SameHeight,
    /// Its width.
    SameWidth,
}

/// Which side of the selected object a new one lands on — or on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BesideSide {
    Left,
    #[default]
    Right,
    /// On top of it, centred: the same height (or width), neither side.
    Stack,
}

impl BesideFit {
    pub const ALL: [BesideFit; 3] = [BesideFit::Off, BesideFit::SameHeight, BesideFit::SameWidth];

    pub fn label(self) -> &'static str {
        match self {
            BesideFit::Off => "Off",
            BesideFit::SameHeight => "Same height",
            BesideFit::SameWidth => "Same width",
        }
    }
}

impl BesideSide {
    /// In the order the settings show them: left, on it, right.
    pub const ALL: [BesideSide; 3] = [BesideSide::Left, BesideSide::Stack, BesideSide::Right];

    pub fn label(self) -> &'static str {
        match self {
            BesideSide::Left => "Left",
            BesideSide::Right => "Right",
            BesideSide::Stack => "Stack",
        }
    }
}

/// How many places a slide remembers (`Landing`).
const SPOTS: usize = 32;

/// Where pictures sent to a slide go on from, kept with the slide while
/// the app runs: the last ones put on it or let go of by going elsewhere,
/// as the boxes they filled. A box is enough to know one by — indices
/// change with every edit — and one that was moved or deleted since just
/// isn't found, so the one before it is used.
#[derive(Debug, Clone, Default)]
pub struct Landing {
    /// Oldest first.
    spots: Vec<Bounds>,
    /// The view its rows last ended at the edge of (see `rows_view`).
    view: Option<Bounds>,
}

impl Landing {
    /// The next picture sent goes beside the one filling `b`.
    pub fn note(&mut self, b: Bounds) {
        self.spots.retain(|s| !same_box(s, &b));
        if self.spots.len() >= SPOTS {
            self.spots.remove(0);
        }
        self.spots.push(b);
    }

    /// The user let go of the selection: the next one sent goes beside
    /// nothing.
    pub fn forget(&mut self) {
        self.spots.clear();
    }

    /// The latest place that still has one of `media` in it.
    pub fn spot(&self, media: &[Bounds]) -> Option<Bounds> {
        self.spots.iter().rev().find_map(|s| media.iter().find(|m| same_box(s, m)).copied())
    }

    /// The view whose edge ends a row with `anchor` in it: the one now,
    /// `view` — unless it is a close-up of a picture or so, which says
    /// nothing of how wide rows should be. Then the last one that wasn't,
    /// so looking closely at one between two sends does not leave a
    /// column of single pictures.
    pub fn rows_view(&mut self, view: Bounds, anchor: Bounds) -> Bounds {
        let wide = |v: &Bounds| len(*v, 0) >= 2.0 * len(anchor, 0);
        if wide(&view) {
            self.view = Some(view);
            return view;
        }
        self.view.filter(|v| wide(v) && across(*v, anchor)).unwrap_or(view)
    }
}

fn len(b: Bounds, ax: usize) -> f32 {
    b[ax + 2] - b[ax]
}

/// Whether two boxes are the same one, but for rounding.
fn same_box(a: &Bounds, b: &Bounds) -> bool {
    let tol = 1e-3 * (len(*a, 0).abs() + len(*a, 1).abs()) + 1e-3;
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

/// Whether `a` and `b` share some of the canvas's width.
fn across(a: Bounds, b: Bounds) -> bool {
    a[0] < b[2] && a[2] > b[0]
}

/// Whether the tops of `a` and `b` are level, as in one row.
fn level(a: Bounds, b: Bounds) -> bool {
    (a[1] - b[1]).abs() <= 0.2 * len(a, 1).min(len(b, 1))
}

/// Of the selected media boxes, the one new objects go beside: the
/// furthest out on `side` — where rows go on below (`rows`), of the
/// lowest row, so a whole block selected is added to at its end. A stack
/// goes on the last one, which the app makes the topmost (`selected` in
/// paint order).
pub fn anchor(selected: impl Iterator<Item = Bounds>, side: BesideSide, rows: bool) -> Option<Bounds> {
    let mut selected: Vec<Bounds> = selected.collect();
    if rows && side != BesideSide::Stack {
        let lowest = selected.iter().copied().reduce(|a, b| if b[1] > a[1] { b } else { a })?;
        selected.retain(|b| level(*b, lowest));
    }
    selected.into_iter().reduce(|a, b| {
        let further = match side {
            BesideSide::Right => b[2] > a[2],
            BesideSide::Left => b[0] < a[0],
            BesideSide::Stack => true,
        };
        if further { b } else { a }
    })
}

/// The similarity `(a, b)` — every point `p` goes to `a · p + b`, see
/// `Shape::transform` — that sizes new objects whose media spans
/// `incoming` the way `fit` says to match `anchor`, and sets them on
/// `side` of it, tops level. Where that spot is taken by one of
/// `obstacles` (the layer's other media), they slide further out until
/// clear; with `view` (a canvas box), a row that would go past its edge
/// goes on below instead (`next_in_rows`). A stack is centred on `anchor`
/// instead, over whatever is there: lying on it is the point. `px` is one
/// screen pixel in canvas units: boxes only a hair into each other are
/// not in each other's way (see `in_way`). `None` when `fit` is off or
/// either box has no size.
pub fn place(incoming: Bounds, anchor: Bounds, fit: BesideFit, side: BesideSide, view: Option<Bounds>, obstacles: &[Bounds], px: f32) -> Option<(f32, [f32; 2])> {
    let ax = match fit {
        BesideFit::Off => return None,
        BesideFit::SameHeight => 1,
        BesideFit::SameWidth => 0,
    };
    let s = len(anchor, ax) / len(incoming, ax);
    if !s.is_finite() || s <= 0.0 || len(incoming, 1 - ax) <= 0.0 {
        return None;
    }
    let size = [len(incoming, 0) * s, len(incoming, 1) * s];
    let to = |x: f32, y: f32| Some((s, [x - s * incoming[0], y - s * incoming[1]]));
    if side == BesideSide::Stack {
        let (cx, cy) = ((anchor[0] + anchor[2]) * 0.5, (anchor[1] + anchor[3]) * 0.5);
        return to(cx - size[0] * 0.5, cy - size[1] * 0.5);
    }
    // Leftwards is rightwards in a mirror.
    let left = side == BesideSide::Left;
    let seen = |b: Bounds| if left { [-b[2], b[1], -b[0], b[3]] } else { b };
    let anchor = seen(anchor);
    let obstacles: Vec<Bounds> = obstacles.iter().map(|b| seen(*b)).collect();
    let [x, y] = match view {
        Some(v) => next_in_rows(size, anchor, ax, seen(v), &obstacles, px),
        None => [clear_of(&obstacles, anchor[2], anchor[1], size, px), anchor[1]],
    };
    to(if left { -x - size[0] } else { x }, y)
}

/// The first place at or right of `x` where a box of `size` with its top
/// at `y` has none of `boxes` in its way.
fn clear_of(boxes: &[Bounds], mut x: f32, y: f32, [w, h]: [f32; 2], px: f32) -> f32 {
    // Those at its height: few of a big board, so what follows is quick.
    let band: Vec<Bounds> = boxes.iter().copied().filter(|b| in_way(*b, [x, y, x + w, y + h], 1, px)).collect();
    // Each pass jumps past every box in the way, never back, so a box
    // passed once is never met again.
    for _ in 0..=band.len() {
        match band.iter().filter(|b| in_way(**b, [x, y, x + w, y + h], 0, px)).map(|b| b[2]).reduce(f32::max) {
            Some(past) => x = past,
            None => break,
        }
    }
    x
}

/// Where the next box of `size` goes after `anchor` in rows that end at
/// `view`'s right edge: beside it, or — that being past the edge — under
/// the start of its row, below the tallest in it, past any already there,
/// and so on down. Of a row longer than the view only what shows counts,
/// so the next one starts in sight too; with none of it in sight, rows
/// are as wide as the view. A row takes two whatever the view: pictures
/// nearly as wide as it would make a column otherwise. `ax` is the axis
/// `size` matches `anchor` on: only pictures of about its size there are
/// of its row, so a tall one at the row's start is not.
fn next_in_rows(size: [f32; 2], anchor: Bounds, ax: usize, view: Bounds, boxes: &[Bounds], px: f32) -> [f32; 2] {
    let [w, h] = size;
    let alike = |b: &Bounds| level(*b, anchor) && (0.6..=1.6).contains(&(len(*b, ax) / len(anchor, ax)));
    let mut near: Vec<Bounds> = boxes.iter().copied().filter(|b| alike(b) && !same_box(b, &anchor)).collect();
    near.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // From the anchor out both ways, over gaps of up to half its height.
    let gap = 0.5 * len(anchor, 1);
    let (mut row, mut from, mut to) = (vec![anchor], anchor[0], anchor[2]);
    let (before, after): (Vec<Bounds>, Vec<Bounds>) = near.into_iter().partition(|b| b[0] <= anchor[0]);
    for b in before.into_iter().rev().chain(after) {
        if b[2] >= from - gap && b[0] <= to + gap {
            (from, to) = (from.min(b[0]), to.max(b[2]));
            row.push(b);
        }
    }
    let alone = row.len() == 1;

    // Half of it in the view or more is in sight: a view moved by a hair
    // does not start the next row a picture in.
    let shows = |b: &&Bounds| b[2].min(view[2]) - b[0].max(view[0]) >= 0.5 * len(**b, 0);
    let in_sight: Vec<Bounds> = row.iter().filter(shows).copied().collect();
    let (row, edge) = if in_sight.is_empty() { (row, from + len(view, 0)) } else { (in_sight, view[2]) };
    let edge = edge + px;
    let start = row.iter().fold(f32::MAX, |x, b| x.min(b[0]));
    let beside = clear_of(boxes, anchor[2], anchor[1], size, px);
    if beside + w <= edge || (alone && beside == anchor[2]) {
        return [beside, anchor[1]];
    }
    let mut y = row.iter().fold(f32::MIN, |y, b| y.max(b[3]));
    for _ in 0..=boxes.len() {
        let x = clear_of(boxes, start, y, size, px);
        if x == start || x + w <= edge {
            return [x, y];
        }
        // This row is full: down past the first in it to end.
        let full = [start, y, edge.max(start + w), y + h];
        match boxes.iter().filter(|b| in_way(**b, full, 0, px) && in_way(**b, full, 1, px)).map(|b| b[3]).filter(|b| *b > y).reduce(f32::min) {
            Some(below) => y = below,
            None => break,
        }
    }
    [start, y]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply((a, b): (f32, [f32; 2]), r: Bounds) -> Bounds {
        [a * r[0] + b[0], a * r[1] + b[1], a * r[2] + b[0], a * r[3] + b[1]]
    }

    #[track_caller]
    fn assert_near(got: Bounds, want: Bounds) {
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3), "{got:?} is not {want:?}");
    }

    const PIC: Bounds = [100.0, 50.0, 300.0, 200.0]; // 200 × 150
    const BIG: Bounds = [-500.0, -400.0, 1500.0, 600.0]; // 2000 × 1000

    #[test]
    fn same_height_lands_beside_with_tops_level() {
        let right = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Right, None, &[PIC], 1.0).unwrap();
        assert_near(apply(right, BIG), [300.0, 50.0, 600.0, 200.0]);
        let left = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Left, None, &[PIC], 1.0).unwrap();
        assert_near(apply(left, BIG), [-200.0, 50.0, 100.0, 200.0]);
    }

    #[test]
    fn same_width_matches_the_width() {
        let p = place(BIG, PIC, BesideFit::SameWidth, BesideSide::Right, None, &[], 1.0).unwrap();
        assert_near(apply(p, BIG), [300.0, 50.0, 500.0, 150.0]);
        assert_eq!(place(BIG, PIC, BesideFit::Off, BesideSide::Right, None, &[], 1.0), None);
        // Something with no height cannot be given one.
        assert_eq!(place([0.0, 5.0, 10.0, 5.0], PIC, BesideFit::SameHeight, BesideSide::Right, None, &[], 1.0), None);
    }

    #[test]
    fn it_slides_past_whatever_already_sits_there() {
        // A row: the selected picture, then two more edge to edge (the
        // first a hair into it, as PureRef boards are), a gap too narrow
        // for the new one, and one more.
        let row = [PIC, [299.5, 50.0, 400.0, 200.0], [400.0, 60.0, 450.0, 190.0], [700.0, 0.0, 800.0, 100.0]];
        let p = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Right, None, &row, 1.0).unwrap();
        assert_near(apply(p, BIG), [800.0, 50.0, 1100.0, 200.0]);
        // Leftwards, past the row's first picture only.
        let p = place(BIG, row[1], BesideFit::SameHeight, BesideSide::Left, None, &row, 1.0).unwrap();
        assert_near(apply(p, BIG), [-200.0, 50.0, 100.0, 200.0]);
        // A row above or below, not in the way, is passed by.
        let p = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Right, None, &[PIC, [300.0, 200.0, 600.0, 400.0]], 1.0).unwrap();
        assert_near(apply(p, BIG), [300.0, 50.0, 600.0, 200.0]);
    }

    #[test]
    fn a_stack_lies_centred_on_the_picture_at_its_height_or_width() {
        // Same height: as tall as it, centred across it.
        let p = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Stack, None, &[PIC], 1.0).unwrap();
        assert_near(apply(p, BIG), [50.0, 50.0, 350.0, 200.0]);
        // Same width: as wide as it, centred down it.
        let p = place(BIG, PIC, BesideFit::SameWidth, BesideSide::Stack, None, &[PIC], 1.0).unwrap();
        assert_near(apply(p, BIG), [100.0, 75.0, 300.0, 175.0]);
        // Whatever else is there does not push it off.
        let p = place(BIG, PIC, BesideFit::SameHeight, BesideSide::Stack, None, &[PIC, [0.0, 0.0, 400.0, 300.0]], 1.0).unwrap();
        assert_near(apply(p, BIG), [50.0, 50.0, 350.0, 200.0]);
        assert_eq!(place(BIG, PIC, BesideFit::Off, BesideSide::Stack, None, &[], 1.0), None);
    }

    #[test]
    fn a_stack_goes_on_the_last_one() {
        let boxes = [[0.0, 0.0, 10.0, 10.0], [50.0, 0.0, 60.0, 10.0], [-20.0, 30.0, 5.0, 40.0]];
        assert_eq!(anchor(boxes.into_iter(), BesideSide::Stack, false), Some(boxes[2]));
    }

    #[test]
    fn an_old_config_side_still_reads() {
        for (text, side) in [("Left", BesideSide::Left), ("Right", BesideSide::Right), ("Stack", BesideSide::Stack)] {
            assert_eq!(ron::from_str::<BesideSide>(text).unwrap(), side);
        }
    }

    #[test]
    fn the_anchor_is_the_one_furthest_out() {
        let boxes = [[0.0, 0.0, 10.0, 10.0], [50.0, 0.0, 60.0, 10.0], [-20.0, 30.0, 5.0, 40.0]];
        assert_eq!(anchor(boxes.into_iter(), BesideSide::Right, false), Some(boxes[1]));
        assert_eq!(anchor(boxes.into_iter(), BesideSide::Left, false), Some(boxes[2]));
        assert_eq!(anchor(std::iter::empty(), BesideSide::Right, false), None);
    }

    /// `n` boxes `w` × 100 edge to edge from `x`, tops at `y`.
    fn row(x: f32, y: f32, w: f32, n: usize) -> Vec<Bounds> {
        (0..n).map(|i| [x + w * i as f32, y, x + w * (i + 1) as f32, y + 100.0]).collect()
    }

    /// Add `n` pictures `w` × 100 one after another, each beside the one
    /// before, on `side`, in rows that end at `view`'s edge.
    fn add(boxes: &mut Vec<Bounds>, n: usize, w: f32, side: BesideSide, view: Bounds) {
        for _ in 0..n {
            let last = *boxes.last().unwrap();
            let new = [0.0, 0.0, w, 100.0];
            let p = place(new, last, BesideFit::SameHeight, side, Some(view), boxes, 1.0).unwrap();
            boxes.push(apply(p, new));
        }
    }

    const VIEW: Bounds = [0.0, 0.0, 1000.0, 600.0];

    #[test]
    fn a_full_row_goes_on_below_under_its_start() {
        let mut boxes = row(100.0, 50.0, 200.0, 1);
        add(&mut boxes, 9, 200.0, BesideSide::Right, VIEW);
        // 100 … 900 fits four; the rest in rows of four under them.
        let want: Vec<Bounds> = [row(100.0, 50.0, 200.0, 4), row(100.0, 150.0, 200.0, 4), row(100.0, 250.0, 200.0, 2)].concat();
        for (got, want) in boxes.iter().zip(want) {
            assert_near(*got, want);
        }
    }

    #[test]
    fn leftwards_rows_go_on_below_under_their_right_end() {
        let mut boxes = row(700.0, 50.0, 200.0, 1);
        add(&mut boxes, 5, 200.0, BesideSide::Left, VIEW);
        assert_near(boxes[3], [100.0, 50.0, 300.0, 150.0]);
        assert_near(boxes[4], [700.0, 150.0, 900.0, 250.0]);
        assert_near(boxes[5], [500.0, 150.0, 700.0, 250.0]);
    }

    #[test]
    fn a_row_already_past_the_edge_goes_on_below_what_shows_of_it() {
        // Thirty in one long row, as before rows ended anywhere.
        let next = |view: Bounds, n: usize| {
            let mut boxes = row(100.0, 50.0, 200.0, 30);
            add(&mut boxes, n, 200.0, BesideSide::Right, view);
            *boxes.last().unwrap()
        };
        // The view on its start, or its middle: under there.
        assert_near(next(VIEW, 1), [100.0, 150.0, 300.0, 250.0]);
        assert_near(next([2050.0, 0.0, 3050.0, 600.0], 1), [2100.0, 150.0, 2300.0, 250.0]);
        assert_near(next([2050.0, 0.0, 3050.0, 600.0], 5), [2100.0, 250.0, 2300.0, 350.0]);
        // Moved by less than half a picture: still under its start.
        assert_near(next([160.0, 0.0, 1160.0, 600.0], 1), [100.0, 150.0, 300.0, 250.0]);
        // On its far end: to the edge first, then under what shows.
        let end = [5480.0, 0.0, 6480.0, 600.0];
        assert_near(next(end, 1), [6100.0, 50.0, 6300.0, 150.0]);
        assert_near(next(end, 2), [5500.0, 150.0, 5700.0, 250.0]);
        // Out of sight altogether: under its start.
        assert_near(next([0.0, 0.0, 90.0, 600.0], 1), [100.0, 150.0, 300.0, 250.0]);
    }

    #[test]
    fn a_row_takes_two_however_wide_they_are() {
        let mut boxes = row(50.0, 0.0, 900.0, 1);
        add(&mut boxes, 4, 900.0, BesideSide::Right, VIEW);
        assert_near(boxes[1], [950.0, 0.0, 1850.0, 100.0]);
        assert_near(boxes[2], [50.0, 100.0, 950.0, 200.0]);
        assert_near(boxes[3], [950.0, 100.0, 1850.0, 200.0]);
        assert_near(boxes[4], [50.0, 200.0, 950.0, 300.0]);
    }

    #[test]
    fn rows_below_go_past_what_is_there() {
        // The row under a full one has two in it: after them. Full: the
        // one under that. Something tall at its start: past it.
        let full = row(100.0, 50.0, 200.0, 4);
        let end = full[3];
        let after = |more: Vec<Bounds>| {
            let boxes = [full.clone(), more].concat();
            let new = [0.0, 0.0, 200.0, 100.0];
            apply(place(new, end, BesideFit::SameHeight, BesideSide::Right, Some(VIEW), &boxes, 1.0).unwrap(), new)
        };
        assert_near(after(row(100.0, 150.0, 200.0, 2)), [500.0, 150.0, 700.0, 250.0]);
        assert_near(after(row(100.0, 150.0, 200.0, 4)), [100.0, 250.0, 300.0, 350.0]);
        assert_near(after(vec![[100.0, 150.0, 250.0, 550.0]]), [250.0, 150.0, 450.0, 250.0]);
    }

    #[test]
    fn a_tall_picture_before_a_row_is_not_of_it() {
        // Rows built up right of a poster, tops level: the next one starts
        // under the row's first, not under the poster.
        let poster = [-300.0, 50.0, 100.0, 650.0];
        let boxes = [vec![poster], row(100.0, 50.0, 200.0, 4)].concat();
        let new = [0.0, 0.0, 200.0, 100.0];
        let p = place(new, boxes[4], BesideFit::SameHeight, BesideSide::Right, Some(VIEW), &boxes, 1.0).unwrap();
        assert_near(apply(p, new), [100.0, 150.0, 300.0, 250.0]);
    }

    #[test]
    fn same_width_rows_go_below_their_tallest() {
        let boxes = [[100.0, 0.0, 500.0, 300.0], [500.0, 0.0, 900.0, 200.0]];
        let new = [0.0, 0.0, 400.0, 100.0];
        let p = place(new, boxes[1], BesideFit::SameWidth, BesideSide::Right, Some(VIEW), &boxes, 1.0).unwrap();
        assert_near(apply(p, new), [100.0, 300.0, 500.0, 400.0]);
    }

    #[test]
    fn rows_out_of_sight_are_as_wide_as_the_view() {
        // The user looks elsewhere on the slide.
        let mut boxes = row(5000.0, 50.0, 200.0, 1);
        add(&mut boxes, 5, 200.0, BesideSide::Right, VIEW);
        assert_near(boxes[4], [5800.0, 50.0, 6000.0, 150.0]);
        assert_near(boxes[5], [5000.0, 150.0, 5200.0, 250.0]);
    }

    #[test]
    fn a_close_up_does_not_narrow_the_rows() {
        let mut l = Landing::default();
        let anchor = [700.0, 50.0, 900.0, 150.0];
        let close = [680.0, 0.0, 920.0, 150.0];
        assert_eq!(l.rows_view(close, anchor), close, "nothing wider seen yet");
        assert_eq!(l.rows_view(VIEW, anchor), VIEW);
        assert_eq!(l.rows_view(close, anchor), VIEW);
        // Another view wide enough is taken, narrower or not.
        let half = [400.0, 0.0, 950.0, 300.0];
        assert_eq!(l.rows_view(half, anchor), half);
        // Rows elsewhere have nothing to do with the view kept.
        let far = [5000.0, 50.0, 5200.0, 150.0];
        let close_far = [4990.0, 0.0, 5210.0, 150.0];
        assert_eq!(l.rows_view(close_far, far), close_far);
    }

    #[test]
    fn a_slide_remembers_where_pictures_go_on() {
        let boxes = row(0.0, 0.0, 200.0, 3);
        let mut l = Landing::default();
        assert_eq!(l.spot(&boxes), None);
        l.note(boxes[0]);
        l.note(boxes[1]);
        l.note(boxes[2]);
        assert_eq!(l.spot(&boxes), Some(boxes[2]));
        // The last one deleted (or moved): the one before it.
        assert_eq!(l.spot(&boxes[..2]), Some(boxes[1]));
        assert_eq!(l.spot(&[]), None);
        // Picked again, the first is the latest.
        l.note(boxes[0]);
        assert_eq!(l.spot(&boxes), Some(boxes[0]));
        l.forget();
        assert_eq!(l.spot(&boxes), None);
        for i in 0..100 {
            l.note([i as f32 * 10.0, 0.0, i as f32 * 10.0 + 5.0, 5.0]);
        }
        assert_eq!(l.spots.len(), SPOTS);
    }

    #[test]
    fn a_block_selected_goes_on_at_the_end_of_its_last_row() {
        let block = [row(0.0, 0.0, 200.0, 4), row(0.0, 100.0, 200.0, 2)].concat();
        assert_eq!(anchor(block.iter().copied(), BesideSide::Right, true), Some(block[5]));
        assert_eq!(anchor(block.iter().copied(), BesideSide::Left, true), Some(block[4]));
        assert_eq!(anchor(block.iter().copied(), BesideSide::Right, false), Some(block[3]));
    }

    /// A board far bigger than any real one: one more is placed in no
    /// time (it is worked out once per picture put on, never per frame).
    #[test]
    fn a_huge_board_is_quick() {
        let boxes: Vec<Bounds> = (0..100).flat_map(|r| row(0.0, r as f32 * 100.0, 20.0, 50)).collect();
        let new = [0.0, 0.0, 20.0, 100.0];
        let t = std::time::Instant::now();
        let p = place(new, boxes[49], BesideFit::SameHeight, BesideSide::Right, Some(VIEW), &boxes, 1.0).unwrap();
        assert_near(apply(p, new), [0.0, 10000.0, 20.0, 10100.0]);
        assert!(t.elapsed().as_millis() < 250, "{:?}", t.elapsed());
    }
}
