//! The canvas view: zoom to fit / to the selection, the glide there, and the held peek.

use super::*;

impl OnScreenNotesApp {
    /// Put the UI at the size the config asks for (`config.ui_scale`),
    /// as egui's zoom factor: every point is that many times the
    /// system's pixels. The slides keep their size and place on screen —
    /// every view, the windows' too, is scaled the other way — so only
    /// the toolbar, panels and bars change size. Run at the start of a
    /// frame, outside the windows' passes.
    pub(super) fn apply_ui_scale(&mut self, ctx: &egui::Context) {
        let want = crate::config::clamp_ui_scale(self.config.ui_scale);
        self.config.ui_scale = want;
        let now = ctx.zoom_factor();
        if (want - now).abs() < 1e-4 {
            return;
        }
        let f = now / want;
        self.canvases.scale_views(f);
        for s in self.seconds_mut() {
            s.win.scale_view(f);
        }
        // A glide or a peek in flight was aimed at the old scale.
        self.ws.view_glide = None;
        self.ws.peek = None;
        ctx.set_zoom_factor(want);
        ctx.request_repaint();
    }

    /// Canvas box around everything on the active slide's shown layers.
    pub(super) fn slide_bounds(&self) -> Option<[f32; 4]> {
        let c = self.canvases.active();
        c.layers.iter().filter(|l| l.visible).filter_map(|l| l.content_bounds()).reduce(union_box)
    }

    /// Where on screen a fitted view goes, `[x, y, width, height]` from
    /// the canvas's top-left: the canvas less a margin, and below the
    /// toolbar and the bar under it while they show.
    pub(super) fn fit_area(&self, ctx: &egui::Context) -> [f32; 4] {
        self.fit_area_under(ctx, self.ws.ui_visible)
    }

    /// `fit_area`, below the top bars only when `bars`: without them it
    /// is the same whether the UI shows or not.
    pub(super) fn fit_area_under(&self, ctx: &egui::Context, bars: bool) -> [f32; 4] {
        const MARGIN: f32 = 32.0;
        let r = self.overlay_cache.canvas_rect(ctx);
        let top = if bars {
            // The find bar too: what it goes to should not land under it.
            [
                ("osn_toolbar", egui::Order::Middle),
                ("osn_arrange_bar", egui::Order::Middle),
                ("osn_pin_bar", egui::Order::Middle),
                ("osn_find_bar", egui::Order::Foreground),
            ]
                .into_iter()
                .filter_map(|(id, order)| {
                    let id = egui::Id::new(id);
                    // A bar hidden now still has its old place on record.
                    let shown = ctx.memory(|m| m.areas().visible_last_frame(&egui::LayerId::new(order, id)));
                    shown.then(|| ctx.memory(|m| m.area_rect(id))).flatten()
                })
                .filter(|a| a.top() < r.top() + 200.0)
                .map(|a| a.bottom() - r.top())
                .fold(0.0_f32, f32::max)
        } else {
            0.0
        };
        [MARGIN, top + MARGIN, (r.width() - 2.0 * MARGIN).max(1.0), (r.height() - top - 2.0 * MARGIN).max(1.0)]
    }

    /// Glide the view to `to` over a few frames.
    pub(super) fn glide_view(&mut self, to: ([f32; 2], f32), ctx: &egui::Context) {
        let area = self.fit_area(ctx);
        let c = self.canvases.active();
        let about = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
        let glide = interaction::zoom_pan::ViewGlide::new(self.canvases.active_index(), (c.pan, c.zoom), to, about);
        self.ws.view_glide = Some(glide);
        ctx.request_repaint();
    }

    /// The view that shows canvas box `bounds` whole, at most `max_zoom`.
    pub(super) fn view_fitting(&self, bounds: [f32; 4], max_zoom: f32, ctx: &egui::Context) -> ([f32; 2], f32) {
        interaction::zoom_pan::fit_view(bounds, self.fit_area(ctx), max_zoom)
    }

    /// Glide the view just far enough to show canvas box `b` whole, at
    /// the zoom it has; a box too big for the view is centred instead,
    /// that way. While it shows already nothing moves.
    pub(super) fn bring_into_view(&mut self, b: [f32; 4], ctx: &egui::Context) {
        let area = self.fit_area(ctx);
        let c = self.canvases.active();
        let (pan, zoom) = (c.pan, c.zoom);
        // How far to move the view along one axis: `lo..hi` on screen,
        // the view `start..start + len`.
        let shift = |lo: f32, hi: f32, start: f32, len: f32| {
            if hi - lo > len {
                start + len * 0.5 - (lo + hi) * 0.5
            } else {
                (start - lo).max(0.0) + (start + len - hi).min(0.0)
            }
        };
        let d = [
            shift(b[0] * zoom + pan[0], b[2] * zoom + pan[0], area[0], area[2]),
            shift(b[1] * zoom + pan[1], b[3] * zoom + pan[1], area[1], area[3]),
        ];
        if d[0].abs() < 0.5 && d[1].abs() < 0.5 {
            return;
        }
        self.glide_view(([pan[0] + d[0], pan[1] + d[1]], zoom), ctx);
    }

    /// Glide the view to show everything on the slide.
    /// Mirror the view left to right (or upside down), or back: the
    /// slide itself is not changed (`ui::view_flip`).
    pub(super) fn toggle_view_flip(&mut self, upside_down: bool) {
        let f = &mut self.ws.view_flip;
        if upside_down {
            f.y = !f.y;
        } else {
            f.x = !f.x;
        }
        self.ws.flip_slide = self.canvases.active_index();
    }

    /// While the view is flipped, a quiet note at the bottom says so and
    /// which keys flip it back.
    pub(super) fn view_flip_notice(&self, ctx: &egui::Context, canvas_rect: egui::Rect) {
        let Some(what) = self.ws.view_flip.describe() else { return };
        if !self.ws.ui_visible {
            return;
        }
        let c = &self.hotkeys_cfg.canvas;
        let key = |b: Option<crate::input::hotkeys_config::Binding>| b.map(|b| b.label());
        let back = match (self.ws.view_flip.x.then(|| key(c.flip_view_x)).flatten(), self.ws.view_flip.y.then(|| key(c.flip_view_y)).flatten()) {
            (Some(a), Some(b)) => format!(" · {a} / {b} to flip back"),
            (Some(a), None) | (None, Some(a)) => format!(" · {a} to flip back"),
            (None, None) => String::new(),
        };
        egui::Area::new(egui::Id::new("osn_view_flip"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(egui::pos2(canvas_rect.center().x, canvas_rect.max.y - 14.0))
            .show(ctx, |ui| {
                ui::theme::card_frame().inner_margin(egui::Margin::symmetric(12.0, 6.0)).show(ui, |ui| {
                    ui.label(egui::RichText::new(format!("{what} (view only){back}")).color(ui::theme::TEXT_PRIMARY));
                });
            });
    }

    /// With `config.fit_on_slide_change`, a slide the main window comes
    /// to is fitted to show everything on it, at once, before it is
    /// drawn: the same on any screen. One still opening is waited for,
    /// and so is the first drawn canvas, whose bars the fit keeps clear
    /// of. Run at the start of the main window's pass. Slide windows fit
    /// their slides themselves.
    pub(super) fn fit_new_slide(&mut self, ctx: &egui::Context) {
        let now = self.canvases.active_index();
        if self.canvases.in_view() || self.fitted_slide == Some(now) {
            return;
        }
        // Off, the slide keeps its view; switched on, this one still
        // does, and only the next slide gone to is fitted.
        if !self.config.fit_on_slide_change {
            self.fitted_slide = Some(now);
            return;
        }
        if self.canvases.opening().is_some() || !self.overlay_cache.has_canvas_rect() {
            return;
        }
        self.fitted_slide = Some(now);
        // An empty slide keeps its view.
        let Some(b) = self.slide_bounds() else { return };
        let to = self.view_fitting(b, interaction::zoom_pan::FIT_MAX_ZOOM, ctx);
        self.ws.view_glide = None;
        let (pan, zoom) = self.canvases.active_view_mut();
        (*pan, *zoom) = to;
    }

    /// The main window went to a slide and placed its view there itself
    /// (find, a pin, objects moved there): no fit on top of it.
    pub(super) fn view_placed(&mut self) {
        if !self.canvases.in_view() {
            self.fitted_slide = Some(self.canvases.active_index());
        }
    }

    pub(super) fn zoom_to_fit(&mut self, ctx: &egui::Context) {
        match self.slide_bounds() {
            Some(b) => {
                let to = self.view_fitting(b, interaction::zoom_pan::FIT_MAX_ZOOM, ctx);
                self.glide_view(to, ctx);
            }
            None => self.toast = Some(("Nothing on this slide to zoom to".to_string(), Instant::now())),
        }
    }

    /// Glide the view to show the selection, fitted to the view by its
    /// size however small it is; with nothing selected, the whole slide.
    pub(super) fn zoom_to_selection(&mut self, ctx: &egui::Context) {
        match self.selection_bounds() {
            Some(b) => {
                let to = self.view_fitting(b, interaction::zoom_pan::FIT_SELECTION_MAX_ZOOM, ctx);
                self.glide_view(to, ctx);
            }
            None => {
                if self.slide_bounds().is_some() {
                    self.toast = Some(("Nothing selected: showing the whole slide".to_string(), Instant::now()));
                }
                self.zoom_to_fit(ctx);
            }
        }
    }

    /// One frame of a glide in progress.
    pub(super) fn step_view_glide(&mut self, ctx: &egui::Context) {
        let Some(g) = self.ws.view_glide.as_mut() else { return };
        if g.slide != self.canvases.active_index() {
            self.ws.view_glide = None;
            return;
        }
        let (pan, zoom) = self.canvases.active_view_mut();
        if g.step(pan, zoom, Instant::now()) {
            ctx.request_repaint();
        } else {
            self.ws.view_glide = None;
        }
    }

    /// The peek key (`canvas.hold_zoom_to_selection`): pressed, the view
    /// glides to the selection (the whole slide with nothing selected);
    /// held a moment and let go, it glides back. A quick tap stays.
    pub(super) fn update_peek(&mut self, ctx: &egui::Context) {
        /// Shorter than this is a tap, which keeps the new view.
        const TAP: std::time::Duration = std::time::Duration::from_millis(300);
        let Some(b) = self.hotkeys_cfg.canvas.hold_zoom_to_selection else { return };
        let typing = self.ws.tool.in_progress_text.is_some()
            || self.ws.slide_panel.is_renaming()
            || self.ws.confirm_delete.is_some()
            || self.ws.confirm_edit.is_some()
            || ctx.wants_keyboard_input();
        let held = ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            // Once going, only the key itself matters.
            i.key_down(b.key)
                && (self.ws.peek.is_some() || (b.ctrl == ctrl && b.shift == i.modifiers.shift && b.alt == i.modifiers.alt))
        });
        match (&self.ws.peek, held) {
            (None, true) if !typing => {
                let target = match self.selection_bounds() {
                    Some(sel) => Some((sel, interaction::zoom_pan::FIT_SELECTION_MAX_ZOOM)),
                    None => self.slide_bounds().map(|all| (all, interaction::zoom_pan::FIT_MAX_ZOOM)),
                };
                if let Some((bounds, max_zoom)) = target {
                    let c = self.canvases.active();
                    self.ws.peek = Some(Peek { slide: self.canvases.active_index(), back: (c.pan, c.zoom), since: Instant::now() });
                    let to = self.view_fitting(bounds, max_zoom, ctx);
                    self.glide_view(to, ctx);
                }
            }
            (Some(p), false) => {
                if p.slide == self.canvases.active_index() && p.since.elapsed() >= TAP {
                    let back = p.back;
                    self.glide_view(back, ctx);
                }
                self.ws.peek = None;
            }
            _ => {}
        }
    }
}
