//! Portals: what joins objects on different slides.
//!
//! An arrow never leaves its slide. To point at something on another one
//! it runs into a circle, and a matching circle there starts the arrows
//! that go on: two ellipses that know each other by id (`Portal`). A circle
//! is an object like any other, so arrows, moving, undo and saving need
//! nothing of their own.
//!
//! Which slide a circle leads to is looked up, never stored
//! (`CanvasManager::settle_portals`): slides can be moved, renamed, deleted
//! and brought back, and what the circle says is always what is there.

use serde::{Deserialize, Serialize};

use super::arrow::{Body, RouteKind};
use super::canvas::{shape_bounds, Canvas, Hold};
use super::shape::{fresh_group_id, BorderStyle, Shape};
use super::CanvasManager;

type P = [f32; 2];
/// `[x0, y0, x1, y1]`, canvas units.
type Box4 = [f32; 4];
/// A slide's pan and zoom.
pub type View = (P, f32);

/// What makes an ellipse one of a pair of circles that join two slides
/// (`Shape::Ellipse::portal`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Portal {
    /// The pair's id, the lowest bit telling its two circles apart: so a
    /// circle that is there twice for a while (moved to another slide, and
    /// the move undone on one of them) is never taken for its own partner.
    pub id: u64,
    /// Where it leads. Looked up, never saved.
    #[serde(skip)]
    pub link: PortalLink,
}

/// Where a circle leads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PortalLink {
    /// Not known yet: slides are still being read, and its partner may be
    /// on one of them.
    #[default]
    Unread,
    /// To this slide (an index), of this name.
    To { slide: usize, name: String },
    /// Its partner is on no slide.
    Gone,
}

/// Where a circle is on its slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalSpot {
    pub id: u64,
    pub layer: usize,
    pub shape: usize,
}

impl Portal {
    /// The two circles of a new pair.
    pub fn pair() -> [Portal; 2] {
        let id = fresh_group_id() << 1;
        [id, id | 1].map(|id| Portal { id, link: PortalLink::Unread })
    }

    pub fn partner(&self) -> u64 {
        self.id ^ 1
    }
}

impl PortalLink {
    /// Whether this is what `at` (a slide and its name) and `unread` (some
    /// slides are still being read) come to.
    fn says(&self, at: Option<(usize, &str)>, unread: bool) -> bool {
        match (self, at) {
            (PortalLink::To { slide, name }, Some((i, n))) => *slide == i && name == n,
            (PortalLink::Unread, None) => unread,
            (PortalLink::Gone, None) => !unread,
            _ => false,
        }
    }

    /// The slide it leads to, in words: "slide 3", or its name after that.
    pub fn slide_label(&self) -> Option<String> {
        match self {
            PortalLink::To { slide, name } if name.is_empty() => Some(format!("slide {}", slide + 1)),
            PortalLink::To { slide, name } => Some(format!("slide {} · {name}", slide + 1)),
            _ => None,
        }
    }
}

/// The circles of slide `c`.
pub(super) fn spots(c: &Canvas) -> Vec<PortalSpot> {
    let mut out = Vec::new();
    for (layer, l) in c.layers.iter().enumerate() {
        out.extend(l.shapes.iter().enumerate().filter_map(|(shape, s)| Some(PortalSpot { id: s.portal()?.id, layer, shape })));
    }
    out
}

// ---- where a new one goes ----------------------------------------------

/// Radius of a new circle, in screen pixels: a slide's name fits in it.
const RADIUS_PX: f32 = 52.0;

/// A circle of radius `r` about `at`.
fn circle(at: P, r: f32, color: [u8; 4], portal: Portal) -> Shape {
    Shape::Ellipse {
        a: [at[0] - r, at[1] - r],
        b: [at[0] + r, at[1] + r],
        color,
        stroke_width: r * 0.04,
        border: BorderStyle::Solid,
        filled: false,
        rotation: 0.0,
        pin: 0,
        group: 0,
        tags: Vec::new(),
        turn: 0.0,
        anchor: 0,
        portal: Some(Box::new(portal)),
    }
}

/// What a circle takes up, with some air.
fn room(at: P, r: f32) -> Box4 {
    [at[0] - 1.3 * r, at[1] - 1.3 * r, at[0] + 1.3 * r, at[1] + 1.3 * r]
}

/// Where the circle of an arrow let go at `at` goes, `from` being what the
/// arrow starts on: right there, or as much further on as it takes for the
/// arrow to be seen.
fn beyond(from: &Body, at: P, r: f32) -> P {
    let edge = from.spot(from.nearest_edge(at).0).0;
    let way = [at[0] - edge[0], at[1] - edge[1]];
    let far = way[0].hypot(way[1]);
    let least = 2.2 * r;
    if far >= least {
        return at;
    }
    // On the very outline: away from the middle.
    let (way, far) = if far > 1e-3 * r { (way, far) } else {
        let c = from.obb.center;
        let way = [at[0] - c[0], at[1] - c[1]];
        (way, way[0].hypot(way[1]).max(1e-6))
    };
    [0, 1].map(|k| edge[k] + way[k] / far * least)
}

fn meet(a: Box4, b: Box4) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn union(a: Box4, b: Box4) -> Box4 {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// What there is to see on `c`, a box each. Not arrows, whose boxes are
/// mostly empty.
fn taken(c: &Canvas) -> Vec<Box4> {
    let mut out = Vec::new();
    for l in c.layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
        out.extend(l.image.as_ref().map(|img| {
            let ([x, y], [w, h]) = (img.canvas_origin, img.extent());
            [x, y, x + w, y + h]
        }));
        out.extend(l.shapes.iter().filter(|s| !matches!(s, Shape::Arrow { .. })).map(shape_bounds));
        out.extend(l.strokes.iter().filter_map(|s| s.bounds()));
    }
    out
}

/// A place in `view` where a circle of radius `r` covers none of `taken`:
/// `want` when that will do, else the nearest to it.
fn free_spot(want: P, r: f32, view: Box4, taken: &[Box4]) -> Option<P> {
    let near: Vec<Box4> = taken.iter().copied().filter(|t| meet(*t, view)).collect();
    let free = |p: P| {
        let b = room(p, r);
        b[0] >= view[0] && b[1] >= view[1] && b[2] <= view[2] && b[3] <= view[3] && !near.iter().any(|t| meet(*t, b))
    };
    if free(want) {
        return Some(want);
    }
    // No finer than a hundred steps across: enough at any view.
    let step = r.max((view[2] - view[0]).max(view[3] - view[1]) / 100.0);
    let steps = |lo: f32, hi: f32| (0..=((hi - lo) / step) as usize).map(move |i| lo + i as f32 * step);
    let far = |p: P| (p[0] - want[0]).hypot(p[1] - want[1]);
    let mut cells: Vec<P> = steps(view[1], view[3]).flat_map(|y| steps(view[0], view[2]).map(move |x| [x, y])).collect();
    cells.sort_by(|a, b| far(*a).total_cmp(&far(*b)));
    cells.into_iter().find(|p| free(*p))
}

/// What `view` shows in `area` (`[x, y, width, height]`, points), in
/// canvas units.
pub fn shown((pan, zoom): View, area: Box4) -> Box4 {
    let at = |x: f32, y: f32| [(x - pan[0]) / zoom, (y - pan[1]) / zoom];
    let ([x0, y0], [x1, y1]) = (at(area[0], area[1]), at(area[0] + area[2], area[1] + area[3]));
    [x0, y0, x1, y1]
}

/// Where the circle on the slide gone to is put, its radius, and the view
/// to show it in: on free ground in the view the slide has (`seen`), at
/// its left. When there is none, or nothing of the slide shows there, in a
/// view of all of it, beside everything. `fit` gives the view that shows
/// a box whole in `area`; `covered` are the parts of the screen some panel
/// is over, boxes like `area`.
pub fn arrival(c: &Canvas, seen: View, area: Box4, covered: &[Box4], fit: impl Fn(Box4) -> View) -> (P, f32, View) {
    let mut taken = taken(c);
    let all = taken.iter().copied().reduce(union);
    let seen = match all {
        Some(all) if !taken.iter().any(|t| meet(*t, shown(seen, area))) => fit(all),
        _ => seen,
    };
    let (view, r) = (shown(seen, area), RADIUS_PX / seen.1);
    let want = [view[0] + 3.0 * r, (view[1] + view[3]) * 0.5];
    taken.extend(covered.iter().map(|b| shown(seen, *b)));
    if let Some(p) = free_spot(want, r, view, &taken) {
        return (p, r, seen);
    }
    let Some(all) = all else { return (want, r, seen) };
    let r = RADIUS_PX / fit(all).1;
    let mid = [(all[0] + all[2]) * 0.5, (all[1] + all[3]) * 0.5];
    // Left of it all, above, to the right, below: the first in the clear.
    let sides = [[all[0] - 4.0 * r, mid[1]], [mid[0], all[1] - 4.0 * r], [all[2] + 4.0 * r, mid[1]], [mid[0], all[3] + 4.0 * r]];
    let beside = sides.map(|p| (p, r, fit(union(all, room(p, r)))));
    let clear = |(p, r, view): &(P, f32, View)| !covered.iter().any(|b| meet(shown(*view, *b), room(*p, *r)));
    beside.into_iter().find(clear).unwrap_or(beside[0])
}

/// The view to look at the circle in box `b` from: `seen`, when the circle
/// is whole in `area` and big enough to make out there. Else centred on it,
/// at the zoom `seen` has if that will do.
pub fn view_of(b: Box4, seen: View, area: Box4) -> View {
    const LEAST_PX: f32 = 14.0;
    const MOST_PX: f32 = 90.0;
    let r = ((b[2] - b[0]).min(b[3] - b[1]) * 0.5).max(1e-3);
    let v = shown(seen, area);
    let whole = b[0] >= v[0] && b[1] >= v[1] && b[2] <= v[2] && b[3] <= v[3];
    if whole && r * seen.1 >= LEAST_PX {
        return seen;
    }
    let zoom = seen.1.clamp(LEAST_PX * 1.5 / r, MOST_PX / r);
    let pan = |k: usize| area[k] + area[k + 2] * 0.5 - (b[k] + b[k + 2]) * 0.5 * zoom;
    ([pan(0), pan(1)], zoom)
}

/// An arrow drawn from an object and let go in the open: it stays as it is
/// or goes on to another slide, as the user picks.
#[derive(Debug, Clone)]
pub struct LooseArrow {
    pub arrow: Shape,
    pub kind: RouteKind,
    /// What it starts on.
    pub from: Hold,
    /// Where it was let go.
    pub at: P,
}

/// One slide's side of a connection, made: what the other side needs.
#[derive(Debug, Clone, PartialEq)]
pub struct HalfLink {
    /// The circle to put on the other slide.
    pub portal: Portal,
    pub color: [u8; 4],
}

impl CanvasManager {
    /// Have every circle say where it leads (`PortalLink`): once a frame,
    /// after `Canvas::settle_arrows` found the circles. Not an edit: no slide
    /// is flagged for the autosave.
    pub(super) fn settle_portals(&mut self) {
        if self.canvases.iter().flatten().all(|c| c.portals.is_empty()) {
            return;
        }
        let unread = self.canvases.iter().any(Option::is_none);
        let mut at: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
        for (i, c) in self.canvases.iter().enumerate() {
            for p in c.iter().flat_map(|c| &c.portals) {
                at.entry(p.id).or_insert(i);
            }
        }
        for c in self.canvases.iter_mut().flatten() {
            let Canvas { layers, portals, .. } = c;
            for spot in portals.iter() {
                let Some(p) = layers.get_mut(spot.layer).and_then(|l| l.shapes.get_mut(spot.shape)).and_then(Shape::portal_mut) else { continue };
                let to = at.get(&p.partner()).map(|&i| (i, self.names.get(i).map_or("", String::as_str)));
                if !p.link.says(to, unread) {
                    p.link = match to {
                        Some((slide, name)) => PortalLink::To { slide, name: name.to_string() },
                        None if unread => PortalLink::Unread,
                        None => PortalLink::Gone,
                    };
                }
            }
        }
    }

    /// The slide circle `id` is on, and where on it.
    pub fn portal_at(&self, id: u64) -> Option<(usize, PortalSpot)> {
        self.canvases.iter().enumerate().find_map(|(i, c)| {
            let spot = c.as_ref()?.portals.iter().find(|p| p.id == id)?;
            Some((i, *spot))
        })
    }

    /// Give pasted circles their link back, `ids` as they had it before
    /// (`None` for other shapes): cut and pasted, a circle still leads
    /// where it did. Not while a circle with that id is there: a copy leads
    /// nowhere, or three would share one link.
    pub fn relink_pasted(&mut self, shapes: &mut [Shape], ids: &[Option<u64>]) {
        if ids.iter().all(Option::is_none) || self.canvases.iter().any(Option::is_none) {
            return;
        }
        self.settle_arrows();
        for (s, id) in shapes.iter_mut().zip(ids) {
            if let Some(id) = id.filter(|&id| self.portal_at(id).is_none()) {
                s.set_portal(Some(Portal { id, link: PortalLink::Unread }));
            }
        }
    }

    /// Slide `idx`, read now if it was not yet.
    pub fn read_in(&mut self, idx: usize) -> Option<&Canvas> {
        if idx >= self.canvases.len() {
            return None;
        }
        self.ensure_loaded(idx);
        self.slide(idx)
    }

    /// This slide's half of taking `loose` on to another slide, one undo
    /// step: a circle where it was let go, and the arrow into it. `None` on
    /// a slide that takes no edits.
    pub fn connect_here(&mut self, loose: LooseArrow) -> Option<HalfLink> {
        if !self.active_editable() {
            return None;
        }
        let c = self.canvases[self.active].as_mut()?;
        let LooseArrow { arrow, kind, from, at } = loose;
        let r = RADIUS_PX / c.zoom.max(1e-3);
        let [here, there] = Portal::pair();
        let color = arrow.color();
        c.add_circle(circle(beyond(&from.body, at, r), r, color, here), from, arrow, kind);
        c.dirty = true;
        Some(HalfLink { portal: there, color })
    }

    /// The other half: `half`'s circle on slide `to`, about `at`. One undo
    /// step there. On its active layer, or a layer that shows when that one
    /// is hidden. False when the slide takes none.
    pub fn connect_there(&mut self, to: usize, half: &HalfLink, at: P, r: f32) -> bool {
        if self.is_locked(to) {
            return false;
        }
        let Some(Some(c)) = self.canvases.get_mut(to) else { return false };
        let shows = |i: usize| c.layers.get(i).is_some_and(|l| l.visible && l.opacity > 0.0);
        let li = if shows(c.active_layer) { c.active_layer } else { (0..c.layers.len()).rev().find(|&i| shows(i)).unwrap_or(c.active_layer) };
        c.insert_objects(li, Vec::new(), vec![circle(at, r, half.color, half.portal.clone())]);
        self.settle_arrows();
        true
    }
}

#[cfg(test)]
pub mod tests_support {
    use super::*;

    /// An arrow drawn on `c` from what is at `a`, let go in the open at `b`.
    pub fn loose(c: &Canvas, a: P, b: P, color: [u8; 4]) -> LooseArrow {
        let from = c.arrow_target(a, 1.0 / c.zoom, false).expect("something to start on");
        let arrow = Shape::Arrow { a, b, color, stroke_width: 4.0, border: BorderStyle::Solid, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None };
        LooseArrow { arrow, kind: RouteKind::Curved, from, at: b }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::loose;
    use super::*;
    use crate::canvas::affine::Affine;
    use crate::canvas::canvas::regroup_copies;
    use crate::canvas::shape::tests_support::rect;

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// The arrow from what is at `a` on the active slide, let go at `b`,
    /// goes on: this slide's half of it.
    fn connect(m: &mut CanvasManager, a: P, b: P) -> Option<HalfLink> {
        let l = loose(m.active(), a, b, RED);
        m.connect_here(l)
    }

    fn slide(boxes: &[[f32; 4]]) -> Canvas {
        let mut c = Canvas::default();
        for b in boxes {
            c.add_shape(rect([b[0], b[1]], [b[2], b[3]]));
        }
        c
    }

    /// Three slides, a box on each of the first two, joined: slide 0's box
    /// leads to slide 1. Its circle there is about `[200, 450]`.
    fn joined() -> CanvasManager {
        let mut m = CanvasManager::for_tests(vec![slide(&[[100.0, 100.0, 300.0, 200.0]]), slide(&[[800.0, 400.0, 900.0, 500.0]]), Canvas::default()]);
        let half = connect(&mut m, [200.0, 150.0], [700.0, 150.0]).expect("connected");
        assert_eq!(half.color, RED, "in the arrow's colour");
        assert!(m.connect_there(1, &half, [200.0, 450.0], 30.0));
        m
    }

    fn portal(m: &CanvasManager, slide: usize) -> Option<&Portal> {
        m.slide(slide)?.layers.iter().flat_map(|l| &l.shapes).find_map(Shape::portal)
    }

    fn link(m: &CanvasManager, slide: usize) -> PortalLink {
        portal(m, slide).expect("a circle").link.clone()
    }

    fn to(slide: usize, name: &str) -> PortalLink {
        PortalLink::To { slide, name: name.into() }
    }

    fn arrows(c: &Canvas) -> Vec<&Shape> {
        c.layers.iter().flat_map(|l| &l.shapes).filter(|s| matches!(s, Shape::Arrow { .. })).collect()
    }

    #[test]
    fn connecting_puts_an_arrow_into_a_circle_here_and_a_circle_there() {
        let mut m = joined();
        assert_eq!((link(&m, 0), link(&m, 1)), (to(1, ""), to(0, "")));
        let c = m.slide(0).unwrap();
        let [arrow] = arrows(c)[..] else { panic!("one arrow") };
        assert!(arrow.route().unwrap().is_held(), "from the box to the circle");
        let shapes = &c.layers[0].shapes;
        let r = arrow.route().unwrap();
        assert_eq!((r.from.unwrap().obj, r.to.unwrap().obj), (shapes[0].anchor(), shapes[1].anchor()));
        assert_eq!(shapes[1].obb().center, [700.0, 150.0], "where it was let go");
        assert!(m.slide(1).unwrap().dirty && m.slide(0).unwrap().dirty, "both are saved");
        // One step each, on its own slide.
        assert_eq!(m.slide(0).unwrap().undo_log.len(), 2, "the box, then all of the connection");
        m.undo_active();
        assert_eq!(m.slide(0).unwrap().layers[0].shapes.len(), 1);
        m.settle_arrows();
        assert_eq!(link(&m, 1), PortalLink::Gone);
        m.redo_active();
        m.settle_arrows();
        assert_eq!((link(&m, 0), link(&m, 1)), (to(1, ""), to(0, "")), "redone, they find each other again");
    }

    #[test]
    fn the_link_follows_slides_moved_renamed_deleted_and_brought_back() {
        let mut m = joined();
        m.rename(1, "Ideas");
        m.settle_arrows();
        assert_eq!(link(&m, 0), to(1, "Ideas"));
        m.go_to(1);
        m.delete_active();
        m.settle_arrows();
        assert_eq!(link(&m, 0), PortalLink::Gone);
        m.restore_deleted().unwrap();
        m.settle_arrows();
        assert_eq!(link(&m, 0), to(1, "Ideas"));
        // Moved, on slides of its own: not while a delete is being saved.
        let mut m = joined();
        m.rename(1, "Ideas");
        m.move_slide(1, 2).unwrap();
        m.settle_arrows();
        assert_eq!((link(&m, 0), link(&m, 2)), (to(2, "Ideas"), to(0, "")));
    }

    /// Looking the links up is no edit, and a slide with circles is saved
    /// only when it was changed.
    #[test]
    fn keys_follow_an_arrow_through_a_circle_and_back() {
        use crate::canvas::hit::Selection;
        use crate::tools::hop::{beyond, follow, Dir, Step};
        let there = slide(&[[600.0, 0.0, 700.0, 100.0], [600.0, 300.0, 700.0, 400.0]]);
        let mut m = CanvasManager::for_tests(vec![slide(&[[0.0, 0.0, 100.0, 100.0]]), there]);
        let half = connect(&mut m, [50.0, 50.0], [400.0, 50.0]).expect("half a link");
        assert!(m.connect_there(1, &half, [300.0, 50.0], 50.0));
        m.settle_arrows();
        let sel = |i: usize| Selection { strokes: vec![], shapes: vec![i] };
        let through = |m: &CanvasManager, on: usize, from: usize, dir: Dir| {
            let Some(Step::Through { circle, .. }) = follow(m.slide(on).unwrap(), &sel(from), dir) else { return None };
            let (to, spot) = m.portal_at(circle ^ 1)?;
            Some((to, beyond(m.slide(to).unwrap(), spot)?.1.shapes))
        };
        let circle = |m: &CanvasManager, on: usize| m.slide(on).unwrap().portals[0].shape;
        let (here, there) = (circle(&m, 0), circle(&m, 1));
        assert_eq!(through(&m, 0, 0, Dir::Right), Some((1, vec![there])), "joined to nothing there: the circle");
        assert_eq!(through(&m, 0, here, Dir::Right), Some((1, vec![there])), "straight on through it");
        assert_eq!(follow(m.slide(0).unwrap(), &sel(here), Dir::Left), Some(Step::To(0, sel(0))));
        assert_eq!(follow(m.slide(0).unwrap(), &sel(here), Dir::Up), None);

        let join = |m: &mut CanvasManager, y: f32| {
            m.go_to(1);
            let c = m.active_mut();
            let (from, to) = (c.circle_hold(half.portal.id), c.arrow_target([650.0, y], 1.0, false));
            assert!(from.is_some() && to.is_some());
            c.add_arrow(loose(c, [650.0, y], [0.0, 0.0], RED).arrow, RouteKind::Curved, from, to);
            m.settle_arrows();
        };
        join(&mut m, 50.0);
        assert_eq!(through(&m, 0, 0, Dir::Right), Some((1, vec![0])), "to the one object it is joined to");
        assert_eq!(through(&m, 1, 0, Dir::Left), Some((0, vec![0])), "and back");
        join(&mut m, 350.0);
        assert_eq!(through(&m, 0, 0, Dir::Right), Some((1, vec![there])), "two: the circle, to choose from");
        assert_eq!(follow(m.slide(1).unwrap(), &sel(there), Dir::Right), Some(Step::To(0, sel(0))), "the one in line");
        assert_eq!(through(&m, 1, there, Dir::Left), Some((0, vec![0])));
    }

    #[test]
    fn finding_where_circles_lead_saves_nothing() {
        let mut m = joined();
        for c in m.canvases.iter_mut().flatten() {
            c.dirty = false;
        }
        let stamps: Vec<_> = (0..3).map(|i| m.slide(i).unwrap().edit_stamp()).collect();
        m.rename(1, "Ideas");
        m.settle_arrows();
        assert_eq!(link(&m, 0), to(1, "Ideas"));
        for (i, stamp) in stamps.iter().enumerate() {
            let c = m.slide(i).unwrap();
            assert!(!c.dirty && c.edit_stamp() == *stamp, "slide {i}");
        }
    }

    #[test]
    fn a_circle_is_saved_as_an_ellipse_with_an_id_and_others_as_before() {
        let m = joined();
        let c = m.slide(0).unwrap();
        let text = ron::to_string(&c.layers[0].shapes[1]).unwrap();
        assert!(text.starts_with("Ellipse(") && text.contains("portal:Some((id:"), "{text}");
        assert!(!text.contains("link"), "{text}");
        let back: Shape = ron::from_str(&text).unwrap();
        assert_eq!(back.portal().map(|p| p.id), portal(&m, 0).map(|p| p.id));
        let mut plain = back;
        plain.set_portal(None);
        let text = ron::to_string(&plain).unwrap();
        assert!(!text.contains("portal"), "{text}");
        assert!(ron::from_str::<Shape>(&text).unwrap().portal().is_none());
    }

    #[test]
    fn copies_lead_nowhere_and_a_cut_circle_leads_where_it_did() {
        let mut m = joined();
        let mut pasted = vec![m.slide(0).unwrap().layers[0].shapes[1].clone()];
        let ids: Vec<Option<u64>> = pasted.iter().map(|s| s.portal().map(|p| p.id)).collect();
        regroup_copies(&mut [], &mut pasted);
        m.relink_pasted(&mut pasted, &ids);
        assert!(pasted[0].portal().is_none(), "its original is still there");
        // Cut: the original is gone when it is pasted, on another slide.
        m.active_mut().delete_objects(0, &[], &[1]);
        m.relink_pasted(&mut pasted, &ids);
        assert_eq!(pasted[0].portal().map(|p| Some(p.id)), Some(ids[0]));
        m.go_to(2);
        m.active_mut().insert_objects(0, Vec::new(), pasted);
        m.settle_arrows();
        assert_eq!((link(&m, 1), link(&m, 2)), (to(2, ""), to(1, "")));
    }

    #[test]
    fn a_circle_moved_to_another_slide_keeps_its_partner() {
        let mut m = joined();
        let id = portal(&m, 0).unwrap().id;
        m.transfer_objects(0, 2, 0, &[], &[1], &Affine::translate([5.0, 5.0])).expect("moved");
        m.settle_arrows();
        assert_eq!((link(&m, 1), link(&m, 2)), (to(2, ""), to(1, "")));
        // Undone on the slide it left, it is there twice: neither takes the
        // other for its partner.
        m.undo_active();
        m.settle_arrows();
        assert_eq!((portal(&m, 0).unwrap().id, portal(&m, 2).unwrap().id), (id, id));
        assert_eq!((link(&m, 0), link(&m, 2)), (to(1, ""), to(1, "")));
    }

    #[test]
    fn a_locked_slide_is_never_touched() {
        let mut m = joined();
        let half = HalfLink { portal: Portal::pair()[1].clone(), color: [0; 4] };
        m.set_locked(2, true);
        assert!(!m.connect_there(2, &half, [0.0, 0.0], 30.0));
        assert!(m.slide(2).unwrap().layers[0].shapes.is_empty());
        m.set_locked(0, true);
        assert!(connect(&mut m, [200.0, 150.0], [700.0, 500.0]).is_none());
    }

    /// Let go close to the object, the circle still leaves room for the
    /// arrow to be seen, straight on from where the arrow was going.
    #[test]
    fn a_circle_never_covers_its_arrow() {
        let place = |b: P, zoom: f32| {
            let mut c = slide(&[[100.0, 100.0, 300.0, 200.0]]);
            c.zoom = zoom;
            let mut m = CanvasManager::for_tests(vec![c, Canvas::default()]);
            connect(&mut m, [200.0, 150.0], b).unwrap();
            let c = m.slide(0).unwrap();
            let [arrow] = arrows(c)[..] else { panic!("one arrow") };
            let line = arrow.arrow_line().unwrap();
            let long = (line[0][0] - line[line.len() - 1][0]).hypot(line[0][1] - line[line.len() - 1][1]);
            assert!(arrow.route().unwrap().is_held() && long * zoom > 25.0, "{b:?} at {zoom}: {long} long");
            let circle = c.layers[0].shapes.iter().find(|s| s.portal().is_some()).unwrap().obb();
            assert!((circle.half[0] * zoom - RADIUS_PX).abs() < 0.01, "as big on screen at any zoom");
            circle.center
        };
        assert_eq!(place([900.0, 150.0], 1.0), [900.0, 150.0]);
        for (b, way) in [([320.0, 150.0], [1.0, 0.0]), ([200.0, 230.0], [0.0, 1.0]), ([80.0, 150.0], [-1.0, 0.0])] {
            let p = place(b, 1.0);
            let d = [p[0] - b[0], p[1] - b[1]];
            assert!(d[0] * way[0] + d[1] * way[1] > 40.0 && (d[0] * way[1] - d[1] * way[0]).abs() < 0.01, "{b:?} went to {p:?}");
        }
        place([330.0, 220.0], 0.5);
        place([330.0, 220.0], 4.0);
    }

    /// An arrow from a slide's plain background picture, which becomes an
    /// object for it.
    #[test]
    fn an_arrow_from_a_background_plate_goes_on_too() {
        let mut c = Canvas::default();
        c.layers[0].image = Some(crate::canvas::canvas::LayerImage { png: vec![7; 4], size: [400, 300], logical_size: [400.0, 300.0], canvas_origin: [0.0, 0.0], capture_zoom: 1.0 });
        let mut m = CanvasManager::for_tests(vec![c, Canvas::default()]);
        let half = connect(&mut m, [200.0, 150.0], [800.0, 150.0]).unwrap();
        assert!(m.connect_there(1, &half, [200.0, 450.0], 40.0));
        let c = m.slide(0).unwrap();
        let shapes = &c.layers[0].shapes;
        let r = arrows(c)[0].route().unwrap();
        let circle = shapes.iter().find(|s| s.portal().is_some()).unwrap();
        assert!(matches!(shapes[0], Shape::Raster { .. }));
        assert_eq!((r.from.unwrap().obj, r.to.unwrap().obj), (shapes[0].anchor(), circle.anchor()));
        assert_eq!((link(&m, 0), link(&m, 1)), (to(1, ""), to(0, "")));
    }

    #[test]
    fn going_to_a_circle_moves_the_view_only_when_it_has_to() {
        let area = [20.0, 60.0, 1200.0, 700.0];
        let circle = [100.0, 300.0, 160.0, 360.0];
        let seen = ([0.0, 0.0], 1.0);
        assert_eq!(view_of(circle, seen, area), seen, "in view already, if at the edge");
        let centred = |view: View| {
            let v = shown(view, area);
            assert!(((v[0] + v[2]) * 0.5 - 130.0).abs() < 0.1 && ((v[1] + v[3]) * 0.5 - 330.0).abs() < 0.1, "{v:?}");
            view.1
        };
        assert_eq!(centred(view_of(circle, ([-5000.0, 0.0], 1.0), area)), 1.0, "out of view: the zoom stays");
        let px = 30.0 * centred(view_of(circle, ([600.0, 300.0], 0.05), area));
        assert!((14.0..30.0).contains(&px), "a speck is zoomed in on, not far: {px}");
        let px = 30.0 * centred(view_of(circle, ([-4000.0, -9000.0], 30.0), area));
        assert!(px <= 90.1, "wider than the view: zoomed out, {px}");
    }

    #[test]
    fn the_other_circle_is_in_view_and_covers_nothing() {
        let area = [20.0, 60.0, 1200.0, 700.0];
        let fit = |b| crate::interaction::zoom_pan::fit_view(b, area, 1.0);
        // The slide panel, tall, and the layer panel.
        let covered = [[10.0, 120.0, 190.0, 660.0], [1100.0, 600.0, 90.0, 180.0]];
        let check = |c: &Canvas, seen: View| {
            let (p, r, view) = arrival(c, seen, area, &covered, fit);
            let (b, v) = (room(p, r), shown(view, area));
            let near = 0.01 / view.1;
            assert!(b[0] >= v[0] - near && b[1] >= v[1] - near && b[2] <= v[2] + near && b[3] <= v[3] + near, "{b:?} not in {v:?}");
            assert!(!taken(c).iter().any(|t| meet(*t, b)), "{b:?} covers something");
            assert!(!covered.iter().any(|t| meet(shown(view, *t), b)), "{b:?} is under a panel");
            let px = r * view.1;
            assert!((RADIUS_PX * 0.5..=RADIUS_PX + 0.1).contains(&px), "{px} px across the screen");
            view
        };
        let seen = ([0.0, 0.0], 1.0);
        assert_eq!(check(&Canvas::default(), seen), seen, "an empty slide keeps its view");
        assert_eq!(check(&slide(&[[800.0, 300.0, 1000.0, 500.0]]), seen), seen, "so does one with room");
        // Something in the usual spot.
        assert_eq!(check(&slide(&[[0.0, 300.0, 500.0, 500.0]]), seen), seen);
        // Full to the edges: it all shows, and the circle beside it.
        let full = slide(&[[-500.0, -500.0, 1000.0, 2000.0], [1000.0, -500.0, 3000.0, 2000.0]]);
        assert_ne!(check(&full, seen), seen);
        // Looking at nothing, far from what is there.
        let view = check(&slide(&[[90_000.0, 0.0, 90_400.0, 300.0]]), seen);
        assert!(meet(shown(view, area), [90_000.0, 0.0, 90_400.0, 300.0]));
        // Zoomed far out over a big one.
        check(&slide(&[[0.0, 0.0, 40_000.0, 30_000.0]]), ([100.0, 100.0], 0.02));
    }
}
