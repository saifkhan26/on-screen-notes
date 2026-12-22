//! Arrows that hold on to objects, and the line an arrow is drawn along:
//! straight, curved, or in right angles.
//!
//! An end is attached by id (`Bind`), never by place: the object it holds
//! can move, turn, be resized or go to another place in the stack, and the
//! arrow follows. Where the ends are and how the line runs between them is
//! worked out from the objects (`route`), so nothing about it can go stale:
//! `Canvas::settle_arrows` works it out again whenever the slide changed.
//! `Shape::Arrow`'s own `a` and `b` are kept at the ends, which is where an
//! end stays once its object is gone.
//!
//! Pure geometry in canvas units; no drawing here.

use crate::canvas::affine::Affine;
use crate::canvas::shape::{Obb, RasterKind, Shape};
use crate::canvas::stroke::Stroke;
use serde::{Deserialize, Serialize};

type P = [f32; 2];
/// `[x0, y0, x1, y1]`.
type Box4 = [f32; 4];

/// How an arrow runs from one end to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RouteKind {
    /// Straight, or bent into one even arc by its middle handle.
    #[default]
    Straight,
    /// A soft curve that leaves and meets its objects square on.
    Curved,
    /// Level and upright pieces joined by right angles, going round the
    /// two objects rather than through them.
    Elbow,
}

impl RouteKind {
    pub const ALL: [RouteKind; 3] = [RouteKind::Straight, RouteKind::Curved, RouteKind::Elbow];

    /// The one after this, round again after the last.
    pub fn next(self) -> RouteKind {
        match self {
            RouteKind::Straight => RouteKind::Curved,
            RouteKind::Curved => RouteKind::Elbow,
            RouteKind::Elbow => RouteKind::Straight,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            RouteKind::Straight => "Straight",
            RouteKind::Curved => "Curved",
            RouteKind::Elbow => "Right angles",
        }
    }
}

fn is_straight(k: &RouteKind) -> bool {
    *k == RouteKind::Straight
}

/// One end's hold on an object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    /// The object's `anchor`.
    pub obj: u64,
    /// The spot on it the end keeps to, in the object's own frame: from
    /// -1 to 1 across and down it, whatever its size or turn. `None` for
    /// the object as a whole: the end takes the side that suits where the
    /// other end is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<P>,
}

/// What an arrow is attached to and how it runs. A plain straight arrow
/// that holds on to nothing has none (`Shape::Arrow::route`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArrowRoute {
    #[serde(default, skip_serializing_if = "is_straight")]
    pub kind: RouteKind,
    /// What the arrow starts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Bind>,
    /// What it points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Bind>,
    /// How far the middle handle was dragged off the line's own course.
    /// Straight and curved: along and across the line from end to end, in
    /// its lengths, so the bend grows and turns with the arrow. Right
    /// angles: how far the middle piece was moved, in canvas units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend: Option<P>,
    /// The line itself, `a` to `b`, as points close enough together to
    /// draw. Worked out, never saved.
    #[serde(skip)]
    pub path: Vec<P>,
}

impl ArrowRoute {
    /// Nothing a plain straight arrow does not have.
    pub fn is_plain(&self) -> bool {
        self.kind == RouteKind::Straight && self.from.is_none() && self.to.is_none() && self.bend.is_none()
    }

    pub fn is_attached(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }

    /// Both ends hold on: where the arrow is follows from other objects
    /// alone.
    pub fn is_held(&self) -> bool {
        self.from.is_some() && self.to.is_some()
    }

    /// The ids this arrow holds on to.
    pub fn holds(&self) -> impl Iterator<Item = u64> + '_ {
        self.from.iter().chain(&self.to).map(|b| b.obj)
    }

    /// Let go of the ends whose id `keep` maps to `None`; the rest hold on
    /// to what it says instead.
    pub fn rebind(&mut self, mut keep: impl FnMut(u64) -> Option<u64>) {
        for end in [&mut self.from, &mut self.to] {
            *end = end.and_then(|b| keep(b.obj).map(|obj| Bind { obj, ..b }));
        }
    }

    /// The line and its bend taken along by `m`, the arrow running from
    /// `a` to `b` before it.
    pub fn apply_affine(&mut self, m: &Affine, a: P, b: P) {
        for p in &mut self.path {
            *p = m.apply(*p);
        }
        if let Some(bend) = self.bend.as_mut() {
            *bend = match self.kind {
                RouteKind::Elbow => m.apply_vec(*bend),
                // Not simply kept: a mirror puts it on the other side.
                RouteKind::Straight | RouteKind::Curved => {
                    let d = sub(b, a);
                    in_chord(m.apply_vec(from_chord(*bend, d)), m.apply_vec(d))
                }
            };
        }
    }
}

// ---- vectors -----------------------------------------------------------

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn mul(a: P, k: f32) -> P {
    [a[0] * k, a[1] * k]
}
fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn len(a: P) -> f32 {
    dot(a, a).sqrt()
}
fn neg(a: P) -> P {
    [-a[0], -a[1]]
}
fn lerp(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
/// `a` a quarter turn on.
fn perp(a: P) -> P {
    [-a[1], a[0]]
}
fn unit(a: P) -> Option<P> {
    let l = len(a);
    (l > 1e-6).then(|| mul(a, 1.0 / l))
}
/// The offset `v` along and across `d`, in lengths of `d`.
fn in_chord(v: P, d: P) -> P {
    let q = dot(d, d).max(1e-6);
    [dot(v, d) / q, dot(v, perp(d)) / q]
}
/// Inverse of `in_chord`.
fn from_chord(b: P, d: P) -> P {
    add(mul(d, b[0]), mul(perp(d), b[1]))
}

/// Right, down, left, up.
pub const SIDES: [P; 4] = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];

/// Of the four, the one nearest `n`'s way.
fn axis(n: P) -> P {
    if n[0].abs() >= n[1].abs() {
        [if n[0] < 0.0 { -1.0 } else { 1.0 }, 0.0]
    } else {
        [0.0, if n[1] < 0.0 { -1.0 } else { 1.0 }]
    }
}

// ---- what an end holds -------------------------------------------------

/// What an end holds on to: the box of an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub obb: Obb,
    /// Its outline is the ellipse in the box, not the box.
    pub round: bool,
    /// How far its drawn border reaches past the box.
    pub border: f32,
}

impl Body {
    /// `None` for what no arrow is attached to: lines, arrows, and flood
    /// fills, which are part of the drawing they fill.
    pub fn of_shape(s: &Shape) -> Option<Body> {
        let border = match s {
            Shape::Rect { stroke_width, .. } | Shape::Ellipse { stroke_width, .. } => stroke_width * 0.5,
            Shape::Text { .. } | Shape::Raster { kind: RasterKind::Image, .. } => 0.0,
            Shape::Raster { .. } | Shape::Line { .. } | Shape::Arrow { .. } => return None,
        };
        Some(Body { obb: s.obb(), round: matches!(s, Shape::Ellipse { .. }), border })
    }

    /// The box round a stroke, turned as far as the stroke was. A loop
    /// that fills it as an ellipse does is a round one.
    pub fn of_stroke(s: &Stroke) -> Option<Body> {
        let mut body = Body::of_box(s.bounds_turned(s.turn)?);
        let (sin, cos) = s.turn.sin_cos();
        let c = body.obb.center;
        body.obb.center = [cos * c[0] - sin * c[1], sin * c[0] + cos * c[1]];
        body.obb.angle = s.turn;
        let pad = s.base_width.max(0.5 * s.px);
        let inner = 4.0 * (body.obb.half[0] - pad).max(0.0) * (body.obb.half[1] - pad).max(0.0);
        let mut area = 0.0;
        let mut q = s.samples.last()?.pos;
        for p in s.samples.iter().map(|s| s.pos) {
            // About the middle, not the canvas's origin, which can be far.
            let (u, v) = (sub(q, body.obb.center), sub(p, body.obb.center));
            area += u[0] * v[1] - u[1] * v[0];
            q = p;
        }
        body.round = inner > 0.0 && (0.68..0.88).contains(&(area.abs() * 0.5 / inner));
        Some(body)
    }

    /// The box once the object is taken along by `m`, as
    /// `Shape::apply_affine` does with a box.
    pub fn moved(&self, m: &Affine) -> Body {
        let (s, c) = self.obb.angle.sin_cos();
        let (kx, ky) = (len(m.apply_vec([c, s])), len(m.apply_vec([-s, c])));
        let obb = Obb {
            center: m.apply(self.obb.center),
            half: [self.obb.half[0] * kx, self.obb.half[1] * ky],
            angle: m.turn(self.obb.angle),
        };
        Body { obb, border: self.border * m.linear_scale(), ..*self }
    }

    pub fn of_box(b: Box4) -> Body {
        let center = [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
        let half = [(b[2] - b[0]).abs() * 0.5, (b[3] - b[1]).abs() * 0.5];
        Body { obb: Obb { center, half, angle: 0.0 }, round: false, border: 0.0 }
    }

    fn half(&self) -> P {
        [self.obb.half[0].max(0.5), self.obb.half[1].max(0.5)]
    }

    fn turn(&self, v: P) -> P {
        let (s, c) = self.obb.angle.sin_cos();
        [c * v[0] - s * v[1], s * v[0] + c * v[1]]
    }

    /// `p` in the frame `Bind::at` is in.
    pub fn place(&self, p: P) -> P {
        let (q, h) = (self.obb.to_local(p), self.half());
        [q[0] / h[0], q[1] / h[1]]
    }

    pub fn contains(&self, p: P) -> bool {
        let q = self.place(p);
        if self.round { dot(q, q) < 1.0 } else { q[0].abs() < 1.0 && q[1].abs() < 1.0 }
    }

    /// `contains`, `by` canvas units further out.
    pub fn reaches(&self, p: P, by: f32) -> bool {
        self.contains(p) || self.nearest_edge(p).1 <= by
    }

    /// The canvas point at `at`, and which way is out of the object there
    /// when that is on its outline.
    pub fn spot(&self, at: P) -> (P, Option<P>) {
        let h = self.half();
        let p = self.obb.to_canvas([at[0] * h[0], at[1] * h[1]]);
        const EDGE: f32 = 0.995;
        let out = if self.round {
            (len(at) >= EDGE).then(|| unit([at[0] / h[0], at[1] / h[1]])).flatten()
        } else if at[0].abs().max(at[1].abs()) >= EDGE {
            Some(axis(at))
        } else {
            None
        };
        (p, out.map(|n| self.turn(n)))
    }

    /// The middle of each side, right, down, left, up in the object's own
    /// frame: where it is, and the way out.
    pub fn sides(&self) -> [(P, P); 4] {
        let h = self.half();
        SIDES.map(|n| (self.obb.to_canvas([n[0] * h[0], n[1] * h[1]]), self.turn(n)))
    }

    /// The spot on the outline nearest `p` (as `Bind::at`), and how far
    /// from `p` it is.
    pub fn nearest_edge(&self, p: P) -> (P, f32) {
        // Corners belong to no side.
        const ALONG: f32 = 0.97;
        let (q, h) = (self.obb.to_local(p), self.half());
        let at = if self.round {
            unit([q[0] / h[0], q[1] / h[1]]).unwrap_or([1.0, 0.0])
        } else {
            let c = [(q[0] / h[0]).clamp(-ALONG, ALONG), (q[1] / h[1]).clamp(-ALONG, ALONG)];
            // How far out of (or, less than 0, into) the box each way.
            let past = [q[0].abs() - h[0], q[1].abs() - h[1]];
            if past[0] >= past[1] { [1.0_f32.copysign(q[0]), c[1]] } else { [c[0], 1.0_f32.copysign(q[1])] }
        };
        (at, len(sub(self.spot(at).0, p)))
    }

    /// Where the line from its middle towards `to` leaves it; `None` with
    /// `to` inside it.
    fn cut(&self, to: P) -> Option<P> {
        let (q, h) = (self.obb.to_local(to), self.half());
        let (u, v) = (q[0] / h[0], q[1] / h[1]);
        let k = if self.round { (u * u + v * v).sqrt() } else { u.abs().max(v.abs()) };
        (k > 1.0).then(|| self.obb.to_canvas([q[0] / k, q[1] / k]))
    }

    /// Its outline as a closed loop of points, `grow` canvas units out.
    pub fn outline(&self, grow: f32) -> Vec<P> {
        let g = grow + self.border;
        let h = [self.obb.half[0] + g, self.obb.half[1] + g];
        if self.round {
            const N: usize = 48;
            return (0..N)
                .map(|i| {
                    let (s, c) = (i as f32 / N as f32 * std::f32::consts::TAU).sin_cos();
                    self.obb.to_canvas([h[0] * c, h[1] * s])
                })
                .collect();
        }
        Obb { half: h, ..self.obb }.corners().to_vec()
    }
}

/// One end of an arrow, its object found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    /// Holding on to nothing, here.
    Free(P),
    /// On an object: at a spot (`Bind::at`), or wherever suits.
    On(Body, Option<P>),
}

impl End {
    /// The object's box when the end may take any side of it.
    fn whole(&self) -> Option<&Body> {
        match self {
            End::On(b, None) => Some(b),
            _ => None,
        }
    }

    /// The point the end is about: itself, its spot, or its object's
    /// middle.
    fn aim(&self) -> P {
        match self {
            End::Free(p) => *p,
            End::On(b, None) => b.obb.center,
            End::On(b, Some(at)) => b.spot(*at).0,
        }
    }
}

/// How an arrow runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Routed {
    /// The line, start to tip; always two points or more.
    pub path: Vec<P>,
    /// Where its middle handle goes; `None` when there is nothing in the
    /// middle to move (a right-angled arrow with no piece between its ends').
    pub mid: Option<P>,
}

/// How long the lines of an arrow's head are for a line `width` wide.
pub fn head_len(width: f32) -> f32 {
    (width * 4.5).max(10.0)
}

/// Space left between an arrow and the object it meets.
fn pad(width: f32, body: &Body) -> f32 {
    width * 0.5 + body.border + 3.0
}

/// How far a line runs straight out of an object before its first corner.
fn stub(width: f32) -> f32 {
    head_len(width) + 10.0 + width
}

/// The line an arrow `width` wide takes between its ends.
pub fn route(kind: RouteKind, from: &End, to: &End, bend: Option<P>, width: f32) -> Routed {
    match kind {
        RouteKind::Straight => straight(from, to, bend, width),
        RouteKind::Curved => {
            let (a, b) = ports(from, to, width);
            curve(&a, &b, bend)
        }
        RouteKind::Elbow => {
            let (a, b) = ports(from, to, width);
            elbow(&a, &b, bend, width)
        }
    }
}

/// The bend that brings the middle of the line to `p`; `None` when that
/// is within `slack` of where it runs by itself (or it has no middle to
/// move), so a bend is dropped by dragging it back.
pub fn bend_to(kind: RouteKind, from: &End, to: &End, width: f32, p: P, slack: f32) -> Option<P> {
    let own = route(kind, from, to, None, width);
    let d = sub(p, own.mid?);
    match kind {
        RouteKind::Elbow => {
            let (a, b) = ports(from, to, width);
            let pts = elbow_corners(&a, &b, width);
            let m = middle_piece(&pts)?;
            // Only sideways to the piece.
            let upright = (pts[m][0] - pts[m + 1][0]).abs() < (pts[m][1] - pts[m + 1][1]).abs();
            let off = if upright { [d[0], 0.0] } else { [0.0, d[1]] };
            (len(off) > slack).then_some(off)
        }
        RouteKind::Straight => (len(d) > slack).then(|| in_chord(d, sub(to.aim(), from.aim()))),
        RouteKind::Curved => {
            let (a, b) = ports(from, to, width);
            (len(d) > slack).then(|| in_chord(d, sub(b.tip, a.tip)))
        }
    }
}

// ---- straight ----------------------------------------------------------

fn straight(from: &End, to: &End, bend: Option<P>, width: f32) -> Routed {
    let (pa, pb) = (from.aim(), to.aim());
    let d = sub(pb, pa);
    if let Some(bend) = bend.filter(|_| len(d) > 1e-3) {
        // One arc from middle to middle, through the dragged point, cut
        // where it leaves the one object and meets the other.
        let mid = add(lerp(pa, pb, 0.5), from_chord(bend, d));
        let c = sub(mul(mid, 2.0), lerp(pa, pb, 0.5));
        const N: usize = 64;
        let arc: Vec<P> = (0..=N)
            .map(|i| {
                let t = i as f32 / N as f32;
                lerp(lerp(pa, c, t), lerp(c, pb, t), t)
            })
            .collect();
        let gap = |e: &End| match e {
            End::Free(_) => 0.0,
            End::On(b, None) => pad(width, b),
            End::On(b, Some(at)) => b.spot(*at).1.map_or(0.0, |_| pad(width, b)),
        };
        let whole = arc.clone();
        let mut line = trimmed(arc, from.whole(), gap(from));
        line.reverse();
        line = trimmed(line, to.whole(), gap(to));
        line.reverse();
        // Objects so close that nothing is left between them.
        let path = if line.len() >= 2 { line } else { whole };
        return Routed { path, mid: Some(mid) };
    }
    let tip = |e: &End, towards: P| -> P {
        let (p, body) = match e {
            End::Free(p) => return *p,
            End::On(b, Some(at)) => match b.spot(*at) {
                (p, Some(out)) => return add(p, mul(out, pad(width, b))),
                (p, None) => return p,
            },
            // The other end is inside the object (it is a frame round it):
            // from the nearest side of it.
            End::On(b, None) => match b.cut(towards) {
                Some(p) => (p, b),
                None => return b.spot(b.nearest_edge(towards).0).0,
            },
        };
        let away = sub(towards, p);
        // Close together: less of a gap, not a line turned inside out.
        unit(away).map_or(p, |u| add(p, mul(u, pad(width, body).min(len(away) * 0.25))))
    };
    let a = tip(from, pb);
    let b = tip(to, a);
    // Overlapping objects would have it point backwards.
    let (a, b) = if dot(sub(b, a), d) < 0.0 && from.whole().is_some() && to.whole().is_some() { (pa, pb) } else { (a, b) };
    Routed { path: vec![a, b], mid: Some(lerp(a, b, 0.5)) }
}

/// `line` without its first stretch inside `body`, and `gap` less after
/// that.
fn trimmed(line: Vec<P>, body: Option<&Body>, gap: f32) -> Vec<P> {
    let mut line = line;
    if let Some(b) = body {
        let Some(k) = line.iter().position(|p| !b.contains(*p)) else { return Vec::new() };
        if k > 0 {
            let (mut lo, mut hi) = (line[k - 1], line[k]);
            for _ in 0..12 {
                let m = lerp(lo, hi, 0.5);
                if b.contains(m) { lo = m } else { hi = m }
            }
            line.drain(..k);
            line.insert(0, hi);
        }
    }
    let mut left = gap;
    while line.len() >= 2 {
        let l = len(sub(line[1], line[0]));
        if l > left {
            line[0] = lerp(line[0], line[1], left / l);
            break;
        }
        left -= l;
        line.remove(0);
    }
    line
}

// ---- sides -------------------------------------------------------------

/// Where a curved or right-angled line meets one end, and how.
#[derive(Debug, Clone, Copy)]
struct Port {
    tip: P,
    /// The way the line leaves the end, as it is and as the nearest of
    /// right, down, left and up.
    out: P,
    dir: P,
    /// The box kept clear of here: the object's, or just the point.
    zone: Box4,
    /// The line goes round `zone`, not through it.
    solid: bool,
    /// Free to leave another way: no object asks for this one.
    soft: bool,
}

fn point_box(p: P) -> Box4 {
    [p[0], p[1], p[0], p[1]]
}

/// The space between two boxes across and down, less than 0 for `b` left
/// of (or above) `a`; 0 where they overlap.
fn gaps(a: Box4, b: Box4) -> P {
    let one = |a0: f32, a1: f32, b0: f32, b1: f32| {
        if b0 >= a1 { b0 - a1 } else if a0 >= b1 { b1 - a0 } else { 0.0 }
    };
    [one(a[0], a[2], b[0], b[2]), one(a[1], a[3], b[1], b[3])]
}

fn holds_box(a: Box4, b: Box4) -> bool {
    a[0] < b[0] && a[1] < b[1] && a[2] > b[2] && a[3] > b[3]
}

/// The side of each object the line uses. An end free to choose takes the
/// side facing the other end, across the wider gap between them.
fn ports(from: &End, to: &End, width: f32) -> (Port, Port) {
    let clear = stub(width);
    // Where an end is as far as the other one's choice of side goes.
    let reach = |e: &End| match e {
        End::Free(p) => point_box(*p),
        End::On(b, None) => b.obb.aabb(),
        End::On(b, Some(at)) => {
            let (p, out) = b.spot(*at);
            point_box(out.map_or(p, |n| add(p, mul(n, clear))))
        }
    };
    let (ra, rb) = (reach(from), reach(to));
    // The objects themselves, for where a line's first stretch would
    // already be past the other one.
    let zone = |e: &End| match e {
        End::Free(p) => point_box(*p),
        End::On(b, _) => b.obb.aabb(),
    };
    let (za, zb) = (zone(from), zone(to));
    let mut gap = gaps(ra, rb);
    if gap == [0.0, 0.0] {
        gap = gaps(za, zb);
    }
    if gap != [0.0, 0.0] {
        let way = axis(gap);
        let (mut a, mut b) = (port(from, way), port(to, neg(way)));
        line_up(&mut a, from, &mut b, to, width);
        let (ga, gb) = (room(&a, &b), room(&b, &a));
        set_off(&mut a, from, width, ga);
        set_off(&mut b, to, width, gb);
        return (a, b);
    }
    // One object round the other (a frame and what is in it): from the
    // frame's nearest side inwards.
    let inward = |outer: Box4, inner: Box4| {
        // How far in from the frame's left, top, right and bottom.
        let d = [inner[0] - outer[0], inner[1] - outer[1], outer[2] - inner[2], outer[3] - inner[3]];
        let k = (0..4).min_by(|&i, &j| d[i].total_cmp(&d[j])).unwrap_or(0);
        SIDES[k]
    };
    let framed = |e: &End, way: P| {
        // The side the line comes from is the one facing away from it.
        let mut p = port(e, neg(way));
        (p.out, p.dir) = (way, way);
        p.solid = false;
        p.zone = point_box(p.tip);
        p
    };
    if from.whole().is_some() && holds_box(za, zb) {
        let way = inward(za, zb);
        return (framed(from, way), port(to, neg(way)));
    }
    if to.whole().is_some() && holds_box(zb, za) {
        let way = inward(zb, za);
        return (port(from, neg(way)), framed(to, way));
    }
    // They overlap: the two sides nearest each other that are not covered
    // by the other object, and nothing gone round.
    let mut best: Option<(f32, Port, Port)> = None;
    for wa in SIDES {
        for wb in SIDES {
            let (a, b) = (port(from, wa), port(to, wb));
            let (sa, sb) = (add(a.tip, mul(a.dir, clear)), add(b.tip, mul(b.dir, clear)));
            let covered = |p: P, r: Box4| p[0] > r[0] && p[0] < r[2] && p[1] > r[1] && p[1] < r[3];
            let d = sub(sa, sb);
            let mut cost = d[0].abs() + d[1].abs();
            if covered(sa, zb) || covered(a.tip, zb) {
                cost += 1e6;
            }
            if covered(sb, za) || covered(b.tip, za) {
                cost += 1e6;
            }
            if best.as_ref().is_none_or(|(c, ..)| cost < *c) {
                best = Some((cost, a, b));
            }
        }
    }
    let (_, mut a, mut b) = best.expect("sixteen pairs were tried");
    (a.solid, b.solid) = (false, false);
    set_off(&mut a, from, width, f32::MAX);
    set_off(&mut b, to, width, f32::MAX);
    (a, b)
}

/// The end's port, on the side facing `way` when it may choose.
fn port(e: &End, way: P) -> Port {
    match e {
        End::Free(p) => Port { tip: *p, out: way, dir: way, zone: point_box(*p), solid: false, soft: true },
        End::On(b, Some(at)) => match b.spot(*at) {
            (tip, Some(out)) => Port { tip, out, dir: axis(out), zone: b.obb.aabb(), solid: true, soft: false },
            // A spot inside the object: nothing to go round.
            (tip, None) => Port { tip, out: way, dir: way, zone: point_box(tip), solid: false, soft: true },
        },
        End::On(b, None) => {
            let sides = b.sides();
            let k = (0..4).max_by(|&i, &j| dot(sides[i].1, way).total_cmp(&dot(sides[j].1, way))).unwrap_or(0);
            let (tip, out) = sides[k];
            Port { tip, out, dir: axis(out), zone: b.obb.aabb(), solid: true, soft: false }
        }
    }
}

/// Free space in front of `a` up to `b`'s box.
fn room(a: &Port, b: &Port) -> f32 {
    let g = gaps(a.zone, b.zone);
    let along = dot(g, a.dir);
    if along > 0.0 { along } else { f32::MAX }
}

/// Move a port off its object's border, but never past a quarter of the
/// `room` in front of it.
fn set_off(p: &mut Port, e: &End, width: f32, room: f32) {
    if let End::On(b, at) = e {
        if at.is_none_or(|at| b.spot(at).1.is_some()) {
            p.tip = add(p.tip, mul(p.out, pad(width, b).min(room * 0.25)));
        }
    }
}

/// Two sides facing each other almost level: the ends that may move do,
/// so the line runs straight across instead of with a kink in it.
fn line_up(a: &mut Port, from: &End, b: &mut Port, to: &End, width: f32) {
    if a.dir != neg(b.dir) {
        return;
    }
    let k = if a.dir[0] != 0.0 { 1 } else { 0 };
    let off = b.tip[k] - a.tip[k];
    let side = |z: Box4| z[k + 2] - z[k];
    let slack = |e: &End, z: Box4| if e.whole().is_some() { side(z) * 0.2 } else { 0.0 };
    let (sa, sb) = (slack(from, a.zone), slack(to, b.zone));
    if off.abs() > (width * 2.0).max(8.0).min(sa + sb) {
        return;
    }
    let total = (sa + sb).max(1e-6);
    a.tip[k] += off * sa / total;
    b.tip[k] = a.tip[k];
}

// ---- curved ------------------------------------------------------------

fn cubic(p: [P; 4], n: usize, out: &mut Vec<P>) {
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let (ab, bc, cd) = (lerp(p[0], p[1], t), lerp(p[1], p[2], t), lerp(p[2], p[3], t));
        let q = lerp(lerp(ab, bc, t), lerp(bc, cd, t), t);
        if out.last() != Some(&q) {
            out.push(q);
        }
    }
}

fn curve(a: &Port, b: &Port, bend: Option<P>) -> Routed {
    let (p0, p3) = (a.tip, b.tip);
    let d = sub(p3, p0);
    let l = len(d);
    // How far the line keeps to the way it leaves an end.
    let pull = |out: P, towards: P| {
        let along = dot(out, towards);
        if along > 0.0 { (along * 0.5).max(l * 0.3) } else { l * 0.3 - along * 0.35 }
    };
    let c1 = add(p0, mul(a.out, pull(a.out, d)));
    let c2 = add(p3, mul(b.out, pull(b.out, neg(d))));
    let own = mul(add(add(p0, p3), mul(add(c1, c2), 3.0)), 0.125);
    let mut path = Vec::with_capacity(66);
    let Some(bend) = bend else {
        cubic([p0, c1, c2, p3], 64, &mut path);
        return Routed { path: at_least_two(path, p0, p3), mid: Some(own) };
    };
    // The curve cut in two at its middle, and the cut moved. The further
    // it is moved, the more the line runs through it the way the arrow
    // goes and the more a free end leans into the bend, until with two
    // free ends it is one even arc.
    let off = from_chord(bend, d);
    let mid = add(own, off);
    let w = (len(off) / (l * 0.35).max(1e-3)).min(1.0);
    let w = w * w * (3.0 - 2.0 * w);
    let through = lerp(mul(sub(add(p3, c2), add(c1, p0)), 0.125), mul(d, 1.0 / 6.0), w);
    let arc = sub(mul(mid, 2.0), lerp(p0, p3, 0.5));
    let end = |p: P, c: P, port: &Port| {
        let held = lerp(p, c, 0.5);
        if port.soft {
            return lerp(held, add(p, mul(sub(arc, p), 1.0 / 3.0)), w);
        }
        add(held, mul(port.out, dot(off, port.out).max(0.0) * 0.4 + len(off) * 0.15))
    };
    let (e1, e2) = (end(p0, c1, a), end(p3, c2, b));
    cubic([p0, e1, sub(mid, through), mid], 40, &mut path);
    cubic([mid, add(mid, through), e2, p3], 40, &mut path);
    Routed { path: at_least_two(path, p0, p3), mid: Some(mid) }
}

fn at_least_two(path: Vec<P>, a: P, b: P) -> Vec<P> {
    if path.len() >= 2 { path } else { vec![a, b] }
}

// ---- right angles ------------------------------------------------------

/// `a` grown by `by`, but only halfway to `b` where that is nearer: what
/// is kept clear round two objects never overlaps.
fn grown(a: Box4, b: Box4, by: f32) -> Box4 {
    let lim = |gap: f32| if gap > 0.0 { by.min(gap * 0.5) } else { by };
    [a[0] - lim(a[0] - b[2]), a[1] - lim(a[1] - b[3]), a[2] + lim(b[0] - a[2]), a[3] + lim(b[1] - a[3])]
}

/// Where the line may first turn: straight out of the port, at the edge
/// of what is kept clear round its object.
fn first_corner(p: &Port, clear: Box4) -> P {
    let mut s = p.tip;
    for k in 0..2 {
        if p.dir[k] > 0.0 {
            s[k] = s[k].max(clear[k + 2]);
        } else if p.dir[k] < 0.0 {
            s[k] = s[k].min(clear[k]);
        }
    }
    s
}

/// The corners of the line from `a` to `b`, ends included, each piece
/// level or upright.
fn elbow_corners(a: &Port, b: &Port, width: f32) -> Vec<P> {
    let clear = stub(width);
    let same = a.zone == b.zone;
    let (ca, cb) = if same {
        (grown(a.zone, a.zone, clear), grown(b.zone, b.zone, clear))
    } else {
        (grown(a.zone, b.zone, clear), grown(b.zone, a.zone, clear))
    };
    let (s, t) = (first_corner(a, ca), first_corner(b, cb));
    // Every line it could run along: round either object, level with
    // either end, and down the middle between them.
    let gap = gaps(a.zone, b.zone);
    let lines = |k: usize| {
        let mid = match gap[k] {
            g if g > 0.0 => Some((a.zone[k + 2] + b.zone[k]) * 0.5),
            g if g < 0.0 => Some((a.zone[k] + b.zone[k + 2]) * 0.5),
            _ => None,
        };
        let mut v = vec![s[k], t[k], ca[k], ca[k + 2], cb[k], cb[k + 2]];
        v.extend(mid);
        v.sort_by(f32::total_cmp);
        v.dedup_by(|x, y| (*x - *y).abs() < 0.01);
        (v, mid)
    };
    let ((xs, mx), (ys, my)) = (lines(0), lines(1));
    let near = |v: &[f32], x: f32| (0..v.len()).min_by(|&i, &j| (v[i] - x).abs().total_cmp(&(v[j] - x).abs())).unwrap_or(0);
    let heading = |d: P| SIDES.iter().position(|s| *s == d).unwrap_or(0);
    let start = (near(&xs, s[0]), near(&ys, s[1]), heading(a.dir));
    let goal = (near(&xs, t[0]), near(&ys, t[1]), heading(neg(b.dir)));
    let blocked = |p: P| {
        let inside = |z: Box4| p[0] > z[0] + 0.02 && p[0] < z[2] - 0.02 && p[1] > z[1] + 0.02 && p[1] < z[3] - 0.02;
        (a.solid && inside(ca)) || (b.solid && inside(cb))
    };
    let corners = shortest(&xs, &ys, start, goal, clear * 2.0, (mx, my), blocked);
    let mut pts = vec![a.tip];
    match corners {
        Some(c) => pts.extend(c),
        // Never so far: some way round is always open. A plain corner.
        None => pts.extend([s, if a.dir[0] != 0.0 { [t[0], s[1]] } else { [s[0], t[1]] }, t]),
    }
    pts.push(b.tip);
    unkinked(pts)
}

/// Dijkstra's way over the crossings of `xs` and `ys`, from `start` to
/// `goal` (crossing and heading, in `SIDES`' order), a turn costing
/// `turn`; never straight back. Of ways equally long it takes the one
/// down the `middle`.
fn shortest(
    xs: &[f32],
    ys: &[f32],
    start: (usize, usize, usize),
    goal: (usize, usize, usize),
    turn: f32,
    middle: (Option<f32>, Option<f32>),
    blocked: impl Fn(P) -> bool,
) -> Option<Vec<P>> {
    use std::cmp::Reverse;
    let id = |(x, y, h): (usize, usize, usize)| (y * xs.len() + x) * 4 + h;
    let n = xs.len() * ys.len() * 4;
    // Whole numbers, so costs order: 1/64 of a canvas unit.
    let whole = |c: f32| (f64::from(c) * 64.0).min(1e15) as u64;
    let mut cost = vec![u64::MAX; n];
    let mut prev = vec![usize::MAX; n];
    let mut todo = std::collections::BinaryHeap::new();
    cost[id(start)] = 0;
    todo.push(Reverse((0u64, start)));
    while let Some(Reverse((c, at))) = todo.pop() {
        if c > cost[id(at)] {
            continue;
        }
        if at == goal {
            let mut pts = Vec::new();
            let mut k = id(at);
            while k != usize::MAX {
                let cell = k / 4;
                pts.push([xs[cell % xs.len()], ys[cell / xs.len()]]);
                k = prev[k];
            }
            pts.reverse();
            return Some(pts);
        }
        let (x, y, h) = at;
        let mut go = |next: (usize, usize, usize), c: u64| {
            if c < cost[id(next)] {
                cost[id(next)] = c;
                prev[id(next)] = id(at);
                todo.push(Reverse((c, next)));
            }
        };
        // Turn on the spot, but not round.
        for t in [(h + 1) % 4, (h + 3) % 4] {
            go((x, y, t), c + whole(turn));
        }
        let to = match h {
            0 if x + 1 < xs.len() => (x + 1, y),
            1 if y + 1 < ys.len() => (x, y + 1),
            2 if x > 0 => (x - 1, y),
            3 if y > 0 => (x, y - 1),
            _ => continue,
        };
        let (p, q) = ([xs[x], ys[y]], [xs[to.0], ys[to.1]]);
        if blocked(lerp(p, q, 0.5)) {
            continue;
        }
        let on_middle = if h % 2 == 0 { middle.1 == Some(p[1]) } else { middle.0 == Some(p[0]) };
        let l = (q[0] - p[0]).abs() + (q[1] - p[1]).abs();
        go((to.0, to.1, h), c + whole(if on_middle { l } else { l * 1.02 }));
    }
    None
}

/// `pts` without repeated points and points along a straight piece.
fn unkinked(pts: Vec<P>) -> Vec<P> {
    let mut out: Vec<P> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last().is_some_and(|q| len(sub(p, *q)) < 0.05) {
            continue;
        }
        if let [.., o, q] = out[..] {
            let (u, v) = (sub(q, o), sub(p, q));
            if (u[0] * v[1] - u[1] * v[0]).abs() < 1e-3 * len(u) * len(v) && dot(u, v) > 0.0 {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// The piece the middle handle moves, by the index of its first corner:
/// of those between the two end pieces, the one nearest halfway.
fn middle_piece(pts: &[P]) -> Option<usize> {
    if pts.len() < 4 {
        return None;
    }
    let l = |i: usize| len(sub(pts[i + 1], pts[i]));
    let half = (0..pts.len() - 1).map(l).sum::<f32>() * 0.5;
    let mut before = 0.0;
    let mut best = (f32::MAX, 0);
    for i in 0..pts.len() - 1 {
        let off = (before + l(i) * 0.5 - half).abs();
        before += l(i);
        if i >= 1 && i + 2 < pts.len() && off < best.0 {
            best = (off, i);
        }
    }
    Some(best.1)
}

fn elbow(a: &Port, b: &Port, bend: Option<P>, width: f32) -> Routed {
    let mut pts = elbow_corners(a, b, width);
    if pts.len() < 2 {
        return Routed { path: vec![a.tip, b.tip], mid: None };
    }
    let middle = middle_piece(&pts);
    if let (Some(m), Some(bend)) = (middle, bend) {
        let upright = (pts[m][0] - pts[m + 1][0]).abs() < (pts[m][1] - pts[m + 1][1]).abs();
        let k = if upright { 0 } else { 1 };
        let own = pts[m][k];
        // The end pieces keep room for a head and never fold back into
        // their object.
        let least = head_len(width) + width;
        let (mut lo, mut hi) = (f32::MIN, f32::MAX);
        let mut keep = |p: &Port| {
            if p.dir[k] > 0.0 { lo = lo.max(p.tip[k] + least) } else if p.dir[k] < 0.0 { hi = hi.min(p.tip[k] - least) }
        };
        if m == 1 {
            keep(a);
        }
        if m + 3 == pts.len() {
            keep(b);
        }
        // No room at all: it stays where it was.
        let to = if lo <= hi { (own + bend[k]).clamp(lo, hi) } else { own };
        pts[m][k] = to;
        pts[m + 1][k] = to;
    }
    let mid = middle.map(|m| lerp(pts[m], pts[m + 1], 0.5));
    Routed { path: rounded(&pts, stub(width) * 0.5), mid }
}

/// `pts` with its corners rounded to radius `r`, less where the pieces
/// are short.
fn rounded(pts: &[P], r: f32) -> Vec<P> {
    let mut out = vec![pts[0]];
    for i in 1..pts.len() - 1 {
        let (p, q, s) = (pts[i - 1], pts[i], pts[i + 1]);
        let (u, v) = (sub(p, q), sub(s, q));
        let (lu, lv) = (len(u), len(v));
        // An end piece has only one corner to share its length with.
        let share = |l: f32, end: bool| if end { l * 0.8 } else { l * 0.5 };
        let r = r.min(share(lu, i == 1)).min(share(lv, i + 2 == pts.len()));
        if r < 0.05 || lu < 1e-3 || lv < 1e-3 {
            out.push(q);
            continue;
        }
        let (a, b) = (add(q, mul(u, r / lu)), add(q, mul(v, r / lv)));
        // A quarter circle about the corner's inner side.
        let c = sub(add(a, b), q);
        const N: usize = 8;
        for k in 0..=N {
            let (s, co) = (k as f32 / N as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
            out.push(add(c, add(mul(sub(a, c), co), mul(sub(b, c), s))));
        }
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// The way a line sets out from its first point.
pub fn first_way<'a>(mut line: impl Iterator<Item = &'a P>) -> P {
    let Some(&start) = line.next() else { return [1.0, 0.0] };
    line.find_map(|p| unit(sub(*p, start))).unwrap_or([1.0, 0.0])
}

/// The way an arrow's head points: along the last stretch of `path`, as
/// long as the head.
pub fn head_way(path: &[P], head: f32) -> P {
    let Some(&tip) = path.last() else { return [1.0, 0.0] };
    let mut left = head;
    let mut from = tip;
    for p in path.iter().rev().skip(1) {
        let l = len(sub(*p, from));
        if l >= left {
            from = lerp(from, *p, left / l);
            break;
        }
        left -= l;
        from = *p;
    }
    unit(sub(tip, from)).unwrap_or([1.0, 0.0])
}

/// Where the two lines of the head at the end of `path` end, each `head`
/// long and 25° off the line.
pub fn head_ends(path: &[P], head: f32) -> [P; 2] {
    let Some(&tip) = path.last() else { return [[0.0; 2]; 2] };
    let way = head_way(path, head);
    let (s, c) = 25.0_f32.to_radians().sin_cos();
    [s, -s].map(|s| sub(tip, mul([way[0] * c - way[1] * s, way[0] * s + way[1] * c], head)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(x0: f32, y0: f32, x1: f32, y1: f32) -> Body {
        Body::of_box([x0, y0, x1, y1])
    }

    fn whole(b: Body) -> End {
        End::On(b, None)
    }

    /// Every piece level or upright, none doubling back.
    fn square(pts: &[P]) -> bool {
        pts.windows(2).all(|w| (w[0][0] - w[1][0]).abs() < 0.05 || (w[0][1] - w[1][1]).abs() < 0.05)
            && pts.windows(3).all(|w| dot(sub(w[1], w[0]), sub(w[2], w[1])) > -1e-3)
    }

    fn corners(from: &End, to: &End) -> Vec<P> {
        let (a, b) = ports(from, to, 4.0);
        elbow_corners(&a, &b, 4.0)
    }

    /// No part of the line inside the box.
    fn clears(pts: &[P], b: &Body) -> bool {
        pts.windows(2).all(|w| (0..=50).all(|i| !b.contains(lerp(w[0], w[1], i as f32 / 50.0))))
    }

    #[test]
    fn a_straight_arrow_runs_from_edge_to_edge() {
        let (a, b) = (boxed(0.0, 0.0, 100.0, 100.0), boxed(300.0, 0.0, 400.0, 100.0));
        let r = route(RouteKind::Straight, &whole(a), &whole(b), None, 4.0);
        assert_eq!(r.path, vec![[105.0, 50.0], [295.0, 50.0]], "a small gap at each end");
        // A round one is met on its curve, not its box's corner.
        let round = Body { round: true, ..b };
        let r = route(RouteKind::Straight, &End::Free([200.0, -100.0]), &whole(round), None, 4.0);
        let d = len(sub(r.path[1], [350.0, 50.0]));
        assert!((d - 55.0).abs() < 0.1, "{d}");
        // Free ends stay where they are put.
        let r = route(RouteKind::Straight, &End::Free([1.0, 2.0]), &End::Free([3.0, 9.0]), None, 4.0);
        assert_eq!(r.path, vec![[1.0, 2.0], [3.0, 9.0]]);
    }

    #[test]
    fn a_bent_straight_arrow_is_an_arc_through_the_handle() {
        let (a, b) = (End::Free([0.0, 0.0]), End::Free([200.0, 0.0]));
        let bend = bend_to(RouteKind::Straight, &a, &b, 4.0, [100.0, 60.0], 3.0);
        let r = route(RouteKind::Straight, &a, &b, bend, 4.0);
        assert!(r.path.iter().any(|p| len(sub(*p, [100.0, 60.0])) < 0.5));
        assert_eq!((r.path[0], r.path[r.path.len() - 1]), ([0.0, 0.0], [200.0, 0.0]));
        assert!(len(sub(r.mid.unwrap(), [100.0, 60.0])) < 1e-3);
        // Dragged back onto the line: straight again.
        assert_eq!(bend_to(RouteKind::Straight, &a, &b, 4.0, [101.0, 1.0], 3.0), None);
        // Attached, it stops at the objects' edges.
        let (oa, ob) = (boxed(0.0, 0.0, 100.0, 100.0), boxed(300.0, 0.0, 400.0, 100.0));
        let r = route(RouteKind::Straight, &whole(oa), &whole(ob), Some([0.0, 0.4]), 4.0);
        assert!(clears(&r.path, &oa) && clears(&r.path, &ob), "{:?}", r.path);
    }

    #[test]
    fn a_curve_leaves_and_meets_its_objects_square_on() {
        let (a, b) = (boxed(0.0, 0.0, 100.0, 100.0), boxed(300.0, 200.0, 400.0, 300.0));
        let r = route(RouteKind::Curved, &whole(a), &whole(b), None, 4.0);
        let n = r.path.len();
        assert_eq!((r.path[0], r.path[n - 1]), ([105.0, 50.0], [295.0, 250.0]));
        let (first, last) = (unit(sub(r.path[1], r.path[0])).unwrap(), unit(sub(r.path[n - 1], r.path[n - 2])).unwrap());
        assert!(first[0] > 0.99 && last[0] > 0.99, "{first:?} {last:?}");
        // Its handle is on it, and dragging that takes the line along.
        let to = [180.0, 20.0];
        let bend = bend_to(RouteKind::Curved, &whole(a), &whole(b), 4.0, to, 3.0);
        let bent = route(RouteKind::Curved, &whole(a), &whole(b), bend, 4.0);
        assert!(len(sub(bent.mid.unwrap(), to)) < 0.1);
        assert!(bent.path.iter().any(|p| len(sub(*p, to)) < 0.1));
        assert!(bent.path.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
    }

    #[test]
    fn right_angles_take_the_sides_that_face_each_other() {
        let a = boxed(0.0, 0.0, 100.0, 100.0);
        // Beside it and lower: out of the right, down the middle, in at the left.
        let p = corners(&whole(a), &whole(boxed(300.0, 200.0, 400.0, 300.0)));
        assert_eq!(p, vec![[105.0, 50.0], [200.0, 50.0], [200.0, 250.0], [295.0, 250.0]]);
        // Below it, further than beside it: out of the bottom.
        let p = corners(&whole(a), &whole(boxed(120.0, 300.0, 220.0, 400.0)));
        assert_eq!((p[0], p[p.len() - 1]), ([50.0, 105.0], [170.0, 295.0]));
        // Level: one straight line, also when just off level.
        assert_eq!(corners(&whole(a), &whole(boxed(300.0, 0.0, 400.0, 100.0))).len(), 2);
        assert_eq!(corners(&whole(a), &whole(boxed(300.0, 5.0, 400.0, 105.0))).len(), 2);
    }

    #[test]
    fn right_angles_go_round_objects_never_through() {
        let a = boxed(0.0, 0.0, 100.0, 100.0);
        // Every place of the other object round this one, near and far, and
        // every pair of sides.
        let sides = [None, Some([1.0, 0.0]), Some([0.0, 1.0]), Some([-1.0, 0.0]), Some([0.0, -1.0]), Some([1.0, 0.6])];
        for dx in [-400.0, -130.0, -40.0, 0.0, 60.0, 115.0, 300.0] {
            for dy in [-350.0, -125.0, 0.0, 30.0, 110.0, 280.0_f32] {
                let b = boxed(dx, dy, dx + 90.0, dy + 70.0);
                if gaps(a.obb.aabb(), b.obb.aabb()) == [0.0, 0.0] {
                    continue; // overlapping: nothing to go round
                }
                for sa in sides {
                    for sb in sides {
                        let p = corners(&End::On(a, sa), &End::On(b, sb));
                        assert!(square(&p), "{sa:?} {sb:?} at {dx},{dy}: {p:?}");
                        assert!(clears(&p, &a) && clears(&p, &b), "{sa:?} {sb:?} at {dx},{dy}: {p:?}");
                        assert!(p.len() <= 8, "no needless corners: {p:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn overlapping_and_framed_objects_still_get_a_line() {
        let frame = boxed(0.0, 0.0, 500.0, 400.0);
        let inside = boxed(100.0, 150.0, 180.0, 200.0);
        for kind in RouteKind::ALL {
            for (f, t) in [(frame, inside), (inside, frame), (frame, boxed(400.0, 300.0, 700.0, 600.0)), (frame, frame)] {
                let r = route(kind, &whole(f), &whole(t), None, 4.0);
                assert!(r.path.len() >= 2, "{kind:?}");
                assert!(r.path.iter().all(|p| p[0].is_finite() && p[1].is_finite()), "{kind:?} {:?}", r.path);
            }
        }
        // From the frame's nearest side, straight in.
        let p = corners(&whole(frame), &whole(inside));
        assert_eq!(p[0][0], 0.0, "{p:?}");
        assert!(square(&p) && p[1][0] > 0.0, "{p:?}");
        // An arrow from an object's one side to another goes round it.
        let p = corners(&End::On(frame, Some([1.0, 0.0])), &End::On(frame, Some([0.0, -1.0])));
        assert!(square(&p) && clears(&p, &frame), "{p:?}");
    }

    #[test]
    fn the_middle_piece_moves_but_leaves_room_at_the_ends() {
        let (a, b) = (whole(boxed(0.0, 0.0, 100.0, 100.0)), whole(boxed(300.0, 200.0, 400.0, 300.0)));
        let own = route(RouteKind::Elbow, &a, &b, None, 4.0);
        assert_eq!(own.mid, Some([200.0, 150.0]));
        let bend = bend_to(RouteKind::Elbow, &a, &b, 4.0, [150.0, 90.0], 3.0);
        assert_eq!(bend, Some([-50.0, 0.0]), "sideways only");
        assert_eq!(route(RouteKind::Elbow, &a, &b, bend, 4.0).mid, Some([150.0, 150.0]));
        // Dragged into the object: it stops short of it.
        let far = route(RouteKind::Elbow, &a, &b, Some([-900.0, 0.0]), 4.0);
        assert!(far.mid.unwrap()[0] > 115.0, "{:?}", far.mid);
        // A line with no middle piece has no handle.
        let level = whole(boxed(300.0, 0.0, 400.0, 100.0));
        assert_eq!(route(RouteKind::Elbow, &a, &level, None, 4.0).mid, None);
    }

    #[test]
    fn an_end_on_a_spot_turns_and_grows_with_its_object() {
        let mut b = boxed(0.0, 0.0, 100.0, 40.0);
        let (p, out) = b.spot([1.0, 0.0]);
        assert_eq!((p, out), ([100.0, 20.0], Some([1.0, 0.0])));
        b.obb.angle = std::f32::consts::FRAC_PI_2;
        let (p, out) = b.spot([1.0, 0.0]);
        assert!(len(sub(p, [50.0, 70.0])) < 1e-3 && len(sub(out.unwrap(), [0.0, 1.0])) < 1e-3);
        // A spot inside points nowhere.
        assert_eq!(b.spot([0.2, 0.3]).1, None);
        // The nearest edge from in and outside.
        let b = boxed(0.0, 0.0, 100.0, 40.0);
        let (at, d) = b.nearest_edge([95.0, 20.0]);
        assert_eq!((at, d), ([1.0, 0.0], 5.0));
        let (at, d) = b.nearest_edge([50.0, -8.0]);
        assert_eq!((at, d), ([0.0, -1.0], 8.0));
    }

    #[test]
    fn a_bend_keeps_its_shape_under_moves_and_mirrors() {
        let (a, b) = ([0.0, 0.0], [100.0, 0.0]);
        let mut r = ArrowRoute { bend: Some([0.0, 0.5]), path: vec![a, b], ..Default::default() };
        r.apply_affine(&Affine::rotate_about([0.0, 0.0], 0.7), a, b);
        let bend = r.bend.unwrap();
        assert!(bend[0].abs() < 1e-5 && (bend[1] - 0.5).abs() < 1e-5);
        // Flipped top to bottom it hangs on the other side.
        let mut r = ArrowRoute { bend: Some([0.0, 0.5]), path: vec![a, b], ..Default::default() };
        r.apply_affine(&Affine::scale_about([0.0, 0.0], 1.0, -1.0), a, b);
        assert!((r.bend.unwrap()[1] + 0.5).abs() < 1e-5);
    }

    #[test]
    fn the_head_points_along_the_end_of_the_line() {
        assert_eq!(head_way(&[[0.0, 0.0], [10.0, 0.0]], 5.0), [1.0, 0.0]);
        let w = head_way(&[[0.0, 0.0], [0.0, 90.0], [0.0, 100.0]], 18.0);
        assert!(w[1] > 0.999);
        assert_eq!(head_way(&[[3.0, 3.0], [3.0, 3.0]], 5.0), [1.0, 0.0], "a point points right");
    }
}
