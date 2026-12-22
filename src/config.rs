//! User-tunable application configuration.
//!
//! `AppConfig` holds preferences that survive across runs (default tool, pen
//! size, color, hotkey strings, etc.). It is serialised to RON and loaded at
//! startup by `crate::persistence`.

use serde::{Deserialize, Serialize};

use crate::canvas::smoothing::SmoothingOptions;
use crate::canvas::stroke::StrokeStyle;
use crate::tools::arrange::PackMode;
use crate::tools::beside::{BesideFit, BesideSide};

/// Pen-input smoothing preset.
///
/// Three buckets trade off latency vs. line smoothness. The active level
/// drives both the One Euro filter's parameters (input side) and how many
/// moving-average passes are applied to the subdivided polyline (render
/// side). Persisted so the user's preferred level survives restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmoothingLevel {
    /// Almost-passthrough — least latency, most jitter visible.
    Low,
    /// Balanced default — kills jitter without obvious lag.
    Medium,
    /// Heavy smoothing — looks immaculate but adds a slight visible lag.
    High,
}

impl SmoothingLevel {
    pub fn label(&self) -> &'static str {
        match self {
            SmoothingLevel::Low    => "Low",
            SmoothingLevel::Medium => "Medium",
            SmoothingLevel::High   => "High",
        }
    }
    /// Number of symmetric MA passes to run over the subdivided polyline
    /// positions at render time. More passes = smoother curve.
    pub fn position_passes(&self) -> usize {
        // Each pass is a causal EMA with α = 0.7 (≈ 3-sample time
        // constant). Multiple passes compound the effective tail
        // length. Causal smoothing means new pen samples never alter
        // past positions, so there is no mid-stroke ringing wobble.
        match self {
            // Zero passes = raw control points fed straight into the
            // quad-Bezier subdivision. No smoothing.
            SmoothingLevel::Low    => 0,
            // Moderate damping — ~6-sample tail (~30 ms at 200 Hz).
            SmoothingLevel::Medium => 2,
            // Heavy damping — ~12-sample tail (~60 ms at 200 Hz).
            SmoothingLevel::High   => 4,
        }
    }
}

fn default_smoothing_level() -> SmoothingLevel { SmoothingLevel::Medium }

/// Preferred container for screen recordings.
///
/// `Mp4IfAvailable` falls back to GIF when `ffmpeg` is not on PATH —
/// MP4 needs an external encoder we shell out to; bundling libx264
/// would dwarf the binary. Default `GifOnly` keeps zero-dep
/// recording working out of the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RecordingFormat {
    #[default]
    GifOnly,
    Mp4IfAvailable,
}

/// What Ctrl+Tab / Ctrl+Shift+Tab step through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SlideTabOrder {
    /// Next / previous slide by number, wrapping round.
    #[default]
    Sequential,
    /// Slides in the order they were last visited, like Alt+Tab: a tap
    /// flips back to the previous slide, holding Ctrl goes further back.
    RecentlyUsed,
}

/// Persistent user preferences. Changing fields here is a breaking change to
/// the on-disk format; if we add fields later, give them `#[serde(default)]`
/// so old config files still load.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Default base pen width in logical pixels. Pressure scales the actual
    /// rendered width between 0 and this value.
    pub default_pen_size: f32,

    /// RGBA color used by the pen tool, in 0..=255 range per channel.
    pub default_pen_color: [u8; 4],

    /// Number of canvases created on first launch.
    pub initial_canvas_count: usize,

    /// Hotkey to toggle the main overlay visibility (parsed by global-hotkey).
    pub hotkey_toggle_overlay: String,

    /// Hotkey to take a screenshot composited with annotations.
    pub hotkey_screenshot: String,

    /// Where to save screenshots. If `None`, falls back to the user's
    /// pictures dir + `on-screen-notes/`.
    pub screenshot_dir: Option<std::path::PathBuf>,

    /// Background opacity for the overlay window, 0.0 (fully transparent —
    /// see what's behind) to 1.0 (fully opaque dark card). Persisted so the
    /// user's preferred dimming survives restarts. `#[serde(default)]` keeps
    /// old config files loading.
    #[serde(default = "default_bg_opacity")]
    pub bg_opacity: f32,

    /// Background tint RGB (0..=255 per channel) used when `bg_opacity > 0`.
    /// Defaults to near-black so old behaviour is preserved.
    #[serde(default = "default_bg_color")]
    pub bg_color: [u8; 3],

    /// Pinned colour palette shown in the toolbar. Editable at runtime via
    /// the colour picker (right-click a swatch). Persisted so the user's
    /// custom palette survives restarts. `#[serde(default)]` falls back to
    /// the built-in palette for older config files.
    #[serde(default = "default_palette")]
    pub palette: Vec<[u8; 4]>,

    /// Active pen-input smoothing preset.
    #[serde(default = "default_smoothing_level")]
    pub smoothing_level: SmoothingLevel,

    /// Last-used stroke style for the Pen / FreehandArrow tools. Persisted
    /// so a user who prefers the pencil look does not have to re-pick it
    /// every launch.
    #[serde(default)]
    pub default_stroke_style: StrokeStyle,

    /// Pressure-curve exponent applied to raw pen pressure before width
    /// is computed (`width ∝ raw.powf(curve)`). 1.0 = linear; <1.0 =
    /// lighter touch (amplify low pressure); >1.0 = heavier touch.
    /// Persisted so the user's calibration survives restarts.
    #[serde(default = "default_pressure_curve")]
    pub pressure_curve: f32,

    /// Preferred output container for recordings. `Mp4IfAvailable`
    /// auto-falls-back to GIF when `ffmpeg` is missing.
    #[serde(default)]
    pub recording_format: RecordingFormat,

    /// Krita-style smoothing options. Default `kind = Adaptive` keeps
    /// the legacy pipeline; other modes route through the new
    /// per-stroke algorithms in `canvas::smoothing`. `#[serde(default)]`
    /// keeps older config files loading without the field.
    #[serde(default)]
    pub smoothing: SmoothingOptions,

    /// Where to find FFmpeg (the `ffmpeg` exe or its folder), set by
    /// "Locate ffmpeg…". `None` searches the usual places; see
    /// `media::ffmpeg`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg_path: Option<std::path::PathBuf>,

    /// The slide panel (bottom-left) is open rather than folded down to its
    /// slide-count tab.
    #[serde(default = "default_slide_panel_open")]
    pub slide_panel_open: bool,

    /// Each slide the main window goes to is fitted to show everything
    /// on it, so it looks the same on any screen, instead of coming back
    /// at the view it was left at. Off until switched on in the settings.
    #[serde(default)]
    pub fit_on_slide_change: bool,

    /// What Ctrl+Tab / Ctrl+Shift+Tab step through; switched from the
    /// slide panel.
    #[serde(default)]
    pub slide_tab_order: SlideTabOrder,

    /// The arrange bar's "keep apart" switch: aligning slides objects
    /// until they touch instead of piling them on top of each other.
    #[serde(default = "default_arrange_apart")]
    pub arrange_apart: bool,

    /// Shape snap: holding the pen still at the end of a stroke turns it
    /// into the line, polygon or ellipse it was meant to be. On unless
    /// turned off in the settings.
    #[serde(default = "default_shape_snap")]
    pub shape_snap: bool,

    /// How the Arrow tool's arrows run: straight, curved or in right
    /// angles (the toolbar's buttons beside the tool).
    #[serde(default)]
    pub arrow_route: crate::canvas::arrow::RouteKind,

    /// Arrow ends attach to the objects they are put on, and follow them
    /// (the toolbar's magnet).
    #[serde(default = "default_shape_snap")]
    pub arrow_snap: bool,
    /// The keys that select the next object go along an arrow that leaves
    /// the selection that way first, through the circles that join slides
    /// too. On unless turned off in the settings.
    #[serde(default = "default_shape_snap")]
    pub follow_arrows: bool,
    /// Smart guides: a selection being moved lines up with the objects
    /// around it. On unless turned off in the settings.
    #[serde(default = "default_shape_snap")]
    pub smart_guides: bool,
    /// Resizing a selection keeps its proportions, from the corners and
    /// the sides alike. On unless turned off in the settings; off, the
    /// handles stretch it where its objects can be stretched.
    #[serde(default = "default_shape_snap")]
    pub keep_proportions: bool,
    /// The arrange bar's "dim the rest": while objects are selected,
    /// everything else on the slide fades back. Off until switched on.
    #[serde(default)]
    pub dim_unselected: bool,
    /// What the slide window leaves out of its UI (its bar's View menu).
    #[serde(default)]
    pub slide_window_ui: SlideWindowUi,
    /// Picture search: find's "pictures like this" lists pictures of the
    /// same subject, and typed words find the pictures that show them,
    /// from a vision model run on the GPU or CPU (`canvas::picture_vectors`).
    /// Off until switched on in the settings, as it downloads about 215 MB
    /// the first time, and 570 MB more the first time words are looked for.
    #[serde(default)]
    pub picture_search: bool,

    /// The browser extension's way in (`browser_link`): pictures, GIFs
    /// and videos sent from the browser land on the slide. On unless
    /// turned off in the settings; it listens on this computer only, and
    /// an extension must be let in once before it can send.
    #[serde(default = "default_shape_snap")]
    pub browser_link: bool,
    /// The port it listens on (the extension's options say the same).
    #[serde(default = "default_browser_link_port")]
    pub browser_link_port: u16,

    /// How the arrange bar's Pack lays objects out: the tightest block,
    /// rows or columns. Picked from the arrow beside it.
    #[serde(default)]
    pub pack_mode: PackMode,

    /// A picture, GIF or video dropped, pasted or inserted while one is
    /// selected takes its height or width (or keeps its own size, off)…
    #[serde(default)]
    pub beside_fit: BesideFit,

    /// …and lands on this side of it.
    #[serde(default)]
    pub beside_side: BesideSide,

    /// A row of pictures built up so that reaches the edge of the view
    /// goes on below, under its start. Off: it goes on to the side.
    #[serde(default = "default_shape_snap")]
    pub beside_wrap: bool,

    /// The paper a new drawing pad gets: the last one picked, straight
    /// RGBA (alpha is its opacity). White to start.
    #[serde(default = "default_pad_paper")]
    pub pad_paper: [u8; 4],

    /// The paper grain last picked on a pad (`canvas::grain`): its size
    /// and strength, which a pad gets when its grain is switched on…
    #[serde(default)]
    pub pad_grain: crate::canvas::grain::Grain,

    /// …and whether a new pad starts with it. Off to start.
    #[serde(default)]
    pub pad_grain_on: bool,

    /// How much of the paper's grain each pad brush's strokes take
    /// (`canvas::pad::BrushGrain`); none to start.
    #[serde(default)]
    pub pad_brush_grain: crate::canvas::pad::BrushGrain,

    /// How big the UI is drawn — toolbar, panels, bars, popups — as a
    /// multiple of the system's own scaling (1.0 = 100 %). The slides
    /// keep their size on screen: the views are rescaled with it. One of
    /// `UI_SCALES`; picked in the settings or with `canvas.ui_scale_*`.
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,

    /// The UI's accent: what marks the tool in use, a switch that is on,
    /// the picked option, the selection on the canvas (`ui::theme`). Its
    /// near-white default keeps the UI black, white and grey.
    #[serde(default = "default_accent")]
    pub accent: [u8; 3],

    /// The media folder's pictures, videos and GIFs go by names with no
    /// file type (`persistence::media_files`), so Explorer shows no
    /// previews and opens none of them, and the folder is hidden. Files
    /// already there are renamed the next time the app starts.
    #[serde(default)]
    pub hide_media_files: bool,

    /// Pictures added since the last start are compressed to lossless
    /// WebP at each start (`persistence::compress`). Turned on the first
    /// time the user compresses the media folder.
    #[serde(default)]
    pub compress_pictures: bool,
}

fn default_accent() -> [u8; 3] { crate::ui::theme::MONO }

fn default_ui_scale() -> f32 { 1.0 }

/// The UI sizes on offer, smallest first.
pub const UI_SCALES: [f32; 9] = [0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

/// The UI size `steps` places from `now` in `UI_SCALES`, stopping at
/// either end. A size between two steps (a hand-edited config) goes to
/// the next one that way.
pub fn ui_scale_step(now: f32, steps: i8) -> f32 {
    let mut at = now;
    for _ in 0..steps.unsigned_abs() {
        at = if steps > 0 {
            UI_SCALES.iter().copied().find(|&s| s > at + 1e-3).unwrap_or(UI_SCALES[UI_SCALES.len() - 1])
        } else {
            UI_SCALES.iter().rev().copied().find(|&s| s < at - 1e-3).unwrap_or(UI_SCALES[0])
        };
    }
    at
}

/// A UI size from the config, kept to what the settings offer.
pub fn clamp_ui_scale(s: f32) -> f32 {
    if s.is_finite() { s.clamp(UI_SCALES[0], UI_SCALES[UI_SCALES.len() - 1]) } else { 1.0 }
}

#[cfg(test)]
mod ui_scale_tests {
    use super::*;

    #[test]
    fn ui_scale_steps_through_the_sizes_and_stops_at_the_ends() {
        assert_eq!(ui_scale_step(1.0, 1), 1.1);
        assert_eq!(ui_scale_step(1.0, -1), 0.9);
        assert_eq!(ui_scale_step(1.0, 2), 1.25);
        assert_eq!(ui_scale_step(2.0, 1), 2.0);
        assert_eq!(ui_scale_step(0.75, -1), 0.75);
        // Between two sizes (a hand-edited config): to the next one that way.
        assert_eq!(ui_scale_step(1.05, 1), 1.1);
        assert_eq!(ui_scale_step(1.05, -1), 1.0);
        assert_eq!(clamp_ui_scale(9.0), 2.0);
        assert_eq!(clamp_ui_scale(f32::NAN), 1.0);
    }

    #[test]
    fn a_config_without_an_accent_loads_monochrome() {
        let cfg = AppConfig { accent: [64, 156, 255], ..AppConfig::default() };
        let text = ron::to_string(&cfg).unwrap();
        assert!(text.contains(",accent:(64,156,255)"), "{text}");
        let old: AppConfig = ron::from_str(&text.replace(",accent:(64,156,255)", "")).unwrap();
        assert_eq!(old.accent, crate::ui::theme::MONO);
    }

    #[test]
    fn a_config_without_fit_on_slide_change_loads_with_it_off() {
        let cfg = AppConfig { fit_on_slide_change: true, ..AppConfig::default() };
        let text = ron::to_string(&cfg).unwrap();
        assert!(text.contains(",fit_on_slide_change:true"), "{text}");
        let old: AppConfig = ron::from_str(&text.replace(",fit_on_slide_change:true", "")).unwrap();
        assert!(!old.fit_on_slide_change);
    }

    #[test]
    fn a_config_without_a_ui_scale_loads_at_100_percent() {
        let cfg = AppConfig { ui_scale: 1.5, ..AppConfig::default() };
        let text = ron::to_string(&cfg).unwrap();
        assert!(text.contains(",ui_scale:1.5"), "{text}");
        let old: AppConfig = ron::from_str(&text.replace(",ui_scale:1.5", "")).unwrap();
        assert_eq!(old.ui_scale, 1.0);
    }
}

fn default_pad_paper() -> [u8; 4] { [255, 255, 255, 255] }

fn default_slide_panel_open() -> bool { true }

fn default_arrange_apart() -> bool { true }
fn default_shape_snap() -> bool { true }
fn default_browser_link_port() -> u16 { crate::browser_link::DEFAULT_PORT }

fn default_pressure_curve() -> f32 { 1.0 }

fn default_bg_opacity() -> f32 { 0.0 }
fn default_bg_color() -> [u8; 3] { [0, 0, 0] }

pub fn default_palette() -> Vec<[u8; 4]> {
    vec![
        [232, 71,  71,  255], // red
        [255, 158, 35,  255], // orange
        [240, 215, 55,  255], // yellow
        [83,  201, 91,  255], // green
        [40,  165, 235, 255], // sky blue
        [120, 100, 230, 255], // violet
        [240, 240, 240, 255], // white
        [30,  30,  35,  255], // near-black
    ]
}

/// The parts of its UI the slide window leaves out, from its bar's View
/// menu. All shown at first; Tab still hides everything at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlideWindowUi {
    /// No layer panel.
    pub hide_layers: bool,
    /// No play bars on videos and GIFs.
    pub hide_media_bars: bool,
    /// The bar shows only while the pointer is near the window's top.
    pub bar_autohide: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            // 6 px is a comfortable mid-width for a typical pen tip.
            default_pen_size: 6.0,
            // Opaque red — easy to see over arbitrary backgrounds.
            default_pen_color: [220, 30, 30, 255],
            // Three blank canvases gives the user something to switch into
            // immediately when they press the right-arrow key.
            initial_canvas_count: 3,
            // Reasonable defaults; user can edit on disk.
            hotkey_toggle_overlay: "ctrl+shift+KeyN".into(),
            hotkey_screenshot:     "ctrl+shift+KeyS".into(),
            screenshot_dir: None,
            bg_opacity: 0.0,
            bg_color: [0, 0, 0],
            palette: default_palette(),
            smoothing_level: SmoothingLevel::Medium,
            default_stroke_style: StrokeStyle::Default,
            pressure_curve: 1.0,
            recording_format: RecordingFormat::default(),
            smoothing: SmoothingOptions::default(),
            ffmpeg_path: None,
            slide_panel_open: true,
            fit_on_slide_change: false,
            slide_tab_order: SlideTabOrder::default(),
            arrange_apart: true,
            shape_snap: true,
            arrow_route: Default::default(),
            arrow_snap: true,
            follow_arrows: true,
            smart_guides: true,
            keep_proportions: true,
            ui_scale: 1.0,
            accent: default_accent(),
            dim_unselected: false,
            slide_window_ui: SlideWindowUi::default(),
            picture_search: false,
            browser_link: true,
            browser_link_port: default_browser_link_port(),
            pack_mode: PackMode::default(),
            beside_fit: BesideFit::default(),
            beside_side: BesideSide::default(),
            beside_wrap: true,
            pad_paper: default_pad_paper(),
            pad_grain: crate::canvas::grain::Grain::DEFAULT,
            pad_grain_on: false,
            pad_brush_grain: crate::canvas::pad::BrushGrain::default(),
            hide_media_files: false,
            compress_pictures: false,
        }
    }
}
