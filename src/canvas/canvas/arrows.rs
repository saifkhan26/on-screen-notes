//! Arrows attached to objects (`canvas::arrow`): finding what an end
//! would hold on to, attaching it, and keeping every arrow in place when
//! what it holds moves.

use super::*;
use crate::canvas::arrow::{self, ArrowRoute, Bind, Body, End, RouteKind};
use crate::canvas::hit::{ObjRef, Selection};
use std::collections::{HashMap, HashSet};

/// How near (screen px) a side's middle takes an end, and how near the
/// rest of an object's outline does.
const SIDE_PX: f32 = 14.0;
const EDGE_PX: f32 = 10.0;
/// Hand-drawn loops smaller than this (screen px) are letters, not boxes.
const LOOP_PX: f32 = 40.0;

/// Where an arrow's end would hold on: an object, and the spot on it
/// (`Bind::at`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hold {
    pub layer: usize,
    /// `None` is the layer's background plate. It looks like any other
    /// picture, so it is a target like one, and becomes one when an arrow
    /// is put on it (`Canvas::promote_plate`), as when it is selected.
    pub obj: Option<ObjRef>,
    pub at: Option<[f32; 2]>,
    pub body: Body,
}

impl Hold {
    /// Whether this holds the whole object round what `other` is on.
    fn frames(&self, other: &Hold) -> bool {
        self.at.is_none()
            && match other.at {
                None => encloses(&self.body, &other.body),
                Some(at) => self.body.contains(other.body.spot(at).0),
            }
    }

    /// The spot held: the object's middle when it is held as a whole.
    pub fn spot(&self) -> [f32; 2] {
        self.at.map_or(self.body.obb.center, |at| self.body.spot(at).0)
    }

    /// This object, held at the very spot `p`.
    fn pinned(self, p: [f32; 2]) -> Hold {
        Hold { at: Some(self.body.place(p).map(|v| v.clamp(-1.0, 1.0))), ..self }
    }
}

/// Whether all of `inner` lies in `outer`.
fn encloses(outer: &Body, inner: &Body) -> bool {
    inner.obb.corners().iter().all(|c| outer.contains(*c))
}

/// What the two ends of one arrow hold, given what each would by itself.
/// `a` and `b` are where they are when they hold nothing. An arrow drawn
/// on top of an object (start and end both inside it) is a mark on it and
/// not a connection. Between a picture and something lying on it there is
/// no way from outline to outline, so the end on the picture holds the very
/// spot it was put on.
pub fn agree(from: Option<Hold>, to: Option<Hold>, a: [f32; 2], b: [f32; 2]) -> (Option<Hold>, Option<Hold>) {
    if let (Some(f), Some(t)) = (&from, &to) {
        if (f.layer, f.obj) == (t.layer, t.obj) && (f.at.is_none() || t.at.is_none()) {
            return (None, None);
        }
    }
    let end = |h: Hold, other: Option<Hold>, p: [f32; 2], far: [f32; 2]| match other {
        Some(o) if h.frames(&o) => Some(h.pinned(p)),
        None if h.at.is_none() && h.body.contains(far) => None,
        _ => Some(h),
    };
    (from.and_then(|h| end(h, to, a, b)), to.and_then(|h| end(h, from, b, a)))
}

/// Which end of an arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowEnd {
    Start,
    Tip,
}

/// Work out `shape`'s line and ends when it is an arrow with a route;
/// `body` finds what an id stands for. An end whose object is gone stays
/// where it last was. Returns whether anything changed.
fn settle(shape: &mut Shape, body: impl Fn(u64) -> Option<Body>) -> bool {
    let Shape::Arrow { a, b, stroke_width, route: Some(r), .. } = shape else { return false };
    let end = |bind: Option<Bind>, p: [f32; 2]| match bind.and_then(|h| Some((body(h.obj)?, h.at))) {
        Some((body, at)) => End::On(body, at),
        None => End::Free(p),
    };
    let path = arrow::route(r.kind, &end(r.from, *a), &end(r.to, *b), r.bend, *stroke_width).path;
    let ends = (path[0], path[path.len() - 1]);
    if r.path == path && (*a, *b) == ends {
        return false;
    }
    (*a, *b) = ends;
    r.path = path;
    true
}

/// Give copied objects ids of their own, so an arrow on the original
/// never jumps to a copy. Copied arrows hold on to the copies of what
/// they held, and let go of what was not copied with them.
pub fn reanchor_copies(strokes: &mut [Stroke], shapes: &mut [Shape]) {
    let mut new: HashMap<u64, u64> = HashMap::new();
    let mut fresh = |id: u64| if id == 0 { 0 } else { *new.entry(id).or_insert_with(crate::canvas::shape::fresh_group_id) };
    for s in strokes {
        s.anchor = fresh(s.anchor);
    }
    for s in shapes.iter_mut() {
        let id = fresh(s.anchor());
        s.set_anchor(id);
    }
    for s in shapes {
        if let Shape::Arrow { route, .. } = s {
            if let Some(r) = route {
                r.rebind(|id| new.get(&id).copied());
            }
            drop_plain(route);
        }
    }
}

/// A route that says nothing is no route: the arrow is saved as arrows
/// always were.
fn drop_plain(route: &mut Option<Box<ArrowRoute>>) {
    if route.as_ref().is_some_and(|r| r.is_plain()) {
        *route = None;
    }
}

/// Whether the shape hides what is under it, for `Canvas::arrow_target`.
fn is_solid(s: &Shape) -> bool {
    match s {
        Shape::Ellipse { portal: Some(_), .. } => true,
        Shape::Rect { filled, .. } | Shape::Ellipse { filled, .. } => *filled,
        _ => true,
    }
}

/// Whether `s` is a loop drawn by hand that an arrow can be attached to,
/// with `p` in it or on its line.
fn in_drawn_loop(s: &Stroke, body: &Body, p: [f32; 2], px: f32) -> bool {
    let [w, h] = [body.obb.half[0] * 2.0, body.obb.half[1] * 2.0];
    if w.max(h) < LOOP_PX * px || s.samples.len() < 8 {
        return false;
    }
    let (first, last) = (s.samples[0].pos, s.samples[s.samples.len() - 1].pos);
    let open = ((first[0] - last[0]).powi(2) + (first[1] - last[1]).powi(2)).sqrt();
    if open > (w * w + h * h).sqrt() * 0.15 {
        return false;
    }
    let mut inside = false;
    let mut q = last;
    for r in s.samples.iter().map(|s| s.pos) {
        if (r[1] > p[1]) != (q[1] > p[1]) && p[0] < (q[0] - r[0]) * (p[1] - r[1]) / (q[1] - r[1]) + r[0] {
            inside = !inside;
        }
        q = r;
    }
    inside || hit::stroke_hit(s, p, EDGE_PX * px)
}

/// An object that an arrow joins to another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joined {
    pub layer: usize,
    pub obj: ObjRef,
    /// The way the arrow sets out to it, a unit vector.
    pub way: [f32; 2],
}

/// The ids arrows hold these objects of `l` by.
fn ids_of(l: &Layer, strokes: &[usize], shapes: &[usize]) -> HashSet<u64> {
    let strokes = strokes.iter().filter_map(|&i| l.strokes.get(i).map(|s| s.anchor));
    let shapes = shapes.iter().filter_map(|&i| l.shapes.get(i).map(Shape::anchor));
    strokes.chain(shapes).filter(|&id| id != 0).collect()
}

impl Canvas {
    /// The object with id `id`, wherever it is.
    fn find_anchor(&self, id: u64) -> Option<(usize, ObjRef)> {
        if id == 0 {
            return None;
        }
        self.layers.iter().enumerate().find_map(|(li, l)| {
            let shape = l.shapes.iter().position(|s| s.anchor() == id).map(ObjRef::Shape);
            shape.or_else(|| l.strokes.iter().position(|s| s.anchor == id).map(ObjRef::Stroke)).map(|o| (li, o))
        })
    }

    /// The box arrows on this object go by; `None` when none can be.
    fn body_of(&self, li: usize, obj: ObjRef) -> Option<Body> {
        let layer = self.layers.get(li)?;
        match obj {
            ObjRef::Stroke(i) => Body::of_stroke(layer.strokes.get(i)?),
            ObjRef::Shape(i) => Body::of_shape(layer.shapes.get(i)?),
        }
    }

    /// `bind` as found on the slide now; `None` once its object is gone.
    pub fn hold_of(&self, bind: Bind) -> Option<Hold> {
        let (layer, obj) = self.find_anchor(bind.obj)?;
        Some(Hold { layer, obj: Some(obj), at: bind.at, body: self.body_of(layer, obj)? })
    }

    /// Every id some arrow holds on to.
    fn held_ids(&self) -> HashSet<u64> {
        self.layers.iter().flat_map(|l| &l.shapes).filter_map(Shape::route).flat_map(ArrowRoute::holds).collect()
    }

    /// The boxes of the objects with these ids, each as `moved` says when
    /// it is part of a gesture in flight.
    fn bodies(&self, ids: &HashSet<u64>, moved: impl Fn(usize, ObjRef) -> Option<Affine>) -> HashMap<u64, Body> {
        let mut out = HashMap::with_capacity(ids.len());
        if ids.is_empty() {
            return out;
        }
        for (li, l) in self.layers.iter().enumerate() {
            for (i, s) in l.strokes.iter().enumerate().filter(|(_, s)| s.anchor != 0 && ids.contains(&s.anchor)) {
                let body = Body::of_stroke(s).map(|b| moved(li, ObjRef::Stroke(i)).map_or(b, |m| b.moved(&m)));
                out.extend(body.map(|b| (s.anchor, b)));
            }
            for (i, s) in l.shapes.iter().enumerate().filter(|(_, s)| s.anchor() != 0 && ids.contains(&s.anchor())) {
                let body = match moved(li, ObjRef::Shape(i)) {
                    Some(m) => {
                        let mut s = s.clone();
                        s.apply_affine(&m);
                        Body::of_shape(&s)
                    }
                    None => Body::of_shape(s),
                };
                out.extend(body.map(|b| (s.anchor(), b)));
            }
        }
        out
    }

    /// Bring every arrow in line with what it holds on to. Cheap when
    /// nothing changed since the last time, so it runs each frame. The
    /// lines follow from the rest of the slide: this is no edit, has no
    /// undo step and leaves the slide as saved as it was.
    pub fn settle_arrows(&mut self) {
        if self.settled.as_ref() == Some(&self.edit_stamp()) {
            return;
        }
        if self.layers.iter().flat_map(|l| &l.shapes).any(|s| s.route().is_some()) {
            let bodies = self.bodies(&self.held_ids(), |_, _| None);
            for l in &mut self.layers {
                let mut changed = false;
                for s in &mut l.shapes {
                    changed |= settle(s, |id| bodies.get(&id).copied());
                }
                l.rev += u64::from(changed);
            }
        }
        self.portals = crate::canvas::portal::spots(self);
        self.settled = Some(self.edit_stamp());
    }

    /// The arrows to draw in place of their own while `moved` moves
    /// objects that are not put down yet: `(layer, index, arrow)`, for
    /// those the move changes.
    pub fn rerouted(&self, moved: impl Fn(usize, ObjRef) -> Option<Affine>) -> Vec<(usize, usize, Shape)> {
        let ids = self.held_ids();
        let bodies = self.bodies(&ids, &moved);
        let mut out = Vec::new();
        for (li, l) in self.layers.iter().enumerate() {
            for (i, s) in l.shapes.iter().enumerate().filter(|(_, s)| s.route().is_some()) {
                let mut new = s.clone();
                let m = moved(li, ObjRef::Shape(i));
                if let Some(m) = &m {
                    new.apply_affine(m);
                }
                if settle(&mut new, |id| bodies.get(&id).copied()) || m.is_some() {
                    out.push((li, i, new));
                }
            }
        }
        out
    }

    /// What an arrow's end let go at `p` would hold on to: near the
    /// middle of an object's side that side, near its outline that spot,
    /// elsewhere on it the object as a whole; with `exact` the very spot
    /// under the pointer. `px` is canvas units per screen pixel. Of
    /// outlines round one another the smallest is meant, and nothing is
    /// attached through a filled object. What `p` is on comes before what
    /// it is only near, unless that lies on it.
    pub fn arrow_target(&self, p: [f32; 2], px: f32, exact: bool) -> Option<Hold> {
        let mut on: Option<(f32, Hold)> = None;
        let mut near: Vec<(f32, Hold)> = Vec::new();
        let mut offer = |layer: usize, obj: Option<ObjRef>, body: Body| {
            let hold = Hold { layer, obj, at: None, body };
            if !body.contains(p) {
                near.push((body.nearest_edge(p).1, hold));
                return;
            }
            let area = body.obb.half[0] * body.obb.half[1];
            if on.as_ref().is_none_or(|(a, _)| area < *a) {
                on = Some((area, hold));
            }
        };
        'layers: for (li, l) in self.layers.iter().enumerate().rev().filter(|(_, l)| l.visible && l.opacity > 0.0) {
            for (i, s) in l.strokes.iter().enumerate().rev() {
                // Most ink is nowhere near `p`: told from its plain box first.
                let r = EDGE_PX * px;
                if !s.bounds().is_some_and(|[x0, y0, x1, y1]| p[0] >= x0 - r && p[0] <= x1 + r && p[1] >= y0 - r && p[1] <= y1 + r) {
                    continue;
                }
                if let Some(b) = Body::of_stroke(s).filter(|b| b.reaches(p, r) && in_drawn_loop(s, b, p, px)) {
                    offer(li, Some(ObjRef::Stroke(i)), b);
                }
            }
            for (i, s) in l.shapes.iter().enumerate().rev() {
                let Some(b) = Body::of_shape(s).filter(|b| b.reaches(p, EDGE_PX * px)) else { continue };
                offer(li, Some(ObjRef::Shape(i)), b);
                if is_solid(s) && b.contains(p) {
                    break 'layers;
                }
            }
            if let Some(img) = &l.image {
                let ([x, y], [w, h]) = (img.canvas_origin, img.extent());
                let b = Body::of_box([x, y, x + w, y + h]);
                if b.reaches(p, EDGE_PX * px) {
                    offer(li, None, b);
                    if b.contains(p) {
                        break 'layers;
                    }
                }
            }
        }
        let on = on.map(|(_, h)| h);
        near.retain(|(_, h)| on.is_none_or(|o| encloses(&o.body, &h.body)));
        let mut hold = near.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, h)| h).or(on)?;
        let short = hold.body.obb.half[0].min(hold.body.obb.half[1]);
        hold.at = if exact {
            hold.pinned(p).at
        } else {
            let near = |q: [f32; 2], r: f32| (q[0] - p[0]).hypot(q[1] - p[1]) <= r;
            let side = (0..4).find(|&k| near(hold.body.sides()[k].0, (SIDE_PX * px).min(short * 0.5).max(SIDE_PX * px * 0.4)));
            let (edge, off) = hold.body.nearest_edge(p);
            let on_edge = off <= if hold.body.contains(p) { (EDGE_PX * px).min(short * 0.35) } else { f32::MAX };
            side.map(|k| arrow::SIDES[k]).or(on_edge.then_some(edge))
        };
        Some(hold)
    }

    /// Make picture objects of the plates among `holds`, and point the
    /// holds at them. Each goes in at the front of its layer's shapes,
    /// which all move up one: returns how many did on layer `li`. Not part
    /// of the edit that follows: `UndoEntry::PlatePromoted` is an undo step
    /// that hides behind the one before it.
    fn raise_plates(&mut self, holds: &mut [Option<Hold>], li: usize) -> usize {
        let mut raised = 0;
        for k in 0..holds.len() {
            let Some(Hold { layer, obj: None, .. }) = holds[k] else { continue };
            if self.promote_plate(layer).is_none() {
                holds[k] = None;
                continue;
            }
            raised += usize::from(layer == li);
            for h in holds.iter_mut().flatten().filter(|h| h.layer == layer) {
                h.obj = Some(match h.obj {
                    None => ObjRef::Shape(0),
                    Some(ObjRef::Shape(i)) => ObjRef::Shape(i + 1),
                    Some(ink) => ink,
                });
            }
        }
        raised
    }

    /// The bind for `hold`, giving its object an id when it has none (a
    /// change to the object, and its own undo step). Plates are raised
    /// already (`raise_plates`).
    fn bind(&mut self, hold: Option<Hold>) -> Option<Bind> {
        let h = hold?;
        let layer = self.layers.get(h.layer)?;
        let obj = h.obj?;
        let had = match obj {
            ObjRef::Stroke(i) => layer.strokes.get(i)?.anchor,
            ObjRef::Shape(i) => layer.shapes.get(i)?.anchor(),
        };
        if had != 0 {
            return Some(Bind { obj: had, at: h.at });
        }
        let id = crate::canvas::shape::fresh_group_id();
        let (strokes, shapes) = match obj {
            ObjRef::Stroke(i) => (vec![i], vec![]),
            ObjRef::Shape(i) => (vec![], vec![i]),
        };
        self.edit_objects(h.layer, &strokes, &shapes, |_, s| s.anchor = id, |_, s| s.set_anchor(id));
        Some(Bind { obj: id, at: h.at })
    }

    /// Run `edits` as one undo step.
    pub(super) fn one_step<T>(&mut self, edits: impl FnOnce(&mut Self) -> T) -> T {
        let n = self.undo_log.len();
        let out = edits(self);
        if self.undo_log.len() > n + 1 {
            let steps = self.undo_log.split_off(n);
            self.undo_log.push(UndoEntry::Steps(steps));
        }
        out
    }

    /// Add `arrow` to the active layer, running as `kind` says, its ends
    /// holding on to `from` and `to`. One undo step.
    pub fn add_arrow(&mut self, mut arrow: Shape, kind: RouteKind, from: Option<Hold>, to: Option<Hold>) {
        let mut holds = [from, to];
        self.raise_plates(&mut holds, self.active_layer);
        self.one_step(|c| {
            let [from, to] = holds.map(|h| c.bind(h));
            if let Shape::Arrow { route, .. } = &mut arrow {
                *route = Some(Box::new(ArrowRoute { kind, from, to, ..Default::default() }));
                drop_plain(route);
            }
            c.add_shape(arrow);
        });
        self.settle_arrows();
    }

    /// The object `obj` of layer `li`, as a whole.
    fn hold_whole(&self, li: usize, obj: ObjRef) -> Option<Hold> {
        Some(Hold { layer: li, obj: Some(obj), at: None, body: self.body_of(li, obj)? })
    }

    /// Add `circle`, which joins this slide to another, to the active layer,
    /// and `arrow` from `from` into it. One undo step.
    pub fn add_circle(&mut self, circle: Shape, from: Hold, arrow: Shape, kind: RouteKind) {
        let li = self.active_layer;
        let mut holds = [Some(from)];
        self.raise_plates(&mut holds, li);
        self.one_step(|c| {
            let at = circle.obb().center;
            c.add_shape(circle);
            let last = c.layers.get(li).and_then(|l| l.shapes.len().checked_sub(1));
            let to = last.and_then(|i| c.hold_whole(li, ObjRef::Shape(i)));
            let (from, to) = agree(holds[0], to, from.spot(), at);
            c.add_arrow(arrow, kind, from, to);
        });
    }

    /// The circle with id `id` (`canvas::portal`), for an arrow from it.
    pub fn circle_hold(&self, id: u64) -> Option<Hold> {
        let spot = self.portals.iter().find(|p| p.id == id)?;
        self.hold_whole(spot.layer, ObjRef::Shape(spot.shape))
    }

    /// Change the route of the arrow at `index` on layer `li`; false when
    /// there is none or it stays the same.
    fn edit_route(&mut self, li: usize, index: usize, edit: impl FnOnce(&mut [f32; 2], &mut [f32; 2], &mut ArrowRoute)) -> bool {
        let Some(Shape::Arrow { a, b, route, .. }) = self.layers.get(li).and_then(|l| l.shapes.get(index)) else {
            return false;
        };
        let (mut a2, mut b2, mut r) = (*a, *b, route.as_deref().cloned().unwrap_or_default());
        edit(&mut a2, &mut b2, &mut r);
        if (a2, b2) == (*a, *b) && r == route.as_deref().cloned().unwrap_or_default() {
            return false;
        }
        let mut r = Some(r);
        self.edit_objects(li, &[], &[index], |_, _| {}, |_, s| {
            if let (Shape::Arrow { a, b, route, .. }, Some(r)) = (s, r.take()) {
                (*a, *b) = (a2, b2);
                *route = Some(Box::new(r));
                drop_plain(route);
            }
        })
    }

    /// Put one end of an arrow at `p`, holding on to `hold`. One undo
    /// step. Returns how many places the arrow moved up its layer's shapes
    /// (`raise_plates`), or `None` when nothing changed.
    pub fn move_arrow_end(&mut self, li: usize, index: usize, end: ArrowEnd, p: [f32; 2], hold: Option<Hold>) -> Option<usize> {
        let mut holds = [hold];
        let up = self.raise_plates(&mut holds, li);
        let index = index + up;
        let moved = self.one_step(|c| {
            let bind = c.bind(holds[0]);
            c.edit_route(li, index, |a, b, r| match end {
                ArrowEnd::Start => (*a, r.from) = (p, bind),
                ArrowEnd::Tip => (*b, r.to) = (p, bind),
            })
        });
        self.settle_arrows();
        moved.then_some(up)
    }

    /// Bend an arrow (`ArrowRoute::bend`). One undo step. False when
    /// nothing changed.
    pub fn bend_arrow(&mut self, li: usize, index: usize, bend: Option<[f32; 2]>) -> bool {
        let bent = self.edit_route(li, index, |_, _, r| r.bend = bend);
        self.settle_arrows();
        bent
    }

    /// Make the arrows among `shapes` run as `kind` says, unbent. One undo
    /// step. False when nothing changed.
    pub fn set_route_kind(&mut self, li: usize, shapes: &[usize], kind: RouteKind) -> bool {
        let Some(layer) = self.layers.get(li) else { return false };
        let arrows: Vec<usize> = shapes
            .iter()
            .copied()
            .filter(|&i| {
                matches!(layer.shapes.get(i), Some(Shape::Arrow { route, .. })
                    if route.as_deref().map_or(RouteKind::Straight, |r| r.kind) != kind)
            })
            .collect();
        let changed = self.edit_objects(li, &[], &arrows, |_, _| {}, |_, s| {
            if let Shape::Arrow { route, .. } = s {
                let r = route.get_or_insert_with(Default::default);
                (r.kind, r.bend) = (kind, None);
                drop_plain(route);
            }
        });
        self.settle_arrows();
        changed
    }

    /// Whether moving these shapes of layer `li` moves nothing: arrows held
    /// at both ends, which stay where their objects are.
    pub(super) fn all_held(&self, li: usize, shapes: &[usize]) -> bool {
        let Some(layer) = self.layers.get(li) else { return false };
        !shapes.is_empty() && shapes.iter().all(|&i| layer.shapes.get(i).and_then(Shape::route).is_some_and(ArrowRoute::is_held))
    }

    /// The two ends of an arrow as things are now, and its route.
    pub fn arrow_ends(&self, li: usize, index: usize) -> Option<(End, End, ArrowRoute, f32)> {
        let Shape::Arrow { a, b, route, stroke_width, .. } = self.layers.get(li)?.shapes.get(index)? else { return None };
        let r = route.as_deref().cloned().unwrap_or_default();
        let end = |bind: Option<Bind>, p: [f32; 2]| {
            bind.and_then(|b| self.hold_of(b)).map_or(End::Free(p), |h| End::On(h.body, h.at))
        };
        Some((end(r.from, *a), end(r.to, *b), r, *stroke_width))
    }

    /// The arrow at `index` of layer `li` as it runs between these ends
    /// with this bend, and where its middle handle goes: to show a drag
    /// that is not let go yet.
    pub fn arrow_between(&self, li: usize, index: usize, from: &End, to: &End, bend: Option<[f32; 2]>) -> Option<(Shape, Option<[f32; 2]>)> {
        let mut shape = self.layers.get(li)?.shapes.get(index)?.clone();
        let Shape::Arrow { a, b, stroke_width, route, .. } = &mut shape else { return None };
        let r = route.get_or_insert_with(Default::default);
        let routed = arrow::route(r.kind, from, to, bend, *stroke_width);
        (*a, *b) = (routed.path[0], routed.path[routed.path.len() - 1]);
        r.path = routed.path;
        Some((shape, routed.mid))
    }

    /// The arrows, by layer, that hold on to one of the chosen objects of
    /// layer `li`.
    pub(super) fn arrows_on(&self, li: usize, strokes: &[usize], shapes: &[usize]) -> Vec<(usize, Vec<usize>)> {
        let Some(layer) = self.layers.get(li) else { return Vec::new() };
        let ids = ids_of(layer, strokes, shapes);
        if ids.is_empty() {
            return Vec::new();
        }
        let holding = |l: &Layer| -> Vec<usize> {
            let on = |s: &Shape| s.route().is_some_and(|r| r.holds().any(|id| ids.contains(&id)));
            l.shapes.iter().enumerate().filter(|(_, s)| on(s)).map(|(i, _)| i).collect()
        };
        self.layers.iter().enumerate().map(|(i, l)| (i, holding(l))).filter(|(_, v)| !v.is_empty()).collect()
    }

    /// What arrows join `sel`, on layer `li`, to: the objects at their
    /// other ends, whichever way they point, and those at both ends of an
    /// arrow in `sel`. One entry an arrow; only what is shown counts.
    pub fn joined(&self, li: usize, sel: &Selection) -> Vec<Joined> {
        let Some(layer) = self.layers.get(li) else { return Vec::new() };
        let ids = ids_of(layer, &sel.strokes, &sel.shapes);
        let shown = |l: &Layer| l.visible && l.opacity > 0.0;
        let mut out = Vec::new();
        for (ai, l) in self.layers.iter().enumerate().filter(|(_, l)| shown(l)) {
            for (i, s) in l.shapes.iter().enumerate() {
                let Shape::Arrow { a, b, route: Some(r), .. } = s else { continue };
                let chosen = ai == li && sel.shapes.contains(&i);
                let line = if r.path.len() >= 2 { &r.path[..] } else { &[*a, *b] };
                let (out_of_a, out_of_b) = (arrow::first_way(line.iter()), arrow::first_way(line.iter().rev()));
                for (near, far, from_near, into_far) in [(r.from, r.to, out_of_a, out_of_b), (r.to, r.from, out_of_b, out_of_a)] {
                    let Some(far) = far.filter(|f| !ids.contains(&f.obj)) else { continue };
                    let way = if near.is_some_and(|n| ids.contains(&n.obj)) {
                        from_near
                    } else if chosen {
                        into_far.map(|v| -v)
                    } else {
                        continue;
                    };
                    let there = self.find_anchor(far.obj).filter(|(l, _)| shown(&self.layers[*l]));
                    out.extend(there.map(|(layer, obj)| Joined { layer, obj, way }));
                }
            }
        }
        out
    }

    /// The arrows of layer `li` that hold on to chosen objects with both
    /// ends: they go where those go.
    pub fn arrows_between(&self, li: usize, strokes: &[usize], shapes: &[usize]) -> Vec<usize> {
        let Some(layer) = self.layers.get(li) else { return Vec::new() };
        let chosen = |id: u64| {
            strokes.iter().any(|&i| layer.strokes.get(i).is_some_and(|s| s.anchor == id))
                || shapes.iter().any(|&i| layer.shapes.get(i).is_some_and(|s| s.anchor() == id))
        };
        let on = self.arrows_on(li, strokes, shapes).into_iter().find(|(l, _)| *l == li).map(|(_, v)| v).unwrap_or_default();
        on.into_iter()
            .filter(|&i| layer.shapes[i].route().is_some_and(|r| r.is_held() && r.holds().all(chosen)))
            .collect()
    }

    /// Mirroring takes the spots that mirrored arrows hold on mirrored
    /// objects along: the new spot by id and old spot.
    pub(super) fn mirrored_spots(&self, li: usize, strokes: &[usize], shapes: &[usize], m: &Affine) -> impl Fn(Bind) -> Bind {
        let mut bodies: HashMap<u64, (Body, Body)> = HashMap::new();
        if let Some(layer) = self.layers.get(li).filter(|_| m.a * m.d - m.b * m.c < 0.0) {
            for s in strokes.iter().filter_map(|&i| layer.strokes.get(i)).filter(|s| s.anchor != 0) {
                bodies.extend(Body::of_stroke(s).map(|b| (s.anchor, (b, b.moved(m)))));
            }
            for s in shapes.iter().filter_map(|&i| layer.shapes.get(i)).filter(|s| s.anchor() != 0) {
                let mut after = s.clone();
                after.apply_affine(m);
                bodies.extend(Body::of_shape(s).zip(Body::of_shape(&after)).map(|b| (s.anchor(), b)));
            }
        }
        let m = *m;
        move |bind| match (bind.at, bodies.get(&bind.obj)) {
            (Some(at), Some((before, after))) => Bind { at: Some(after.place(m.apply(before.spot(at).0))), ..bind },
            _ => bind,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::shape::BorderStyle;

    fn rect(a: [f32; 2], b: [f32; 2], filled: bool) -> Shape {
        Shape::Rect { a, b, color: [0, 0, 0, 255], stroke_width: 2.0, border: BorderStyle::Solid, filled, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 }
    }

    fn line(a: [f32; 2], b: [f32; 2]) -> Shape {
        Shape::Arrow { a, b, color: [0, 0, 0, 255], stroke_width: 4.0, border: BorderStyle::Solid, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None }
    }

    /// Boxes left (0) and right (1) and an arrow (2) from one to the other.
    fn joined(kind: RouteKind) -> Canvas {
        let mut c = Canvas::default();
        c.add_shape(rect([0.0, 0.0], [100.0, 100.0], true));
        c.add_shape(rect([300.0, 0.0], [400.0, 100.0], true));
        let (from, to) = (c.arrow_target([50.0, 30.0], 1.0, false), c.arrow_target([350.0, 70.0], 1.0, false));
        c.add_arrow(line([50.0, 30.0], [350.0, 70.0]), kind, from, to);
        c
    }

    fn ends(c: &Canvas, i: usize) -> ([f32; 2], [f32; 2]) {
        match &c.layers[0].shapes[i] {
            Shape::Arrow { a, b, .. } => (*a, *b),
            other => panic!("{other:?}"),
        }
    }

    fn near(p: [f32; 2], q: [f32; 2]) -> bool {
        (p[0] - q[0]).hypot(p[1] - q[1]) < 0.1
    }

    #[test]
    fn an_arrow_follows_what_it_holds_through_moves_undo_and_reorder() {
        let mut c = joined(RouteKind::Straight);
        let (a, b) = ends(&c, 2);
        assert!(near(a, [106.0, 50.0]) && near(b, [294.0, 50.0]), "{a:?} {b:?}");
        c.transform_objects(0, &[], &[1], &Affine::translate([0.0, 400.0]));
        c.settle_arrows();
        let (a, b) = ends(&c, 2);
        assert!(a[1] > 90.0 && b[1] > 380.0, "leaves by the bottom, meets the top: {a:?} {b:?}");
        c.undo();
        c.settle_arrows();
        assert!(near(ends(&c, 2).0, [106.0, 50.0]) && near(ends(&c, 2).1, [294.0, 50.0]));
        // Its place in the stack is no matter.
        c.reorder_objects(0, &[], &[0], true);
        c.settle_arrows();
        c.transform_objects(0, &[], &[2], &Affine::translate([-50.0, 0.0]));
        c.settle_arrows();
        assert!(near(ends(&c, 1).0, [56.0, 50.0]), "{:?}", ends(&c, 1));
    }

    #[test]
    fn adding_an_arrow_is_one_step_and_survives_undoing_all_and_redoing_all() {
        let mut c = joined(RouteKind::Curved);
        assert_eq!(c.undo_log.len(), 3, "two boxes and an arrow");
        for _ in 0..3 {
            c.undo();
            c.settle_arrows();
        }
        assert!(c.layers[0].shapes.is_empty());
        for _ in 0..3 {
            c.redo();
            c.settle_arrows();
        }
        c.transform_objects(0, &[], &[0], &Affine::translate([-100.0, 0.0]));
        c.settle_arrows();
        assert!(near(ends(&c, 2).0, [6.0, 50.0]), "still attached: {:?}", ends(&c, 2));
    }

    #[test]
    fn one_object_holds_many_arrows() {
        let mut c = joined(RouteKind::Elbow);
        for y in [300.0, 500.0, 700.0] {
            c.add_shape(rect([300.0, y], [400.0, y + 100.0], true));
            let (from, to) = (c.arrow_target([50.0, 30.0], 1.0, false), c.arrow_target([350.0, y + 50.0], 1.0, false));
            c.add_arrow(line([0.0, 0.0], [1.0, 1.0]), RouteKind::Elbow, from, to);
        }
        let ids: HashSet<u64> = c.layers[0].shapes.iter().filter_map(Shape::route).filter_map(|r| r.from).map(|b| b.obj).collect();
        assert_eq!(ids.len(), 1, "one id, however many arrows");
        // Deleting it takes all four along, and one undo brings all back.
        let before = c.layers[0].shapes.len();
        c.delete_objects(0, &[], &[0]);
        assert_eq!(c.layers[0].shapes.len(), 4, "the other boxes");
        c.undo();
        c.settle_arrows();
        assert_eq!(c.layers[0].shapes.len(), before);
        assert_eq!(c.layers[0].shapes.iter().filter_map(Shape::route).filter(|r| r.from.is_some()).count(), 4);
    }

    #[test]
    fn arrows_on_other_layers_follow_and_go_too() {
        let mut c = joined(RouteKind::Straight);
        c.add_layer();
        let (from, to) = (c.arrow_target([50.0, 30.0], 1.0, false), c.arrow_target([350.0, 70.0], 1.0, false));
        c.add_arrow(line([0.0, 0.0], [1.0, 1.0]), RouteKind::Straight, from, to);
        assert_eq!(c.layers[1].shapes.len(), 1);
        c.delete_objects(0, &[], &[1]);
        assert_eq!((c.layers[0].shapes.len(), c.layers[1].shapes.len()), (1, 0));
        c.undo();
        assert_eq!((c.layers[0].shapes.len(), c.layers[1].shapes.len()), (3, 1));
        c.redo();
        assert_eq!((c.layers[0].shapes.len(), c.layers[1].shapes.len()), (1, 0));
    }

    #[test]
    fn an_erased_object_leaves_a_loose_end_that_undo_attaches_again() {
        let mut c = joined(RouteKind::Straight);
        let was = ends(&c, 2);
        let gone = c.layers[0].shapes.remove(1);
        c.undo_log.push(UndoEntry::ShapeErased(0, 1, gone));
        c.settle_arrows();
        assert!(near(ends(&c, 1).1, was.1), "the tip stays");
        c.undo();
        c.settle_arrows();
        c.transform_objects(0, &[], &[1], &Affine::translate([80.0, 0.0]));
        c.settle_arrows();
        assert!(near(ends(&c, 2).1, [374.0, 50.0]), "{:?}", ends(&c, 2));
    }

    #[test]
    fn copies_hold_on_to_copies() {
        let c = joined(RouteKind::Curved);
        let (copy, _) = Canvas::with_objects(Vec::new(), c.layers[0].shapes.clone(), [0.0; 2], 1.0);
        let ids = |c: &Canvas| c.layers[0].shapes.iter().map(Shape::anchor).collect::<Vec<_>>();
        assert!(ids(&copy)[0] != 0 && ids(&copy)[0] != ids(&c)[0]);
        let r = copy.layers[0].shapes[2].route().unwrap();
        assert_eq!((r.from.unwrap().obj, r.to.unwrap().obj), (ids(&copy)[0], ids(&copy)[1]));
        // Without the second box the copy's tip is loose, where it was.
        let mut shapes = c.layers[0].shapes.clone();
        shapes.remove(1);
        let (mut copy, _) = Canvas::with_objects(Vec::new(), shapes, [0.0; 2], 1.0);
        copy.settle_arrows();
        let r = copy.layers[0].shapes[1].route().unwrap();
        assert!(r.from.is_some() && r.to.is_none());
        assert_eq!(ends(&copy, 1).1, ends(&c, 2).1);
        // A straight arrow copied by itself is a plain one again.
        let c = joined(RouteKind::Straight);
        let (copy, _) = Canvas::with_objects(Vec::new(), vec![c.layers[0].shapes[2].clone()], [0.0; 2], 1.0);
        assert!(copy.layers[0].shapes[0].route().is_none());
    }

    #[test]
    fn a_target_is_a_side_a_spot_or_the_whole() {
        let mut c = Canvas::default();
        c.add_shape(rect([0.0, 0.0], [200.0, 200.0], true));
        let at = |c: &Canvas, p| c.arrow_target(p, 1.0, false).map(|h| h.at);
        assert_eq!(at(&c, [195.0, 104.0]), Some(Some([1.0, 0.0])), "near a side's middle");
        assert_eq!(at(&c, [205.0, 150.0]), Some(Some([1.0, 0.5])), "near the outline, just outside");
        assert_eq!(at(&c, [100.0, 60.0]), Some(None), "well inside");
        assert_eq!(at(&c, [230.0, 100.0]), None, "nothing there");
        assert_eq!(c.arrow_target([150.0, 60.0], 1.0, true).unwrap().at, Some([0.5, -0.4]), "the very spot");
        // Zoomed out, the same distance is not near any more.
        assert_eq!(c.arrow_target([150.0, 100.0], 4.0, false).unwrap().at, Some([1.0, 0.0]));
        // Hidden layers have no targets.
        c.layers[0].visible = false;
        assert_eq!(at(&c, [100.0, 60.0]), None);
    }

    #[test]
    fn the_smallest_outline_is_meant_and_filled_ones_cover() {
        let mut c = Canvas::default();
        c.add_shape(rect([50.0, 50.0], [150.0, 150.0], true));
        c.add_shape(rect([0.0, 0.0], [500.0, 500.0], false)); // a frame, above
        let obj = |c: &Canvas, p| c.arrow_target(p, 1.0, false).and_then(|h| h.obj);
        assert_eq!(obj(&c, [100.0, 70.0]), Some(ObjRef::Shape(0)));
        assert_eq!(obj(&c, [300.0, 300.0]), Some(ObjRef::Shape(1)));
        c.add_shape(rect([40.0, 40.0], [300.0, 300.0], true)); // covers the first
        assert_eq!(obj(&c, [100.0, 70.0]), Some(ObjRef::Shape(2)));
        // Lines and arrows are no targets.
        c.add_shape(line([600.0, 0.0], [600.0, 100.0]));
        assert_eq!(obj(&c, [600.0, 50.0]), None);
    }

    #[test]
    fn what_is_under_the_pointer_comes_before_a_neighbour() {
        let mut c = Canvas::default();
        c.add_shape(rect([0.0, 0.0], [300.0, 300.0], true));
        c.add_shape(rect([304.0, 0.0], [404.0, 100.0], true)); // a small one beside it, above
        let obj = |c: &Canvas, p| c.arrow_target(p, 1.0, false).and_then(|h| h.obj);
        assert_eq!(obj(&c, [297.0, 50.0]), Some(ObjRef::Shape(0)));
        assert_eq!(obj(&c, [307.0, 50.0]), Some(ObjRef::Shape(1)));
        // Between the two the nearer one.
        assert_eq!(obj(&c, [301.0, 50.0]), Some(ObjRef::Shape(0)));
        assert_eq!(obj(&c, [303.0, 50.0]), Some(ObjRef::Shape(1)));
        // Something lying on the big one is meant from close by.
        c.add_shape(rect([100.0, 100.0], [200.0, 200.0], true));
        assert_eq!(obj(&c, [95.0, 150.0]), Some(ObjRef::Shape(2)));
        assert_eq!(obj(&c, [80.0, 150.0]), Some(ObjRef::Shape(0)));
    }

    #[test]
    fn marks_are_no_connections_and_a_frame_is_held_at_the_spot() {
        let mut c = Canvas::default();
        c.add_shape(rect([50.0, 50.0], [150.0, 150.0], true));
        c.add_shape(rect([0.0, 0.0], [500.0, 500.0], false));
        let t = |p| c.arrow_target(p, 1.0, false);
        let kept = |p, q| {
            let (f, to) = agree(t(p), t(q), p, q);
            (f.is_some(), to.is_some())
        };
        assert_eq!(kept([80.0, 80.0], [120.0, 90.0]), (false, false), "drawn on the box");
        assert_eq!(kept([100.0, 80.0], [300.0, 300.0]), (true, true), "from the box into the frame it is in");
        assert_eq!(kept([300.0, 300.0], [100.0, 80.0]), (true, true));
        let frame = agree(t([100.0, 80.0]), t([300.0, 200.0]), [100.0, 80.0], [300.0, 200.0]).1.unwrap();
        assert!(near(frame.body.spot(frame.at.unwrap()).0, [300.0, 200.0]), "where it was let go");
        assert_eq!(kept([100.0, 80.0], [500.0, 250.0]), (true, true), "to the frame's side");
        assert_eq!(kept([100.0, 80.0], [800.0, 80.0]), (true, false), "out into the open");
    }

    #[test]
    fn drawn_loops_are_boxes_and_letters_are_not() {
        let ring = |r: f32, turns: f32| {
            let mut s = Stroke::with_style([0, 0, 0, 255], 4.0, crate::canvas::stroke::StrokeStyle::Default);
            for i in 0..=60 {
                let t = i as f32 / 60.0 * turns * std::f32::consts::TAU;
                s.samples.push(crate::canvas::stroke::PenSample { pos: [r * t.cos(), r * t.sin()], pressure: 1.0, tilt: [0.0; 2] });
            }
            s
        };
        let mut c = Canvas::default();
        c.add_stroke(ring(100.0, 1.0));
        assert_eq!(c.arrow_target([20.0, 10.0], 1.0, false).and_then(|h| h.obj), Some(ObjRef::Stroke(0)));
        assert!(c.arrow_target([20.0, 10.0], 1.0, false).unwrap().body.round, "a ring is met on its curve");
        assert_eq!(c.arrow_target([20.0, 10.0], 10.0, false), None, "too small on screen");
        let mut c = Canvas::default();
        c.add_stroke(ring(100.0, 0.6));
        assert_eq!(c.arrow_target([20.0, 10.0], 1.0, false), None, "open");
    }

    #[test]
    fn dragging_shows_where_attached_arrows_will_go() {
        let c = joined(RouteKind::Elbow);
        let m = Affine::translate([40.0, 250.0]);
        let shown = c.rerouted(|_, o| (o == ObjRef::Shape(1)).then_some(m));
        assert_eq!(shown.iter().map(|(l, i, _)| (*l, *i)).collect::<Vec<_>>(), [(0, 2)]);
        let mut done = c.clone();
        done.transform_objects(0, &[], &[1], &m);
        done.settle_arrows();
        assert_eq!(shown[0].2.arrow_line(), done.layers[0].shapes[2].arrow_line(), "as it lands");
        assert!(c.rerouted(|_, _| None).is_empty());
    }

    #[test]
    fn ends_move_and_let_go_and_kinds_change() {
        let mut c = joined(RouteKind::Straight);
        assert_eq!(c.move_arrow_end(0, 2, ArrowEnd::Tip, [200.0, 300.0], None), Some(0));
        assert_eq!(ends(&c, 2).1, [200.0, 300.0]);
        assert!(c.layers[0].shapes[2].route().unwrap().to.is_none());
        assert_eq!(c.move_arrow_end(0, 2, ArrowEnd::Tip, [200.0, 300.0], None), None, "nothing changed");
        assert!(c.set_route_kind(0, &[0, 1, 2], RouteKind::Elbow));
        assert!(c.layers[0].shapes[2].arrow_line().unwrap().len() > 2);
        c.undo();
        c.undo();
        c.settle_arrows();
        assert!(near(ends(&c, 2).1, [294.0, 50.0]));
        // Letting go of everything leaves a plain arrow.
        c.move_arrow_end(0, 2, ArrowEnd::Tip, [200.0, 300.0], None);
        c.move_arrow_end(0, 2, ArrowEnd::Start, [0.0, 300.0], None);
        assert!(c.layers[0].shapes[2].route().is_none());
    }

    #[test]
    fn a_flip_takes_held_spots_along() {
        let mut c = Canvas::default();
        c.add_shape(rect([0.0, 0.0], [100.0, 100.0], true));
        c.add_shape(rect([300.0, 0.0], [400.0, 100.0], true));
        let (from, to) = (c.arrow_target([100.0, 50.0], 1.0, false), c.arrow_target([300.0, 50.0], 1.0, false));
        c.add_arrow(line([0.0; 2], [1.0; 2]), RouteKind::Elbow, from, to);
        c.transform_objects(0, &[], &[0, 1, 2], &Affine::scale_about([200.0, 50.0], -1.0, 1.0));
        c.settle_arrows();
        assert_eq!(c.layers[0].shapes[2].arrow_line().unwrap().len(), 2, "still straight across");
        assert!(near(ends(&c, 2).0, [294.0, 50.0]), "{:?}", ends(&c, 2));
    }

    #[test]
    fn attached_arrows_are_saved_and_older_builds_still_read_them() {
        let c = joined(RouteKind::Curved);
        let text = ron::to_string(&c).unwrap();
        assert!(!text.contains("path"), "the line is worked out, not saved");
        let mut back: Canvas = ron::from_str(&text).unwrap();
        back.settle_arrows();
        assert_eq!(back.layers[0].shapes[2].arrow_line(), c.layers[0].shapes[2].arrow_line());
        // A slide with no attached arrow is saved as it always was.
        let mut plain = Canvas::default();
        plain.add_shape(rect([0.0; 2], [9.0; 2], false));
        plain.add_shape(line([0.0; 2], [9.0; 2]));
        let text = ron::to_string(&plain).unwrap();
        assert!(!text.contains("anchor") && !text.contains("route"), "{text}");
        // What an older build knows of an arrow: the same fields, less ours.
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        enum Old {
            Arrow { a: [f32; 2], b: [f32; 2], color: [u8; 4], stroke_width: f32 },
        }
        let text = ron::to_string(&c.layers[0].shapes[2]).unwrap();
        let Old::Arrow { a, .. } = ron::from_str(&text).unwrap();
        assert!(near(a, [106.0, 50.0]));
    }

    /// What a frame of hovering with the Arrow tool costs on a slide of ink.
    #[test]
    #[ignore = "prints a timing"]
    fn time_arrow_target_on_a_slide_of_ink() {
        let mut c = Canvas::default();
        for k in 0..3000 {
            let at = [(k % 60) as f32 * 40.0, (k / 60) as f32 * 40.0];
            let mut s = Stroke::with_style([0, 0, 0, 255], 4.0, crate::canvas::stroke::StrokeStyle::Default);
            for i in 0..120 {
                let t = i as f32 / 20.0;
                s.samples.push(crate::canvas::stroke::PenSample { pos: [at[0] + 15.0 * t.cos(), at[1] + 15.0 * t.sin()], pressure: 1.0, tilt: [0.0; 2] });
            }
            c.layers[0].strokes.push(s);
        }
        let start = std::time::Instant::now();
        for i in 0..100 {
            std::hint::black_box(c.arrow_target([i as f32 * 20.0, i as f32 * 15.0], 1.0, false));
        }
        println!("{:?} a frame, 3000 strokes of 120 points", start.elapsed() / 100);
    }
}
