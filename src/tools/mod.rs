//! Drawing tools: pen, eraser, rectangle, ellipse, arrow.
//!
//! Each tool is a small struct that maintains its own per-drag state (e.g.
//! "in-progress stroke"). The interaction layer feeds tools high-level events
//! (`begin`, `update`, `end`); tools mutate the active canvas directly.
//!
//! Why not a `dyn Tool` trait object? Each tool's state shape is different,
//! and we only ever have *one* active tool at a time. A plain enum dispatch
//! with explicit variants is cleaner, faster, and easier to reason about
//! for a Rust beginner than dyn dispatch.

pub mod arrange;
pub mod arrow_tool;
pub mod beside;
pub mod crop;
pub mod eraser_tool;
pub mod guides;
pub mod hop;
pub mod lasso_tool;
pub mod pen_tool;
pub mod picture_colours;
pub mod select_tool;
pub mod shape_snap;
pub mod similar;
pub mod tag_suggest;
pub mod shape_tool;
mod text_caret;

use crate::canvas::arrow::{self, ArrowRoute, End, RouteKind};
use crate::canvas::canvas::{agree, Canvas, EditStamp, Hold};
use crate::canvas::portal::LooseArrow;
use crate::canvas::shape::{BorderStyle, Shape};
use crate::canvas::smoothing::SmoothingOptions;
use crate::canvas::stroke::{PenSample, Stroke, StrokeStyle};
use crate::config::AppConfig;
use serde::{Deserialize, Serialize};

/// Strip pressure variation from a sample (force to 1.0). Used by the
/// laser: a pointer trail has one width, it does not taper.
fn flatten_pressure(mut s: PenSample) -> PenSample {
    s.pressure = 1.0;
    s
}

/// User-selectable tools. The enum variant doubles as the *kind*; per-drag
/// state lives in `ActiveTool` below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKind {
    Pen,
    /// Eraser tool. Still in the enum so the Ctrl-held override
    /// (`app::eraser_override`) keeps working, but is no longer
    /// surfaced as a toolbar button — the user reaches it via Ctrl
    /// instead. Keeping the variant also lets older config files load
    /// without a migration if the user had Eraser selected.
    Eraser,
    Rect,
    Ellipse,
    /// Straight line shape: two-corner drag commits a `Shape::Line`.
    /// Distinct from the auto-ruler "straight-line snap" (which still
    /// emits a `Stroke`); the dedicated Line tool exists so the user
    /// can apply the animated-dashed border without hold-still timing.
    Line,
    Arrow,
    FreehandArrow,
    /// Laser pointer. Behaves like Pen during the stroke (live preview
    /// uses the same path), but the committed stroke is appended to
    /// `ActiveTool::laser_strokes` and fades over ~1 s after pen-up.
    /// Nothing is persisted to disk — laser ink is transient by design.
    Laser,
    /// Text label. Click anywhere on the canvas to drop a caret;
    /// printable keys append to a per-caret buffer, `Shift+Enter`
    /// inserts a newline, `Enter` commits the buffer as a
    /// `Shape::Text` on the active canvas. `Escape` cancels.
    Text,
    /// Spotlight tool: dims the whole overlay except for a square
    /// region tracking the cursor. Used for demos / teaching. The
    /// size of the bright region is `ActiveTool::spotlight_size`,
    /// adjustable via the scroll wheel.
    Spotlight,
    /// Lasso erase. The user drags a closed loop, or clicks a polygon
    /// corner by corner (see `lasso_tool`); once it closes, every
    /// stroke / shape on the active layer whose centroid lies inside
    /// is removed (with undo). More surgical than the point-radius
    /// eraser when cleaning up around dense ink.
    LassoErase,
    /// Lasso select. Same loop / polygon collection as `LassoErase`.
    /// Once the shape closes, the on-screen pixels
    /// *inside* it are captured and dropped onto the active layer as an
    /// image object, selected and ready to move. The capture itself runs
    /// in the app loop — `end` only stashes the polygon in
    /// `pending_lasso_capture`.
    LassoSelect,
    /// Object select. Click an object on the active layer to select it
    /// (Shift+click adds / removes, dragging empty space rubber-bands),
    /// then move, resize or rotate the selection through its handles.
    /// All state lives in `ActiveTool::select`.
    Select,
}

impl ToolKind {
    /// Single-letter shortcut keys, matching the table in the README.
    #[allow(dead_code)]
    pub fn shortcut(&self) -> &'static str {
        match self {
            ToolKind::Pen           => "P",
            ToolKind::Eraser        => "Ctrl (hold)",
            ToolKind::Rect          => "R",
            ToolKind::Ellipse       => "O",
            ToolKind::Line          => "—",
            ToolKind::Arrow         => "A",
            ToolKind::FreehandArrow => "Shift+A",
            ToolKind::Laser         => "L",
            ToolKind::Text          => "T",
            ToolKind::Spotlight     => "S",
            ToolKind::LassoErase    => "X",
            ToolKind::LassoSelect   => "Shift+X",
            ToolKind::Select        => "V",
        }
    }
}

/// One in-progress text-tool buffer. Lives on `ActiveTool` while the
/// user is typing and is taken on `Enter` to produce a committed
/// `Shape::Text`. The caret and selection move as in any text field
/// (`text_caret`).
#[derive(Debug, Clone)]
pub struct TextEdit {
    /// Canvas-local position of the top-left of the first line.
    pub pos: [f32; 2],
    /// Text typed so far, including embedded `\n` for newlines.
    pub buffer: String,
    /// Byte offset of the caret within `buffer`, on a character boundary.
    pub caret: usize,
    /// Where the selection started, when there is one: the selection
    /// runs from here to the caret.
    pub anchor: Option<usize>,
    /// Font size in canvas-local logical pixels. Captured from
    /// `ActiveTool::size` at begin so changing the slider mid-typing
    /// doesn't resize the live caret.
    pub font_size: f32,
    /// Colour captured at begin for the same reason.
    pub color: [u8; 4],
    /// The label whose text this is, when an existing one is being
    /// changed rather than a new one typed.
    pub editing: Option<LabelEdit>,
}

/// An existing label being changed (`ActiveTool::edit_label`). While it
/// is, the slide shows the buffer in its place, in its own box and turn.
#[derive(Debug, Clone)]
pub struct LabelEdit {
    /// Where it is: layer and index on the slide.
    pub layer: usize,
    pub index: usize,
    /// Its text before. The change only lands on a label that still says
    /// this, so it never lands on another label or another slide.
    pub before: String,
    pub rotation: f32,
    pub background: Option<[u8; 4]>,
    /// The tool to go back to once done: the Select tool, after a
    /// double-click there.
    pub return_to: Option<ToolKind>,
}

impl TextEdit {
    /// The label as it will be once this is done: the edited label with
    /// the buffer as its text, for painting in its place on `canvas`.
    /// `None` for a new label, which has its own preview, and when that
    /// label is not on `canvas` (another slide is shown).
    pub fn edited_label(&self, canvas: &Canvas) -> Option<(usize, usize, Shape)> {
        let e = self.editing.as_ref()?;
        let here = canvas.layers.get(e.layer).and_then(|l| l.shapes.get(e.index));
        if !matches!(here, Some(Shape::Text { content, .. }) if *content == e.before) {
            return None;
        }
        let label = Shape::Text {
            pos: self.pos,
            content: self.buffer.clone(),
            font_size: self.font_size,
            color: self.color,
            rotation: e.rotation,
            pin: 0,
            background: e.background,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            page: String::new(),
        };
        Some((e.layer, e.index, label))
    }
}

/// How long apart two clicks on a label may be for a double-click.
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);
/// How far apart (screen px) they may be.
const DOUBLE_CLICK_PX: f32 = 8.0;

/// The topmost label on layer `li` under `p` (canvas units).
fn label_at(canvas: &Canvas, li: usize, p: [f32; 2]) -> Option<usize> {
    shape_at(canvas, li, p, |s| matches!(s, Shape::Text { .. }))
}

/// The topmost shape at `p` on layer `li` that `wanted` takes.
fn shape_at(canvas: &Canvas, li: usize, p: [f32; 2], wanted: impl Fn(&Shape) -> bool) -> Option<usize> {
    let layer = canvas.layers.get(li)?;
    let tol = 3.0 / canvas.zoom.max(1e-3);
    layer.shapes.iter().rposition(|s| wanted(s) && crate::canvas::hit::shape_hit(s, p, tol))
}

/// Holds the *current* tool plus any in-progress stroke/shape.
pub struct ActiveTool {
    pub kind: ToolKind,
    pub color: [u8; 4],
    pub size: f32,
    /// Active stroke style — currently only the Pen / FreehandArrow tools
    /// honour this. Eraser and shape tools ignore it.
    pub style: StrokeStyle,
    /// In-progress freehand stroke (Pen / Eraser / FreehandArrow / Laser).
    pub in_progress_stroke: Option<Stroke>,
    /// How the Arrow tool's next arrow runs: straight, curved or in right
    /// angles (`config.arrow_route`; the toolbar's buttons beside it).
    pub route_kind: RouteKind,
    /// What the ends of the arrow being drawn are on, each by itself; see
    /// `arrow_holds`.
    arrow_on: [Option<Hold>; 2],
    /// An arrow from an object, let go in the open. It shows on the slide
    /// but is not on it yet: the app asks which slide it goes on to, or
    /// leaves it as it is (`settle_loose`).
    pub loose: Option<LooseArrow>,
    /// The arrow being drawn starts at the circle the user has just come
    /// through (`lead_from`): its tip follows the pointer with no button
    /// held, until it is put on an object.
    leading: bool,
    /// The slide `loose` or the led arrow is on, and its state when what
    /// they start on was last looked up (`sync_arrow`).
    arrow_home: Option<(usize, EditStamp)>,
    /// In-progress two-corner shape (Rect / Ellipse / Arrow). Stored as
    /// `(start_position, current_position)` so the renderer can preview.
    pub in_progress_shape: Option<([f32; 2], [f32; 2])>,
    /// Number of position-smoothing passes baked into the cache when a
    /// stroke commits — driven by the user-selected smoothing level
    /// (`config.smoothing_level.position_passes()`). The app keeps this
    /// in sync whenever the level changes.
    pub position_passes: usize,
    /// Committed laser-pointer strokes — one entry per pen-up gesture.
    /// Each holds the cached stroke plus the moment the pen lifted.
    /// The renderer paints them with a time-decaying alpha; the app
    /// loop prunes entries once their alpha hits zero. Not persisted.
    pub laser_strokes: Vec<(Stroke, std::time::Instant)>,
    /// Outline style applied to the *next* Rect / Ellipse the user
    /// commits. Toggled by the toolbar's contextual dashed-border
    /// button when one of those shape tools is active. Ignored for
    /// every other tool. Not persisted across runs — sensible default
    /// is `Solid`, and any previously-committed dashed shape carries
    /// its own `border` field independently.
    pub border_style: BorderStyle,
    /// New rectangles and ellipses are filled solid with the colour
    /// (`Shape::Rect::filled`), not just outlined. The toolbar's toggle
    /// beside those tools; not kept across runs, like `border_style`.
    pub fill_shapes: bool,
    /// Text labels go in a box (`Shape::Text::background`), in a colour
    /// that keeps them readable. The toolbar's toggle beside the Text
    /// tool; for the labels placed from now on.
    pub text_box: bool,
    /// Active text-tool caret buffer, if any. Created when the user
    /// activates the Text tool (and either clicks or presses `T`),
    /// mutated by keyboard input in `interaction::route_text_input`,
    /// consumed on `Enter` to produce a `Shape::Text`.
    pub in_progress_text: Option<TextEdit>,
    /// `true` when the user pressed the `I` eyedropper hotkey and the
    /// next click should sample a screen pixel into `color` instead
    /// of starting a stroke. One-shot; cleared on the next click,
    /// `Esc`, or tool switch.
    pub eyedropper_pending: bool,
    /// Half-side length of the spotlight square in screen-logical
    /// pixels. Only meaningful while `ToolKind::Spotlight` is active.
    /// Adjusted by the scroll wheel; reset to a sensible default when
    /// the user re-enters the tool.
    pub spotlight_size: f32,
    /// In-progress lasso path of the two lasso tools: a freehand loop
    /// while the pen is down, or Lasso capture's polygon, which stays
    /// open between presses until it is closed.
    pub lasso: lasso_tool::LassoPath,
    /// Pending lasso-select polygon (canvas-local coords). Set by the
    /// `LassoSelect` tool once the shape closes; the app loop picks it up next
    /// frame and runs the deferred screen capture (it needs the HWND,
    /// DPI, and the 2-frame chrome-hide that only the app has).
    /// Cleared once consumed.
    pub pending_lasso_capture: Option<Vec<[f32; 2]>>,
    /// Select-tool state: which objects are selected and the move /
    /// resize / rotate gesture in flight, if any. Kept even while
    /// another tool is active only so the struct has one shape — the
    /// app clears it every frame the Select tool is not the active one.
    pub select: select_tool::SelectState,

    /// Snapshot of the user's current smoothing options. Copied onto
    /// each new stroke at pen-down so a mid-stroke UI change does not
    /// retro-apply to ink already laid down. The app loop keeps this
    /// in sync with `config.smoothing`.
    pub smoothing: SmoothingOptions,

    /// Shape snap is on (`config.shape_snap`): holding the pen still at
    /// the end of a Pen stroke turns it into the shape it was meant to be.
    pub shape_snap: bool,
    /// The hold being timed, or the morph onto a snapped shape.
    snap: SnapState,

    /// A drawing pad is open (`app::pad`), set by the app each frame:
    /// the pen's style picks the pad's brush, and lasso erase rubs out
    /// the pad's pixels instead of ink (`pending_pad_erase`).
    pub pad_open: bool,
    /// Radius, in screen points, of what the pen lays on the open pad at
    /// its pressure now, the lightest touch's between strokes; set by the
    /// app each frame. The ring at the pointer follows it. `None` off a pad.
    pub pad_reach: Option<f32>,
    /// Lasso erase closed a shape over an open pad: the app rubs out the
    /// pad's pixels inside it (canvas-local points). Cleared once used.
    pub pending_pad_erase: Option<Vec<[f32; 2]>>,
    /// A pad's brush (pencil, marker, airbrush) was picked by its key with
    /// no pad open: the app says where it draws. Cleared once said.
    pub pad_only_brush: Option<StrokeStyle>,
    /// Where the Select tool's press in flight went down, to tell a click
    /// from a drag.
    select_press: Option<[f32; 2]>,
    /// The last click with the Select tool that landed on a label: when,
    /// where, and which label. A second one on it soon after edits it.
    last_click: Option<(std::time::Instant, [f32; 2], usize)>,
    /// The circle (`Portal::id`) a double-click asked to go through to
    /// another slide; the app does.
    pub pending_portal: Option<u64>,
    /// The Text tool's press in flight landed on the text being typed:
    /// it moves the caret (a drag selects), and its pen-up leaves the
    /// text open. `true` while dragging, `false` after a double-click
    /// took a word.
    caret_press: Option<bool>,
    /// The last press that put the caret in the text: when, and where in
    /// it. A second one there soon after takes the word.
    caret_click: Option<(std::time::Instant, usize)>,
}

/// Shape snap's progress through the stroke being drawn.
#[derive(Default)]
struct SnapState {
    /// When and where the pen last moved more than `SNAP_SLOP_PX`.
    still: Option<(std::time::Instant, [f32; 2])>,
    /// This hold was looked at and snapped to nothing; not again until
    /// the pen moves.
    tried: bool,
    /// Snapped: the stroke morphing from as drawn (`from`) onto its shape
    /// (`to`), point for point, since `start`.
    morph: Option<(Vec<PenSample>, Vec<PenSample>, std::time::Instant)>,
}

/// How long the pen must stay still for a stroke to snap.
pub const SNAP_HOLD: std::time::Duration = std::time::Duration::from_millis(450);
/// How far (screen px) the pen may drift and still count as still.
const SNAP_SLOP_PX: f32 = 3.0;
/// Strokes shorter than this (screen px) never snap.
const SNAP_MIN_PX: f32 = 24.0;
/// An arrow from an object into the open is at least this long, in screen
/// pixels.
const LOOSE_MIN_PX: f32 = 8.0;
/// How long the morph onto the shape takes.
const SNAP_MORPH_SECS: f32 = 0.24;

impl ActiveTool {
    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            kind: ToolKind::Pen,
            color: cfg.default_pen_color,
            // Clamp to the same range the slider + scroll handler use so a
            // hand-edited config can't seed an unreasonable starting size.
            size: cfg.default_pen_size.clamp(1.0, 80.0),
            style: cfg.default_stroke_style,
            in_progress_stroke: None,
            in_progress_shape:  None,
            route_kind: cfg.arrow_route,
            arrow_on: [None, None],
            loose: None,
            leading: false,
            arrow_home: None,
            position_passes: cfg.smoothing_level.position_passes(),
            laser_strokes:   Vec::new(),
            border_style:    BorderStyle::Solid,
            fill_shapes:     false,
            text_box:        false,
            in_progress_text: None,
            eyedropper_pending: false,
            spotlight_size: 120.0,
            lasso: lasso_tool::LassoPath::default(),
            pending_lasso_capture: None,
            select: select_tool::SelectState::attaching(cfg.arrow_snap),
            smoothing: cfg.smoothing,
            shape_snap: cfg.shape_snap,
            snap: SnapState::default(),
            pad_open: false,
            pad_reach: None,
            pending_pad_erase: None,
            pad_only_brush: None,
            select_press: None,
            last_click: None,
            pending_portal: None,
            caret_press: None,
            caret_click: None,
        }
    }

    /// The font size of a new label: it scales with the toolbar's "pen
    /// size" slider (× 3 so a 6-px pen ≈ 18-px text).
    pub fn label_font_size(&self) -> f32 {
        (self.size.max(6.0) * 3.0).clamp(12.0, 240.0)
    }

    /// Start changing the text of the label at `index` on layer `li`: its
    /// text goes into the Text tool's buffer, caret at the end, and the
    /// slide shows the label as it is typed. `return_to` is the tool to
    /// go back to once done. False when there is no label there.
    pub fn edit_label(&mut self, canvas: &Canvas, li: usize, index: usize, return_to: Option<ToolKind>) -> bool {
        let Some(Shape::Text { pos, content, font_size, color, rotation, background, .. }) =
            canvas.layers.get(li).and_then(|l| l.shapes.get(index))
        else {
            return false;
        };
        self.in_progress_text = Some(TextEdit {
            pos: *pos,
            buffer: content.clone(),
            caret: content.len(),
            anchor: None,
            font_size: *font_size,
            color: *color,
            editing: Some(LabelEdit {
                layer: li,
                index,
                before: content.clone(),
                rotation: *rotation,
                background: *background,
                return_to,
            }),
        });
        self.kind = ToolKind::Text;
        true
    }

    /// Put what was typed on the slide: a new label, or the edited
    /// label's new text, each one undo step. An edited label emptied of
    /// text goes. Then back to the tool an edit started from.
    pub fn commit_text(&mut self, canvas: &mut Canvas) {
        let Some(t) = self.in_progress_text.take() else { return };
        let Some(e) = t.editing else {
            if !t.buffer.is_empty() {
                canvas.add_shape(Shape::Text {
                    pos: t.pos,
                    content: t.buffer,
                    font_size: t.font_size,
                    color: t.color,
                    rotation: 0.0,
                    pin: 0,
                    background: self.text_box.then(|| crate::canvas::shape::auto_text_box(t.color)),
                    group: 0,
                    tags: Vec::new(),
                    turn: 0.0,
                    anchor: 0,
                    link: 0,
                    page: String::new(),
                });
            }
            return;
        };
        let still_there = matches!(
            canvas.layers.get(e.layer).and_then(|l| l.shapes.get(e.index)),
            Some(Shape::Text { content, .. }) if *content == e.before
        );
        let mut kept = still_there;
        if still_there && t.buffer.is_empty() {
            canvas.delete_objects(e.layer, &[], &[e.index]);
            kept = false;
        } else if still_there && t.buffer != e.before {
            canvas.set_label_text(e.layer, e.index, t.buffer);
        }
        // Unless another tool was picked meanwhile.
        if let Some(k) = e.return_to.filter(|_| self.kind == ToolKind::Text) {
            self.kind = k;
            self.select.sel.clear();
            if k == ToolKind::Select && kept && canvas.active_layer == e.layer {
                self.select.sel.set_only(crate::canvas::hit::ObjRef::Shape(e.index));
            }
        }
    }

    /// Drop what was typed: no new label, and an edited label keeps its
    /// text. Back to the tool an edit started from.
    pub fn cancel_text(&mut self) {
        let Some(t) = self.in_progress_text.take() else { return };
        if let Some(k) = t.editing.and_then(|e| e.return_to).filter(|_| self.kind == ToolKind::Text) {
            self.kind = k;
        }
    }

    /// A click (no drag) with the Select tool at `p`: the label to edit,
    /// or the circle to go through to another slide, when it is the second
    /// click on the same one in a short while.
    fn double_clicked(&mut self, p: [f32; 2], canvas: &Canvas) -> Option<usize> {
        let zoom = canvas.zoom.max(1e-3);
        let near = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() * zoom <= DOUBLE_CLICK_PX;
        let clicked = self.select_press.take().is_some_and(|down| near(down, p));
        let opens = |s: &Shape| matches!(s, Shape::Text { .. }) || s.portal().is_some();
        let on = clicked.then(|| shape_at(canvas, canvas.active_layer, p, opens)).flatten();
        let now = std::time::Instant::now();
        let before = self.last_click.take();
        match (on, before) {
            (Some(i), Some((t, at, j))) if i == j && now.duration_since(t) <= DOUBLE_CLICK && near(at, p) => Some(i),
            _ => {
                self.last_click = on.map(|i| (now, p, i));
                None
            }
        }
    }

    /// The filled-shape switch: new rectangles and ellipses filled, or
    /// not. A shape is filled or dashed, never both (the dashes would
    /// vanish into the fill), so filling turns the dashes off.
    pub fn toggle_fill(&mut self) {
        self.fill_shapes = !self.fill_shapes;
        if self.fill_shapes {
            self.border_style = BorderStyle::Solid;
        }
    }

    /// The dashed-border switch, for new shapes. Dashing turns the fill
    /// off (`toggle_fill`).
    pub fn toggle_dashed(&mut self) {
        self.border_style = match self.border_style {
            BorderStyle::Solid => BorderStyle::DashedAnimated,
            BorderStyle::DashedAnimated => BorderStyle::Solid,
        };
        if self.border_style == BorderStyle::DashedAnimated {
            self.fill_shapes = false;
        }
    }

    /// The style the pen draws with now. Pencil, marker and airbrush
    /// are a drawing pad's brushes; off a pad the pen draws plain ink,
    /// and `style` waits for the next pad.
    pub fn pen_style(&self) -> StrokeStyle {
        if self.pad_open { self.style } else { StrokeStyle::Default }
    }

    /// Shape snap, once a frame while a stroke is being drawn: times the
    /// hold, and once the pen has stayed still `SNAP_HOLD`, snaps the
    /// stroke to its shape (`shape_snap::recognise`) and morphs it there
    /// with a little overshoot. Returns how soon to look again — a pen
    /// held still sends nothing, so the app must wake for it — or `None`
    /// when nothing is pending.
    pub fn tick_snap(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        use crate::tools::shape_snap::{drawn_clockwise, outline, recognise, resample, spring};
        if self.kind != ToolKind::Pen || !self.shape_snap {
            return None;
        }
        let s = self.in_progress_stroke.as_mut()?;
        if let Some((from, to, start)) = &self.snap.morph {
            let t = now.saturating_duration_since(*start).as_secs_f32() / SNAP_MORPH_SECS;
            let k = spring(t);
            s.samples = from
                .iter()
                .zip(to)
                .map(|(a, b)| PenSample {
                    pos: [a.pos[0] + (b.pos[0] - a.pos[0]) * k, a.pos[1] + (b.pos[1] - a.pos[1]) * k],
                    pressure: (a.pressure + (b.pressure - a.pressure) * k.min(1.0)).clamp(0.05, 1.0),
                    tilt: [0.0, 0.0],
                })
                .collect();
            s.cache = None;
            return (t < 1.0).then_some(std::time::Duration::from_millis(8));
        }
        let (since, _) = self.snap.still?;
        if self.snap.tried {
            return None;
        }
        let held = now.saturating_duration_since(since);
        if held < SNAP_HOLD {
            return Some(SNAP_HOLD - held);
        }
        self.snap.tried = true;
        let pts: Vec<[f32; 2]> = s.samples.iter().map(|p| p.pos).collect();
        let shape = recognise(&pts, SNAP_MIN_PX * s.px)?;
        // The shape is drawn at the stroke's average pressure, in points
        // close enough that smoothing cannot round its corners off.
        let pressure = (s.samples.iter().map(|p| p.pressure).sum::<f32>() / s.samples.len().max(1) as f32).clamp(0.3, 1.0);
        let spacing = (s.base_width * 0.4).clamp(s.px, 6.0 * s.px);
        let clockwise = drawn_clockwise(&pts);
        let mut ring = outline(&shape, pts[0], clockwise, spacing);
        // A closed shape runs on a little past where it started, about a
        // line's width, so its two ends overlap rather than meet in a
        // notch.
        if !matches!(shape, crate::tools::shape_snap::Snapped::Line(..)) && ring.len() > 8 {
            let extra = ((s.base_width / spacing).ceil() as usize).clamp(1, ring.len() / 4);
            ring.extend_from_within(1..=extra);
        }
        let to: Vec<PenSample> = ring.into_iter().map(|pos| PenSample { pos, pressure, tilt: [0.0, 0.0] }).collect();
        if to.len() < 2 {
            return None;
        }
        let from_pos = resample(&pts, to.len());
        let last = s.samples.len().saturating_sub(1).max(1) as f32;
        let from: Vec<PenSample> = from_pos
            .into_iter()
            .enumerate()
            .map(|(i, pos)| {
                let at = ((i as f32 / (to.len() - 1).max(1) as f32) * last).round() as usize;
                PenSample { pos, pressure: s.samples.get(at).map_or(pressure, |p| p.pressure), tilt: [0.0, 0.0] }
            })
            .collect();
        self.snap.morph = Some((from, to, now));
        Some(std::time::Duration::ZERO)
    }

    /// Canvas units per screen pixel for what this tool draws or rubs
    /// out. The pen and the eraser work at their size as it looks on
    /// screen, whatever the zoom (`Stroke::px`); the freehand arrow and
    /// the laser keep their size in canvas units.
    fn px(&self, canvas: &Canvas) -> f32 {
        match self.kind {
            ToolKind::Pen | ToolKind::Eraser => 1.0 / canvas.zoom.max(1e-3),
            _ => 1.0,
        }
    }

    /// How far from its centre the eraser rubs out ink at `zoom`, in
    /// canvas units: `size` screen pixels.
    pub fn eraser_radius(&self, zoom: f32) -> f32 {
        self.size / zoom.max(1e-3)
    }

    /// Radius, in screen points, of the ring that previews the tool at
    /// the pointer: the widest line a pen-down would draw, or how far
    /// the eraser reaches. On an open pad, as wide as the pen's pressure
    /// makes the stroke (`pad_reach`).
    pub fn cursor_radius(&self, zoom: f32) -> f32 {
        if let Some(r) = self.pad_reach {
            return r.max(2.0);
        }
        match self.kind {
            ToolKind::Pen => (self.size * 0.5).max(2.0),
            ToolKind::Eraser => self.size.max(2.0),
            _ => (self.size * 0.5).max(2.0) * zoom,
        }
    }

    /// Pen-down at `sample`. Begins a stroke or shape depending on tool.
    /// The Select tool uses `canvas` to find out what the pen landed on
    /// (and to switch the active layer when that is on another one); the
    /// pen and eraser read its zoom.
    pub fn begin(&mut self, sample: PenSample, canvas: &mut Canvas) {
        self.settle_loose(canvas);
        if self.leads() {
            self.lead_to(sample.pos, canvas);
            return;
        }
        match self.kind {
            ToolKind::Select => {
                self.select_press = Some(sample.pos);
                self.select.begin(sample.pos, canvas);
            }
            ToolKind::Pen | ToolKind::FreehandArrow => {
                // Off a drawing pad the pen and the freehand arrow draw
                // plain ink: pencil, marker and airbrush are the pad's
                // (`pen_style`). The current smoothing options lock in
                // at pen-down.
                // The pen draws at the size as it looks on screen
                // (`Stroke::px`), so zooming in to add detail gives finer
                // lines, not bigger ones. Once drawn the width is fixed,
                // so the line scales with the view like everything else.
                let px = self.px(canvas);
                let mut s = Stroke::with_style_and_smoothing(
                    self.color, self.size * px, StrokeStyle::Default, self.smoothing,
                );
                s.px = px;
                s.push(sample);
                self.in_progress_stroke = Some(s);
                self.snap = SnapState { still: Some((std::time::Instant::now(), sample.pos)), ..SnapState::default() };
            }
            ToolKind::Eraser => {
                // Eraser keeps the plain ribbon look for its visible
                // trail — pencil styling would make the trail confusingly
                // faint. The trail is as wide as what the eraser reaches
                // (`eraser_radius` either side), so it shows what goes.
                let px = self.px(canvas);
                let mut s = Stroke::with_style_and_smoothing(
                    self.color, 2.0 * self.size * px, StrokeStyle::Default, self.smoothing,
                );
                s.px = px;
                s.push(sample);
                self.in_progress_stroke = Some(s);
            }
            ToolKind::Laser => {
                // Laser pointer: same collection model as Pen but the
                // outline always uses the smooth ribbon style — a
                // pencil-graphite look would be confusing for a
                // disappearing tool. Pressure is forced to 1.0 so the
                // line has uniform width (a real laser dot does not
                // taper).
                let mut s = Stroke::with_style_and_smoothing(
                    self.color, self.size, StrokeStyle::Default, self.smoothing,
                );
                s.push(flatten_pressure(sample));
                self.in_progress_stroke = Some(s);
            }
            ToolKind::Text => {
                // A press on the text being typed puts the caret there
                // (Shift: selects up to there), a second one soon after
                // takes the word. Anywhere else the pen-up commits the
                // text and opens a new caret (see `end` below).
                let Some(t) = self.in_progress_text.as_mut() else { return };
                let Some(at) = t.offset_at(sample.pos) else { return };
                let now = std::time::Instant::now();
                let double = self.caret_click.is_some_and(|(when, i)| i == at && now.duration_since(when) <= DOUBLE_CLICK);
                if double {
                    t.select_word(at);
                    self.caret_click = None;
                } else {
                    t.move_caret(at, self.select.shift);
                    self.caret_click = Some((now, at));
                }
                self.caret_press = Some(!double);
            }
            ToolKind::Spotlight => {
                // Tap on canvas deactivates the spotlight: switch
                // back to the plain Pen tool without committing
                // any stroke. Lets the user "tap to dismiss" the
                // dim overlay.
                self.kind = ToolKind::Pen;
            }
            ToolKind::LassoErase | ToolKind::LassoSelect => {
                // Start a fresh lasso path, or the next corner of an open
                // polygon. The render layer paints the in-progress path
                // as a dashed grey loop. Erase and Select share the
                // collection + preview; they only differ in what `end`
                // does with the polygon.
                self.lasso.begin(sample.pos);
            }
            ToolKind::Rect | ToolKind::Ellipse | ToolKind::Line => {
                self.in_progress_shape = Some((sample.pos, sample.pos));
            }
            ToolKind::Arrow => {
                self.in_progress_shape = Some((sample.pos, sample.pos));
                self.arrow_on = [self.select.arrow_hold(sample.pos, canvas), None];
            }
        }
    }

    /// Pen-move while down. Updates the in-progress stroke or shape.
    /// For the eraser, deletes any stroke/shape we touch *immediately*.
    pub fn update(&mut self, sample: PenSample, canvas: &mut Canvas) {
        match self.kind {
            ToolKind::Select => self.select.drag(sample.pos),
            ToolKind::Pen | ToolKind::FreehandArrow => {
                // Snapped: the shape is set, and the pen moving on until
                // it lifts changes nothing.
                if self.snap.morph.is_some() {
                    return;
                }
                if let Some(s) = self.in_progress_stroke.as_mut() {
                    s.push(sample);
                    let slop = SNAP_SLOP_PX * s.px;
                    let moved = self.snap.still.map_or(true, |(_, at)| {
                        let d = [sample.pos[0] - at[0], sample.pos[1] - at[1]];
                        d[0] * d[0] + d[1] * d[1] > slop * slop
                    });
                    if moved {
                        self.snap.still = Some((std::time::Instant::now(), sample.pos));
                        self.snap.tried = false;
                    }
                }
            }
            ToolKind::Laser => {
                if let Some(s) = self.in_progress_stroke.as_mut() {
                    s.push(flatten_pressure(sample));
                }
            }
            ToolKind::Text => {
                // A drag from a press in the text selects up to the pointer.
                if self.caret_press == Some(true) {
                    if let Some(t) = self.in_progress_text.as_mut() {
                        let at = t.offset_near(sample.pos);
                        t.move_caret(at, true);
                    }
                }
            }
            ToolKind::Spotlight => {
                // Spotlight follows the cursor passively. Nothing to
                // do on pen-move.
            }
            ToolKind::LassoErase | ToolKind::LassoSelect => self.lasso.update(sample.pos),
            ToolKind::Eraser => {
                if let Some(s) = self.in_progress_stroke.as_mut() {
                    s.push(sample);
                }
                // Eraser radius scales with `size`. Real-time delete keeps
                // the UX responsive — user sees ink disappear under the tip.
                let r = self.eraser_radius(canvas.zoom);
                canvas.erase_at(sample.pos, r);
            }
            ToolKind::Rect | ToolKind::Ellipse | ToolKind::Line | ToolKind::Arrow => {
                if let Some((_, end)) = self.in_progress_shape.as_mut() {
                    *end = sample.pos;
                    if self.kind == ToolKind::Arrow {
                        self.arrow_on[1] = self.tip_hold(sample.pos, canvas);
                    }
                }
            }
        }
    }

    /// Pen-up. Commits the stroke or shape into `canvas`.
    pub fn end(&mut self, sample: PenSample, canvas: &mut Canvas) {
        if self.leads() {
            self.end_led(sample.pos, canvas);
            return;
        }
        // A click with a shape tool, no drag, adds nothing: the shape it
        // would make has no size to see, and a dashed one would keep the
        // view repainting for its marching dashes.
        let shape_tool = matches!(self.kind, ToolKind::Rect | ToolKind::Ellipse | ToolKind::Line | ToolKind::Arrow);
        if shape_tool && self.in_progress_shape.is_some_and(|(a, _)| too_small_to_see(a, sample.pos, canvas.zoom)) {
            self.in_progress_shape = None;
            return;
        }
        match self.kind {
            ToolKind::Select => {
                self.select.end(sample.pos, canvas);
                // A double-click on a label edits its text; not on a slide
                // that takes no edits. One on a circle that leads to another
                // slide goes there, from any slide.
                if let Some(i) = self.double_clicked(sample.pos, canvas) {
                    let li = canvas.active_layer;
                    let through = canvas.layers.get(li).and_then(|l| l.shapes.get(i)).and_then(Shape::portal).map(|p| p.id);
                    if through.is_some() {
                        self.pending_portal = through;
                    } else if !self.select.view_only {
                        self.edit_label(canvas, li, i, Some(ToolKind::Select));
                    }
                }
            }
            ToolKind::Pen => {
                if let Some(mut s) = self.in_progress_stroke.take() {
                    match std::mem::take(&mut self.snap).morph {
                        // Snapped: it lands on its shape however far the
                        // morph had got.
                        Some((_, to, _)) => {
                            s.samples = to;
                            s.cache = None;
                        }
                        None => {
                            s.push(sample);
                            // Stabilizer mode keeps a rope-pull queue
                            // between cursor and committed ink; on pen-up
                            // we drain the queue so the trailing samples
                            // catch up to the cursor. No-op for every
                            // other mode.
                            s.finish();
                        }
                    }
                    // Pre-build the cache with the user's current
                    // smoothing budget; `Canvas::add_stroke` will
                    // happily skip its own default build because the
                    // cache is already populated.
                    s.build_cache_with(self.position_passes);
                    canvas.add_stroke(s);
                }
            }
            ToolKind::FreehandArrow => {
                if let Some(mut s) = self.in_progress_stroke.take() {
                    s.push(sample);
                    s.finish();
                    s.build_cache_with(self.position_passes);
                    canvas.add_stroke(s);
                    // Arrowhead width must match the rendered stroke
                    // width at the very tip — i.e. `base_width × tip
                    // pressure` — otherwise a light-pressure stroke
                    // gets a chunky out-of-proportion head and a heavy
                    // stroke gets a wimpy one. Floor at 30 % of the
                    // base width so a near-zero-pressure tip still
                    // gets a visible arrowhead.
                    let tip_pressure = canvas
                        .layers
                        .get(canvas.active_layer)
                        .and_then(|l| l.strokes.last())
                        .and_then(|s| s.samples.last())
                        .map(|s| s.pressure)
                        .unwrap_or(1.0)
                        .clamp(0.3, 1.0);
                    let head_width = self.size * tip_pressure;
                    if let Some(arrow) = arrow_tool::arrowhead_for_freehand_end(canvas, self.color, head_width) {
                        canvas.add_shape(arrow);
                    }
                }
            }
            ToolKind::Eraser => {
                self.in_progress_stroke = None;
            }
            ToolKind::Laser => {
                if let Some(mut s) = self.in_progress_stroke.take() {
                    s.push(flatten_pressure(sample));
                    s.finish();
                    // Build the cache so the render path can reuse the
                    // same fast cached-polyline route Pen strokes use.
                    s.build_cache_with(self.position_passes);
                    self.laser_strokes.push((s, std::time::Instant::now()));
                }
            }
            ToolKind::Text => {
                // A press that placed the caret in the text keeps it open.
                if self.caret_press.take().is_some() {
                    if let Some(t) = self.in_progress_text.as_mut() {
                        // A click (no drag) leaves no selection.
                        if t.anchor == Some(t.caret) {
                            t.anchor = None;
                        }
                    }
                    return;
                }
                // Pen-up = the click is complete. Commit any prior
                // buffered text into the canvas (so the user does not
                // lose what they typed before clicking elsewhere) and
                // open a fresh caret at the click point.
                self.commit_text(canvas);
                // An edit begun with a double-click in the Select tool
                // ends with this click, back in that tool.
                if self.kind != ToolKind::Text {
                    return;
                }
                // A click on a label edits it.
                let li = canvas.active_layer;
                if let Some(i) = label_at(canvas, li, sample.pos) {
                    self.edit_label(canvas, li, i, None);
                    return;
                }
                // Captured at click time so the user can keep editing
                // while the slider moves without resizing what they
                // already typed.
                let font_size = self.label_font_size();
                self.in_progress_text = Some(TextEdit {
                    pos: sample.pos,
                    buffer: String::new(),
                    caret: 0,
                    anchor: None,
                    font_size,
                    color: self.color,
                    editing: None,
                });
            }
            ToolKind::Spotlight => {
                // Pen events do nothing for the spotlight — it is a
                // passive display tool. The render layer follows the
                // pointer each frame.
            }
            ToolKind::LassoErase | ToolKind::LassoSelect => {
                // A click only lays a corner, so the shape may not be
                // closed yet.
                if let Some(poly) = self.lasso.end(sample.pos, canvas.zoom) {
                    self.use_lasso(poly, canvas);
                }
            }
            ToolKind::Rect => {
                if let Some((a, _)) = self.in_progress_shape.take() {
                    canvas.add_shape(Shape::Rect {
                        a,
                        b: sample.pos,
                        color: self.color,
                        stroke_width: self.size,
                        border: self.border_style,
                        filled: self.fill_shapes,
                        rotation: 0.0,
                        pin: 0,
                        group: 0,
                        tags: Vec::new(),
                        turn: 0.0,
                        anchor: 0,
                    });
                }
            }
            ToolKind::Ellipse => {
                if let Some((a, _)) = self.in_progress_shape.take() {
                    canvas.add_shape(Shape::Ellipse {
                        a,
                        b: sample.pos,
                        color: self.color,
                        stroke_width: self.size,
                        border: self.border_style,
                        filled: self.fill_shapes,
                        rotation: 0.0,
                        pin: 0,
                        group: 0,
                        tags: Vec::new(),
                        turn: 0.0,
                        anchor: 0,
                        portal: None,
                    });
                }
            }
            ToolKind::Line => {
                if let Some((a, _)) = self.in_progress_shape.take() {
                    canvas.add_shape(Shape::Line {
                        a,
                        b: sample.pos,
                        color: self.color,
                        stroke_width: self.size,
                        border: self.border_style,
                        pin: 0,
                        group: 0,
                        tags: Vec::new(),
                        turn: 0.0,
                        anchor: 0,
                    });
                }
            }
            ToolKind::Arrow => {
                if self.in_progress_shape.is_some() {
                    self.update(sample, canvas);
                    let (holds, arrow, kind) = (self.arrow_holds(), self.preview_shape(), self.route_kind);
                    let start = self.in_progress_shape.take().map_or(sample.pos, |(a, _)| a);
                    match (holds, arrow) {
                        // From an object into the open: it may go on to
                        // another slide. A click that slipped off the
                        // object's edge is no arrow.
                        ((Some(from), None), Some(arrow)) => {
                            let far = (sample.pos[0] - start[0]).hypot(sample.pos[1] - start[1]) * canvas.zoom;
                            self.loose = (far >= LOOSE_MIN_PX).then_some(LooseArrow { arrow, kind, from, at: sample.pos });
                        }
                        ((from, to), Some(arrow)) => canvas.add_arrow(arrow, kind, from, to),
                        _ => {}
                    }
                }
            }
        }
    }

    /// Enter: close an open lasso polygon and use it, as pen-up does
    /// with a shape that closes.
    pub fn finish_lasso(&mut self, canvas: &mut Canvas) {
        if let Some(poly) = self.lasso.finish() {
            self.use_lasso(poly, canvas);
        }
    }

    /// Act on a closed lasso shape. Erase cuts the ink inside it; capture
    /// hands it to the app loop instead, which grabs the screen pixels
    /// inside and adds them to the active layer as an image — the canvas
    /// is untouched here.
    fn use_lasso(&mut self, poly: Vec<[f32; 2]>, canvas: &mut Canvas) {
        match self.kind {
            // Over an open pad the lasso rubs out its pixels; the app
            // does that, on the GPU.
            ToolKind::LassoErase if self.pad_open => self.pending_pad_erase = Some(poly),
            ToolKind::LassoErase => {
                canvas.erase_in_polygon(&poly);
            }
            ToolKind::LassoSelect => self.pending_lasso_capture = Some(poly),
            _ => {}
        }
    }

    /// Cancel an in-progress drag (e.g. user pressed Escape). A lasso
    /// polygon only loses the press in flight, not its earlier corners, and
    /// an arrow led from a circle goes on following the pointer.
    #[allow(dead_code)]
    pub fn cancel(&mut self) {
        self.in_progress_stroke = None;
        self.snap = SnapState::default();
        if !self.leading {
            self.in_progress_shape = None;
        }
        self.lasso.cancel_press();
        self.select.gesture     = None;
    }

    /// What the ends of the arrow being drawn hold on to, let go now
    /// (`canvas::agree`).
    fn arrow_holds(&self) -> (Option<Hold>, Option<Hold>) {
        let Some((a, b)) = self.in_progress_shape.filter(|_| self.kind == ToolKind::Arrow) else { return (None, None) };
        agree(self.arrow_on[0], self.arrow_on[1], a, b)
    }

    /// What the tip of the arrow being drawn holds on to at `p`. An arrow
    /// begun in the open is a plain one and holds on to nothing, unless Alt
    /// is down; one led from a circle is there to be connected, so the
    /// magnet being off does not matter.
    fn tip_hold(&self, p: [f32; 2], canvas: &Canvas) -> Option<Hold> {
        if self.leading {
            return canvas.arrow_target(p, 1.0 / canvas.zoom.max(1e-3), self.select.alt);
        }
        (self.arrow_on[0].is_some() || self.select.alt).then(|| self.select.arrow_hold(p, canvas)).flatten()
    }

    /// Start an arrow at `from`, a circle just come through from another
    /// slide, its tip at `to` and following the pointer from there on.
    pub fn lead_from(&mut self, from: Hold, to: [f32; 2]) {
        self.kind = ToolKind::Arrow;
        self.arrow_on = [Some(from), None];
        self.in_progress_shape = Some((from.spot(), to));
        self.leading = true;
        self.arrow_home = None;
    }

    /// Whether an arrow is being led from a circle.
    pub fn leads(&self) -> bool {
        self.leading && self.kind == ToolKind::Arrow && self.in_progress_shape.is_some()
    }

    /// The led arrow's tip goes to `p`.
    pub fn lead_to(&mut self, p: [f32; 2], canvas: &Canvas) {
        self.arrow_on[1] = self.tip_hold(p, canvas);
        if let Some((_, tip)) = self.in_progress_shape.as_mut() {
            *tip = p;
        }
    }

    /// Let go of the led arrow: it was not wanted.
    pub fn stop_leading(&mut self) {
        if std::mem::take(&mut self.leading) {
            self.in_progress_shape = None;
        }
    }

    /// The button went up at `p` with an arrow being led. On an object the
    /// arrow is done; anywhere else it goes on, so a miss costs nothing.
    fn end_led(&mut self, p: [f32; 2], canvas: &mut Canvas) {
        self.lead_to(p, canvas);
        if let ((from, to @ Some(_)), Some(arrow)) = (self.arrow_holds(), self.preview_shape()) {
            canvas.add_arrow(arrow, self.route_kind, from, to);
            self.stop_leading();
        }
    }

    /// Put the arrow that was let go in the open on the slide as it is.
    pub fn settle_loose(&mut self, canvas: &mut Canvas) {
        if let Some(l) = self.loose.take() {
            canvas.add_arrow(l.arrow, l.kind, Some(l.from), None);
        }
    }

    /// Keep the arrow that waits for a slide, and the one led from a
    /// circle, true to the slide shown (`slide`): both go when the user is
    /// on another one or it takes no edits, and what they start on is
    /// looked up again when the slide was changed under them (an undo, a
    /// picture sent by the browser).
    pub fn sync_arrow(&mut self, slide: usize, canvas: &Canvas, editable: bool) {
        if self.leading && self.kind != ToolKind::Arrow {
            self.stop_leading();
        }
        if self.loose.is_none() && !self.leading {
            self.arrow_home = None;
            return;
        }
        let now = (slide, canvas.edit_stamp());
        let before = self.arrow_home.replace(now.clone());
        if !editable || before.as_ref().is_some_and(|b| b.0 != slide) {
            self.loose = None;
            self.stop_leading();
            return;
        }
        if before.is_none_or(|b| b == now) {
            return;
        }
        let again = |h: Hold| canvas.arrow_target(h.spot(), 1.0 / canvas.zoom.max(1e-3), false).map(|n| Hold { at: h.at, ..n });
        self.loose = self.loose.take().and_then(|l| Some(LooseArrow { from: again(l.from)?, ..l }));
        if self.leading {
            self.arrow_on[0] = self.arrow_on[0].and_then(again);
            if self.arrow_on[0].is_none() {
                self.stop_leading();
            }
        }
    }

    /// What to mark on the slide for the Arrow tool: what the arrow being
    /// drawn is attached to, or with the pointer at `p` and no arrow
    /// begun, what one begun there would be.
    pub fn arrow_marks(&self, p: Option<[f32; 2]>, canvas: &Canvas) -> Vec<Hold> {
        if self.kind != ToolKind::Arrow || self.loose.is_some() {
            return Vec::new();
        }
        if self.in_progress_shape.is_some() {
            let (from, to) = self.arrow_holds();
            return from.into_iter().chain(to).collect();
        }
        p.and_then(|p| self.select.arrow_hold(p, canvas)).into_iter().collect()
    }

    /// Build a synthetic preview `Shape` for the in-progress two-corner drag,
    /// so the renderer can show what the user is about to commit.
    pub fn preview_shape(&self) -> Option<Shape> {
        if let Some(l) = &self.loose {
            return Some(l.arrow.clone());
        }
        let (a, b) = self.in_progress_shape?;
        Some(match self.kind {
            ToolKind::Rect    => Shape::Rect    { a, b, color: self.color, stroke_width: self.size, border: self.border_style, filled: self.fill_shapes, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 },
            ToolKind::Ellipse => Shape::Ellipse { a, b, color: self.color, stroke_width: self.size, border: self.border_style, filled: self.fill_shapes, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, portal: None },
            ToolKind::Line    => Shape::Line    { a, b, color: self.color, stroke_width: self.size, border: self.border_style, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 },
            ToolKind::Arrow   => {
                let (from, to) = self.arrow_holds();
                // The pointer is still over the circle.
                if self.leading && from.is_none() {
                    return None;
                }
                let end = |h: Option<Hold>, p| h.map_or(End::Free(p), |h| End::On(h.body, h.at));
                let path = arrow::route(self.route_kind, &end(from, a), &end(to, b), None, self.size).path;
                Shape::Arrow {
                    a: path[0],
                    b: path[path.len() - 1],
                    color: self.color,
                    stroke_width: self.size,
                    border: self.border_style,
                    pin: 0,
                    group: 0,
                    tags: Vec::new(),
                    turn: 0.0,
                    anchor: 0,
                    route: Some(Box::new(ArrowRoute { kind: self.route_kind, path, ..Default::default() })),
                }
            }
            _ => return None,
        })
    }
}

/// Whether a shape dragged from `a` to `b` on a canvas at `zoom` spans
/// under 2 screen points both ways: a click, or the pen's wobble in one.
fn too_small_to_see(a: [f32; 2], b: [f32; 2], zoom: f32) -> bool {
    let tiny = |d: f32| d.abs() * zoom < 2.0;
    tiny(b[0] - a[0]) && tiny(b[1] - a[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slide with one boxed label "hello" at (100, 100), and a tool.
    fn label_slide(kind: ToolKind) -> (ActiveTool, Canvas) {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = kind;
        let mut canvas = Canvas::default();
        canvas.layers[0].shapes.push(Shape::Text {
            pos: [100.0, 100.0],
            content: "hello".into(),
            font_size: 20.0,
            color: [255; 4],
            rotation: 0.3,
            pin: 0,
            background: Some([24, 24, 28, 215]),
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            page: String::new(),
        });
        (tool, canvas)
    }

    fn text_of(canvas: &Canvas) -> Option<&str> {
        match canvas.layers[0].shapes.first()? {
            Shape::Text { content, .. } => Some(content),
            _ => None,
        }
    }

    /// A point on the "hello" label (it is turned about its top-left).
    fn on_label(canvas: &Canvas) -> [f32; 2] {
        canvas.layers[0].shapes[0].obb().center
    }

    fn click(tool: &mut ActiveTool, canvas: &mut Canvas, p: [f32; 2]) {
        tool.begin(PenSample::from_pos(p), canvas);
        tool.end(PenSample::from_pos(p), canvas);
    }

    #[test]
    fn an_edited_label_takes_the_new_text_in_one_undo_step() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Text);
        assert!(tool.edit_label(&canvas, 0, 0, None));
        let t = tool.in_progress_text.as_mut().expect("editing");
        assert_eq!((t.buffer.as_str(), t.caret), ("hello", 5));
        t.buffer.push_str(" there");
        // Shown in place: its box and turn kept, the new text in it.
        let (li, i, shown) = tool.in_progress_text.as_ref().unwrap().edited_label(&canvas).expect("shown in place");
        assert_eq!((li, i), (0, 0));
        assert!(matches!(shown, Shape::Text { ref content, rotation, background: Some(_), .. } if content == "hello there" && rotation == 0.3));
        let undo = canvas.undo_log.len();
        tool.commit_text(&mut canvas);
        assert_eq!(text_of(&canvas), Some("hello there"));
        assert_eq!(canvas.layers[0].shapes.len(), 1, "changed, not added");
        assert_eq!(canvas.undo_log.len(), undo + 1);
        canvas.undo();
        assert_eq!(text_of(&canvas), Some("hello"));
    }

    #[test]
    fn esc_leaves_an_edited_label_as_it_was_and_emptying_one_removes_it() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Select);
        tool.edit_label(&canvas, 0, 0, Some(ToolKind::Select));
        tool.in_progress_text.as_mut().unwrap().buffer.clear();
        tool.cancel_text();
        assert_eq!(text_of(&canvas), Some("hello"));
        assert_eq!(tool.kind, ToolKind::Select, "back to the tool it came from");
        assert!(canvas.undo_log.is_empty());

        tool.edit_label(&canvas, 0, 0, None);
        tool.in_progress_text.as_mut().unwrap().buffer.clear();
        tool.commit_text(&mut canvas);
        assert!(canvas.layers[0].shapes.is_empty());
        canvas.undo();
        assert_eq!(text_of(&canvas), Some("hello"));
    }

    /// Text typed for a label that is no longer there (another slide is
    /// shown, or it was undone) never lands on what is there now.
    #[test]
    fn an_edit_never_lands_on_another_label() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Text);
        tool.edit_label(&canvas, 0, 0, None);
        tool.in_progress_text.as_mut().unwrap().buffer = "changed".into();
        if let Shape::Text { content, .. } = &mut canvas.layers[0].shapes[0] {
            *content = "another label".into();
        }
        assert!(tool.in_progress_text.as_ref().unwrap().edited_label(&canvas).is_none(), "not hidden either");
        tool.commit_text(&mut canvas);
        assert_eq!(text_of(&canvas), Some("another label"));
    }

    /// Anywhere on the disc, and on a slide that takes no edits too.
    #[test]
    fn a_double_click_on_a_linked_circle_goes_through_it() {
        for locked in [false, true] {
            let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
            tool.kind = ToolKind::Select;
            tool.select.view_only = locked;
            let circle = |portal| Shape::Ellipse { a: [100.0, 100.0], b: [160.0, 160.0], color: [255; 4], stroke_width: 3.0, border: BorderStyle::Solid, filled: false, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, portal };
            let mut canvas = Canvas::default();
            canvas.add_shape(circle(Some(Box::new(crate::canvas::portal::Portal { id: 42, ..Default::default() }))));
            click(&mut tool, &mut canvas, [120.0, 125.0]);
            assert_eq!(tool.pending_portal, None, "one click selects");
            assert_eq!(tool.select.sel.shapes, [0]);
            click(&mut tool, &mut canvas, [121.0, 125.0]);
            assert_eq!(tool.pending_portal.take(), Some(42));
            // A plain ellipse leads nowhere.
            let mut canvas = Canvas::default();
            canvas.add_shape(circle(None));
            click(&mut tool, &mut canvas, [130.0, 100.0]);
            click(&mut tool, &mut canvas, [130.0, 100.0]);
            assert_eq!(tool.pending_portal, None);
        }
    }

    #[test]
    fn a_double_click_on_a_label_edits_it_and_enter_goes_back_to_select() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Select);
        let p = on_label(&canvas);
        click(&mut tool, &mut canvas, p);
        assert!(tool.in_progress_text.is_none(), "one click selects");
        click(&mut tool, &mut canvas, [p[0] + 2.0, p[1]]);
        assert_eq!(tool.kind, ToolKind::Text);
        assert!(tool.in_progress_text.as_ref().is_some_and(|t| t.editing.is_some()));
        tool.in_progress_text.as_mut().unwrap().buffer.push('!');
        tool.commit_text(&mut canvas);
        assert_eq!(text_of(&canvas), Some("hello!"));
        assert_eq!(tool.kind, ToolKind::Select);
        assert_eq!(tool.select.sel.shapes, vec![0], "the label stays selected");
    }

    #[test]
    fn slow_clicks_or_a_drag_do_not_edit() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Select);
        let p = on_label(&canvas);
        click(&mut tool, &mut canvas, p);
        if let Some(c) = tool.last_click.as_mut() {
            c.0 -= DOUBLE_CLICK * 2;
        }
        click(&mut tool, &mut canvas, p);
        assert!(tool.in_progress_text.is_none(), "too slow");
        // A press that moves the label is a drag, not a click.
        tool.begin(PenSample::from_pos(p), &mut canvas);
        tool.end(PenSample::from_pos([p[0] + 40.0, p[1]]), &mut canvas);
        assert!(tool.in_progress_text.is_none());
        // Off any label, nothing.
        click(&mut tool, &mut canvas, [600.0, 600.0]);
        click(&mut tool, &mut canvas, [600.0, 600.0]);
        assert!(tool.in_progress_text.is_none());
    }

    #[test]
    fn the_text_tool_edits_a_label_it_clicks_and_starts_one_elsewhere() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Text);
        let p = on_label(&canvas);
        click(&mut tool, &mut canvas, p);
        assert!(tool.in_progress_text.as_ref().is_some_and(|t| t.editing.is_some() && t.buffer == "hello"));
        tool.in_progress_text.as_mut().unwrap().buffer.push('?');
        click(&mut tool, &mut canvas, [600.0, 600.0]);
        assert_eq!(text_of(&canvas), Some("hello?"), "clicking away keeps the change");
        assert!(tool.in_progress_text.as_ref().is_some_and(|t| t.editing.is_none() && t.pos == [600.0, 600.0]));
        assert_eq!(tool.kind, ToolKind::Text);
    }

    /// While a label is open, a click in its text moves the caret there,
    /// a drag selects, a double-click takes the word; none of them close
    /// it.
    #[test]
    fn clicks_in_the_open_label_move_the_caret_and_select() {
        let (mut tool, mut canvas) = label_slide(ToolKind::Text);
        canvas.layers[0].shapes[0] = Shape::Text {
            pos: [100.0, 100.0], content: "hello world".into(), font_size: 20.0, color: [255; 4], rotation: 0.0, pin: 0,
            background: None, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, link: 0,
            page: String::new(),
        };
        tool.edit_label(&canvas, 0, 0, None);
        // A point in the text just after "hel", on the first line.
        let x = |chars: usize| 100.0 + crate::canvas::shape::line_caret_x("hello world", chars, 20.0);
        let at = |chars: usize| [x(chars) + 0.5, 110.0];
        click(&mut tool, &mut canvas, at(3));
        let t = tool.in_progress_text.as_ref().expect("still open");
        assert_eq!((t.caret, t.selection()), (3, None));
        tool.in_progress_text.as_mut().unwrap().insert("p");
        assert_eq!(tool.in_progress_text.as_ref().unwrap().buffer, "helplo world", "typed in the middle");

        // A drag from "w" to the end selects "world".
        tool.caret_click = None;
        tool.begin(PenSample::from_pos(at(7)), &mut canvas);
        tool.update(PenSample::from_pos([x(12) + 40.0, 112.0]), &mut canvas);
        tool.end(PenSample::from_pos([x(12) + 40.0, 112.0]), &mut canvas);
        assert_eq!(tool.in_progress_text.as_ref().unwrap().selected_text(), Some("world"));

        // A double-click takes the word under it.
        tool.caret_click = None;
        click(&mut tool, &mut canvas, at(1));
        click(&mut tool, &mut canvas, at(1));
        assert_eq!(tool.in_progress_text.as_ref().unwrap().selected_text(), Some("helplo"));
        assert_eq!(text_of(&canvas), Some("hello world"), "nothing committed yet");
    }

    /// A click with a shape tool adds nothing; a drag, even a short one
    /// or one along a single axis, adds the shape.
    #[test]
    fn a_click_with_a_shape_tool_adds_nothing() {
        for kind in [ToolKind::Rect, ToolKind::Ellipse, ToolKind::Line, ToolKind::Arrow] {
            let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
            tool.kind = kind;
            tool.border_style = BorderStyle::DashedAnimated;
            let mut canvas = Canvas::default();
            let shapes = |c: &Canvas| c.layers[c.active_layer].shapes.len();
            tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
            tool.end(PenSample::from_pos([10.0, 10.0]), &mut canvas);
            assert_eq!(shapes(&canvas), 0, "{kind:?}: a click");
            assert!(tool.in_progress_shape.is_none());
            tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
            tool.end(PenSample::from_pos([10.5, 10.8]), &mut canvas);
            assert_eq!(shapes(&canvas), 0, "{kind:?}: a wobble");
            tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
            tool.end(PenSample::from_pos([10.0, 14.0]), &mut canvas);
            assert_eq!(shapes(&canvas), 1, "{kind:?}: a drag down");
            assert!(canvas.layers[canvas.active_layer].shapes[0].animates());
        }
        // Zoomed in, the same tiny canvas distance is a real drag.
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = ToolKind::Rect;
        let mut canvas = Canvas { zoom: 8.0, ..Canvas::default() };
        tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
        tool.end(PenSample::from_pos([10.5, 10.5]), &mut canvas);
        assert_eq!(canvas.layers[canvas.active_layer].shapes.len(), 1);
    }

    fn width_drawn(kind: ToolKind, style: StrokeStyle, zoom: f32) -> f32 {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = kind;
        tool.style = style;
        tool.size = 8.0;
        let mut canvas = Canvas { zoom, ..Canvas::default() };
        tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
        tool.in_progress_stroke.expect("a stroke started").base_width
    }

    #[test]
    fn the_pen_draws_the_size_seen_on_screen() {
        assert_eq!(width_drawn(ToolKind::Pen, StrokeStyle::Default, 1.0), 8.0);
        assert_eq!(width_drawn(ToolKind::Pen, StrokeStyle::Default, 4.0), 2.0, "zoomed in, finer on the canvas");
        assert_eq!(width_drawn(ToolKind::Pen, StrokeStyle::Default, 0.5), 16.0, "zoomed out, wider on the canvas");
        assert_eq!(width_drawn(ToolKind::FreehandArrow, StrokeStyle::Default, 4.0), 8.0);
    }

    /// Pencil, marker and airbrush are a drawing pad's brushes: off a pad
    /// the pen draws plain ink whichever is picked, and the pick waits
    /// for the next pad.
    #[test]
    fn off_a_pad_the_pen_draws_plain_ink() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        let mut canvas = Canvas::default();
        for style in [StrokeStyle::Pencil, StrokeStyle::Marker, StrokeStyle::Airbrush] {
            tool.style = style;
            tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
            assert_eq!(tool.in_progress_stroke.as_ref().unwrap().style, StrokeStyle::Default);
            assert_eq!(tool.pen_style(), StrokeStyle::Default);
            tool.pad_open = true;
            assert_eq!(tool.pen_style(), style, "on a pad it is the brush");
            tool.pad_open = false;
        }
    }

    /// A shape is outlined, dashed or filled: the two switches turn each
    /// other off, and both off is a plain outline.
    #[test]
    fn filled_and_dashed_turn_each_other_off() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.toggle_dashed();
        assert_eq!(tool.border_style, BorderStyle::DashedAnimated);
        tool.toggle_fill();
        assert!(tool.fill_shapes);
        assert_eq!(tool.border_style, BorderStyle::Solid, "filling drops the dashes");
        tool.toggle_dashed();
        assert!(!tool.fill_shapes, "dashing drops the fill");
        tool.toggle_dashed();
        assert_eq!((tool.border_style, tool.fill_shapes), (BorderStyle::Solid, false), "a plain outline");
        tool.toggle_fill();
        tool.toggle_fill();
        assert_eq!((tool.border_style, tool.fill_shapes), (BorderStyle::Solid, false));
    }

    /// Over an open pad lasso erase hands the shape to the app (for the
    /// pad's pixels) and leaves ink alone.
    #[test]
    fn lasso_erase_over_a_pad_leaves_the_ink() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = ToolKind::LassoErase;
        tool.pad_open = true;
        let mut canvas = Canvas::default();
        let mut s = Stroke::with_style_and_smoothing([0, 0, 0, 255], 4.0, StrokeStyle::Default, SmoothingOptions::default());
        s.push(PenSample::from_pos([30.0, 30.0]));
        s.push(PenSample::from_pos([32.0, 30.0]));
        canvas.add_stroke(s);
        tool.begin(PenSample::from_pos([0.0, 0.0]), &mut canvas);
        for p in [[100.0, 0.0], [100.0, 100.0], [0.0, 100.0], [0.0, 0.0]] {
            tool.update(PenSample::from_pos(p), &mut canvas);
        }
        tool.end(PenSample::from_pos([0.0, 0.0]), &mut canvas);
        assert!(tool.pending_pad_erase.is_some(), "the pad gets the shape");
        assert_eq!(canvas.layers[canvas.active_layer].strokes.len(), 1, "ink is not erased");
    }

    /// Zoomed in 4×, an 8 px eraser reaches 2 canvas units: what it
    /// covers on screen. The ring at the pointer is that size too, and
    /// the pen's ring is the line it would draw, at any zoom.
    #[test]
    fn the_eraser_and_the_rings_keep_their_size_on_screen() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.size = 2.0;
        let mut canvas = Canvas { zoom: 4.0, ..Canvas::default() };
        for y in [0.0, 20.0] {
            tool.begin(PenSample::from_pos([0.0, y]), &mut canvas);
            for i in 1..10 {
                tool.update(PenSample::from_pos([i as f32 * 10.0, y]), &mut canvas);
            }
            tool.end(PenSample::from_pos([100.0, y]), &mut canvas);
        }
        let strokes = |c: &Canvas| c.layers[c.active_layer].strokes.len();
        assert_eq!(strokes(&canvas), 2);

        tool.kind = ToolKind::Eraser;
        tool.size = 8.0;
        assert_eq!(tool.eraser_radius(canvas.zoom), 2.0);
        tool.begin(PenSample::from_pos([50.0, 1.5]), &mut canvas);
        tool.update(PenSample::from_pos([50.0, 1.5]), &mut canvas);
        assert_eq!(strokes(&canvas), 1, "6 px from the first line: within reach");
        tool.update(PenSample::from_pos([50.0, 17.0]), &mut canvas);
        tool.end(PenSample::from_pos([50.0, 17.0]), &mut canvas);
        assert_eq!(strokes(&canvas), 1, "12 px from the second line: out of reach");

        assert_eq!(tool.cursor_radius(4.0), 8.0, "the eraser ring shows its reach");
        tool.kind = ToolKind::Pen;
        assert_eq!(tool.cursor_radius(4.0), 4.0, "an 8 px line, whatever the zoom");
        assert_eq!(tool.cursor_radius(0.5), 4.0);
        tool.pad_reach = Some(3.0);
        assert_eq!(tool.cursor_radius(4.0), 3.0, "a pad stroke's width where the pen is");
        tool.pad_reach = Some(0.4);
        assert_eq!(tool.cursor_radius(4.0), 2.0, "never too small to see");
        tool.pad_reach = None;
        tool.kind = ToolKind::FreehandArrow;
        assert_eq!(tool.cursor_radius(4.0), 16.0, "the arrow keeps canvas units");
    }

    /// A brush stroke drawn zoomed in remembers the pixel size, so its
    /// thinnest mark and stamp spacing are screen pixels too.
    #[test]
    fn a_stroke_remembers_the_pixel_size_it_was_drawn_at() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        let mut canvas = Canvas { zoom: 4.0, ..Canvas::default() };
        tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
        assert_eq!(tool.in_progress_stroke.as_ref().unwrap().px, 0.25);
        tool.kind = ToolKind::FreehandArrow;
        tool.begin(PenSample::from_pos([10.0, 10.0]), &mut canvas);
        assert_eq!(tool.in_progress_stroke.as_ref().unwrap().px, 1.0, "the arrow keeps canvas units");
    }

    #[test]
    fn lasso_capture_clicks_a_polygon_and_enter_closes_it() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = ToolKind::LassoSelect;
        let mut canvas = Canvas { zoom: 2.0, ..Canvas::default() };
        let corners = [[10.0, 10.0], [60.0, 10.0], [60.0, 40.0], [10.0, 40.0]];
        for p in corners {
            tool.begin(PenSample::from_pos(p), &mut canvas);
            tool.end(PenSample::from_pos([p[0] + 0.5, p[1]]), &mut canvas);
            assert!(tool.pending_lasso_capture.is_none(), "a click only lays a corner");
        }
        crate::interaction::react_lasso_keys(egui::Key::Backspace, egui::Modifiers::NONE, &mut tool, &mut canvas);
        crate::interaction::react_lasso_keys(egui::Key::Enter, egui::Modifiers::NONE, &mut tool, &mut canvas);
        assert_eq!(tool.pending_lasso_capture.as_deref(), Some(&corners[..3]));
        assert!(tool.lasso.points().is_empty());
    }

    #[test]
    fn lasso_erase_clicks_a_polygon_too() {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = ToolKind::LassoErase;
        let mut canvas = Canvas::default();
        let dot = |x: f32, y: f32| {
            let mut s = Stroke::with_style_and_smoothing([0, 0, 0, 255], 4.0, StrokeStyle::Default, SmoothingOptions::default());
            s.push(PenSample::from_pos([x, y]));
            s.push(PenSample::from_pos([x + 2.0, y]));
            s
        };
        canvas.add_stroke(dot(30.0, 30.0));
        canvas.add_stroke(dot(200.0, 200.0));
        let strokes = |c: &Canvas| c.layers[c.active_layer].strokes.len();
        for p in [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0], [1.0, 1.0]] {
            tool.begin(PenSample::from_pos(p), &mut canvas);
            assert_eq!(strokes(&canvas), 2, "nothing goes until the shape closes");
            tool.end(PenSample::from_pos(p), &mut canvas);
        }
        assert_eq!(strokes(&canvas), 1, "the click on the first corner erased the ink inside");
        assert!(tool.lasso.points().is_empty());
    }
    /// A pen stroke round a wobbly rectangle, ending back at its start.
    fn draw_rectangle(tool: &mut ActiveTool, canvas: &mut Canvas) {
        let corners = [[0.0, 0.0], [200.0, 4.0], [197.0, 120.0], [-3.0, 117.0], [0.0, 0.0]];
        tool.begin(PenSample::from_pos(corners[0]), canvas);
        for w in corners.windows(2) {
            for k in 1..=25 {
                let t = k as f32 / 25.0;
                let wob = ((k as f32) * 1.3).sin() * 1.5;
                let p = [w[0][0] + (w[1][0] - w[0][0]) * t + wob, w[0][1] + (w[1][1] - w[0][1]) * t - wob];
                tool.update(PenSample::from_pos(p), canvas);
            }
        }
    }

    fn pen() -> ActiveTool {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        tool.kind = ToolKind::Pen;
        tool.smoothing.kind = crate::canvas::smoothing::SmoothingType::None;
        tool
    }

    #[test]
    fn holding_the_pen_still_snaps_the_stroke_to_its_shape() {
        let (mut tool, mut canvas) = (pen(), Canvas::default());
        draw_rectangle(&mut tool, &mut canvas);
        let now = std::time::Instant::now();
        // Not held long enough yet: wake up when it will be.
        let wait = tool.tick_snap(now).expect("a hold is being timed");
        assert!(wait <= SNAP_HOLD);
        // Held: it snaps and starts to morph, overshooting on the way.
        assert!(tool.tick_snap(now + SNAP_HOLD).is_some());
        assert!(tool.tick_snap(now + SNAP_HOLD + std::time::Duration::from_millis(100)).is_some(), "still morphing");
        assert!(tool.tick_snap(now + SNAP_HOLD + std::time::Duration::from_secs(1)).is_none(), "settled");
        // The pen moving on after the snap changes nothing; lifting it
        // commits the shape with the brush it was drawn with.
        tool.update(PenSample::from_pos([500.0, 500.0]), &mut canvas);
        tool.end(PenSample::from_pos([500.0, 500.0]), &mut canvas);
        let s = &canvas.layers[0].strokes[0];
        let pts: Vec<[f32; 2]> = s.samples.iter().map(|p| p.pos).collect();
        assert!(pts.iter().all(|p| p[0] < 300.0 && p[1] < 300.0), "the drift after the snap is not in it");
        // Straight, level sides: every point on one of the rectangle's lines.
        let (xs, ys): (Vec<f32>, Vec<f32>) = pts.iter().map(|p| (p[0], p[1])).unzip();
        let (x0, x1) = (xs.iter().cloned().fold(f32::INFINITY, f32::min), xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
        let (y0, y1) = (ys.iter().cloned().fold(f32::INFINITY, f32::min), ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
        let on_side = |p: &[f32; 2]| [p[0] - x0, x1 - p[0], p[1] - y0, y1 - p[1]].iter().any(|d| d.abs() < 0.01);
        assert!(pts.iter().all(on_side), "a rectangle, not the wobbly stroke");
        // Closed, its end running a line's width on past its start.
        let back = pts[1..].iter().position(|p| dist2(*p, pts[0]) < 1e-6).expect("it comes back round to its start");
        let past: f32 = pts[back + 1..].windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum();
        assert!(past > 0.0 && past <= s.base_width + 6.0, "{past}");
        assert_eq!(canvas.undo_log.len(), 1, "one stroke, one undo step");
    }

    fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
    }

    #[test]
    fn no_snap_when_turned_off_or_when_the_pen_keeps_moving() {
        let (mut tool, mut canvas) = (pen(), Canvas::default());
        tool.shape_snap = false;
        draw_rectangle(&mut tool, &mut canvas);
        assert!(tool.tick_snap(std::time::Instant::now() + SNAP_HOLD * 2).is_none());
        tool.end(PenSample::from_pos([0.0, 0.0]), &mut canvas);
        assert!(canvas.layers[0].strokes[0].samples.len() > 100, "kept as drawn");

        // Lifted before the hold is up: kept as drawn.
        let (mut tool, mut canvas) = (pen(), Canvas::default());
        draw_rectangle(&mut tool, &mut canvas);
        tool.tick_snap(std::time::Instant::now());
        tool.end(PenSample::from_pos([0.0, 0.0]), &mut canvas);
        let n = canvas.layers[0].strokes[0].samples.len();
        assert!(n > 100, "{n}");
    }

    /// The Arrow tool and a slide with a box left and a box right, both
    /// `filled` so a press anywhere on them means them.
    fn arrow_slide(kind: RouteKind) -> (ActiveTool, Canvas) {
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig { arrow_route: kind, ..Default::default() });
        tool.kind = ToolKind::Arrow;
        let mut canvas = Canvas::default();
        for x in [0.0, 300.0] {
            canvas.add_shape(Shape::Rect { a: [x, 0.0], b: [x + 100.0, 100.0], color: [255; 4], stroke_width: 2.0, border: BorderStyle::Solid, filled: true, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 });
        }
        (tool, canvas)
    }

    fn draw_arrow(tool: &mut ActiveTool, canvas: &mut Canvas, from: [f32; 2], to: [f32; 2]) {
        let at = |pos| PenSample { pos, pressure: 1.0, tilt: [0.0; 2] };
        tool.begin(at(from), canvas);
        tool.update(at([(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5]), canvas);
        tool.update(at(to), canvas);
        tool.end(at(to), canvas);
    }

    fn last_route(canvas: &Canvas) -> &ArrowRoute {
        canvas.layers[0].shapes.last().and_then(Shape::route).expect("an arrow with a route")
    }

    #[test]
    fn an_arrow_drawn_from_box_to_box_holds_on_to_both() {
        for kind in RouteKind::ALL {
            let (mut tool, mut canvas) = arrow_slide(kind);
            // Before the press the box under the pointer is marked.
            assert_eq!(tool.arrow_marks(Some([50.0, 30.0]), &canvas).len(), 1);
            assert!(tool.arrow_marks(Some([200.0, 300.0]), &canvas).is_empty());
            let steps = canvas.undo_log.len();
            draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [350.0, 70.0]);
            assert_eq!(canvas.undo_log.len(), steps + 1, "{kind:?}");
            let r = last_route(&canvas);
            assert_eq!(r.kind, kind);
            assert!(r.is_held() && r.from.unwrap().obj != r.to.unwrap().obj, "{r:?}");
            assert!(tool.in_progress_shape.is_none());
        }
    }

    /// Begun in the open, an arrow is a plain one wherever it ends.
    #[test]
    fn an_arrow_begun_in_the_open_is_a_plain_arrow() {
        let (mut tool, mut canvas) = arrow_slide(RouteKind::Straight);
        for to in [[350.0, 70.0], [200.0, 500.0]] {
            draw_arrow(&mut tool, &mut canvas, [200.0, 300.0], to);
            assert!(tool.loose.is_none(), "no slide is asked for");
            let Some(Shape::Arrow { a, b, route, .. }) = canvas.layers[0].shapes.last() else { panic!("an arrow") };
            assert_eq!((*a, *b), ([200.0, 300.0], to));
            assert!(route.as_ref().is_none_or(|r| !r.is_attached()));
        }
        // While it is drawn, what it passes over is not marked.
        tool.begin(PenSample::from_pos([200.0, 300.0]), &mut canvas);
        tool.update(PenSample::from_pos([350.0, 70.0]), &mut canvas);
        assert!(tool.arrow_marks(None, &canvas).is_empty());
        tool.cancel();
        // Alt attaches it all the same.
        tool.select.alt = true;
        draw_arrow(&mut tool, &mut canvas, [200.0, 300.0], [350.0, 70.0]);
        let r = last_route(&canvas);
        assert!(r.from.is_none() && r.to.is_some(), "{r:?}");
    }

    #[test]
    fn an_arrow_from_an_object_into_the_open_waits_for_a_slide() {
        let (mut tool, mut canvas) = arrow_slide(RouteKind::Curved);
        let (steps, stamp) = (canvas.undo_log.len(), canvas.edit_stamp());
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [150.0, 400.0]);
        assert_eq!(canvas.edit_stamp(), stamp, "it is not on the slide yet");
        assert_eq!(tool.loose.as_ref().map(|l| l.at), Some([150.0, 400.0]));
        assert!(matches!(tool.preview_shape(), Some(Shape::Arrow { .. })), "but it shows");
        assert!(tool.arrow_marks(Some([350.0, 70.0]), &canvas).is_empty());
        // Left as it is: attached where it began, one undo step.
        tool.settle_loose(&mut canvas);
        assert!(tool.loose.is_none() && tool.preview_shape().is_none());
        let r = last_route(&canvas);
        assert!(r.from.is_some() && r.to.is_none(), "{r:?}");
        assert_eq!(canvas.undo_log.len(), steps + 1);
        // The next press leaves it as it is too, and starts its own arrow.
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [150.0, 500.0]);
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [350.0, 70.0]);
        assert_eq!(canvas.layers[0].shapes.len(), 5);
        assert!(tool.loose.is_none() && last_route(&canvas).is_held());
        // A click beside the edge that slipped asks nothing and draws nothing.
        draw_arrow(&mut tool, &mut canvas, [108.0, 30.0], [113.0, 31.0]);
        assert!(tool.loose.is_none() && canvas.layers[0].shapes.len() == 5);
    }

    /// The box of the slide at `[50, 30]` stands in for the circle.
    fn led() -> (ActiveTool, Canvas) {
        let (mut tool, mut canvas) = arrow_slide(RouteKind::Curved);
        canvas.settle_arrows();
        tool.kind = ToolKind::Select;
        let from = Hold { at: None, ..canvas.arrow_target([50.0, 30.0], 1.0, false).unwrap() };
        tool.lead_from(from, [50.0, 50.0]);
        tool.sync_arrow(1, &canvas, true);
        (tool, canvas)
    }

    #[test]
    fn an_arrow_led_from_a_circle_goes_on_until_it_is_on_an_object() {
        let at = PenSample::from_pos;
        // With the magnet off too: it is there to be connected.
        for magnet in [true, false] {
            let (mut tool, mut canvas) = led();
            tool.select.arrow_snap = magnet;
            assert!(tool.leads() && tool.kind == ToolKind::Arrow);
            assert!(tool.preview_shape().is_none(), "the pointer is still on the circle");
            tool.lead_to([200.0, 300.0], &canvas);
            assert!(matches!(tool.preview_shape(), Some(Shape::Arrow { .. })), "it follows with no button held");
            // Clicks on the circle and in the open miss.
            for miss in [[50.0, 50.0], [200.0, 300.0]] {
                tool.begin(at(miss), &mut canvas);
                tool.end(at(miss), &mut canvas);
                assert!(tool.leads() && canvas.layers[0].shapes.len() == 2);
            }
            // So does a press the pen takes over from the mouse.
            tool.begin(at([350.0, 70.0]), &mut canvas);
            tool.cancel();
            assert!(tool.leads());
            tool.begin(at([350.0, 70.0]), &mut canvas);
            tool.end(at([350.0, 70.0]), &mut canvas);
            assert!(!tool.leads() && tool.in_progress_shape.is_none());
            assert!(last_route(&canvas).is_held());
        }
        // Dragged from the circle to the object, as any arrow.
        let (mut tool, mut canvas) = led();
        draw_arrow(&mut tool, &mut canvas, [50.0, 50.0], [350.0, 70.0]);
        assert!(!tool.leads() && last_route(&canvas).is_held());
    }

    #[test]
    fn a_waiting_arrow_goes_with_its_slide_its_tool_and_its_object() {
        let drops = |change: &dyn Fn(&mut ActiveTool, &mut Canvas) -> (usize, bool)| {
            let (mut tool, mut canvas) = led();
            tool.lead_to([200.0, 300.0], &canvas);
            let (slide, editable) = change(&mut tool, &mut canvas);
            tool.sync_arrow(slide, &canvas, editable);
            !tool.leads() && tool.in_progress_shape.is_none()
        };
        assert!(!drops(&|_, _| (1, true)), "nothing happened");
        assert!(drops(&|_, _| (2, true)), "another slide");
        assert!(drops(&|_, _| (1, false)), "locked");
        assert!(drops(&|t, _| {
            t.kind = ToolKind::Pen;
            (1, true)
        }));
        assert!(drops(&|_, c| {
            c.delete_objects(0, &[], &[0]);
            (1, true)
        }), "what it starts on is gone");
        // Something else put in under it: it still starts on the same box.
        let (mut tool, mut canvas) = led();
        canvas.delete_objects(0, &[], &[1]);
        let far = canvas.layers[0].shapes[0].clone();
        canvas.layers[0].shapes.insert(0, { let mut s = far; s.translate([900.0, 0.0]); s });
        canvas.layers[0].rev += 1;
        tool.sync_arrow(1, &canvas, true);
        assert_eq!(tool.arrow_on[0].and_then(|h| h.obj), Some(crate::canvas::hit::ObjRef::Shape(1)));
        // The one let go in the open likewise.
        let (mut tool, mut canvas) = arrow_slide(RouteKind::Curved);
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [150.0, 400.0]);
        tool.sync_arrow(0, &canvas, true);
        tool.sync_arrow(0, &canvas, true);
        assert!(tool.loose.is_some());
        canvas.delete_objects(0, &[], &[0]);
        tool.sync_arrow(0, &canvas, true);
        assert!(tool.loose.is_none());
    }

    #[test]
    fn the_magnet_off_leaves_arrows_free_unless_alt_is_held() {
        let (mut tool, mut canvas) = arrow_slide(RouteKind::Straight);
        tool.select.arrow_snap = false;
        assert!(tool.arrow_marks(Some([50.0, 30.0]), &canvas).is_empty());
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [350.0, 70.0]);
        let Some(Shape::Arrow { a, b, route, .. }) = canvas.layers[0].shapes.last() else { panic!("an arrow") };
        assert_eq!((*a, *b), ([50.0, 30.0], [350.0, 70.0]));
        assert!(route.as_ref().is_none_or(|r| !r.is_attached()));
        // Alt: the very spot under the pointer, magnet or not.
        tool.select.alt = true;
        draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [350.0, 70.0]);
        let r = last_route(&canvas);
        assert!(r.is_held() && r.from.unwrap().at.is_some() && r.to.unwrap().at.is_some(), "{r:?}");
    }

    #[test]
    fn an_arrow_drawn_on_one_picture_stays_a_plain_mark() {
        for kind in RouteKind::ALL {
            let (mut tool, mut canvas) = arrow_slide(kind);
            draw_arrow(&mut tool, &mut canvas, [30.0, 30.0], [70.0, 70.0]);
            let Some(Shape::Arrow { a, b, route, .. }) = canvas.layers[0].shapes.last() else { panic!("an arrow") };
            assert_eq!((*a, *b), ([30.0, 30.0], [70.0, 70.0]));
            assert!(route.as_ref().is_none_or(|r| !r.is_attached()), "{kind:?}");
        }
    }

    /// A picture kept as its layer's background plate, 100 × 100 at `x`:
    /// a frozen frame, or a capture from before captures were objects.
    fn plate_at(x: f32) -> crate::canvas::canvas::LayerImage {
        crate::canvas::canvas::LayerImage { png: vec![7; 4], size: [100, 100], logical_size: [100.0, 100.0], canvas_origin: [x, 0.0], capture_zoom: 1.0 }
    }

    #[test]
    fn an_arrow_attaches_to_captures_never_selected_before() {
        for kind in RouteKind::ALL {
            // Each capture on a layer of its own, the ink on a third.
            let (mut tool, _) = arrow_slide(kind);
            let mut canvas = Canvas::default();
            canvas.layers[0].image = Some(plate_at(0.0));
            for image in [Some(plate_at(300.0)), None] {
                canvas.layers.push(crate::canvas::canvas::Layer { image, ..Default::default() });
            }
            canvas.active_layer = 2;
            assert_eq!(tool.arrow_marks(Some([50.0, 30.0]), &canvas).len(), 1, "marked under the pointer");
            assert!(canvas.layers[0].image.is_some(), "pointing at it changes nothing");
            draw_arrow(&mut tool, &mut canvas, [50.0, 30.0], [350.0, 70.0]);
            let r = canvas.layers[2].shapes.last().and_then(Shape::route).expect("an arrow with a route");
            assert!(r.is_held(), "{r:?}");
            let (from, to) = (canvas.layers[0].shapes[0].anchor(), canvas.layers[1].shapes[0].anchor());
            assert_eq!((r.from.unwrap().obj, r.to.unwrap().obj), (from, to));

            // It follows, and undoing everything gives the captures back.
            let tip = |c: &Canvas| c.layers[2].shapes[0].arrow_line().unwrap().last().copied().unwrap();
            let before = tip(&canvas);
            canvas.transform_objects(1, &[], &[0], &crate::canvas::affine::Affine::translate([500.0, 0.0]));
            canvas.settle_arrows();
            assert!(tip(&canvas)[0] > before[0] + 400.0);
            canvas.undo();
            canvas.undo();
            assert!(canvas.layers[2].shapes.is_empty(), "one undo takes the arrow back");
            canvas.redo();
            canvas.settle_arrows();
            assert_eq!(tip(&canvas), before);
            canvas.undo();
            canvas.undo();
            assert!(canvas.layers[0].image.is_some() && canvas.layers[1].image.is_some(), "as they were");
        }
    }

    #[test]
    fn a_capture_and_an_object_on_the_same_layer_can_be_joined() {
        for flipped in [false, true] {
            let (mut tool, mut canvas) = arrow_slide(RouteKind::Curved);
            // The box on the left is 0; the capture lies where the other was.
            canvas.delete_objects(0, &[], &[1]);
            canvas.layers[0].image = Some(plate_at(300.0));
            let (a, b) = ([50.0, 30.0], [350.0, 70.0]);
            if flipped { draw_arrow(&mut tool, &mut canvas, b, a) } else { draw_arrow(&mut tool, &mut canvas, a, b) }
            let shapes = &canvas.layers[0].shapes;
            assert!(matches!(shapes[..], [Shape::Raster { .. }, Shape::Rect { .. }, Shape::Arrow { .. }]), "{}", shapes.len());
            let r = last_route(&canvas);
            let ends = (r.from.expect("attached").obj, r.to.expect("attached").obj);
            let (capture, rect) = (shapes[0].anchor(), shapes[1].anchor());
            assert_eq!(ends, if flipped { (capture, rect) } else { (rect, capture) });
        }
    }
}
