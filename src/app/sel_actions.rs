//! Selection commands from keys: delete, duplicate, copy / cut / paste (objects and pictures
//! from other apps), order, pin.

use super::*;

/// More text than this is cut from a pasted label, so a stray paste of a
/// whole document does not make a label too big to draw.
pub(super) const LABEL_MAX_CHARS: usize = 20_000;

impl OnScreenNotesApp {
    /// Run one Select-tool command against the current selection.
    pub(super) fn apply_sel_action(&mut self, action: SelAction, canvas_rect: egui::Rect, pixels_per_point: f32) {
        // One nudge so a copy does not sit exactly on its original. Kept
        // constant on screen, so it is divided by the zoom.
        let step = 16.0 / self.canvases.active().zoom.max(1e-3);
        let sel = self.ws.tool.select.sel.clone();
        let has_selection = self.ws.tool.kind == crate::tools::ToolKind::Select && !sel.is_empty();
        match action {
            // Deleting picked pins unpins them; their objects stay. In the
            // pins window ink picked with them goes too, as its own step.
            SelAction::Delete if !self.ws.pin_tool.selected.is_empty() => {
                self.unpin_picked_pins();
                if has_selection {
                    self.request_objects_delete(sel.strokes, sel.shapes);
                }
            }
            SelAction::TogglePin if !self.ws.pin_tool.selected.is_empty() && !has_selection => self.unpin_picked_pins(),
            SelAction::TogglePin if has_selection => self.toggle_pin_selection(),
            // Picked pins go in front or behind the others, with any ink
            // picked with them (one step).
            SelAction::ToFront | SelAction::ToBack if !self.ws.pin_tool.selected.is_empty() => {
                self.order_with_pins(matches!(action, SelAction::ToFront));
            }
            // A large selection asks first (`app::confirm::BIG_DELETE`).
            SelAction::Delete if has_selection => self.request_objects_delete(sel.strokes, sel.shapes),
            SelAction::Duplicate if has_selection => {
                let (strokes, shapes) = self.selected_objects();
                self.insert_and_select(strokes, shapes, [step, step]);
            }
            SelAction::CopyToNewSlide if has_selection => self.copy_selection_to_new_slide(),
            SelAction::ToFront | SelAction::ToBack if has_selection => {
                let to_front = matches!(action, SelAction::ToFront);
                let c = self.canvases.active_mut();
                let li = c.active_layer;
                self.ws.tool.select.sel = c.reorder_objects(li, &sel.strokes, &sel.shapes, to_front);
            }
            SelAction::Copy | SelAction::Cut if has_selection => {
                self.obj_clipboard = self.selected_objects();
                self.paste_count = 0;
                // Only labels: their words go on the OS clipboard, to
                // paste as text anywhere. Anything else: a marker, so a
                // later paste knows this copy is newer than whatever
                // another app put there before, and a picture of it.
                self.clip_text = crate::clipboard::text_of(&self.obj_clipboard.0, &self.obj_clipboard.1);
                let text = self.clip_text.as_deref().unwrap_or(CLIP_MARKER);
                match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)) {
                    Ok(()) => {}
                    Err(e) => log::warn!("could not mark the clipboard: {e}"),
                }
                #[cfg(target_os = "windows")]
                if self.clip_text.is_none() {
                    self.copy_image_to_clipboard(pixels_per_point);
                }
                if matches!(action, SelAction::Cut) {
                    let c = self.canvases.active_mut();
                    let li = c.active_layer;
                    c.delete_objects(li, &sel.strokes, &sel.shapes);
                    self.ws.tool.select.sel.clear();
                }
            }
            SelAction::PasteObjects => self.paste_objects(step, canvas_rect),
            SelAction::PasteImage => self.paste_clipboard_image(canvas_rect, pixels_per_point, step),
            SelAction::PasteText(text) => self.paste_text_label(&text, canvas_rect),
            // A selection command with nothing selected.
            _ => {}
        }
        self.ws.tool.select.rebind(self.canvases.active_index(), self.canvases.active());
    }

    /// Paste the in-app clipboard's objects, each paste a step further
    /// along so repeated pastes fan out. A copy holding pictures, GIFs
    /// or videos goes beside a selected one instead, sized to match, as
    /// the settings ask (`beside_selection`).
    pub(super) fn paste_objects(&mut self, step: f32, canvas_rect: egui::Rect) {
        let media = self.obj_clipboard.1
            .iter()
            .filter(|s| s.media_type().is_some())
            .map(crate::canvas::canvas::shape_bounds)
            .reduce(union_box);
        if let Some((a, b)) = media.and_then(|m| self.beside_selection(m, canvas_rect)) {
            let (mut strokes, mut shapes) = self.obj_clipboard.clone();
            strokes.iter_mut().for_each(|s| s.transform(a, b));
            shapes.iter_mut().for_each(|s| s.transform(a, b));
            self.insert_and_select(strokes, shapes, [0.0, 0.0]);
            return;
        }
        self.paste_count += 1;
        let d = step * self.paste_count as f32;
        let (strokes, shapes) = self.obj_clipboard.clone();
        self.insert_and_select(strokes, shapes, [d, d]);
    }

    /// Put the objects just copied on the OS clipboard as a picture too,
    /// for pasting into other apps (see `crate::clipboard`). Built on a
    /// thread: decoding and encoding a big picture takes a moment, and
    /// until it lands the clipboard holds the text marker. Windows only:
    /// elsewhere pasting an image raises no event the app can catch
    /// (`platform::paste_chord_down`), and in-app paste needs the marker.
    #[cfg(target_os = "windows")]
    pub(super) fn copy_image_to_clipboard(&self, pixels_per_point: f32) {
        let (strokes, shapes) = self.obj_clipboard.clone();
        let zoom = self.canvases.active().zoom;
        let frames = self.media.current_frames();
        let media_dir = crate::persistence::paths::media_dir().ok();
        let mark = std::sync::Arc::clone(&self.clip_image);
        *mark.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let spawned = std::thread::Builder::new().name("osn-copy-image".into()).spawn(move || {
            let Some(img) = crate::clipboard::image_of(strokes, shapes, zoom, pixels_per_point, &frames, media_dir.as_deref()) else {
                return;
            };
            let (w, h) = (img.width() as usize, img.height() as usize);
            let bytes = img.into_raw();
            let Ok(mut cb) = arboard::Clipboard::new() else { return };
            // Whatever the user copied elsewhere in the meantime wins.
            if cb.get_text().ok().as_deref() != Some(CLIP_MARKER) {
                return;
            }
            // Marked first, so a paste right after the image lands
            // already knows it.
            let fp = crate::clipboard::fingerprint(w, h, &bytes);
            *mark.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp);
            let image = arboard::ImageData { width: w, height: h, bytes: std::borrow::Cow::Owned(bytes) };
            if let Err(e) = cb.set_image(image) {
                log::warn!("could not put the copy on the clipboard as a picture: {e}");
                *mark.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        });
        if let Err(e) = spawned {
            log::warn!("could not start copying a picture: {e}");
        }
    }

    /// The box of the picture, GIF or video new ones go beside, of
    /// `shapes` on layer `li` of `canvas` (`tools::beside::anchor`).
    fn media_anchor(&self, canvas: &crate::canvas::canvas::Canvas, li: usize, shapes: &[usize]) -> Option<[f32; 4]> {
        let layer = canvas.layers.get(li)?;
        // In paint order, so a stack goes on the topmost selected one.
        let mut picked = shapes.to_vec();
        picked.sort_unstable();
        let boxes = picked.into_iter().filter_map(|i| media_box(layer.shapes.get(i)?));
        crate::tools::beside::anchor(boxes, self.config.beside_side, self.config.beside_wrap)
    }

    /// The selected picture, GIF or video new ones go beside; `None` when
    /// none is selected.
    pub(super) fn selected_anchor(&self) -> Option<[f32; 4]> {
        if self.ws.tool.kind != crate::tools::ToolKind::Select {
            return None;
        }
        let c = self.canvases.active();
        self.media_anchor(c, c.active_layer, &self.ws.tool.select.sel.shapes)
    }

    /// How new objects whose pictures, GIFs and videos span `incoming` (a
    /// canvas box) are sized and placed beside the selected picture, GIF
    /// or video, as the settings ask (`tools::beside`): the `(a, b)` that
    /// `Shape::transform` / `Stroke::transform` take. `None` when that is
    /// off or no such object is selected: new objects then come in as
    /// they always did.
    pub(super) fn beside_selection(&mut self, incoming: [f32; 4], canvas_rect: egui::Rect) -> Option<(f32, [f32; 2])> {
        let anchor = self.selected_anchor()?;
        self.place_beside(self.canvases.active_index(), anchor, incoming, canvas_rect)
    }

    /// `beside_selection` for something sent to slide `slide`, open or
    /// not: beside what is selected there (in a slide window, if not
    /// here), else where the slide remembers pictures go on from
    /// (`tools::beside::Landing`).
    pub(super) fn beside_sent(&mut self, slide: usize, incoming: [f32; 4], canvas_rect: egui::Rect) -> Option<(f32, [f32; 2])> {
        let c = self.canvases.slide(slide)?;
        let windows = self.slide_windows.iter().filter_map(|s| s.ws.as_ref());
        let picked = std::iter::once(&self.ws).chain(windows).find_map(|ws| {
            let select = (ws.tool.kind == crate::tools::ToolKind::Select).then_some(&ws.tool.select)?;
            self.media_anchor(c, select.picked_on(slide, c)?, &select.sel.shapes)
        });
        let anchor = picked.or_else(|| c.landing.spot(&media_boxes(c)))?;
        self.place_beside(slide, anchor, incoming, canvas_rect)
    }

    fn place_beside(&mut self, slide: usize, anchor: [f32; 4], incoming: [f32; 4], canvas_rect: egui::Rect) -> Option<(f32, [f32; 2])> {
        let c = self.canvases.slide(slide)?;
        let zoom = c.zoom.max(1e-3);
        let boxes = media_boxes(c);
        let view = [-c.pan[0] / zoom, -c.pan[1] / zoom, (canvas_rect.width() - c.pan[0]) / zoom, (canvas_rect.height() - c.pan[1]) / zoom];
        let rows = if self.config.beside_wrap { self.canvases.landing_mut(slide).map(|l| l.rows_view(view, anchor)) } else { None };
        crate::tools::beside::place(incoming, anchor, self.config.beside_fit, self.config.beside_side, rows, &boxes, 1.0 / zoom)
    }

    /// Before the selection is checked against what it was made on
    /// (`SelectState::sync`): the slide it is dropped from because the
    /// window goes to another slide, layer or tool remembers where it was,
    /// so pictures sent there later go on from it. One let go of on
    /// purpose is forgotten.
    pub(super) fn keep_landing(&mut self, selecting: bool) {
        let slide = self.canvases.active_index();
        if self.ws.tool.select.let_go() {
            if let Some(l) = self.canvases.landing_mut(slide) {
                l.forget();
            }
        }
        let Some((from, li)) = self.ws.tool.select.leaving(selecting, slide, |i| self.canvases.slide(i)) else { return };
        let spot = self.canvases.slide(from).and_then(|c| self.media_anchor(c, li, &self.ws.tool.select.sel.shapes));
        if let (Some(spot), Some(l)) = (spot, self.canvases.landing_mut(from)) {
            l.note(spot);
        }
    }

    /// Paste text from the clipboard as a new label in the middle of the
    /// view: at the size the Text tool's labels show at on screen, in the
    /// pen colour, boxed when the Text tool boxes its labels. Lines wider
    /// than most of the view are wrapped at spaces. Selected once placed.
    /// A picture on the clipboard as well wins: it pastes as a picture
    /// (`paste_clipboard_image`), as before.
    pub(super) fn paste_text_label(&mut self, text: &str, canvas_rect: egui::Rect) {
        if arboard::Clipboard::new().and_then(|mut cb| cb.get_image()).is_ok() {
            return;
        }
        let (pan, zoom) = {
            let c = self.canvases.active();
            (c.pan, c.zoom.max(1e-3))
        };
        let Some((label, cut)) = self.text_label(text, canvas_rect, pan, zoom, Vec::new()) else { return };
        self.insert_and_select(Vec::new(), vec![label], [0.0, 0.0]);
        let said = if cut { format!("Text pasted as a label (its first {LABEL_MAX_CHARS} characters)") } else { "Text pasted as a label".to_string() };
        self.toast = Some((said, std::time::Instant::now()));
    }

    /// `text` as a new label in the middle of a slide's view (`pan`,
    /// `zoom`), as `paste_text_label` makes it, tagged `tags`; and whether
    /// the text was cut (`LABEL_MAX_CHARS`). `None` when nothing is left
    /// of the text.
    pub(super) fn text_label(&self, text: &str, canvas_rect: egui::Rect, pan: [f32; 2], zoom: f32, tags: Vec<String>) -> Option<(crate::canvas::shape::Shape, bool)> {
        let mut text = crate::interaction::pasted_text(text.trim());
        if text.is_empty() {
            return None;
        }
        let cut = text.chars().count() > LABEL_MAX_CHARS;
        if cut {
            text = text.chars().take(LABEL_MAX_CHARS).collect();
        }
        let zoom = zoom.max(1e-3);
        let tool = &self.ws.tool;
        let font_size = tool.label_font_size() / zoom;
        let text = crate::canvas::shape::wrap_label_text(&text, font_size, canvas_rect.width() / zoom * 0.6);
        let [w, h] = crate::canvas::shape::text_extent(&text, font_size);
        let center = [(canvas_rect.width() * 0.5 - pan[0]) / zoom, (canvas_rect.height() * 0.5 - pan[1]) / zoom];
        let label = crate::canvas::shape::Shape::Text {
            pos: [center[0] - w * 0.5, center[1] - h * 0.5],
            content: text,
            font_size,
            color: tool.color,
            rotation: 0.0,
            pin: 0,
            background: tool.text_box.then(|| crate::canvas::shape::auto_text_box(tool.color)),
            group: 0,
            tags,
            turn: 0.0,
            anchor: 0,
            link: 0,
            page: String::new(),
        };
        Some((label, cut))
    }

    /// Paste an image from the OS clipboard onto the active layer as an
    /// image object, centred in the view at its natural on-screen size
    /// (shrunk to fit if it is larger than the view), or beside the
    /// selected picture, GIF or video at its size (`beside_selection`).
    /// Silently does nothing when the clipboard holds no image. The
    /// picture of an in-app copy pastes as the objects it was made from
    /// instead.
    pub(super) fn paste_clipboard_image(&mut self, canvas_rect: egui::Rect, pixels_per_point: f32, step: f32) {
        let img = match arboard::Clipboard::new().and_then(|mut cb| cb.get_image()) {
            Ok(img) => img,
            Err(_) => return,
        };
        let own = *self.clip_image.lock().unwrap_or_else(|e| e.into_inner());
        if own.is_some() && own == Some(crate::clipboard::fingerprint(img.width, img.height, &img.bytes)) {
            self.paste_objects(step, canvas_rect);
            return;
        }
        let (w, h) = (img.width as u32, img.height as u32);
        let Some(rgba) = image::RgbaImage::from_raw(w, h, img.bytes.into_owned()) else { return };
        if w == 0 || h == 0 { return; }
        let mut png: Vec<u8> = Vec::new();
        if let Err(e) = rgba.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png) {
            log::warn!("could not encode pasted image: {e}");
            return;
        }
        let (pan, zoom) = {
            let c = self.canvases.active();
            (c.pan, c.zoom.max(1e-3))
        };
        // Natural size: one image pixel per physical screen pixel.
        let ppp = pixels_per_point.max(0.01);
        let mut size = [w as f32 / ppp / zoom, h as f32 / ppp / zoom];
        let view = [canvas_rect.width() / zoom, canvas_rect.height() / zoom];
        let fit = (view[0] * 0.9 / size[0]).min(view[1] * 0.9 / size[1]).min(1.0);
        if fit > 0.0 {
            size = [size[0] * fit, size[1] * fit];
        }
        let center = [
            (canvas_rect.width() * 0.5 - pan[0]) / zoom,
            (canvas_rect.height() * 0.5 - pan[1]) / zoom,
        ];
        let mut shape = crate::canvas::shape::Shape::Raster {
            pos: [center[0] - size[0] * 0.5, center[1] - size[1] * 0.5],
            size,
            png: std::sync::Arc::new(png),
            px_size: [w, h],
            color: [0, 0, 0, 0],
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
        if let Some((a, b)) = self.beside_selection(crate::canvas::canvas::shape_bounds(&shape), canvas_rect) {
            shape.transform(a, b);
        }
        self.insert_and_select(Vec::new(), vec![shape], [0.0, 0.0]);
        self.toast = Some(("Image pasted onto the active layer".to_string(), std::time::Instant::now()));
        // Already on a slide? Ringed if so (`app::dup_check`).
        self.dup_watch_selection();
    }
}

/// The box `s` fills, if it is a picture, GIF or video.
fn media_box(s: &crate::canvas::shape::Shape) -> Option<[f32; 4]> {
    s.media_type().map(|_| crate::canvas::canvas::shape_bounds(s))
}

/// The boxes of the pictures, GIFs and videos on `c`'s active layer,
/// where new ones are put.
fn media_boxes(c: &crate::canvas::canvas::Canvas) -> Vec<[f32; 4]> {
    c.layers.get(c.active_layer).map(|l| l.shapes.iter().filter_map(media_box).collect()).unwrap_or_default()
}
