//! Geometric shapes the user can place on the canvas.
//!
//! Unlike `Stroke` (a list of arbitrary samples), a `Shape` is a *closed*
//! geometric primitive whose appearance is computed from a few control
//! points. This makes shapes cheap to store and easy to manipulate.

use crate::canvas::affine::Affine;
use crate::canvas::arrow::ArrowRoute;
use crate::canvas::portal::Portal;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::sync::Arc;

/// How the outline of a Rect or Ellipse is rendered.
///
/// `DashedAnimated` produces a marching-ants stroke: the dash phase
/// advances every frame from a wall-clock reading, which makes the
/// dashes appear to crawl along the outline. Useful for highlighting
/// "this is the area I'm talking about" during live demos. The
/// pattern is stateless (no per-shape phase stored), so the same
/// outline picked up from disk picks up animation the moment it is
/// rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BorderStyle {
    /// Regular continuous outline (existing look).
    #[default]
    Solid,
    /// Marching-ants animated dashes.
    DashedAnimated,
}

/// What a `Shape::Raster` holds. The eraser treats the two differently:
/// a fill is ink the user laid down and expects to rub out, an image is
/// a picture they are annotating over and expect to survive erasing the
/// ink on top of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RasterKind {
    /// Flood-fill sticker (every raster saved before this field existed).
    #[default]
    Fill,
    /// Captured or pasted picture.
    Image,
}

pub(crate) fn is_zero(v: &f32) -> bool { *v == 0.0 }
fn is_fill(k: &RasterKind) -> bool { *k == RasterKind::Fill }
fn is_false(v: &bool) -> bool { !*v }
pub(crate) fn is_unpinned(v: &u64) -> bool { *v == 0 }
pub(crate) fn is_ungrouped(v: &u64) -> bool { *v == 0 }
pub(crate) fn is_unlinked(v: &u64) -> bool { *v == 0 }
pub(crate) fn is_unanchored(v: &u64) -> bool { *v == 0 }

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    /// A plain unrotated rectangle from `a` to `b`.
    pub(crate) fn rect(a: [f32; 2], b: [f32; 2]) -> Shape {
        Shape::Rect { a, b, color: [0; 4], stroke_width: 2.0, border: BorderStyle::Solid, filled: false, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 }
    }
}

/// Tags as typed: separated by spaces or commas (a tag is one word;
/// `walk-cycle` joins two), a leading `#` dropped, empty ones left out,
/// and each once (case aside), the first spelling kept, in the order
/// given.
pub fn parse_tags(typed: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in typed.split(|c: char| c == ',' || c.is_whitespace()) {
        let tag = raw.trim_start_matches('#').to_string();
        if !tag.is_empty() && !out.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) {
            out.push(tag);
        }
    }
    out
}

/// A group id no group has: time-seeded at the first call, then
/// counting up, so ids made in different runs do not meet either.
pub fn fresh_group_id() -> u64 {
    static NEXT: std::sync::OnceLock<std::sync::atomic::AtomicU64> = std::sync::OnceLock::new();
    let next = NEXT.get_or_init(|| {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        std::sync::atomic::AtomicU64::new(seed.max(1))
    });
    next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What a media picture plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    /// Animated GIF, decoded in-process.
    Gif,
    /// Video file, decoded by an `ffmpeg` child process.
    Video,
}

/// The kinds of media object the media filter tells apart. Runtime
/// only; never saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaType {
    Picture,
    Gif,
    Video,
}

impl MediaType {
    pub const ALL: [MediaType; 3] = [MediaType::Picture, MediaType::Gif, MediaType::Video];
}

/// Stream facts measured at import, so the control bar can show the
/// length and frame count before a player has started.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MediaMeta {
    /// Frame rate as `num / den`. `[0, 1]` for GIFs, whose frames each
    /// carry their own delay.
    pub frame_rate: [u32; 2],
    /// Number of frames (an estimate for videos that do not record it).
    pub frames: u32,
    /// Length in seconds.
    pub duration: f64,
    /// Display size in pixels, after any rotation the file asks for.
    pub size: [u32; 2],
}

/// Hands out `MediaRef::id`s. Ids are runtime-only, so a counter that
/// restarts with the app is all they need.
static NEXT_MEDIA_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A new, never-used `MediaRef::id`.
pub fn fresh_media_id() -> u64 {
    NEXT_MEDIA_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The video or animated GIF behind a media picture. The file itself is
/// a copy kept in the app's `media/` folder; the slide stores only its
/// name, so slide files stay small.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    /// File name inside `persistence::paths::media_dir()`, named after a
    /// hash of the contents (`"<16 hex digits>.<ext>"`).
    pub file: String,
    pub kind: MediaKind,
    /// Name of the file the user inserted, for messages.
    #[serde(default)]
    pub source_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<MediaMeta>,
    /// Key of this object's player while the app runs. Not saved: every
    /// load mints fresh ids. Clones (undo snapshots, the transform
    /// preview) keep it, so they show the same playback; a duplicate
    /// gets a new one in `insert_and_select` and plays on its own.
    #[serde(skip, default = "fresh_media_id")]
    pub id: u64,
}

/// A picture whose full-size pixels live in a file in the app's
/// `media/` folder instead of in the slide. Pictures from PureRef boards
/// are stored this way: a board can hold hundreds, and inline they
/// would make the slide file huge. `Raster::png` is then a small
/// preview (PNG, or JPEG when opaque: every reader sniffs the format) —
/// what thumbnails draw, what shows while the file loads, and all that
/// app builds from before this field existed can show.
///
/// The file is often the picture's original, shared by every crop of
/// it: `crop` and `mirror` say what part of it this shape shows, and are
/// applied when it is loaded rather than baked into a copy.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PictureRef {
    /// File name inside `persistence::paths::media_dir()`, named after a
    /// hash of the contents (`"<16 hex digits>.<ext>"`).
    pub file: String,
    /// Pixel size of what the shape shows: the crop's, or the file's.
    pub size: [u32; 2],
    /// `[x, y, width, height]` in the file's pixels; `None` = all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
    /// Shown flipped left to right (after cropping).
    #[serde(default, skip_serializing_if = "is_false")]
    pub mirror: bool,
}

impl PictureRef {
    /// What the shape shows of the file's decoded pixels, scaled so its
    /// long side is at most `max_side` (never up).
    pub fn view(&self, img: &image::RgbaImage, max_side: u32) -> image::RgbaImage {
        use image::GenericImageView;
        let (iw, ih) = img.dimensions();
        if iw == 0 || ih == 0 {
            return img.clone();
        }
        let [x, y, w, h] = self.crop.unwrap_or([0, 0, iw, ih]);
        // A crop the file is too small for (it was replaced) is clamped.
        let (x, y) = (x.min(iw.saturating_sub(1)), y.min(ih.saturating_sub(1)));
        let (w, h) = (w.clamp(1, iw - x), h.clamp(1, ih - y));
        let part = img.view(x, y, w, h);
        let long = w.max(h);
        let mut out = if long > max_side {
            let s = f64::from(max_side) / f64::from(long);
            let (tw, th) = (((f64::from(w) * s).round() as u32).max(1), ((f64::from(h) * s).round() as u32).max(1));
            image::imageops::thumbnail(&*part, tw, th)
        } else {
            part.to_image()
        };
        if self.mirror {
            image::imageops::flip_horizontal_in_place(&mut out);
        }
        out
    }
}

/// Oriented bounding box: a rectangle of half-extents `half` centred on
/// `center` and turned by `angle` radians (clockwise on screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obb {
    pub center: [f32; 2],
    pub half: [f32; 2],
    pub angle: f32,
}

impl Obb {
    /// Canvas point → this box's own frame (origin at the centre, axes
    /// along its sides).
    pub fn to_local(self, p: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.angle.sin_cos();
        let d = [p[0] - self.center[0], p[1] - self.center[1]];
        [c * d[0] + s * d[1], -s * d[0] + c * d[1]]
    }

    /// Inverse of `to_local`: a point in this box's own frame → canvas.
    pub fn to_canvas(self, q: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.angle.sin_cos();
        [
            self.center[0] + c * q[0] - s * q[1],
            self.center[1] + s * q[0] + c * q[1],
        ]
    }

    /// Corners in canvas coords: top-left, top-right, bottom-right,
    /// bottom-left of the unrotated box.
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let [hw, hh] = self.half;
        [
            self.to_canvas([-hw, -hh]),
            self.to_canvas([hw, -hh]),
            self.to_canvas([hw, hh]),
            self.to_canvas([-hw, hh]),
        ]
    }

    /// Axis-aligned box `[x0, y0, x1, y1]` enclosing this one.
    pub fn aabb(&self) -> [f32; 4] {
        let cs = self.corners();
        let mut bb = [cs[0][0], cs[0][1], cs[0][0], cs[0][1]];
        for p in &cs[1..] {
            bb[0] = bb[0].min(p[0]);
            bb[1] = bb[1].min(p[1]);
            bb[2] = bb[2].max(p[0]);
            bb[3] = bb[3].max(p[1]);
        }
        bb
    }
}

/// `[width, height]` of a text label: its widest line measured in the
/// font labels are drawn in, and `1.25 × font_size` per line, as they
/// are painted. So the label's frame, the area that picks it and its box
/// end where its text does.
pub fn text_extent(content: &str, font_size: f32) -> [f32; 2] {
    let mut lines = 0usize;
    let mut widest = 0.0_f32;
    for l in content.split('\n') {
        lines += 1;
        widest = widest.max(line_width_per_size(l));
    }
    [
        (font_size * widest).max(font_size * 0.25),
        (font_size * 1.25 * lines.max(1) as f32).max(font_size),
    ]
}

/// How wide one line of a label is per unit of font size. Labels are
/// drawn in the "handwritten" family, which is egui's own proportional
/// chain (`ui::theme::install_fonts`), so the same fonts lay the line out
/// here, once per line text; it is remembered after that. Width grows
/// with the size in step, give or take the rounding to pixels.
fn line_width_per_size(line: &str) -> f32 {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static WIDTHS: OnceLock<Mutex<HashMap<String, f32>>> = OnceLock::new();
    if line.is_empty() {
        return 0.0;
    }
    let widths = WIDTHS.get_or_init(Default::default);
    if let Some(&w) = widths.lock().unwrap_or_else(|e| e.into_inner()).get(line) {
        return w;
    }
    let fonts = label_fonts();
    let w = label_line(line).size().x / LABEL_REF_SIZE;
    let mut widths = widths.lock().unwrap_or_else(|e| e.into_inner());
    // Text typed into a label is measured at every step; let the old
    // ones go now and then, here and in the fonts' own layout cache.
    if widths.len() >= 4096 {
        widths.clear();
        fonts.begin_pass(1.0, LABEL_ATLAS_SIDE);
        fonts.begin_pass(1.0, LABEL_ATLAS_SIDE);
    }
    widths.insert(line.to_owned(), w);
    w
}

/// `text` broken at spaces so no line of a label at `font_size` is wider
/// than `max_width`; its own line breaks stay, and a word longer than
/// that stays whole on its line.
pub fn wrap_label_text(text: &str, font_size: f32, max_width: f32) -> String {
    let fits = |s: &str| line_width_per_size(s) * font_size <= max_width;
    let wrap = |line: &str| {
        if fits(line) {
            return line.to_owned();
        }
        let mut out = String::new();
        let mut row = String::new();
        for word in line.split(' ') {
            let longer = if row.is_empty() { word.to_owned() } else { format!("{row} {word}") };
            if row.is_empty() || fits(&longer) {
                row = longer;
            } else {
                out.push_str(&row);
                out.push('\n');
                row = word.to_owned();
            }
        }
        out.push_str(&row);
        out
    };
    text.split('\n').map(wrap).collect::<Vec<_>>().join("\n")
}

/// The size label lines are laid out at for measuring.
const LABEL_REF_SIZE: f32 = 64.0;
const LABEL_ATLAS_SIDE: usize = 8192;

/// egui's own fonts, which labels are painted in, for measuring them
/// away from any frame.
fn label_fonts() -> &'static egui::epaint::text::Fonts {
    static FONTS: std::sync::OnceLock<egui::epaint::text::Fonts> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| egui::epaint::text::Fonts::new(1.0, LABEL_ATLAS_SIDE, egui::FontDefinitions::default()))
}

/// One label line laid out at `LABEL_REF_SIZE`.
fn label_line(line: &str) -> std::sync::Arc<egui::Galley> {
    label_fonts().layout_no_wrap(line.to_owned(), egui::FontId::proportional(LABEL_REF_SIZE), egui::Color32::WHITE)
}

/// How far along one line of a label, at `font_size`, the caret sits
/// before its `chars`-th character.
pub fn line_caret_x(line: &str, chars: usize, font_size: f32) -> f32 {
    if chars == 0 || line.is_empty() {
        return 0.0;
    }
    let ccursor = egui::epaint::text::cursor::CCursor::new(chars);
    label_line(line).pos_from_ccursor(ccursor).min.x / LABEL_REF_SIZE * font_size
}

/// Which character boundary of one line of a label, at `font_size`, is
/// nearest `x` along it: the caret goes there on a click.
pub fn line_char_at(line: &str, x: f32, font_size: f32) -> usize {
    if line.is_empty() {
        return 0;
    }
    let at = egui::vec2(x / font_size.max(1e-3) * LABEL_REF_SIZE, 0.0);
    label_line(line).cursor_from_pos(at).ccursor.index.min(line.chars().count())
}

/// The old coarse `[width, height]` of a text label: `0.6 × font_size`
/// per character of its longest line, `1.25 × font_size` per line. Kept
/// for placing PureRef notes, which were imported and are matched up
/// again on a resync by this measure.
pub fn estimated_text_extent(content: &str, font_size: f32) -> [f32; 2] {
    let mut lines = 0usize;
    let mut max_chars = 0usize;
    for l in content.split('\n') {
        lines += 1;
        max_chars = max_chars.max(l.chars().count());
    }
    [
        (font_size * 0.6 * max_chars.max(1) as f32).max(font_size),
        (font_size * 1.25 * lines.max(1) as f32).max(font_size),
    ]
}

/// Space between a text label and the edge of its box, `[across, down]`,
/// for text `font_size` tall.
pub fn text_box_pad(font_size: f32) -> [f32; 2] {
    [font_size * 0.35, font_size * 0.18]
}

/// The disc of a circle that leads to another slide: the UI's dark glass.
pub const PORTAL_DISC: [u8; 4] = [20, 20, 21, 245];

/// Box colour that keeps text of colour `text` readable: a dark box
/// behind light text, a light one behind dark text.
pub fn auto_text_box(text: [u8; 4]) -> [u8; 4] {
    let [r, g, b, _] = text.map(|c| f32::from(c) / 255.0);
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if luma > 0.5 { [24, 24, 28, 215] } else { [250, 250, 247, 230] }
}

/// All shape variants live in one enum so a Canvas can store them in a single
/// `Vec<Shape>` without trait objects (which complicate serde).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Shape {
    /// Axis-aligned rectangle defined by two opposite corners.
    Rect {
        a: [f32; 2],
        b: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        /// Outline style. `#[serde(default)]` keeps RON files written
        /// before this field existed loading as plain `Solid`.
        #[serde(default)]
        border: BorderStyle,
        /// Filled solid with its colour, not just outlined. A plain
        /// outline is not written, so older files load and save as they
        /// were.
        #[serde(default, skip_serializing_if = "is_false")]
        filled: bool,
        /// Turn about the shape's centre, radians, clockwise on screen.
        /// `#[serde(default)]` loads every shape saved before rotation
        /// existed as unrotated; a zero is not written back, so an
        /// untouched shape keeps its old on-disk form.
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation: f32,
        /// Id of the pin that keeps this shape on screen, or 0. See
        /// `canvas::pins`. Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// What arrows attached to this object know it by
        /// (`arrow::Bind::obj`), or 0 while none is. Set the first
        /// time one is attached (`Canvas::add_arrow`); a zero is not
        /// written.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
    },
    /// Ellipse defined by its bounding rectangle (corners `a` and `b`).
    Ellipse {
        a: [f32; 2],
        b: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        /// Outline style. `#[serde(default)]` keeps old files loading
        /// as solid-outlined ellipses.
        #[serde(default)]
        border: BorderStyle,
        /// Same as `Rect::filled`.
        #[serde(default, skip_serializing_if = "is_false")]
        filled: bool,
        /// Same meaning and save behaviour as `Rect::rotation`.
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation: f32,
        /// Same as `Rect::pin`.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// Same as `Rect::anchor`.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
        /// One of a pair of circles that join two slides, or `None` for a
        /// plain ellipse, which is saved as ellipses always were.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        portal: Option<Box<Portal>>,
    },
    /// Straight line from `a` to `b`.
    Line {
        a: [f32; 2],
        b: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        /// Outline style. `#[serde(default)]` keeps RON files written
        /// before this field existed loading as plain `Solid`. The
        /// only producer today is the Line shape tool; ruler-mode
        /// snap still commits a `Stroke` so its line is unaffected.
        #[serde(default)]
        border: BorderStyle,
        /// Same as `Rect::pin`.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// Same as `Rect::anchor`.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
    },
    /// Arrow from `a` to `b`. Arrowhead is drawn at `b`. Only the
    /// shaft honours `border`; the head stays solid so the
    /// direction reads cleanly even when the shaft is dashed.
    Arrow {
        a: [f32; 2],
        b: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        #[serde(default)]
        border: BorderStyle,
        /// Same as `Rect::pin`.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// Same as `Rect::anchor`.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
        /// What the arrow is attached to and how it runs there
        /// (`canvas::arrow`). `None` for a plain straight arrow that
        /// holds on to nothing, and not written then, so it keeps its
        /// old on-disk form. A build from before this field shows the
        /// arrow straight from `a` to `b`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<Box<ArrowRoute>>,
    },
    /// Free-floating text label anchored at `pos` (top-left of the
    /// first line's baseline box). Lines are split on `\n`. Rendered
    /// in egui's default proportional font at `font_size` (canvas-local
    /// logical pixels). Screenshots of canvases containing Text shapes
    /// do not yet render the text glyphs (tiny-skia has no font
    /// rasteriser); the on-screen render is the source of truth until
    /// we bundle a font + fontdue.
    Text {
        pos: [f32; 2],
        content: String,
        font_size: f32,
        color: [u8; 4],
        /// Turn about `pos` (not the centre — the label's real size is
        /// only known at paint time, and `pos` is the pivot egui's text
        /// rotation uses). Radians, clockwise on screen.
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation: f32,
        /// Same as `Rect::pin`.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// Same as `Rect::anchor`.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
        /// Colour of the rounded box drawn behind the text, if it has
        /// one (`text_box_pad` around it). Not written when unset, so a
        /// plain label keeps its old on-disk form.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<[u8; 4]>,
        /// The PureRef board item this label is (`BoardLink::items`), or
        /// 0. Copies are not linked. A zero is not written.
        #[serde(default, skip_serializing_if = "is_unlinked")]
        link: u64,
        /// The web page the text came from (sent from the browser), for
        /// "Open the page"; empty for none, and then not written.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        page: String,
    },
    /// Raster sticker — a PNG-backed image dropped at `pos` with
    /// canvas-local `size`. Produced by the flood-fill tool (which
    /// rasterises the click region), by the lasso screen capture, and
    /// by pasting an image.
    Raster {
        /// Top-left canvas-local position.
        pos: [f32; 2],
        /// Logical canvas-local width / height.
        size: [f32; 2],
        /// PNG-encoded bytes. Transparent outside the filled region.
        /// Shared, so cloning a shape (transform preview, undo
        /// snapshots, duplicate) never copies the image. Serialises
        /// exactly as the plain byte list it replaced.
        png: Arc<Vec<u8>>,
        /// Physical-pixel dimensions of the PNG image.
        px_size: [u32; 2],
        /// Cached colour for tinting helpers / hit-testing. The
        /// PNG itself already carries pixel colour; this is only
        /// the "primary" fill colour so the eraser / hit-test can
        /// reason about it without decoding.
        color: [u8; 4],
        /// Turn about the image's centre; see `Rect::rotation`.
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation: f32,
        /// Shown mirrored left to right in its own frame (before
        /// `rotation`); a top-to-bottom flip is this plus a half turn.
        /// Applied as it is drawn — texture coordinates on screen, a
        /// mirrored transform off screen — so flipping makes no new
        /// pixels and works for videos and GIFs alike. On top of any
        /// `PictureRef::mirror`, which is part of what the file shows.
        #[serde(default, skip_serializing_if = "is_false")]
        flip: bool,
        /// Fill sticker or picture. Defaults to `Fill`, which is what
        /// every raster saved before this field existed is.
        #[serde(default, skip_serializing_if = "is_fill")]
        kind: RasterKind,
        /// Set when the picture plays a video or animated GIF. `png` is
        /// then a small poster frame: thumbnails, flood fill and
        /// screenshots without a live frame draw it, and app builds
        /// from before this field existed load the slide and show it
        /// as a still image. `kind` is always `Image`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media: Option<Box<MediaRef>>,
        /// Set when the full-size picture is a file in the media folder;
        /// `png` is then a small preview. Together with `media` it is the
        /// video's or GIF's poster that is kept there: such an object is
        /// known by its video or GIF, never by this file (two clips can
        /// open on the same black frame).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture: Option<Box<PictureRef>>,
        /// Same as `Rect::pin`.
        #[serde(default, skip_serializing_if = "is_unpinned")]
        pin: u64,
        /// Group the shape is in (`Canvas::set_group`), or 0: grouped
        /// objects select, move and arrange as one. Like `pin`, a zero
        /// is not written.
        #[serde(default, skip_serializing_if = "is_ungrouped")]
        group: u64,
        /// Words find (Ctrl+F) knows the shape by (`Canvas::set_tags`).
        /// None are not written.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        /// How far the shape has been turned along with the rest of a
        /// selection (radians, clockwise on screen): the selection frame
        /// of objects that share a turn is turned by it (`Affine::turn`).
        /// Like `rotation`, a zero is not written.
        #[serde(default, skip_serializing_if = "is_zero")]
        turn: f32,
        /// Same as `Rect::anchor`.
        #[serde(default, skip_serializing_if = "is_unanchored")]
        anchor: u64,
        /// Same as `Text::link`.
        #[serde(default, skip_serializing_if = "is_unlinked")]
        link: u64,
        /// Paper drawn behind the pixels, straight RGBA (alpha is its
        /// opacity): a drawing pad's (`canvas::pad`), whose pixels hold
        /// only the ink, so the paper's colour and opacity can change.
        /// `None` for every other picture, and not written then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paper: Option<[u8; 4]>,
        /// The grain on a drawing pad's paper (`canvas::grain`), drawn
        /// over the paper and under the pixels. `None` for no grain, and
        /// for every picture that is not a pad; not written then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grain: Option<crate::canvas::grain::Grain>,
    },
}

impl Shape {
    /// The PureRef board item this shape is (`BoardLink::items`); 0 when
    /// it is none, as every drawn shape is.
    pub fn link(&self) -> u64 {
        match self {
            Shape::Text { link, .. } | Shape::Raster { link, .. } => *link,
            _ => 0,
        }
    }

    /// Link the shape to a board item, or (0) unlink it. Drawn shapes
    /// cannot be linked; they are left alone.
    pub fn set_link(&mut self, id: u64) {
        if let Shape::Text { link, .. } | Shape::Raster { link, .. } = self {
            *link = id;
        }
    }

    /// Color accessor — useful for "highlight selected shape" rendering.
    #[allow(dead_code)]
    pub fn color(&self) -> [u8; 4] {
        match self {
            Shape::Rect    { color, .. } => *color,
            Shape::Ellipse { color, .. } => *color,
            Shape::Line    { color, .. } => *color,
            Shape::Arrow   { color, .. } => *color,
            Shape::Text    { color, .. } => *color,
            Shape::Raster  { color, .. } => *color,
        }
    }

    /// Id of the pin keeping this shape on screen; 0 when unpinned.
    pub fn pin(&self) -> u64 {
        match self {
            Shape::Rect    { pin, .. }
            | Shape::Ellipse { pin, .. }
            | Shape::Line    { pin, .. }
            | Shape::Arrow   { pin, .. }
            | Shape::Text    { pin, .. }
            | Shape::Raster  { pin, .. } => *pin,
        }
    }

    pub fn set_pin(&mut self, id: u64) {
        match self {
            Shape::Rect    { pin, .. }
            | Shape::Ellipse { pin, .. }
            | Shape::Line    { pin, .. }
            | Shape::Arrow   { pin, .. }
            | Shape::Text    { pin, .. }
            | Shape::Raster  { pin, .. } => *pin = id,
        }
    }

    /// Id of the group this shape is in; 0 when it is in none.
    pub fn group(&self) -> u64 {
        match self {
            Shape::Rect    { group, .. }
            | Shape::Ellipse { group, .. }
            | Shape::Line    { group, .. }
            | Shape::Arrow   { group, .. }
            | Shape::Text    { group, .. }
            | Shape::Raster  { group, .. } => *group,
        }
    }

    pub fn set_group(&mut self, id: u64) {
        match self {
            Shape::Rect    { group, .. }
            | Shape::Ellipse { group, .. }
            | Shape::Line    { group, .. }
            | Shape::Arrow   { group, .. }
            | Shape::Text    { group, .. }
            | Shape::Raster  { group, .. } => *group = id,
        }
    }

    /// The words find knows this shape by.
    pub fn tags(&self) -> &[String] {
        match self {
            Shape::Rect    { tags, .. }
            | Shape::Ellipse { tags, .. }
            | Shape::Line    { tags, .. }
            | Shape::Arrow   { tags, .. }
            | Shape::Text    { tags, .. }
            | Shape::Raster  { tags, .. } => tags,
        }
    }

    pub fn set_tags(&mut self, to: &[String]) {
        match self {
            Shape::Rect    { tags, .. }
            | Shape::Ellipse { tags, .. }
            | Shape::Line    { tags, .. }
            | Shape::Arrow   { tags, .. }
            | Shape::Text    { tags, .. }
            | Shape::Raster  { tags, .. } => *tags = to.to_vec(),
        }
    }

    /// How far the shape has been turned with a selection; see `turn`.
    pub fn turn(&self) -> f32 {
        match self {
            Shape::Rect    { turn, .. }
            | Shape::Ellipse { turn, .. }
            | Shape::Line    { turn, .. }
            | Shape::Arrow   { turn, .. }
            | Shape::Text    { turn, .. }
            | Shape::Raster  { turn, .. } => *turn,
        }
    }

    pub fn set_turn(&mut self, to: f32) {
        match self {
            Shape::Rect    { turn, .. }
            | Shape::Ellipse { turn, .. }
            | Shape::Line    { turn, .. }
            | Shape::Arrow   { turn, .. }
            | Shape::Text    { turn, .. }
            | Shape::Raster  { turn, .. } => *turn = to,
        }
    }

    /// The id arrows attached to this shape know it by; 0 when none is.
    pub fn anchor(&self) -> u64 {
        match self {
            Shape::Rect    { anchor, .. }
            | Shape::Ellipse { anchor, .. }
            | Shape::Line    { anchor, .. }
            | Shape::Arrow   { anchor, .. }
            | Shape::Text    { anchor, .. }
            | Shape::Raster  { anchor, .. } => *anchor,
        }
    }

    pub fn set_anchor(&mut self, id: u64) {
        match self {
            Shape::Rect    { anchor, .. }
            | Shape::Ellipse { anchor, .. }
            | Shape::Line    { anchor, .. }
            | Shape::Arrow   { anchor, .. }
            | Shape::Text    { anchor, .. }
            | Shape::Raster  { anchor, .. } => *anchor = id,
        }
    }

    /// What an arrow is attached to and how it runs; `None` for a plain
    /// straight arrow and every other shape.
    pub fn route(&self) -> Option<&ArrowRoute> {
        match self {
            Shape::Arrow { route, .. } => route.as_deref(),
            _ => None,
        }
    }

    pub fn route_mut(&mut self) -> Option<&mut ArrowRoute> {
        match self {
            Shape::Arrow { route, .. } => route.as_deref_mut(),
            _ => None,
        }
    }

    /// What joins this circle to one on another slide; `None` for every
    /// other shape.
    pub fn portal(&self) -> Option<&Portal> {
        match self {
            Shape::Ellipse { portal, .. } => portal.as_deref(),
            _ => None,
        }
    }

    pub fn portal_mut(&mut self) -> Option<&mut Portal> {
        match self {
            Shape::Ellipse { portal, .. } => portal.as_deref_mut(),
            _ => None,
        }
    }

    /// Does nothing to a shape that is no ellipse.
    pub fn set_portal(&mut self, to: Option<Portal>) {
        if let Shape::Ellipse { portal, .. } = self {
            *portal = to.map(Box::new);
        }
    }

    /// The line an arrow is drawn along, start to tip; `None` for other
    /// shapes. Straight from `a` to `b` while its route has not been
    /// worked out (`Canvas::settle_arrows`).
    pub fn arrow_line(&self) -> Option<Cow<'_, [[f32; 2]]>> {
        let Shape::Arrow { a, b, route, .. } = self else { return None };
        Some(match route {
            Some(r) if r.path.len() >= 2 => Cow::Borrowed(&r.path[..]),
            _ => Cow::Owned(vec![*a, *b]),
        })
    }

    /// The media this shape plays, if it is a video or GIF picture.
    pub fn media(&self) -> Option<&MediaRef> {
        match self {
            Shape::Raster { media: Some(m), .. } => Some(m),
            _ => None,
        }
    }

    /// Picture, GIF or video — what the media filter and Arrange's
    /// "group by type" sort by. Fill stickers and drawn shapes are none.
    pub fn media_type(&self) -> Option<MediaType> {
        match self {
            Shape::Raster { media: Some(m), .. } => Some(match m.kind {
                MediaKind::Gif => MediaType::Gif,
                MediaKind::Video => MediaType::Video,
            }),
            Shape::Raster { kind: RasterKind::Image, .. } => Some(MediaType::Picture),
            _ => None,
        }
    }

    /// Whether the shape moves by itself on screen — a marching-ants
    /// border — so the view has to keep repainting while it shows. One
    /// with no size (a click with the tool once made these) has no dashes
    /// to march: it drew nothing, yet kept the view repainting at the
    /// display's rate for good.
    pub fn animates(&self) -> bool {
        match self {
            Shape::Rect { a, b, border: BorderStyle::DashedAnimated, .. }
            | Shape::Ellipse { a, b, border: BorderStyle::DashedAnimated, .. }
            | Shape::Line { a, b, border: BorderStyle::DashedAnimated, .. }
            | Shape::Arrow { a, b, border: BorderStyle::DashedAnimated, .. } => a != b,
            _ => false,
        }
    }

    /// The media-folder files this shape needs: a video or GIF, and the
    /// full-size pixels of a stored picture or poster. Media cleanup
    /// keeps every file some shape still names.
    pub fn media_files(&self) -> impl Iterator<Item = &str> {
        let (media, picture) = match self {
            Shape::Raster { media, picture, .. } => (media.as_deref(), picture.as_deref()),
            _ => (None, None),
        };
        media.map(|m| m.file.as_str()).into_iter().chain(picture.map(|p| p.file.as_str()))
    }

    /// Shift this shape by `d` canvas-local pixels. Control points move;
    /// sizes, colours and stroke widths do not.
    pub fn translate(&mut self, d: [f32; 2]) {
        let shift = |p: &mut [f32; 2]| {
            p[0] += d[0];
            p[1] += d[1];
        };
        match self {
            Shape::Rect    { a, b, .. }
            | Shape::Ellipse { a, b, .. }
            | Shape::Line    { a, b, .. } => {
                shift(a);
                shift(b);
            }
            Shape::Arrow { a, b, route, .. } => {
                shift(a);
                shift(b);
                if let Some(r) = route {
                    r.path.iter_mut().for_each(shift);
                }
            }
            Shape::Text   { pos, .. } => shift(pos),
            Shape::Raster { pos, .. } => shift(pos),
        }
    }

    /// Apply the similarity transform `p → a * p + b` in canvas-local
    /// pixels. Unlike `translate`, everything with a length scales:
    /// stroke widths, font sizes, and the raster sticker's canvas-local
    /// extent — so a scaled shape keeps its proportions instead of
    /// growing a relatively heavier outline as it shrinks.
    ///
    /// `Raster::px_size` is left alone: it describes the PNG payload,
    /// not the canvas footprint, and the renderer stretches the decoded
    /// bytes into `size`.
    pub fn transform(&mut self, a: f32, b: [f32; 2]) {
        let map = |p: &mut [f32; 2]| {
            p[0] = a * p[0] + b[0];
            p[1] = a * p[1] + b[1];
        };
        match self {
            Shape::Rect    { a: p, b: q, stroke_width, .. }
            | Shape::Ellipse { a: p, b: q, stroke_width, .. }
            | Shape::Line    { a: p, b: q, stroke_width, .. } => {
                map(p);
                map(q);
                *stroke_width *= a;
            }
            Shape::Arrow { a: p, b: q, stroke_width, route, .. } => {
                if let Some(r) = route {
                    r.apply_affine(&Affine { a, b: 0.0, c: 0.0, d: a, tx: b[0], ty: b[1] }, *p, *q);
                }
                map(p);
                map(q);
                *stroke_width *= a;
            }
            Shape::Text { pos, font_size, .. } => {
                map(pos);
                *font_size *= a;
            }
            Shape::Raster { pos, size, .. } => {
                map(pos);
                size[0] *= a;
                size[1] *= a;
            }
        }
    }

    /// Recolour and / or re-width the shape from the toolbar. `width` is
    /// the pen-size slider value: outline width for the drawn shapes,
    /// and — through the same `× 3` rule the Text tool uses when a label
    /// is first placed — the font size for text. Rasters carry their
    /// colours in the PNG and are left alone.
    pub fn restyle(&mut self, color: Option<[u8; 4]>, width: Option<f32>) {
        match self {
            Shape::Rect    { color: c, stroke_width, .. }
            | Shape::Ellipse { color: c, stroke_width, .. }
            | Shape::Line    { color: c, stroke_width, .. }
            | Shape::Arrow   { color: c, stroke_width, .. } => {
                if let Some(new) = color { *c = new; }
                if let Some(w) = width { *stroke_width = w; }
            }
            Shape::Text { color: c, font_size, background, .. } => {
                if let Some(new) = color {
                    // A box picked to go with the old colour follows the
                    // new one, so the text stays readable; a box of any
                    // other colour (a PureRef note's) is left as it is.
                    if *background == Some(auto_text_box(*c)) {
                        *background = Some(auto_text_box(new));
                    }
                    *c = new;
                }
                if let Some(w) = width { *font_size = (w.max(6.0) * 3.0).clamp(12.0, 240.0); }
            }
            Shape::Raster { .. } => {}
        }
    }

    /// The shape's own oriented box, without stroke padding. Lines and
    /// arrows have no orientation of their own, so theirs is the
    /// axis-aligned box around the two end points, or around the whole
    /// line of an arrow that is not straight.
    pub fn obb(&self) -> Obb {
        match self {
            Shape::Arrow { route: Some(r), .. } if r.path.len() > 2 => {
                let (mut lo, mut hi) = (r.path[0], r.path[0]);
                for p in &r.path {
                    lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                    hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                }
                Obb {
                    center: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5],
                    half: [(hi[0] - lo[0]) * 0.5, (hi[1] - lo[1]) * 0.5],
                    angle: 0.0,
                }
            }
            Shape::Rect { a, b, rotation, .. } | Shape::Ellipse { a, b, rotation, .. } => Obb {
                center: [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5],
                half: [(b[0] - a[0]).abs() * 0.5, (b[1] - a[1]).abs() * 0.5],
                angle: *rotation,
            },
            Shape::Line { a, b, .. } | Shape::Arrow { a, b, .. } => Obb {
                center: [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5],
                half: [(b[0] - a[0]).abs() * 0.5, (b[1] - a[1]).abs() * 0.5],
                angle: 0.0,
            },
            Shape::Raster { pos, size, rotation, .. } => Obb {
                center: [pos[0] + size[0] * 0.5, pos[1] + size[1] * 0.5],
                half: [size[0].abs() * 0.5, size[1].abs() * 0.5],
                angle: *rotation,
            },
            Shape::Text { pos, content, font_size, rotation, background, .. } => {
                let [w, h] = text_extent(content, *font_size);
                let (s, c) = rotation.sin_cos();
                // A box reaches past the text by the same amount on
                // every side, so it widens the frame about one centre.
                let pad = if background.is_some() { text_box_pad(*font_size) } else { [0.0, 0.0] };
                // The label turns about `pos`, so its centre swings
                // around that corner.
                Obb {
                    center: [
                        pos[0] + c * w * 0.5 - s * h * 0.5,
                        pos[1] + s * w * 0.5 + c * h * 0.5,
                    ],
                    half: [w * 0.5 + pad[0], h * 0.5 + pad[1]],
                    angle: *rotation,
                }
            }
        }
    }

    /// Apply an affine transform. Lines and arrows map their end points.
    /// The box-like shapes cannot hold a general affine, so they take
    /// the transform apart instead: the centre is mapped, the new
    /// rotation is where the box's own x-axis ends up, and each
    /// half-extent scales by how much its axis was stretched. That is
    /// exact for every transform the Select tool produces — a rotation,
    /// a uniform scale, or a stretch along the box's own sides.
    ///
    /// A mirroring transform (a flip) cannot turn a box into a box by
    /// rotation alone. A rectangle or ellipse looks the same either way
    /// round, so it takes the turn that reads closest to upright; a
    /// picture toggles `flip`; a text label keeps reading left to right
    /// and only its box is mirrored into place.
    ///
    /// Stroke widths and font sizes scale by `Affine::linear_scale`.
    pub fn apply_affine(&mut self, m: &Affine) {
        let turn = m.turn(self.turn());
        self.set_turn(turn);
        let s = m.linear_scale();
        let mirrored = m.a * m.d - m.b * m.c < 0.0;
        let len = |v: [f32; 2]| (v[0] * v[0] + v[1] * v[1]).sqrt();
        // Of the box's mapped x-axis `u` and its opposite, the turn that
        // points more to the right — for a box that looks the same
        // either way round.
        let upright = |u: [f32; 2]| if u[0] >= 0.0 { u[1].atan2(u[0]) } else { (-u[1]).atan2(-u[0]) };
        // Maps a box given as (centre, half-extents, rotation).
        let map_box = |center: [f32; 2], half: [f32; 2], rotation: f32| {
            let (sin, cos) = rotation.sin_cos();
            let u = m.apply_vec([cos, sin]);
            let v = m.apply_vec([-sin, cos]);
            let turn = if mirrored { upright(u) } else { u[1].atan2(u[0]) };
            (m.apply(center), [half[0] * len(u), half[1] * len(v)], turn)
        };
        match self {
            Shape::Arrow { a, b, stroke_width, route, .. } => {
                if let Some(r) = route {
                    r.apply_affine(m, *a, *b);
                }
                *a = m.apply(*a);
                *b = m.apply(*b);
                *stroke_width *= s;
            }
            Shape::Line { a, b, stroke_width, .. } => {
                *a = m.apply(*a);
                *b = m.apply(*b);
                *stroke_width *= s;
            }
            Shape::Rect { a, b, stroke_width, rotation, .. }
            | Shape::Ellipse { a, b, stroke_width, rotation, .. } => {
                let center = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                let half = [(b[0] - a[0]).abs() * 0.5, (b[1] - a[1]).abs() * 0.5];
                let (c, h, r) = map_box(center, half, *rotation);
                *a = [c[0] - h[0], c[1] - h[1]];
                *b = [c[0] + h[0], c[1] + h[1]];
                *rotation = r;
                *stroke_width *= s;
            }
            Shape::Raster { pos, size, rotation, flip, .. } => {
                let center = [pos[0] + size[0] * 0.5, pos[1] + size[1] * 0.5];
                let half = [size[0].abs() * 0.5, size[1].abs() * 0.5];
                let (c, h, _) = map_box(center, half, *rotation);
                let (sin, cos) = rotation.sin_cos();
                let u = m.apply_vec([cos, sin]);
                // Mirrored, the picture's own x-axis (flipped once more)
                // now runs along -u.
                *rotation = if mirrored { (-u[1]).atan2(-u[0]) } else { u[1].atan2(u[0]) };
                *flip ^= mirrored;
                *pos = [c[0] - h[0], c[1] - h[1]];
                *size = [h[0] * 2.0, h[1] * 2.0];
            }
            Shape::Text { .. } if mirrored => {
                // Text never reads backwards: the label's box lands where
                // the mirror puts it, turned the way that still reads
                // left to right.
                let center = m.apply(self.obb().center);
                let Shape::Text { pos, content, font_size, rotation, .. } = self else { unreachable!() };
                let (sin, cos) = rotation.sin_cos();
                let u = m.apply_vec([cos, sin]);
                let v = m.apply_vec([-sin, cos]);
                *rotation = upright(u);
                *font_size *= len(v);
                let [w, h] = text_extent(content, *font_size);
                let (rs, rc) = rotation.sin_cos();
                *pos = [
                    center[0] - rc * w * 0.5 + rs * h * 0.5,
                    center[1] - rs * w * 0.5 - rc * h * 0.5,
                ];
            }
            Shape::Text { pos, font_size, rotation, .. } => {
                let (sin, cos) = rotation.sin_cos();
                let u = m.apply_vec([cos, sin]);
                let v = m.apply_vec([-sin, cos]);
                *pos = m.apply(*pos);
                *rotation = u[1].atan2(u[0]);
                // One font size covers both axes; the line-height axis
                // is the one the user reads the size from.
                *font_size *= len(v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(a: [f32; 2], b: [f32; 2]) -> Shape {
        Shape::Rect { a, b, color: [0; 4], stroke_width: 2.0, border: BorderStyle::Solid, filled: false, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 }
    }

    #[test]
    fn shapes_saved_before_rotation_existed_still_load() {
        let old = "Rect(a:(1.0,2.0),b:(5.0,8.0),color:(1,2,3,255),stroke_width:3.0)";
        match ron::from_str::<Shape>(old).unwrap() {
            Shape::Rect { rotation, border, .. } => {
                assert_eq!(rotation, 0.0);
                assert_eq!(border, BorderStyle::Solid);
            }
            other => panic!("{other:?}"),
        }
        let old = "Text(pos:(1.0,2.0),content:\"hi\",font_size:18.0,color:(1,2,3,255))";
        assert!(matches!(ron::from_str::<Shape>(old).unwrap(), Shape::Text { rotation, .. } if rotation == 0.0));
        let old = "Raster(pos:(0.0,0.0),size:(2.0,2.0),png:[1,2,3],px_size:(2,2),color:(9,9,9,255))";
        match ron::from_str::<Shape>(old).unwrap() {
            Shape::Raster { png, rotation, kind, .. } => {
                assert_eq!(*png, vec![1u8, 2, 3]);
                assert_eq!(rotation, 0.0);
                assert_eq!(kind, RasterKind::Fill);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn untouched_shapes_serialise_without_the_new_fields() {
        let text = ron::to_string(&rect([0.0, 0.0], [4.0, 4.0])).unwrap();
        assert!(!text.contains("rotation"), "{text}");
        let raster = Shape::Raster {
            pos: [0.0, 0.0], size: [1.0, 1.0], png: Arc::new(vec![7]), px_size: [1, 1],
            color: [0; 4], rotation: 0.0, kind: RasterKind::Fill, media: None,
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
        let text = ron::to_string(&raster).unwrap();
        assert!(!text.contains("rotation") && !text.contains("kind") && !text.contains("media"), "{text}");
    }

    #[test]
    fn rotation_and_kind_round_trip() {
        let raster = Shape::Raster {
            pos: [3.0, 4.0], size: [10.0, 6.0], png: Arc::new(vec![7, 8]), px_size: [2, 1],
            color: [0; 4], rotation: 0.5, kind: RasterKind::Image, media: None,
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
        let back: Shape = ron::from_str(&ron::to_string(&raster).unwrap()).unwrap();
        assert!(matches!(back, Shape::Raster { rotation, kind: RasterKind::Image, .. } if (rotation - 0.5).abs() < 1e-6));
    }

    fn media_raster() -> Shape {
        Shape::Raster {
            pos: [3.0, 4.0], size: [10.0, 6.0], png: Arc::new(vec![7, 8]), px_size: [2, 1],
            color: [0; 4], rotation: 0.0, kind: RasterKind::Image,
            media: Some(Box::new(MediaRef {
                file: "0123456789abcdef.mp4".into(),
                kind: MediaKind::Video,
                source_name: "clip.mp4".into(),
                meta: Some(MediaMeta { frame_rate: [30000, 1001], frames: 300, duration: 10.01, size: [1920, 1080] }),
                id: fresh_media_id(),
            })),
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
        }
    }

    #[test]
    fn media_round_trips_without_its_runtime_id() {
        let shape = media_raster();
        let text = ron::to_string(&shape).unwrap();
        assert!(!text.contains("id:"), "{text}");
        let back: Shape = ron::from_str(&text).unwrap();
        let (a, b) = (shape.media().unwrap(), back.media().unwrap());
        assert_eq!((&a.file, a.kind, &a.source_name, a.meta), (&b.file, b.kind, &b.source_name, b.meta));
        // A load mints a fresh id rather than reusing a saved one.
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn builds_without_media_load_slides_that_have_it() {
        // The `Raster` variant as it was before `media` existed. ron
        // skips fields a type does not know, so an older build opens a
        // slide with a video on it and shows the poster frame.
        #[derive(Deserialize)]
        #[allow(dead_code)]
        enum OldShape {
            Raster {
                pos: [f32; 2],
                size: [f32; 2],
                png: Vec<u8>,
                px_size: [u32; 2],
                color: [u8; 4],
                #[serde(default)]
                rotation: f32,
                #[serde(default)]
                kind: RasterKind,
            },
        }
        let text = ron::to_string(&media_raster()).unwrap();
        let old: OldShape = ron::from_str(&text).unwrap();
        let OldShape::Raster { png, kind, .. } = old;
        assert_eq!((png, kind), (vec![7, 8], RasterKind::Image));
    }

    fn stored_picture(crop: Option<[u32; 4]>, mirror: bool) -> Shape {
        Shape::Raster {
            pos: [3.0, 4.0], size: [10.0, 6.0], png: Arc::new(vec![7, 8]), px_size: [2, 1],
            color: [0; 4], rotation: 0.0, kind: RasterKind::Image, media: None,
            picture: Some(Box::new(PictureRef { file: "0123456789abcdef.jpg".into(), size: [400, 300], crop, mirror })),
            pin: 0,
            flip: false,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            paper: None,
            grain: None,
        }
    }

    #[test]
    fn stored_pictures_round_trip_and_leave_other_rasters_alone() {
        let plain = ron::to_string(&media_raster()).unwrap();
        assert!(!plain.contains("picture"), "{plain}");
        let whole = ron::to_string(&stored_picture(None, false)).unwrap();
        assert!(!whole.contains("crop") && !whole.contains("mirror"), "{whole}");
        let shape = stored_picture(Some([1, 2, 3, 4]), true);
        let back: Shape = ron::from_str(&ron::to_string(&shape).unwrap()).unwrap();
        assert_eq!(back.media_files().collect::<Vec<_>>(), ["0123456789abcdef.jpg"], "slide-delete cleanup sees the file");
        assert!(back.media().is_none(), "nothing to play");
        let Shape::Raster { picture: Some(p), .. } = back else { panic!("picture lost") };
        assert_eq!((p.size, p.crop, p.mirror), ([400, 300], Some([1, 2, 3, 4]), true));
        // A build from before `picture` existed opens it and shows the
        // preview (the same old variant the media test uses).
        #[derive(Deserialize)]
        #[allow(dead_code)]
        enum OldShape {
            Raster { pos: [f32; 2], size: [f32; 2], png: Vec<u8>, px_size: [u32; 2], color: [u8; 4] },
        }
        let OldShape::Raster { png, .. } = ron::from_str(&ron::to_string(&shape).unwrap()).unwrap();
        assert_eq!(png, vec![7, 8]);
    }

    #[test]
    fn a_picture_view_crops_mirrors_and_shrinks() {
        let img = image::RgbaImage::from_fn(8, 4, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let p = PictureRef { file: String::new(), size: [4, 2], crop: Some([2, 1, 4, 2]), mirror: true };
        let v = p.view(&img, u32::MAX);
        assert_eq!(v.dimensions(), (4, 2));
        // Columns 2..6 of rows 1..3, right to left.
        assert_eq!((v.get_pixel(0, 0).0[0], v.get_pixel(3, 0).0[0], v.get_pixel(0, 1).0[1]), (5, 2, 2));
        let whole = PictureRef { crop: None, mirror: false, ..p.clone() };
        assert_eq!(whole.view(&img, 4).dimensions(), (4, 2), "shrunk to the long side asked for");
        // A crop past the file's edge (the file changed) is clamped.
        let past = PictureRef { crop: Some([6, 3, 10, 10]), ..p };
        assert_eq!(past.view(&img, u32::MAX).dimensions(), (2, 1));
    }

    #[test]
    fn rotating_a_rect_keeps_its_size_and_sets_the_angle() {
        let mut r = rect([0.0, 0.0], [10.0, 4.0]);
        r.apply_affine(&Affine::rotate_about([5.0, 2.0], 0.7));
        let o = r.obb();
        assert!((o.center[0] - 5.0).abs() < 1e-3 && (o.center[1] - 2.0).abs() < 1e-3);
        assert!((o.half[0] - 5.0).abs() < 1e-3 && (o.half[1] - 2.0).abs() < 1e-3);
        assert!((o.angle - 0.7).abs() < 1e-4);
    }

    #[test]
    fn translate_and_scale_leave_rotation_at_exactly_zero() {
        // Unrotated shapes must stay on the unrotated render path.
        let mut r = rect([0.0, 0.0], [10.0, 4.0]);
        r.apply_affine(&Affine::translate([3.0, -2.0]).then(Affine::scale_about([1.0, 1.0], 2.0, 0.5)));
        assert!(matches!(r, Shape::Rect { rotation, .. } if rotation == 0.0));
    }

    #[test]
    fn a_transform_followed_by_its_inverse_restores_the_shape() {
        let mut r = rect([2.0, 3.0], [12.0, 9.0]);
        let pivot = [40.0, -7.0];
        r.apply_affine(&Affine::rotate_about(pivot, 1.1));
        r.apply_affine(&Affine::scale_about(pivot, 2.0, 2.0));
        r.apply_affine(&Affine::scale_about(pivot, 0.5, 0.5));
        r.apply_affine(&Affine::rotate_about(pivot, -1.1));
        match r {
            Shape::Rect { a, b, stroke_width, rotation, .. } => {
                assert!((a[0] - 2.0).abs() < 1e-2 && (a[1] - 3.0).abs() < 1e-2, "{a:?}");
                assert!((b[0] - 12.0).abs() < 1e-2 && (b[1] - 9.0).abs() < 1e-2, "{b:?}");
                assert!((stroke_width - 2.0).abs() < 1e-3);
                assert!(rotation.abs() < 1e-4);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stretching_a_rotated_box_along_its_own_side_keeps_it_a_box() {
        // Stretch ×3 along the box's local x-axis, as a side handle does.
        let mut r = rect([0.0, 0.0], [10.0, 4.0]);
        let angle = 0.6;
        r.apply_affine(&Affine::rotate_about([5.0, 2.0], angle));
        let stretch = Affine::rotate_about([5.0, 2.0], -angle)
            .then(Affine::scale_about([5.0, 2.0], 3.0, 1.0))
            .then(Affine::rotate_about([5.0, 2.0], angle));
        r.apply_affine(&stretch);
        let o = r.obb();
        assert!((o.half[0] - 15.0).abs() < 1e-2 && (o.half[1] - 2.0).abs() < 1e-2, "{o:?}");
        assert!((o.angle - angle).abs() < 1e-4);
    }

    #[test]
    fn text_turns_about_its_anchor() {
        let mut t = Shape::Text { pos: [10.0, 10.0], content: "ab".into(), font_size: 20.0, color: [0; 4], rotation: 0.0, pin: 0, background: None, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, link: 0, page: String::new() };
        t.apply_affine(&Affine::rotate_about([10.0, 10.0], 0.3).then(Affine::scale_about([10.0, 10.0], 2.0, 2.0)));
        assert!(matches!(t, Shape::Text { pos, font_size, rotation, .. }
            if (pos[0] - 10.0).abs() < 1e-3 && (font_size - 40.0).abs() < 1e-2 && (rotation - 0.3).abs() < 1e-4));
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    /// Where the picture's own top-left pixel ends up on the canvas.
    fn first_pixel(s: &Shape) -> [f32; 2] {
        let Shape::Raster { flip, .. } = s else { panic!() };
        let o = s.obb();
        o.to_canvas([if *flip { o.half[0] } else { -o.half[0] }, -o.half[1]])
    }

    #[test]
    fn flipping_a_picture_mirrors_what_it_shows_in_place() {
        let mut p = stored_picture(None, false);
        let mid = p.obb().center;
        // Left to right: same box, the first pixel now top-right.
        p.apply_affine(&Affine::scale_about(mid, -1.0, 1.0));
        let Shape::Raster { pos, size, rotation, flip, .. } = &p else { panic!() };
        assert!(*flip && rotation.abs() < 1e-5, "{rotation}");
        assert!(near(*pos, [3.0, 4.0]) && near(*size, [10.0, 6.0]));
        assert!(near(first_pixel(&p), [13.0, 4.0]));
        // Back again is where it started.
        p.apply_affine(&Affine::scale_about(mid, -1.0, 1.0));
        assert!(matches!(p, Shape::Raster { flip: false, .. }));
        assert!(near(first_pixel(&p), [3.0, 4.0]));
        // Top to bottom: a left-to-right flip turned half round, the
        // first pixel bottom-left.
        p.apply_affine(&Affine::scale_about(mid, 1.0, -1.0));
        let Shape::Raster { rotation, flip, .. } = &p else { panic!() };
        assert!(*flip && (rotation.abs() - std::f32::consts::PI).abs() < 1e-5, "{rotation}");
        assert!(near(first_pixel(&p), [3.0, 10.0]), "{:?}", first_pixel(&p));
        let back: Shape = ron::from_str(&ron::to_string(&p).unwrap()).unwrap();
        assert!(matches!(back, Shape::Raster { flip: true, .. }), "flip is saved");
        let plain = ron::to_string(&stored_picture(None, false)).unwrap();
        assert!(!plain.contains("flip"), "an unflipped picture keeps its old form: {plain}");
    }

    #[test]
    fn flipping_a_turned_box_keeps_it_upright_and_text_reading_forwards() {
        let mut r = rect([0.0, 0.0], [40.0, 20.0]);
        if let Shape::Rect { rotation, .. } = &mut r { *rotation = 0.2; }
        r.apply_affine(&Affine::scale_about([20.0, 10.0], -1.0, 1.0));
        let Shape::Rect { rotation, a, b, .. } = &r else { panic!() };
        assert!((rotation + 0.2).abs() < 1e-4, "mirrored turn, not half a turn off: {rotation}");
        assert!(near(*a, [0.0, 0.0]) && near(*b, [40.0, 20.0]));

        let mut t = Shape::Text { pos: [100.0, 50.0], content: "abc".into(), font_size: 20.0, color: [0; 4], rotation: 0.1, pin: 0, background: None, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, link: 0, page: String::new() };
        let centre = t.obb().center;
        t.apply_affine(&Affine::scale_about([0.0, 0.0], 1.0, -1.0));
        let Shape::Text { rotation, font_size, .. } = &t else { panic!() };
        assert!((rotation + 0.1).abs() < 1e-4 && (font_size - 20.0).abs() < 1e-4, "{rotation} {font_size}");
        assert!(near(t.obb().center, [centre[0], -centre[1]]), "the label lands where the mirror puts it");
    }

    #[test]
    fn a_text_box_widens_the_frame_and_follows_a_recolour() {
        let plain = Shape::Text { pos: [0.0, 0.0], content: "ab".into(), font_size: 20.0, color: [255; 4], rotation: 0.0, pin: 0, background: None, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, link: 0, page: String::new() };
        let mut boxed = plain.clone();
        if let Shape::Text { background, .. } = &mut boxed { *background = Some(auto_text_box([255; 4])); }
        let (a, b) = (plain.obb(), boxed.obb());
        assert!(near(a.center, b.center));
        let pad = text_box_pad(20.0);
        assert!(near([b.half[0] - a.half[0], b.half[1] - a.half[1]], pad));
        // Light text sits on a dark box; recoloured dark, the box turns light.
        assert!(auto_text_box([255; 4])[0] < 64);
        boxed.restyle(Some([0, 0, 0, 255]), None);
        assert!(matches!(boxed, Shape::Text { background: Some(bg), .. } if bg == auto_text_box([0, 0, 0, 255]) && bg[0] > 200));
        // A box of its own colour stays.
        let mut own = boxed.clone();
        if let Shape::Text { background, .. } = &mut own { *background = Some([1, 2, 3, 200]); }
        own.restyle(Some([255; 4]), None);
        assert!(matches!(own, Shape::Text { background: Some([1, 2, 3, 200]), .. }));
        assert!(!ron::to_string(&plain).unwrap().contains("background"));
    }

    /// A label's frame ends where its text does: narrow letters make a
    /// narrow label (the user's URL label had a long empty tail).
    #[test]
    fn a_label_is_as_wide_as_its_text() {
        assert!(text_extent("WWWWWWWWWW", 20.0)[0] > text_extent("iiiiiiiiii", 20.0)[0] * 2.0);
        assert!((text_extent("hello", 40.0)[0] - 2.0 * text_extent("hello", 20.0)[0]).abs() < 0.5, "twice the size, twice as wide");
        assert_eq!(text_extent("hi\nhello", 20.0)[0], text_extent("hello", 20.0)[0], "the widest line counts");
        assert_eq!(text_extent("hi\nhello", 20.0)[1], 50.0);
        let url = "https://filmstories.co.uk/news/why-tron-didnt-get-a-vfx-oscar-nomination-in-1982/";
        assert!(text_extent(url, 17.0)[0] < estimated_text_extent(url, 17.0)[0] * 0.8);
    }

    /// Pasted text wider than the view breaks at spaces; its own lines,
    /// short lines and over-long words stay as they are.
    #[test]
    fn long_pasted_lines_wrap_at_spaces() {
        let max = text_extent("one two three", 20.0)[0] + 1.0;
        let wrapped = wrap_label_text("one two three four five six\nshort", 20.0, max);
        assert_eq!(wrapped, "one two three\nfour five six\nshort");
        assert!(wrapped.split('\n').all(|l| text_extent(l, 20.0)[0] <= max));
        assert_eq!(wrap_label_text("averyveryverylongword x", 20.0, 10.0), "averyveryverylongword\nx");
        assert_eq!(wrap_label_text("fits", 20.0, 1000.0), "fits");
    }

    /// The width matches what the slide paints labels with: the
    /// "handwritten" family of the app's own fonts. Small text is laid
    /// out with each glyph rounded to whole pixels, a few percent off
    /// (20 px: 2.5 %); this size is what a label shows at, zoomed in.
    #[test]
    fn a_label_is_measured_in_the_font_it_is_painted_in() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let line = "https://filmstories.co.uk/news/why-tron-didnt";
        let mut painted = 0.0;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let font = egui::FontId::new(48.0, egui::FontFamily::Name("handwritten".into()));
            painted = ctx.fonts(|f| f.layout_no_wrap(line.to_owned(), font, egui::Color32::WHITE).size().x);
        });
        let measured = text_extent(line, 48.0)[0];
        assert!((measured - painted).abs() < painted * 0.01, "measured {measured}, painted {painted}");
    }
}
