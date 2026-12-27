//! Main overlay: a transparent borderless central panel that paints the
//! current canvas's strokes + shapes via the GPU and accepts pen / mouse
//! input.
//!
//! Render path: `canvas::render::paint_canvas_egui` — direct egui Painter
//! calls, zero CPU rasterisation, zero per-frame texture upload. This is
//! the change that fixed the laggy-pen issue: previously we rasterised
//! into a tiny-skia pixmap and re-uploaded a multi-megabyte texture every
//! frame.

use crate::canvas::canvas::Canvas;
use crate::canvas::CanvasManager;
use crate::canvas::render;
use crate::canvas::shape::{PictureRef, Shape};
use crate::ui::picture_cache::{PictureCache, Source};
use crate::canvas::stroke::{PenSample, Stroke};
use crate::tools::{ActiveTool, ToolKind};
use crate::ui::loupe::LoupeState;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a layer thumbnail was drawn from: `(strokes, shapes, image bytes, rev)`.
type ThumbPrint = (usize, usize, usize, u64);

/// Per-frame state retained across frames. Holds GPU texture handles
/// for image-backed layers (frozen frames) keyed by
/// `(canvas_idx, layer_idx)`; the cached PNG length is a cheap
/// fingerprint that triggers a re-upload when the user re-freezes a
/// new frame into the same layer slot.
#[derive(Default)]
pub struct OverlayCache {
    /// Each texture here also carries when, and in which `show` call, it
    /// was last drawn; see `evict_idle`.
    images: HashMap<(usize, usize), (usize, egui::TextureHandle, Used)>,
    /// Number of `show` calls so far.
    shows: u64,
    /// Per-layer preview thumbnails — keyed by `(canvas, layer)`. The
    /// fingerprint is `(strokes_len, shapes_len, image_png_len,
    /// layer.rev)` and is cheap to recompute every frame; mismatch
    /// triggers a re-render + re-upload. `rev` covers edits that move
    /// or restyle objects without changing how many there are.
    layer_thumbs: HashMap<(usize, usize), (ThumbPrint, egui::TextureHandle)>,
    /// Pixels of pictures, loaded at the size shown: stored ones, ones
    /// kept in the slide, and video posters.
    pictures: PictureCache,
    /// Where the canvas was drawn last frame, to tell which pictures are
    /// on screen before this frame's layout runs.
    last_canvas_rect: Option<egui::Rect>,
    /// The drawing pad open now (`canvas::pad`): the picture whose pixel
    /// bytes start at this address shows this GPU texture instead.
    pad: Option<(usize, egui::TextureId)>,
    /// Pads put away, still shown as they were left.
    stand_ins: Vec<StandIn>,
    /// The slide window's frame is drawing (`enter_child`): nothing is
    /// freed in it, since a texture the overlay made this frame could be
    /// the one let go of, and its pictures stay out of the overlay's
    /// loading count.
    child: bool,
    /// Textures replaced during the slide window's frame, let go of at
    /// the next `begin_frame`.
    retired: Vec<egui::TextureHandle>,
}

/// A drawing pad put away: its GPU texture goes on being shown in its
/// picture's place while the pixels are on their way into the slide, and
/// then until the picture's own copy is loaded. So nothing waits for
/// either, and the picture does not flicker.
struct StandIn {
    tex: egui::TextureId,
    /// The picture's bytes. Held, not just their address: while they are,
    /// no other picture's can come to be there.
    png: Arc<Vec<u8>>,
    /// What the picture is stored as, once the picture store has it.
    stored: Option<PictureRef>,
    /// The slide has the pad's pixels: the picture's own copy takes over
    /// when it is loaded.
    settled: bool,
    loaded: bool,
    /// The `show` call it was last wanted in.
    drawn: u64,
}

impl StandIn {
    fn is_for(&self, bytes: &Arc<Vec<u8>>, picture: Option<&PictureRef>) -> bool {
        Arc::ptr_eq(&self.png, bytes) || (picture.is_some() && picture == self.stored.as_ref())
    }

    /// Not needed any more, or not looked at for two frames: a picture
    /// coming into view loads as any does.
    fn done(&self, shows: u64) -> bool {
        self.settled && (self.loaded || shows.saturating_sub(self.drawn) > 2)
    }
}

/// The texture to draw a still picture with: its own (`PictureCache`), or
/// that of the pad just put away that stands in for it.
#[allow(clippy::too_many_arguments)]
fn still_texture(
    pictures: &mut PictureCache,
    stand_ins: &mut [StandIn],
    shows: u64,
    ctx: &egui::Context,
    png: &Arc<Vec<u8>>,
    picture: Option<&PictureRef>,
    px_size: [u32; 2],
    long: f32,
    visible: bool,
) -> Option<egui::TextureId> {
    let (source, preview, full) = match picture {
        Some(p) => (Source::File(p.clone()), Some(png), 0),
        None => (Source::Inline(png.clone()), None, px_size[0].max(px_size[1])),
    };
    let Some(s) = stand_ins.iter_mut().find(|s| s.is_for(png, picture)) else {
        return pictures.texture(ctx, &source, preview, long, full, visible);
    };
    if visible {
        s.drawn = shows;
    }
    if !s.settled {
        return Some(s.tex);
    }
    let own = pictures.texture_when_loaded(ctx, &source, preview, long, full, visible);
    s.loaded |= own.is_some();
    own.or(Some(s.tex))
}

/// When a texture was last drawn: the `show` call and the time.
#[derive(Clone, Copy)]
struct Used(u64, Instant);

/// A frozen frame of a slide not drawn for this long (and for
/// `KEEP_SHOWS` frames) gives its texture back. Without this, every slide
/// visited kept its full-size pictures on the GPU for the rest of the
/// run — one media-heavy slide alone holds close to 1 GB.
const KEEP_FOR: Duration = Duration::from_secs(60);
/// Frames count too, so hiding the overlay for a while (no frames) does
/// not throw away the active slide's pictures.
const KEEP_SHOWS: u64 = 600;

impl OverlayCache {
    pub fn new() -> Self { Self::default() }

    /// Slides were moved: each texture follows its slide to the number
    /// `map` gives it. None is dropped — dropping mid-frame could free a
    /// texture made this frame, which egui-wgpu does not survive.
    pub fn slides_moved(&mut self, map: impl Fn(usize) -> usize) {
        self.images = std::mem::take(&mut self.images).into_iter().map(|((c, l), v)| ((map(c), l), v)).collect();
        self.layer_thumbs = std::mem::take(&mut self.layer_thumbs).into_iter().map(|((c, l), v)| ((map(c), l), v)).collect();
    }

    /// Drop the textures of frozen frames that have not been drawn for a
    /// while. Runs before anything is drawn in a frame, so a
    /// texture is never made and freed in the same frame (egui-wgpu
    /// aborts on that; see `PictureCache::begin_frame`).
    fn evict_idle(&mut self) {
        self.shows += 1;
        let (shows, now) = (self.shows, Instant::now());
        let keep = |u: &Used| shows.saturating_sub(u.0) <= KEEP_SHOWS || now.saturating_duration_since(u.1) <= KEEP_FOR;
        self.images.retain(|_, (_, _, u)| keep(u));
    }

    /// Pictures that moved from their slide to the media folder keep what
    /// was loaded for them (see `PictureCache::carry`).
    pub fn carry_pictures(&mut self, swaps: &[(Arc<Vec<u8>>, PictureRef)]) {
        for (from, to) in swaps {
            self.pictures.carry(from, to);
            for s in self.stand_ins.iter_mut().filter(|s| Arc::ptr_eq(&s.png, from)) {
                s.stored = Some(to.clone());
            }
        }
    }

    /// The drawing pad open now: the picture whose `png` bytes are at
    /// `key` shows `texture`, live, wherever it is drawn.
    pub fn set_pad(&mut self, pad: Option<(usize, egui::TextureId)>) {
        self.pad = pad;
    }

    /// A pad was put away, its pixels not in the slide yet: go on showing
    /// its texture `tex` for the picture whose bytes are `png`.
    pub fn stand_in(&mut self, tex: egui::TextureId, png: Arc<Vec<u8>>) {
        self.stand_ins.retain(|s| s.tex != tex);
        self.stand_ins.push(StandIn { tex, png, stored: None, settled: false, loaded: false, drawn: self.shows });
    }

    /// The slide has what pad texture `tex` shows, as the picture whose
    /// bytes are `png` now; `None` if no picture came of it.
    pub fn settle_stand_in(&mut self, tex: egui::TextureId, png: Option<Arc<Vec<u8>>>) {
        let Some(s) = self.stand_ins.iter_mut().find(|s| s.tex == tex) else { return };
        s.settled = true;
        s.loaded = png.is_none();
        s.drawn = self.shows;
        if let Some(png) = png.filter(|p| !Arc::ptr_eq(p, &s.png)) {
            s.png = png;
            s.stored = None;
        }
    }

    /// Pad textures nothing shows any more, to be freed now: before
    /// anything is drawn in a frame, and not in a second window's.
    pub fn take_stand_ins_done(&mut self) -> Vec<egui::TextureId> {
        let shows = self.shows;
        let done = self.stand_ins.iter().filter(|s| s.done(shows)).map(|s| s.tex).collect();
        self.stand_ins.retain(|s| !s.done(shows));
        done
    }

    /// Pictures are still loading at their on-screen size.
    pub fn pictures_busy(&self) -> bool {
        self.pictures.busy()
    }

    /// Of the pictures on screen last frame, how many have something to
    /// show, and how many there are.
    pub fn pictures_shown(&self) -> (usize, usize) {
        self.pictures.shown()
    }

    /// For the perf log: picture cache state, and the per-slide textures
    /// kept for frozen frames.
    pub fn stats(&self) -> String {
        let plate_mb: usize = self.images.values().map(|(_, t, _)| t.byte_size()).sum::<usize>() >> 20;
        format!("{} | plates {} tex {plate_mb} MB", self.pictures.stats(), self.images.len())
    }

    /// Where the canvas was drawn last frame (the whole screen before the
    /// first frame).
    pub fn canvas_rect(&self, ctx: &egui::Context) -> egui::Rect {
        self.last_canvas_rect.unwrap_or_else(|| ctx.screen_rect())
    }

    /// The canvas has been drawn: `canvas_rect` is where it is, not a
    /// guess, and the bars round it have their places.
    pub fn has_canvas_rect(&self) -> bool {
        self.last_canvas_rect.is_some()
    }

    /// Ensure a thumbnail texture exists for the given layer. Returns
    /// `None` for empty layers (no strokes / shapes / image) so the
    /// hover popup can render a placeholder instead. Fingerprint =
    /// (strokes_len, shapes_len, image_png_len) — cheap to compute
    /// each frame and re-renders only when the layer actually changed.
    pub fn ensure_layer_thumb(
        &mut self,
        ctx: &egui::Context,
        canvas_idx: usize,
        layer_idx: usize,
        layer: &crate::canvas::canvas::Layer,
    ) -> Option<egui::TextureId> {
        let fp = (
            layer.strokes.len(),
            layer.shapes.len(),
            layer.image.as_ref().map(|i| i.png.len()).unwrap_or(0),
            layer.rev,
        );
        let key = (canvas_idx, layer_idx);
        let cached_ok = match self.layer_thumbs.get(&key) {
            Some((cached_fp, _)) => *cached_fp == fp,
            None => false,
        };
        if cached_ok {
            return Some(self.layer_thumbs[&key].1.id());
        }
        // 240×180 = 4:3, big enough to read, small enough to render
        // in <5 ms on the UI thread.
        let img = crate::canvas::render::render_layer_thumbnail(layer, 240, 180)?;
        let (w, h) = (img.width() as usize, img.height() as usize);
        let pixels: Vec<egui::Color32> = img
            .into_raw()
            .chunks_exact(4)
            .map(|c| egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]))
            .collect();
        let tex = ctx.load_texture(
            format!("osn_layer_thumb_{canvas_idx}_{layer_idx}"),
            egui::ColorImage { size: [w, h], pixels },
            egui::TextureOptions::LINEAR,
        );
        let id = tex.id();
        if let Some((_, old)) = self.layer_thumbs.insert(key, (fp, tex)) {
            if self.child {
                self.retired.push(old);
            }
        }
        Some(id)
    }

    /// Once a frame, before any texture is asked for: let go of what has
    /// not been drawn lately, take in finished picture loads. Eviction
    /// comes first so nothing made this frame is freed in it (see
    /// `PictureCache::begin_frame`). `show` runs it; with the overlay
    /// hidden, the slide window does.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        if self.child {
            return;
        }
        self.retired.clear();
        self.evict_idle();
        self.pictures.begin_frame(ctx);
    }

    /// The slide window's frame starts: `rect` is where its canvas was
    /// last frame (and becomes `canvas_rect` until `leave_child`).
    pub fn enter_child(&mut self, rect: &mut Option<egui::Rect>) {
        self.child = true;
        std::mem::swap(&mut self.last_canvas_rect, rect);
    }

    /// The slide window's frame is over: `rect` takes back where its
    /// canvas was drawn, the overlay's comes back.
    pub fn leave_child(&mut self, rect: &mut Option<egui::Rect>) {
        std::mem::swap(&mut self.last_canvas_rect, rect);
        self.child = false;
    }

    /// The textures slide `canvas_idx` paints with, shown in `view` (its
    /// rect on screen) under `pan` and `zoom`: each layer's frozen frame,
    /// and each shape's picture or video frame (`[layer][shape]`, `None`
    /// for shapes without one). Stored pictures load at about the size
    /// they show at, and only when on screen.
    ///
    /// Only makes textures, never frees one, so a second window may call
    /// it in the same frame as the overlay; eviction is `begin_frame`'s,
    /// once a frame. `overlay` is false for that second window, whose
    /// pictures stay out of the overlay's loading progress.
    #[allow(clippy::too_many_arguments)]
    pub fn slide_textures(
        &mut self,
        ctx: &egui::Context,
        canvas_idx: usize,
        canvas: &Canvas,
        view: egui::Rect,
        pan: [f32; 2],
        zoom: f32,
        media: &crate::media::MediaHub,
        overlay: bool,
    ) -> (Vec<Option<egui::TextureId>>, Vec<Vec<Option<egui::TextureId>>>) {
        let layer_images = canvas
            .layers
            .iter()
            .enumerate()
            .map(|(li, layer)| layer.image.as_ref().and_then(|img| self.ensure_texture(ctx, canvas_idx, li, img)))
            .collect();
        // On-screen footprint of a shape, for stored pictures: how big
        // to load it, and whether to load it at all.
        let ppp = ctx.pixels_per_point();
        let near = view.expand(view.width().max(view.height()) * 0.25);
        let footprint = |shape: &Shape| {
            let obb = shape.obb();
            let mut r = egui::Rect::NOTHING;
            for p in obb.corners() {
                r.extend_with(egui::pos2(view.min.x + pan[0] + p[0] * zoom, view.min.y + pan[1] + p[1] * zoom));
            }
            let long = obb.half[0].max(obb.half[1]) * 2.0 * zoom * ppp;
            (long, r.intersects(near))
        };
        let (pad, shows) = (self.pad, self.shows);
        let (pictures, stand_ins) = (&mut self.pictures, &mut self.stand_ins);
        pictures.count_shown(overlay);
        let shapes = canvas
            .layers
            .iter()
            .map(|layer| {
                layer
                    .shapes
                    .iter()
                    .map(|shape| match shape {
                        Shape::Raster { png, media: m, picture, px_size, .. } => {
                            // The pad being drawn on shows its live pixels.
                            if let Some((key, tex)) = pad {
                                if std::sync::Arc::as_ptr(png) as usize == key {
                                    return Some(tex);
                                }
                            }
                            // A video's live frame, else its poster.
                            if let Some(tex) = m.as_ref().and_then(|m| media.texture(m.id)) {
                                return Some(tex);
                            }
                            let (long, on_screen) = footprint(shape);
                            let visible = on_screen && layer.visible;
                            still_texture(pictures, stand_ins, shows, ctx, png, picture.as_deref(), *px_size, long, visible)
                        }
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        pictures.count_shown(true);
        (layer_images, shapes)
    }

    /// The textures pins paint their pictures and videos with
    /// (`[pin][member]`, `None` for members without one). A pin's screen
    /// point `q` shows at `origin + q · zoom` in `view`: the overlay draws
    /// pins as placed (`origin` its canvas's top-left, `zoom` 1), the
    /// slide window under its own pan and zoom. Like `slide_textures`, only
    /// makes textures; `overlay` says whether they count towards the
    /// overlay's loading progress.
    #[allow(clippy::too_many_arguments)]
    pub fn pin_textures(
        &mut self,
        ctx: &egui::Context,
        pinned: &[crate::canvas::pins::Pinned],
        view: egui::Rect,
        origin: egui::Pos2,
        zoom: f32,
        media: &crate::media::MediaHub,
        overlay: bool,
    ) -> Vec<Vec<Option<egui::TextureId>>> {
        use crate::canvas::hit::ObjRef;
        let ppp = ctx.pixels_per_point();
        let near = view.expand(view.width().max(view.height()) * 0.25);
        let (pad, shows) = (self.pad, self.shows);
        let (pictures, stand_ins) = (&mut self.pictures, &mut self.stand_ins);
        pictures.count_shown(overlay);
        let textures = pinned
            .iter()
            .map(|p| {
                p.members
                    .iter()
                    .map(|m| {
                        let ObjRef::Shape(si) = m.obj else { return None };
                        let layer = p.canvas.layers.get(m.layer)?;
                        let shape = layer.shapes.get(si)?;
                        let Shape::Raster { png, media: md, picture, px_size, .. } = shape else { return None };
                        if let Some((key, tex)) = pad {
                            if std::sync::Arc::as_ptr(png) as usize == key {
                                return Some(tex);
                            }
                        }
                        if let Some(tex) = md.as_ref().and_then(|md| media.texture(md.id)) {
                            return Some(tex);
                        }
                        let o = p.shape_obb(shape);
                        let [x0, y0, x1, y1] = o.aabb();
                        let r = egui::Rect::from_min_max(origin + egui::vec2(x0, y0) * zoom, origin + egui::vec2(x1, y1) * zoom);
                        let long = o.half[0].max(o.half[1]) * 2.0 * zoom * ppp;
                        still_texture(pictures, stand_ins, shows, ctx, png, picture.as_deref(), *px_size, long, r.intersects(near))
                    })
                    .collect()
            })
            .collect();
        pictures.count_shown(true);
        textures
    }

    /// Ensure a texture exists for the given layer's image. Uploads
    /// (or re-uploads on size mismatch) when needed. Returns a
    /// `TextureId` suitable for `Painter::image`.
    fn ensure_texture(
        &mut self,
        ctx: &egui::Context,
        canvas_idx: usize,
        layer_idx: usize,
        image: &crate::canvas::canvas::LayerImage,
    ) -> Option<egui::TextureId> {
        let key = (canvas_idx, layer_idx);
        let needs_upload = match self.images.get(&key) {
            Some((cached_len, _, _)) => *cached_len != image.png.len(),
            None => true,
        };
        let used = Used(self.shows, Instant::now());
        if needs_upload {
            let decoded = match image::load_from_memory(&image.png) {
                Ok(d) => d.to_rgba8(),
                Err(e) => {
                    log::warn!("decode layer image failed: {e}");
                    return None;
                }
            };
            let (w, h) = (decoded.width() as usize, decoded.height() as usize);
            let pixels: Vec<egui::Color32> = decoded
                .into_raw()
                .chunks_exact(4)
                .map(|c| egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]))
                .collect();
            let color_image = egui::ColorImage { size: [w, h], pixels };
            let handle = ctx.load_texture(
                format!("osn_layer_image_{canvas_idx}_{layer_idx}"),
                color_image,
                egui::TextureOptions::LINEAR,
            );
            if let Some((_, old, _)) = self.images.insert(key, (image.png.len(), handle, used)) {
                if self.child {
                    self.retired.push(old);
                }
            }
        }
        self.images.get_mut(&key).map(|(_, h, u)| {
            *u = used;
            h.id()
        })
    }
}

/// How the overlay should mark pins (see `canvas::pins`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PinMarks<'a> {
    /// The picked pins: each shows its frame; their handles show on the
    /// frame round them all (`pins::picked_frame`) while `handles`.
    pub selected: &'a [u64],
    pub handles: bool,
    /// Outline every pin and badge it, so pins can be told apart from
    /// the slide's own objects (Select tool, chrome on screen).
    pub outlines: bool,
}

/// Render the central canvas area. Returns the rect we drew into so callers
/// (mouse-fallback logic, scroll handling) can convert cursor coords.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    cache: &mut OverlayCache,
    manager: &CanvasManager,
    tool: &ActiveTool,
    position_passes: usize,
    chrome_visible: bool,
    loupe: Option<&LoupeState>,
    // In-progress Shift+Space layer gesture — `(layer index, scale,
    // canvas-local offset)`. Forwarded straight to the renderer so the
    // dragged / zoomed layer previews at its new position and size
    // before the transform is committed.
    layer_xform: Option<(usize, f32, [f32; 2])>,
    // Whether to draw the Select tool's frame and handles. False while
    // a screenshot / capture / recording is grabbing the screen, so the
    // handles never end up in the picture.
    show_selection: bool,
    // Live frames for videos and GIFs; their poster frame stands in
    // until a player has one.
    media: &crate::media::MediaHub,
    // Media types to highlight; the rest of the slide fades back.
    media_filter: &crate::ui::media_filter::MediaFilter,
    pin_marks: PinMarks<'_>,
    // The arrange bar's "dim the rest": while the Select tool has
    // objects selected, everything else fades back.
    dim_unselected: bool,
    // The view shown mirrored (`ui::view_flip`). The app mirrors what is
    // painted here at the end of the frame; this side keeps the GPU ink
    // and what follows the pointer in step with it.
    flip: crate::ui::view_flip::ViewFlip,
) -> egui::Rect {
    // Select-tool gesture in flight: the selected objects preview under
    // its transform until pen-up commits it.
    let sel_preview = if tool.kind == ToolKind::Select {
        let canvas = manager.active();
        tool.select
            .preview_affine(canvas.zoom)
            .map(|m| (canvas.active_layer, &tool.select.sel, m))
    } else {
        None
    };
    // Arrows attached to what is moving go along as they will land; so does
    // the one arrow whose end or bend is being dragged.
    let rerouted = match (sel_preview, layer_xform) {
        (Some((l, sel, m)), _) => manager.active().rerouted(|li, obj| (li == l && sel.contains(obj)).then_some(m)),
        (None, Some((l, a, b))) => {
            let m = crate::canvas::affine::Affine { a, b: 0.0, c: 0.0, d: a, tx: b[0], ty: b[1] };
            manager.active().rerouted(|li, _| (li == l).then_some(m))
        }
        (None, None) if tool.kind == ToolKind::Select => tool.select.arrow_preview(manager.active()).into_iter().collect(),
        (None, None) => Vec::new(),
    };
    // Pre-build per-layer image-texture IDs for the active canvas
    // before opening the panel so the borrow on `cache` is released
    // before the renderer runs. Scope the temporary so the `active`
    // borrow of `manager` ends before the closure below re-borrows.
    let canvas_idx = manager.active_index();
    cache.begin_frame(ctx);
    let (layer_image_textures, shape_textures) = {
        let active = manager.active();
        let view = cache.last_canvas_rect.unwrap_or_else(|| ctx.screen_rect());
        let overlay = !cache.child;
        cache.slide_textures(ctx, canvas_idx, active, view, active.pan, active.zoom, media, overlay)
    };
    // Pins draw over the slide; their pictures and videos are looked up
    // like the active slide's, by their own slide's index.
    let pinned = manager.pinned();
    let pin_textures = {
        let view = cache.last_canvas_rect.unwrap_or_else(|| ctx.screen_rect());
        let overlay = !cache.child;
        cache.pin_textures(ctx, &pinned, view, view.min, 1.0, media, overlay)
    };
    let mut canvas_rect = egui::Rect::NOTHING;
    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show(ctx, |ui| {
            // Allocate the full panel area so we get a stable rect.
            let avail = ui.available_size();
            let (rect, _) = ui.allocate_exact_size(avail, egui::Sense::hover());
            canvas_rect = rect;
            cache.last_canvas_rect = Some(rect);
            // GPU ink mirrors itself; the rest is mirrored afterwards.
            if flip.any() {
                crate::canvas::ink_gpu::set_view_flip(Some(([flip.x, flip.y], [rect.center().x, rect.center().y])));
            }
            // What follows the real pointer (the size ring, the spotlight)
            // goes on a layer of its own, just above the canvas, which a
            // flipped view leaves alone.
            let pointer_painter = ctx
                .layer_painter(egui::LayerId::new(egui::Order::PanelResizeLine, egui::Id::new("osn_pointer")))
                .with_clip_rect(rect);

            // Empty-canvas hint — appears only when the canvas has no
            // strokes / no shapes. Disappears the moment the user starts
            // drawing. Subtle so it doesn't compete with their work.
            let active = manager.active();
            let any_content = active
                .layers
                .iter()
                .any(|l| !l.strokes.is_empty() || !l.shapes.is_empty());
            // Nor on a slide still opening, which only looks empty, nor in
            // a slide or pins window: it is about the main window's keys.
            if !any_content && chrome_visible && manager.opening().is_none() && !flip.any() && !manager.in_view() {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    // Words, not ←/→: the default font has no arrows.
                    "Start drawing — Left / Right to switch slides · hover the keyboard button for every shortcut",
                    egui::FontId::proportional(14.0),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 80),
                );
            }

            // Paint canvas content directly via egui Painter (GPU triangles).
            // Origin = top-left of the canvas rect; canvas's own pan/zoom is
            // applied inside `paint_canvas_egui`.
            // A label whose text is being edited shows the new text in
            // its place: left out of the slide, painted as a preview.
            let edited = tool.in_progress_text.as_ref().and_then(|t| t.edited_label(manager.active()));
            let hidden = edited.as_ref().map(|(li, i, _)| (*li, *i));
            let preview_shape = tool.preview_shape().or(edited.map(|(_, _, s)| s));

            // Pen prediction: build a "look-ahead" extension of the live
            // stroke so the visible ink reaches slightly *past* the most
            // recent pen sample. This compensates for the one-frame display
            // delay and is what makes Sticky Notes / OneNote feel zero-lag.
            //
            // We clone the in-progress stroke (cheap — a few hundred
            // samples) and append 1-2 extrapolated points based on the
            // recent velocity. The original stroke (in `tool.in_progress`)
            // is untouched, so committed samples remain pure user input.
            let predicted = tool.in_progress_stroke.as_ref().map(predict_ahead);
            let preview_stroke_ref = predicted.as_ref();

            // On the pins board the pins go under its ink, whatever layer
            // that is on: ink is drawn over them there.
            let on_board = manager.on_board();
            let paint_pins = |painter: &egui::Painter| {
                for (p, textures) in pinned.iter().zip(&pin_textures) {
                    render::paint_pinned(painter, rect.min, p.canvas, p.members, p.pin.rigid(p.anchor()), p.pin.scale, position_passes, textures);
                }
            };
            if on_board {
                paint_pins(ui.painter());
            }

            render::paint_canvas_egui(
                ui.painter(),
                rect.min,
                manager.active(),
                preview_shape.as_ref(),
                preview_stroke_ref,
                position_passes,
                &tool.laser_strokes,
                &layer_image_textures,
                &shape_textures,
                None,
                layer_xform,
                sel_preview,
                hidden,
                &rerouted,
            );

            // Pins, over the slide and in the order they were last
            // touched — on the pins board, under its ink (see above).
            if !on_board {
                paint_pins(ui.painter());
            }

            // Live preview of the in-progress text edit. Painted via
            // egui after canvas content so it always sits on top, and
            // because the screenshot path can't render glyphs yet the
            // user only sees their typing here, not in saved PNGs.
            if let Some(text_edit) = tool.in_progress_text.as_ref() {
                let canvas = manager.active();
                let zoom = canvas.zoom;
                let pan_x = rect.min.x + canvas.pan[0];
                let pan_y = rect.min.y + canvas.pan[1];
                let to_screen = |p: [f32; 2]| {
                    egui::pos2(pan_x + p[0] * zoom, pan_y + p[1] * zoom)
                };
                let size = (text_edit.font_size * zoom).max(2.0);
                let line_h = size * 1.25;
                let color = egui::Color32::from_rgba_unmultiplied(
                    text_edit.color[0], text_edit.color[1], text_edit.color[2], text_edit.color[3],
                );
                let font_id = egui::FontId::new(size, egui::FontFamily::Name("handwritten".into()));

                let top_left = to_screen(text_edit.pos);
                let lines: Vec<&str> = text_edit.buffer.split('\n').collect();

                // Translucent caret guide background so the user
                // sees exactly where typing will land before they
                // start.
                let guide_alpha = 32;
                let guide_color = egui::Color32::from_rgba_unmultiplied(
                    text_edit.color[0], text_edit.color[1], text_edit.color[2], guide_alpha,
                );
                let guide_w = ((lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32)
                    * size * 0.55)
                    .max(size * 0.6);
                let guide_h = line_h * lines.len().max(1) as f32;
                // An edited label is painted with the slide (`edited`), in
                // its own box and turn; only its caret is drawn here.
                let angle = text_edit.editing.as_ref().map_or(0.0, |e| e.rotation);
                let new_label = text_edit.editing.is_none();
                if new_label && tool.text_box {
                    // The box the label will have, already.
                    let widest = lines
                        .iter()
                        .map(|l| ui.painter().layout_no_wrap(l.to_string(), font_id.clone(), color).size().x)
                        .fold(size * 0.6, f32::max);
                    let fill = crate::canvas::shape::auto_text_box(text_edit.color);
                    let fill = egui::Color32::from_rgba_unmultiplied(fill[0], fill[1], fill[2], fill[3]);
                    crate::canvas::render::paint_text_box(ui.painter(), top_left, [widest, guide_h], size, 0.0, fill);
                } else if new_label {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(top_left, egui::vec2(guide_w, guide_h)),
                        egui::Rounding::same(2.0),
                        guide_color,
                    );
                }

                // Paint the typed lines.
                if new_label {
                    for (i, line) in lines.iter().enumerate() {
                        let lp = egui::pos2(top_left.x, top_left.y + i as f32 * line_h);
                        ui.painter().text(lp, egui::Align2::LEFT_TOP, *line, font_id.clone(), color);
                    }
                }

                // A point in the label's own turned frame, from its
                // top-left corner, on screen; and how far along a line
                // some of its text reaches, as the slide paints it.
                let (s, c) = angle.sin_cos();
                let at = |dx: f32, dy: f32| egui::pos2(top_left.x + c * dx - s * dy, top_left.y + s * dx + c * dy);
                let family = egui::FontFamily::Name("handwritten".into());
                let reach = |text: &str| render::text_line_width(ui.painter(), text, size, &family);

                // The selected text, line by line, under a see-through
                // highlight.
                let highlight = egui::Color32::from_rgba_unmultiplied(90, 150, 255, 80);
                for (row, before, picked) in text_edit.selected_rows() {
                    let x0 = reach(before);
                    // A selected line break shows as a sliver.
                    let x1 = if picked.is_empty() { x0 + size * 0.3 } else { x0 + reach(picked) };
                    let y = row as f32 * line_h;
                    let quad = vec![at(x0, y), at(x1, y), at(x1, y + line_h), at(x0, y + line_h)];
                    ui.painter().add(egui::Shape::convex_polygon(quad, highlight, egui::Stroke::NONE));
                }

                // Blinking caret where it is in the text. Use a
                // 500-ms duty cycle reading the system clock so the
                // blink doesn't rely on per-frame state.
                let visible = {
                    use std::time::Instant;
                    use std::sync::OnceLock;
                    static BOOT: OnceLock<Instant> = OnceLock::new();
                    let boot = *BOOT.get_or_init(Instant::now);
                    let ms = boot.elapsed().as_millis();
                    (ms / 500) % 2 == 0
                };
                if visible {
                    let (row, before) = text_edit.caret_row();
                    let x = reach(before);
                    let y = row as f32 * line_h;
                    ui.painter().line_segment([at(x, y), at(x, y + size)], egui::Stroke::new(1.6, color));
                }
            }

            // Spotlight tool — dim every region of the overlay except
            // a circular area around the pointer. egui has no
            // "subtract" compositing; we build a ring mesh whose
            // inner edge sits at the spotlight radius and whose
            // outer edge extends far beyond the canvas. Clipped to
            // the canvas rect so the overflow does not bleed onto
            // other panels.
            if matches!(tool.kind, ToolKind::Spotlight) && chrome_visible {
                let dim = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 170);
                let cursor = ctx.input(|i| i.pointer.hover_pos()).unwrap_or(rect.center());
                let r_in = tool.spotlight_size.max(20.0);
                // Outer radius covers the whole canvas no matter
                // where the cursor sits inside it.
                let r_out = (rect.width().abs() + rect.height().abs()) * 2.0;
                const N: usize = 64;
                let mut mesh = egui::Mesh::default();
                for i in 0..=N {
                    let theta = (i as f32 / N as f32) * std::f32::consts::TAU;
                    let (s, c) = theta.sin_cos();
                    let inner = egui::pos2(cursor.x + r_in * c, cursor.y + r_in * s);
                    let outer = egui::pos2(cursor.x + r_out * c, cursor.y + r_out * s);
                    mesh.colored_vertex(inner, dim);
                    mesh.colored_vertex(outer, dim);
                }
                for i in 0..N {
                    let base = (i * 2) as u32;
                    let next = ((i + 1) * 2) as u32;
                    mesh.add_triangle(base, base + 1, next);
                    mesh.add_triangle(base + 1, next + 1, next);
                }
                pointer_painter.add(egui::Shape::mesh(mesh));
                // No repaint request needed to track the pointer: every
                // pointer move is an input event, which repaints at once.
            }

            // Lasso preview — dashed grey loop tracking the user's
            // in-progress path. We paint in screen-space, so we map each
            // canvas-local point through the active canvas's pan/zoom.
            // The first point is also appended at the end so the loop
            // reads as closed — gives the user a clear "what you'll cut"
            // preview. Between the clicks of a polygon the next edge
            // follows the pointer and the corners are dotted; when a
            // click would close the shape, the corner it would close on
            // is ringed and the loop shows the finished shape. The app
            // keeps frames coming for the marching dashes while a path
            // is open.
            if matches!(tool.kind, ToolKind::LassoErase | ToolKind::LassoSelect) {
                let lasso = &tool.lasso;
                if !lasso.points().is_empty() {
                    let canvas = manager.active();
                    let zoom = canvas.zoom;
                    let ox = rect.min.x + canvas.pan[0];
                    let oy = rect.min.y + canvas.pan[1];
                    let to_screen = |p: [f32; 2]| egui::pos2(ox + p[0] * zoom, oy + p[1] * zoom);
                    let mut pts: Vec<egui::Pos2> = lasso.points().iter().map(|p| to_screen(*p)).collect();
                    let mut ring = None;
                    if lasso.is_polygon() && !lasso.pressing() {
                        // Where the pointer is on the slide, a flipped
                        // view mirrored back.
                        if let Some(h) = ctx.input(|i| i.pointer.hover_pos()).map(|h| flip.point(rect, h)) {
                            ring = lasso.closes_at([(h.x - ox) / zoom, (h.y - oy) / zoom], zoom);
                            if ring.is_none() {
                                pts.push(h);
                            }
                        }
                    }
                    let light = egui::Color32::from_rgba_unmultiplied(220, 222, 230, 220);
                    let under = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 150);
                    let painter = ui.painter();
                    if pts.len() >= 2 {
                        // Close the loop visually.
                        pts.push(pts[0]);
                        render::paint_dashed_polyline(painter, &pts, egui::Stroke::new(1.5, light), zoom);
                    }
                    for c in lasso.corners() {
                        let c = to_screen(c);
                        painter.circle_filled(c, 3.5, under);
                        painter.circle_filled(c, 2.5, light);
                    }
                    if let Some(c) = ring {
                        let c = to_screen(c);
                        painter.circle_stroke(c, 7.0, egui::Stroke::new(3.0, under));
                        painter.circle_stroke(c, 7.0, egui::Stroke::new(1.5, light));
                    }
                }
            }

            // Media filter — under the selection chrome, so a selection
            // made with "Select these" still shows its frame on top. Kept
            // out of screenshots and recordings like the chrome is. Its
            // highlights follow objects a gesture is moving, as they show.
            // "Dim the rest": with objects selected, everything else fades
            // the same way, the selection's fade taking the filter's place
            // (its outlines and labels still show).
            let moving = crate::ui::media_filter::InFlight { sel: sel_preview, layer: layer_xform };
            let dim_rest = dim_unselected && show_selection && tool.kind == ToolKind::Select && !tool.select.sel.is_empty();
            if dim_rest {
                let canvas = manager.active();
                let holes = crate::ui::media_filter::selection_holes(rect, canvas, canvas.active_layer, &tool.select.sel, moving);
                crate::ui::media_filter::fade(&ui.painter_at(rect), rect, &holes);
            }
            if media_filter.any() && chrome_visible && show_selection {
                crate::ui::media_filter::paint(&ui.painter_at(rect), rect, manager.active(), media_filter, moving, !dim_rest);
            }

            // Select tool — frame, resize handles, rotate knob and the
            // rubber-band box. Drawn in screen space at a fixed size so
            // the handles stay the same size to grab at any zoom.
            if matches!(tool.kind, ToolKind::Select) && show_selection {
                let canvas = manager.active();
                let origin = rect.min + egui::vec2(canvas.pan[0], canvas.pan[1]);
                paint_select_chrome(ui.painter(), origin, canvas.zoom, &tool.select.chrome(canvas));
            }

            // Arrow tool — what the arrow's ends are on, or where one begun
            // here would start.
            if tool.kind == ToolKind::Arrow && show_selection && manager.active_editable() {
                let canvas = manager.active();
                let origin = rect.min + egui::vec2(canvas.pan[0], canvas.pan[1]);
                let zoom = canvas.zoom.max(1e-3);
                let hovered = ctx.input(|i| i.pointer.hover_pos()).filter(|h| {
                    rect.contains(*h) && ctx.layer_id_at(*h).is_none_or(|l| l.order == egui::Order::Background)
                });
                let p = hovered.map(|h| flip.point(rect, h) - origin).map(|v| [v.x / zoom, v.y / zoom]);
                for hold in tool.arrow_marks(p, canvas) {
                    paint_arrow_target(ui.painter(), origin, canvas.zoom, &hold);
                }
            }

            // Pins: a faint outline and a badge on each, so they read as
            // something apart from the slide; frame and handles on the
            // selected one.
            if (pin_marks.outlines || !pin_marks.selected.is_empty()) && show_selection {
                let painter = ui.painter().clone();
                paint_pin_marks(ui, &painter, rect.min, &pinned, pin_marks);
            }

            // Magnifier loupe — captured desktop image painted into
            // a square around the cursor, with the canvas content
            // re-rendered on top at the matching magnification so
            // the user sees both the desktop and their own ink in
            // the zoomed view. The captured texture (worker thread)
            // and the magnified canvas paint are kept in sync by
            // sharing the same pan/zoom override path.
            if let Some(loupe) = loupe {
                // In a flipped view the loupe is mirrored with the canvas,
                // so it is drawn where that puts it under the pointer.
                let cursor = ctx.input(|i| i.pointer.hover_pos()).map(|c| flip.point(rect, c));
                if let Some(c) = cursor {
                    let ppp = ctx.pixels_per_point();
                    let r = loupe.radius_px;
                    let dest = egui::Rect::from_min_max(
                        egui::pos2(c.x - r, c.y - r),
                        egui::pos2(c.x + r, c.y + r),
                    )
                    .intersect(rect);
                    if dest.width() > 0.0 && dest.height() > 0.0 {
                        let clipped = ui.painter_at(dest);
                        crate::ui::loupe::paint(&clipped, rect, loupe, c, ppp);
                        let zoom_m = loupe.zoom.max(1.0);
                        let active = manager.active();
                        let new_zoom = active.zoom * zoom_m;
                        // Cursor logical pos in canvas-viewport-local
                        // coords (i.e. relative to `rect.min`).
                        let rel_x = c.x - rect.min.x;
                        let rel_y = c.y - rect.min.y;
                        // Solve for new pan so that the canvas pixel
                        // currently under the cursor stays under the
                        // cursor after magnification.
                        let pan_x_new = rel_x * (1.0 - zoom_m) + active.pan[0] * zoom_m;
                        let pan_y_new = rel_y * (1.0 - zoom_m) + active.pan[1] * zoom_m;
                        render::paint_canvas_egui(
                            &clipped,
                            rect.min,
                            active,
                            None,
                            None,
                            position_passes,
                            &[],
                            &layer_image_textures,
                            &shape_textures,
                            Some(([pan_x_new, pan_y_new], new_zoom)),
                            layer_xform,
                            sel_preview,
                            None,
                            &rerouted,
                        );
                    }
                    ctx.request_repaint();
                }
            }

            // Cursor preview ring — shows the current pen size + colour at
            // the pointer position. Drawn only when the pointer is inside
            // the canvas, the user is *not* mid-stroke (so we don't double
            // up with the in-progress ink), and the active tool is one
            // where size/colour preview makes sense (pen / eraser /
            // freehand-arrow). For shape tools, a ring would be misleading.
            let pointer = ctx.input(|i| i.pointer.hover_pos());
            // On a slide that takes no edits only the laser draws.
            let preview_relevant = match tool.kind {
                ToolKind::Laser => true,
                ToolKind::Pen | ToolKind::Eraser | ToolKind::FreehandArrow => manager.active_editable(),
                _ => false,
            };
            // Ring paints regardless of `chrome_visible` so the
            // pointer indicator the user sees is identical whether
            // the UI is Tab-hidden or a recording is in flight —
            // matches the visible-UI experience.
            if preview_relevant && tool.in_progress_stroke.is_none() {
                if let Some(p) = pointer {
                    if rect.contains(p) {
                        let color = if tool.kind == ToolKind::Eraser {
                            // Eraser ring is grey-ish so it reads as "remove".
                            egui::Color32::from_rgb(220, 222, 230)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(
                                tool.color[0], tool.color[1], tool.color[2], 220,
                            )
                        };
                        // The pen and eraser work at their size on
                        // screen, so their ring keeps its size at any zoom.
                        let r = tool.cursor_radius(manager.active().zoom);
                        pointer_painter.circle_stroke(p, r, egui::Stroke::new(1.2, color));
                    }
                }
            }
            crate::canvas::ink_gpu::set_view_flip(None);
        });
    canvas_rect
}

/// Pins: a faint outline and a badge on each, so they read as something
/// apart from the slide; frame and handles on the selected one. A pin's
/// screen point `q` shows at `origin + q`.
pub fn paint_pin_marks(ui: &egui::Ui, painter: &egui::Painter, origin: egui::Pos2, pinned: &[crate::canvas::pins::Pinned], marks: PinMarks<'_>) {
    let at = |q: [f32; 2]| origin + egui::vec2(q[0], q[1]);
    let line = crate::ui::theme::chrome_line();
    let under = crate::ui::theme::CHROME_UNDER;
    let ink = egui::Color32::from_gray(30);
    for p in pinned {
        let frame = p.frame();
        let corners: Vec<egui::Pos2> = frame.corners().iter().map(|c| at(*c)).collect();
        if marks.selected.contains(&p.pin.id) {
            painter.add(egui::Shape::closed_line(corners.clone(), egui::Stroke::new(3.0, under)));
            painter.add(egui::Shape::closed_line(corners.clone(), egui::Stroke::new(1.4, line)));
        } else if marks.outlines {
            let mut ring = corners.clone();
            ring.push(corners[0]);
            let faint = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(150));
            painter.extend(egui::Shape::dashed_line(&ring, faint, 6.0, 4.0));
        }
        if marks.outlines {
            // Badge on the top-right corner, turned with the pin but kept
            // upright.
            let c = at(frame.corners()[1]);
            painter.circle_filled(c, 9.0, crate::ui::theme::GLASS_FILL);
            let icon = egui::Rect::from_center_size(c, egui::vec2(11.0, 11.0));
            egui::Image::new(egui::include_image!("../../assets/icons/pin.svg"))
                .tint(line)
                .fit_to_exact_size(icon.size())
                .paint_at(ui, icon);
        }
    }
    // The handles, on the frame round every picked pin (a lone pin's own).
    let Some(frame) = crate::canvas::pins::picked_frame(marks.selected, pinned).filter(|_| marks.handles) else { return };
    if marks.selected.len() > 1 {
        let corners: Vec<egui::Pos2> = frame.corners().iter().map(|c| at(*c)).collect();
        painter.add(egui::Shape::closed_line(corners.clone(), egui::Stroke::new(3.0, under)));
        painter.add(egui::Shape::closed_line(corners, egui::Stroke::new(1.4, line)));
    }
    let (top, knob) = crate::canvas::pins::rotate_knob(&frame);
    painter.line_segment([at(top), at(knob)], egui::Stroke::new(3.0, under));
    painter.line_segment([at(top), at(knob)], egui::Stroke::new(1.4, line));
    for (h, kind) in crate::canvas::pins::handles(&frame) {
        let h = at(h);
        match kind {
            crate::canvas::pins::PinHandle::Rotate => {
                painter.circle_filled(h, 6.5, under);
                painter.circle_filled(h, 5.0, egui::Color32::WHITE);
                painter.circle_stroke(h, 5.0, egui::Stroke::new(1.4, ink));
            }
            crate::canvas::pins::PinHandle::Corner { .. } => {
                let outer = egui::Rect::from_center_size(h, egui::vec2(11.0, 11.0));
                let inner = egui::Rect::from_center_size(h, egui::vec2(8.0, 8.0));
                painter.rect_filled(outer, egui::Rounding::same(2.0), under);
                painter.rect_filled(inner, egui::Rounding::same(1.0), egui::Color32::WHITE);
                painter.rect_stroke(inner, egui::Rounding::same(1.0), egui::Stroke::new(1.4, ink));
            }
        }
    }
}

/// The Select tool's frame, handles, rotate knob and rubber-band box, for
/// a slide whose canvas point `p` shows at `origin + p · zoom`. Drawn in
/// screen space at a fixed size, so the handles stay the same size to
/// grab at any zoom. The canvas sits on arbitrary desktop content, so
/// every line is a light stroke over a dark one: it reads on both bright
/// and dark backgrounds.
pub fn paint_select_chrome(painter: &egui::Painter, origin: egui::Pos2, zoom: f32, chrome: &crate::tools::select_tool::Chrome) {
    let to_screen = |p: [f32; 2]| egui::pos2(origin.x + p[0] * zoom, origin.y + p[1] * zoom);
    let line = crate::ui::theme::chrome_line();
    let under = crate::ui::theme::CHROME_UNDER;
    let knob = egui::Color32::from_gray(30);
    // Smart guides: dashed, so they read apart from the selection's frame.
    let guide = line;

    if let Some(m) = chrome.marquee {
        let r = egui::Rect::from_two_pos(to_screen([m[0], m[1]]), to_screen([m[2], m[3]]));
        painter.rect_filled(r, egui::Rounding::ZERO, egui::Color32::from_white_alpha(20));
        painter.rect_stroke(r, egui::Rounding::ZERO, egui::Stroke::new(2.5, egui::Color32::from_black_alpha(90)));
        painter.rect_stroke(r, egui::Rounding::ZERO, egui::Stroke::new(1.0, line));
    }
    if let Some(h) = &chrome.target {
        paint_arrow_target(painter, origin, zoom, h);
    }
    // One arrow: its line lit along the middle, so it reads as selected
    // at any width, and a round handle at either end and in the middle.
    if !chrome.arrow.is_empty() {
        let pts: Vec<egui::Pos2> = chrome.arrow.iter().map(|p| to_screen(*p)).collect();
        painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(3.0, under)));
        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.4, line)));
        for (p, handle) in &chrome.handles {
            // The middle one smaller: the ends are what is dragged most.
            let r = if *handle == crate::tools::select_tool::Handle::Bend { 4.0 } else { 5.5 };
            let p = to_screen(*p);
            painter.circle_filled(p, r + 1.5, under);
            painter.circle_filled(p, r, egui::Color32::WHITE);
            painter.circle_stroke(p, r, egui::Stroke::new(1.4, knob));
        }
    }
    // Smart guides the moving selection lined up on: dashed over a dark
    // halo, so they read apart from the selection's solid frame.
    for g in &chrome.guides {
        let seg = [to_screen(g[0]), to_screen(g[1])];
        painter.line_segment(seg, egui::Stroke::new(2.5, egui::Color32::from_black_alpha(110)));
        painter.extend(egui::Shape::dashed_line(&seg, egui::Stroke::new(1.0, guide), 5.0, 3.0));
        for p in g {
            painter.circle_filled(to_screen(*p), 3.0, under);
            painter.circle_filled(to_screen(*p), 2.0, guide);
        }
    }
    // Each selected object, when there are two or more: a thin line round
    // it, so one that only sits inside the frame shows as not selected.
    for o in &chrome.objects {
        let pts: Vec<egui::Pos2> = o.iter().map(|p| to_screen(*p)).collect();
        painter.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(2.5, egui::Color32::from_black_alpha(110))));
        painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.0, line)));
    }
    // Groups inside the selection: a light dashed line round each one's
    // members.
    for g in &chrome.groups {
        if g.is_empty() {
            continue;
        }
        let mut pts: Vec<egui::Pos2> = g.iter().map(|p| to_screen(*p)).collect();
        pts.push(pts[0]);
        let dash = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(190));
        painter.extend(egui::Shape::dashed_line(&pts, dash, 4.0, 3.0));
    }
    if let Some(frame) = chrome.frame {
        let pts: Vec<egui::Pos2> = frame.iter().map(|p| to_screen(*p)).collect();
        painter.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(3.0, under)));
        painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.4, line)));
        if let Some((top, knob)) = chrome.rotate_stem {
            let seg = [to_screen(top), to_screen(knob)];
            painter.line_segment(seg, egui::Stroke::new(3.0, under));
            painter.line_segment(seg, egui::Stroke::new(1.4, line));
        }
        for (p, handle) in &chrome.handles {
            let p = to_screen(*p);
            match handle {
                crate::tools::select_tool::Handle::Rotate => {
                    painter.circle_filled(p, 6.5, under);
                    painter.circle_filled(p, 5.0, egui::Color32::WHITE);
                    painter.circle_stroke(p, 5.0, egui::Stroke::new(1.4, knob));
                }
                crate::tools::select_tool::Handle::Scale { .. } => {
                    let outer = egui::Rect::from_center_size(p, egui::vec2(11.0, 11.0));
                    let inner = egui::Rect::from_center_size(p, egui::vec2(8.0, 8.0));
                    painter.rect_filled(outer, egui::Rounding::same(2.0), under);
                    painter.rect_filled(inner, egui::Rounding::same(1.0), egui::Color32::WHITE);
                    painter.rect_stroke(inner, egui::Rounding::same(1.0), egui::Stroke::new(1.4, knob));
                }
                // An arrow's, which has no frame: drawn above.
                crate::tools::select_tool::Handle::End(_) | crate::tools::select_tool::Handle::Bend => {}
            }
        }
    }
}

/// What an arrow's end would hold on to: a line round the object, a dot on
/// each side's middle, and the spot it takes filled in. With none filled
/// it holds the object as a whole. Laid out like `paint_select_chrome`.
pub fn paint_arrow_target(painter: &egui::Painter, origin: egui::Pos2, zoom: f32, hold: &crate::canvas::canvas::Hold) {
    let to_screen = |p: [f32; 2]| egui::pos2(origin.x + p[0] * zoom, origin.y + p[1] * zoom);
    let line = crate::ui::theme::chrome_line();
    let under = crate::ui::theme::CHROME_UNDER;
    let round: Vec<egui::Pos2> = hold.body.outline(2.0 / zoom.max(1e-3)).into_iter().map(to_screen).collect();
    painter.add(egui::Shape::closed_line(round.clone(), egui::Stroke::new(4.0, under)));
    painter.add(egui::Shape::closed_line(round, egui::Stroke::new(2.0, line)));
    for (p, _) in hold.body.sides() {
        painter.circle_filled(to_screen(p), 4.5, under);
        painter.circle_filled(to_screen(p), 3.0, egui::Color32::WHITE);
    }
    if let Some(at) = hold.at {
        let p = to_screen(hold.body.spot(at).0);
        painter.circle_filled(p, 8.0, under);
        painter.circle_filled(p, 6.5, egui::Color32::WHITE);
        painter.circle_filled(p, 4.0, egui::Color32::from_gray(30));
    }
}

/// Build a "predicted" extension of the live stroke by extrapolating from
/// the recent samples' velocity. Returns a clone of the input stroke with
/// 1-2 predicted samples appended.
///
/// We use a damped linear extrapolation: each predicted sample is the last
/// real sample plus the average velocity of the trailing window times a
/// dampening factor (so we don't over-shoot if the user suddenly stops).
pub fn predict_ahead(stroke: &Stroke) -> Stroke {
    let n = stroke.samples.len();
    let mut out = stroke.clone();

    if n < 2 {
        return out;
    }

    // Average velocity over the last `LOOKBACK` samples for stability.
    const LOOKBACK: usize = 3;
    let start = n.saturating_sub(LOOKBACK + 1);
    let mut vx_sum = 0.0;
    let mut vy_sum = 0.0;
    let mut count = 0;
    for i in start..(n - 1) {
        vx_sum += stroke.samples[i + 1].pos[0] - stroke.samples[i].pos[0];
        vy_sum += stroke.samples[i + 1].pos[1] - stroke.samples[i].pos[1];
        count += 1;
    }
    if count == 0 {
        return out;
    }
    let vx = vx_sum / count as f32;
    let vy = vy_sum / count as f32;

    // Dampening: 0.6 → predict ~0.6 sample-period ahead. With Wintab's
    // ~200Hz sample rate that's ~3ms, which roughly cancels one display
    // frame's worth of latency without overshooting on direction changes.
    let damp = 0.6_f32;

    let last = stroke.samples[n - 1];
    out.samples.push(PenSample {
        pos: [last.pos[0] + vx * damp, last.pos[1] + vy * damp],
        pressure: last.pressure,
        tilt: last.tilt,
    });
    // A second farther-out predicted sample: half-weight, so the predicted
    // tail tapers naturally into the unknown future.
    out.samples.push(PenSample {
        pos: [last.pos[0] + vx * damp * 1.6, last.pos[1] + vy * damp * 1.6],
        pressure: last.pressure * 0.85,
        tilt: last.tilt,
    });
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Arc<Vec<u8>> {
        let mut out = Vec::new();
        image::RgbaImage::new(w, h).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        Arc::new(out)
    }

    /// One frame that draws the picture `png` (stored as `picture`), if
    /// any, 300 pixels long.
    fn draw(cache: &mut OverlayCache, png: Option<(&Arc<Vec<u8>>, Option<&PictureRef>)>) -> Option<egui::TextureId> {
        let ctx = egui::Context::default();
        let mut id = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            cache.begin_frame(ctx);
            if let Some((png, picture)) = png {
                id = still_texture(&mut cache.pictures, &mut cache.stand_ins, cache.shows, ctx, png, picture, [300, 200], 300.0, true);
            }
        });
        id
    }

    #[test]
    fn a_pad_put_away_is_shown_until_its_picture_is_loaded() {
        let mut cache = OverlayCache::default();
        let (tex, before, after) = (egui::TextureId::User(7), png(300, 200), png(300, 200));
        cache.stand_in(tex, before.clone());
        // Its pixels are on their way: shown however long they take.
        for _ in 0..10 {
            assert_eq!(draw(&mut cache, Some((&before, None))), Some(tex));
            assert!(cache.take_stand_ins_done().is_empty());
        }
        cache.settle_stand_in(tex, Some(after.clone()));
        assert_eq!(draw(&mut cache, Some((&after, None))), Some(tex), "no blank frame, and no decode in it");
        // Then its own copy, and the pad's texture goes.
        let started = Instant::now();
        while draw(&mut cache, Some((&after, None))) == Some(tex) {
            assert!(started.elapsed() < Duration::from_secs(20), "it loads");
            assert!(cache.take_stand_ins_done().is_empty());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(cache.take_stand_ins_done(), [tex]);
        assert!(cache.stand_ins.is_empty());
    }

    #[test]
    fn a_pad_put_away_is_followed_into_the_media_folder() {
        let mut cache = OverlayCache::default();
        let (tex, own, preview) = (egui::TextureId::User(7), png(300, 200), png(4, 3));
        cache.stand_in(tex, own.clone());
        cache.settle_stand_in(tex, Some(own.clone()));
        // Stored before its copy was loaded; the file is not readable.
        let to = PictureRef { file: "no-such-file.png".into(), size: [300, 200], crop: None, mirror: false };
        cache.carry_pictures(&[(own, to.clone())]);
        for _ in 0..5 {
            assert_eq!(draw(&mut cache, Some((&preview, Some(&to)))), Some(tex));
        }
        assert!(cache.take_stand_ins_done().is_empty());
    }

    #[test]
    fn a_pad_put_away_out_of_sight_gives_its_texture_back() {
        let mut cache = OverlayCache::default();
        let (a, b, own) = (egui::TextureId::User(7), egui::TextureId::User(8), png(30, 20));
        // One still on its way is kept, in sight or not.
        cache.stand_in(a, own.clone());
        for _ in 0..10 {
            draw(&mut cache, None);
        }
        assert!(cache.take_stand_ins_done().is_empty());
        cache.settle_stand_in(a, Some(own.clone()));
        assert!(cache.take_stand_ins_done().is_empty(), "just settled: the next frame may draw it");
        for _ in 0..3 {
            draw(&mut cache, None);
        }
        assert_eq!(cache.take_stand_ins_done(), [a]);
        // No picture came of it.
        cache.stand_in(b, own);
        cache.settle_stand_in(b, None);
        assert_eq!(cache.take_stand_ins_done(), [b]);
    }
}
