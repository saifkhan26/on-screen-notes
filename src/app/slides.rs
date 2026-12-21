//! Slides as a whole: deleting (with its confirmation), moving, locking, and the status badges.

use super::*;

impl OnScreenNotesApp {
    /// The delete-slide key: ask first, unless the slide has nothing on
    /// it to lose.
    pub(super) fn request_slide_delete(&mut self) {
        let idx = self.canvases.active_index();
        let empty = self.canvases.slide(idx).is_some_and(|c| {
            c.layers.iter().all(|l| l.strokes.is_empty() && l.shapes.is_empty() && l.image.is_none())
        });
        if empty {
            self.delete_slide(idx);
        } else {
            self.ws.confirm_delete = Some(idx);
        }
    }

    /// Delete slide `idx` (the only slide is emptied instead). The undo
    /// key, or "Bring back the deleted slide", puts it back until the app
    /// closes.
    pub(super) fn delete_slide(&mut self, idx: usize) {
        if idx >= self.canvases.count() { return; }
        if self.canvases.active_index() != idx {
            self.canvases.go_to(idx);
        }
        let before = self.canvases.count();
        let kept = self.canvases.deleted_count();
        self.canvases.delete_active();
        self.ws.view_glide = None;
        self.ws.peek = None;
        self.ws.tool.select.sel.clear();
        // The slide shown in its place is fitted (if asked for); one after
        // it is one down now.
        self.fitted_slide = match self.fitted_slide {
            Some(f) if f == idx => None,
            Some(f) if f > idx && self.canvases.count() < before => Some(f - 1),
            other => other,
        };
        // The slide windows follow their slides to their new numbers, or
        // close with them.
        if self.canvases.count() < before {
            self.windows_slide_removed(idx);
        }
        if self.canvases.deleted_count() > kept {
            let what = if self.canvases.count() < before { "Slide deleted" } else { "Slide emptied" };
            self.toast = Some((format!("{what} — {} brings it back", self.undo_key()), Instant::now()));
        }
    }

    /// Put back the slide deleted last (`CanvasManager::restore_deleted`),
    /// and everything here that knows slides by number along with it.
    pub(super) fn restore_deleted_slide(&mut self) {
        let count = self.canvases.count();
        let idx = match self.canvases.restore_deleted() {
            Ok(i) => i,
            Err(why) => {
                self.toast = Some((why.to_string(), Instant::now()));
                return;
            }
        };
        // Put in at `idx`: every slide from there on moved up one.
        if self.canvases.count() > count {
            let map = |i: usize| if i >= idx { i + 1 } else { i };
            self.windows_renumber(map);
            self.overlay_cache.slides_moved(map);
            self.fitted_slide = self.fitted_slide.map(map);
            if let Some(p) = self.ws.picture_colours.as_mut() {
                p.at.0 = map(p.at.0);
            }
        }
        self.ws.view_glide = None;
        self.ws.peek = None;
        self.ws.restyle_run = None;
        self.ws.nudge_run = None;
        self.ws.tool.select.sel.clear();
        let name = self.canvases.name(idx);
        let which = if name.is_empty() { format!("Slide {}", idx + 1) } else { format!("Slide {} \u{201c}{name}\u{201d}", idx + 1) };
        self.toast = Some((format!("{which} is back"), Instant::now()));
    }

    /// "Delete this slide?", while one is waiting on it. Enter (or the
    /// delete key again) deletes, Esc keeps it.
    pub(super) fn show_delete_confirm(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.ws.confirm_delete else { return };
        if idx >= self.canvases.count() {
            self.ws.confirm_delete = None;
            return;
        }
        let only = self.canvases.count() == 1;
        let name = self.canvases.name(idx);
        let which = if name.is_empty() { format!("Slide {}", idx + 1) } else { format!("Slide {} \u{201c}{name}\u{201d}", idx + 1) };
        let holds = match self.canvases.slide(idx) {
            Some(c) => {
                let objects: usize = c.layers.iter().map(|l| l.strokes.len() + l.shapes.len() + usize::from(l.image.is_some())).sum();
                let pictures: usize = c
                    .layers
                    .iter()
                    .map(|l| {
                        usize::from(l.image.is_some())
                            + l.shapes.iter().filter(|s| matches!(s, Shape::Raster { kind: crate::canvas::shape::RasterKind::Image, .. })).count()
                    })
                    .sum();
                let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
                match pictures {
                    0 => format!("It holds {}.", plural(objects, "object", "objects")),
                    p => format!("It holds {}, {} of them {}.", plural(objects, "object", "objects"), p, if p == 1 { "a picture" } else { "pictures" }),
                }
            }
            None => "It is still opening.".to_string(),
        };
        let undo = self.undo_key();
        let note = if only {
            format!("It is the only slide, so it is emptied instead. {undo} brings it back until you close the app.")
        } else {
            format!("{undo} brings it back until you close the app.")
        };
        let decision = confirm::ask(
            ctx,
            "osn_delete_slide",
            if only { "Empty this slide?" } else { "Delete this slide?" },
            &format!("{which}. {holds}"),
            &note,
            if only { "Empty slide" } else { "Delete slide" },
            self.hotkeys_cfg.canvas.delete_canvas,
        );
        match decision {
            Some(true) => {
                self.ws.confirm_delete = None;
                self.delete_slide(idx);
            }
            Some(false) => self.ws.confirm_delete = None,
            None => {}
        }
    }

    /// Move slide `from` to place `to` (`CanvasManager::move_slide`), and
    /// everything here that knows slides by number along with it; or say
    /// why it can't move yet.
    pub(super) fn move_slide(&mut self, from: usize, to: usize) {
        if let Err(why) = self.canvases.move_slide(from, to) {
            self.toast = Some((why.to_string(), Instant::now()));
            return;
        }
        let map = |i: usize| crate::canvas::moved_index(from, to, i);
        self.windows_renumber(map);
        self.overlay_cache.slides_moved(map);
        // The slide shown keeps its view under its new number.
        self.fitted_slide = self.fitted_slide.map(map);
        if let Some(g) = self.ws.view_glide.as_mut() {
            g.slide = map(g.slide);
        }
        if let Some(p) = self.ws.peek.as_mut() {
            p.slide = map(p.slide);
        }
        if let Some(p) = self.ws.picture_colours.as_mut() {
            p.at.0 = map(p.at.0);
        }
        if let Some(c) = self.ws.confirm_delete.as_mut() {
            *c = map(*c);
        }
        // Their undo entries are where they were; only the run's slide
        // number is out of date.
        self.ws.restyle_run = None;
        self.ws.nudge_run = None;
        // The selection is on the slide still shown, now numbered anew.
        self.ws.tool.select.rebind(self.canvases.active_index(), self.canvases.active());
    }

    /// How the lock key reads, for messages ("Ctrl+R" unless rebound).
    pub(super) fn lock_key(&self) -> String {
        self.hotkeys_cfg.canvas.lock_slide.map_or_else(|| "its hotkey".into(), |b| b.label())
    }

    /// Whether the active slide takes an edit now. If not, a toast says
    /// why: it is locked, or still opening.
    pub(super) fn may_edit(&mut self) -> bool {
        if self.canvases.active_editable() {
            return true;
        }
        let msg = if self.canvases.opening().is_some() {
            "This slide is still opening".to_string()
        } else if self.canvases.view_locked() {
            "The slide window is locked — its lock button unlocks it".to_string()
        } else {
            format!("This slide is locked — {} unlocks it", self.lock_key())
        };
        self.toast = Some((msg, Instant::now()));
        false
    }

    /// Lock the active slide against edits, or unlock it.
    pub(super) fn toggle_lock(&mut self) {
        let i = self.canvases.active_index();
        let locked = !self.canvases.is_locked(i);
        if locked {
            self.settle_before_lock();
        }
        self.canvases.set_locked(i, locked);
        let msg = if locked {
            format!("Slide {} locked — nothing on it changes; select, zoom and copy still work · {} unlocks", i + 1, self.lock_key())
        } else {
            format!("Slide {} unlocked", i + 1)
        };
        self.toast = Some((msg, Instant::now()));
    }

    /// Lock every slide, or, when every one is locked already, unlock
    /// them all.
    pub(super) fn toggle_lock_all(&mut self) {
        let locked = !self.canvases.all_locked();
        if locked && !self.canvases.is_locked(self.canvases.active_index()) {
            self.settle_before_lock();
        }
        self.canvases.set_all_locked(locked);
        let key = self.hotkeys_cfg.canvas.lock_all_slides.map(|b| format!(" · {} unlocks them all", b.label())).unwrap_or_default();
        let msg = if locked { format!("Every slide locked{key}") } else { "Every slide unlocked".to_string() };
        self.toast = Some((msg, Instant::now()));
    }

    /// The active slide is about to lock: a label being typed goes in
    /// first (typing on is an edit), and nothing half-done carries on
    /// into the lock — a stroke or shape being drawn, a move, a layer drag.
    fn settle_before_lock(&mut self) {
        if self.ws.tool.in_progress_text.is_some() && self.canvases.active_editable() {
            let tool = &mut self.ws.tool;
            self.canvases.edit_active(|c| tool.commit_text(c));
        }
        self.ws.tool.cancel();
        self.ws.eraser_override.cancel();
        self.ws.mouse_gesture = false;
        self.ws.pen_using_eraser = false;
        self.ws.pin_tool.clear();
        self.ws.layer_xform = None;
        self.ws.pan_drag_anchor = None;
    }

    /// A new blank slide right after the active one, and go to it; the
    /// slides after it move up one, their files renamed at the next save
    /// (`move_slide`), none rewritten. On the pins board it goes after
    /// the last slide, and the window stays on the board.
    pub(super) fn new_slide(&mut self) {
        use crate::canvas::canvas::Canvas;
        if self.canvases.on_board() {
            let i = self.canvases.push_canvas(Canvas::default());
            self.toast = Some((format!("Slide {} added at the end", i + 1), Instant::now()));
            return;
        }
        let at = self.canvases.active_index() + 1;
        // Off the end nothing moves; in between, the slides after it do.
        if at < self.canvases.count() {
            if let Some(why) = self.canvases.moves_blocked() {
                self.toast = Some((why.to_string(), Instant::now()));
                return;
            }
        }
        // The selection is the slide left behind's.
        self.ws.tool.select.sel.clear();
        self.ws.tool.select.gesture = None;
        let last = self.canvases.push_canvas(Canvas::default());
        if last != at {
            self.move_slide(last, at);
        }
        let n = self.canvases.active_index() + 1;
        let msg = if n > 1 { format!("Slide {n} added after slide {}", n - 1) } else { format!("Slide {n} added") };
        self.toast = Some((msg, Instant::now()));
    }

    /// While the active slide loads, a bar saying how far it has got:
    /// its file first, then its pictures. On a locked slide, a badge
    /// that unlocks it when clicked.
    pub(super) fn show_slide_status(&mut self, ctx: &egui::Context) {
        let idx = self.canvases.active_index();
        let work = match self.canvases.opening() {
            Some((done, size)) => Some((format!("Opening slide {} · {}", idx + 1, size_label(size)), done)),
            None => {
                let (ready, all) = self.overlay_cache.pictures_shown();
                (ready < all).then(|| (format!("Loading pictures · {ready} of {all}"), ready as f32 / all as f32))
            }
        };
        let work = work.or_else(|| self.compress_work());
        match work {
            Some(_) => {
                self.progress_since.get_or_insert_with(Instant::now);
            }
            None => self.progress_since = None,
        }
        let work = work.filter(|_| self.progress_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(150)));
        let locked = self.canvases.is_locked(idx) && self.ws.ui_visible;
        // Kept out of screenshots and captures like the rest of the chrome.
        let capturing = self.pending_screenshot.is_some()
            || self.pending_freeze.is_some()
            || self.pending_lasso.is_some()
            || self.region_select.is_some();
        if capturing || (work.is_none() && !locked) {
            return;
        }
        // Under the toolbar while it shows, and under the selection's bar
        // (drawn earlier this frame) while that shows too.
        let toolbar = ctx.memory(|m| m.area_rect(egui::Id::new("osn_toolbar")));
        let mut top = toolbar.filter(|_| self.ws.ui_visible).map_or(12.0, |r| r.max.y + 8.0);
        let bar_shown = self.ws.ui_visible
            && self.ws.tool.kind == crate::tools::ToolKind::Select
            && !self.ws.tool.select.sel.is_empty()
            && self.ws.tool.select.gesture.is_none();
        if let Some(bar) = ctx.memory(|m| m.area_rect(egui::Id::new("osn_arrange_bar"))).filter(|_| bar_shown) {
            top = top.max(bar.max.y + 8.0);
        }
        let key = self.lock_key();
        let mut unlock = false;
        egui::Area::new(egui::Id::new("osn_slide_status"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let card = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
                        egui::Frame::none()
                            .fill(ui::theme::GLASS_FILL)
                            .rounding(8.0)
                            .shadow(ui::theme::card_shadow())
                            .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                            .show(ui, |ui| add(ui))
                            .response
                    };
                    if locked {
                        let r = card(ui, &mut |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let icon = egui::Image::new(egui::include_image!("../../assets/icons/lock.svg"))
                                    .tint(ui::theme::TEXT_PRIMARY)
                                    .fit_to_exact_size(egui::vec2(14.0, 14.0));
                                ui.add(icon);
                                ui.label(egui::RichText::new("Locked").color(ui::theme::TEXT_PRIMARY));
                                ui.label(egui::RichText::new("view and select only").small().color(ui::theme::TEXT_MUTED));
                            });
                        });
                        let r = ui.interact(r.rect, egui::Id::new("osn_unlock_badge"), egui::Sense::click());
                        if r.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.on_hover_text(format!("Click or press {key} to unlock")).clicked() {
                            unlock = true;
                        }
                    }
                    if let Some((label, done)) = &work {
                        card(ui, &mut |ui| {
                            ui.label(egui::RichText::new(label.as_str()).small().color(ui::theme::TEXT_PRIMARY));
                            let (bar, _) = ui.allocate_exact_size(egui::vec2(240.0, 4.0), egui::Sense::hover());
                            let p = ui.painter();
                            p.rect_filled(bar, 2.0, egui::Color32::from_white_alpha(28));
                            let filled = egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * done.clamp(0.0, 1.0), bar.height()));
                            p.rect_filled(filled, 2.0, ui::theme::TEXT_PRIMARY);
                        });
                    }
                });
            });
        if unlock {
            self.toggle_lock();
        }
    }

    /// A tag renamed or removed everywhere from find's tag list: done on
    /// every slide read but locked ones, and said in a toast. The
    /// highlight's picked tags follow.
    pub(super) fn apply_tag_action(&mut self, a: ui::find_bar::TagAction) {
        use crate::canvas::units::same_tag;
        match &a {
            ui::find_bar::TagAction::Artist(tag, on) => {
                self.mark_artist_tag(tag, *on);
                return;
            }
            ui::find_bar::TagAction::Link(a, b) => {
                self.link_artist_tags(a, Some(b));
                return;
            }
            ui::find_bar::TagAction::Unlink(a) => {
                self.link_artist_tags(a, None);
                return;
            }
            ui::find_bar::TagAction::Rename(from, to) => self.rename_artist_tag(from, to),
            // Gone everywhere: no longer the same artist as anything.
            ui::find_bar::TagAction::Remove(tag) => self.unlink_artist_tag(tag),
        }
        let tags_text = |tags: &[String]| tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ");
        let (what, (n, locked)) = match &a {
            ui::find_bar::TagAction::Rename(from, to) => {
                (format!("#{from} is now {}", tags_text(to)), self.canvases.rename_tag(from, to))
            }
            ui::find_bar::TagAction::Remove(tag) => (format!("#{tag} removed"), self.canvases.remove_tag(tag)),
            ui::find_bar::TagAction::Artist(..) | ui::find_bar::TagAction::Link(..) | ui::find_bar::TagAction::Unlink(_) => return,
        };
        let picked = &mut self.media_filter.tags;
        match a {
            ui::find_bar::TagAction::Rename(from, to) if picked.iter().any(|t| same_tag(t, &from)) => {
                picked.retain(|t| !same_tag(t, &from));
                for t in to {
                    if !picked.iter().any(|p| same_tag(p, &t)) {
                        picked.push(t);
                    }
                }
            }
            ui::find_bar::TagAction::Remove(tag) => picked.retain(|t| !same_tag(t, &tag)),
            _ => {}
        }
        let things = if n == 1 { "object" } else { "objects" };
        let mut msg = format!("{what} on {n} {things}");
        if locked > 0 {
            let s = if locked == 1 { "slide was" } else { "slides were" };
            msg.push_str(&format!(" — {locked} locked {s} left as they were"));
        }
        self.toast = Some((msg, Instant::now()));
    }
}
