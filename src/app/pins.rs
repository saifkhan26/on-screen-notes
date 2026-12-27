//! Pins: pinning the selection, the pin bar, and pointer handling for pins on the canvas.

use super::*;

impl OnScreenNotesApp {
    /// Pin the selection to every slide as one pin, or — when all of it
    /// is pinned already — take it out of its pins. The new pin starts a
    /// little off its objects, so it can be seen, and is selected, so it
    /// can be dragged where it should stay; its bar can then keep it to
    /// this slide.
    pub(super) fn toggle_pin_selection(&mut self) {
        if self.canvases.on_board() {
            self.toast = Some(("The pins board's ink is in the pins window already".to_string(), Instant::now()));
            return;
        }
        let sel = self.ws.tool.select.sel.clone();
        if self.ws.tool.kind != crate::tools::ToolKind::Select || sel.is_empty() { return; }
        // Pinning marks the objects: an edit of their slide.
        if !self.may_edit() { return; }
        let li = self.canvases.active().active_layer;
        if self.selection_pinned() {
            if self.canvases.unpin_objects(li, &sel.strokes, &sel.shapes) {
                self.toast = Some(("Unpinned — the objects stay on this slide".to_string(), Instant::now()));
            }
        } else if let Some(id) = self.canvases.pin_objects(li, &sel.strokes, &sel.shapes, [24.0, 24.0], false) {
            // A new pin must be seen to be placed.
            self.canvases.set_pins_hidden(false);
            // The objects stay selected: the arrange bar now offers this
            // slide or every slide for their pin.
            self.ws.tool.select.gesture = None;
            // Pins show in the pins window only: it opens to show this one.
            self.ensure_pins_window();
            if let Some(ws) = self.pins_window.as_mut().and_then(|s| s.ws.as_mut()) {
                ws.pin_tool.select_only(id);
            }
            self.toast = Some(("Pinned — it shows in the pins window, on every slide".to_string(), Instant::now()));
        }
    }

    /// Open the pins window, the one place global pins show, or close it
    /// (Shift+P). Pressed in it, it closes once its frame is over.
    pub(super) fn toggle_pins_window(&mut self) {
        if self.running == Some(WindowKind::Pins) {
            self.window_close = true;
        } else if let Some(s) = self.pins_window.take() {
            self.put_away_pad_of(s);
        } else {
            self.ensure_pins_window();
        }
    }

    /// The pins the Select tool's selection is in, on the active slide's
    /// active layer.
    fn selection_pin_ids(&self) -> Vec<u64> {
        let c = self.canvases.active();
        let Some(layer) = c.layers.get(c.active_layer) else { return Vec::new() };
        let sel = &self.ws.tool.select.sel;
        let mut ids: Vec<u64> = sel
            .strokes
            .iter()
            .filter_map(|&i| layer.strokes.get(i).map(|s| s.pin))
            .chain(sel.shapes.iter().filter_map(|&i| layer.shapes.get(i).map(|s| s.pin())))
            .filter(|&id| id != 0)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Whether the selection's pins show on this slide only (`Some(true)`),
    /// on every slide (`Some(false)`), or some each way (`None`).
    pub(super) fn selection_pin_local(&mut self) -> Option<bool> {
        let ids = self.selection_pin_ids();
        let board = self.canvases.pin_board();
        let mut scopes = ids.iter().filter_map(|&id| board.get_mut(id).map(|p| p.local));
        let first = scopes.next()?;
        scopes.all(|l| l == first).then_some(first)
    }

    /// Show the selection's pins on their slide only, or on every slide.
    /// Not on a locked slide: where its objects show is part of it.
    pub(super) fn set_selection_pin_local(&mut self, local: bool) {
        if !self.may_edit() {
            return;
        }
        for id in self.selection_pin_ids() {
            self.set_pin_local(id, local);
        }
    }

    /// Show pin `id` on its own slide only (`local`, on the main window),
    /// or on every slide (in the pins window). Not an edit of any slide:
    /// only `pins.ron` is written.
    pub(super) fn set_pin_local(&mut self, id: u64, local: bool) {
        let Some(slide) = self.canvases.pin_board().members(id).map(|(s, _)| s) else { return };
        let Some(pin) = self.canvases.pin_board().get_mut(id) else { return };
        if pin.local == local { return; }
        pin.local = local;
        let msg = match local {
            false => "Pinned to every slide — it shows in the pins window".to_string(),
            true => format!("Pinned to slide {} only — it shows there, on the main window", slide + 1),
        };
        self.toast = Some((msg, Instant::now()));
        // A pin made global goes to the pins window: it opens to show it.
        if !local {
            self.ensure_pins_window();
        }
    }

    /// Hide every pin, or show them again. Hiding lets go of a selected
    /// pin.
    pub(super) fn set_pins_hidden(&mut self, hidden: bool) {
        if hidden == self.canvases.pins_hidden() { return; }
        self.canvases.set_pins_hidden(hidden);
        if hidden {
            self.ws.pin_tool.clear();
        }
        let msg = if hidden { "Pins hidden — the toolbar's pin button shows them again" } else { "Pins shown" };
        self.toast = Some((msg.to_string(), Instant::now()));
    }

    /// Unpin the picked pins. Their objects stay on their slides. One undo
    /// step where they were picked: in the pins window, Ctrl+Z pins them
    /// again; on a slide, the unpin is that slide's own undo step.
    pub(super) fn unpin_picked_pins(&mut self) {
        let ids = std::mem::take(&mut self.ws.pin_tool.selected);
        self.ws.pin_tool.clear();
        let here = self.canvases.active_index();
        let on_board = self.canvases.on_board();
        let mut change = crate::canvas::pins::PinChange::default();
        let mut slides = Vec::new();
        for id in ids {
            let tag = self.canvases.pin_tag(id);
            if self.canvases.unpin(id) {
                if let Some(t) = tag {
                    slides.push(t.slide);
                    // An unpin on the slide being worked on is an undo
                    // step there already.
                    if on_board || t.slide != here {
                        change.tags.push(t);
                    }
                }
            }
        }
        let steps = self.canvases.undo_steps();
        self.canvases.record_pins(change, steps);
        let msg = match slides.as_slice() {
            [] => return,
            [s] if *s == here && !on_board => "Unpinned — the objects stay on this slide".to_string(),
            [s] => format!("Unpinned — the objects stay on slide {}", s + 1),
            many => format!("Unpinned {} pins — their objects stay on their slides", many.len()),
        };
        self.toast = Some((msg, Instant::now()));
    }

    /// Go to the slide pin `id`'s objects are on, with them selected and
    /// moved into the middle of the canvas area (`area` across). The zoom
    /// stays as it was.
    pub(super) fn open_pin_slide(&mut self, id: u64, area: egui::Vec2) {
        // From the pins board: the main window goes there once the slide
        // window's frame is over.
        if self.canvases.on_board() {
            self.pin_to_open = Some(id);
            return;
        }
        // A global pin may be away in the slide window, out of `pinned`.
        let find = |pins: Vec<crate::canvas::pins::Pinned>| pins.iter().find(|p| p.pin.id == id).map(|p| (p.slide, p.members.to_vec(), p.anchor()));
        let found = find(self.canvases.pinned()).or_else(|| find(self.canvases.global_pins()));
        let Some((slide, members, anchor)) = found else { return };
        self.canvases.go_to(slide);
        self.view_placed();
        self.ws.pin_tool.clear();
        // Only the view moves, so the slide is not flagged for the autosave.
        let (pan, zoom) = self.canvases.active_view_mut();
        *pan = [area.x * 0.5 - anchor[0] * *zoom, area.y * 0.5 - anchor[1] * *zoom];
        // A selection lives on one layer: that of the pin's first object.
        let Some(li) = members.first().map(|m| m.layer) else { return };
        let mut sel = crate::canvas::hit::Selection::default();
        for m in members.iter().filter(|m| m.layer == li) {
            sel.insert(m.obj);
        }
        // Only a real layer switch may flag the slide for the autosave
        // (and never a locked one).
        self.canvases.set_active_layer(li);
        self.ws.tool.kind = crate::tools::ToolKind::Select;
        self.ws.tool.select.gesture = None;
        self.ws.tool.select.sel = sel;
        self.ws.tool.select.rebind(slide, self.canvases.active());
        self.toast = Some((format!("Slide {} — the pin's objects are selected", slide + 1), Instant::now()));
    }

    /// Offer a pointer event to the pins. With the Select tool a press on
    /// a pin is the pin's, and so is the rest of that gesture; `q` is in
    /// points from the canvas area's top-left, `shift` adds to the pick
    /// and turns in steps. On a slide a pin let go of keeps its centre
    /// inside the canvas area (`area` across), so it can always be
    /// grabbed again; the pins window has no such edge. Returns true when
    /// a pin took the event, which the Select tool must then not see.
    ///
    /// In the pins window pins and the board's ink are picked together:
    /// a press on a pin with ink picked moves both, the Select tool
    /// carrying the gesture and the pins following (`pins_after_tool`).
    pub(super) fn pin_pointer(&mut self, ev: crate::input::pen::PenEvent, q: [f32; 2], shift: bool, area: egui::Vec2) -> bool {
        use crate::canvas::pins::Press;
        use crate::input::pen::PenEvent;
        if self.ws.tool.kind != crate::tools::ToolKind::Select {
            return false;
        }
        match ev {
            PenEvent::Down(_) => {
                self.ws.pins_follow = false;
                let on_board = self.canvases.on_board();
                let pinned = self.canvases.pinned();
                let press = self.ws.pin_tool.press(q, &pinned, shift);
                drop(pinned);
                match press {
                    Press::Missed => {
                        // On a slide a pin and its objects are never
                        // picked together; the pins window decides once
                        // the Select tool has had the press.
                        if !on_board {
                            self.ws.pin_tool.clear();
                        }
                        false
                    }
                    Press::Took { fresh } => {
                        if !on_board || fresh {
                            self.ws.tool.select.sel.clear();
                            self.ws.tool.select.gesture = None;
                        }
                        // The picked ink goes along: the Select tool
                        // carries the move, the pins follow it.
                        if on_board && !self.ws.tool.select.sel.is_empty() && self.ws.pin_tool.busy() && self.ws.pin_tool.active_handle().is_none() {
                            let c = self.canvases.active();
                            let z = c.zoom.max(1e-6);
                            let p = [(q[0] - c.pan[0]) / z, (q[1] - c.pan[1]) / z];
                            self.ws.tool.select.gesture = Some(crate::tools::select_tool::Gesture::Move { start: p, cur: p });
                            self.ws.pins_follow = true;
                        }
                        true
                    }
                    Press::Open(id) => {
                        self.open_pin_slide(id, area);
                        true
                    }
                }
            }
            PenEvent::Move(_) | PenEvent::Up(_) if self.ws.pin_tool.busy() && !self.ws.pins_follow => {
                let steps = self.canvases.undo_steps();
                self.pins_drag(matches!(ev, PenEvent::Up(_)), q, shift, area, steps);
                true
            }
            _ => false,
        }
    }

    /// Carry the pins' gesture to `q`, or end it (`up`): then the places
    /// they had go in the undo history, with the edit made since it was
    /// `steps` long (ink moved with them) folded in.
    fn pins_drag(&mut self, up: bool, q: [f32; 2], snap: bool, area: egui::Vec2, steps: usize) {
        let before = if let Some((pan, zoom)) = self.canvases.board_view() {
            // The pins show as the window sees them: move copies so, then
            // write the places back as kept.
            let ids: Vec<u64> = self.ws.pin_tool.moving().iter().map(|p| p.id).collect();
            let shown: Vec<crate::canvas::pins::Pin> = self.canvases.pinned().iter().map(|p| p.pin).collect();
            let mut scratch = crate::canvas::pins::PinBoard::scratch(shown);
            let from = if up {
                self.ws.pin_tool.release(q, snap, &mut scratch)
            } else {
                self.ws.pin_tool.drag(q, snap, &mut scratch);
                None
            };
            for id in ids {
                let Some(moved) = scratch.get_mut(id).map(|p| p.unviewed(pan, zoom)) else { continue };
                if let Some(pin) = self.canvases.pin_board().get_mut(id) {
                    pin.center = moved.center;
                    pin.scale = moved.scale;
                    pin.angle = moved.angle;
                }
            }
            from.map(|f| f.iter().map(|p| p.unviewed(pan, zoom)).collect::<Vec<_>>())
        } else {
            let board = self.canvases.pin_board();
            if up {
                let from = self.ws.pin_tool.release(q, snap, board);
                // Kept where it can be grabbed again on the canvas.
                for p in from.iter().flatten() {
                    if let Some(pin) = board.get_mut(p.id) {
                        pin.center = [pin.center[0].clamp(0.0, area.x.max(0.0)), pin.center[1].clamp(0.0, area.y.max(0.0))];
                    }
                }
                from
            } else {
                self.ws.pin_tool.drag(q, snap, board);
                None
            }
        };
        if let Some(places) = before {
            self.canvases.record_pins(crate::canvas::pins::PinChange { places, ..Default::default() }, steps);
        }
        if up {
            self.ws.pins_follow = false;
        }
    }

    /// In the pins window, after the Select tool had pointer event `ev`
    /// (`q` as for `pin_pointer`): pins follow a move of the picked ink,
    /// or are let go of when the press picked something else. `before`
    /// is the Select tool's pick before a press; `steps` the undo
    /// history's length before the event.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pins_after_tool(
        &mut self,
        ev: crate::input::pen::PenEvent,
        q: [f32; 2],
        shift: bool,
        before: Option<&crate::canvas::hit::Selection>,
        steps: usize,
        area: egui::Vec2,
    ) {
        use crate::input::pen::PenEvent;
        use crate::tools::select_tool::Gesture;
        if !self.canvases.on_board() || self.ws.tool.kind != crate::tools::ToolKind::Select {
            return;
        }
        match ev {
            PenEvent::Down(_) if !self.ws.pins_follow => {
                let moves_same = matches!(self.ws.tool.select.gesture, Some(Gesture::Move { .. })) && before == Some(&self.ws.tool.select.sel);
                if moves_same && !self.ws.pin_tool.selected.is_empty() {
                    // The picked pins go with the ink, without the smart
                    // guides, which only know the ink.
                    let pinned = self.canvases.pinned();
                    self.ws.pin_tool.follow(q, &pinned);
                    drop(pinned);
                    self.ws.tool.select.drop_guides();
                    self.ws.pins_follow = true;
                } else if !shift {
                    self.ws.pin_tool.clear();
                }
            }
            PenEvent::Move(_) | PenEvent::Up(_) if self.ws.pins_follow && self.ws.pin_tool.busy() => {
                self.pins_drag(matches!(ev, PenEvent::Up(_)), q, false, area, steps);
            }
            PenEvent::Up(_) => self.ws.pins_follow = false,
            _ => {}
        }
    }

    /// In the pins window, a box the Select tool is about to let go of
    /// (canvas point `p` its last corner) picks the pins inside it too.
    pub(super) fn pins_in_marquee(&mut self, p: [f32; 2]) {
        use crate::tools::select_tool::Gesture;
        if !self.canvases.on_board() || self.ws.tool.kind != crate::tools::ToolKind::Select {
            return;
        }
        let Some(Gesture::Marquee { start, .. }) = self.ws.tool.select.gesture else { return };
        let c = self.canvases.active();
        let z = c.zoom.max(1e-6);
        // A click, not a box (as `SelectState::end` tells them apart).
        if ((p[0] - start[0]).powi(2) + (p[1] - start[1]).powi(2)).sqrt() < 4.0 / z {
            return;
        }
        let q = |v: [f32; 2]| [c.pan[0] + v[0] * z, c.pan[1] + v[1] * z];
        let (a, b) = (q(start), q(p));
        let r = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
        let pinned = self.canvases.pinned();
        self.ws.pin_tool.select_in(r, &pinned, true);
    }

    /// The picked pins as kept (not as a window shows them): their places
    /// and frames, in pin space — the pins board's own units.
    fn picked_pins(&self) -> Vec<(crate::canvas::pins::Pin, crate::canvas::shape::Obb)> {
        let pins = if self.canvases.on_board() { self.canvases.window_pins() } else { self.canvases.pinned() };
        pins.iter().filter(|p| self.ws.pin_tool.selected.contains(&p.pin.id)).map(|p| (p.pin, p.frame())).collect()
    }

    /// The pins window's picked ink, which arranges with the pins.
    fn ink_with_pins(&self) -> crate::canvas::hit::Selection {
        if self.canvases.on_board() && self.ws.tool.kind == crate::tools::ToolKind::Select {
            self.ws.tool.select.sel.clone()
        } else {
            Default::default()
        }
    }

    /// Arrange the picked pins (and the pins window's picked ink with
    /// them) as `op` says: one undo step. False when no pin is picked.
    pub(super) fn arrange_with_pins(&mut self, op: crate::tools::arrange::Arrange) -> bool {
        let picked = self.picked_pins();
        if picked.is_empty() {
            return false;
        }
        let boxes: Vec<[f32; 4]> = picked.iter().map(|(_, f)| f.aabb()).collect();
        let sel = self.ink_with_pins();
        let steps = self.canvases.undo_steps();
        let c = self.canvases.active();
        let li = c.active_layer;
        // Pins on a slide are arranged on screen; the board's units are
        // the pins'.
        let zoom = if self.canvases.on_board() { c.zoom } else { 1.0 };
        let Some(layer) = c.layers.get(li) else { return true };
        let (strokes, shapes, moves) = crate::tools::arrange::plan_with(layer, &sel, &boxes, op, zoom);
        if !strokes.is_empty() || !shapes.is_empty() {
            self.canvases.active_mut().move_objects_each(li, &strokes, &shapes);
        }
        let mut places = Vec::new();
        for ((pin, _), d) in picked.iter().zip(moves) {
            if d == [0.0, 0.0] {
                continue;
            }
            if let Some(p) = self.canvases.pin_board().get_mut(pin.id) {
                places.push(*p);
                p.center = [p.center[0] + d[0], p.center[1] + d[1]];
            }
        }
        if places.is_empty() && self.canvases.undo_steps() == steps {
            self.toast = Some(("Nothing to move".to_string(), Instant::now()));
        }
        self.canvases.record_pins(crate::canvas::pins::PinChange { places, ..Default::default() }, steps);
        true
    }

    /// Size the picked pins (and the pins window's picked ink) alike, as
    /// `m` says: one undo step. False when no pin is picked.
    pub(super) fn match_with_pins(&mut self, m: crate::tools::arrange::Match) -> bool {
        let picked = self.picked_pins();
        if picked.is_empty() {
            return false;
        }
        let boxes: Vec<[f32; 4]> = picked.iter().map(|(_, f)| f.aabb()).collect();
        let sel = self.ink_with_pins();
        let steps = self.canvases.undo_steps();
        let c = self.canvases.active();
        let li = c.active_layer;
        let zoom = if self.canvases.on_board() { c.zoom } else { 1.0 };
        let Some(layer) = c.layers.get(li) else { return true };
        let (strokes, shapes, sizes) = crate::tools::arrange::plan_sizes_with(layer, &sel, &boxes, m, zoom);
        if !strokes.is_empty() || !shapes.is_empty() {
            self.canvases.active_mut().transform_objects_each(li, &strokes, &shapes);
        }
        let mut places = Vec::new();
        for ((pin, _), t) in picked.iter().zip(sizes) {
            let (o, x) = (t.apply([0.0, 0.0]), t.apply([1.0, 0.0]));
            let s = ((x[0] - o[0]).powi(2) + (x[1] - o[1]).powi(2)).sqrt();
            if (s - 1.0).abs() < 1e-5 {
                continue;
            }
            if let Some(p) = self.canvases.pin_board().get_mut(pin.id) {
                places.push(*p);
                p.center = t.apply(p.center);
                p.scale *= s;
            }
        }
        if places.is_empty() && self.canvases.undo_steps() == steps {
            self.toast = Some(("Already that size".to_string(), Instant::now()));
        }
        self.canvases.record_pins(crate::canvas::pins::PinChange { places, ..Default::default() }, steps);
        true
    }

    /// Put the picked pins above the other pins (`front`) or under them,
    /// and the pins window's picked ink likewise among the ink: one undo
    /// step. False when no pin is picked.
    pub(super) fn order_with_pins(&mut self, front: bool) -> bool {
        let ids = self.ws.pin_tool.selected.clone();
        if ids.is_empty() {
            return false;
        }
        let sel = self.ink_with_pins();
        let steps = self.canvases.undo_steps();
        if !sel.is_empty() {
            let c = self.canvases.active_mut();
            let li = c.active_layer;
            self.ws.tool.select.sel = c.reorder_objects(li, &sel.strokes, &sel.shapes, front);
        }
        let board = self.canvases.pin_board();
        let order = board.order();
        board.bring(&ids, front);
        let change = if board.order() != order { crate::canvas::pins::PinChange { order: Some(order), ..Default::default() } } else { Default::default() };
        self.canvases.record_pins(change, steps);
        self.ws.tool.select.rebind(self.canvases.active_index(), self.canvases.active());
        true
    }

    /// Show the picked pins on their slides only, or on every slide. Not
    /// an edit of any slide (only `pins.ron` is written), but an undo
    /// step where they were picked.
    pub(super) fn set_picked_pins_local(&mut self, local: bool) {
        let steps = self.canvases.undo_steps();
        let mut places = Vec::new();
        for id in self.ws.pin_tool.selected.clone() {
            if let Some(p) = self.canvases.pin_board().place(id).filter(|p| p.local != local) {
                places.push(p);
                self.set_pin_local(id, local);
            }
        }
        self.canvases.record_pins(crate::canvas::pins::PinChange { places, ..Default::default() }, steps);
    }

    /// The picked pins' bar: where their objects are, buttons to go there,
    /// show them on one slide or every slide, line them up, put them in
    /// front or behind, or unpin them. Not while ink is picked with them
    /// (the arrange bar is up then, and works on both).
    pub(super) fn show_pin_bar(&mut self, ctx: &egui::Context) {
        if self.ws.pin_tool.selected.is_empty() || !self.ws.tool.select.sel.is_empty() {
            return;
        }
        if !self.ws.ui_visible || self.ws.tool.kind != crate::tools::ToolKind::Select || self.ws.pin_tool.dragging() {
            return;
        }
        let pinned = self.canvases.pinned();
        let picked: Vec<(usize, bool)> = pinned
            .iter()
            .filter(|p| self.ws.pin_tool.selected.contains(&p.pin.id))
            .map(|p| (p.slide, p.pin.local))
            .collect();
        drop(pinned);
        let Some(&(slide, local)) = picked.first() else { return };
        let info = ui::arrange_bar::PinBarInfo {
            count: picked.len(),
            slide: picked.iter().all(|p| p.0 == slide).then_some(slide),
            here: slide == self.canvases.active_index() && !self.canvases.on_board(),
            local: picked.iter().all(|p| p.1 == local).then_some(local),
        };
        let action = ui::arrange_bar::show_pin(ctx, &info, &mut self.config.arrange_apart, &mut self.config.pack_mode, &self.hotkeys_cfg);
        use ui::arrange_bar::PinBarAction as A;
        match action {
            Some(A::Open) => {
                if let Some(id) = self.ws.pin_tool.one() {
                    let area = self.overlay_cache.canvas_rect(ctx).size();
                    self.open_pin_slide(id, area);
                }
            }
            Some(A::SetLocal(local)) => self.set_picked_pins_local(local),
            Some(A::Unpin) => self.unpin_picked_pins(),
            Some(A::Order(front)) => {
                self.order_with_pins(front);
            }
            Some(A::Arrange(op)) => {
                self.arrange_with_pins(op);
            }
            Some(A::Match(m)) => {
                self.match_with_pins(m);
            }
            None => {}
        }
    }

    /// Move the picked pins `px` screen pixels (real ones, as the
    /// selection's nudge): one undo step, with the ink nudged since the
    /// undo history was `steps` long folded in.
    pub(super) fn nudge_pins(&mut self, px: [f32; 2], pixels_per_point: f32, steps: usize) {
        let zoom = if self.canvases.on_board() { self.canvases.active().zoom.max(1e-3) } else { 1.0 };
        let per_px = 1.0 / (zoom * pixels_per_point.max(1e-3));
        let d = [px[0] * per_px, px[1] * per_px];
        let mut places = Vec::new();
        for id in self.ws.pin_tool.selected.clone() {
            if let Some(p) = self.canvases.pin_board().get_mut(id) {
                places.push(*p);
                p.center = [p.center[0] + d[0], p.center[1] + d[1]];
            }
        }
        self.canvases.record_pins(crate::canvas::pins::PinChange { places, ..Default::default() }, steps);
        // The step on top is the pins' now: the next nudge of the ink
        // makes a step of its own.
        self.ws.nudge_run = None;
    }
}
