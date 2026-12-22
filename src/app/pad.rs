//! Drawing pads (`canvas::pad`): open a still picture for painting, send
//! the pen into it, and put it back into its slide as that picture's
//! pixels.
//!
//! While a pad is open the pen and eraser tools paint into it: the pen
//! style picks the brush (pen, pencil, marker or airbrush, which are the
//! pad's alone) and Ctrl or the eraser tool erases. Lasso erase (X) rubs
//! out what its loop covers, then gives the brush back. Undo and redo
//! step through its strokes. Esc, a press outside it, another tool or
//! another slide puts it away: its pixels go into the slide, one undo
//! step there for the whole time it was open. Only then — nothing is
//! written while it is open (the user's choice: no copy of the picture
//! every 30 s), so a crash loses what was drawn since it was opened.
//! The picture the pad replaced stays on disk while undo can bring it
//! back, and goes when the app closes if no slide uses it.

use super::*;
use crate::canvas::pad::{self, Brush, PadFrame, Walk};
use crate::canvas::pad_gpu::{self, Session};
use crate::input::pen::PenEvent;
use crate::tools::ToolKind;
use std::sync::Arc;

/// The drawing pad open now, if any.
#[derive(Default)]
pub(super) struct PadState {
    edit: Option<PadEdit>,
    /// Shown textures of pads put away, freed at the start of the next
    /// frame: never in the frame that drew them.
    retired: Vec<egui::TextureId>,
    /// A press outside the open pad put it away; the rest of that gesture
    /// draws nothing.
    swallow: bool,
}

struct PadEdit {
    session: Session,
    slide: usize,
    layer: usize,
    shape: usize,
    /// Address of the picture's `png` bytes as the slide holds them now:
    /// how the picture is found again, and drawn live (`OverlayCache::set_pad`).
    key: usize,
    /// The picture as it was when opened: the slide's one undo step.
    original: Shape,
    frame: PadFrame,
    walk: Option<Walk>,
    /// The tool before the pad was opened, given back by Esc.
    prev_tool: ToolKind,
    /// The pad's drawing tool last used (pen or eraser): lasso erase
    /// gives it back once done.
    brush_tool: ToolKind,
    /// When the airbrush last sprayed for the pen held still.
    last_tick: Instant,
    /// `session.edits` when the slide last got the pixels.
    saved_edits: u64,
    /// The pad's paper (straight RGBA, alpha its opacity); `None` for a
    /// picture that is not a pad. Changed with the paper bar.
    paper: Option<[u8; 4]>,
    /// The pad's paper grain; `None` for none. Changed with the paper bar.
    grain: Option<crate::canvas::grain::Grain>,
    /// The paper or its grain changed while open: the slide's undo step
    /// covers it.
    paper_changed: bool,
}

/// Paper colours one tap away on the paper bar.
const PAPERS: [([u8; 3], &str); 5] = [
    ([255, 255, 255], "White"),
    ([246, 238, 220], "Cream"),
    ([160, 160, 160], "Grey"),
    ([52, 54, 58], "Slate"),
    ([18, 18, 20], "Black"),
];

impl PadState {
    /// Take `other`'s textures waiting to be freed, to free with these.
    pub(super) fn take_retired(&mut self, other: &mut PadState) {
        self.retired.append(&mut other.retired);
    }

    pub(super) fn is_open(&self) -> bool {
        self.edit.is_some()
    }

    /// For `app::press_log`.
    pub(super) fn debug(&self) -> String {
        format!("open={} swallow={}", self.edit.is_some(), self.swallow)
    }

    /// What the canvas draws in the open pad's place.
    fn shown(&self) -> Option<(usize, egui::TextureId)> {
        self.edit.as_ref().map(|e| (e.key, e.session.texture_id()))
    }
}

/// Where picture `key` is on `layer`: at `hint` if it is still there.
fn find(layer: &crate::canvas::canvas::Layer, key: usize, hint: usize) -> Option<usize> {
    let is = |s: &Shape| matches!(s, Shape::Raster { png, .. } if Arc::as_ptr(png) as usize == key);
    if layer.shapes.get(hint).is_some_and(is) {
        return Some(hint);
    }
    layer.shapes.iter().position(is)
}

impl OnScreenNotesApp {
    /// Once a frame, before anything is drawn: free what pads put away
    /// last frame, put the open one away if its slide, tool or picture
    /// went, follow the picture, and have the canvas show it live.
    pub(super) fn pad_frame_start(&mut self) {
        // Never in the slide window's frame: a texture made earlier this
        // frame could be the one freed. Its pads' go to the overlay's.
        if !self.canvases.in_view() {
            for id in self.ws.pad.retired.drain(..) {
                pad_gpu::free_texture(id);
            }
        }
        if let Some(e) = self.ws.pad.edit.as_ref() {
            let leave = self.canvases.active_index() != e.slide
                || !self.canvases.active_editable()
                || !matches!(self.ws.tool.kind, ToolKind::Pen | ToolKind::Eraser | ToolKind::LassoErase);
            if leave {
                self.close_pad(false);
            }
        }
        if let Some(e) = self.ws.pad.edit.as_mut() {
            if matches!(self.ws.tool.kind, ToolKind::Pen | ToolKind::Eraser) {
                e.brush_tool = self.ws.tool.kind;
            }
        }
        self.ws.tool.pad_open = self.ws.pad.is_open();
        if !self.ws.tool.pad_open {
            self.ws.tool.pending_pad_erase = None;
        }
        if let Some(e) = self.ws.pad.edit.as_mut() {
            let found = self
                .canvases
                .slide(e.slide)
                .and_then(|c| c.layers.get(e.layer))
                .and_then(|l| find(l, e.key, e.shape).map(|i| (i, &l.shapes[i])));
            match found {
                Some((i, shape)) => {
                    e.shape = i;
                    if let Some(f) = PadFrame::of(shape, e.session.size()) {
                        e.frame = f;
                    }
                }
                None => {
                    // Gone from under it (nothing should do that while it
                    // is open): what was drawn on it is lost.
                    let e = self.ws.pad.edit.take().expect("checked above");
                    self.ws.pad.retired.push(e.session.texture_id());
                    self.toast = Some(("The picture being drawn on went away".to_string(), Instant::now()));
                }
            }
        }
        self.overlay_cache.set_pad(self.ws.pad.shown());
    }

    /// The picture store moved the open pad's bytes to the media folder:
    /// follow them to the slide's new (preview) bytes.
    pub(super) fn pad_follow_store(&mut self, swaps: &[(Arc<Vec<u8>>, crate::canvas::shape::PictureRef)]) {
        let Some(e) = self.ws.pad.edit.as_mut() else { return };
        if !swaps.iter().any(|(from, _)| Arc::as_ptr(from) as usize == e.key) {
            return;
        }
        if let Some(Shape::Raster { png, .. }) = self.canvases.slide(e.slide).and_then(|c| c.layers.get(e.layer)).and_then(|l| l.shapes.get(e.shape)) {
            e.key = Arc::as_ptr(png) as usize;
        }
    }

    /// A new pad on the last paper picked (white to start), open for
    /// drawing. With objects selected it lies on them, the selection's
    /// box exactly (the user's choice: on top, not beside as new media
    /// go); its pixels are a new pad's worth, or the screen's if that is
    /// more (`pad::px_for`). With nothing selected it is in the middle of
    /// the view at one pixel a screen pixel (smaller if the view is).
    pub(super) fn new_pad(&mut self, ctx: &egui::Context, canvas_rect: egui::Rect) {
        if !self.may_edit() {
            return;
        }
        if !pad_gpu::available() {
            self.toast = Some(("Drawing pads need the GPU renderer".to_string(), Instant::now()));
            return;
        }
        let (pan, zoom) = {
            let c = self.canvases.active();
            (c.pan, c.zoom.max(1e-3))
        };
        let ppp = ctx.pixels_per_point().max(0.01);
        let like = self.selection_bounds().and_then(|b| {
            let size = [b[2] - b[0], b[3] - b[1]];
            let px = pad::px_for(size, ppp * zoom, pad_gpu::max_side())?;
            Some(([b[0], b[1]], size, px))
        });
        self.close_pad(false);
        let (pos, size, px) = like.unwrap_or_else(|| {
            let px = pad::NEW_SIZE;
            let mut size = [px[0] as f32 / ppp / zoom, px[1] as f32 / ppp / zoom];
            let view = [canvas_rect.width() / zoom, canvas_rect.height() / zoom];
            let fit = (view[0] * 0.9 / size[0]).min(view[1] * 0.9 / size[1]).min(1.0);
            if fit > 0.0 {
                size = [size[0] * fit, size[1] * fit];
            }
            let center = [(canvas_rect.width() * 0.5 - pan[0]) / zoom, (canvas_rect.height() * 0.5 - pan[1]) / zoom];
            ([center[0] - size[0] * 0.5, center[1] - size[1] * 0.5], size, px)
        });
        let Some(png) = pad::blank_png(px) else { return };
        let shape = Shape::Raster {
            pos,
            size,
            png: Arc::new(png),
            px_size: px,
            color: [0; 4],
            rotation: 0.0,
            kind: crate::canvas::shape::RasterKind::Image,
            media: None,
            picture: None,
            pin: 0,
            flip: false,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            paper: Some(self.config.pad_paper),
            grain: self.config.pad_grain_on.then_some(self.config.pad_grain),
        };
        self.insert_and_select(Vec::new(), vec![shape], [0.0, 0.0]);
        let layer = self.canvases.active().active_layer;
        if let Some(&i) = self.ws.tool.select.sel.shapes.first() {
            self.open_pad(layer, i);
        }
    }

    /// Open the selected picture for drawing on.
    pub(super) fn draw_on_selected_picture(&mut self) {
        if !self.may_edit() {
            return;
        }
        match self.selected_picture() {
            Some((_, layer, shape)) => {
                self.open_pad(layer, shape);
            }
            None => self.toast = Some(("Select one picture to draw on".to_string(), Instant::now())),
        }
    }

    /// Open picture `shape` on `layer` of the active slide for drawing on.
    fn open_pad(&mut self, layer: usize, shape: usize) -> bool {
        self.close_pad(false);
        let say = |app: &mut Self, msg: &str| {
            app.toast = Some((msg.to_string(), Instant::now()));
            false
        };
        if !pad_gpu::available() {
            return say(self, "Drawing pads need the GPU renderer");
        }
        let slide = self.canvases.active_index();
        let Some(s) = self.canvases.active().layers.get(layer).and_then(|l| l.shapes.get(shape)).cloned() else {
            return false;
        };
        let Shape::Raster { png, media, link, paper, grain, color, kind, .. } = &s else {
            return say(self, "Only a picture can be drawn on");
        };
        let mut paper = *paper;
        let grain = *grain;
        // Pads made before they had paper of their own: white pictures
        // with ink drawn into them, told apart by the colour they were
        // made with. Their ink is lifted off the white once, and white
        // paper goes behind it.
        let old_pad = paper.is_none() && *color == pad::WHITE && *kind == crate::canvas::shape::RasterKind::Image;
        if media.is_some() {
            return say(self, "Videos and GIFs cannot be drawn on");
        }
        if *link != 0 {
            return say(self, "This picture is linked to a PureRef board; a resync would undo drawing on it");
        }
        let key = Arc::as_ptr(png) as usize;
        let media_dir = crate::persistence::paths::media_dir().ok();
        let Some(img) = crate::clipboard::still_pixels(&s, media_dir.as_deref()) else {
            return say(self, "Could not read the picture's pixels");
        };
        let (w, h) = img.dimensions();
        let max = pad_gpu::max_side();
        if w > max || h > max {
            return say(self, &format!("Pictures up to {max} pixels a side can be drawn on; this one is {w}×{h}"));
        }
        let Some(frame) = PadFrame::of(&s, [w, h]) else { return false };
        let mut pixels = img.into_raw();
        let lifted = old_pad && pad::is_opaque(&pixels);
        if lifted {
            pad::lift_off_white(&mut pixels);
            paper = Some(pad::WHITE);
        }
        let Some(session) = Session::new(pixels, w, h, paper.is_some()) else {
            return say(self, "The GPU could not open the picture for drawing");
        };
        // The grain strokes take, ready before the first one is drawn.
        pad_gpu::warm_grain(&[grain.unwrap_or(self.config.pad_grain).texture]);
        let prev_tool = self.ws.tool.kind;
        if !matches!(prev_tool, ToolKind::Pen | ToolKind::Eraser) {
            self.ws.tool.kind = ToolKind::Pen;
        }
        self.ws.pad.edit = Some(PadEdit {
            session,
            slide,
            layer,
            shape,
            key,
            original: s,
            frame,
            walk: None,
            prev_tool,
            brush_tool: ToolKind::Pen,
            last_tick: Instant::now(),
            // A lifted old pad's new pixels must reach the slide even if
            // nothing is drawn.
            saved_edits: if lifted { u64::MAX } else { 0 },
            paper,
            grain,
            paper_changed: false,
        });
        if lifted {
            self.set_pad_paper(pad::WHITE, false);
        }
        self.ws.tool.pad_open = true;
        self.overlay_cache.set_pad(self.ws.pad.shown());
        self.toast = Some(("Drawing on the picture: pen, pencil, marker, airbrush. Ctrl erases, X lasso-erases. Esc when done".to_string(), Instant::now()));
        true
    }

    /// Put the open pad away: its pixels go into the slide, one undo step
    /// there for the whole time it was open. `restore_tool` gives back the
    /// tool it was opened from (Esc does; a tool picked to leave it stays).
    pub(super) fn close_pad(&mut self, restore_tool: bool) {
        let Some(mut e) = self.ws.pad.edit.take() else { return };
        self.ws.tool.pad_open = false;
        self.ws.tool.pending_pad_erase = None;
        self.ws.pad.retired.push(e.session.texture_id());
        self.overlay_cache.set_pad(None);
        let saved = self.pad_write(&mut e);
        if e.session.edits > 0 || e.paper_changed {
            match saved {
                Some(at) => {
                    let original = e.original.clone();
                    let layer = e.layer;
                    self.edit_pad_slide(e.slide, |c| {
                        if let Some(now) = c.layers.get(layer).and_then(|l| l.shapes.get(at)).cloned() {
                            c.undo_log.push(crate::canvas::canvas::UndoEntry::ShapeReplaced(layer, at, original, now));
                            c.redo_log.clear();
                        }
                    });
                }
                None => self.toast = Some(("Could not save the drawing into the slide".to_string(), Instant::now())),
            }
        }
        if restore_tool {
            self.ws.tool.kind = e.prev_tool;
        }
    }

    /// Run `f` on slide `slide` (under its own view).
    fn edit_pad_slide<R>(&mut self, slide: usize, f: impl FnOnce(&mut crate::canvas::canvas::Canvas) -> R) -> Option<R> {
        let (pan, zoom) = self.canvases.slide(slide).map(|c| (c.pan, c.zoom))?;
        self.canvases.edit_slide_in_view(slide, pan, zoom, f)
    }

    /// Write the pad's pixels into its picture in the slide, with no undo
    /// step, if they changed since last time. Where the picture is then,
    /// `None` if it could not be done.
    fn pad_write(&mut self, e: &mut PadEdit) -> Option<usize> {
        e.session.end();
        let at =find(self.canvases.slide(e.slide)?.layers.get(e.layer)?, e.key, e.shape)?;
        if e.session.edits == e.saved_edits {
            return Some(at);
        }
        let started = Instant::now();
        let edits = e.session.edits;
        let pixels = e.session.read_pixels()?;
        let [w, h] = e.session.size();
        let png = pad::encode_png(&image::RgbaImage::from_raw(w, h, pixels)?)?;
        let at = self.pad_put(e, png, edits)?;
        log::info!("pad {w}x{h} written into slide {} in {:?}", e.slide + 1, started.elapsed());
        Some(at)
    }

    /// Put `png`, the pad's pixels when `session.edits` was `edits`, into
    /// its picture in the slide, with no undo step. Where the picture is
    /// then, `None` if it could not be done.
    fn pad_put(&mut self, e: &mut PadEdit, png: Vec<u8>, edits: u64) -> Option<usize> {
        let at = find(self.canvases.slide(e.slide)?.layers.get(e.layer)?, e.key, e.shape)?;
        let [w, h] = e.session.size();
        let png = Arc::new(png);
        let key = Arc::as_ptr(&png) as usize;
        let layer = e.layer;
        self.edit_pad_slide(e.slide, |c| {
            let l = c.layers.get_mut(layer)?;
            let Some(Shape::Raster { png: p, px_size, picture, .. }) = l.shapes.get_mut(at) else { return None };
            *p = png;
            *px_size = [w, h];
            // The pixels are the slide's own now; the picture store
            // moves big ones to the media folder again.
            *picture = None;
            l.rev = l.rev.wrapping_add(1);
            Some(())
        })??;
        e.key = key;
        e.shape = at;
        e.saved_edits = edits;
        Some(at)
    }

    /// A pen or mouse step, in canvas units. `true` when the pad took it:
    /// a pad is open, or a press outside one just put it away.
    pub(super) fn pad_pointer(&mut self, ev: PenEvent, erase: bool) -> bool {
        if self.ws.pad.swallow {
            if matches!(ev, PenEvent::Up(_)) {
                self.ws.pad.swallow = false;
            }
            return true;
        }
        if self.ws.pad.edit.is_none() {
            return false;
        }
        // Lasso erase draws its loop as off a pad (`ActiveTool`); the
        // shape it closes comes back through `pad_flush`.
        if !erase && self.ws.tool.kind == ToolKind::LassoErase {
            return false;
        }
        if let PenEvent::Down(s) = ev {
            if !self.ws.pad.edit.as_ref().is_some_and(|e| e.frame.contains(s.pos)) {
                self.close_pad(false);
                self.ws.pad.swallow = true;
                return true;
            }
        }
        let brush = if erase || self.ws.tool.kind == ToolKind::Eraser { Brush::Eraser } else { Brush::of_style(self.ws.tool.style) };
        let brush_grain = self.config.pad_brush_grain.get(brush);
        let paper_grain = self.config.pad_grain;
        // The tool's size is on screen: a diameter, the eraser's a radius.
        let zoom = self.canvases.active().zoom.max(1e-3);
        let on_screen = if brush == Brush::Eraser { self.ws.tool.size.max(2.0) } else { self.ws.tool.size * 0.5 };
        let color = self.ws.tool.color;
        // The settings' pressure curve, as ink off a pad takes it.
        let curve = crate::canvas::stroke::pressure_curve();
        let Some(e) = self.ws.pad.edit.as_mut() else { return false };
        // Pad pixels one screen point takes, for ink's thinnest line.
        let px = e.frame.px_per_unit() / zoom;
        let r_max = on_screen * px;
        let mut stamps = Vec::new();
        match ev {
            PenEvent::Down(s) => {
                let mut walk = Walk::new(brush, r_max, px);
                e.last_tick = Instant::now();
                // The pad's own grain, or (with none) the last one picked.
                let grain = pad::StrokeGrain::new(&e.grain.unwrap_or(paper_grain), &e.frame, brush_grain);
                e.session.begin(brush, color, grain.as_ref());
                walk.step(e.frame.to_px(s.pos), crate::canvas::stroke::apply_curve(s.pressure, curve), &mut stamps);
                e.walk = Some(walk);
            }
            PenEvent::Move(s) | PenEvent::Up(s) => {
                if let Some(walk) = e.walk.as_mut() {
                    walk.step(e.frame.to_px(s.pos), crate::canvas::stroke::apply_curve(s.pressure, curve), &mut stamps);
                }
            }
        }
        e.session.push(&stamps);
        if matches!(ev, PenEvent::Up(_)) && e.walk.take().is_some() {
            // The slide gets the pixels when the pad is put away, not now.
            e.session.end();
        }
        true
    }

    /// Draw this frame's stamps (after the pen and mouse were handed
    /// out). An airbrush held still keeps spraying; a lasso closed over
    /// the pad rubs out what it covers, and the brush is back.
    pub(super) fn pad_flush(&mut self, ctx: &egui::Context) {
        let lasso = self.ws.tool.pending_pad_erase.take();
        let Some(e) = self.ws.pad.edit.as_mut() else { return };
        let now = Instant::now();
        let dt = now.saturating_duration_since(e.last_tick).as_secs_f32();
        e.last_tick = now;
        if let Some(walk) = e.walk.as_mut().filter(|w| w.brush() == Brush::Airbrush) {
            let mut stamps = Vec::new();
            walk.hold(dt, &mut stamps);
            e.session.push(&stamps);
            // A pen held still sends nothing: wake for the spray.
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        e.session.flush();
        if let Some(poly) = lasso {
            let px: Vec<[f32; 2]> = poly.iter().map(|&p| e.frame.to_px(p)).collect();
            if let Some((rect, cover)) = pad::cover(&px, e.session.size()) {
                e.session.erase_cover(rect, &cover);
            }
            self.ws.tool.kind = e.brush_tool;
        }
    }

    /// Take back (or redo) the open pad's last stroke.
    pub(super) fn pad_undo(&mut self, redo: bool) {
        if let Some(e) = self.ws.pad.edit.as_mut() {
            e.session.undo(redo);
        }
    }

    /// While a pad is open: Esc puts it away, undo and redo step through
    /// its strokes. Taken out of the frame's keys before anything else
    /// sees them.
    pub(super) fn pad_keys(&mut self, ctx: &egui::Context) {
        if self.ws.pad.edit.is_none() || ctx.wants_keyboard_input() {
            return;
        }
        let shortcut = |b: Option<crate::input::hotkeys_config::Binding>| {
            b.is_some_and(|b| ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(b.to_modifiers(), b.key))))
        };
        // Redo first: Ctrl+Z also matches Ctrl+Shift+Z.
        let redo = shortcut(self.hotkeys_cfg.canvas.redo);
        let undo = !redo && shortcut(self.hotkeys_cfg.canvas.undo);
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if redo || undo {
            self.pad_undo(redo);
        }
        if esc && self.ws.tool.kind == ToolKind::LassoErase {
            // Esc drops the lasso and gives the brush back; the next one
            // puts the pad away.
            self.ws.tool.lasso.clear();
            if let Some(e) = self.ws.pad.edit.as_ref() {
                self.ws.tool.kind = e.brush_tool;
            }
        } else if esc {
            self.close_pad(true);
        }
    }

    /// Give the open pad paper `p` (straight RGBA, alpha its opacity), in
    /// its slide at once. `remember` keeps it for the next new pad.
    fn set_pad_paper(&mut self, p: [u8; 4], remember: bool) {
        let Some(e) = self.ws.pad.edit.as_mut() else { return };
        e.paper = Some(p);
        e.paper_changed = true;
        let (slide, layer, key, hint) = (e.slide, e.layer, e.key, e.shape);
        self.edit_pad_slide(slide, |c| {
            let Some(l) = c.layers.get_mut(layer) else { return };
            let Some(i) = find(l, key, hint) else { return };
            if let Shape::Raster { paper, .. } = &mut l.shapes[i] {
                *paper = Some(p);
            }
            l.rev = l.rev.wrapping_add(1);
        });
        if remember {
            self.config.pad_paper = p;
        }
    }

    /// A line round the open pad, so it is clear where drawing goes, and
    /// for a pad the paper bar: its colour (a few one tap away, or any)
    /// and opacity.
    pub(super) fn pad_chrome(&mut self, ctx: &egui::Context, canvas_rect: egui::Rect) {
        let Some(e) = self.ws.pad.edit.as_ref() else { return };
        let c = self.canvases.active();
        let to_screen = |p: [f32; 2]| egui::pos2(canvas_rect.min.x + c.pan[0] + p[0] * c.zoom, canvas_rect.min.y + c.pan[1] + p[1] * c.zoom);
        let corners: Vec<egui::Pos2> = e.frame.obb.corners().into_iter().map(to_screen).collect();
        // On the canvas's own layer, after it: over the picture, under the
        // toolbar and panels.
        let painter = ctx.layer_painter(egui::LayerId::background()).with_clip_rect(canvas_rect);
        painter.add(egui::Shape::closed_line(corners.clone(), egui::Stroke::new(3.0, egui::Color32::from_black_alpha(140))));
        painter.add(egui::Shape::closed_line(corners.clone(), egui::Stroke::new(1.5, ui::theme::chrome_line())));

        let Some(paper) = e.paper else { return };
        // Where the pad shows (the outline above is mirrored with the
        // rest of the canvas in a flipped view).
        let corners: Vec<egui::Pos2> = corners.iter().map(|&p| self.ws.view_flip.point(canvas_rect, p)).collect();
        // Just above the pad's top-left corner, or inside it when the
        // toolbar is in the way; always on screen.
        let top_left = corners.iter().fold(egui::pos2(f32::MAX, f32::MAX), |a, p| egui::pos2(a.x.min(p.x), a.y.min(p.y)));
        let above = egui::pos2(top_left.x, top_left.y - 44.0);
        let mut at = if above.y >= canvas_rect.min.y + 56.0 { above } else { top_left + egui::vec2(8.0, 8.0) };
        // As wide as it was last frame (the grain's sliders come and go).
        let bar_id = egui::Id::new("osn_pad_paper");
        let bar_w = ctx.memory(|m| m.area_rect(bar_id)).map_or(400.0, |r| r.width());
        at.x = at.x.clamp(canvas_rect.min.x + 8.0, (canvas_rect.max.x - bar_w - 8.0).max(canvas_rect.min.x + 8.0));
        at.y = at.y.clamp(canvas_rect.min.y + 8.0, (canvas_rect.max.y - 48.0).max(canvas_rect.min.y + 8.0));
        let mut picked: Option<[u8; 4]> = None;
        // This pad's grain; switched on, it gets the last one picked.
        let mut grain_on = e.grain.is_some();
        let mut grain = e.grain.unwrap_or(self.config.pad_grain);
        let mut grain_changed = false;
        egui::Area::new(bar_id)
            .order(egui::Order::Middle)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame {
                    inner_margin: egui::Margin::symmetric(10.0, 6.0),
                    outer_margin: egui::Margin::ZERO,
                    rounding: egui::Rounding::same(10.0),
                    shadow: ui::theme::card_shadow(),
                    fill: ui::theme::GLASS_FILL,
                    stroke: egui::Stroke::NONE,
                }
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Paper").color(ui::theme::TEXT_PRIMARY));
                        for (rgb, name) in PAPERS {
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let on = rgb == [paper[0], paper[1], paper[2]];
                            let p = ui.painter();
                            p.circle_filled(rect.center(), 7.5, egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                            let ring = if on { ui::theme::TEXT_PRIMARY } else { egui::Color32::from_white_alpha(70) };
                            p.circle_stroke(rect.center(), 8.5, egui::Stroke::new(if on { 2.0 } else { 1.0 }, ring));
                            if resp.on_hover_text(name).clicked() {
                                picked = Some([rgb[0], rgb[1], rgb[2], paper[3]]);
                            }
                        }
                        let mut rgb = [paper[0], paper[1], paper[2]];
                        if egui::widgets::color_picker::color_edit_button_srgb(ui, &mut rgb).on_hover_text("Any colour").changed() {
                            picked = Some([rgb[0], rgb[1], rgb[2], paper[3]]);
                        }
                        ui.spacing_mut().slider_width = 110.0;
                        let mut pct = (paper[3] as f32 / 255.0 * 100.0).round();
                        let slider = egui::Slider::new(&mut pct, 0.0..=100.0).suffix("%").integer();
                        if ui.add(slider).on_hover_text("Paper opacity: 0% is no paper, only the ink").changed() {
                            picked = Some([paper[0], paper[1], paper[2], (pct * 2.55).round().clamp(0.0, 255.0) as u8]);
                        }
                        ui::theme::divider(ui, 20.0);
                        ui.label(egui::RichText::new("Grain").color(ui::theme::TEXT_PRIMARY))
                            .on_hover_text("Paper grain on this pad, under the ink");
                        grain_changed |= ui::theme::switch(ui, &mut grain_on).on_hover_text("Paper grain on or off").changed();
                        if grain_on {
                            let textures = crate::canvas::grain::Texture::ALL;
                            grain_changed |= ui::theme::segmented(ui, &mut grain.texture, &textures, false);
                            ui.spacing_mut().slider_width = 80.0;
                            let size = egui::Slider::new(&mut grain.scale, crate::canvas::grain::SCALES)
                                .step_by(0.25)
                                .suffix("×")
                                .fixed_decimals(2);
                            grain_changed |= ui.add(size).on_hover_text("Grain size").changed();
                            let mut pct = (grain.strength * 100.0).round();
                            let strength = egui::Slider::new(&mut pct, 0.0..=100.0).suffix("%").integer();
                            if ui.add(strength).on_hover_text("Grain strength").changed() {
                                grain.strength = pct / 100.0;
                                grain_changed = true;
                            }
                        }
                    });
                });
            });
        if let Some(p) = picked {
            self.set_pad_paper(p, true);
        }
        if grain_changed {
            self.set_pad_grain(grain_on.then_some(grain));
        }
    }

    /// Give the open pad grain `g` (`None`: none), in its slide at once,
    /// and keep it for the next new pad.
    fn set_pad_grain(&mut self, g: Option<crate::canvas::grain::Grain>) {
        let Some(e) = self.ws.pad.edit.as_mut() else { return };
        e.grain = g;
        e.paper_changed = true;
        let (slide, layer, key, hint) = (e.slide, e.layer, e.key, e.shape);
        self.edit_pad_slide(slide, |c| {
            let Some(l) = c.layers.get_mut(layer) else { return };
            let Some(i) = find(l, key, hint) else { return };
            if let Shape::Raster { grain, .. } = &mut l.shapes[i] {
                *grain = g;
            }
            l.rev = l.rev.wrapping_add(1);
        });
        self.config.pad_grain_on = g.is_some();
        if let Some(g) = g {
            self.config.pad_grain = g;
        }
    }
}
