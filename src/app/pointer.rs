//! A frame's pointer input: dragging to pan, the pen and the mouse handed to the tools,
//! the middle-button pan, and the tool work a pen-up leaves for the end of the frame.

use super::*;
use crate::input::pen::PenEvent;

impl OnScreenNotesApp {
    /// When a drag pans (Space held, or a slide that takes no edits), pan by the pen or the
    /// mouse, Shift moving the active layer instead; otherwise set the cursor the tool wants.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drag_pan(&mut self, ctx: &egui::Context, pen_events: &[crate::input::pen::PenEvent], client_origin: [i32; 2], drag_pans: bool, space_held: bool, editable: bool, pen_owns_pointer: bool, toolbar_clicked: bool, canvas_rect: egui::Rect) {
        if drag_pans {
            // Holding Shift as well retargets the drag from the
            // viewport to the *active layer*: its ink slides while
            // every other layer stays nailed down. The mode is
            // latched at pointer-down by `begin_pan_gesture`, so
            // this per-frame read only drives the cursor hint.
            let layer_mode = ctx.input(|i| i.modifiers.shift) && editable;
            // Without Space it is the slide's own drag: an open hand
            // until it grabs, and the arrow over the toolbar.
            let over_ui = |p: egui::Pos2| ctx.layer_id_at(p).is_some_and(|l| l.order > egui::Order::Background);
            let hover_ui = ctx.input(|i| i.pointer.hover_pos()).is_some_and(over_ui);
            if layer_mode || self.ws.layer_xform.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Move);
            } else if space_held || self.ws.pan_drag_anchor.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if !hover_ui {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }

            use crate::input::pen::PenEvent;
            let mut had_pen = false;
            for ev in pen_events {
                had_pen = true;
                let s = match ev {
                    PenEvent::Down(s) | PenEvent::Move(s) | PenEvent::Up(s) => s,
                };
                // Pen samples are already in window-client logical
                // pixels, same space as `canvas.pan`. No offset needed.
                let here = egui::pos2(s.pos[0], s.pos[1]);
                match ev {
                    PenEvent::Down(_) => {
                        // A tap on the toolbar, or on another app's
                        // window over ours, is not a pan.
                        let elsewhere = {
                            let [sx, sy] = pen_screen(client_origin, s.pos, ctx.pixels_per_point());
                            let w = crate::platform::top_level_window_at(sx, sy);
                            w != 0 && w != self.ws.hwnd
                        };
                        if over_ui(here) || elsewhere {
                            self.ws.pen_blocked = true;
                            continue;
                        }
                        self.ws.pen_blocked = false;
                        self.begin_pan_gesture(layer_mode);
                        self.ws.pan_drag_anchor = Some(here);
                    }
                    PenEvent::Move(_) => {
                        if self.ws.pen_blocked {
                            continue;
                        }
                        if let Some(anchor) = self.ws.pan_drag_anchor {
                            self.apply_pan_delta(here.x - anchor.x, here.y - anchor.y);
                        }
                        self.ws.pan_drag_anchor = Some(here);
                    }
                    PenEvent::Up(_) => {
                        if std::mem::take(&mut self.ws.pen_blocked) {
                            continue;
                        }
                        // Only a real drag ends here. A wheel-only
                        // layer zoom stays open until Space is
                        // released, so a stray pen tap mid-zoom
                        // doesn't chop the gesture into two undo
                        // steps.
                        if self.ws.pan_drag_anchor.take().is_some() {
                            self.commit_layer_xform();
                        }
                    }
                }
            }

            // Mouse path — only run when no pen events fired this frame
            // so the two sources don't double-add motion. The pointer
            // state is read out of `ctx.input` first and acted on
            // afterwards, so no canvas mutation happens while egui's
            // input lock is held.
            // Without Space, the mouse pans only when the pen is not the
            // one moving it (the tablet driver presses the button too).
            if !had_pen && (space_held || !pen_owns_pointer) {
                let (primary, pressed, cursor) = ctx.input(|i| {
                    (
                        i.pointer.primary_down(),
                        i.pointer.primary_pressed(),
                        i.pointer
                            .hover_pos()
                            .or(i.pointer.interact_pos())
                            .or(i.pointer.latest_pos()),
                    )
                });
                if primary {
                    if let Some(p) = cursor {
                        // Without Space a drag starts only with a press
                        // here on the slide: one on the toolbar, or
                        // held since before, is not a pan.
                        let may_start = space_held || (pressed && !toolbar_clicked && !over_ui(p));
                        match self.ws.pan_drag_anchor {
                            Some(anchor) => self.apply_pan_delta(p.x - anchor.x, p.y - anchor.y),
                            // No anchor yet: the button just went
                            // down, so this is the gesture start.
                            None if may_start => self.begin_pan_gesture(layer_mode),
                            None => {}
                        }
                        if self.ws.pan_drag_anchor.is_some() || may_start {
                            self.ws.pan_drag_anchor = Some(p);
                        }
                    }
                } else if self.ws.pan_drag_anchor.take().is_some() {
                    // Button-up ends a drag; same reasoning as the
                    // pen path — a wheel-only zoom keeps going
                    // until Space is released.
                    self.commit_layer_xform();
                }
            }
        } else {
            // Pan released — drop anchor, restore default cursor.
            self.ws.pan_drag_anchor = None;
            // Letting go of Space mid-gesture still ends it, so bake
            // any pending layer move / zoom rather than losing it.
            // This is also the only end-point a wheel-only layer
            // zoom has.
            self.commit_layer_xform();

            // Hide the OS cursor while the Pen / FreehandArrow tools
            // are active so it doesn't sit on top of the pen tip and
            // distract from the drawn line. Skip the hide when the
            // pointer is over a floating UI layer (toolbar, popup)
            // so the user can still see what they're about to click.
            let tool_hides_cursor = matches!(
                self.ws.tool.kind,
                crate::tools::ToolKind::Pen
                    | crate::tools::ToolKind::FreehandArrow
                    | crate::tools::ToolKind::Laser,
            );
            // The lassos need a visible pointer: their corners land
            // where it points. A crosshair, as while picking a colour
            // with Shift — a "precision aim" cue.
            let tool_wants_crosshair = matches!(
                self.ws.tool.kind,
                crate::tools::ToolKind::LassoErase
                    | crate::tools::ToolKind::LassoSelect,
            );
            let hover = ctx.input(|i| i.pointer.hover_pos());
            let on_ui = hover
                .and_then(|p| ctx.layer_id_at(p))
                .map(|l| l.order > egui::Order::Background)
                .unwrap_or(false);
            if tool_hides_cursor && !on_ui {
                ctx.set_cursor_icon(egui::CursorIcon::None);
            } else if tool_wants_crosshair && !on_ui {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            } else if self.ws.tool.kind == crate::tools::ToolKind::Select && !on_ui {
                // Say what a press here would do: grab a handle,
                // move the selection, or pick the object underneath.
                if let Some(p) = hover.map(|p| self.ws.view_flip.point(canvas_rect, p)) {
                    let c = self.canvases.active();
                    let local = [
                        ((p.x - canvas_rect.min.x) - c.pan[0]) / c.zoom,
                        ((p.y - canvas_rect.min.y) - c.pan[1]) / c.zoom,
                    ];
                    // Pins sit on top, so they answer first — unless
                    // the slide's own objects are being dragged.
                    let q = [p.x - canvas_rect.min.x, p.y - canvas_rect.min.y];
                    let icon = if self.ws.tool.select.gesture.is_some() {
                        select_cursor(&self.ws.tool.select, local, c)
                    } else {
                        pin_cursor(&self.ws.pin_tool, q, &self.canvases.pinned())
                            .or_else(|| select_cursor(&self.ws.tool.select, local, c))
                    };
                    if let Some(icon) = icon {
                        ctx.set_cursor_icon(icon);
                    }
                }
            }
        }
    }

    /// Hand this frame's pen samples to the active tool (or a pin).
    pub(super) fn dispatch_pen(&mut self, ctx: &egui::Context, pen_events: &[crate::input::pen::PenEvent], client_origin: [i32; 2], drag_pans: bool, editable: bool, canvas_rect: egui::Rect) {
        // ---- Dispatch pen events (window-client → canvas-local) -----
        // Apply the canvas's pan + zoom + the canvas-rect offset to each
        // sample, then dispatch into the active tool. Suppressed when
        // Space is held so a pan gesture doesn't leave ink behind.
        //
        // Also block dispatch when the pen is touching a floating UI
        // layer (toolbar, settings popup, color picker). Wintab does
        // not flow through the egui pointer, so the usual
        // "click-through ignored on widgets" behaviour does not kick
        // in automatically — we have to compare the pen position
        // against `ctx.layer_id_at` ourselves. Block on a UI Down
        // and stay blocked until the next Up so the gesture cannot
        // accidentally start a stroke half-way through tapping a
        // menu item.
        // The tablet driver's synthetic mouse press can reach us a frame
        // before the pen's own packet does. If the mouse path began a
        // gesture for it, drop that now — the pen events below are the
        // real thing, and the stroke must not be drawn twice.
        if !pen_events.is_empty() && self.ws.mouse_gesture {
            self.ws.tool.cancel();
            self.ws.eraser_override.cancel();
            // One tap, not two presses: no double-click.
            self.ws.pin_tool.forget_press();
            self.ws.pins_follow = false;
            self.ws.mouse_gesture = false;
            self.ws.pen_using_eraser = false;
        }
        if !drag_pans && self.loupe.is_none() && self.region_select.is_none() {
            // Mirror the current tool's size onto the eraser
            // override so the temporary erase uses the same brush
            // size as the active pen — feels natural while letting
            // the user keep their pen tool selected.
            self.ws.eraser_override.size  = self.ws.tool.size;
            self.ws.eraser_override.color = self.ws.tool.color;

            let ctrl_held  = ctx.input(|i| i.modifiers.ctrl);
            let shift_held = ctx.input(|i| i.modifiers.shift);
            // In the Select tool Shift means "add to / remove from
            // the selection" (and "snap rotation"), and Ctrl is left
            // for the copy / duplicate chords — so neither the
            // Shift colour-pick nor the Ctrl eraser applies there.
            // The `I` eyedropper still works.
            let select_active = self.ws.tool.kind == crate::tools::ToolKind::Select;
            self.ws.tool.select.shift = shift_held;
            self.ws.tool.select.alt = ctx.input(|i| i.modifiers.alt);

            // Shift-pick: while Shift is held over the canvas, give the
            // user a crosshair so they know the next tap will sample a
            // pixel instead of drawing ink. Toolbar / popups stay
            // visible — `set_cursor_icon` does not affect drawing
            // dispatch on its own, only the OS cursor glyph.
            if shift_held && !select_active && !self.ws.pen_blocked {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }

            for ev in pen_events {
                let s = match ev {
                    PenEvent::Down(s) | PenEvent::Move(s) | PenEvent::Up(s) => *s,
                };
                let pen_pos = egui::pos2(s.pos[0], s.pos[1]);
                let on_ui = ctx.layer_id_at(pen_pos)
                    .map(|l| l.order > egui::Order::Background)
                    .unwrap_or(false);
                match ev {
                    PenEvent::Down(_) => {
                        if on_ui {
                            self.ws.pen_blocked = true;
                            continue;
                        }
                        // Wintab runs a *system* context, so it hands
                        // us pen-down packets even when the tip is over
                        // another app's window — OSN is not
                        // always-on-top, so another window may sit
                        // above it.
                        // Without this guard every such tap falls
                        // through to `reclaim_foreground` below and
                        // yanks focus back to OSN: the user clicks a
                        // different app with the pen and OSN keeps
                        // stealing focus. Compare the top-level window
                        // under the pen tip against our own HWND; if
                        // it's a real, different window the user is
                        // drawing/clicking *there*, so swallow the
                        // whole gesture (Move + Up too, via
                        // `pen_blocked`) and don't reclaim.
                        let [sx, sy] = pen_screen(client_origin, s.pos, ctx.pixels_per_point());
                        let win_under = crate::platform::top_level_window_at(sx, sy);
                        if win_under != 0 && win_under != self.ws.hwnd {
                            self.ws.pen_blocked = true;
                            continue;
                        }
                        self.ws.pen_blocked = false;
                        // Pen landed on the canvas — the user wants
                        // to draw in OSN. If another app has the
                        // foreground, reclaim it so keyboard
                        // shortcuts (P, B, T…) keep flowing here.
                        // No-op on non-Win
                        // targets and when OSN is already foreground.
                        crate::platform::reclaim_foreground(self.ws.hwnd);
                        // Shift-pick wins over the eraser modifier:
                        // sample the pixel at the pen tip on Down,
                        // set the pen colour, and lock the rest of
                        // the gesture out of dispatch.
                        if (shift_held && !select_active) || self.ws.tool.eyedropper_pending {
                            self.ws.pen_picking = true;
                            let [sx, sy] = pen_screen(client_origin, s.pos, ctx.pixels_per_point());
                            if let Some(c) = crate::input::picker::pick_screen_color(sx, sy) {
                                self.take_picked_color(c);
                            }
                            // One-shot eyedropper: clear the pending
                            // flag so the next click draws normally.
                            self.ws.tool.eyedropper_pending = false;
                            continue;
                        }
                        self.ws.pen_picking = false;
                        // Lock the dispatch target for the rest of
                        // this gesture: if Ctrl was held at Down,
                        // route every Move + Up to the eraser
                        // override regardless of Ctrl state later.
                        self.ws.pen_using_eraser = ctrl_held && !select_active && editable;
                    }
                    PenEvent::Move(_) => {
                        if self.ws.pen_blocked || self.ws.pen_picking { continue; }
                    }
                    PenEvent::Up(_) => {
                        if self.ws.pen_blocked {
                            self.ws.pen_blocked = false;
                            continue;
                        }
                        if self.ws.pen_picking {
                            self.ws.pen_picking = false;
                            continue;
                        }
                    }
                }
                // Where it lands on the slide, a flipped view mirrored back.
                let flat = unflip_pen_event(*ev, self.ws.view_flip, canvas_rect);
                let fs = match flat {
                    PenEvent::Down(s) | PenEvent::Move(s) | PenEvent::Up(s) => s,
                };
                // An open drawing pad takes the pen (`app::pad`).
                let to_pad = transform_pen_event(flat, canvas_rect, self.canvases.active());
                if self.pad_pointer(to_pad, self.ws.pen_using_eraser) || self.crop_pointer(to_pad) {
                    if matches!(ev, PenEvent::Up(_)) {
                        self.ws.pen_using_eraser = false;
                    }
                    continue;
                }
                // A selection let go over the slide window moves there.
                if matches!(ev, PenEvent::Up(_)) && !self.ws.pen_using_eraser {
                    let ppp = ctx.pixels_per_point();
                    let screen = [client_origin[0] as f32 + s.pos[0] * ppp, client_origin[1] as f32 + s.pos[1] * ppp];
                    if self.drop_on_slide_window(screen, ppp) {
                        continue;
                    }
                }
                // Pins sit over the slide; see `pin_pointer`.
                let q = [fs.pos[0] - canvas_rect.min.x, fs.pos[1] - canvas_rect.min.y];
                let dispatched = transform_pen_event(flat, canvas_rect, self.canvases.active());
                let pins = editable && !self.ws.pen_using_eraser;
                self.feed_pins_and_tool(dispatched, q, shift_held, canvas_rect.size(), pins);
                if matches!(ev, PenEvent::Up(_)) {
                    // Gesture done — release the lock so the next
                    // Down can re-evaluate Ctrl state.
                    self.ws.pen_using_eraser = false;
                }
            }
        }
    }

    /// Pointer event `ev` (canvas-local) for the pins and then the active
    /// tool; `q` is it in points from the canvas area's top-left. With
    /// `pins` off (an eraser drag, a locked slide) the pins never see it.
    /// In the pins window the pins also hear how the Select tool took it
    /// (`pins_after_tool`, `pins_in_marquee`), as they are picked with the
    /// board's ink.
    fn feed_pins_and_tool(&mut self, ev: PenEvent, q: [f32; 2], shift: bool, area: egui::Vec2, pins: bool) {
        if pins && self.pin_pointer(ev, q, shift, area) {
            return;
        }
        if self.grab_pan(ev, q) {
            return;
        }
        let board = pins && self.canvases.on_board() && self.ws.tool.kind == crate::tools::ToolKind::Select;
        let before = (board && matches!(ev, PenEvent::Down(_))).then(|| self.ws.tool.select.sel.clone());
        let steps = self.canvases.undo_steps();
        if board {
            if let PenEvent::Up(s) = ev {
                self.pins_in_marquee(s.pos);
            }
        }
        let target_tool: &mut ActiveTool = if self.ws.pen_using_eraser {
            &mut self.ws.eraser_override
        } else {
            &mut self.ws.tool
        };
        if self.canvases.active_editable() {
            self.canvases.edit_active(|c| crate::input::pen::dispatch(ev, target_tool, c));
        } else {
            // A locked slide: only the tools that change nothing get here
            // (the Select tool picking, the laser), and it is not flagged
            // for the autosave.
            self.canvases.look_active(|c| crate::input::pen::dispatch(ev, target_tool, c));
        }
        if board {
            self.pins_after_tool(ev, q, shift, before.as_ref(), steps, area);
        }
        // A press the Select tool took as a grab: the drag pans from here.
        if matches!(ev, PenEvent::Down(_)) && self.grabbing() {
            self.ws.grab_pan = Some(super::workspace::GrabPan { start: q, last: q, far: false });
        }
    }

    /// The Select tool holds a grab: a press on a locked slide on what a
    /// drag would move where it takes edits (`Gesture::Grab`).
    fn grabbing(&self) -> bool {
        self.ws.tool.kind == crate::tools::ToolKind::Select
            && !self.ws.pen_using_eraser
            && matches!(self.ws.tool.select.gesture, Some(crate::tools::select_tool::Gesture::Grab { .. }))
    }

    /// Pointer event `ev` (`q` as in `feed_pins_and_tool`) while the Select
    /// tool holds a grab: once it has gone further than a click, the view
    /// follows it, and its let-go picks nothing. A let-go that did not
    /// travel is the tool's (a click: it selects). True when the event was
    /// the grab's alone.
    fn grab_pan(&mut self, ev: PenEvent, q: [f32; 2]) -> bool {
        let g = match self.ws.grab_pan {
            Some(g) if self.grabbing() && !matches!(ev, PenEvent::Down(_)) => g,
            _ => {
                self.ws.grab_pan = None;
                return false;
            }
        };
        let gone = ((q[0] - g.start[0]).powi(2) + (q[1] - g.start[1]).powi(2)).sqrt();
        let far = g.far || gone >= crate::tools::select_tool::DRAG_SLOP_PX;
        if far {
            // In points as it shows unflipped, as the view's pan is.
            let (pan, _) = self.canvases.active_view_mut();
            pan[0] += q[0] - g.last[0];
            pan[1] += q[1] - g.last[1];
        }
        match ev {
            PenEvent::Up(_) => {
                self.ws.grab_pan = None;
                if far {
                    self.ws.tool.select.gesture = None;
                }
                far
            }
            _ => {
                let last = if far { q } else { g.last };
                self.ws.grab_pan = Some(super::workspace::GrabPan { start: g.start, last, far });
                true
            }
        }
    }

    /// Hand the mouse to the active tool (or a pin) when the pen is not the one driving it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_mouse(&mut self, ctx: &egui::Context, client_origin: [i32; 2], drag_pans: bool, pen_owns_pointer: bool, editable: bool, toolbar_clicked: bool, canvas_rect: egui::Rect) {
        // ---- Mouse ----------------------------------------------------
        // The mouse draws whenever the pen is not the one driving the
        // pointer. A tablet driver moves the system cursor and presses
        // the left button on the pen's behalf, so while the pen is
        // down, or was used a moment ago, those synthetic mouse
        // events must be ignored or every pen stroke would be drawn
        // twice. With the pen out of range — or no tablet at all —
        // the mouse has the canvas to itself.
        if !drag_pans && !pen_owns_pointer
            && self.region_select.is_none() && self.loupe.is_none()
        {
            let (shift_held, ctrl_held, primary_now, cursor) = ctx.input(|i| {
                (
                    i.modifiers.shift,
                    i.modifiers.ctrl || i.modifiers.command,
                    i.pointer.primary_down(),
                    i.pointer.hover_pos().or(i.pointer.interact_pos()),
                )
            });
            // Same rule as the pen path: Shift belongs to the Select
            // tool while it is active.
            let select_active = self.ws.tool.kind == crate::tools::ToolKind::Select;
            self.ws.tool.select.shift = shift_held;
            self.ws.tool.select.alt = ctx.input(|i| i.modifiers.alt);
            // Shift + click = colour pick. Resolve here so the
            // sampling click does not also start a stroke.
            let picking = (shift_held && !select_active) || self.ws.tool.eyedropper_pending;
            if picking {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if picking && primary_now && !self.ws.mouse_was_down {
                if let Some(p) = cursor {
                    let ppp = ctx.pixels_per_point();
                    let sx = client_origin[0] + (p.x * ppp) as i32;
                    let sy = client_origin[1] + (p.y * ppp) as i32;
                    if let Some(c) = crate::input::picker::pick_screen_color(sx, sy) {
                        self.take_picked_color(c);
                    }
                }
                // One-shot eyedropper: clear after a successful pick.
                self.ws.tool.eyedropper_pending = false;
                // Mark down so the next frame's still-held click
                // does not trigger a stroke or a second pick.
                self.ws.mouse_was_down = true;
            }
            if !primary_now && !self.ws.mouse_gesture {
                self.ws.mouse_was_down = false;
            }
            if picking {
                // Skip the rest of the mouse-drawing path entirely
                // while picking; otherwise a release would synthesise
                // a pen-up event over the freshly picked colour.
            } else if let Some(p) = cursor {
                // Where it lands on the slide, a flipped view mirrored back.
                let flat = self.ws.view_flip.point(canvas_rect, p);
                let cursor_screen = [
                    (flat.x - canvas_rect.min.x).max(0.0),
                    (flat.y - canvas_rect.min.y).max(0.0),
                ];
                if let Some(ev) = interaction::mouse_to_pen_event(
                    primary_now,
                    &mut self.ws.mouse_was_down,
                    cursor_screen,
                    self.canvases.active(),
                ) {
                    if matches!(ev, PenEvent::Down(_)) {
                        // A press on the toolbar, the layer panel or a
                        // popup is a click on that widget, not ink on
                        // the canvas underneath it. Decided once at
                        // press; the rest of the drag follows it.
                        let on_ui = toolbar_clicked
                            || ctx
                                .layer_id_at(p)
                                .map(|l| l.order > egui::Order::Background)
                                .unwrap_or(false);
                        self.ws.mouse_gesture = !on_ui;
                        if self.ws.mouse_gesture {
                            // Same reasons as the pen path: keep
                            // keyboard shortcuts flowing here, and
                            // let Ctrl turn this drag into an erase.
                            crate::platform::reclaim_foreground(self.ws.hwnd);
                            self.ws.pen_using_eraser = ctrl_held && !select_active && editable;
                        }
                    }
                    if self.ws.mouse_gesture {
                        // An open drawing pad takes the mouse (`app::pad`).
                        // Crop mode takes it too (`app::crop`).
                        let to_pad = self.pad_pointer(ev, self.ws.pen_using_eraser) || self.crop_pointer(ev);
                        // A selection let go over the slide window
                        // moves there.
                        let dropped = !to_pad && matches!(ev, PenEvent::Up(_)) && !self.ws.pen_using_eraser && {
                            let ppp = ctx.pixels_per_point();
                            let screen = [client_origin[0] as f32 + p.x * ppp, client_origin[1] as f32 + p.y * ppp];
                            self.drop_on_slide_window(screen, ppp)
                        };
                        // Pins sit over the slide; see `pin_pointer`.
                        if !to_pad && !dropped {
                            let pins = editable && !self.ws.pen_using_eraser;
                            self.feed_pins_and_tool(ev, cursor_screen, shift_held, canvas_rect.size(), pins);
                        }
                        if matches!(ev, PenEvent::Up(_)) {
                            self.ws.mouse_gesture = false;
                            self.ws.pen_using_eraser = false;
                        }
                    }
                }
            }
        } else if !self.ws.mouse_gesture {
            // Someone else has the pointer. Follow the button so that
            // when the mouse gets it back, drawing needs a fresh
            // press rather than picking up one that was never its
            // own (the pen's synthetic press, a pan drag…). A mouse
            // drag that is merely paused — Space held mid-stroke —
            // keeps its state so its release still ends the stroke.
            self.ws.mouse_was_down = ctx.input(|i| i.pointer.primary_down());
        }
    }

    /// A middle-button drag pans the view.
    pub(super) fn middle_button_pan(&mut self, ctx: &egui::Context, space_held: bool) {
        // ---- Middle-button pan ----------------------------------------
        // Middle drag pans the viewport without touching the keyboard.
        // Drawing only reads the primary button, so the two never
        // compete. Runs after the tool cursors above so the grab hand
        // wins. Space owns the pan while held; a press on the toolbar
        // or a popup is not a pan.
        let (middle_down, middle_pressed, cursor) = ctx.input(|i| {
            (
                i.pointer.middle_down(),
                i.pointer.button_pressed(egui::PointerButton::Middle),
                i.pointer
                    .hover_pos()
                    .or(i.pointer.interact_pos())
                    .or(i.pointer.latest_pos()),
            )
        });
        if !middle_down || space_held
            || self.loupe.is_some() || self.region_select.is_some()
        {
            self.ws.middle_pan_anchor = None;
        } else if let Some(p) = cursor {
            match self.ws.middle_pan_anchor {
                Some(anchor) => self.apply_pan_delta(p.x - anchor.x, p.y - anchor.y),
                None if middle_pressed => {
                    let on_ui = ctx
                        .layer_id_at(p)
                        .map(|l| l.order > egui::Order::Background)
                        .unwrap_or(false);
                    if !on_ui {
                        self.begin_pan_gesture(false);
                        self.ws.middle_pan_anchor = Some(p);
                    }
                }
                None => {}
            }
            if self.ws.middle_pan_anchor.is_some() {
                self.ws.middle_pan_anchor = Some(p);
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
    }

    /// Run the lasso capture a pen-up asked for, now that the view's DPI is known.
    pub(super) fn run_deferred_tools(&mut self, ctx: &egui::Context) {
        // ---- Deferred lasso-select capture ----------------------------
        // The Lasso-Select tool stashes the closed polygon on pen-up;
        // run the (chrome-hidden) screen capture here where the HWND +
        // DPI are available, then insert the masked region as a bottom
        // image layer.
        if let Some(poly) = self.ws.tool.pending_lasso_capture.take().filter(|_| self.canvases.active_editable()) {
            self.queue_lasso_capture(poly, ctx.pixels_per_point());
        }
        if let Some(id) = self.ws.tool.pending_portal.take() {
            self.follow_portal(id, ctx);
        }
        // An arrow let go in the open: its list of slides is drawn next
        // frame, before anything else can happen to the slide.
        if self.ws.tool.loose.is_some() {
            let (slide, editable) = (self.canvases.active_index(), self.canvases.active_editable());
            self.ws.tool.sync_arrow(slide, self.canvases.active(), editable);
            ctx.request_repaint();
        }
    }
}

/// The screen pixel under a pen sample at window-client points `pos`, the
/// client area's top-left being `client_origin` (screen pixels).
fn pen_screen(client_origin: [i32; 2], pos: [f32; 2], ppp: f32) -> [i32; 2] {
    [client_origin[0] + (pos[0] * ppp).round() as i32, client_origin[1] + (pos[1] * ppp).round() as i32]
}
