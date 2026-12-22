//! Joining objects on different slides (`canvas::portal`): an arrow drawn
//! from an object and let go in the open asks which slide it goes on to,
//! and goes on there; and going through a circle to the slide it leads to,
//! or along any arrow by key.

use std::time::Instant;

use super::find::FindFlash;
use super::OnScreenNotesApp;
use crate::canvas::portal::{self, PortalLink};
use crate::canvas::units::bounds_of;
use crate::interaction::zoom_pan;
use crate::tools::hop;
use crate::ui::slide_pick::{self, Picked};

impl OnScreenNotesApp {
    /// The list of slides beside an arrow let go in the open, and what is
    /// picked there. Put away, the arrow stays as it was drawn; so it does
    /// where there is no other slide to go to.
    pub(super) fn show_slide_pick(&mut self, ctx: &egui::Context, canvas_rect: egui::Rect) {
        let Some(loose) = &self.ws.tool.loose else {
            self.ws.slide_pick = None;
            return;
        };
        let picked = if self.canvases.on_board() || self.canvases.count() < 2 {
            Some(Picked::Nothing)
        } else {
            let c = self.canvases.active();
            let at = [0, 1].map(|k| loose.at[k] * c.zoom + c.pan[k]);
            let at = self.ws.view_flip.point(canvas_rect, canvas_rect.min + egui::vec2(at[0], at[1]));
            slide_pick::show(ctx, self.ws.slide_pick.get_or_insert_with(Default::default), at, &self.canvases)
        };
        match picked {
            Some(Picked::Slide(to)) => self.take_arrow_to(to, ctx),
            Some(Picked::Nothing) => self.settle_loose_arrow(),
            None => {}
        }
    }

    fn settle_loose_arrow(&mut self) {
        let tool = &mut self.ws.tool;
        self.canvases.edit_active(|c| tool.settle_loose(c));
    }

    /// The arrow let go in the open goes on to slide `to`: into a circle
    /// here, and out of a matching circle there, where the user is taken
    /// with the arrow's tip on the pointer. One undo step on each slide.
    fn take_arrow_to(&mut self, to: usize, ctx: &egui::Context) {
        // Read before anything is done here, so there is never half a pair.
        if self.canvases.is_locked(to) || self.canvases.read_in(to).is_none() {
            self.toast = Some((format!("Slide {} cannot be connected to", to + 1), Instant::now()));
            self.settle_loose_arrow();
            return;
        }
        let Some(half) = self.ws.tool.loose.take().and_then(|l| self.canvases.connect_here(l)) else { return };
        let area = self.fit_area(ctx);
        let fit = |b| zoom_pan::fit_view(b, area, zoom_pan::FIT_MAX_ZOOM);
        let Some(there) = self.canvases.slide(to) else { return };
        let (at, r, (pan, zoom)) = portal::arrival(there, (there.pan, there.zoom), area, &self.panels_over_canvas(ctx), fit);
        self.canvases.connect_there(to, &half, at, r);
        self.canvases.go_to(to);
        self.canvases.set_view(to, pan, zoom);
        self.view_placed();
        self.ws.view_glide = None;
        if let Some(circle) = self.canvases.active().circle_hold(half.portal.id) {
            let tip = self.pointer_on_canvas(ctx).unwrap_or(at);
            self.ws.tool.lead_from(circle, tip);
        }
        self.toast = Some((format!("Now on slide {} — click what the arrow should point at, or Esc to leave it at the circle", to + 1), Instant::now()));
    }

    /// The parts of the canvas the slide and layer panels are over,
    /// `[x, y, width, height]` from its top-left, as `fit_area`.
    fn panels_over_canvas(&self, ctx: &egui::Context) -> Vec<[f32; 4]> {
        let canvas = self.overlay_cache.canvas_rect(ctx);
        let shown = |id: &str| {
            let id = egui::Id::new(id);
            // One hidden now still has its old place on record.
            let layer = egui::LayerId::new(egui::Order::Middle, id);
            ctx.memory(|m| m.areas().visible_last_frame(&layer).then(|| m.area_rect(id)).flatten())
        };
        let on_canvas = |r: egui::Rect| {
            let r = self.ws.view_flip.rect(canvas, r).translate(-canvas.min.to_vec2());
            [r.min.x, r.min.y, r.width(), r.height()]
        };
        ["osn_slide_panel", "osn_layer_panel"].into_iter().filter_map(shown).map(on_canvas).collect()
    }

    /// Where the pointer is on the slide; `None` over the UI.
    fn pointer_on_canvas(&self, ctx: &egui::Context) -> Option<[f32; 2]> {
        let rect = self.overlay_cache.canvas_rect(ctx);
        let p = ctx.input(|i| i.pointer.hover_pos())?;
        if ctx.layer_id_at(p).is_some_and(|l| l.order > egui::Order::Background) {
            return None;
        }
        let p = self.ws.view_flip.point(rect, p) - rect.min;
        let c = self.canvases.active();
        Some([(p.x - c.pan[0]) / c.zoom, (p.y - c.pan[1]) / c.zoom])
    }

    /// Keep the arrows that wait for the user true to the slide, and the tip
    /// of one led from a circle on the pointer. Esc lets go of that one.
    pub(super) fn lead_arrow(&mut self, ctx: &egui::Context) {
        let (slide, editable) = (self.canvases.active_index(), self.canvases.active_editable());
        self.ws.tool.sync_arrow(slide, self.canvases.active(), editable);
        if !self.ws.tool.leads() {
            return;
        }
        let keys_taken = self.ws.commands.is_open() || self.ws.find.is_open() || ctx.wants_keyboard_input();
        if !keys_taken && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ws.tool.stop_leading();
            return;
        }
        self.ws.tool.select.alt = ctx.input(|i| i.modifiers.alt);
        if let Some(tip) = self.pointer_on_canvas(ctx) {
            self.ws.tool.lead_to(tip, self.canvases.active());
        }
    }

    /// The circle that is selected, alone: where it leads.
    pub(super) fn selected_portal(&self) -> Option<&portal::Portal> {
        let sel = &self.ws.tool.select.sel;
        if self.ws.tool.kind != crate::tools::ToolKind::Select || !sel.strokes.is_empty() || sel.shapes.len() != 1 {
            return None;
        }
        let c = self.canvases.active();
        c.layers.get(c.active_layer)?.shapes.get(sel.shapes[0])?.portal()
    }

    /// The slide the other circle of `id`'s pair is on, and where on it.
    /// `None`, said in a toast, when there is no going there now.
    fn linked_circle(&mut self, id: u64) -> Option<(usize, portal::PortalSpot)> {
        // The pins window shows the board, which is no slide to go from.
        if self.canvases.on_board() {
            return None;
        }
        self.canvases.settle_arrows();
        let partner = portal::Portal { id, link: PortalLink::Unread }.partner();
        let found = self.canvases.portal_at(partner);
        if found.is_none() {
            let msg = if (0..self.canvases.count()).any(|i| self.canvases.slide(i).is_none()) {
                "The slide it leads to is still being read"
            } else {
                "The circle this led to was deleted — undo that to bring it back, or draw a new arrow to the slide"
            };
            self.toast = Some((msg.to_string(), Instant::now()));
        }
        found
    }

    /// Go to `slide` and show canvas box `b` of it: in the view the slide
    /// has, or gliding on from there when `b` cannot be made out in it.
    fn arrive_at(&mut self, slide: usize, b: [f32; 4], ctx: &egui::Context) {
        self.canvases.go_to(slide);
        // Seen as any slide gone to is, then the view moves on if it must.
        self.fit_new_slide(ctx);
        self.view_placed();
        let area = self.fit_area(ctx);
        let c = self.canvases.active();
        let seen = (c.pan, c.zoom);
        let to = portal::view_of(b, seen, area);
        self.ws.view_glide = None;
        if to != seen {
            self.glide_view(to, ctx);
        }
    }

    /// Select what an arrow joins the selection to `dir` of it, going
    /// through a circle to the slide it leads to. False when no arrow goes
    /// that way.
    pub(super) fn follow_arrow(&mut self, dir: hop::Dir, ctx: &egui::Context) -> bool {
        self.canvases.settle_arrows();
        let (layer, sel) = match hop::follow(self.canvases.active(), &self.ws.tool.select.sel, dir) {
            None => return false,
            Some(hop::Step::To(layer, sel)) => (layer, sel),
            Some(hop::Step::Through { circle, .. }) if self.go_beyond(circle, ctx) => return true,
            Some(hop::Step::Through { layer, sel, .. }) => (layer, sel),
        };
        self.canvases.set_active_layer(layer);
        self.take_hopped(sel, ctx);
        true
    }

    /// Go through circle `id` and select what it leads to. False, with
    /// nothing changed, when that cannot be gone to.
    fn go_beyond(&mut self, id: u64, ctx: &egui::Context) -> bool {
        let Some((slide, spot)) = self.linked_circle(id) else { return false };
        let Some(c) = self.canvases.slide(slide) else { return false };
        let Some((layer, sel)) = hop::beyond(c, spot) else {
            self.toast = Some((format!("The circle on slide {} is on a hidden layer", slide + 1), Instant::now()));
            return false;
        };
        let Some(b) = bounds_of(&c.layers[layer], &sel.strokes, &sel.shapes) else { return false };
        self.arrive_at(slide, b, ctx);
        self.canvases.set_active_layer(layer);
        self.select_only(sel);
        true
    }

    /// Go to the other circle of `id`'s pair and flash it; the slide's view
    /// moves only when the circle cannot be made out in it.
    pub(super) fn follow_portal(&mut self, id: u64, ctx: &egui::Context) {
        let Some((slide, spot)) = self.linked_circle(id) else { return };
        let layer = self.canvases.slide(slide).and_then(|c| c.layers.get(spot.layer));
        let Some((layer, circle)) = layer.and_then(|l| Some((l, l.shapes.get(spot.shape)?))) else { return };
        let (hidden, b) = (!layer.visible, circle.obb().aabb());
        self.arrive_at(slide, b, ctx);
        self.ws.find_flash = Some(FindFlash::on_shape(slide, spot.layer, spot.shape));
        if hidden {
            self.toast = Some((format!("The circle is on layer {}, which is hidden", spot.layer + 1), Instant::now()));
        }
    }
}
