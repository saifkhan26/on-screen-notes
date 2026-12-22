//! Select tool: pick objects on the active layer, then move, resize or
//! rotate them through a frame with handles.
//!
//! Nothing here writes to the canvas while a gesture is in flight. The
//! gesture only produces an [`Affine`]; the renderer previews the
//! selected objects through it, and `end` bakes it in with one
//! `Canvas::transform_objects` call (one undo step). That is the same
//! preview-then-commit split the Shift+Space layer gesture uses.
//!
//! A selection being moved lines up with the objects around it (smart
//! guides, `tools::guides`) unless Alt is held or they are switched off.
//!
//! On a slide that takes no edits (locked) the tool only picks
//! (`SelectState::view_only`): a click selects, a box selects, and a drag
//! from something that would move pans the view instead (`Gesture::Grab`,
//! panned by the app). Nothing on the slide changes but the active layer.
//!
//! One arrow selected by itself has no frame but three handles: either end,
//! which can be dragged onto an object or off it (`canvas::arrow`), and the
//! middle, which bends it. Dragging the line of an attached arrow bends it
//! too: it cannot go anywhere else.
//!
//! Coordinates are canvas-local throughout. Sizes that should look the
//! same at any zoom (handle size, click slop) are given in screen pixels
//! and divided by the canvas zoom where they are used.

use crate::canvas::affine::Affine;
use crate::canvas::arrow;
use crate::canvas::canvas::{agree, shape_bounds, shape_bounds_turned, ArrowEnd, Canvas, Hold, Layer};
use crate::canvas::hit::{self, CanvasHit, ObjRef, Selection};
use crate::canvas::shape::{Obb, Shape};
use crate::tools::guides::{Bounds, Guides};
use std::collections::HashSet;

/// How close (screen px) a click must land to an object to pick it.
const CLICK_SLOP_PX: f32 = 6.0;
/// Pointer travel (screen px) before a press on an object turns into a
/// move. Keeps a tap with a slightly wobbly pen from nudging things.
pub const DRAG_SLOP_PX: f32 = 4.0;
/// Grab radius (screen px) around a handle.
const HANDLE_GRAB_PX: f32 = 11.0;
/// Smallest width / height (screen px) of the selection frame. Twice
/// the grab radius on each side of the centre, so an object's middle is
/// always clear of every handle.
const MIN_FRAME_PX: f32 = 44.0;
/// Distance (screen px) of the rotate knob above the frame's top edge.
pub const ROTATE_STEM_PX: f32 = 28.0;
/// Smallest factor a resize may shrink to. Stops a drag through the
/// anchor from collapsing or mirroring the selection.
const MIN_SCALE: f32 = 0.02;
/// How close (screen px) a moved selection's edge or middle comes to
/// another object's before the smart guides line them up.
const GUIDE_REACH_PX: f32 = 6.0;
/// Rotation snap while Shift is held.
const ROTATE_SNAP: f32 = std::f32::consts::PI / 12.0;
/// Gaps narrower than this (screen px) between a group's members are
/// inside its outline in the selection, as in the groups highlight.
const GROUP_BRIDGE_PX: f32 = 12.0;
/// A bent arrow's middle dragged this near (screen px) to where it runs
/// by itself goes back to that.
const UNBEND_PX: f32 = 6.0;
/// An arrow shorter than this (screen px) shows no middle handle: it would
/// sit on the other two.
const MIDDLE_MIN_PX: f32 = 56.0;

/// One of the grab points on the selection frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// Resize handle at `(x, y)` on the frame, each of −1, 0 or 1 in the
    /// frame's own axes. Both non-zero is a corner; one zero is a side.
    /// Both keep the selection's proportions while `keep_proportions` is
    /// on; off, a corner stretches both ways and a side along one axis.
    Scale { x: i8, y: i8 },
    Rotate,
    /// Either end of an arrow selected by itself.
    End(ArrowEnd),
    /// Its middle.
    Bend,
}

/// What the pointer is doing between pen-down and pen-up.
#[derive(Debug, Clone, Copy)]
pub enum Gesture {
    /// Rubber-band box. `click_target` is an object the press landed on
    /// that only gets selected if the pointer never travels — see
    /// `SelectState::begin` for which objects are treated that way.
    Marquee { start: [f32; 2], cur: [f32; 2], click_target: Option<CanvasHit> },
    Move { start: [f32; 2], cur: [f32; 2] },
    /// `frame` is the selection frame as it stood at pen-down; the
    /// resize is measured against it for the whole gesture. `stretch`:
    /// the proportions may change (taken at pen-down, see `begin_gesture`).
    Resize { x: i8, y: i8, frame: Obb, cur: [f32; 2], stretch: bool },
    Rotate { frame: Obb, start: [f32; 2], cur: [f32; 2] },
    /// One end of the arrow at `index` goes where the pointer is, or onto
    /// what is there.
    MoveEnd { index: usize, end: ArrowEnd, start: [f32; 2], cur: [f32; 2] },
    /// The arrow at `index` bends as far as the pointer goes.
    Bend { index: usize, start: [f32; 2], cur: [f32; 2] },
    /// `view_only`: a press on what a drag would move. The app pans the
    /// view while it drags; let go where it pressed, it was a click, which
    /// selects `click_target` (`None`: the selection stays as it is).
    Grab { click_target: Option<CanvasHit> },
}

/// What is under the pointer, for the cursor hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    Nothing,
    Handle(Handle),
    /// Inside the selection frame — a drag here moves the selection.
    Selection,
    /// Over an unselected object.
    Object,
}

/// Everything the overlay needs to draw the selection chrome, in
/// canvas-local coordinates.
pub struct Chrome {
    /// Frame corners: top-left, top-right, bottom-right, bottom-left.
    pub frame: Option<[[f32; 2]; 4]>,
    pub handles: Vec<([f32; 2], Handle)>,
    /// `(top-edge midpoint, knob centre)` of the rotate handle.
    pub rotate_stem: Option<([f32; 2], [f32; 2])>,
    /// Rubber-band box `[x0, y0, x1, y1]`.
    pub marquee: Option<[f32; 4]>,
    /// The outline round each group in the selection, when the selection
    /// is more than one group: groups show inside the frame. Closed loops
    /// round the group's members (`cover::outline`), gaps narrower than
    /// `GROUP_BRIDGE_PX` on screen bridged.
    pub groups: Vec<Vec<[f32; 2]>>,
    /// The corners of each selected object's own box, when two or more
    /// are selected: what is in the selection and what only sits inside
    /// its frame tells apart.
    pub objects: Vec<[[f32; 2]; 4]>,
    /// Smart guides the moving selection lines up on: each from one end
    /// to the other.
    pub guides: Vec<[[f32; 2]; 2]>,
    /// The line of the one arrow selected, in place of a frame.
    pub arrow: Vec<[f32; 2]>,
    /// What the arrow end being dragged would hold on to, let go now.
    pub target: Option<Hold>,
}

/// An arrow while one of its handles is dragged.
struct ArrowDrag {
    shape: Shape,
    middle: Option<[f32; 2]>,
    hold: Option<Hold>,
    bend: Option<[f32; 2]>,
}

#[derive(Default)]
pub struct SelectState {
    pub sel: Selection,
    pub gesture: Option<Gesture>,
    /// Shift state for the current frame, pushed in by the app: adds to
    /// / removes from the selection on click, snaps rotation.
    pub shift: bool,
    /// Alt state, likewise: a click takes just the object under the
    /// pointer, not the group it is in; held while moving, the smart
    /// guides let go.
    pub alt: bool,
    /// Smart guides on (the settings' switch), pushed in by the app.
    pub guides_on: bool,
    /// Resizing keeps the selection's proportions (the settings' switch,
    /// on by default), pushed in by the app.
    pub keep_proportions: bool,
    /// The selection only moves, with no handles to resize or turn it:
    /// other things are picked with it (the pins window's pins), which
    /// move along. Pushed in by the app each frame.
    pub move_only: bool,
    /// Arrow ends attach to the objects they are put on (the toolbar's
    /// magnet), pushed in by the app. The Arrow tool goes by it too.
    pub arrow_snap: bool,
    /// The slide takes no edits (locked, or a locked slide window): the
    /// tool only picks, with no handles, and never moves, resizes, turns
    /// or turns a plate into a picture. Pushed in by the app each frame.
    pub view_only: bool,
    /// What the selection being moved can line up with, taken when the
    /// move began.
    guides: Option<Guides>,
    /// Which canvas / layer / object counts `sel` was made against. Its
    /// indices mean nothing once any of these change.
    bound: (usize, usize, usize, usize),
    /// Esc, or a press on nothing, let go of the selection (or of none):
    /// see `let_go`.
    released: bool,
}

impl SelectState {
    /// Nothing selected; arrow ends attach to objects or not.
    pub fn attaching(arrow_snap: bool) -> Self {
        Self { arrow_snap, ..Default::default() }
    }

    /// What the next `sync` with these drops only because the window goes
    /// elsewhere — another tool, slide or layer: the slide and layer the
    /// selection is on, as the app may remember it. `None` when nothing
    /// is dropped, or the objects there changed under it (`canvas` gives
    /// a slide by number).
    pub fn leaving<'a>(&self, tool_active: bool, canvas_idx: usize, canvas: impl Fn(usize) -> Option<&'a Canvas>) -> Option<(usize, usize)> {
        if self.sel.is_empty() {
            return None;
        }
        let (slide, li, ..) = self.bound;
        let was = canvas(slide)?;
        let now = canvas(canvas_idx).map(|c| Self::binding(canvas_idx, c));
        if tool_active && now == Some(self.bound) {
            return None;
        }
        let there = was.layers.get(li).map(|l| (slide, li, l.strokes.len(), l.shapes.len()));
        (there == Some(self.bound)).then_some((slide, li))
    }

    /// The layer of slide `idx` (`canvas`) something is selected on now,
    /// if it is there.
    pub fn picked_on(&self, idx: usize, canvas: &Canvas) -> Option<usize> {
        (!self.sel.is_empty() && Self::binding(idx, canvas) == self.bound).then_some(self.bound.1)
    }

    /// Whether the user let go of everything on purpose (Esc, a click on
    /// nothing) since this was last asked. Not yet while a box is drawn:
    /// it may pick something.
    pub fn let_go(&mut self) -> bool {
        self.gesture.is_none() && std::mem::take(&mut self.released) && self.sel.is_empty()
    }

    /// Called once per frame before input is dispatched. Drops the
    /// selection when the Select tool is not active, or when the canvas,
    /// the active layer or the number of objects on it changed since the
    /// selection was made (another tool drew, an undo removed something,
    /// the user switched slide…) — its indices would point at the wrong
    /// objects.
    pub fn sync(&mut self, tool_active: bool, canvas_idx: usize, canvas: &Canvas) {
        let now = Self::binding(canvas_idx, canvas);
        if !tool_active || now != self.bound {
            self.sel.clear();
            self.gesture = None;
        }
        self.bound = now;
    }

    /// Accept the canvas as it is now as the state `sel` refers to. Call
    /// after an edit that changed the object counts *and* fixed up `sel`
    /// to match (delete, duplicate, paste, capture).
    pub fn rebind(&mut self, canvas_idx: usize, canvas: &Canvas) {
        self.bound = Self::binding(canvas_idx, canvas);
    }

    /// `rebind` for changes made from inside this tool, which is only
    /// ever handed the canvas the last `sync` was for.
    fn rebind_here(&mut self, canvas: &Canvas) {
        self.bound = Self::binding(self.bound.0, canvas);
    }

    fn binding(canvas_idx: usize, canvas: &Canvas) -> (usize, usize, usize, usize) {
        let li = canvas.active_layer;
        let (n_strokes, n_shapes) = canvas
            .layers
            .get(li)
            .map_or((0, 0), |l| (l.strokes.len(), l.shapes.len()));
        (canvas_idx, li, n_strokes, n_shapes)
    }

    /// `obj` and, unless Alt is held, everything grouped with it.
    fn reach(&self, layer: &Layer, obj: ObjRef) -> Vec<ObjRef> {
        if self.alt { vec![obj] } else { layer.with_group(obj) }
    }

    /// Select `obj` (and its group) and nothing else.
    fn take_only(&mut self, layer: &Layer, obj: ObjRef) {
        let all = self.reach(layer, obj);
        self.sel.clear();
        for o in all {
            self.sel.insert(o);
        }
    }

    /// Shift+click: `obj` (and its group) leaves the selection if `obj`
    /// is in it, else joins it.
    fn toggle_taken(&mut self, layer: &Layer, obj: ObjRef) {
        let was = self.sel.contains(obj);
        for o in self.reach(layer, obj) {
            if self.sel.contains(o) == was {
                self.sel.toggle(o);
            }
        }
    }

    /// Cancel an in-flight gesture, or — if there is none — drop the
    /// selection. One `Esc` backs out one level.
    pub fn cancel(&mut self) {
        self.guides = None;
        if self.gesture.take().is_none() {
            self.sel.clear();
            self.released = true;
        }
    }

    // ---- frame -----------------------------------------------------------

    /// The box the handles sit on. A lone rectangle, ellipse, image or
    /// text label keeps its own orientation, so its frame turns with
    /// it. Anything else (strokes, lines, several objects) gets the box
    /// around everything selected, turned by the turn they share (see
    /// `Shape::turn`) — so a group, or strokes, turned with the knob or
    /// the quarter-turn buttons keep a turned frame — and upright when
    /// they share none.
    pub fn frame(&self, layer: &Layer, zoom: f32) -> Option<Obb> {
        if self.sel.is_empty() { return None; }
        let mut frame = match (self.sel.strokes.as_slice(), self.sel.shapes.as_slice()) {
            ([], [i]) => match layer.shapes.get(*i)? {
                s @ (Shape::Rect { stroke_width, .. } | Shape::Ellipse { stroke_width, .. }) => {
                    let mut o = s.obb();
                    o.half[0] += stroke_width * 0.5;
                    o.half[1] += stroke_width * 0.5;
                    o
                }
                s @ (Shape::Raster { .. } | Shape::Text { .. }) => s.obb(),
                s if s.turn() != 0.0 => turned_frame(shape_bounds_turned(s, s.turn()), s.turn()),
                s => aabb_frame(shape_bounds(s)),
            },
            _ if self.shared_turn(layer) != 0.0 => {
                let angle = self.shared_turn(layer);
                let strokes = self.sel.strokes.iter().filter_map(|&i| layer.strokes.get(i)?.bounds_turned(angle));
                let shapes = self.sel.shapes.iter().filter_map(|&i| Some(shape_bounds_turned(layer.shapes.get(i)?, angle)));
                let b = strokes.chain(shapes).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
                turned_frame(b, angle)
            }
            _ => {
                let mut bb: Option<[f32; 4]> = None;
                let mut grow = |b: [f32; 4]| {
                    bb = Some(match bb {
                        None => b,
                        Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
                    });
                };
                for &i in &self.sel.strokes {
                    if let Some(b) = layer.strokes.get(i).and_then(|s| s.bounds()) { grow(b); }
                }
                for &i in &self.sel.shapes {
                    if let Some(s) = layer.shapes.get(i) { grow(shape_bounds(s)); }
                }
                aabb_frame(bb?)
            }
        };
        // Never let the frame get smaller than `MIN_FRAME_PX` on screen.
        // Around a thin stroke or a dot the handles would otherwise sit
        // right on the ink, and pressing the object to drag it would
        // grab a resize handle instead. (It also keeps the extent away
        // from zero, which resizing divides by.)
        let min_half = MIN_FRAME_PX * 0.5 / zoom.max(1e-3);
        frame.half[0] = frame.half[0].max(min_half);
        frame.half[1] = frame.half[1].max(min_half);
        Some(frame)
    }

    /// Whether the side handles are offered. Keeping proportions, a side
    /// scales the whole selection evenly, which any selection can take.
    /// Otherwise a side stretches along one axis, so they show only where
    /// that can be stored (`stretchable`).
    fn side_handles(&self, layer: &Layer) -> bool {
        self.keep_proportions || self.stretchable(layer)
    }

    /// Whether the selection can be stretched (its proportions changed)
    /// exactly: a single shape stretches along its own sides, and strokes
    /// / lines / arrows / unrotated boxes stretch along the canvas axes.
    /// Text has one font size for both axes, and a box turned relative to
    /// the frame would have to shear, so those selections always keep
    /// their proportions.
    fn stretchable(&self, layer: &Layer) -> bool {
        let shape = |i: &usize| layer.shapes.get(*i);
        if self.sel.strokes.is_empty() && self.sel.shapes.len() == 1 {
            return !matches!(shape(&self.sel.shapes[0]), Some(Shape::Text { .. }) | None);
        }
        // A box lined up with the frame (a quarter turn off is lined up
        // too) stretches along its own sides.
        let angle = self.shared_turn(layer);
        let lined_up = |r: f32| {
            let k = (r - angle) / std::f32::consts::FRAC_PI_2;
            (k - k.round()).abs() < 1e-3
        };
        self.sel.shapes.iter().all(|i| match shape(i) {
            Some(Shape::Rect { rotation, .. })
            | Some(Shape::Ellipse { rotation, .. })
            | Some(Shape::Raster { rotation, .. }) => lined_up(*rotation),
            Some(Shape::Line { .. }) | Some(Shape::Arrow { .. }) => true,
            Some(Shape::Text { .. }) | None => false,
        })
    }

    /// The turn every selected object shares (`Shape::turn`), or 0 when
    /// they share none.
    fn shared_turn(&self, layer: &Layer) -> f32 {
        let strokes = self.sel.strokes.iter().filter_map(|&i| layer.strokes.get(i)).map(|s| s.turn);
        let mut turns = strokes.chain(self.sel.shapes.iter().filter_map(|&i| layer.shapes.get(i)).map(|s| s.turn()));
        let Some(first) = turns.next() else { return 0.0 };
        if turns.all(|t| (t - first).abs() < 1e-4) { first } else { 0.0 }
    }

    // ---- one arrow ---------------------------------------------------------

    /// The index of the arrow that is the whole selection.
    fn lone_arrow(&self, layer: &Layer) -> Option<usize> {
        let [i] = self.sel.shapes[..] else { return None };
        (self.sel.strokes.is_empty() && matches!(layer.shapes.get(i), Some(Shape::Arrow { .. }))).then_some(i)
    }

    /// What an arrow end put at `p` holds on to. With Alt the very spot
    /// under the pointer, whether or not ends attach by themselves.
    pub fn arrow_hold(&self, p: [f32; 2], canvas: &Canvas) -> Option<Hold> {
        (self.arrow_snap || self.alt).then(|| canvas.arrow_target(p, 1.0 / canvas.zoom.max(1e-3), self.alt)).flatten()
    }

    /// The arrow whose end or middle is being dragged, as it would be let
    /// go now. `None` until the pointer has travelled.
    fn arrow_drag(&self, canvas: &Canvas) -> Option<ArrowDrag> {
        let li = canvas.active_layer;
        let zoom = canvas.zoom.max(1e-3);
        let travelled = |s: [f32; 2], c: [f32; 2]| (c[0] - s[0]).hypot(c[1] - s[1]) >= DRAG_SLOP_PX / zoom;
        match self.gesture? {
            Gesture::MoveEnd { index, end, start, cur } if travelled(start, cur) => {
                let (mut from, mut to, r, _) = canvas.arrow_ends(li, index)?;
                let Some(Shape::Arrow { a, b, .. }) = canvas.layers.get(li)?.shapes.get(index) else { return None };
                let found = self.arrow_hold(cur, canvas);
                let held = |bind: Option<arrow::Bind>| bind.and_then(|b| canvas.hold_of(b));
                let hold = match end {
                    ArrowEnd::Start => agree(found, held(r.to), cur, *b).0,
                    ArrowEnd::Tip => agree(held(r.from), found, *a, cur).1,
                };
                let put = hold.map_or(arrow::End::Free(cur), |h| arrow::End::On(h.body, h.at));
                match end {
                    ArrowEnd::Start => from = put,
                    ArrowEnd::Tip => to = put,
                }
                let (shape, middle) = canvas.arrow_between(li, index, &from, &to, r.bend)?;
                Some(ArrowDrag { shape, middle, hold, bend: r.bend })
            }
            Gesture::Bend { index, start, cur } if travelled(start, cur) => {
                let (from, to, r, width) = canvas.arrow_ends(li, index)?;
                let mid = arrow::route(r.kind, &from, &to, r.bend, width).mid?;
                let p = [mid[0] + cur[0] - start[0], mid[1] + cur[1] - start[1]];
                let bend = arrow::bend_to(r.kind, &from, &to, width, p, UNBEND_PX / zoom);
                let (shape, middle) = canvas.arrow_between(li, index, &from, &to, bend)?;
                Some(ArrowDrag { shape, middle, hold: None, bend })
            }
            _ => None,
        }
    }

    /// The arrow being dragged by a handle, to draw in place of its own:
    /// `(layer, index, arrow)`.
    pub fn arrow_preview(&self, canvas: &Canvas) -> Option<(usize, usize, Shape)> {
        let (Gesture::MoveEnd { index, .. } | Gesture::Bend { index, .. }) = self.gesture? else { return None };
        Some((canvas.active_layer, index, self.arrow_drag(canvas)?.shape))
    }

    /// The line and handles of the arrow at `i`, moved by `m`.
    fn arrow_chrome(&self, out: &mut Chrome, canvas: &Canvas, i: usize, m: &Affine) {
        let li = canvas.active_layer;
        let drag = self.arrow_drag(canvas);
        out.target = drag.as_ref().and_then(|d| d.hold);
        let now = drag.map(|d| (d.shape, d.middle)).or_else(|| {
            let (from, to, r, _) = canvas.arrow_ends(li, i)?;
            let (mut shape, middle) = canvas.arrow_between(li, i, &from, &to, r.bend)?;
            shape.apply_affine(m);
            Some((shape, middle.map(|p| m.apply(p))))
        });
        let Some((shape, middle)) = now else { return };
        let Some(line) = shape.arrow_line().map(std::borrow::Cow::into_owned) else { return };
        if !self.view_only {
            let (a, b) = (line[0], line[line.len() - 1]);
            out.handles.push((a, Handle::End(ArrowEnd::Start)));
            out.handles.push((b, Handle::End(ArrowEnd::Tip)));
            let length: f32 = line.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
            if let Some(p) = middle.filter(|_| length * canvas.zoom >= MIDDLE_MIN_PX) {
                out.handles.push((p, Handle::Bend));
            }
        }
        out.arrow = line;
    }

    // ---- gesture → transform ----------------------------------------------

    /// The transform the in-flight gesture would apply, or `None` when
    /// there is no gesture, it is a marquee, or it has not moved far
    /// enough to count.
    pub fn preview_affine(&self, zoom: f32) -> Option<Affine> {
        let zoom = zoom.max(1e-3);
        let m = match self.gesture? {
            Gesture::Marquee { .. } | Gesture::Grab { .. } | Gesture::MoveEnd { .. } | Gesture::Bend { .. } => return None,
            Gesture::Move { start, cur } => {
                let d = [cur[0] - start[0], cur[1] - start[1]];
                if (d[0] * d[0] + d[1] * d[1]).sqrt() < DRAG_SLOP_PX / zoom { return None; }
                match self.live_guides() {
                    Some(g) => Affine::translate(g.snap(d, GUIDE_REACH_PX / zoom).d),
                    None => Affine::translate(d),
                }
            }
            Gesture::Rotate { frame, start, cur } => {
                let c = frame.center;
                let angle_to = |p: [f32; 2]| (p[1] - c[1]).atan2(p[0] - c[0]);
                let mut angle = angle_to(cur) - angle_to(start);
                if self.shift {
                    // Snap the *resulting* orientation, so a frame that
                    // is already turned lands on 0°, 15°, 30°… rather
                    // than on its old angle plus a multiple of 15°.
                    let target = ((frame.angle + angle) / ROTATE_SNAP).round() * ROTATE_SNAP;
                    angle = target - frame.angle;
                }
                Affine::rotate_about(c, angle)
            }
            Gesture::Resize { x, y, frame, cur, stretch } => {
                let [hw, hh] = frame.half;
                let q = frame.to_local(cur);
                // The handle opposite the one being dragged stays put (for
                // a side, the middle of the opposite side).
                let anchor = [-(x as f32) * hw, -(y as f32) * hh];
                // How far the pointer has taken each axis the handle pulls.
                let along_x = || ((q[0] - anchor[0]) / (2.0 * x as f32 * hw)).max(MIN_SCALE);
                let along_y = || ((q[1] - anchor[1]) / (2.0 * y as f32 * hh)).max(MIN_SCALE);
                let (sx, sy) = match (x != 0, y != 0) {
                    (true, true) if stretch => (along_x(), along_y()),
                    (true, true) => {
                        // Corner: project the pointer onto the frame's
                        // diagonal so the resize stays proportional however
                        // the pointer wanders off it.
                        let diag = [2.0 * x as f32 * hw, 2.0 * y as f32 * hh];
                        let s = ((q[0] - anchor[0]) * diag[0] + (q[1] - anchor[1]) * diag[1])
                            / (diag[0] * diag[0] + diag[1] * diag[1]);
                        let s = s.max(MIN_SCALE);
                        (s, s)
                    }
                    (true, false) if stretch => (along_x(), 1.0),
                    (true, false) => (along_x(), along_x()),
                    (false, _) if stretch => (1.0, along_y()),
                    (false, _) => (along_y(), along_y()),
                };
                // Into the frame's own axes, scale about the anchor, and
                // back out.
                Affine::translate([-frame.center[0], -frame.center[1]])
                    .then(Affine::rotate_about([0.0, 0.0], -frame.angle))
                    .then(Affine::scale_about(anchor, sx, sy))
                    .then(Affine::rotate_about([0.0, 0.0], frame.angle))
                    .then(Affine::translate(frame.center))
            }
        };
        (!m.is_identity()).then_some(m)
    }

    // ---- chrome + hit-testing of the chrome --------------------------------

    /// Frame, handles and marquee as they should be drawn right now —
    /// i.e. with the in-flight gesture applied.
    pub fn chrome(&self, canvas: &Canvas) -> Chrome {
        let mut out = Chrome {
            frame: None,
            handles: Vec::new(),
            rotate_stem: None,
            marquee: None,
            groups: Vec::new(),
            objects: Vec::new(),
            guides: Vec::new(),
            arrow: Vec::new(),
            target: None,
        };
        if let Some(Gesture::Marquee { start, cur, .. }) = self.gesture {
            out.marquee = Some([
                start[0].min(cur[0]), start[1].min(cur[1]),
                start[0].max(cur[0]), start[1].max(cur[1]),
            ]);
        }
        let Some(layer) = canvas.layers.get(canvas.active_layer) else { return out };
        let zoom = canvas.zoom.max(1e-3);
        // A resize or rotate is measured against the frame it started
        // from; a move just carries the current frame along.
        let base = match self.gesture {
            Some(Gesture::Resize { frame, .. }) | Some(Gesture::Rotate { frame, .. }) => Some(frame),
            _ => self.frame(layer, zoom),
        };
        let Some(base) = base else { return out };
        let m = self.preview_affine(zoom).unwrap_or(Affine::IDENTITY);
        if let (Some(Gesture::Move { start, cur }), Some(g)) = (self.gesture, self.live_guides()) {
            if !m.is_identity() {
                out.guides = g.snap([cur[0] - start[0], cur[1] - start[1]], GUIDE_REACH_PX / zoom).lines;
            }
        }
        if let Some(i) = self.lone_arrow(layer).filter(|_| !self.move_only) {
            self.arrow_chrome(&mut out, canvas, i, &m);
            return out;
        }
        let c = base.corners().map(|p| m.apply(p));
        out.frame = Some(c);
        for members in self.group_members(layer) {
            let boxes: Vec<egui::Rect> =
                members.iter().map(|b| egui::Rect::from_min_max(egui::pos2(b[0], b[1]), egui::pos2(b[2], b[3]))).collect();
            for l in crate::canvas::cover::outline(&boxes, GROUP_BRIDGE_PX / zoom) {
                out.groups.push(l.into_iter().map(|p| m.apply([p.x, p.y])).collect());
            }
        }
        out.objects = self.object_corners(layer, &m);
        if self.move_only || self.view_only {
            return out;
        }

        let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let corners = [(-1, -1), (1, -1), (1, 1), (-1, 1)];
        for (p, (x, y)) in c.iter().zip(corners) {
            out.handles.push((*p, Handle::Scale { x, y }));
        }
        if self.side_handles(layer) {
            let sides = [(0, -1), (1, 0), (0, 1), (-1, 0)];
            for (k, (x, y)) in sides.into_iter().enumerate() {
                out.handles.push((mid(c[k], c[(k + 1) % 4]), Handle::Scale { x, y }));
            }
        }
        // Rotate knob: straight out from the middle of the top edge.
        let top = mid(c[0], c[1]);
        let center = mid(c[0], c[2]);
        let out_dir = [top[0] - center[0], top[1] - center[1]];
        let len = (out_dir[0] * out_dir[0] + out_dir[1] * out_dir[1]).sqrt().max(1e-6);
        let stem = ROTATE_STEM_PX / zoom;
        let knob = [top[0] + out_dir[0] / len * stem, top[1] + out_dir[1] / len * stem];
        out.rotate_stem = Some((top, knob));
        out.handles.push((knob, Handle::Rotate));
        out
    }

    /// The boxes of the selected members of each group with objects in
    /// the selection — none when the selection is a single group and
    /// nothing else, which the frame already shows.
    fn group_members(&self, layer: &Layer) -> Vec<Vec<[f32; 4]>> {
        let mut groups: Vec<(u64, Vec<[f32; 4]>)> = Vec::new();
        let mut loose = false;
        let mut add = |g: u64, b: Option<[f32; 4]>| {
            let Some(b) = b else { return };
            if g == 0 {
                loose = true;
                return;
            }
            match groups.iter_mut().find(|(id, _)| *id == g) {
                Some((_, boxes)) => boxes.push(b),
                None => groups.push((g, vec![b])),
            }
        };
        for &i in &self.sel.strokes {
            if let Some(s) = layer.strokes.get(i) { add(s.group, s.bounds()); }
        }
        for &i in &self.sel.shapes {
            if let Some(s) = layer.shapes.get(i) { add(s.group(), Some(shape_bounds(s))); }
        }
        if groups.len() == 1 && !loose {
            return Vec::new();
        }
        groups.into_iter().map(|(_, b)| b).collect()
    }

    /// Each selected object's own box as it shows under the gesture's
    /// transform `m`, when two or more are selected (one object's box is
    /// the frame). A box, an ellipse, a picture or a label keeps its own
    /// turn; ink and lines get the box round them.
    fn object_corners(&self, layer: &Layer, m: &Affine) -> Vec<[[f32; 2]; 4]> {
        if self.sel.strokes.len() + self.sel.shapes.len() < 2 {
            return Vec::new();
        }
        let moving = !m.is_identity();
        let strokes = self.sel.strokes.iter().filter_map(|&i| {
            let b = layer.strokes.get(i)?.bounds()?;
            Some(aabb_frame(b).corners().map(|p| m.apply(p)))
        });
        let shapes = self.sel.shapes.iter().filter_map(|&i| {
            let s = layer.shapes.get(i)?;
            Some(if moving {
                let mut moved = s.clone();
                moved.apply_affine(m);
                moved.obb().corners()
            } else {
                s.obb().corners()
            })
        });
        strokes.chain(shapes).collect()
    }

    /// Handle under `p`, if any. The rotate knob is checked first, then
    /// corners, then sides, so the more specific grab wins where they
    /// crowd together on a small selection.
    fn handle_at(&self, p: [f32; 2], canvas: &Canvas) -> Option<Handle> {
        let reach = HANDLE_GRAB_PX / canvas.zoom.max(1e-3);
        let rank = |h: &Handle| match h {
            Handle::Rotate | Handle::End(_) => 0,
            Handle::Scale { x, y } if *x != 0 && *y != 0 => 1,
            Handle::Scale { .. } | Handle::Bend => 2,
        };
        let mut handles = self.chrome(canvas).handles;
        handles.sort_by_key(|(_, h)| rank(h));
        handles
            .into_iter()
            .find(|(pos, _)| {
                let d = [p[0] - pos[0], p[1] - pos[1]];
                d[0] * d[0] + d[1] * d[1] <= reach * reach
            })
            .map(|(_, h)| h)
    }

    /// Whether `p` is on the selection's frame or inside it. An arrow by
    /// itself has none: the box round it is mostly not the arrow.
    fn inside_frame(&self, p: [f32; 2], layer: &Layer, zoom: f32) -> bool {
        self.lone_arrow(layer).is_none() && self.frame(layer, zoom).is_some_and(|f| {
            let q = f.to_local(p);
            q[0].abs() <= f.half[0] && q[1].abs() <= f.half[1]
        })
    }

    /// On-screen direction (radians, y down) along which resize handle
    /// `(x, y)` pulls, accounting for a turned frame. Lets the app pick
    /// a resize cursor that points the way the handle actually moves.
    pub fn handle_direction(&self, x: i8, y: i8, canvas: &Canvas) -> f32 {
        let frame = match self.gesture {
            Some(Gesture::Resize { frame, .. }) => Some(frame),
            _ => canvas.layers.get(canvas.active_layer).and_then(|l| self.frame(l, canvas.zoom)),
        };
        let Some(f) = frame else { return 0.0 };
        (y as f32 * f.half[1]).atan2(x as f32 * f.half[0]) + f.angle
    }

    /// What a press at `p` would grab — for the cursor hint. Mirrors the
    /// order `begin` decides in. Runs every frame, so it never decodes
    /// an image to check transparency; until an image has been clicked
    /// once its whole box counts.
    /// With `view_only`, `Selection` is what a press would grab to pan
    /// (`grab_at`).
    pub fn hover(&self, p: [f32; 2], canvas: &Canvas) -> Hover {
        let active = canvas.active_layer;
        let Some(layer) = canvas.layers.get(active) else { return Hover::Nothing };
        if let Some(h) = self.handle_at(p, canvas) {
            return Hover::Handle(h);
        }
        let tol = CLICK_SLOP_PX / canvas.zoom.max(1e-3);
        let picked = hit::pick(canvas, p, tol, false);
        if self.view_only {
            return match (self.grab_at(p, canvas, picked), picked) {
                (Some(_), _) => Hover::Selection,
                (None, Some(_)) => Hover::Object,
                (None, None) => Hover::Nothing,
            };
        }
        if let Some(CanvasHit::Object(li, obj)) = picked {
            if li == active && self.sel.contains(obj) { return Hover::Selection; }
            if li == active && !is_raster(canvas, li, obj) { return Hover::Object; }
        }
        if !self.shift && self.inside_frame(p, layer, canvas.zoom) { return Hover::Selection; }
        if picked.is_some() { Hover::Object } else { Hover::Nothing }
    }

    // ---- pen events --------------------------------------------------------

    /// Pen-down. Picks through every visible layer, not just the active
    /// one: whatever is topmost under the pointer wins, and selecting
    /// something on another layer makes that layer the active one (a
    /// selection lives on a single layer). The canvas is only written
    /// to here to make that switch; no object is touched until `end`.
    /// Pen-down at `p`: start a move, resize, rotate or marquee (see
    /// `begin_gesture`), and for a move take what it can line up with.
    pub fn begin(&mut self, p: [f32; 2], canvas: &mut Canvas) {
        self.begin_gesture(p, canvas);
        // An attached arrow stays where it holds on: its line bends.
        if let (Some(Gesture::Move { start, cur }), Some(layer), false) =
            (self.gesture, canvas.layers.get(canvas.active_layer), self.move_only)
        {
            let attached = |i: &usize| layer.shapes[*i].route().is_some_and(arrow::ArrowRoute::is_attached);
            if let Some(index) = self.lone_arrow(layer).filter(attached) {
                self.gesture = Some(Gesture::Bend { index, start, cur });
            }
        }
        self.guides = match self.gesture {
            Some(Gesture::Move { .. }) if self.guides_on => self.make_guides(canvas),
            _ => None,
        };
    }

    /// Move without the smart guides: something the guides do not know
    /// (the pins window's pins) moves along.
    pub fn drop_guides(&mut self) {
        self.guides = None;
    }

    /// The guides while they apply: switched on, and Alt not held.
    fn live_guides(&self) -> Option<&Guides> {
        self.guides.as_ref().filter(|_| !self.alt)
    }

    /// Smart guides for a move of the selection: its box, and the box of
    /// every other object on the shown layers and of each group there
    /// (one the selection is in counts only if it is not moving).
    fn make_guides(&self, canvas: &Canvas) -> Option<Guides> {
        let li = canvas.active_layer;
        let layer = canvas.layers.get(li)?;
        let strokes: HashSet<usize> = self.sel.strokes.iter().copied().collect();
        let shapes: HashSet<usize> = self.sel.shapes.iter().copied().collect();
        // Attached arrows follow whatever the move does, so they neither
        // line up nor are lined up with.
        let follows = |s: &Shape| s.route().is_some_and(arrow::ArrowRoute::is_attached);
        let own: Vec<usize> = self.sel.shapes.iter().copied().filter(|&i| layer.shapes.get(i).is_some_and(|s| !follows(s))).collect();
        let start = crate::canvas::units::bounds_of(layer, &self.sel.strokes, &own)?;
        let mut targets: Vec<Bounds> = Vec::new();
        for (i, l) in canvas.layers.iter().enumerate() {
            if !l.visible || l.opacity <= 0.0 {
                continue;
            }
            let here = i == li;
            let moving_stroke = |k: usize| here && strokes.contains(&k);
            let moving_shape = |k: usize| here && shapes.contains(&k);
            targets.extend(l.strokes.iter().enumerate().filter(|(k, _)| !moving_stroke(*k)).filter_map(|(_, s)| s.bounds()));
            targets.extend(l.shapes.iter().enumerate().filter(|(k, s)| !moving_shape(*k) && !follows(s)).map(|(_, s)| shape_bounds(s)));
            for g in crate::canvas::units::groups(l) {
                if g.strokes.iter().any(|&k| moving_stroke(k)) || g.shapes.iter().any(|&k| moving_shape(k)) {
                    continue;
                }
                targets.extend(crate::canvas::units::bounds_of(l, &g.strokes, &g.shapes));
            }
        }
        Some(Guides::new(start, targets))
    }

    /// `view_only`: whether a press at `p`, landing on `picked`, is on
    /// what a drag would move where the slide takes edits (`begin_gesture`
    /// steps 2 to 5) and so grabs the view instead, and if so what a click
    /// there selects: the object pressed, or `None` to keep the selection
    /// (a press inside its frame, or on what is selected, as a click there
    /// changes nothing where it can move either).
    fn grab_at(&self, p: [f32; 2], canvas: &Canvas, picked: Option<CanvasHit>) -> Option<Option<CanvasHit>> {
        let active = canvas.active_layer;
        let layer = canvas.layers.get(active)?;
        if let Some(CanvasHit::Object(li, obj)) = picked {
            if li == active && (self.sel.contains(obj) || !is_raster(canvas, li, obj)) {
                let keep = self.sel.contains(obj) && !self.shift && !self.alt;
                return Some((!keep).then_some(CanvasHit::Object(li, obj)));
            }
        }
        if !self.shift && self.inside_frame(p, layer, canvas.zoom) {
            return Some(None);
        }
        match picked {
            Some(CanvasHit::Object(li, obj)) if li == active || !is_raster(canvas, li, obj) => Some(picked),
            _ => None,
        }
    }

    /// `begin_gesture` on a slide that takes no edits: a grab (see
    /// `grab_at`), else a box, the press's object picked if it does not
    /// travel. Writes nothing.
    fn begin_view_only(&mut self, p: [f32; 2], canvas: &Canvas) {
        let tol = CLICK_SLOP_PX / canvas.zoom.max(1e-3);
        let picked = hit::pick(canvas, p, tol, true);
        self.gesture = Some(match self.grab_at(p, canvas, picked) {
            Some(click_target) => Gesture::Grab { click_target },
            None => {
                if !self.shift {
                    self.sel.clear();
                    self.released = true;
                }
                Gesture::Marquee { start: p, cur: p, click_target: picked }
            }
        });
    }

    fn begin_gesture(&mut self, p: [f32; 2], canvas: &mut Canvas) {
        self.gesture = None;
        if self.view_only {
            self.begin_view_only(p, canvas);
            return;
        }
        let active = canvas.active_layer;
        let Some(layer) = canvas.layers.get(active) else { return };

        // 1) A handle of the current selection.
        if let (Some(h), Some(frame)) = (self.handle_at(p, canvas), self.frame(layer, canvas.zoom)) {
            self.gesture = Some(match h {
                Handle::Rotate => Gesture::Rotate { frame, start: p, cur: p },
                Handle::Scale { x, y } => {
                    let stretch = !self.keep_proportions && self.stretchable(layer);
                    Gesture::Resize { x, y, frame, cur: p, stretch }
                }
                Handle::End(end) => Gesture::MoveEnd { index: self.sel.shapes[0], end, start: p, cur: p },
                Handle::Bend => Gesture::Bend { index: self.sel.shapes[0], start: p, cur: p },
            });
            return;
        }

        let tol = CLICK_SLOP_PX / canvas.zoom.max(1e-3);
        let picked = hit::pick(canvas, p, tol, true);

        // 2) Ink on the active layer, or anything already selected.
        if let Some(CanvasHit::Object(li, obj)) = picked {
            if li == active && (self.sel.contains(obj) || !is_raster(canvas, li, obj)) {
                if self.shift {
                    // Shift+click only edits membership; a drag that
                    // follows moves whatever is selected afterwards.
                    self.toggle_taken(layer, obj);
                } else if !self.sel.contains(obj) || self.alt {
                    self.take_only(layer, obj);
                }
                if self.sel.contains(obj) {
                    self.gesture = Some(Gesture::Move { start: p, cur: p });
                }
                return;
            }
        }

        // 3) Inside the current frame: move the selection. This comes
        //    before anything on other layers and before any picture,
        //    because a slide with a screenshot behind it has "something"
        //    under nearly every point — without this a selection could
        //    never be dragged by the empty space inside its frame.
        if !self.shift && self.inside_frame(p, &canvas.layers[active], canvas.zoom) {
            self.gesture = Some(Gesture::Move { start: p, cur: p });
            return;
        }

        match picked {
            // 4) A picture on the active layer (image, video, GIF, fill):
            //    take it and move it in one go, like ink. Only after the
            //    frame, so a selection over a picture can still be
            //    dragged by its empty middle.
            Some(CanvasHit::Object(li, obj)) if li == active => {
                let layer = &canvas.layers[li];
                if self.shift { self.toggle_taken(layer, obj); } else { self.take_only(layer, obj); }
                if self.sel.contains(obj) {
                    self.gesture = Some(Gesture::Move { start: p, cur: p });
                }
            }
            // 5) Ink on another layer: go to that layer and take it.
            Some(CanvasHit::Object(li, obj)) if !is_raster(canvas, li, obj) => {
                canvas.active_layer = li;
                self.take_only(&canvas.layers[li], obj);
                self.rebind_here(canvas);
                self.gesture = Some(Gesture::Move { start: p, cur: p });
            }
            // 6) A picture on another layer, or a layer's background
            //    plate. A screen capture can sit under most of the
            //    slide, below the layer being drawn on; if pressing on
            //    one grabbed it straight away, every attempt to
            //    rubber-band the ink drawn over it would drag the
            //    picture instead. So such a picture is only picked by a
            //    click that does not travel (resolved in `end`); a drag
            //    from it draws the marquee.
            Some(target) => {
                if !self.shift {
                    self.sel.clear();
                    self.released = true;
                }
                self.gesture = Some(Gesture::Marquee { start: p, cur: p, click_target: Some(target) });
            }
            // 7) Nothing at all.
            None => {
                if !self.shift {
                    self.sel.clear();
                    self.released = true;
                }
                self.gesture = Some(Gesture::Marquee { start: p, cur: p, click_target: None });
            }
        }
    }

    /// A click (press and release without travel) landed on `target`.
    fn click_select(&mut self, target: CanvasHit, canvas: &mut Canvas) {
        let (li, obj) = match target {
            CanvasHit::Object(li, obj) => (li, obj),
            CanvasHit::Plate(li) => {
                // An old capture / frozen frame stored as the layer's
                // background: make it an object so it can be selected
                // like any other image. That is an edit: not on a slide
                // that takes none.
                if self.view_only { return; }
                let Some(i) = canvas.promote_plate(li) else { return };
                if li == canvas.active_layer {
                    // It went in at the front of the shape list, so the
                    // shapes already selected there each moved up one.
                    for s in &mut self.sel.shapes { *s += 1; }
                }
                (li, ObjRef::Shape(i))
            }
        };
        if li != canvas.active_layer {
            canvas.active_layer = li;
            self.sel.clear();
        }
        let layer = &canvas.layers[li];
        if self.shift { self.toggle_taken(layer, obj); } else { self.take_only(layer, obj); }
        self.rebind_here(canvas);
    }

    pub fn drag(&mut self, p: [f32; 2]) {
        match self.gesture.as_mut() {
            Some(Gesture::Marquee { cur, .. })
            | Some(Gesture::Move { cur, .. })
            | Some(Gesture::Resize { cur, .. })
            | Some(Gesture::Rotate { cur, .. })
            | Some(Gesture::MoveEnd { cur, .. })
            | Some(Gesture::Bend { cur, .. }) => *cur = p,
            Some(Gesture::Grab { .. }) | None => {}
        }
    }

    pub fn end(&mut self, p: [f32; 2], canvas: &mut Canvas) {
        self.drag(p);
        let li = canvas.active_layer;
        let zoom = canvas.zoom.max(1e-3);
        // Taken, not just read: the marquee arm below needs `&mut self`.
        match self.gesture.take() {
            Some(Gesture::Marquee { start, cur, click_target }) => {
                let travelled = ((cur[0] - start[0]).powi(2) + (cur[1] - start[1]).powi(2)).sqrt();
                if travelled < DRAG_SLOP_PX / zoom {
                    // A click, not a drag.
                    if let Some(target) = click_target { self.click_select(target, canvas); }
                } else if canvas.layers.get(li).is_some() {
                    let r = [
                        start[0].min(cur[0]), start[1].min(cur[1]),
                        start[0].max(cur[0]), start[1].max(cur[1]),
                    ];
                    // Fully enclosed only — a big background image is
                    // not swept up by a box drawn across part of it.
                    let within = |b: [f32; 4]| b[0] >= r[0] && b[1] >= r[1] && b[2] <= r[2] && b[3] <= r[3];
                    let enclosed = |layer: &Layer| {
                        let mut found = Selection::default();
                        for (i, s) in layer.strokes.iter().enumerate() {
                            if s.bounds().is_some_and(within) { found.strokes.push(i); }
                        }
                        for (i, s) in layer.shapes.iter().enumerate() {
                            if within(shape_bounds(s)) { found.shapes.push(i); }
                        }
                        found
                    };
                    let mut found = enclosed(&canvas.layers[li]);
                    if found.is_empty() && !self.shift {
                        // Nothing in the box on the active layer. Rather
                        // than select nothing, take the topmost other
                        // visible layer that does have something in it.
                        let other = canvas
                            .layers
                            .iter()
                            .enumerate()
                            .rev()
                            .filter(|(i, l)| *i != li && l.visible && l.opacity > 0.0)
                            .map(|(i, l)| (i, enclosed(l)))
                            .find(|(_, sel)| !sel.is_empty());
                        if let Some((other_li, sel)) = other {
                            canvas.active_layer = other_li;
                            self.sel.clear();
                            found = sel;
                        }
                    }
                    // An object in the box brings its group along.
                    let layer = &canvas.layers[canvas.active_layer];
                    let objs = found.strokes.into_iter().map(ObjRef::Stroke).chain(found.shapes.into_iter().map(ObjRef::Shape));
                    let taken: Vec<ObjRef> = objs.flat_map(|o| self.reach(layer, o)).collect();
                    for o in taken { self.sel.insert(o); }
                    self.rebind_here(canvas);
                }
            }
            // Let go where it pressed: a click. A grab that panned the
            // view is dropped by the app before its pen-up gets here.
            Some(Gesture::Grab { click_target }) => {
                if let Some(target) = click_target { self.click_select(target, canvas); }
            }
            // Nothing moves on a slide that takes no edits, whatever set
            // the gesture.
            Some(_) if self.view_only => {}
            Some(gesture @ (Gesture::MoveEnd { index, .. } | Gesture::Bend { index, .. })) => {
                // `arrow_drag` reads the gesture from `self`.
                self.gesture = Some(gesture);
                if let Some(d) = self.arrow_drag(canvas) {
                    if let Gesture::MoveEnd { end, cur, .. } = gesture {
                        // Put on this layer's plate, the arrow is one up.
                        if let Some(up @ 1..) = canvas.move_arrow_end(li, index, end, cur, d.hold) {
                            self.sel.shapes = vec![index + up];
                            self.rebind_here(canvas);
                        }
                    } else {
                        canvas.bend_arrow(li, index, d.bend);
                    }
                }
            }
            Some(gesture) => {
                // `preview_affine` reads the gesture from `self`.
                self.gesture = Some(gesture);
                if let Some(m) = self.preview_affine(zoom) {
                    canvas.transform_objects(li, &self.sel.strokes, &self.sel.shapes, &m);
                }
            }
            None => {}
        }
        self.gesture = None;
        self.guides = None;
    }
}

fn is_raster(canvas: &Canvas, li: usize, obj: ObjRef) -> bool {
    matches!(obj, ObjRef::Shape(i)
        if matches!(canvas.layers.get(li).and_then(|l| l.shapes.get(i)), Some(Shape::Raster { .. })))
}

/// The frame turned by `angle` whose box along its own axes is `b`
/// (see `canvas::unturn`).
fn turned_frame(b: [f32; 4], angle: f32) -> Obb {
    let local = [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
    let (s, c) = angle.sin_cos();
    Obb {
        center: [c * local[0] - s * local[1], s * local[0] + c * local[1]],
        half: [(b[2] - b[0]) * 0.5, (b[3] - b[1]) * 0.5],
        angle,
    }
}

fn aabb_frame(b: [f32; 4]) -> Obb {
    Obb {
        center: [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5],
        half: [(b[2] - b[0]) * 0.5, (b[3] - b[1]) * 0.5],
        angle: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::shape::{BorderStyle, RasterKind};
    use crate::canvas::stroke::{PenSample, Stroke, StrokeStyle};
    use std::sync::Arc;

    fn stroke(from: [f32; 2], to: [f32; 2]) -> Stroke {
        let mut s = Stroke::with_style([0, 0, 0, 255], 4.0, StrokeStyle::Default);
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            s.samples.push(PenSample {
                pos: [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t],
                pressure: 1.0,
                tilt: [0.0, 0.0],
            });
        }
        s.build_cache();
        s
    }

    fn rect(a: [f32; 2], b: [f32; 2]) -> Shape {
        Shape::Rect { a, b, color: [0; 4], stroke_width: 2.0, border: BorderStyle::Solid, filled: false, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 }
    }

    fn image(pos: [f32; 2], size: [f32; 2]) -> Shape {
        Shape::Raster {
            pos, size, png: Arc::new(Vec::new()), px_size: [1, 1], color: [0; 4],
            rotation: 0.0, kind: RasterKind::Image, media: None,
            picture: None,
            pin: 0,
            flip: false,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            paper: None,
            grain: None,
        }
    }

    /// Two strokes far apart plus one rectangle.
    fn canvas() -> Canvas {
        let mut c = Canvas::default();
        c.layers[0].strokes.push(stroke([0.0, 0.0], [100.0, 0.0]));
        c.layers[0].strokes.push(stroke([0.0, 200.0], [100.0, 200.0]));
        c.layers[0].shapes.push(rect([300.0, 300.0], [400.0, 360.0]));
        c
    }

    /// The tool as the app sets it up: keeping proportions (the default).
    fn tool(c: &Canvas) -> SelectState {
        let mut t = SelectState { keep_proportions: true, ..Default::default() };
        t.sync(true, 0, c);
        t
    }

    fn raster_box(c: &Canvas) -> ([f32; 2], [f32; 2]) {
        match &c.layers[0].shapes[0] {
            Shape::Raster { pos, size, .. } => (*pos, *size),
            other => panic!("{other:?}"),
        }
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-2 && (a[1] - b[1]).abs() < 1e-2
    }

    fn click(t: &mut SelectState, c: &mut Canvas, p: [f32; 2]) {
        t.begin(p, c);
        t.end(p, c);
    }

    #[test]
    fn a_moved_selection_lines_up_with_its_neighbours_unless_alt_is_held() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0])); // dragged
        c.layers[0].shapes.push(image([300.0, 200.0], [100.0, 50.0])); // stays
        let left_after = |guides_on: bool, alt: bool| {
            let mut c = c.clone();
            let mut t = tool(&c);
            t.guides_on = guides_on;
            click(&mut t, &mut c, [50.0, 25.0]);
            t.alt = alt;
            t.begin([50.0, 25.0], &mut c);
            assert!(matches!(t.gesture, Some(Gesture::Move { .. })));
            // Its left edge lands 3 short of the other's (zoom 1: within reach).
            let to = [50.0 + 297.0, 25.0 + 100.0];
            t.drag(to);
            let lines = t.chrome(&c).guides.len();
            t.end(to, &mut c);
            let x = match &c.layers[0].shapes[0] {
                Shape::Raster { pos, .. } => pos[0],
                other => panic!("{other:?}"),
            };
            (x, lines)
        };
        assert_eq!(left_after(true, false), (300.0, 1), "lined up, one guide");
        assert_eq!(left_after(true, true), (297.0, 0), "Alt: where it was let go");
        assert_eq!(left_after(false, false), (297.0, 0), "switched off");
    }

    #[test]
    fn a_selection_left_by_going_elsewhere_is_told_from_one_let_go_of() {
        let slides = [canvas(), Canvas::default()];
        let mut c = slides[0].clone();
        let mut t = tool(&c);
        let at = |i: usize| slides.get(i);
        assert_eq!(t.leaving(false, 0, at), None, "nothing selected");
        click(&mut t, &mut c, [350.0, 300.0]);
        assert_eq!(t.picked_on(0, &c), Some(0));
        assert_eq!(t.picked_on(1, &c), None, "another slide's");
        assert_eq!(t.leaving(true, 0, at), None, "still here");
        assert_eq!(t.leaving(false, 0, at), Some((0, 0)), "another tool");
        assert_eq!(t.leaving(true, 1, at), Some((0, 0)), "another slide");
        assert_eq!(t.leaving(true, 7, at), Some((0, 0)), "one not read yet");
        // The objects changed under it: which are selected isn't known.
        let mut fewer = slides.clone();
        fewer[0].layers[0].strokes.pop();
        assert_eq!(t.leaving(true, 0, |i| fewer.get(i)), None);
        assert!(!t.let_go());

        // A click on nothing, Esc: let go of, said once.
        click(&mut t, &mut c, [900.0, 900.0]);
        assert!(t.sel.is_empty() && t.let_go() && !t.let_go());
        click(&mut t, &mut c, [350.0, 300.0]);
        assert!(!t.let_go());
        t.cancel();
        assert!(t.let_go());
        // Not while a box is being drawn, nor when it catches something.
        t.begin([250.0, 250.0], &mut c);
        assert!(!t.let_go());
        t.end([500.0, 500.0], &mut c);
        assert!(!t.sel.is_empty() && !t.let_go());
    }

    #[test]
    fn click_selects_and_shift_click_adds_and_removes() {
        let mut c = canvas();
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });

        t.shift = true;
        click(&mut t, &mut c, [50.0, 200.0]);
        click(&mut t, &mut c, [350.0, 300.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0, 1], shapes: vec![0] });

        // Shift+click on a member drops it again.
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![1], shapes: vec![0] });

        // A plain click on empty space clears everything.
        t.shift = false;
        click(&mut t, &mut c, [800.0, 800.0]);
        assert!(t.sel.is_empty());
        assert!(c.undo_log.is_empty(), "selecting must not touch the canvas");
    }

    #[test]
    fn a_group_selects_as_one_and_alt_takes_one_member() {
        let mut c = canvas();
        // The top stroke and the rectangle are one group.
        let ok = c.set_group(0, &[0], &[0], 42);
        assert!(ok && c.undo_log.len() == 1, "grouping is one undo step");
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![0] }, "a click takes the whole group");
        t.shift = true;
        click(&mut t, &mut c, [50.0, 200.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0, 1], shapes: vec![0] });
        click(&mut t, &mut c, [350.0, 300.0]);
        assert_eq!(t.sel, Selection { strokes: vec![1], shapes: vec![] }, "Shift+click drops the whole group");
        t.shift = false;
        t.alt = true;
        click(&mut t, &mut c, [350.0, 300.0]);
        assert_eq!(t.sel, Selection { strokes: vec![], shapes: vec![0] }, "Alt+click takes just that one");
        t.alt = false;
        // A box around the top stroke alone brings the rectangle along.
        t.begin([-20.0, -20.0], &mut c);
        t.drag([120.0, 20.0]);
        t.end([120.0, 20.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![0] });
        // Ungrouped, they go their own ways again.
        c.set_group(0, &[0], &[0], 0);
        t.cancel();
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
    }

    #[test]
    fn copies_of_a_group_make_a_group_of_their_own() {
        let c = canvas();
        let (mut strokes, mut shapes) = (c.layers[0].strokes.clone(), c.layers[0].shapes.clone());
        strokes[0].group = 5;
        shapes[0].set_group(5);
        crate::canvas::canvas::regroup_copies(&mut strokes, &mut shapes);
        assert_ne!(strokes[0].group, 5);
        assert_eq!(strokes[0].group, shapes[0].group(), "still together");
        assert_eq!(strokes[1].group, 0, "ungrouped stays ungrouped");
    }

    #[test]
    fn dragging_a_stroke_moves_it_in_one_undo_step() {
        let mut c = canvas();
        let mut t = tool(&c);
        t.begin([50.0, 0.0], &mut c);
        t.drag([70.0, 30.0]);
        // Still a preview: nothing written yet.
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [0.0, 0.0]);
        t.end([70.0, 30.0], &mut c);
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [20.0, 30.0]);
        assert_eq!(c.layers[0].strokes[1].samples[0].pos, [0.0, 200.0], "unselected stroke stays");
        assert_eq!(c.undo_log.len(), 1);
        c.undo();
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [0.0, 0.0]);
        c.redo();
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [20.0, 30.0]);
    }

    #[test]
    fn a_tap_that_barely_moves_changes_nothing() {
        let mut c = canvas();
        let mut t = tool(&c);
        t.begin([50.0, 0.0], &mut c);
        t.end([51.0, 1.0], &mut c);
        assert!(c.undo_log.is_empty());
    }

    #[test]
    fn marquee_takes_only_fully_enclosed_objects() {
        let mut c = canvas();
        let mut t = tool(&c);
        t.begin([-20.0, -20.0], &mut c);
        // Encloses stroke 0, cuts through nothing else.
        t.end([120.0, 20.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });

        // A box across only half of the second stroke takes nothing.
        t.begin([-20.0, 180.0], &mut c);
        t.end([50.0, 220.0], &mut c);
        assert!(t.sel.is_empty());
    }

    #[test]
    fn corner_resize_is_proportional_about_the_opposite_corner() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0]));
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 25.0]);
        assert_eq!(t.sel.shapes, vec![0]);

        // Drag the bottom-right corner out to twice the size.
        t.begin([100.0, 50.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Resize { x: 1, y: 1, .. })));
        t.end([200.0, 100.0], &mut c);
        match &c.layers[0].shapes[0] {
            Shape::Raster { pos, size, .. } => {
                assert!(pos[0].abs() < 1e-2 && pos[1].abs() < 1e-2, "top-left stays: {pos:?}");
                assert!((size[0] - 200.0).abs() < 1e-2 && (size[1] - 100.0).abs() < 1e-2, "{size:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_side_handle_scales_evenly_about_the_opposite_side() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0]));
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 25.0]);
        // Right-hand side handle, pulled 50 px further right: half as big
        // again both ways, the left side's middle staying put.
        t.begin([100.0, 25.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Resize { x: 1, y: 0, stretch: false, .. })));
        t.end([150.0, 25.0], &mut c);
        let (pos, size) = raster_box(&c);
        assert!(near(size, [150.0, 75.0]), "{size:?}");
        assert!(near(pos, [0.0, -12.5]), "{pos:?}");
    }

    #[test]
    fn with_proportions_off_the_handles_stretch() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0]));
        let mut t = tool(&c);
        t.keep_proportions = false;
        click(&mut t, &mut c, [50.0, 25.0]);
        // Right-hand side handle: along one axis only.
        t.begin([100.0, 25.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Resize { x: 1, y: 0, stretch: true, .. })));
        t.end([150.0, 25.0], &mut c);
        assert!(near(raster_box(&c).1, [150.0, 50.0]), "{:?}", raster_box(&c));
        // Bottom-right corner: each way as far as the pointer goes.
        t.begin([150.0, 50.0], &mut c);
        t.end([300.0, 60.0], &mut c);
        let (pos, size) = raster_box(&c);
        assert!(near(pos, [0.0, 0.0]) && near(size, [300.0, 60.0]), "{pos:?} {size:?}");
    }

    #[test]
    fn a_turned_selection_keeps_its_frame_turned() {
        use std::f32::consts::FRAC_PI_6;
        let mut c = Canvas::default();
        c.layers[0].strokes.push(stroke([0.0, 0.0], [100.0, 0.0]));
        c.layers[0].strokes.push(stroke([0.0, 40.0], [100.0, 40.0]));
        let mut t = tool(&c);
        t.sel = Selection { strokes: vec![0, 1], shapes: vec![] };
        assert_eq!(t.frame(&c.layers[0], 1.0).unwrap().angle, 0.0, "upright to start with");
        // Turn both by 30° (what the knob or the buttons do).
        let m = Affine::rotate_about([50.0, 20.0], FRAC_PI_6);
        c.transform_objects(0, &[0, 1], &[], &m);
        let f = t.frame(&c.layers[0], 1.0).unwrap();
        assert!((f.angle - FRAC_PI_6).abs() < 1e-4, "{}", f.angle);
        // Snug along its own axes: 100 long plus the pen's width each end,
        // and every sample inside.
        assert!(f.half[0] < 56.0 && f.half[1] < 26.0, "{:?}", f.half);
        for s in c.layers[0].strokes.iter().flat_map(|s| s.samples.iter()) {
            let q = crate::canvas::canvas::unturn([s.pos[0] - f.center[0], s.pos[1] - f.center[1]], f.angle);
            assert!(q[0].abs() <= f.half[0] + 1e-3 && q[1].abs() <= f.half[1] + 1e-3);
        }
        // Selected again later, the same.
        let mut again = tool(&c);
        again.sel = Selection { strokes: vec![0, 1], shapes: vec![] };
        assert!((again.frame(&c.layers[0], 1.0).unwrap().angle - FRAC_PI_6).abs() < 1e-4);
        // Objects that do not share a turn get the upright box.
        c.layers[0].strokes.push(stroke([0.0, 80.0], [100.0, 80.0]));
        again.sel = Selection { strokes: vec![0, 1, 2], shapes: vec![] };
        assert_eq!(again.frame(&c.layers[0], 1.0).unwrap().angle, 0.0);
        // A saved slide keeps the turn; an untouched object writes none.
        let saved = crate::persistence::serialize_canvas(&c).unwrap();
        assert_eq!(saved.matches("turn:").count(), 2, "only the two turned strokes");
    }

    #[test]
    fn rotate_knob_turns_the_shape_and_its_frame() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0]));
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 25.0]);
        // Knob sits ROTATE_STEM_PX above the top edge's midpoint.
        let knob = [50.0, -ROTATE_STEM_PX];
        t.begin(knob, &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Rotate { .. })));
        // Swing it from straight up to straight right: a quarter turn.
        t.end([50.0 + 60.0, 25.0], &mut c);
        let angle = match &c.layers[0].shapes[0] {
            Shape::Raster { rotation, .. } => *rotation,
            other => panic!("{other:?}"),
        };
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{angle}");
        // The frame follows the shape's own orientation.
        let frame = t.frame(&c.layers[0], c.zoom).unwrap();
        assert!((frame.angle - angle).abs() < 1e-4);
        assert!((frame.half[0] - 50.0).abs() < 1e-2 && (frame.half[1] - 25.0).abs() < 1e-2);
    }

    #[test]
    fn shift_snaps_rotation_to_fifteen_degrees() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [100.0, 50.0]));
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 25.0]);
        t.begin([50.0, -ROTATE_STEM_PX], &mut c);
        t.shift = true;
        // About 40° clockwise from straight up → snaps to 45°.
        let a = (-90.0_f32 + 40.0).to_radians();
        t.end([50.0 + 80.0 * a.cos(), 25.0 + 80.0 * a.sin()], &mut c);
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { rotation, .. }
            if (rotation - 45.0_f32.to_radians()).abs() < 1e-3));
    }

    #[test]
    fn dragging_an_unselected_image_on_the_active_layer_moves_it_in_one_go() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [500.0, 500.0]));
        c.layers[0].strokes.push(stroke([100.0, 100.0], [200.0, 100.0]));
        let mut t = tool(&c);
        t.begin([400.0, 400.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Move { .. })));
        t.end([430.0, 420.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![], shapes: vec![0] });
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { pos, .. } if *pos == [30.0, 20.0]));
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [100.0, 100.0], "the ink stays put");
    }

    #[test]
    fn dragging_from_an_image_on_another_layer_draws_a_marquee_instead_of_moving_it() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(image([0.0, 0.0], [500.0, 500.0]));
        c.layers.push(Layer::default());
        c.layers[1].strokes.push(stroke([100.0, 100.0], [200.0, 100.0]));
        c.active_layer = 1;
        let mut t = tool(&c);
        // Press on bare image, drag a box around the stroke.
        t.begin([80.0, 80.0], &mut c);
        t.end([220.0, 120.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
        assert_eq!(c.active_layer, 1);
        assert!(c.undo_log.is_empty(), "the image must not have moved");

        // A click on the image that does not travel selects it.
        click(&mut t, &mut c, [400.0, 400.0]);
        assert_eq!(c.active_layer, 0);
        assert_eq!(t.sel, Selection { strokes: vec![], shapes: vec![0] });
    }

    #[test]
    fn selection_is_dropped_when_the_layer_changes_under_it() {
        let mut c = canvas();
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        t.sync(true, 0, &c);
        assert!(!t.sel.is_empty(), "nothing changed, selection stays");
        // Another tool removes an object: indices are stale now.
        c.layers[0].strokes.remove(1);
        t.sync(true, 0, &c);
        assert!(t.sel.is_empty());
    }

    #[test]
    fn text_in_a_selection_never_stretches() {
        let mut c = Canvas::default();
        c.layers[0].strokes.push(stroke([0.0, 0.0], [100.0, 0.0]));
        c.layers[0].shapes.push(Shape::Text {
            pos: [0.0, 50.0], content: "hi".into(), font_size: 20.0, color: [0; 4], rotation: 0.0,
            pin: 0,
            background: None,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            page: String::new(),
        });
        let mut t = tool(&c);
        t.sel = Selection { strokes: vec![0], shapes: vec![0] };
        let scale_handles = |t: &SelectState| {
            t.chrome(&c).handles.iter().filter(|(_, h)| matches!(h, Handle::Scale { .. })).count()
        };
        // Keeping proportions, its sides scale it evenly: all eight.
        assert_eq!(scale_handles(&t), 8);
        // Stretching, text can't follow: corners only, and they keep
        // its proportions.
        t.keep_proportions = false;
        assert_eq!(scale_handles(&t), 4);
        let corner = t.chrome(&c).handles[2].0;
        t.begin(corner, &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Resize { x: 1, y: 1, stretch: false, .. })));
        t.cancel();
        // Strokes alone can stretch, so all eight are offered.
        t.sel = Selection { strokes: vec![0], shapes: vec![] };
        assert_eq!(t.chrome(&c).handles.len(), 9);
    }

    #[test]
    fn pressing_a_thin_stroke_moves_it_rather_than_grabbing_a_handle() {
        // A horizontal stroke is only a few pixels tall. Its frame is
        // padded so the side handles do not sit on the ink.
        let mut c = canvas();
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        let frame = t.frame(&c.layers[0], c.zoom).unwrap();
        assert!(frame.half[1] >= 22.0, "{frame:?}");
        // Dead centre of the stroke: exactly between the top and bottom
        // side handles.
        t.begin([50.0, 0.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Move { .. })), "{:?}", t.gesture);
        t.end([50.0, 30.0], &mut c);
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [0.0, 30.0]);
    }

    // ---- other layers and background plates ------------------------------

    use crate::canvas::canvas::LayerImage;

    /// A 500×500 background plate at the origin — what a lasso capture
    /// or frozen frame made before captures were objects looks like.
    fn plate() -> LayerImage {
        LayerImage {
            png: Vec::new(),
            size: [500, 500],
            logical_size: [500.0, 500.0],
            canvas_origin: [0.0, 0.0],
            capture_zoom: 1.5,
        }
    }

    /// The shape most real slides have: a capture on layer 0, ink on
    /// layer 1, layer 1 active.
    fn capture_under_ink() -> Canvas {
        let mut c = Canvas::default();
        c.layers[0].image = Some(plate());
        c.layers.push(Layer::default());
        c.layers[1].strokes.push(stroke([100.0, 100.0], [200.0, 100.0]));
        c.active_layer = 1;
        c
    }

    #[test]
    fn clicking_ink_on_another_layer_selects_it_and_makes_that_layer_active() {
        let mut c = canvas();
        c.layers.push(Layer::default());
        c.active_layer = 1;
        let mut t = tool(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(c.active_layer, 0);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
        // The switch must not look like "the layer changed under the
        // selection" on the next frame.
        t.sync(true, 0, &c);
        assert!(!t.sel.is_empty());
        assert!(c.undo_log.is_empty(), "picking is not an edit");
    }

    #[test]
    fn dragging_ink_on_another_layer_moves_it_in_one_go() {
        let mut c = canvas();
        c.layers.push(Layer::default());
        c.active_layer = 1;
        let mut t = tool(&c);
        t.begin([50.0, 0.0], &mut c);
        t.end([60.0, 40.0], &mut c);
        assert_eq!(c.active_layer, 0);
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, [10.0, 40.0]);
    }

    #[test]
    fn clicking_an_old_plate_turns_it_into_a_selected_image_in_place() {
        let mut c = capture_under_ink();
        let mut t = tool(&c);
        click(&mut t, &mut c, [400.0, 400.0]);
        assert_eq!(c.active_layer, 0);
        assert!(c.layers[0].image.is_none());
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { pos, size, .. }
            if *pos == [0.0, 0.0] && *size == [500.0, 500.0]));
        assert_eq!(t.sel, Selection { strokes: vec![], shapes: vec![0] });
        t.sync(true, 0, &c);
        assert!(!t.sel.is_empty());

        // Now it moves like any image: drag from inside its frame.
        t.begin([400.0, 400.0], &mut c);
        t.end([430.0, 420.0], &mut c);
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { pos, .. } if *pos == [30.0, 20.0]));

        // One Ctrl+Z takes the move back …
        c.undo();
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { pos, .. } if *pos == [0.0, 0.0]));
        // … and the next restores the plate exactly as it was.
        c.undo();
        assert!(c.layers[0].shapes.is_empty());
        let img = c.layers[0].image.as_ref().expect("plate is back");
        assert_eq!((img.size, img.logical_size, img.canvas_origin, img.capture_zoom),
            ([500, 500], [500.0, 500.0], [0.0, 0.0], 1.5));
        // Redo walks forward through both again.
        c.redo();
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { pos, .. } if *pos == [30.0, 20.0]));
    }

    #[test]
    fn dragging_from_a_plate_box_selects_and_leaves_the_plate_alone() {
        let mut c = capture_under_ink();
        let mut t = tool(&c);
        t.begin([80.0, 80.0], &mut c);
        t.end([220.0, 120.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
        assert_eq!(c.active_layer, 1);
        assert!(c.layers[0].image.is_some(), "a drag must not convert the plate");
        assert!(c.undo_log.is_empty());
    }

    #[test]
    fn the_selection_frame_wins_over_the_picture_underneath() {
        let mut c = capture_under_ink();
        // A diagonal stroke, so its frame has room inside that is
        // neither ink nor within reach of a handle.
        c.layers[1].strokes[0] = stroke([100.0, 100.0], [200.0, 200.0]);
        let mut t = tool(&c);
        click(&mut t, &mut c, [150.0, 150.0]);
        assert_eq!(t.sel.strokes, vec![0]);
        // Press inside the frame but well off the ink — the plate is
        // right there underneath — and drag.
        t.begin([180.0, 120.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Move { .. })));
        t.end([200.0, 150.0], &mut c);
        assert_eq!(c.layers[1].strokes[0].samples[0].pos, [120.0, 130.0]);
        assert!(c.layers[0].image.is_some());
    }

    #[test]
    fn box_select_falls_through_to_a_layer_that_has_something_in_the_box() {
        let mut c = canvas();
        c.layers.push(Layer::default());
        c.active_layer = 1;
        let mut t = tool(&c);
        t.begin([-20.0, -20.0], &mut c);
        t.end([120.0, 20.0], &mut c);
        assert_eq!(c.active_layer, 0);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
    }

    #[test]
    fn selecting_a_plate_keeps_shapes_already_selected_on_that_layer() {
        // Shift+click a plate on the active layer while a rectangle
        // there is selected: the plate goes in at shape index 0, so the
        // rectangle's index has to follow it from 0 to 1.
        let mut c = Canvas::default();
        c.layers[0].image = Some(plate());
        c.layers[0].shapes.push(rect([600.0, 600.0], [700.0, 660.0]));
        let mut t = tool(&c);
        click(&mut t, &mut c, [650.0, 600.0]);
        assert_eq!(t.sel.shapes, vec![0]);
        t.shift = true;
        click(&mut t, &mut c, [250.0, 250.0]);
        assert_eq!(t.sel.shapes, vec![0, 1]);
        assert!(matches!(&c.layers[0].shapes[0], Shape::Raster { .. }));
        assert!(matches!(&c.layers[0].shapes[1], Shape::Rect { .. }));
    }

    /// `p` is inside the box with these corners (not turned).
    fn holds(q: &[[f32; 2]; 4], p: [f32; 2]) -> bool {
        let (xs, ys) = (q.map(|c| c[0]), q.map(|c| c[1]));
        let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
        let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
        (min(xs)..=max(xs)).contains(&p[0]) && (min(ys)..=max(ys)).contains(&p[1])
    }

    /// Two objects selected with one between them: each selected one
    /// shows its own box, the one between has none, and a move in flight
    /// takes the boxes along. One object alone: its frame is its box.
    #[test]
    fn each_selected_object_shows_its_own_box() {
        let mut c = Canvas { zoom: 1.0, pan: [0.0, 0.0], ..Default::default() };
        c.layers[0].shapes = vec![rect([0.0, 0.0], [10.0, 10.0]), rect([20.0, 0.0], [30.0, 10.0]), rect([40.0, 0.0], [50.0, 10.0])];
        let mut t = tool(&c);
        t.sel.insert(ObjRef::Shape(0));
        t.sel.insert(ObjRef::Shape(2));
        let ch = t.chrome(&c);
        assert_eq!(ch.objects.len(), 2);
        assert!(holds(&ch.objects[0], [5.0, 5.0]) && holds(&ch.objects[1], [45.0, 5.0]));
        assert!(!ch.objects.iter().any(|q| holds(q, [25.0, 5.0])), "the one between is not marked");
        t.gesture = Some(Gesture::Move { start: [5.0, 5.0], cur: [105.0, 5.0] });
        let ch = t.chrome(&c);
        assert!(holds(&ch.objects[0], [105.0, 5.0]) && !holds(&ch.objects[0], [5.0, 5.0]));
        t.gesture = None;
        t.sel.clear();
        t.sel.insert(ObjRef::Shape(1));
        assert!(t.chrome(&c).objects.is_empty());
    }

    /// Two groups selected: each shows a line round its own members —
    /// one far apart from the rest of its group gets a loop of its own —
    /// not one box over whatever lies between them.
    #[test]
    fn groups_in_the_selection_are_outlined_round_their_members() {
        let mut c = Canvas { zoom: 1.0, pan: [0.0, 0.0], ..Default::default() };
        let grouped = |a: [f32; 2], g: u64| {
            let mut s = rect(a, [a[0] + 10.0, a[1] + 10.0]);
            s.set_group(g);
            s
        };
        c.layers[0].shapes = vec![grouped([0.0, 0.0], 1), grouped([100.0, 100.0], 1), grouped([200.0, 0.0], 2), rect([50.0, 50.0], [60.0, 60.0])];
        let mut t = tool(&c);
        for i in 0..3 {
            t.sel.insert(ObjRef::Shape(i));
        }
        let ch = t.chrome(&c);
        assert_eq!(ch.groups.len(), 3, "group 1 in two pieces, group 2 in one");
        assert!(ch.groups.iter().all(|l| l.len() == 4));
        // Nothing round the unselected object between group 1's members.
        let around = |l: &Vec<[f32; 2]>, p: [f32; 2]| holds(&[l[0], l[1], l[2], l[3]], p);
        assert!(!ch.groups.iter().any(|l| around(l, [55.0, 55.0])));
        // One group alone: the frame is its outline.
        t.sel.clear();
        t.sel.insert(ObjRef::Shape(0));
        t.sel.insert(ObjRef::Shape(1));
        assert!(t.chrome(&c).groups.is_empty());
    }

    /// The tool on a locked slide.
    fn looking(c: &Canvas) -> SelectState {
        let mut t = tool(c);
        t.view_only = true;
        t
    }

    #[test]
    fn on_a_locked_slide_clicks_and_boxes_select_and_nothing_changes() {
        let mut c = canvas();
        let mut t = looking(&c);
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
        t.shift = true;
        click(&mut t, &mut c, [350.0, 300.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![0] }, "Shift+click adds");
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![], shapes: vec![0] }, "and drops");
        t.shift = false;
        // A box from empty space.
        t.begin([-20.0, -20.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Marquee { .. })));
        t.end([150.0, 250.0], &mut c);
        assert_eq!(t.sel, Selection { strokes: vec![0, 1], shapes: vec![] });
        assert!(c.undo_log.is_empty(), "picking is not an edit");
    }

    #[test]
    fn on_a_locked_slide_a_drag_from_an_object_grabs_the_view_and_moves_nothing() {
        let mut c = canvas();
        let before = c.layers[0].strokes[0].samples[0].pos;
        let mut t = looking(&c);
        // An unselected stroke, the selection, and inside its frame.
        for p in [[50.0, 0.0], [50.0, 0.0], [350.0, 330.0]] {
            if p[0] > 300.0 {
                t.sel.set_only(ObjRef::Shape(0));
            }
            t.begin(p, &mut c);
            assert!(matches!(t.gesture, Some(Gesture::Grab { .. })), "at {p:?}");
            assert!(t.preview_affine(1.0).is_none());
            t.drag([p[0] + 80.0, p[1] + 40.0]);
            assert!(t.preview_affine(1.0).is_none());
            // The app drops a grab that panned before its pen-up.
            t.gesture = None;
            t.end([p[0] + 80.0, p[1] + 40.0], &mut c);
        }
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, before);
        assert!(c.undo_log.is_empty());
        // A gesture set from outside moves nothing either.
        t.sel.set_only(ObjRef::Stroke(0));
        t.gesture = Some(Gesture::Move { start: [50.0, 0.0], cur: [90.0, 0.0] });
        t.end([90.0, 0.0], &mut c);
        assert_eq!(c.layers[0].strokes[0].samples[0].pos, before);
        assert!(c.undo_log.is_empty());
    }

    #[test]
    fn on_a_locked_slide_a_click_on_the_selection_keeps_it() {
        let mut c = canvas();
        let mut t = looking(&c);
        t.sel.insert(ObjRef::Stroke(0));
        t.sel.insert(ObjRef::Stroke(1));
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0, 1], shapes: vec![] });
        // Alt takes the one pressed, as it does where it can move.
        t.alt = true;
        click(&mut t, &mut c, [50.0, 0.0]);
        assert_eq!(t.sel, Selection { strokes: vec![0], shapes: vec![] });
    }

    #[test]
    fn on_a_locked_slide_there_are_no_handles() {
        let c = canvas();
        let mut t = looking(&c);
        t.sel.set_only(ObjRef::Shape(0));
        let ch = t.chrome(&c);
        assert!(ch.frame.is_some(), "the frame still shows what is selected");
        assert!(ch.handles.is_empty() && ch.rotate_stem.is_none());
        // Where a corner handle would be is just the selection.
        assert_eq!(t.hover([400.0, 360.0], &c), Hover::Selection);
        assert_eq!(t.hover([900.0, 900.0], &c), Hover::Nothing);
    }

    #[test]
    fn on_a_locked_slide_other_layers_are_picked_but_a_plate_stays_a_plate() {
        let mut c = capture_under_ink();
        let mut t = looking(&c);
        click(&mut t, &mut c, [400.0, 400.0]);
        assert!(c.layers[0].image.is_some() && c.layers[0].shapes.is_empty(), "the plate is left alone");
        assert!(t.sel.is_empty());
        assert_eq!(c.active_layer, 1);
        // A picture on another layer: picked by a click, layer and all.
        c.layers[0].image = None;
        c.layers[0].shapes.push(image([300.0, 300.0], [100.0, 100.0]));
        click(&mut t, &mut c, [350.0, 350.0]);
        assert_eq!((c.active_layer, &t.sel), (0, &Selection { strokes: vec![], shapes: vec![0] }));
        assert!(c.undo_log.is_empty());
    }

    /// Boxes left (0) and right (1), an arrow (2) from one to the other, a
    /// third box (3) below, and the arrow selected.
    fn joined(kind: arrow::RouteKind) -> (SelectState, Canvas) {
        let mut c = Canvas::default();
        c.add_shape(rect([0.0, 0.0], [100.0, 100.0]));
        c.add_shape(rect([300.0, 0.0], [400.0, 100.0]));
        let (from, to) = (c.arrow_target([50.0, 30.0], 1.0, false), c.arrow_target([350.0, 70.0], 1.0, false));
        c.add_arrow(
            Shape::Arrow { a: [50.0, 30.0], b: [350.0, 70.0], color: [0; 4], stroke_width: 4.0, border: BorderStyle::Solid, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None },
            kind,
            from,
            to,
        );
        c.add_shape(rect([300.0, 300.0], [400.0, 400.0]));
        let mut t = tool(&c);
        t.arrow_snap = true;
        t.sel.shapes = vec![2];
        (t, c)
    }

    fn arrow_at(c: &Canvas) -> ([f32; 2], [f32; 2], &arrow::ArrowRoute) {
        match &c.layers[0].shapes[2] {
            Shape::Arrow { a, b, route: Some(r), .. } => (*a, *b, r),
            other => panic!("{other:?}"),
        }
    }

    fn handle(t: &SelectState, c: &Canvas, want: Handle) -> [f32; 2] {
        t.chrome(c).handles.iter().find(|(_, h)| *h == want).expect("a handle").0
    }

    #[test]
    fn an_arrow_by_itself_shows_its_ends_and_middle_and_no_frame() {
        let (mut t, c) = joined(arrow::RouteKind::Straight);
        let ch = t.chrome(&c);
        assert!(ch.frame.is_none());
        assert_eq!(ch.handles.len(), 3);
        assert!(ch.arrow.len() >= 2);
        // With another object it is a selection like any.
        t.sel.shapes = vec![1, 2];
        let ch = t.chrome(&c);
        assert!(ch.frame.is_some() && ch.arrow.is_empty());
        // A slide that takes no edits shows the line and nothing to drag.
        t.sel.shapes = vec![2];
        t.view_only = true;
        let ch = t.chrome(&c);
        assert!(ch.handles.is_empty() && !ch.arrow.is_empty());
    }

    #[test]
    fn an_end_dragged_onto_another_object_goes_with_that_one() {
        let (mut t, mut c) = joined(arrow::RouteKind::Straight);
        let before = c.undo_log.len();
        let tip = handle(&t, &c, Handle::End(ArrowEnd::Tip));
        t.begin(tip, &mut c);
        assert!(matches!(t.gesture, Some(Gesture::MoveEnd { end: ArrowEnd::Tip, .. })), "{:?}", t.gesture);
        // On the way over nothing it hangs loose, and nothing is marked.
        t.drag([350.0, 200.0]);
        assert!(t.chrome(&c).target.is_none());
        assert!(t.arrow_preview(&c).is_some());
        // Over the third box: marked, and the preview is what comes of it.
        t.drag([350.0, 350.0]);
        assert!(t.chrome(&c).target.is_some());
        let Some((0, 2, Shape::Arrow { b: shown, .. })) = t.arrow_preview(&c) else { panic!("a preview") };
        t.end([350.0, 350.0], &mut c);
        let (_, b, r) = arrow_at(&c);
        assert!(near(shown, b), "{shown:?} {b:?}");
        assert_eq!(r.to.expect("attached").obj, c.layers[0].shapes[3].anchor());
        assert_eq!(c.undo_log.len(), before + 1);
        // It goes with that box now, not with the old one.
        c.transform_objects(0, &[], &[1], &Affine::translate([0.0, -500.0]));
        c.settle_arrows();
        assert!(near(arrow_at(&c).1, b));
        c.transform_objects(0, &[], &[3], &Affine::translate([200.0, 0.0]));
        c.settle_arrows();
        assert!(arrow_at(&c).1[0] > b[0] + 50.0);
        for _ in 0..3 {
            c.undo();
        }
        c.settle_arrows();
        assert_eq!(arrow_at(&c).2.to.expect("attached").obj, c.layers[0].shapes[1].anchor());
        // Off every object: loose, where it was let go.
        let tip = handle(&t, &c, Handle::End(ArrowEnd::Tip));
        t.begin(tip, &mut c);
        t.drag([350.0, 220.0]);
        t.end([350.0, 220.0], &mut c);
        assert!(arrow_at(&c).2.to.is_none() && near(arrow_at(&c).1, [350.0, 220.0]));
    }

    #[test]
    fn the_middle_or_the_line_bends_an_attached_arrow_and_it_straightens_again() {
        for kind in arrow::RouteKind::ALL {
            let (mut t, mut c) = joined(kind);
            // Not level with each other: right angles have a middle piece.
            c.transform_objects(0, &[], &[1], &Affine::translate([0.0, 180.0]));
            c.settle_arrows();
            let ends = |c: &Canvas| (arrow_at(c).0, arrow_at(c).1);
            let mid = handle(&t, &c, Handle::Bend);
            t.begin(mid, &mut c);
            assert!(matches!(t.gesture, Some(Gesture::Bend { index: 2, .. })), "{kind:?}");
            let to = [mid[0] + 10.0, mid[1] + 60.0];
            t.drag(to);
            t.end(to, &mut c);
            assert!(arrow_at(&c).2.bend.is_some(), "{kind:?}");
            assert!(arrow_at(&c).2.is_held(), "{kind:?}: still attached");
            // A click on it selects and changes nothing.
            let (bent, steps) = (ends(&c), c.undo_log.len());
            let mid = handle(&t, &c, Handle::Bend);
            click(&mut t, &mut c, mid);
            assert_eq!((ends(&c), c.undo_log.len()), (bent, steps), "{kind:?}");
            assert_eq!(t.sel.shapes, vec![2]);
        }
        // By its line, a third along: the same.
        let (mut t, mut c) = joined(arrow::RouteKind::Straight);
        let (a, b, _) = arrow_at(&c);
        let third = [a[0] + (b[0] - a[0]) / 4.0, a[1] + (b[1] - a[1]) / 4.0];
        t.begin(third, &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Bend { .. })), "{:?}", t.gesture);
        t.drag([third[0], third[1] + 50.0]);
        t.end([third[0], third[1] + 50.0], &mut c);
        assert!(arrow_at(&c).2.bend.is_some());
        // Its middle back on the straight line: straight again.
        let mid = handle(&t, &c, Handle::Bend);
        t.begin(mid, &mut c);
        let back = [mid[0], 52.0];
        t.drag(back);
        t.end(back, &mut c);
        assert_eq!(arrow_at(&c).2.bend, None);
    }

    #[test]
    fn a_loose_arrow_is_dragged_and_one_in_a_selection_moves_along() {
        let mut c = Canvas::default();
        c.add_arrow(
            Shape::Arrow { a: [0.0, 0.0], b: [200.0, 0.0], color: [0; 4], stroke_width: 4.0, border: BorderStyle::Solid, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None },
            arrow::RouteKind::Curved,
            None,
            None,
        );
        let mut t = tool(&c);
        t.begin([40.0, 0.0], &mut c);
        assert!(matches!(t.gesture, Some(Gesture::Move { .. })), "{:?}", t.gesture);
        t.drag([40.0, 80.0]);
        t.end([40.0, 80.0], &mut c);
        assert!(matches!(c.layers[0].shapes[0], Shape::Arrow { a: [0.0, 80.0], b: [200.0, 80.0], .. }));

        // Two boxes and their arrow, moved together.
        let (mut t, mut c) = joined(arrow::RouteKind::Elbow);
        let (a, b, _) = arrow_at(&c);
        t.sel.shapes = vec![0, 1, 2];
        t.begin([200.0, 80.0], &mut c);
        t.drag([230.0, 580.0]);
        t.end([230.0, 580.0], &mut c);
        c.settle_arrows();
        let (a2, b2, _) = arrow_at(&c);
        assert!(near(a2, [a[0] + 30.0, a[1] + 500.0]) && near(b2, [b[0] + 30.0, b[1] + 500.0]), "{a2:?} {b2:?}");
    }

    #[test]
    fn an_end_dragged_onto_a_capture_attaches_and_the_arrow_stays_selected() {
        let (mut t, mut c) = joined(arrow::RouteKind::Curved);
        // The arrow's own layer, whose shapes all move up one.
        c.layers[0].image = Some(LayerImage { canvas_origin: [600.0, 0.0], logical_size: [100.0, 100.0], ..plate() });
        let tip = handle(&t, &c, Handle::End(ArrowEnd::Tip));
        t.begin(tip, &mut c);
        t.drag([650.0, 60.0]);
        assert!(t.chrome(&c).target.is_some());
        t.end([650.0, 60.0], &mut c);
        assert_eq!(t.sel.shapes, vec![3]);
        t.sync(true, 0, &c);
        assert_eq!(t.sel.shapes, vec![3], "and it is still the arrow after a frame");
        let r = c.layers[0].shapes[3].route().expect("the arrow");
        assert_eq!(r.to.expect("attached").obj, c.layers[0].shapes[0].anchor());
        assert_ne!(c.layers[0].shapes[0].anchor(), 0);
        c.undo();
        assert!(c.layers[0].shapes[3].route().unwrap().is_held(), "back on the box");
    }
}
