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
//!
//! What was drawn is never dropped: the pad knows its slide by id
//! (`Canvas::id`), so it finds it after slides were moved or deleted; it
//! goes into the slide when its window closes; and one that could not be
//! put away is held and tried again (`PadsAway::unsaved`).
//!
//! Neither end stops the app. A picture is read for drawing on another
//! thread, strokes begun meanwhile being held for it (`Opening`). A pad
//! put away has its pixels fetched from the GPU over the next frames and
//! made into a PNG on another thread (`Leaving`), its texture shown in the
//! picture's place until the picture itself is loaded
//! (`OverlayCache::stand_in`). A key or button pressed before the pixels
//! are in waits for them (`finish_pads`), so what it does, an undo or a
//! copy, finds the slide as if they had gone in at once.

use super::*;
use crate::canvas::canvas::{Canvas, SlideId};
use crate::canvas::pad::{self, find, Brush, PadFrame, Put, Walk};
use crate::canvas::pad_gpu::{self, Session};
use crate::input::pen::PenEvent;
use crate::tools::ToolKind;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

/// The drawing pad open in a window now, if any.
#[derive(Default)]
pub(super) struct PadState {
    edit: Option<PadEdit>,
    /// The picture being read to be drawn on (`edit` is `None` then).
    opening: Option<Opening>,
    /// A new pad was asked for while another was on its way into its
    /// slide: made once it is there, so undo takes the new one back first.
    new_wanted: bool,
    /// A press outside the open pad put it away; the rest of that gesture
    /// draws nothing.
    swallow: bool,
}

/// The pads put away, whichever window they were open in, until their
/// slides have their pixels.
#[derive(Default)]
pub(super) struct PadsAway {
    /// In the order they were put away, which is the order they go in.
    leaving: Vec<Leaving>,
    /// Those whose pixels could not be put into their slide: held, and
    /// tried again every `RETRY`.
    unsaved: Vec<PadEdit>,
    /// When one of them last failed.
    failed: Option<Instant>,
}

/// A pad on its way into its slide.
struct Leaving {
    edit: PadEdit,
    step: Step,
    since: Instant,
}

/// How far the pixels of a pad put away have come.
enum Step {
    /// Coming back from the GPU.
    Reading(pad_gpu::Readback),
    /// Being made into a PNG, on another thread.
    Encoding(Receiver<Option<Vec<u8>>>),
    /// All there is to do is put them in: the PNG, or `None` with nothing
    /// drawn.
    Ready(Option<Vec<u8>>),
    /// They could not be had.
    Failed,
}

/// The picture being read, on another thread, to be drawn on.
struct Opening {
    slide: SlideId,
    /// Where it is on it, and the address of its bytes, as in `PadEdit`.
    at: [usize; 2],
    key: usize,
    frame: PadFrame,
    /// The tool before, given back if it can't be opened.
    prev_tool: ToolKind,
    /// What the pen did on it meanwhile, and whether erasing: drawn once
    /// it is open.
    held: Vec<(PenEvent, bool)>,
    done: Receiver<Result<Opened, String>>,
}

/// A picture read for drawing on.
struct Opened {
    picture: pad_gpu::Unshown,
    /// Its ink was lifted off white paper (`lift_off_white`): a pad made
    /// before pads had paper of their own.
    lifted: bool,
}

struct PadEdit {
    session: Session,
    slide: SlideId,
    /// Where the picture was last seen on it, `[layer, shape]`.
    at: [usize; 2],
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

impl PadEdit {
    /// Finish the stroke in hand, if there is one, right to where the pen
    /// is.
    fn end_stroke(&mut self) {
        if let Some(walk) = self.walk.take() {
            self.session.set_tail(walk.tail());
        }
        self.session.end();
    }
}

/// How long after a pad could not be put away it is tried again.
const RETRY: Duration = Duration::from_secs(2);

/// Paper colours one tap away on the paper bar.
const PAPERS: [([u8; 3], &str); 5] = [
    ([255, 255, 255], "White"),
    ([246, 238, 220], "Cream"),
    ([160, 160, 160], "Grey"),
    ([52, 54, 58], "Slate"),
    ([18, 18, 20], "Black"),
];

impl PadState {
    /// A pad is open, or about to be.
    pub(super) fn is_open(&self) -> bool {
        self.edit.is_some() || self.opening.is_some()
    }

    /// For `app::press_log`.
    pub(super) fn debug(&self) -> String {
        format!("open={} opening={} swallow={}", self.edit.is_some(), self.opening.is_some(), self.swallow)
    }

    /// The slide it is on.
    fn slide(&self) -> Option<SlideId> {
        self.edit.as_ref().map(|e| e.slide).or(self.opening.as_ref().map(|o| o.slide))
    }

    /// What the canvas draws in the open pad's place.
    fn shown(&self) -> Option<(usize, egui::TextureId)> {
        self.edit.as_ref().map(|e| (e.key, e.session.texture_id()))
    }
}

impl Step {
    /// Go on as far as can be without waiting.
    fn advance(&mut self, size: [u32; 2]) {
        *self = match std::mem::replace(self, Step::Failed) {
            Step::Reading(r) if r.ready() => {
                let (tx, rx) = mpsc::channel();
                let spawned = std::thread::Builder::new().name("osn-pad-save".into()).spawn(move || {
                    let _ = tx.send(png_of(r, size));
                });
                match spawned {
                    Ok(_) => Step::Encoding(rx),
                    // The pad still has its pixels: tried again later.
                    Err(e) => {
                        log::warn!("could not start a thread to save a pad: {e}");
                        Step::Failed
                    }
                }
            }
            Step::Encoding(rx) => match rx.try_recv() {
                Ok(png) => Step::made(png),
                Err(TryRecvError::Empty) => Step::Encoding(rx),
                Err(TryRecvError::Disconnected) => Step::Failed,
            },
            as_it_was => as_it_was,
        };
    }

    /// Wait for the rest of it.
    fn finish(self, size: [u32; 2]) -> Self {
        match self {
            Step::Reading(r) => {
                r.wait();
                Step::made(png_of(r, size))
            }
            Step::Encoding(rx) => Step::made(rx.recv().ok().flatten()),
            done => done,
        }
    }

    fn made(png: Option<Vec<u8>>) -> Self {
        png.map_or(Step::Failed, |p| Step::Ready(Some(p)))
    }

    fn is_done(&self) -> bool {
        matches!(self, Step::Ready(_) | Step::Failed)
    }
}

/// The pixels back from the GPU as a PNG.
fn png_of(r: pad_gpu::Readback, [w, h]: [u32; 2]) -> Option<Vec<u8>> {
    pad::encode_png(&image::RgbaImage::from_raw(w, h, r.into_pixels()?)?)
}

/// Read picture `s` for drawing on. `old_pad`: it may be a pad from before
/// pads had paper of their own (`lift_off_white`). Slow with a big one, so
/// not for the UI thread. What to say if it can't be done.
fn read_picture(s: &Shape, old_pad: bool, has_paper: bool) -> Result<Opened, String> {
    let started = Instant::now();
    let media_dir = crate::persistence::paths::media_dir().ok();
    let img = crate::clipboard::still_pixels(s, media_dir.as_deref()).ok_or("Could not read the picture's pixels")?;
    let (w, h) = img.dimensions();
    let max = pad_gpu::max_side();
    if w > max || h > max {
        return Err(format!("Pictures up to {max} pixels a side can be drawn on; this one is {w}×{h}"));
    }
    let mut pixels = img.into_raw();
    let lifted = old_pad && pad::is_opaque(&pixels);
    if lifted {
        pad::lift_off_white(&mut pixels);
    }
    let picture = pad_gpu::Unshown::new(Some(pixels), w, h, has_paper || lifted).ok_or("The GPU could not open the picture for drawing")?;
    log::info!("picture {w}x{h} read for drawing on in {:?}", started.elapsed());
    Ok(Opened { picture, lifted })
}

/// Whether something was pressed, or dropped or pasted in, this frame that
/// may change a slide or read it. The Esc that puts a pad away repeats
/// while it is held, and does nothing to one.
fn acted(ctx: &egui::Context, pen_events: &[PenEvent]) -> bool {
    use egui::Event as E;
    pen_events.iter().any(|e| matches!(e, PenEvent::Down(_)))
        || ctx.input(|i| {
            !i.raw.dropped_files.is_empty()
                || i.events.iter().any(|e| match e {
                    E::Key { key, pressed, .. } => *pressed && *key != egui::Key::Escape,
                    E::PointerButton { pressed, .. } => *pressed,
                    E::Copy | E::Cut | E::Paste(_) => true,
                    _ => false,
                })
        })
}

/// The bytes of the picture at address `key` on slide `c`.
fn bytes_at(c: &Canvas, key: usize, hint: [usize; 2]) -> Option<Arc<Vec<u8>>> {
    let [li, si] = find(c, key, hint)?;
    bytes_of(&c.layers[li].shapes[si])
}

fn bytes_of(s: &Shape) -> Option<Arc<Vec<u8>>> {
    match s {
        Shape::Raster { png, .. } => Some(Arc::clone(png)),
        _ => None,
    }
}

/// Where on slide `c` the picture stored as `to` is, `hint` first, and the
/// address of its (preview) bytes.
fn stored_as(c: &Canvas, to: &crate::canvas::shape::PictureRef, hint: [usize; 2]) -> Option<([usize; 2], usize)> {
    let key = |s: &Shape| match s {
        Shape::Raster { png, picture: Some(p), .. } if **p == *to => Some(Arc::as_ptr(png) as usize),
        _ => None,
    };
    if let Some(k) = c.layers.get(hint[0]).and_then(|l| l.shapes.get(hint[1])).and_then(key) {
        return Some((hint, k));
    }
    c.layers.iter().enumerate().find_map(|(li, l)| l.shapes.iter().enumerate().find_map(|(si, s)| Some(([li, si], key(s)?))))
}

impl OnScreenNotesApp {
    /// Once a frame, before anything is drawn: go on with the pads put
    /// away and the one being opened, put the open one away if its slide,
    /// tool or picture went, follow the picture, and have the canvas show
    /// it live.
    pub(super) fn pad_frame_start(&mut self, ctx: &egui::Context, pen_events: &[PenEvent]) {
        // The rest of a press outside a pad does nothing, the mouse press
        // Windows makes of a pen's included.
        if !self.pads_away.leaving.is_empty() && !self.ws.pad.swallow && acted(ctx, pen_events) {
            self.finish_pads();
        }
        // Not in the slide window's frame: a texture made earlier this
        // frame could be the one freed.
        if !self.canvases.in_view() {
            self.pads_step();
            for id in self.overlay_cache.take_stand_ins_done() {
                pad_gpu::free_texture(id);
            }
            if self.pads_away.failed.is_some_and(|t| t.elapsed() >= RETRY) {
                self.retry_unsaved_pads();
            }
        }
        if self.ws.pad.new_wanted && self.pads_away.leaving.is_empty() {
            let area = self.overlay_cache.canvas_rect(ctx);
            self.new_pad(ctx, area);
        }
        if let Some(slide) = self.ws.pad.slide() {
            let leave = self.canvases.active().id != slide
                || !self.canvases.active_editable()
                || !matches!(self.ws.tool.kind, ToolKind::Pen | ToolKind::Eraser | ToolKind::LassoErase);
            if leave {
                self.close_pad(false);
            }
        }
        self.pad_opened();
        if let Some(e) = self.ws.pad.edit.as_mut() {
            if matches!(self.ws.tool.kind, ToolKind::Pen | ToolKind::Eraser) {
                e.brush_tool = self.ws.tool.kind;
            }
        }
        self.ws.tool.pad_open = self.ws.pad.is_open();
        // Between strokes, what the lightest touch would lay: the ring at
        // the pointer grows from there as the pen presses.
        self.ws.tool.pad_reach = self.ws.tool.pad_open.then(|| {
            let drawn = self.ws.pad.edit.as_ref().and_then(|e| e.walk.as_ref()?.reach());
            drawn.unwrap_or_else(|| {
                let (brush, r_max) = self.pad_brush(false);
                brush.radius(r_max, 0.0, 1.0)
            })
        });
        if !self.ws.tool.pad_open {
            self.ws.tool.pending_pad_erase = None;
        }
        if let Some(e) = self.ws.pad.edit.as_mut() {
            let c = self.canvases.active();
            match find(c, e.key, e.at) {
                Some(at) => {
                    e.at = at;
                    if let Some(f) = PadFrame::of(&c.layers[at[0]].shapes[at[1]], e.session.size()) {
                        e.frame = f;
                    }
                }
                // Gone from under it: deleted, or changed, in another
                // window showing the slide.
                None => self.close_pad(false),
            }
        }
        self.overlay_cache.set_pad(self.ws.pad.shown());
    }

    /// Whether a pad is being opened or is on its way into its slide, in
    /// any window: frames should keep coming for it.
    pub(super) fn pads_busy(&self) -> bool {
        let windows = self.slide_windows.iter().chain(self.pins_window.as_ref()).filter_map(|s| s.ws.as_ref());
        !self.pads_away.leaving.is_empty() || std::iter::once(&self.ws).chain(windows).any(|w| w.pad.opening.is_some() || w.pad.new_wanted)
    }

    /// The picture store moved the bytes of a picture being drawn on, in
    /// any window, to the media folder: follow them to the slide's new
    /// (preview) bytes.
    pub(super) fn pad_follow_store(&mut self, swaps: &[(Arc<Vec<u8>>, crate::canvas::shape::PictureRef)]) {
        if swaps.is_empty() {
            return;
        }
        let canvases = &self.canvases;
        let follow = |slide: SlideId, at: &mut [usize; 2], key: &mut usize| {
            let Some((_, to)) = swaps.iter().find(|(from, _)| Arc::as_ptr(from) as usize == *key) else { return };
            if let Some(now) = canvases.slide_by_id(slide).and_then(|c| stored_as(c, to, *at)) {
                (*at, *key) = now;
            }
        };
        let windows = self.slide_windows.iter_mut().chain(self.pins_window.as_mut()).filter_map(|s| s.ws.as_mut());
        for pad in std::iter::once(&mut self.ws).chain(windows).map(|w| &mut w.pad) {
            if let Some(e) = pad.edit.as_mut() {
                follow(e.slide, &mut e.at, &mut e.key);
            }
            if let Some(o) = pad.opening.as_mut() {
                follow(o.slide, &mut o.at, &mut o.key);
            }
        }
        let away = self.pads_away.leaving.iter_mut().map(|l| &mut l.edit).chain(&mut self.pads_away.unsaved);
        for e in away {
            follow(e.slide, &mut e.at, &mut e.key);
        }
    }

    /// A new pad on the last paper picked (white to start), open for
    /// drawing. With objects selected it lies on them, the selection's
    /// box exactly (the user's choice: on top, not beside as new media
    /// go); its pixels are a new pad's worth, or the screen's if that is
    /// more (`pad::px_for`). With nothing selected it is in the middle of
    /// the view at one pixel a screen pixel (smaller if the view is).
    pub(super) fn new_pad(&mut self, ctx: &egui::Context, canvas_rect: egui::Rect) {
        self.ws.pad.new_wanted = false;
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
        self.ws.pad.new_wanted = !self.pads_away.leaving.is_empty();
        if self.ws.pad.new_wanted {
            return;
        }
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
        let Some(&i) = self.ws.tool.select.sel.shapes.first() else { return };
        // Clear pixels: nothing to read, so it is open at once.
        match pad_gpu::Unshown::new(None, px[0], px[1], true).and_then(|p| p.show()) {
            Some(session) => {
                pad_gpu::warm_grain(&[self.config.pad_grain.texture]);
                let prev_tool = self.take_up_pen();
                self.start_pad([layer, i], session, prev_tool, false);
            }
            None => self.toast = Some(("The GPU could not open the pad for drawing".to_string(), Instant::now())),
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
    /// Its pixels are read on another thread; `pad_opened` does the rest.
    fn open_pad(&mut self, layer: usize, shape: usize) {
        self.close_pad(false);
        let slide = self.canvases.active().id;
        let at = [layer, shape];
        let bytes = |app: &Self| app.canvases.active().layers.get(layer).and_then(|l| l.shapes.get(shape)).and_then(bytes_of);
        // Just put away: wait for what was drawn, to go on from there.
        let key = bytes(self).map(|b| Arc::as_ptr(&b) as usize);
        let away = self.pads_away.leaving.iter().map(|l| &l.edit).chain(&self.pads_away.unsaved);
        if away.into_iter().any(|e| e.slide == slide && Some(e.key) == key) {
            self.retry_unsaved_pads();
            self.finish_pads();
        }
        let say = |app: &mut Self, msg: &str| app.toast = Some((msg.to_string(), Instant::now()));
        if !pad_gpu::available() {
            return say(self, "Drawing pads need the GPU renderer");
        }
        let Some(s) = self.canvases.active().layers.get(layer).and_then(|l| l.shapes.get(shape)).cloned() else { return };
        let Shape::Raster { png, media, link, paper, grain, color, kind, picture, px_size, .. } = &s else {
            return say(self, "Only a picture can be drawn on");
        };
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
        let size = picture.as_ref().map_or(*px_size, |p| p.size);
        let Some(frame) = PadFrame::of(&s, size) else { return };
        // The grain strokes take, ready before the first one is drawn.
        pad_gpu::warm_grain(&[grain.unwrap_or(self.config.pad_grain).texture]);
        let has_paper = paper.is_some();
        let (tx, done) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("osn-pad-open".into()).spawn(move || {
            let _ = tx.send(read_picture(&s, old_pad, has_paper));
        });
        if let Err(e) = spawned {
            log::warn!("could not start a thread to open a pad: {e}");
            return say(self, "Could not open the picture for drawing");
        }
        let prev_tool = self.take_up_pen();
        self.ws.pad.opening = Some(Opening { slide, at, key, frame, prev_tool, held: Vec::new(), done });
        self.ws.tool.pad_open = true;
    }

    /// Have a drawing tool in hand for a pad; the one before it.
    fn take_up_pen(&mut self) -> ToolKind {
        let prev = self.ws.tool.kind;
        if !matches!(prev, ToolKind::Pen | ToolKind::Eraser) {
            self.ws.tool.kind = ToolKind::Pen;
        }
        prev
    }

    /// Once a frame: the picture being read is in, or could not be. Open
    /// it, and draw what the pen did meanwhile.
    fn pad_opened(&mut self) {
        let Some(o) = self.ws.pad.opening.as_ref() else { return };
        let read = match o.done.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Could not open the picture for drawing".to_string()),
        };
        let Some(o) = self.ws.pad.opening.take() else { return };
        let at = find(self.canvases.active(), o.key, o.at);
        let opened = read.and_then(|r| {
            let at = at.ok_or("The picture went away")?;
            let session = r.picture.show().ok_or("The GPU could not open the picture for drawing")?;
            Ok((at, session, r.lifted))
        });
        match opened {
            Ok((at, session, lifted)) => {
                self.start_pad(at, session, o.prev_tool, lifted);
                for (ev, erase) in o.held {
                    self.pad_pointer(ev, erase);
                }
            }
            Err(msg) => {
                self.ws.tool.kind = o.prev_tool;
                self.toast = Some((msg, Instant::now()));
            }
        }
    }

    /// The picture `at` (`[layer, shape]`) of the active slide is on the
    /// GPU as `session`: the pad is open. `lifted`: its ink was lifted off
    /// white paper, which it gets now.
    fn start_pad(&mut self, at: [usize; 2], session: Session, prev_tool: ToolKind, lifted: bool) {
        let c = self.canvases.active();
        let slide = c.id;
        let original = c.layers[at[0]].shapes[at[1]].clone();
        let (Some(png), Some(frame)) = (bytes_of(&original), PadFrame::of(&original, session.size())) else { return };
        let Shape::Raster { paper, grain, .. } = &original else { return };
        self.ws.pad.edit = Some(PadEdit {
            session,
            slide,
            at,
            key: Arc::as_ptr(&png) as usize,
            frame,
            walk: None,
            prev_tool,
            brush_tool: ToolKind::Pen,
            last_tick: Instant::now(),
            // A lifted old pad's new pixels must reach the slide even if
            // nothing is drawn.
            saved_edits: if lifted { u64::MAX } else { 0 },
            paper: *paper,
            grain: *grain,
            paper_changed: false,
            original,
        });
        if lifted {
            self.set_pad_paper(pad::WHITE, false);
        }
        self.ws.tool.pad_open = true;
        self.overlay_cache.set_pad(self.ws.pad.shown());
        self.toast = Some(("Drawing on the picture: pen, pencil, marker, airbrush. Ctrl erases, X lasso-erases. Esc when done".to_string(), Instant::now()));
    }

    /// Put the open pad away: its pixels go into the slide, one undo step
    /// there for the whole time it was open, over the next few frames.
    /// `restore_tool` gives back the tool it was opened from (Esc does; a
    /// tool picked to leave it stays).
    pub(super) fn close_pad(&mut self, restore_tool: bool) {
        let prev_tool = match (self.ws.pad.edit.as_ref(), self.ws.pad.opening.take()) {
            (Some(e), _) => e.prev_tool,
            (None, Some(o)) => o.prev_tool,
            (None, None) => return,
        };
        self.ws.tool.pad_open = false;
        self.ws.tool.pending_pad_erase = None;
        self.overlay_cache.set_pad(None);
        if restore_tool {
            self.ws.tool.kind = prev_tool;
        }
        if let Some(e) = self.ws.pad.edit.take() {
            self.put_away(e);
        }
    }

    /// `close_pad`, with the slide holding the pixels on return: for what
    /// goes on to use the picture, or to take it away.
    pub(super) fn close_pad_now(&mut self) {
        self.close_pad(false);
        self.finish_pads();
    }

    /// Put the open pad away if it is on layer `layer`, which is about to
    /// go or be cleared.
    pub(super) fn close_pad_on(&mut self, layer: usize) {
        if self.ws.pad.edit.as_ref().is_some_and(|e| e.at[0] == layer) {
            self.close_pad_now();
        }
    }

    /// Put away the pad open in `gone`, a second window that is closing.
    pub(super) fn put_away_pad_of(&mut self, gone: second::Second) {
        let Some(mut ws) = gone.ws else { return };
        std::mem::swap(&mut self.ws, &mut ws);
        self.close_pad(false);
        std::mem::swap(&mut self.ws, &mut ws);
        // This window's own pad, if one is open, shows live as before.
        self.overlay_cache.set_pad(self.ws.pad.shown());
    }

    /// The app is closing: put away the pads open in every window, and
    /// wait for them all.
    pub(super) fn close_every_pad(&mut self) {
        self.close_pad(false);
        for s in std::mem::take(&mut self.slide_windows).into_iter().chain(self.pins_window.take()) {
            self.put_away_pad_of(s);
        }
        self.finish_pads();
        self.retry_unsaved_pads();
        self.finish_pads();
    }

    /// Start pad `e`, open no more, on its way into its slide. It goes on
    /// being shown as it is meanwhile.
    fn put_away(&mut self, mut e: PadEdit) {
        e.end_stroke();
        let shown_for = self.canvases.slide_by_id(e.slide).and_then(|c| bytes_at(c, e.key, e.at)).or_else(|| bytes_of(&e.original));
        if let Some(png) = shown_for {
            self.overlay_cache.stand_in(e.session.texture_id(), png);
        }
        let step = match e.session.edits != e.saved_edits {
            true => e.session.start_read().map_or(Step::Failed, Step::Reading),
            false => Step::Ready(None),
        };
        self.pads_away.leaving.push(Leaving { edit: e, step, since: Instant::now() });
        self.pads_step();
    }

    /// Go on with the pads on their way into their slides, without
    /// waiting, and put in those whose pixels are here.
    fn pads_step(&mut self) {
        for l in &mut self.pads_away.leaving {
            l.step.advance(l.edit.session.size());
        }
        while self.pads_away.leaving.first().is_some_and(|l| l.step.is_done()) {
            let l = self.pads_away.leaving.remove(0);
            self.settle_pad(l);
        }
    }

    /// Wait for the pads on their way into their slides: before anything
    /// that changes a slide or reads its pictures.
    pub(super) fn finish_pads(&mut self) {
        for l in std::mem::take(&mut self.pads_away.leaving) {
            let step = l.step.finish(l.edit.session.size());
            self.settle_pad(Leaving { step, ..l });
        }
    }

    /// Try again to put away the pads that could not be.
    fn retry_unsaved_pads(&mut self) {
        self.pads_away.failed = None;
        for e in std::mem::take(&mut self.pads_away.unsaved) {
            self.put_away(e);
        }
    }

    /// Put pad `l`, whose pixels are here (`Step::is_done`), into its
    /// slide; hold it (`unsaved`) if that can't be done now.
    fn settle_pad(&mut self, l: Leaving) {
        let Leaving { edit: e, step, since } = l;
        let tex = e.session.texture_id();
        let put = match step {
            Step::Ready(png) => self.pad_write(&e, png.map(Arc::new)),
            _ => None,
        };
        let msg = match put {
            Some((put, png)) => {
                self.overlay_cache.settle_stand_in(tex, png);
                log::info!("pad {:?} put away in {:?}", e.session.size(), since.elapsed());
                match put {
                    Put::InPlace => return,
                    Put::AsNew => "The picture being drawn on was gone, so the drawing is back as a new one",
                    Put::Gone => "The picture being drawn on went away",
                }
            }
            None => {
                log::error!("a pad could not be put into its slide");
                self.pads_away.unsaved.push(e);
                self.pads_away.failed = Some(Instant::now());
                "Could not save the drawing into the slide yet — it is kept, and tried again"
            }
        };
        self.toast = Some((msg.to_string(), Instant::now()));
    }

    /// Put `png`, the pad's pixels if anything was drawn, and its paper
    /// into its slide, one undo step there. What became of it and the
    /// bytes its picture has now; `None` if it could not be done.
    fn pad_write(&mut self, e: &PadEdit, png: Option<Arc<Vec<u8>>>) -> Option<(Put, Option<Arc<Vec<u8>>>)> {
        let there = self.canvases.slide_by_id(e.slide).and_then(|c| bytes_at(c, e.key, e.at));
        if png.is_none() && !e.paper_changed {
            return Some((if there.is_some() { Put::InPlace } else { Put::Gone }, there));
        }
        let drawn = png.clone().map(|p| (p, e.session.size()));
        let put = self.canvases.edit_slide_by_id(e.slide, |c| pad::put_back(c, e.key, e.at, &e.original, drawn, e.paper, e.grain))?;
        Some((put, png.or(there)))
    }

    /// The brush the tool draws with on a pad (`erase`: Ctrl is held), and
    /// its full radius in screen points.
    fn pad_brush(&self, erase: bool) -> (Brush, f32) {
        let tool = &self.ws.tool;
        // The tool's size is on screen: a diameter, the eraser's a radius.
        if erase || tool.kind == ToolKind::Eraser {
            (Brush::Eraser, tool.size.max(2.0))
        } else {
            (Brush::of_style(tool.style), tool.size * 0.5)
        }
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
        if !self.ws.pad.is_open() {
            return false;
        }
        // Lasso erase draws its loop as off a pad (`ActiveTool`); the
        // shape it closes comes back through `pad_flush`.
        if !erase && self.ws.tool.kind == ToolKind::LassoErase {
            return false;
        }
        if let PenEvent::Down(s) = ev {
            let frame = self.ws.pad.edit.as_ref().map(|e| e.frame).or(self.ws.pad.opening.as_ref().map(|o| o.frame));
            if !frame.is_some_and(|f| f.contains(s.pos)) {
                self.close_pad(false);
                self.ws.pad.swallow = true;
                return true;
            }
        }
        if let Some(o) = self.ws.pad.opening.as_mut() {
            o.held.push((ev, erase));
            return true;
        }
        let (brush, on_screen) = self.pad_brush(erase);
        let brush_grain = self.config.pad_brush_grain.get(brush);
        let paper_grain = self.config.pad_grain;
        let zoom = self.canvases.active().zoom.max(1e-3);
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
                e.end_stroke();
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
        if matches!(ev, PenEvent::Up(_)) {
            // The slide gets the pixels when the pad is put away, not now.
            e.end_stroke();
        }
        true
    }

    /// Draw this frame's stamps (after the pen and mouse were handed
    /// out). An airbrush held still keeps spraying; a lasso closed over
    /// the pad rubs out what it covers, and the brush is back.
    pub(super) fn pad_flush(&mut self, ctx: &egui::Context) {
        // One closed over a pad still being opened waits for it.
        if self.ws.pad.opening.is_some() {
            return;
        }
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
        if let Some(walk) = e.walk.as_ref() {
            e.session.set_tail(walk.tail());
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
        if !self.ws.pad.is_open() || ctx.wants_keyboard_input() {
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
            // Another key in the same frame acts right after this.
            if acted(ctx, &[]) {
                self.finish_pads();
            }
        }
    }

    /// Give the open pad paper `p` (straight RGBA, alpha its opacity), in
    /// its slide at once. `remember` keeps it for the next new pad.
    fn set_pad_paper(&mut self, p: [u8; 4], remember: bool) {
        let Some(e) = self.ws.pad.edit.as_mut() else { return };
        e.paper = Some(p);
        e.paper_changed = true;
        let (key, hint) = (e.key, e.at);
        self.canvases.edit_slide_by_id(e.slide, |c| {
            let Some([li, si]) = find(c, key, hint) else { return };
            let l = &mut c.layers[li];
            if let Shape::Raster { paper, .. } = &mut l.shapes[si] {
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
        let (key, hint) = (e.key, e.at);
        self.canvases.edit_slide_by_id(e.slide, |c| {
            let Some([li, si]) = find(c, key, hint) else { return };
            let l = &mut c.layers[li];
            if let Shape::Raster { grain, .. } = &mut l.shapes[si] {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::pad::Stamp;

    fn drawn_on() -> Session {
        let mut s = Session::new(vec![0; 64 * 48 * 4], 64, 48, true).expect("opens");
        s.begin(Brush::Pen, [200, 30, 10, 255], None);
        s.push(&[Stamp { c: [20.0, 20.0], r: 5.0, flow: 1.0 }]);
        s
    }

    /// A pad put away gives the same picture whether its pixels are waited
    /// for or come in over the frames.
    #[test]
    fn a_pads_pixels_come_in_without_waiting_for_them() {
        if pad_gpu::tests::gpu().is_none() {
            return;
        }
        let mut s = drawn_on();
        let size = s.size();
        let Step::Ready(Some(waited)) = Step::Reading(s.start_read().unwrap()).finish(size) else { panic!("read") };
        let px = image::load_from_memory(&waited).unwrap().to_rgba8();
        assert_eq!(px.get_pixel(20, 20).0, [200, 30, 10, 255]);

        let mut step = Step::Reading(s.start_read().unwrap());
        let started = Instant::now();
        while !step.is_done() {
            assert!(started.elapsed() < Duration::from_secs(20), "it comes");
            step.advance(size);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(step, Step::Ready(Some(png)) if png == waited));

        // Cut short with the PNG being made: waited for, not made twice
        // and not lost.
        let r = s.start_read().unwrap();
        r.wait();
        let mut step = Step::Reading(r);
        step.advance(size);
        assert!(!matches!(step, Step::Reading(_) | Step::Failed));
        assert!(matches!(step.finish(size), Step::Ready(Some(png)) if png == waited));
        pad_gpu::free_texture(s.texture_id());
    }

    #[test]
    fn a_thread_that_gave_nothing_is_a_failed_step_not_an_empty_pad() {
        let (tx, rx) = mpsc::channel();
        drop(tx);
        let mut step = Step::Encoding(rx);
        step.advance([1, 1]);
        assert!(matches!(step, Step::Failed));
        let (tx, rx) = mpsc::channel();
        tx.send(None).unwrap();
        assert!(matches!(Step::Encoding(rx).finish([1, 1]), Step::Failed));
        // Nothing drawn is not a failure.
        assert!(matches!(Step::Ready(None).finish([1, 1]), Step::Ready(None)));
    }

    #[test]
    fn a_key_or_press_waits_for_a_pad_on_its_way_but_not_the_esc_that_closed_it() {
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        let button = |pressed| egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let after = |events: Vec<egui::Event>| {
            let ctx = egui::Context::default();
            let mut got = false;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| got = acted(ctx, &[]));
            got
        };
        for e in [key(egui::Key::Z, true), button(true), egui::Event::Copy, egui::Event::Paste("x".into())] {
            assert!(after(vec![e.clone()]), "{e:?}");
        }
        for e in [key(egui::Key::Escape, true), key(egui::Key::Z, false), button(false), egui::Event::PointerMoved(egui::Pos2::ZERO)] {
            assert!(!after(vec![e.clone()]), "{e:?}");
        }
    }

    /// An old white pad is lifted off its paper as it is read, a picture
    /// is not.
    #[test]
    fn a_picture_is_read_for_drawing_on() {
        if pad_gpu::tests::gpu().is_none() {
            return;
        }
        let white = pad::encode_png(&image::RgbaImage::from_pixel(40, 30, image::Rgba([255; 4]))).unwrap();
        let shape = |png: Vec<u8>| Shape::Raster {
            pos: [0.0, 0.0],
            size: [40.0, 30.0],
            png: Arc::new(png),
            px_size: [40, 30],
            color: pad::WHITE,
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
            paper: None,
            grain: None,
        };
        for old in [true, false] {
            let o = read_picture(&shape(white.clone()), old, false).unwrap();
            assert_eq!(o.lifted, old);
            let mut s = o.picture.show().unwrap();
            let px = s.start_read().map(|r| (r.wait(), r.into_pixels().unwrap())).unwrap().1;
            assert_eq!(px[3], if old { 0 } else { 255 });
            pad_gpu::free_texture(s.texture_id());
        }
        assert!(read_picture(&shape(vec![1, 2, 3]), false, false).is_err());
    }
}
