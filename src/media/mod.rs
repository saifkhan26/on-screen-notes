//! Videos and animated GIFs on the canvas.
//!
//! A media object is a `Shape::Raster` whose `media` field names a file
//! in `persistence::paths::media_dir()`. The slide stores only that name
//! and a small poster frame. Everything that moves — decoders, clocks,
//! GPU textures — lives in `MediaHub`, outside the canvas, so playing a
//! video never marks a slide dirty or lands in the undo history.

pub mod drawings;
pub mod ffmpeg;
pub mod gif_player;
pub mod import;
pub mod pureref;
pub mod pureref_sync;
pub mod video_player;
pub mod ytdlp;

use crate::canvas::canvas::Canvas;
use crate::canvas::shape::{MediaKind, MediaMeta};
use drawings::{Drawings, Scan};
use egui::{ColorImage, ImageData, TextureHandle, TextureId, TextureOptions};
use gif_player::{GifData, GifPlayer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use video_player::VideoPlayer;

/// A playback command from the control bar or a hotkey.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    TogglePlay,
    /// Pause and move this many frames (negative = back).
    Step(i64),
    /// Pause and move this many drawings (negative = back): to the first
    /// frame that shows another drawing, past the frames that hold one.
    Drawing(i64),
    /// Jump to a time. `preview` while the scrubber is being dragged.
    Seek { secs: f64, preview: bool },
    ToggleLoop,
}

/// What the control bar shows for one object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerStatus {
    pub playing: bool,
    pub looping: bool,
    /// Current position, seconds.
    pub pos: f64,
    pub duration: Option<f64>,
    /// Index of the frame on screen.
    pub frame: u64,
    pub frames: Option<u64>,
    /// Waiting for the first frame or a seek.
    pub loading: bool,
    pub error: Option<String>,
    /// A video that cannot play until FFmpeg is installed.
    pub needs_ffmpeg: bool,
    /// Where the drawing changes, once known.
    pub drawings: Option<Arc<Drawings>>,
}

enum Player {
    Gif(GifPlayer),
    Video(Box<VideoPlayer>),
}

impl Player {
    fn tick(&mut self, now: Instant) {
        match self {
            Player::Gif(p) => p.tick(now),
            Player::Video(p) => p.tick(now),
        }
    }

    fn frame(&self) -> Option<&Arc<ColorImage>> {
        match self {
            Player::Gif(p) => p.frame(),
            Player::Video(p) => p.frame(),
        }
    }

    fn position(&self) -> f64 {
        match self {
            Player::Gif(p) => p.position(),
            Player::Video(p) => p.position(),
        }
    }

    fn is_playing(&self) -> bool {
        match self {
            Player::Gif(p) => p.is_playing(),
            Player::Video(p) => p.is_playing(),
        }
    }

    fn command(&mut self, cmd: Cmd) {
        match self {
            Player::Gif(p) => p.command(cmd),
            Player::Video(p) => p.command(cmd, Instant::now()),
        }
    }

    /// The frame steps count from: the one asked for, which may still be
    /// on its way to the screen.
    fn aim(&self) -> u64 {
        match self {
            Player::Gif(p) => p.aim(),
            Player::Video(p) => p.aim(),
        }
    }

    fn neighbour(&self, step: i8) -> Option<&Arc<ColorImage>> {
        match self {
            Player::Gif(p) => p.neighbour(isize::from(step)),
            Player::Video(p) => p.neighbour(i64::from(step)),
        }
    }
}

struct Entry {
    player: Player,
    meta: Option<MediaMeta>,
    texture: Option<TextureHandle>,
    /// The frame now in `texture` (with the onion skin, if on).
    uploaded: Option<Arc<ColorImage>>,
    /// Which frames `uploaded` was made from — the shown one and the two
    /// onion-skin ones, by address — to skip remaking it.
    made_from: [usize; 3],
    /// `MediaHub::tick` when the object was last seen on screen.
    seen: u64,
    /// The user played, stepped or sought it since it came on screen: a
    /// video is then read for its drawings as soon as it is paused.
    touched: bool,
    /// Where a video's drawing changes (a GIF's player knows its own).
    scan: Option<Arc<Scan>>,
    /// Drawings to move by once it is known where they are.
    jump: i64,
    /// Long side of its poster in pixels (`poster_long`), once asked for:
    /// what shows while a video is dormant.
    poster: Option<f32>,
}

impl Entry {
    fn status(&self) -> PlayerStatus {
        match &self.player {
            Player::Gif(p) => p.status(self.meta.as_ref()),
            Player::Video(p) => PlayerStatus {
                drawings: self.scan.as_ref().and_then(|s| s.drawings()).cloned(),
                ..p.status(self.meta.as_ref())
            },
        }
    }

    /// A jump to another drawing that has to wait until it is known
    /// where the drawings are.
    fn jump_pending(&self) -> bool {
        self.jump != 0
    }

    /// Read a paused video for its drawings once the user has touched
    /// it, and carry out a jump that waited for them.
    fn find_drawings(&mut self, scans: &mut HashMap<PathBuf, Arc<Scan>>) {
        if let Player::Video(v) = &self.player {
            if self.scan.is_none() && self.touched && !v.is_playing() {
                self.scan = match scans.get(v.path()) {
                    Some(s) => Some(Arc::clone(s)),
                    None => v.scan_drawings().inspect(|s| {
                        scans.insert(v.path().to_path_buf(), Arc::clone(s));
                    }),
                };
            }
        }
        if self.jump == 0 { return; }
        let st = self.status();
        if let Some(d) = &st.drawings {
            // A GIF's steps wrap round its ends, as it does.
            let by = d.step(self.player.aim(), std::mem::take(&mut self.jump), matches!(self.player, Player::Gif(_)));
            if by != 0 { self.player.command(Cmd::Step(by)); }
        } else if st.error.is_some() || st.needs_ffmpeg || self.scan.as_ref().is_some_and(|s| s.done()) {
            // It will never be known.
            self.jump = 0;
        }
    }

    /// Put the frame on show into the texture — with `onion` and paused,
    /// its neighbours ghosted in (`onion_skin`).
    fn upload(&mut self, ctx: &egui::Context, id: u64, onion: bool) {
        let Some(frame) = self.player.frame() else { return };
        let ghosts = if onion && !self.player.is_playing() {
            [self.player.neighbour(-1), self.player.neighbour(1)]
        } else {
            [None, None]
        };
        let addr = |f: Option<&Arc<ColorImage>>| f.map_or(0, |f| Arc::as_ptr(f) as usize);
        let made_from = [addr(Some(frame)), addr(ghosts[0]), addr(ghosts[1])];
        if self.uploaded.is_some() && self.made_from == made_from { return; }
        let shown = if ghosts.iter().any(Option::is_some) {
            Arc::new(onion_skin(frame, ghosts[0].map(|g| &**g), ghosts[1].map(|g| &**g)))
        } else {
            Arc::clone(frame)
        };
        self.made_from = made_from;
        let frame = &shown;
        let image = ImageData::Color(Arc::clone(frame));
        let opts = TextureOptions::LINEAR;
        match &mut self.texture {
            // Same size: overwrite in place. A full `set` would make the
            // renderer allocate a new GPU texture every frame.
            Some(t) if t.size() == frame.size => t.set_partial([0, 0], image, opts),
            Some(t) => t.set(image, opts),
            None => self.texture = Some(ctx.load_texture(format!("osn_media_{id}"), image, opts)),
        }
        self.uploaded = Some(Arc::clone(frame));
    }
}

/// How strongly a ghost shows where it differs most from the frame.
const GHOST_MAX: f32 = 0.6;

/// `frame` with the frame before it ghosted in red and the one after in
/// green — only where they differ from it, so what stays still stays
/// clean and what moves shows where it came from and where it goes. A
/// ghost is its frame pulled toward the tint, so dark lines show in
/// colour too; it is stronger where the neighbour is darker than the
/// frame (ink that was or will be there) than where it is lighter, so
/// the frame's own lines keep their weight. Neighbours of another size
/// (decoded before a resize) are left out.
pub fn onion_skin(frame: &ColorImage, before: Option<&ColorImage>, after: Option<&ColorImage>) -> ColorImage {
    let mut out = frame.clone();
    for (ghost, tint) in [(before, [1.0, 0.22, 0.22]), (after, [0.25, 1.0, 0.35])] {
        let Some(g) = ghost.filter(|g| g.size == frame.size) else { continue };
        for ((o, c), n) in out.pixels.iter_mut().zip(&frame.pixels).zip(&g.pixels) {
            let ([cr, cg, cb, ca], [nr, ng, nb, _]) = (c.to_array(), n.to_array());
            if ca == 0 {
                continue;
            }
            let diff = f32::from(cr.abs_diff(nr)) + f32::from(cg.abs_diff(ng)) + f32::from(cb.abs_diff(nb));
            // A little noise (compression, dithering) shows nothing.
            let w = ((diff / (3.0 * 255.0) - 0.04) * 5.0).clamp(0.0, 1.0) * GHOST_MAX;
            if w <= 0.0 {
                continue;
            }
            let lum = |r: u8, g: u8, b: u8| 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
            let w = if lum(nr, ng, nb) < lum(cr, cg, cb) { w } else { w * 0.4 };
            let [or, og, ob, oa] = o.to_array();
            let mix = |was: u8, ghost: u8, t: f32| {
                let ghost = f32::from(ghost) * 0.45 + t * 255.0 * 0.55;
                let v = f32::from(was) * (1.0 - w) + ghost * w;
                (v.round() as u8).min(oa)
            };
            *o = egui::Color32::from_rgba_premultiplied(mix(or, nr, tint[0]), mix(og, ng, tint[1]), mix(ob, nb, tint[2]), oa);
        }
    }
    out
}

/// How long a decoded GIF nobody shows is kept, so flipping back to its
/// slide does not decode it again.
const GIF_KEEP: Duration = Duration::from_secs(90);

/// Most videos woken for a sharper frame that may be starting up (probe
/// and first decode) at once. A play or step from the user wakes its
/// video regardless.
const MAX_STARTING: usize = 2;

/// A dormant video is woken for a sharp frame once it is shown this
/// many times bigger than its poster.
const BLURRY_POSTER: f32 = 1.5;

/// Long side, in pixels, of the poster that stands in for `shape`'s video:
/// the one stored in the media folder `dir`, or what the slide keeps. A
/// stored poster whose file is gone counts as the small preview it left in
/// the slide, so the video is woken for a sharp frame instead. (App builds
/// that kept posters in the slides delete the file as unused when they
/// close.) Looks for the file, so asked once per player, and only for one
/// shown bigger than that preview is good for: hundreds can come into view
/// at once.
fn poster_long(shape: &crate::canvas::shape::Shape, dir: Option<&std::path::Path>) -> f32 {
    let crate::canvas::shape::Shape::Raster { px_size, picture, .. } = shape else { return 1.0 };
    let stored = picture.as_ref().filter(|p| dir.is_some_and(|d| crate::persistence::media_files::is_file(d, &p.file)));
    let [w, h] = stored.map_or(*px_size, |p| p.size);
    w.max(h).max(1) as f32
}

/// Players for the media objects on the active slide.
#[derive(Default)]
pub struct MediaHub {
    entries: HashMap<u64, Entry>,
    /// Position, and whether it was playing, of each object that left
    /// the screen (slide switch, hidden layer, undo), keyed by
    /// `MediaRef::id`, to pick up where it was.
    resume: HashMap<u64, (f64, bool)>,
    /// Onion skin: a paused GIF or video shows the frames either side of
    /// its own, ghosted in (`onion_skin`).
    onion: bool,
    /// Decoded GIFs by file name, shared by every object showing the
    /// same file, with the time each was last used.
    gifs: HashMap<String, (Arc<GifData>, Instant)>,
    /// Where the drawing changes in each video the user looked through,
    /// by file. Kept: it is a few bytes a drawing.
    scans: HashMap<PathBuf, Arc<Scan>>,
    tick: u64,
    /// The media folder, looked up once: finding it asks the system for
    /// the app's data folder and makes sure it exists, too slow for
    /// every frame.
    dir: Option<PathBuf>,
}

/// One window's showing, for `MediaHub::sync_views`: the slide it shows
/// under `pan` / `zoom`, its pins, and its canvas area on screen.
pub struct ShownIn<'a> {
    pub canvas: &'a Canvas,
    pub pan: [f32; 2],
    pub zoom: f32,
    pub pins: &'a [crate::canvas::pins::Pinned<'a>],
    pub view: egui::Rect,
}

impl MediaHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Once per frame, before painting: start players for the media on
    /// `canvas`'s visible layers and in `pins` that are in `view` (the
    /// canvas area on screen), stop the rest, advance every clock and
    /// upload new frames. `ppp` is pixels per point. A pinned video is
    /// the same object as on its own slide, so both show one player.
    ///
    /// Off screen, an object needs no player: its poster is all that
    /// could show. A video paused at its start stays dormant too, until
    /// it is played or shown bigger than its poster; at most
    /// `MAX_STARTING` videos start up at a time.
    ///
    /// Every window showing slides comes in at once (`views`): an object
    /// counts as shown where any of them shows it, at the biggest size it
    /// has there, so a video on both windows keeps one player.
    pub fn sync_views(&mut self, ctx: &egui::Context, views: &[ShownIn], ppp: f32) {
        self.tick += 1;
        let tick = self.tick;
        let now = Instant::now();
        if self.dir.is_none() {
            self.dir = crate::persistence::paths::media_dir().ok();
        }
        let dir = self.dir.clone();
        // Dormant videos shown bigger than their poster: (id, how much
        // bigger).
        let mut blurry: Vec<(u64, f32)> = Vec::new();
        // Every media object that shows: the shape, whether it is near
        // a window (so it keeps a player) and in one, and its size there
        // in pixels.
        let mut shown: Vec<(&crate::canvas::shape::Shape, bool, bool, [f32; 2])> = Vec::new();
        for v in views {
            let view = v.view;
            let near = view.expand(view.width().max(view.height()) * 0.25);
            let (canvas, pan, zoom) = (v.canvas, v.pan, v.zoom);
            for layer in canvas.layers.iter().filter(|l| l.visible) {
                for shape in layer.shapes.iter().filter(|s| s.media().is_some()) {
                    let bb = shape.obb().aabb();
                    let to_screen = |x: f32, y: f32| egui::pos2(view.min.x + pan[0] + x * zoom, view.min.y + pan[1] + y * zoom);
                    let half = shape.obb().half;
                    let on_screen = [half[0] * 2.0 * zoom * ppp, half[1] * 2.0 * zoom * ppp];
                    let rect = egui::Rect::from_two_pos(to_screen(bb[0], bb[1]), to_screen(bb[2], bb[3]));
                    shown.push((shape, rect.intersects(near), rect.intersects(view), on_screen));
                }
            }
            for p in v.pins {
                for m in p.members {
                    let crate::canvas::hit::ObjRef::Shape(i) = m.obj else { continue };
                    // A pin shows even when its layer is hidden.
                    let Some(layer) = p.canvas.layers.get(m.layer) else { continue };
                    let Some(shape) = layer.shapes.get(i).filter(|s| s.media().is_some()) else { continue };
                    let o = p.shape_obb(shape);
                    let [x0, y0, x1, y1] = o.aabb();
                    let rect = egui::Rect::from_min_max(view.min + egui::vec2(x0, y0), view.min + egui::vec2(x1, y1));
                    shown.push((shape, rect.intersects(near), rect.intersects(view), [o.half[0] * 2.0 * ppp, o.half[1] * 2.0 * ppp]));
                }
            }
        }
        // An object on its slide and in its pin, or in both windows, is
        // one player: merge the showings, the bigger size counting.
        let mut merged: Vec<(&crate::canvas::shape::Shape, bool, bool, [f32; 2])> = Vec::with_capacity(shown.len());
        let mut at: HashMap<u64, usize> = HashMap::new();
        for (shape, near, inside, size) in shown {
            let id = shape.media().map_or(0, |m| m.id);
            match at.get(&id) {
                Some(&k) => {
                    let e = &mut merged[k];
                    e.1 |= near;
                    e.2 |= inside;
                    e.3 = [e.3[0].max(size[0]), e.3[1].max(size[1])];
                }
                None => {
                    at.insert(id, merged.len());
                    merged.push((shape, near, inside, size));
                }
            }
        }
        for (shape, near, inside, on_screen) in merged {
            let Some(m) = shape.media() else { continue };
            if !near {
                continue;
            }
            let entry = match self.entries.entry(m.id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    // Its usual name or its hidden one
                    // (`persistence::media_files`).
                    let path = dir.as_ref().map(|d| crate::persistence::media_files::path(d, &m.file)).unwrap_or_default();
                    // Nothing autoplays: a player starts paused unless
                    // the user had this object playing when it left the
                    // screen. Ids are minted per run, so after a restart
                    // every GIF and video waits for the user again.
                    let (resume, playing) = match self.resume.remove(&m.id) {
                        Some((pos, playing)) => (Some(pos), playing),
                        None => (None, false),
                    };
                    let scan = self.scans.get(&path).cloned();
                    let player = match m.kind {
                        MediaKind::Gif => {
                            let data = match self.gifs.get(&m.file) {
                                Some((d, _)) => Arc::clone(d),
                                None => {
                                    let d = GifData::load(path);
                                    self.gifs.insert(m.file.clone(), (Arc::clone(&d), now));
                                    d
                                }
                            };
                            Player::Gif(GifPlayer::new(data, resume, playing))
                        }
                        MediaKind::Video => Player::Video(Box::new(VideoPlayer::new(path, ffmpeg::tools(), resume, playing))),
                    };
                    v.insert(Entry { player, meta: m.meta, texture: None, uploaded: None, made_from: [0; 3], seen: tick, touched: false, scan, jump: 0, poster: None })
                }
            };
            entry.seen = tick;
            if let Player::Video(v) = &mut entry.player {
                v.set_on_screen(on_screen);
                v.set_onion(self.onion);
                if v.is_dormant() && inside {
                    let long = on_screen[0].max(on_screen[1]);
                    let kept = match shape {
                        crate::canvas::shape::Shape::Raster { px_size: [w, h], .. } => (*w).max(*h).max(1) as f32,
                        _ => 1.0,
                    };
                    // A stored poster is never smaller than what the slide
                    // keeps of it.
                    if long / kept > BLURRY_POSTER {
                        let ratio = long / *entry.poster.get_or_insert_with(|| poster_long(shape, dir.as_deref()));
                        if ratio > BLURRY_POSTER {
                            blurry.push((m.id, ratio));
                        }
                    }
                }
            }
            if m.kind == MediaKind::Gif {
                if let Some(g) = self.gifs.get_mut(&m.file) { g.1 = now; }
            }
        }

        // Objects gone from view: remember where they were, then drop
        // the player (which stops its decoder). A dormant video has
        // nothing to remember, and must come back dormant.
        let resume = &mut self.resume;
        self.entries.retain(|id, e| {
            if e.seen == tick { return true; }
            if !matches!(&e.player, Player::Video(v) if v.is_dormant()) {
                resume.insert(*id, (e.player.position(), e.player.is_playing()));
            }
            false
        });

        // Wake the most blurred dormant videos, a few at a time.
        let starting = self.entries.values().filter(|e| matches!(&e.player, Player::Video(v) if v.is_starting())).count();
        blurry.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (id, _) in blurry.into_iter().take(MAX_STARTING.saturating_sub(starting)) {
            if let Some(Entry { player: Player::Video(v), .. }) = self.entries.get_mut(&id) {
                v.wake();
            }
        }
        if resume.len() > 512 { resume.clear(); }
        self.gifs.retain(|_, (data, used)| {
            let keep = Arc::strong_count(data) > 1 || now.duration_since(*used) < GIF_KEEP;
            if !keep { data.cancel(); }
            keep
        });

        // A video nobody shows any more need not be read to its end.
        let entries = &self.entries;
        self.scans.retain(|_, s| {
            let keep = s.done() || entries.values().any(|e| e.scan.as_ref().is_some_and(|x| Arc::ptr_eq(x, s)));
            if !keep { s.cancel(); }
            keep
        });

        let onion = self.onion;
        for (id, e) in &mut self.entries {
            e.player.tick(now);
            e.find_drawings(&mut self.scans);
            e.upload(ctx, *id, onion);
        }
    }

    /// Onion skin on or off, for every GIF and video.
    pub fn set_onion(&mut self, on: bool) {
        self.onion = on;
    }

    pub fn onion(&self) -> bool {
        self.onion
    }

    /// FFmpeg was just installed or located: restart the video players
    /// so they pick it up.
    pub fn ffmpeg_changed(&mut self) {
        self.entries.retain(|_, e| !matches!(e.player, Player::Video(_)));
    }

    /// The texture showing object `id`'s current frame, once it has one.
    pub fn texture(&self, id: u64) -> Option<TextureId> {
        let e = self.entries.get(&id)?;
        e.uploaded.as_ref()?;
        e.texture.as_ref().map(TextureHandle::id)
    }

    pub fn status(&self, id: u64) -> Option<PlayerStatus> {
        self.entries.get(&id).map(Entry::status)
    }

    /// How soon a GIF or video on screen shows its next frame, while one
    /// is playing or waiting for a frame. The app repaints by this rather
    /// than flat out: a GIF changes a few dozen times a second at most,
    /// and drawing a thousand frames a second for it kept the GPU busy.
    pub fn next_frame_in(&self) -> Option<Duration> {
        let mut soonest: Option<f64> = None;
        for (id, e) in &self.entries {
            let next = match &e.player {
                Player::Gif(p) => p.next_change_in(),
                Player::Video(v) if v.onion_pending() => Some(0.05),
                // Being read for its drawings: they show once found.
                Player::Video(v) if !v.is_playing() && (e.jump_pending() || e.scan.as_ref().is_some_and(|s| !s.done())) => Some(0.05),
                Player::Video(_) => self.status(*id).filter(|s| s.playing || s.loading).map(|s| {
                    let [num, den] = e.meta.map_or([30, 1], |m| m.frame_rate);
                    if s.loading || num == 0 { 0.05 } else { f64::from(den.max(1)) / f64::from(num) }
                }),
            };
            if let Some(n) = next {
                soonest = Some(soonest.map_or(n, |s| s.min(n)));
            }
        }
        soonest.map(|s| Duration::from_secs_f64(s.clamp(0.0, 1.0)))
    }

    pub fn command(&mut self, id: u64, cmd: Cmd) {
        let Some(e) = self.entries.get_mut(&id) else { return };
        e.touched |= cmd != Cmd::ToggleLoop;
        match cmd {
            Cmd::Drawing(by) => e.jump += by,
            Cmd::ToggleLoop => {}
            // Anything else the user asks for since replaces a jump
            // still waiting.
            _ => e.jump = 0,
        }
        e.player.command(cmd);
    }

    /// Current frame of every playing object, for screenshots. Never the
    /// onion skin, which is a view of the frames, not one of them.
    pub fn current_frames(&self) -> HashMap<u64, Arc<ColorImage>> {
        self.entries
            .iter()
            .filter_map(|(id, e)| e.player.frame().map(|f| (*id, Arc::clone(f))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    /// A white 4×1 frame with a black dot at `x`.
    fn dot_at(x: usize) -> ColorImage {
        let mut img = ColorImage::new([4, 1], Color32::WHITE);
        img.pixels[x] = Color32::BLACK;
        img
    }

    #[test]
    fn a_video_is_woken_by_the_poster_it_really_has() {
        use crate::canvas::shape::{PictureRef, RasterKind, Shape};
        let dir = std::env::temp_dir().join(format!("osn-poster-long-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("00000000000000ab.png"), b"x").unwrap();
        let shape = |file: Option<&str>| Shape::Raster {
            pos: [0.0; 2], size: [1.0; 2], png: Arc::new(Vec::new()), px_size: [96, 54], color: [0; 4], rotation: 0.0, kind: RasterKind::Image, media: None,
            picture: file.map(|f| Box::new(PictureRef { file: f.into(), size: [270, 480], crop: None, mirror: false })),
            pin: 0, flip: false, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, link: 0, paper: None, grain: None,
        };
        let long = [None, Some("00000000000000ab.png"), Some("00000000000000ff.png")].map(|f| poster_long(&shape(f), Some(&dir)));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(long, [96.0, 480.0, 96.0], "kept in the slide, stored, and stored but gone");
    }

    #[test]
    fn drawing_keys_skip_the_held_frames_of_a_gif() {
        let path = std::env::temp_dir().join(format!("osn-holds-{}.gif", std::process::id()));
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut gif = gif::Encoder::new(file, 64, 64, &[255, 255, 255, 0, 0, 0]).unwrap();
            // Three drawings, held for 2, 3 and 1 frames.
            for bar in [0, 0, 20, 20, 20, 40] {
                let pixels: Vec<u8> = (0..64 * 64).map(|i| u8::from((bar..bar + 10).contains(&(i % 64)))).collect();
                gif.write_frame(&gif::Frame { width: 64, height: 64, buffer: pixels.into(), delay: 4, ..Default::default() }).unwrap();
            }
        }
        let mut hub = MediaHub::new();
        let player = Player::Gif(GifPlayer::new(GifData::load(path.clone()), None, true));
        hub.entries.insert(1, Entry { player, meta: None, texture: None, uploaded: None, made_from: [0; 3], seen: 0, touched: false, scan: None, jump: 0, poster: None });
        // Pressed before the GIF is decoded: it waits.
        hub.command(1, Cmd::Drawing(1));
        let start = Instant::now();
        let frame = |hub: &mut MediaHub| {
            let MediaHub { entries, scans, .. } = hub;
            let e = entries.get_mut(&1).unwrap();
            while e.jump != 0 && start.elapsed() < Duration::from_secs(10) {
                e.player.tick(Instant::now());
                e.find_drawings(scans);
            }
            (e.status().frame, e.status().playing)
        };
        assert_eq!(frame(&mut hub), (2, false), "and pauses");
        hub.command(1, Cmd::Step(1));
        hub.command(1, Cmd::Drawing(1));
        assert_eq!(frame(&mut hub).0, 5, "from inside a hold");
        hub.command(1, Cmd::Drawing(1));
        assert_eq!(frame(&mut hub).0, 0, "round the end, as a GIF does");
        hub.command(1, Cmd::Drawing(-2));
        assert_eq!(frame(&mut hub).0, 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_onion_skin_ghosts_only_what_moved() {
        // The dot went 0 -> 1 -> 2.
        let (before, now, after) = (dot_at(0), dot_at(1), dot_at(2));
        let out = onion_skin(&now, Some(&before), Some(&after));
        let [r, g, b, _] = out.pixels[0].to_array();
        assert!(r > g && r > b && g < 200, "where it was: a red ghost, {:?}", out.pixels[0]);
        let [r, g, b, _] = out.pixels[2].to_array();
        assert!(g > r && g > b && r < 200, "where it goes: a green ghost, {:?}", out.pixels[2]);
        assert_eq!(out.pixels[3], Color32::WHITE, "what never changed stays as it was");
        let lum = |c: Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        assert!(lum(out.pixels[1]) < 300, "the dot itself stays dark: {:?}", out.pixels[1]);
        // Without neighbours (the ends, or playing) the frame is untouched,
        // and a neighbour of another size is left out.
        assert_eq!(onion_skin(&now, None, None).pixels, now.pixels);
        let other = ColorImage::new([2, 2], Color32::BLACK);
        assert_eq!(onion_skin(&now, Some(&other), None).pixels, now.pixels);
    }
}
