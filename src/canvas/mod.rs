//! Canvas subsystem: data, manager, rasteriser.
//!
//! Sub-modules:
//!   * [`stroke`] — raw pen samples and stroke records.
//!   * [`shape`] — rectangle / ellipse / line / arrow records.
//!   * [`canvas`] — one drawable surface holding strokes + shapes + transform.
//!   * [`render`] — tiny-skia rasteriser turning a `Canvas` into pixels.
//!
//! [`CanvasManager`] holds the user's collection of canvases and tracks
//! which one is "active" (visible + accepting input).

pub mod affine;
pub mod arrow;
// `canvas::canvas::Canvas`: one slide, in its own file beside the manager.
// Renaming it would touch every import for nothing.
pub mod board_link;
#[allow(clippy::module_inception)]
pub mod canvas;
pub mod cover;
pub mod fade_gpu;
pub mod grain;
pub mod hit;
pub mod ink_gpu;
pub mod pad;
pub mod pad_gpu;
pub mod picture_index;
pub mod picture_vectors;
pub mod picture_store;
pub mod pins;
pub mod portal;
pub mod render;
pub mod shape;
pub mod smoothing;
pub mod stroke;
pub mod units;

use crate::canvas::canvas::Canvas;
use crate::canvas::units::same_tag;
use crate::config::AppConfig;
use crate::persistence::{LoadProgress, SlideView};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

/// One tag across the slides read: how many slides and objects carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagCount {
    pub tag: String,
    pub slides: usize,
    pub objects: usize,
}

/// What `CanvasManager::enter_view` changed: the main window's active
/// slide, and the second window's slide with its own view.
struct ViewSwap {
    main: usize,
    slide: usize,
    own: ([f32; 2], f32),
    /// The window is locked: nothing on its slide takes edits.
    locked: bool,
    /// The slide shown is the pins board, put in at `slide` for the frame
    /// (`enter_board`) and taken out again when it ends.
    board: bool,
}

/// The slide a second window ended its frame on when that was the pins
/// board (`CanvasManager::leave_view`).
pub const BOARD: usize = usize::MAX;

/// Top-level holder for all canvases.
pub struct CanvasManager {
    /// One entry per slide. `None` is a slide whose file the background
    /// loader is still reading: nothing of it is in memory, so nothing
    /// can draw on it, and no save can write over its file. `active`
    /// always points at a `Some`.
    canvases: Vec<Option<Canvas>>,
    active: usize,
    /// A second window's frame is running (`enter_view`): its slide is
    /// `active` for now, and this is what to put back.
    view_swap: Option<ViewSwap>,
    /// The pins board's ink, drawn in the pins window over the pins (its
    /// units are the canvas area's screen points, like a pin's place).
    /// Kept in `canvases/board.ron`, apart from the slides.
    board: Canvas,
    /// One human-readable line per slide that could not be read at
    /// startup. Drained by the app into a toast.
    load_errors: Vec<String>,
    /// Slots whose file was unreadable *and* could not be copied aside.
    /// The save paths never write these indices, so the only copy of
    /// whatever is in the file stays on disk untouched.
    protected: Vec<usize>,
    /// Set by `delete_active`: the files past the new count are stale
    /// and the next save may remove them. Nothing else is allowed to
    /// trigger that cleanup — a short in-memory list on its own proves
    /// nothing about which files are safe to delete.
    prune_orphans: bool,
    /// Media files (videos, GIFs, stored pictures) that deleted slides
    /// used. Each is deleted from
    /// the media folder once no slide, undo history or clipboard uses it.
    media_to_check: HashSet<String>,
    /// Set by `delete_active`: the next save rewrites the slide files
    /// without the deleted slide, and only after that may its media go —
    /// a crash in between must not leave a slide whose videos are gone.
    media_cleanup_due: bool,
    /// Slides still being read after startup; `None` once all are in.
    loading: Option<BackgroundLoad>,
    /// Per slide, its view as `views.ron` last received it (`None`: not
    /// known yet), to tell when the file needs writing again.
    saved_views: Vec<Option<SlideView>>,
    /// The views `views.ron` held at startup, given to each slide as it
    /// is read.
    file_views: Vec<SlideView>,
    /// A background save is writing. Only one runs at a time: two
    /// writing the same slide share its `.tmp` file and could leave a
    /// mix of both renamed over the slide, and on a big slide (a 1 GB
    /// one takes ~15 s) back-to-back edits stacked up several at once.
    saving: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Pins: objects of one slide kept on screen, on that slide or on
    /// every slide.
    pins: pins::PinBoard,
    /// One name per slide, empty for an unnamed one; always as long as
    /// `canvases`. Kept here rather than on `Canvas` so a slide still
    /// being read has its name too, and renaming never dirties a slide.
    names: Vec<String>,
    /// The names as `names.ron` last received them.
    saved_names: Vec<String>,
    /// Visited slides, most recent first. The active slide leads, except
    /// during a recently-used walk, which settles the order when it ends.
    recent: Vec<usize>,
    /// Where in `recent` a recently-used walk (Ctrl held, Tab pressed
    /// once or more) stands; `None` when no walk is under way.
    recent_walk: Option<usize>,
    /// One flag per slide, always as long as `canvases`: a locked slide
    /// takes no edits, only looking: panning, zooming, selecting. Kept here rather than
    /// on `Canvas` for the same reasons as `names`.
    locks: Vec<bool>,
    /// The locks as `locks.ron` last received them.
    saved_locks: Vec<bool>,
    /// What shows while the active slide is still being read: a blank
    /// slide at the slide's stored view. The app takes no edits while a
    /// slide opens, and this is never saved.
    opening: Canvas,
    /// Moves big pictures kept in slides out to the media folder.
    pictures: picture_store::PictureStore,
    /// The running save deletes unused media. Until it ends no picture is
    /// stored or swapped in, as one could name a file about to go.
    deleting_media: bool,
    /// Slides were reordered and their files are yet to follow:
    /// `pending_move[j]` is the slot whose file holds the slide now at
    /// `j`. The renames run before the next save writes anything
    /// (`apply_pending_move`), never alongside one.
    pending_move: Option<Vec<usize>>,
    /// The last try at those renames failed; until one goes through,
    /// no further reorder is taken (it would no longer match the files).
    move_stuck: bool,
    /// Slides deleted this session, the newest last, so an undo can put
    /// them back (`restore_deleted`). Never saved: closing the app lets
    /// go of them, and then of the media only they used.
    deleted: Vec<DeletedSlide>,
    /// Some slide file could not be read this run. Its pictures are not
    /// known, so the media folder is not swept at exit (`may_sweep_media`).
    unreadable: bool,
}

/// A slide's `Canvas::edit_stamp`.
type EditStamp = (usize, usize, usize, Vec<(usize, usize, u64)>);

/// A slide deleted this session, kept whole so it can come back.
struct DeletedSlide {
    /// The place it had.
    index: usize,
    canvas: Canvas,
    name: String,
    locked: bool,
    /// It was the only slide, so it was emptied in place, not removed.
    emptied: bool,
    /// The slide shown right after the delete, and its edit stamp then.
    /// While both still hold nothing was done since, and the undo key
    /// brings this slide back rather than undoing on the one shown.
    after: Option<(usize, EditStamp)>,
}

/// Stand-in for a slot whose file is missing or unreadable. It keeps
/// every later slide at its own index, and starts clean (`dirty =
/// false`) so it is only written to disk if the user actually draws on
/// it.
fn placeholder_canvas() -> Canvas {
    Canvas { dirty: false, ..Canvas::default() }
}

/// What reading one slot produced, with an unreadable file already
/// copied aside — done before the slot reaches the manager, so no save
/// can get to the file first.
struct SlotLoad {
    /// The slide, or a blank placeholder when the file is missing or
    /// could not be read.
    canvas: Canvas,
    /// One line for the user when the file could not be read.
    error: Option<String>,
    /// The file could not be read *and* could not be copied aside: the
    /// slot must never be written.
    protected: bool,
}

/// Read slot `idx` from disk. A missing file becomes a placeholder; an
/// unreadable one is copied aside and becomes a placeholder.
fn load_slot(idx: usize, passes: usize, progress: &LoadProgress) -> SlotLoad {
    use crate::persistence::LoadOutcome;
    match crate::persistence::load_canvas(idx, passes, progress) {
        LoadOutcome::Loaded(canvas) => SlotLoad { canvas, error: None, protected: false },
        LoadOutcome::Missing => {
            log::warn!("canvas_{idx}.ron is missing; leaving a blank slide in its place");
            SlotLoad { canvas: placeholder_canvas(), error: None, protected: false }
        }
        LoadOutcome::Unreadable(e) => {
            log::warn!("canvas_{idx}.ron could not be read: {e}");
            let (error, protected) = match crate::persistence::preserve_unreadable(idx) {
                Ok(kept) => (
                    format!(
                        "Slide {} could not be read — original kept as {}",
                        idx + 1,
                        kept.file_name().and_then(|n| n.to_str()).unwrap_or("a copy"),
                    ),
                    false,
                ),
                Err(copy_err) => {
                    log::warn!("could not copy canvas_{idx}.ron aside: {copy_err}");
                    (format!("Slide {} could not be read — its file is left untouched", idx + 1), true)
                }
            };
            SlotLoad { canvas: placeholder_canvas(), error: Some(error), protected }
        }
    }
}

/// `load_slot` on a reader thread. A panic while reading is treated like
/// an unreadable file that could not be copied aside, so whoever waits
/// for the slot still gets it.
fn read_slot(idx: usize, passes: usize, progress: &LoadProgress) -> SlotLoad {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_slot(idx, passes, progress))).unwrap_or_else(|_| {
        log::warn!("reading canvas_{idx}.ron failed; its file is left untouched");
        SlotLoad {
            canvas: placeholder_canvas(),
            error: Some(format!("Slide {} could not be read — its file is left untouched", idx + 1)),
            protected: true,
        }
    })
}

/// The slides read on background threads after startup, so the window
/// opens as soon as the first one is in.
struct BackgroundLoad {
    /// Per slot: someone — a loader thread, or the UI thread when the
    /// user goes to a slide before its turn — has started reading it.
    /// Whoever flips it first reads the file; nobody else touches it.
    claims: Arc<Vec<AtomicBool>>,
    results: mpsc::Receiver<(usize, SlotLoad)>,
    /// For reading a slide out of turn (`open`). Dropped once every slot
    /// is claimed, so the channel closes when the last reader is done.
    tx: Option<mpsc::Sender<(usize, SlotLoad)>>,
    /// Per slot, how far reading it has got.
    progress: Arc<Vec<LoadProgress>>,
    /// Smoothing passes for slides read from now on.
    passes: usize,
    /// Stroke caches were rebuilt (smoothing or pressure curve changed)
    /// after the threads started; slides they deliver are rebuilt too.
    caches_stale: bool,
    started: Instant,
}

/// How many threads read slides in the background: half the cores, at
/// most four, so the UI keeps its share.
fn background_workers() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4))
}

/// Slots `1..=max` in the order the loader threads take them: the
/// slides the arrow keys reach from slide 1 (the next one, and the last
/// one `prev` wraps to) first, then the rest in order.
fn load_order(max: usize) -> Vec<usize> {
    let mut order = vec![1];
    if max > 1 {
        order.push(max);
    }
    order.extend(2..max);
    order
}

impl CanvasManager {
    /// Build a manager from disk, falling back to `cfg.initial_canvas_count`
    /// blank canvases for first-time launches.
    ///
    /// Only the first slide is read before this returns; the others are
    /// read on background threads (`poll_loads` takes them in), and a
    /// slide the user goes to before then is read on the spot.
    pub fn start_loading(cfg: &AppConfig) -> Self {
        Self::start_loading_with(cfg, background_workers())
    }

    /// Read every slide before returning.
    #[cfg(test)]
    pub fn load_or_default(cfg: &AppConfig) -> Self {
        let mut m = Self::start_loading(cfg);
        m.finish_loading();
        m
    }

    /// `start_loading` with `workers` loader threads. With none, slides
    /// are only read when visited or by `finish_loading`.
    fn start_loading_with(cfg: &AppConfig, workers: usize) -> Self {
        // A reorder a crash cut short is finished before anything is read.
        crate::persistence::finish_slide_move();
        let passes = cfg.smoothing_level.position_passes();
        let mut m = Self {
            canvases: Vec::new(),
            active: 0,
            view_swap: None,
            board: crate::persistence::load_board(passes),
            load_errors: Vec::new(),
            protected: Vec::new(),
            prune_orphans: false,
            media_to_check: HashSet::new(),
            media_cleanup_due: false,
            loading: None,
            saved_views: Vec::new(),
            file_views: crate::persistence::load_views(),
            saving: Default::default(),
            pins: pins::PinBoard::new(crate::persistence::load_pins()),
            names: crate::persistence::load_names(),
            saved_names: Vec::new(),
            recent: vec![0],
            recent_walk: None,
            locks: crate::persistence::load_locks(),
            saved_locks: Vec::new(),
            opening: placeholder_canvas(),
            pictures: picture_store::PictureStore::new(crate::persistence::paths::media_dir().ok()),
            deleting_media: false,
            pending_move: None,
            move_stuck: false,
            deleted: Vec::new(),
            unreadable: false,
        };
        // Every slot up to the highest file on disk gets an entry. A gap
        // or an unreadable file becomes a blank placeholder instead of
        // ending the list, so one bad slide can never hide the ones after
        // it.
        if let Some(max) = crate::persistence::max_canvas_index() {
            let started = Instant::now();
            m.canvases.resize_with(max + 1, || None);
            let progress: Arc<Vec<LoadProgress>> = Arc::new((0..=max).map(|_| LoadProgress::default()).collect());
            m.install(0, load_slot(0, passes, &progress[0]));
            log::info!("slide 1 read in {:.0} ms; {max} more loading in the background", started.elapsed().as_secs_f64() * 1000.0);
            if max > 0 {
                let claims: Arc<Vec<AtomicBool>> = Arc::new((0..=max).map(|i| AtomicBool::new(i == 0)).collect());
                let order = Arc::new(load_order(max));
                let (tx, results) = mpsc::channel();
                for _ in 0..workers {
                    let (claims, order, tx, progress) = (claims.clone(), order.clone(), tx.clone(), progress.clone());
                    let spawned = std::thread::Builder::new().name("slide-loader".into()).spawn(move || {
                        for &idx in order.iter() {
                            if claims[idx].swap(true, Ordering::AcqRel) {
                                continue; // another thread, or the UI, has it
                            }
                            if tx.send((idx, read_slot(idx, passes, &progress[idx]))).is_err() {
                                return; // the manager is gone
                            }
                        }
                    });
                    if let Err(e) = spawned {
                        // The slides still load, on the UI thread, when visited.
                        log::warn!("could not start a slide loader thread: {e}");
                    }
                }
                m.loading = Some(BackgroundLoad { claims, results, tx: Some(tx), progress, passes, caches_stale: false, started });
            }
        }
        // First-time boot: spin up some empty canvases.
        if m.canvases.is_empty() {
            for _ in 0..cfg.initial_canvas_count.max(1) {
                m.canvases.push(Some(Canvas::default()));
            }
            m.saved_views = m.canvases.iter().map(|c| c.as_ref().map(view_of)).collect();
        }
        // A short or missing `names.ron` leaves the rest unnamed, and
        // `locks.ron` the rest unlocked.
        m.names.resize(m.canvases.len(), String::new());
        m.saved_names = m.names.clone();
        m.locks.resize(m.canvases.len(), false);
        m.saved_locks = m.locks.clone();
        m
    }

    /// A manager over `canvases`, all loaded, that has touched no file.
    #[cfg(test)]
    pub(crate) fn for_tests(canvases: Vec<Canvas>) -> Self {
        let saved_views = canvases.iter().map(|c| Some(view_of(c))).collect();
        let names = vec![String::new(); canvases.len()];
        let locks = vec![false; canvases.len()];
        Self {
            saved_names: names.clone(),
            names,
            saved_locks: locks.clone(),
            locks,
            opening: placeholder_canvas(),
            recent: vec![0],
            recent_walk: None,
            canvases: canvases.into_iter().map(Some).collect(),
            active: 0,
            view_swap: None,
            board: Canvas { dirty: false, ..Canvas::default() },
            load_errors: Vec::new(),
            protected: Vec::new(),
            prune_orphans: false,
            media_to_check: HashSet::new(),
            media_cleanup_due: false,
            loading: None,
            saved_views,
            file_views: Vec::new(),
            saving: Default::default(),
            pins: pins::PinBoard::default(),
            pictures: picture_store::PictureStore::new(None),
            deleting_media: false,
            pending_move: None,
            move_stuck: false,
            deleted: Vec::new(),
            unreadable: false,
        }
    }

    /// Every slide's view, if any changed since `views.ron` was last
    /// written; they then count as written. Nothing while slides are
    /// still being read: an unread slide has no view to write yet, and a
    /// made-up one would replace its real one.
    fn take_changed_views(&mut self) -> Option<Vec<SlideView>> {
        if self.loading.is_some() {
            return None;
        }
        let views: Vec<SlideView> = self.canvases.iter().flatten().map(view_of).collect();
        let same = views.len() == self.saved_views.len() && views.iter().zip(&self.saved_views).all(|(v, s)| s.as_ref() == Some(v));
        if same {
            return None;
        }
        self.saved_views = views.iter().copied().map(Some).collect();
        Some(views)
    }

    /// Every slide's name, if any changed since `names.ron` was last
    /// written; they then count as written. Unlike the views these are
    /// known for every slide from the start, read or not.
    fn take_changed_names(&mut self) -> Option<Vec<String>> {
        if self.names == self.saved_names {
            return None;
        }
        self.saved_names = self.names.clone();
        Some(self.names.clone())
    }

    /// Every slide's lock, if any changed since `locks.ron` was last
    /// written; they then count as written.
    fn take_changed_locks(&mut self) -> Option<Vec<bool>> {
        if self.locks == self.saved_locks {
            return None;
        }
        self.saved_locks = self.locks.clone();
        Some(self.locks.clone())
    }

    /// Put a read slot in place and note what went wrong with it.
    fn install(&mut self, idx: usize, load: SlotLoad) {
        if let Some(e) = load.error {
            self.load_errors.push(e);
            self.unreadable = true;
        }
        if load.protected {
            self.protected.push(idx);
        }
        // The view in `views.ron` is newer than the one in the slide's
        // own file, which is only rewritten when the slide is edited.
        let mut canvas = load.canvas;
        if let Some(v) = self.file_views.get(idx) {
            apply_view(&mut canvas, v);
        }
        if self.saved_views.len() <= idx {
            self.saved_views.resize(idx + 1, None);
        }
        self.saved_views[idx] = Some(view_of(&canvas));
        self.canvases[idx] = Some(canvas);
    }

    /// `install` for a slot a loader thread read, which may predate a
    /// smoothing or pressure change.
    fn install_from_thread(&mut self, idx: usize, mut load: SlotLoad) {
        if let Some(bg) = self.loading.as_ref().filter(|bg| bg.caches_stale) {
            for layer in &mut load.canvas.layers {
                for stroke in &mut layer.strokes {
                    stroke.cache = None;
                    stroke.build_cache_with(bg.passes);
                }
            }
        }
        self.install(idx, load);
    }

    /// Every loader thread has stopped. A slot one of them claimed but
    /// never delivered (the thread panicked while reading it) is treated
    /// like an unreadable file that could not be copied aside: a
    /// placeholder that is never written, so the file stays as it is.
    fn loaders_gone(&mut self) {
        let Some(bg) = self.loading.as_ref() else { return };
        let lost: Vec<usize> = (0..bg.claims.len())
            .filter(|&i| self.canvases[i].is_none() && bg.claims[i].load(Ordering::Acquire))
            .collect();
        for idx in lost {
            log::warn!("reading canvas_{idx}.ron failed; its file is left untouched");
            self.install(idx, SlotLoad {
                canvas: placeholder_canvas(),
                error: Some(format!("Slide {} could not be read — its file is left untouched", idx + 1)),
                protected: true,
            });
        }
    }

    /// Drop the loader once every slot is in.
    fn check_loading_done(&mut self) {
        if let Some(bg) = self.loading.as_ref() {
            if self.canvases.iter().all(Option::is_some) {
                log::info!("all {} slides read in {:.0} ms", bg.claims.len(), bg.started.elapsed().as_secs_f64() * 1000.0);
                crate::perf::line(format!("background load: all {} slides in {:.1} ms", bg.claims.len(), crate::perf::ms(bg.started.elapsed())));
                self.loading = None;
            }
        }
    }

    /// Take in the slides the loader threads have finished. Never
    /// blocks; call once a frame.
    pub fn poll_loads(&mut self) {
        if let Some(bg) = self.loading.as_mut() {
            if bg.tx.is_some() && bg.claims.iter().all(|c| c.load(Ordering::Acquire)) {
                bg.tx = None;
            }
        }
        while let Some(bg) = self.loading.as_ref() {
            match bg.results.try_recv() {
                Ok((idx, load)) => self.install_from_thread(idx, load),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.loaders_gone();
                    break;
                }
            }
        }
        self.check_loading_done();
    }

    /// Move big pictures kept in the loaded slides out to the media
    /// folder (see `picture_store`). Never blocks; call once a frame.
    /// Returns each swapped picture's old bytes and new reference, so
    /// what was loaded for it carries over.
    pub fn store_pictures(&mut self) -> Vec<(Arc<Vec<u8>>, shape::PictureRef)> {
        if self.deleting_media && self.saving.load(Ordering::Acquire) {
            return Vec::new();
        }
        self.deleting_media = false;
        self.pictures.tick(&mut self.canvases, self.active)
    }

    /// Make sure slot `idx` is in memory: read it now if no loader
    /// thread has started on it, or wait for the thread that has.
    fn ensure_loaded(&mut self, idx: usize) {
        if self.canvases[idx].is_some() {
            return;
        }
        let bg = self.loading.as_ref().expect("an unread slide while no loader is running");
        if !bg.claims[idx].swap(true, Ordering::AcqRel) {
            let load = load_slot(idx, bg.passes, &bg.progress[idx]);
            self.install(idx, load);
        }
        while self.canvases[idx].is_none() {
            let Some(bg) = self.loading.as_ref() else { break };
            match bg.results.recv() {
                Ok((i, load)) => self.install_from_thread(i, load),
                Err(mpsc::RecvError) => self.loaders_gone(),
            }
        }
        self.check_loading_done();
    }

    /// Get slot `idx` on its way into memory without waiting: if nobody
    /// is reading it yet, a thread starts on it now rather than when the
    /// loader threads get to it. Until `poll_loads` takes it in, the
    /// active slide shows the `opening` stand-in.
    fn open(&mut self, idx: usize) {
        if self.canvases[idx].is_some() {
            return;
        }
        self.opening = placeholder_canvas();
        if let Some(v) = self.file_views.get(idx) {
            apply_view(&mut self.opening, v);
        }
        self.read_in_background(idx);
    }

    /// Start reading slide `idx` on a thread of its own, unless it is in
    /// already or a loader thread has it.
    fn read_in_background(&mut self, idx: usize) {
        if self.canvases[idx].is_some() {
            return;
        }
        let bg = self.loading.as_ref().expect("an unread slide while no loader is running");
        if bg.claims[idx].swap(true, Ordering::AcqRel) {
            return; // a loader thread has it
        }
        let (passes, progress) = (bg.passes, Arc::clone(&bg.progress));
        // Every slot is claimed once `tx` is gone, and this one was not.
        let tx = bg.tx.clone().expect("a slot is unclaimed");
        let theirs = Arc::clone(&progress);
        let spawned = std::thread::Builder::new().name("slide-opener".into()).spawn(move || {
            let _ = tx.send((idx, read_slot(idx, passes, &theirs[idx])));
        });
        if let Err(e) = spawned {
            log::warn!("could not start a thread to open slide {}: {e}", idx + 1);
            let load = load_slot(idx, passes, &progress[idx]);
            self.install(idx, load);
            self.check_loading_done();
        }
    }

    /// The active slide is still being read: how far along (0..=1), and
    /// the size of its file in bytes.
    pub fn opening(&self) -> Option<(f32, u64)> {
        if self.canvases[self.active].is_some() {
            return None;
        }
        let p = self.loading.as_ref()?.progress.get(self.active)?;
        Some((p.fraction(), p.size()))
    }

    /// Slides are still being read in the background.
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Wait until every slide is in memory.
    pub fn finish_loading(&mut self) {
        for idx in 0..self.canvases.len() {
            self.ensure_loaded(idx);
        }
    }

    /// Slides that failed to load at startup, one message each. Returns
    /// them all at once when every slide has been read; later calls get
    /// an empty list.
    pub fn take_load_errors(&mut self) -> Vec<String> {
        if self.loading.is_some() {
            return Vec::new();
        }
        std::mem::take(&mut self.load_errors)
    }

    /// Mutable access to the active canvas (used by tools).
    ///
    /// This is the *only* way to obtain a `&mut Canvas` (the `canvases`
    /// field is private), which makes it the single choke point for
    /// "something changed" — so it is where the autosave's dirty flag
    /// gets set. Marking on hand-out rather than on actual mutation
    /// deliberately errs toward over-saving: a caller that takes `&mut`
    /// and changes nothing costs one redundant write, whereas a missed
    /// mark would silently lose the user's work.
    ///
    /// A slide still opening is waited for: an edit must never land on
    /// the stand-in, where it would be lost. The app takes no edits while
    /// a slide opens, so this wait is a last resort.
    pub fn active_mut(&mut self) -> &mut Canvas {
        self.ensure_loaded(self.active);
        let c = self.canvases[self.active].as_mut().expect("the active slide is loaded");
        c.dirty = true;
        c
    }

    /// Run an input event (a pen or mouse gesture step, a key) that may
    /// or may not edit the active canvas, flagging it for the autosave
    /// only if it did. Most presses edit nothing — a click that only
    /// selects, a laser-pointer stroke — and on a slide of hundreds of
    /// megabytes each needless save is seconds of work. Every edit
    /// records an undo step or changes an object count, a layer's `rev`
    /// or the active layer, which `Canvas::edit_stamp` covers.
    /// Waits for a slide still opening, like `active_mut`.
    pub fn edit_active<R>(&mut self, f: impl FnOnce(&mut Canvas) -> R) -> R {
        self.ensure_loaded(self.active);
        let c = self.canvases[self.active].as_mut().expect("the active slide is loaded");
        let before = c.edit_stamp();
        let r = f(c);
        if c.edit_stamp() != before {
            c.dirty = true;
        }
        r
    }

    /// The active canvas's pan and zoom, for moving the view. Unlike
    /// `active_mut` this does not flag the canvas for the autosave:
    /// looking around is not an edit, and rewriting a big slide every
    /// few seconds while the user pans and zooms cost seconds of CPU
    /// per save. The autosave writes views to their own small file
    /// instead (`persistence::save_views`).
    /// While the slide opens, the stand-in's view moves.
    pub fn active_view_mut(&mut self) -> (&mut [f32; 2], &mut f32) {
        let c = self.canvases[self.active].as_mut().unwrap_or(&mut self.opening);
        (&mut c.pan, &mut c.zoom)
    }

    /// Scale every slide's view by `f`, pan and zoom alike, read or not
    /// yet: the UI size changed by `1 / f`, and the slides keep their
    /// size and place on screen (a point is `1 / f` times as many pixels
    /// now). Not an edit; the views are written again.
    pub fn scale_views(&mut self, f: f32) {
        use crate::interaction::zoom_pan::{MAX_ZOOM, MIN_ZOOM};
        let scale = |pan: &mut [f32; 2], zoom: &mut f32| {
            *pan = [pan[0] * f, pan[1] * f];
            *zoom = (*zoom * f).clamp(MIN_ZOOM, MAX_ZOOM);
        };
        for c in self.canvases.iter_mut().flatten() {
            scale(&mut c.pan, &mut c.zoom);
        }
        scale(&mut self.opening.pan, &mut self.opening.zoom);
        for v in &mut self.file_views {
            scale(&mut v.pan, &mut v.zoom);
        }
        if let Some(swap) = self.view_swap.as_mut() {
            scale(&mut swap.own.0, &mut swap.own.1);
        }
    }

    /// Put slide `idx`'s view at `pan` / `zoom`, as `active_view_mut`
    /// does for the shown one: not an edit. Nothing for a slide not read.
    pub fn set_view(&mut self, idx: usize, pan: [f32; 2], zoom: f32) {
        if let Some(Some(c)) = self.canvases.get_mut(idx) {
            c.pan = pan;
            c.zoom = zoom;
        }
    }

    /// Read-only access to the active canvas (used by renderer +
    /// screenshot); a blank stand-in while it opens.
    pub fn active(&self) -> &Canvas {
        self.canvases[self.active].as_ref().unwrap_or(&self.opening)
    }

    /// Slide `idx` to look at, if it is read (see `prefetch`).
    pub fn slide(&self, idx: usize) -> Option<&Canvas> {
        self.canvases.get(idx)?.as_ref()
    }

    /// Where pictures sent to slide `idx` go on from. Not an edit: the
    /// slide is not written for it.
    pub fn landing_mut(&mut self, idx: usize) -> Option<&mut crate::tools::beside::Landing> {
        Some(&mut self.canvases.get_mut(idx)?.as_mut()?.landing)
    }

    /// Run `f` on slide `idx` as seen through `pan` / `zoom` instead of
    /// its own view: how the slide window edits the slide it shows. The
    /// tools read the zoom (pens and the eraser work at their size on
    /// screen), and the Select tool its handle sizes. The slide's own view
    /// is put back when `f` returns, so looking around in the window never
    /// moves it. Flags the slide for the autosave only if `f` edited it
    /// (see `edit_active`). `None` for a slide not read yet, which this
    /// never waits for.
    pub fn edit_slide_in_view<R>(&mut self, idx: usize, pan: [f32; 2], zoom: f32, f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
        let c = self.canvases.get_mut(idx)?.as_mut()?;
        let (own_pan, own_zoom) = (c.pan, c.zoom);
        let before = c.edit_stamp();
        c.pan = pan;
        c.zoom = zoom;
        let r = f(c);
        c.pan = own_pan;
        c.zoom = own_zoom;
        if c.edit_stamp() != before {
            c.dirty = true;
        }
        Some(r)
    }

    /// Slide `id` wherever it is now: in any place, the pins board, or
    /// deleted and kept for undo.
    pub fn slide_by_id(&self, id: canvas::SlideId) -> Option<&Canvas> {
        self.canvases
            .iter()
            .flatten()
            .chain(std::iter::once(&self.board))
            .chain(self.deleted.iter().map(|d| &d.canvas))
            .find(|c| c.id == id)
    }

    /// Run `f` on slide `id` wherever it is now (`slide_by_id`). Flags it
    /// for the autosave only if `f` edited it (see `edit_active`).
    pub fn edit_slide_by_id<R>(&mut self, id: canvas::SlideId, f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
        let c = self
            .canvases
            .iter_mut()
            .flatten()
            .chain(std::iter::once(&mut self.board))
            .chain(self.deleted.iter_mut().map(|d| &mut d.canvas))
            .find(|c| c.id == id)?;
        let before = c.edit_stamp();
        let r = f(c);
        if c.edit_stamp() != before {
            c.dirty = true;
        }
        Some(r)
    }

    /// Have slide `idx` read soon, without going to it: a slide shown
    /// somewhere other than the canvas (the slide window) asks for itself
    /// here. Does nothing for a slide that is in, or being read.
    pub fn prefetch(&mut self, idx: usize) {
        if idx < self.canvases.len() {
            self.read_in_background(idx);
        }
    }

    /// Slide `idx` is locked: no edits, only looking (panning, zooming,
    /// selecting).
    pub fn is_locked(&self, idx: usize) -> bool {
        self.locks.get(idx).copied().unwrap_or(false)
    }

    /// Lock or unlock slide `idx`. Not an edit of the slide: only
    /// `locks.ron` is written.
    pub fn set_locked(&mut self, idx: usize, locked: bool) {
        if let Some(l) = self.locks.get_mut(idx) {
            *l = locked;
        }
    }

    /// How many locks are the slides': all but the pins board's slot,
    /// which is last while the pins window's frame runs.
    fn slide_locks(&self) -> usize {
        self.locks.len() - usize::from(self.on_board())
    }

    /// Every slide is locked.
    pub fn all_locked(&self) -> bool {
        self.locks[..self.slide_locks()].iter().all(|&l| l)
    }

    /// Lock every slide, or unlock them all. Like `set_locked`, no edit of
    /// any slide: only `locks.ron` is written.
    pub fn set_all_locked(&mut self, locked: bool) {
        let n = self.slide_locks();
        self.locks[..n].fill(locked);
    }

    /// The active slide takes edits: it is read and not locked.
    pub fn active_editable(&self) -> bool {
        self.canvases[self.active].is_some() && !self.is_locked(self.active) && !self.view_locked()
    }

    /// Bring the arrows of every slide read in line with the objects they
    /// are attached to (`Canvas::settle_arrows`), and the circles that join
    /// slides with where they lead (`settle_portals`): once a frame, before
    /// anything is drawn. Not an edit: no slide is flagged for the
    /// autosave. Slides nothing changed on cost next to nothing.
    pub fn settle_arrows(&mut self) {
        self.canvases.iter_mut().flatten().for_each(Canvas::settle_arrows);
        self.board.settle_arrows();
        self.settle_portals();
    }

    /// Run an input event on the active slide when it takes no edits
    /// (locked): the Select tool only picks there (`view_only`), which may
    /// change the active layer and nothing else, and the slide is never
    /// flagged for the autosave, so its file is left alone. `None` while
    /// the slide is still opening.
    pub fn look_active<R>(&mut self, f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
        self.canvases[self.active].as_mut().map(f)
    }

    /// Make layer `li` the active slide's active layer, where a selection
    /// is and new ink goes. Saved with the slide when it takes edits; on
    /// a locked one it is only where the selection is, and the slide's
    /// file is left alone. Nothing for a slide still opening.
    pub fn set_active_layer(&mut self, li: usize) {
        let editable = self.active_editable();
        let Some(c) = self.canvases[self.active].as_mut() else { return };
        if li >= c.layers.len() || c.active_layer == li {
            return;
        }
        c.active_layer = li;
        if editable {
            c.dirty = true;
        }
    }

    /// Index of the active canvas (for status bar display).
    pub fn active_index(&self) -> usize { self.active }

    /// Total canvas count (for status bar display: "2 / 5").
    pub fn count(&self) -> usize { self.canvases.len() }

    /// Rebuild every stroke's render cache with the given position-pass
    /// budget. Called when the user switches smoothing level so the
    /// existing strokes get rerendered with the new look.
    pub fn rebuild_all_caches(&mut self, position_passes: usize) {
        for canvas in self.canvases.iter_mut().flatten() {
            for layer in &mut canvas.layers {
                for stroke in &mut layer.strokes {
                    stroke.cache = None;
                    stroke.build_cache_with(position_passes);
                }
            }
        }
        // Slides still being read get the same treatment when they land.
        if let Some(bg) = self.loading.as_mut() {
            bg.passes = position_passes;
            bg.caches_stale = true;
        }
    }

    /// Move to the next slide. On the last one it stays: new slides come
    /// only from the new-slide key (`push_canvas`, then `move_slide` to
    /// after the active one). False only on the last slide, which has no
    /// next one.
    pub fn next(&mut self) -> bool {
        if self.on_board() {
            return true;
        }
        if self.active + 1 >= self.canvases.len() {
            return false;
        }
        self.active += 1;
        self.open(self.active);
        true
    }

    /// Move to the next canvas, wrapping from the last to the first —
    /// cycling never grows the deck, unlike `next`.
    pub fn cycle_next(&mut self) {
        if self.on_board() {
            return;
        }
        self.go_to((self.active + 1) % self.canvases.len());
    }

    /// Append a ready-made canvas (an opened PureRef board) as the last
    /// slide and move into it. Returns its index. The canvas keeps its
    /// own `dirty` flag; a `Canvas::default()`-built one is dirty, so the
    /// next autosave writes it.
    pub fn push_canvas(&mut self, canvas: Canvas) -> usize {
        // On the pins board a new slide goes before it, and the window
        // stays on the board.
        if let Some(v) = self.view_swap.as_mut().filter(|v| v.board) {
            let n = v.slide;
            self.canvases.insert(n, Some(canvas));
            self.names.insert(n, String::new());
            self.locks.insert(n, false);
            v.slide += 1;
            self.active = v.slide;
            return n;
        }
        self.canvases.push(Some(canvas));
        self.names.push(String::new());
        self.locks.push(false);
        self.active = self.canvases.len() - 1;
        self.active
    }

    /// Go to slide `idx`. One still being read shows as opening until
    /// it is in (see `open`).
    pub fn go_to(&mut self, idx: usize) {
        // The pins board is no slide to go from.
        if self.on_board() {
            return;
        }
        if idx < self.canvases.len() {
            self.active = idx;
            self.open(idx);
        }
    }

    /// The slides visited, most recent first.
    pub fn recent(&self) -> &[usize] {
        &self.recent
    }

    /// Note the active slide as the most recently visited. Call once a
    /// frame; held back while a recently-used walk is under way, and
    /// while a second window's frame runs (its slide is no visit).
    pub fn note_visit(&mut self) {
        if self.recent_walk.is_none() && self.view_swap.is_none() && self.recent.first() != Some(&self.active) {
            let a = self.active;
            self.recent.retain(|&i| i != a);
            self.recent.insert(0, a);
        }
    }

    /// Step through the visited slides in recently-used order, like
    /// Alt+Tab: `older` goes back in time (Ctrl+Tab), else forward
    /// (Ctrl+Shift+Tab). The first step back from the active slide goes
    /// to the one visited before it, so a single tap flips between the
    /// last two; more taps before `end_recent_walk` go further back.
    /// With fewer than two slides visited it steps by slide number.
    pub fn walk_recent(&mut self, older: bool) {
        if self.on_board() {
            return;
        }
        self.note_visit();
        let n = self.recent.len();
        if n < 2 {
            if older { self.cycle_next() } else { self.prev() }
            return;
        }
        let pos = self.recent_walk.unwrap_or(0);
        let pos = if older { (pos + 1) % n } else { (pos + n - 1) % n };
        self.recent_walk = Some(pos);
        self.go_to(self.recent[pos]);
    }

    /// The walk is over (Ctrl let go): the slide it stopped on becomes
    /// the most recent.
    pub fn end_recent_walk(&mut self) {
        if self.recent_walk.take().is_some() {
            self.note_visit();
        }
    }

    /// Move slide `from` to place `to`, the slides between shifting one
    /// place to make room; the slide shown stays shown. Its name, lock,
    /// view, undo history and pins go with it. Not an edit of any slide:
    /// on disk only files are renamed (see `persistence::SlideMove`), at
    /// the next save. Refused, with the reason, while that cannot be
    /// done safely.
    pub fn move_slide(&mut self, from: usize, to: usize) -> Result<(), &'static str> {
        if self.on_board() {
            return Err("The pins board is not a slide to move");
        }
        let n = self.canvases.len();
        if from >= n || to >= n || from == to {
            return Ok(());
        }
        if let Some(why) = self.moves_blocked() {
            return Err(why);
        }
        let map = |i: usize| moved_index(from, to, i);
        // Where each slide now is came from: `order[j]` is the old place
        // of the slide now at `j`.
        let mut order: Vec<usize> = (0..n).collect();
        let o = order.remove(from);
        order.insert(to, o);
        let slide = self.canvases.remove(from);
        self.canvases.insert(to, slide);
        let name = self.names.remove(from);
        self.names.insert(to, name);
        let lock = self.locks.remove(from);
        self.locks.insert(to, lock);
        self.active = map(self.active);
        if let Some(v) = self.view_swap.as_mut() {
            v.main = map(v.main);
            v.slide = map(v.slide);
        }
        for i in &mut self.recent {
            *i = map(*i);
        }
        self.recent_walk = None;
        // Pins find their slide by number.
        self.pins.forget_scans();
        // Fold into a move whose renames are still to run: the files are
        // where that one found them.
        let disk: Vec<usize> = match self.pending_move.take() {
            Some(mut pending) => {
                pending.extend(pending.len()..n);
                order.iter().map(|&i| pending[i]).collect()
            }
            None => order,
        };
        self.pending_move = disk.iter().enumerate().any(|(j, &i)| i != j).then_some(disk);
        Ok(())
    }

    /// Why no slide can change places just now, if none can: moving one,
    /// or putting a new one in between others, renames the files after it
    /// at the next save, which waits for these.
    pub fn moves_blocked(&self) -> Option<&'static str> {
        if self.loading.is_some() {
            Some("The slides are still opening — try again in a moment")
        } else if !self.protected.is_empty() {
            Some("A slide that could not be read is kept in place, so slides can't change places")
        } else if self.prune_orphans {
            Some("Still saving after the deleted slide — try again in a moment")
        } else if self.move_stuck {
            Some("The last move is still being written — try again in a moment")
        } else {
            None
        }
    }

    /// Run the renames a reorder is waiting on (`move_slide`), with the
    /// names, locks and views in the new order. False when they failed:
    /// nothing else should be written then, and the next call tries again.
    fn apply_pending_move(&mut self) -> bool {
        let Some(order) = self.pending_move.clone() else { return true };
        // Never on the real slides from a test.
        #[cfg(test)]
        assert!(std::env::var_os("OSN_DATA_DIR").is_some(), "a test renamed slide files without OSN_DATA_DIR");
        let views: Vec<SlideView> = self.canvases.iter().flatten().map(view_of).collect();
        let mv = crate::persistence::SlideMove { order, names: self.names.clone(), locks: self.locks.clone(), views: views.clone(), placing: false };
        let t = Instant::now();
        match crate::persistence::move_slide_files(&mv) {
            Ok(()) => {
                crate::perf::line(format!("slides reordered on disk in {:.1} ms", crate::perf::ms(t.elapsed())));
                self.pending_move = None;
                self.move_stuck = false;
                self.saved_names = mv.names;
                self.saved_locks = mv.locks;
                self.saved_views = views.into_iter().map(Some).collect();
                true
            }
            Err(e) => {
                log::warn!("could not reorder the slide files yet: {e:#}");
                self.move_stuck = true;
                false
            }
        }
    }

    /// Slide `idx`'s name; empty when it has none.
    pub fn name(&self, idx: usize) -> &str {
        self.names.get(idx).map_or("", String::as_str)
    }

    /// Name slide `idx` (surrounding spaces dropped; empty unnames it).
    /// Not an edit of the slide: only `names.ron` is written.
    pub fn rename(&mut self, idx: usize, name: &str) {
        if let Some(n) = self.names.get_mut(idx) {
            *n = name.trim().to_string();
        }
    }

    // ---- pins ---------------------------------------------------------

    /// Bring the pins up to date with the slides: once a frame, and after
    /// anything that pins or unpins objects.
    pub fn refresh_pins(&mut self) {
        self.pins.refresh(&self.canvases);
    }

    /// The pins with objects to show on the active slide, bottom to top.
    pub fn pinned(&self) -> Vec<pins::Pinned<'_>> {
        // Pins are the main window's: a second window shows none, except
        // on the pins board, where the global ones show as the window
        // sees them (so handles, hit tests and their bar need nothing
        // else).
        if let Some((pan, zoom)) = self.board_view() {
            return self.window_pins().into_iter().map(|p| pins::Pinned { pin: p.pin.viewed(pan, zoom), ..p }).collect();
        }
        if self.view_swap.is_some() {
            return Vec::new();
        }
        self.pins.pinned(&self.canvases, self.active)
    }

    /// Move the chosen objects of the active slide's layer `li` to slide
    /// `to`, onto its active layer, where they show now: through `to`'s
    /// own pan and zoom they land on the same spot of the screen, at the
    /// same size. One undo step on each slide. Moved objects leave their
    /// pin, like copies (a pin shows objects of one slide). Returns where
    /// they landed on `to`'s active layer, ready to select; `None` (and
    /// nothing moved) to the slide itself, a slide that does not exist,
    /// or a locked one, and from a locked slide.
    pub fn move_objects_to(&mut self, to: usize, li: usize, strokes: &[usize], shapes: &[usize]) -> Option<hit::Selection> {
        let from = self.active;
        if to >= self.canvases.len() {
            return None;
        }
        self.ensure_loaded(from);
        self.ensure_loaded(to);
        let (src, dst) = (self.canvases[from].as_ref()?, self.canvases[to].as_ref()?);
        // Slide `from` point p shows at pan_f + p·zoom_f; slide `to`
        // shows the point (pan_f − pan_t + p·zoom_f) / zoom_t there.
        let k = src.zoom / dst.zoom.max(1e-6);
        let d = [(src.pan[0] - dst.pan[0]) / dst.zoom.max(1e-6), (src.pan[1] - dst.pan[1]) / dst.zoom.max(1e-6)];
        let m = affine::Affine::scale_about([0.0, 0.0], k, k).then(affine::Affine::translate(d));
        self.transfer_objects(from, to, li, strokes, shapes, &m)
    }

    /// Objects dragged from one window and let go over the other:
    /// `transfer_objects` when the windows show different slides, or a
    /// move in place (one undo step) when both show the same one. Returns
    /// the dropped objects, to select.
    pub fn drop_objects(&mut self, from: usize, to: usize, li: usize, strokes: &[usize], shapes: &[usize], m: &affine::Affine) -> Option<hit::Selection> {
        if from != to {
            return self.transfer_objects(from, to, li, strokes, shapes, m);
        }
        if self.is_locked(from) || (strokes.is_empty() && shapes.is_empty()) {
            return None;
        }
        self.canvases.get_mut(from)?.as_mut()?.transform_objects(li, strokes, shapes, m);
        Some(hit::Selection { strokes: strokes.to_vec(), shapes: shapes.to_vec() })
    }

    /// Move the chosen objects of slide `from`'s layer `li` to slide
    /// `to`'s active layer, each point taken through `m` (slide `from`'s
    /// units to slide `to`'s): what "Move to slide" and dragging between
    /// the canvas and the slide window do. One undo step on each slide;
    /// moved objects leave their pin. Arrows between two of them come along,
    /// and other arrows on them go. Returns where they landed on `to`,
    /// ready to select; `None` (and nothing moved) when the slides are
    /// the same, either is locked or not read yet, or nothing was chosen.
    pub fn transfer_objects(&mut self, from: usize, to: usize, li: usize, strokes: &[usize], shapes: &[usize], m: &affine::Affine) -> Option<hit::Selection> {
        if from == to || self.is_locked(to) || self.is_locked(from) {
            return None;
        }
        let src = self.canvases.get(from)?.as_ref()?;
        self.canvases.get(to)?.as_ref()?;
        let layer = src.layers.get(li)?;
        let mut with_arrows = shapes.to_vec();
        with_arrows.extend(src.arrows_between(li, strokes, shapes));
        with_arrows.sort_unstable();
        with_arrows.dedup();
        let shapes = &with_arrows[..];
        let mut moved_strokes: Vec<stroke::Stroke> = strokes.iter().filter_map(|&i| layer.strokes.get(i).cloned()).collect();
        let mut moved_shapes: Vec<shape::Shape> = shapes.iter().filter_map(|&i| layer.shapes.get(i).cloned()).collect();
        if moved_strokes.is_empty() && moved_shapes.is_empty() {
            return None;
        }
        for s in &mut moved_strokes {
            s.apply_affine(m);
            s.pin = 0;
        }
        for s in &mut moved_shapes {
            s.apply_affine(m);
            s.set_pin(0);
        }
        // Ids of their own: undone here and moved again, `to` would have
        // two objects with one.
        canvas::reanchor_copies(&mut moved_strokes, &mut moved_shapes);
        self.canvases[from].as_mut()?.delete_objects(li, strokes, shapes);
        let dst = self.canvases[to].as_mut()?;
        let target = dst.active_layer;
        let placed = dst.insert_objects(target, moved_strokes, moved_shapes);
        self.refresh_pins();
        Some(placed)
    }

    /// The global pins, for the slide window to show in place of the
    /// canvas (see `set_globals_away`).
    pub fn global_pins(&self) -> Vec<pins::Pinned<'_>> {
        self.pins.globals(&self.canvases)
    }

    /// Show the global pins in the slide window instead of on the canvas:
    /// `pinned` then leaves them out. Not an edit; not saved.
    pub fn set_pins_away(&mut self, away: bool) {
        self.pins.set_away(away);
    }

    /// What the pins window shows, as stored (canvas-area points): the
    /// global pins. Local ones stay on their slide on the main window.
    pub fn window_pins(&self) -> Vec<pins::Pinned<'_>> {
        self.pins.globals(&self.canvases)
    }

    /// The canvas area is `area` points across: pins show wholly inside
    /// it (see `PinBoard::set_area`). Their kept places do not change.
    pub fn set_pin_area(&mut self, area: [f32; 2]) {
        self.pins.set_area(area);
    }

    /// Some pin has objects to show on the active slide, whether or not
    /// pins are hidden.
    /// Every tag on the slides read so far, each once (case aside, the
    /// first spelling met), in name order, with how many slides and
    /// objects carry it; and how many slides are still being read, whose
    /// tags are not in yet.
    pub fn tag_index(&self) -> (Vec<TagCount>, usize) {
        let mut out: Vec<TagCount> = Vec::new();
        // Tag (by `units::tag_key`) → its place in `out`. Looked up, not
        // searched: the list shows every frame it is open, and a slide
        // can hold thousands of tagged objects.
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut unread = 0;
        for slot in &self.canvases {
            let Some(c) = slot else {
                unread += 1;
                continue;
            };
            let mut on_this: HashSet<usize> = HashSet::new();
            for l in &c.layers {
                let tags = l.strokes.iter().flat_map(|s| s.tags.iter()).chain(l.shapes.iter().flat_map(|s| s.tags().iter()));
                for t in tags {
                    let k = *at.entry(units::tag_key(t)).or_insert_with(|| {
                        out.push(TagCount { tag: t.clone(), slides: 0, objects: 0 });
                        out.len() - 1
                    });
                    out[k].objects += 1;
                    if on_this.insert(k) {
                        out[k].slides += 1;
                    }
                }
            }
        }
        out.sort_by_cached_key(|e| units::tag_key(&e.tag));
        (out, unread)
    }

    /// Put `to` in place of tag `from` on every object of every slide
    /// read (merging with tags it has already). See `retag`.
    pub fn rename_tag(&mut self, from: &str, to: &[String]) -> (usize, usize) {
        self.retag(|tags| {
            if !tags.iter().any(|t| same_tag(t, from)) {
                return None;
            }
            let mut out: Vec<String> = Vec::new();
            let mut put = |t: &String| {
                if !out.iter().any(|o| same_tag(o, t)) {
                    out.push(t.clone());
                }
            };
            for t in tags {
                if same_tag(t, from) {
                    to.iter().for_each(&mut put);
                } else {
                    put(t);
                }
            }
            (out != tags).then_some(out)
        })
    }

    /// Give the shape at `idx`, `li`, `shape` tag `tag` too, in one undo
    /// step on its slide. False when its slide is locked or not read, it
    /// is not there, or it has the tag already.
    pub fn add_tag(&mut self, idx: usize, li: usize, shape: usize, tag: &str) -> bool {
        if self.is_locked(idx) {
            return false;
        }
        let Some(c) = self.canvases.get_mut(idx).and_then(|c| c.as_mut()) else { return false };
        let Some(s) = c.layers.get(li).and_then(|l| l.shapes.get(shape)) else { return false };
        if s.tags().iter().any(|t| same_tag(t, tag)) {
            return false;
        }
        let mut tags = s.tags().to_vec();
        tags.push(tag.to_string());
        c.set_tags_each(li, &[], &[(shape, tags)])
    }

    /// Take `tag` off these shapes of layer `li` on slide `idx`, in one
    /// undo step. How many had it (none on a locked or unread slide).
    pub fn drop_tag_each(&mut self, idx: usize, li: usize, shapes: &[usize], tag: &str) -> usize {
        if self.is_locked(idx) {
            return 0;
        }
        let Some(c) = self.canvases.get_mut(idx).and_then(|c| c.as_mut()) else { return 0 };
        let Some(l) = c.layers.get(li) else { return 0 };
        let list: Vec<(usize, Vec<String>)> = shapes
            .iter()
            .filter_map(|&i| l.shapes.get(i).map(|s| (i, s.tags())))
            .filter(|(_, tags)| tags.iter().any(|t| same_tag(t, tag)))
            .map(|(i, tags)| (i, tags.iter().filter(|t| !same_tag(t, tag)).cloned().collect()))
            .collect();
        let n = list.len();
        if n > 0 && c.set_tags_each(li, &[], &list) {
            n
        } else {
            0
        }
    }

    /// Delete the shape at `idx`, `li`, `shape` in one undo step on its
    /// slide, if it is still the picture whose bytes are `png`. False when
    /// its slide is locked or not read, or it is not there any more.
    pub fn delete_picture(&mut self, idx: usize, li: usize, shape: usize, png: &std::sync::Arc<Vec<u8>>) -> bool {
        if self.is_locked(idx) {
            return false;
        }
        let Some(c) = self.canvases.get_mut(idx).and_then(|c| c.as_mut()) else { return false };
        let still = matches!(c.layers.get(li).and_then(|l| l.shapes.get(shape)), Some(shape::Shape::Raster { png: p, .. }) if std::sync::Arc::ptr_eq(p, png));
        if !still {
            return false;
        }
        c.delete_objects(li, &[], &[shape]);
        true
    }

    /// Take tag `tag` off every object of every slide read. See `retag`.
    pub fn remove_tag(&mut self, tag: &str) -> (usize, usize) {
        self.retag(|tags| tags.iter().any(|t| same_tag(t, tag)).then(|| tags.iter().filter(|t| !same_tag(t, tag)).cloned().collect()))
    }

    /// Retag objects on every slide read: `f` gives an object's new tags,
    /// or `None` to leave it. A locked slide is left as it is. One undo
    /// step per layer changed, on its own slide. Returns how many objects
    /// changed, and how many locked slides had some that did not.
    fn retag(&mut self, f: impl Fn(&[String]) -> Option<Vec<String>>) -> (usize, usize) {
        let (mut changed, mut locked) = (0, 0);
        for idx in 0..self.canvases.len() {
            let is_locked = self.is_locked(idx);
            let Some(c) = self.canvases[idx].as_mut() else { continue };
            let mut touched = false;
            for li in 0..c.layers.len() {
                let l = &c.layers[li];
                let strokes: Vec<(usize, Vec<String>)> = l.strokes.iter().enumerate().filter_map(|(i, s)| Some((i, f(&s.tags)?))).collect();
                let shapes: Vec<(usize, Vec<String>)> = l.shapes.iter().enumerate().filter_map(|(i, s)| Some((i, f(s.tags())?))).collect();
                if strokes.is_empty() && shapes.is_empty() {
                    continue;
                }
                touched = true;
                if !is_locked {
                    changed += strokes.len() + shapes.len();
                    c.set_tags_each(li, &strokes, &shapes);
                }
            }
            if touched && is_locked {
                locked += 1;
            }
        }
        (changed, locked)
    }

    pub fn has_pins(&self) -> bool {
        if self.on_board() {
            return !self.window_pins().is_empty();
        }
        self.view_swap.is_none() && self.pins.any(self.active)
    }

    /// For a second window's frame: slide `idx` becomes the active one,
    /// seen through `pan` / `zoom`, so the app's code, which works on the
    /// active slide, works on it. Pins and the visit history are the main
    /// window's and keep out (`pinned` is empty). `None`, changing
    /// nothing, while that slide is not read yet or a frame is in already.
    pub fn enter_view(&mut self, idx: usize, pan: [f32; 2], zoom: f32, locked: bool) -> Option<()> {
        if self.view_swap.is_some() {
            return None;
        }
        let c = self.canvases.get_mut(idx)?.as_mut()?;
        self.view_swap = Some(ViewSwap { main: self.active, slide: idx, own: (c.pan, c.zoom), locked, board: false });
        c.pan = pan;
        c.zoom = zoom;
        self.active = idx;
        Some(())
    }

    /// End a second window's frame: the main window's slide is active
    /// again, and the window's slide has its own view back. Returns the
    /// slide the window shows now (it may have gone to another) and its
    /// view there.
    pub fn leave_view(&mut self) -> Option<(usize, [f32; 2], f32)> {
        let v = self.view_swap.take()?;
        if v.board {
            // The board goes back to its own place; the slides are as
            // they were (nothing may delete, move or go past it).
            let n = v.slide;
            let (pan, zoom) = match self.canvases.get(n) {
                Some(Some(c)) => (c.pan, c.zoom),
                _ => ([0.0; 2], 1.0),
            };
            if n < self.canvases.len() {
                let slot = self.canvases.remove(n);
                self.names.remove(n);
                self.locks.remove(n);
                if let Some(mut b) = slot {
                    (b.pan, b.zoom) = v.own;
                    self.board = b;
                }
            }
            self.active = v.main.min(self.canvases.len().saturating_sub(1));
            return Some((BOARD, pan, zoom));
        }
        let now = self.active.min(self.canvases.len().saturating_sub(1));
        let (pan, zoom) = match self.canvases.get(now) {
            Some(Some(c)) => (c.pan, c.zoom),
            _ => (self.opening.pan, self.opening.zoom),
        };
        // Its own view back, wherever it is now.
        if let Some(Some(c)) = self.canvases.get_mut(v.slide) {
            (c.pan, c.zoom) = v.own;
        }
        self.active = v.main.min(self.canvases.len().saturating_sub(1));
        Some((now, pan, zoom))
    }

    /// While a second window's frame runs: the main window's slide and
    /// its view there.
    pub fn main_view(&self) -> Option<(usize, [f32; 2], f32)> {
        let v = self.view_swap.as_ref()?;
        if v.main == v.slide {
            return Some((v.main, v.own.0, v.own.1));
        }
        let c = self.canvases.get(v.main)?.as_ref()?;
        Some((v.main, c.pan, c.zoom))
    }

    /// For the slide window's frame on the pins board: the board becomes
    /// the active slide, seen through `pan` / `zoom` (its units are the
    /// canvas area's points, as pins' places), so every tool works on it.
    /// The global pins are handed out as the window shows them
    /// (`pinned`). `leave_view` takes it out again. `None`, changing
    /// nothing, while another such frame is in.
    pub fn enter_board(&mut self, pan: [f32; 2], zoom: f32, locked: bool) -> Option<()> {
        if self.view_swap.is_some() {
            return None;
        }
        let n = self.canvases.len();
        let mut b = std::mem::take(&mut self.board);
        let own = (b.pan, b.zoom);
        b.pan = pan;
        b.zoom = zoom;
        self.canvases.push(Some(b));
        self.names.push("Pins board".to_string());
        self.locks.push(false);
        self.view_swap = Some(ViewSwap { main: self.active, slide: n, own, locked, board: true });
        self.active = n;
        Some(())
    }

    /// The pins board's ink, drawn in the pins window (its own pan and
    /// zoom are not used).
    pub fn board(&self) -> &Canvas {
        &self.board
    }

    /// The slide window's frame is on the pins board.
    pub fn on_board(&self) -> bool {
        self.view_swap.as_ref().is_some_and(|v| v.board)
    }

    /// On the pins board: the global pins as stored (not as the window
    /// shows them), for writing a move back (`Pin::unviewed`), and the
    /// view to undo.
    pub fn board_view(&self) -> Option<([f32; 2], f32)> {
        let v = self.view_swap.as_ref().filter(|v| v.board)?;
        let c = self.canvases.get(v.slide)?.as_ref()?;
        Some((c.pan, c.zoom))
    }

    /// A second window's frame is running.
    pub fn in_view(&self) -> bool {
        self.view_swap.is_some()
    }

    /// A second window's frame is running, and that window is locked.
    pub fn view_locked(&self) -> bool {
        self.view_swap.as_ref().is_some_and(|v| v.locked)
    }

    pub fn pins_hidden(&self) -> bool {
        self.pins.hidden()
    }

    /// Hide every pin, or show them again (not an edit; not saved).
    pub fn set_pins_hidden(&mut self, hidden: bool) {
        self.pins.set_hidden(hidden);
    }

    /// Pin places, for moving, resizing and turning pins. Not an edit of
    /// any slide.
    pub fn pin_board(&mut self) -> &mut pins::PinBoard {
        &mut self.pins
    }

    /// Pin the chosen objects of the active slide's layer `li` together as
    /// one new pin, placed `offset` screen points from where they show
    /// now; `local` shows it on this slide only. Objects in another pin
    /// leave it. One undo step on the slide. Returns the new pin's id, or
    /// `None` when nothing was chosen.
    pub fn pin_objects(&mut self, li: usize, strokes: &[usize], shapes: &[usize], offset: [f32; 2], local: bool) -> Option<u64> {
        // The board's ink shows on every slide already; and the board is
        // no slide a pin could point at.
        if self.on_board() {
            return None;
        }
        let id = self.pins.fresh_id();
        let c = self.canvases[self.active].as_mut()?;
        let bounds = pins::objects_bounds(c.layers.get(li)?, strokes, shapes)?;
        if !c.set_pin(li, strokes, shapes, id) {
            return None;
        }
        let a = pins::center_of(bounds);
        self.pins.add(pins::Pin {
            id,
            center: [c.pan[0] + a[0] * c.zoom + offset[0], c.pan[1] + a[1] * c.zoom + offset[1]],
            scale: c.zoom,
            angle: 0.0,
            local,
        });
        self.refresh_pins();
        Some(id)
    }

    /// Take the chosen objects of the active slide's layer `li` out of
    /// whatever pin they are in. One undo step; false if none was pinned.
    pub fn unpin_objects(&mut self, li: usize, strokes: &[usize], shapes: &[usize]) -> bool {
        let unpinned = self.active_mut().set_pin(li, strokes, shapes, 0);
        self.refresh_pins();
        unpinned
    }

    /// Take every object out of pin `id`, on whichever slide it is (an
    /// undo step there). The objects stay on their slide. False if the
    /// pin has nothing to show.
    pub fn unpin(&mut self, id: u64) -> bool {
        let Some((slide, members)) = self.pins.members(id) else { return false };
        let members = members.to_vec();
        let Some(c) = self.canvases.get_mut(slide).and_then(Option::as_mut) else { return false };
        let mut layers: Vec<usize> = members.iter().map(|m| m.layer).collect();
        layers.dedup();
        for li in layers {
            let (mut strokes, mut shapes) = (Vec::new(), Vec::new());
            for m in members.iter().filter(|m| m.layer == li) {
                match m.obj {
                    hit::ObjRef::Stroke(i) => strokes.push(i),
                    hit::ObjRef::Shape(i) => shapes.push(i),
                }
            }
            strokes.sort_unstable();
            shapes.sort_unstable();
            c.set_pin(li, &strokes, &shapes, 0);
        }
        self.refresh_pins();
        true
    }

    /// Undo the last step on the active slide (the pins board, in the
    /// pins window). A step that changed pins puts them back too.
    pub fn undo_active(&mut self) {
        self.step_active(true);
    }

    /// Redo the step undone last on the active slide.
    pub fn redo_active(&mut self) {
        self.step_active(false);
    }

    fn step_active(&mut self, undo: bool) {
        self.ensure_loaded(self.active);
        let i = self.active;
        let Some(c) = self.canvases.get_mut(i).and_then(Option::as_mut) else { return };
        let top = if undo { c.undo_log.last() } else { c.redo_log.last() };
        if !matches!(top, Some(canvas::UndoEntry::Pins(..))) {
            if undo { c.undo() } else { c.redo() }
            return;
        }
        let entry = if undo { c.undo_log.pop() } else { c.redo_log.pop() };
        let Some(canvas::UndoEntry::Pins(inner, change)) = entry else { return };
        // Only an edit made with the pins flags the slide for saving: pin
        // places are kept in `pins.ron`.
        let back_inner = inner.and_then(|e| if undo { c.undo_entry(*e) } else { c.redo_entry(*e) });
        let back = self.apply_pin_change(*change);
        let Some(c) = self.canvases.get_mut(i).and_then(Option::as_mut) else { return };
        let other = if undo { &mut c.redo_log } else { &mut c.undo_log };
        other.push(canvas::UndoEntry::Pins(back_inner.map(Box::new), Box::new(back)));
    }

    /// Put pins back as `ch` says: places, order, and pins taken apart or
    /// made again from their objects. Returns what puts them back again.
    pub fn apply_pin_change(&mut self, ch: pins::PinChange) -> pins::PinChange {
        let mut back = pins::PinChange::default();
        for p in ch.places {
            if let Some(now) = self.pins.place(p.id) {
                back.places.push(now);
            }
            if let Some(pin) = self.pins.get_mut(p.id) {
                *pin = p;
            }
        }
        if let Some(order) = ch.order {
            back.order = Some(self.pins.order());
            self.pins.set_order(&order);
        }
        for t in ch.tags {
            if t.on {
                if self.repin(&t) {
                    back.tags.push(pins::PinTag { on: false, ..t });
                }
            } else if let Some(tag) = self.pin_tag(t.id) {
                if self.unpin(t.id) {
                    back.tags.push(tag);
                }
            }
        }
        self.refresh_pins();
        back
    }

    /// What makes pin `id` again once it is taken apart: its objects and
    /// their box.
    pub fn pin_tag(&self, id: u64) -> Option<pins::PinTag> {
        let (slide, members, bounds) = self.pins.found(id)?;
        Some(pins::PinTag { id, slide, members: members.to_vec(), bounds, on: true })
    }

    /// Pin `t.members` of slide `t.slide` as pin `t.id` again (an undo
    /// step there), if they are still those objects and in no pin.
    fn repin(&mut self, t: &pins::PinTag) -> bool {
        let Some(c) = self.canvases.get_mut(t.slide).and_then(Option::as_mut) else { return false };
        let mut layers: Vec<usize> = t.members.iter().map(|m| m.layer).collect();
        layers.sort_unstable();
        layers.dedup();
        let mut lists = Vec::new();
        let mut bb: Option<[f32; 4]> = None;
        for &li in &layers {
            let Some(layer) = c.layers.get(li) else { return false };
            let (mut strokes, mut shapes) = (Vec::new(), Vec::new());
            for m in t.members.iter().filter(|m| m.layer == li) {
                let free = match m.obj {
                    hit::ObjRef::Stroke(k) => layer.strokes.get(k).map(|s| s.pin == 0),
                    hit::ObjRef::Shape(k) => layer.shapes.get(k).map(|s| s.pin() == 0),
                };
                if free != Some(true) {
                    return false;
                }
                match m.obj {
                    hit::ObjRef::Stroke(k) => strokes.push(k),
                    hit::ObjRef::Shape(k) => shapes.push(k),
                }
            }
            strokes.sort_unstable();
            shapes.sort_unstable();
            if let Some(b) = pins::objects_bounds(layer, &strokes, &shapes) {
                bb = Some(bb.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]));
            }
            lists.push((li, strokes, shapes));
        }
        // The same objects: they have not moved since.
        let same = bb.is_some_and(|b| b.iter().zip(t.bounds).all(|(x, y)| (x - y).abs() <= 1e-3 * (1.0 + y.abs())));
        if !same {
            return false;
        }
        for (li, strokes, shapes) in lists {
            c.set_pin(li, &strokes, &shapes, t.id);
        }
        c.dirty = true;
        self.refresh_pins();
        true
    }

    /// Keep `change` (what puts pins back) as one undo step of the active
    /// slide or pins board, with the edit of it made since its undo
    /// history was `steps_before` long (ink moved with the pins) folded
    /// in. Recording it alone is no edit of the slide: nothing is saved
    /// for it.
    pub fn record_pins(&mut self, change: pins::PinChange, steps_before: usize) {
        if change.is_empty() {
            return;
        }
        let Some(c) = self.canvases.get_mut(self.active).and_then(Option::as_mut) else { return };
        let inner = if c.undo_log.len() > steps_before { c.undo_log.pop().map(Box::new) } else { None };
        c.undo_log.push(canvas::UndoEntry::Pins(inner, Box::new(change)));
        c.redo_log.clear();
    }

    /// How long the active slide's undo history is: for `record_pins`.
    pub fn undo_steps(&self) -> usize {
        self.canvases.get(self.active).and_then(Option::as_ref).map_or(0, |c| c.undo_log.len())
    }

    /// Move to the previous canvas. Wraps to the last when at the first
    /// (going-backwards is symmetrical: the user explicitly asked to leave
    /// the first sheet, so wrap them to the most recent one).
    pub fn prev(&mut self) {
        if self.on_board() {
            return;
        }
        if self.active == 0 {
            self.active = self.canvases.len() - 1;
        } else {
            self.active -= 1;
        }
        self.open(self.active);
    }

    /// Delete the active canvas.
    /// * If only one canvas exists we *clear* it instead of deleting (keep
    ///   the user always on at least one sheet).
    /// * Otherwise we remove it and shift the active index back by one
    ///   (or stay at 0 if we just removed canvas 0).
    ///
    /// Either way the slide is kept in memory until the app closes, so
    /// `restore_deleted` can put it back.
    pub fn delete_active(&mut self) {
        if self.on_board() {
            log::warn!("delete slide ignored on the pins board");
            return;
        }
        // Every later slide gets rewritten one file slot down, so each
        // must be in memory first — a slide still being read has nothing
        // to rewrite, and its file would be pruned or overwritten. This
        // also settles which slots end up protected.
        self.finish_loading();
        // Deleting shifts every later slide down a file slot. With a
        // protected slot in play that shift would point the "never write
        // this index" guard at the wrong file, so refuse instead.
        if !self.protected.is_empty() {
            log::warn!("delete canvas ignored: an unreadable slide file is being kept in place");
            return;
        }
        // Its videos and GIFs become candidates for deletion; the next
        // save decides which are really unused.
        if let Some(c) = &self.canvases[self.active] {
            c.media_files(&mut self.media_to_check);
        }
        self.media_cleanup_due = true;
        if self.canvases.len() == 1 {
            let old = self.canvases[0].replace(Canvas::default());
            let name = std::mem::take(&mut self.names[0]);
            let locked = std::mem::replace(&mut self.locks[0], false);
            self.active = 0;
            if let Some(canvas) = old {
                self.keep_deleted(0, canvas, name, locked, true);
            }
            return;
        }
        let i = self.active;
        let gone = self.canvases.remove(i);
        let name = self.names.remove(i);
        let locked = self.locks.remove(i);
        // A second window deleted its slide: the main window's, if later,
        // moved down one; the gone slide's view needs no putting back.
        if let Some(v) = self.view_swap.as_mut() {
            if v.main > i {
                v.main -= 1;
            }
            v.slide = usize::MAX;
        }
        // Every later slide moved down one place in the history too.
        self.recent_walk = None;
        self.recent.retain(|&j| j != i);
        for j in &mut self.recent {
            if *j > i { *j -= 1; }
        }
        if self.active >= self.canvases.len() {
            self.active = self.canvases.len() - 1;
        }
        // Pins are found by slide index, and every later slide just moved.
        self.pins.forget_scans();
        // Removing a canvas shifts every later one down a file slot, so
        // their existing files now hold the wrong content and are
        // rewritten. The ones before it keep their slot and their file:
        // deleting the last slide rewrites nothing.
        for c in self.canvases[i..].iter_mut().flatten() {
            c.dirty = true;
        }
        // The files past the new count go at the next save, after the
        // rewrites (`save_all`).
        self.prune_orphans = true;
        if let Some(canvas) = gone {
            self.keep_deleted(i, canvas, name, locked, false);
        }
    }

    /// Keep a slide just deleted from place `index` for `restore_deleted`.
    fn keep_deleted(&mut self, index: usize, canvas: Canvas, name: String, locked: bool, emptied: bool) {
        let after = self.canvases.get(self.active).and_then(Option::as_ref).map(|c| (self.active, c.edit_stamp()));
        self.deleted.push(DeletedSlide { index, canvas, name, locked, emptied, after });
    }

    /// How many deleted slides `restore_deleted` can still bring back.
    pub fn deleted_count(&self) -> usize {
        self.deleted.len()
    }

    /// The undo key should bring back the slide deleted last: it was the
    /// last thing done — the slide shown since is the one shown right
    /// after the delete, with no edit made to it. Not in a second
    /// window's frame (`restore_deleted` refuses there).
    pub fn undo_restores_slide(&self) -> bool {
        let Some(d) = self.deleted.last() else { return false };
        let Some((at, stamp)) = &d.after else { return false };
        self.view_swap.is_none()
            && *at == self.active
            && self.canvases.get(self.active).and_then(Option::as_ref).is_some_and(|c| c.edit_stamp() == *stamp)
    }

    /// Put back the slide deleted last, at the place it had (or last, if
    /// there are fewer slides now), and go to it. Its name, lock, view,
    /// undo history and pins come back with it. Returns its new index,
    /// or why it can't come back yet.
    pub fn restore_deleted(&mut self) -> Result<usize, &'static str> {
        if self.deleted.is_empty() {
            return Err("No deleted slide to bring back");
        }
        if self.on_board() || self.view_swap.is_some() {
            return Err("Bring the slide back from the main window");
        }
        if self.loading.is_some() {
            return Err("The slides are still opening — try again in a moment");
        }
        if !self.protected.is_empty() {
            return Err("A slide that could not be read is kept in place, so slides can't be added back");
        }
        if self.pending_move.is_some() || self.move_stuck {
            return Err("A slide move is still being written — try again in a moment");
        }
        let d = self.deleted.pop().expect("checked above");
        let mut canvas = d.canvas;
        canvas.dirty = true;
        // The only slide was emptied in place: while it is still empty it
        // takes the slide back, rather than staying as a blank one.
        let blank = self.canvases.len() == 1
            && self.canvases[0].as_ref().is_some_and(|c| c.layers.iter().all(|l| l.strokes.is_empty() && l.shapes.is_empty() && l.image.is_none()));
        if d.emptied && blank {
            self.canvases[0] = Some(canvas);
            self.names[0] = d.name;
            self.locks[0] = d.locked;
            self.active = 0;
            self.pins.forget_scans();
            return Ok(0);
        }
        let i = d.index.min(self.canvases.len());
        self.canvases.insert(i, Some(canvas));
        self.names.insert(i, d.name);
        self.locks.insert(i, d.locked);
        // Every later slide moved up one place.
        self.recent_walk = None;
        for j in &mut self.recent {
            if *j >= i { *j += 1; }
        }
        self.active = i;
        self.pins.forget_scans();
        // Each later slide's file now holds the slide before it: rewrite
        // them all one slot up, the last into a new file.
        for c in self.canvases[i..].iter_mut().flatten() {
            c.dirty = true;
        }
        Ok(i)
    }

    /// Files a PureRef resync stored that it may not have used: the next
    /// save deletes those that no slide, undo step or clipboard uses. Only
    /// files the resync itself just created are passed, never older ones.
    pub fn check_media(&mut self, files: impl IntoIterator<Item = String>) {
        let before = self.media_to_check.len();
        self.media_to_check.extend(files);
        if self.media_to_check.len() > before {
            self.media_cleanup_due = true;
        }
    }

    /// Save every dirty canvas to disk on a background thread. Skipped
    /// canvases stay dirty for the next tick; written canvases clear
    /// their flag.
    ///
    /// Why background: even one PNG-bearing canvas serialises to
    /// multi-MB of RON. Doing that on the UI thread every debounce
    /// stalled the overlay for ~1 s every 1.5 s. The save thread takes
    /// a `Vec<(index, cloned_canvas)>` and writes them at its own
    /// pace.
    ///
    /// After an explicit canvas delete, also removes the now-stale files
    /// past `canvases.len()` so the deleted slot doesn't linger, then the
    /// deleted slide's videos and GIFs that nothing else uses.
    ///
    /// `media_in_use` holds media files referenced outside the slides
    /// (the in-app clipboard); `None` means an import is still running,
    /// whose file name is not known yet, so no media is deleted now —
    /// what is left waits for `save_all_blocking` at exit.
    pub fn save_all(&mut self, media_in_use: Option<&HashSet<String>>) {
        // One save at a time. The slides stay dirty, so the next tick
        // after this one finishes writes their newest state.
        if self.saving.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        // Files first follow a reorder, so what is written next lands
        // in the right place.
        if !self.apply_pending_move() {
            return;
        }
        if let Some(views) = self.take_changed_views() {
            std::thread::spawn(move || {
                if let Err(e) = crate::persistence::save_views(&views) {
                    log::warn!("failed to save slide views: {e}");
                }
            });
        }
        if let Some(pins) = self.pins.take_changed(self.loading.is_none()) {
            std::thread::spawn(move || {
                if let Err(e) = crate::persistence::save_pins(&pins) {
                    log::warn!("failed to save pins: {e}");
                }
            });
        }
        if let Some(names) = self.take_changed_names() {
            std::thread::spawn(move || {
                if let Err(e) = crate::persistence::save_names(&names) {
                    log::warn!("failed to save slide names: {e}");
                }
            });
        }
        if self.board.dirty && self.view_swap.is_none() {
            self.board.dirty = false;
            let board = self.board.clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::persistence::save_board(&board) {
                    log::warn!("failed to save the pins board: {e}");
                }
            });
        }
        if let Some(locks) = self.take_changed_locks() {
            std::thread::spawn(move || {
                if let Err(e) = crate::persistence::save_locks(&locks) {
                    log::warn!("failed to save slide locks: {e}");
                }
            });
        }
        // Collect dirty canvases as (index, clone). We need to clone
        // because the worker thread owns them while serialising — the
        // UI thread keeps drawing meanwhile. A clone of a PNG-bearing
        // canvas is cheap relative to RON serialisation because it is
        // just an `Arc`-less deep copy of bytes; serialisation
        // formats those bytes into ASCII which is 5-10× larger.
        // A slide still being read is `None` here and never written.
        let copy_started = std::time::Instant::now();
        let mut dirty: Vec<(usize, Canvas)> = Vec::new();
        for (i, slot) in self.canvases.iter_mut().enumerate() {
            let Some(c) = slot else { continue };
            if c.dirty && !self.protected.contains(&i) {
                dirty.push((i, c.clone()));
                c.dirty = false;
            }
        }
        let count = self.canvases.len();
        if dirty.is_empty() && !self.prune_orphans {
            // Nothing changed — skip the worker entirely. Most ticks
            // hit this path; the heavy work only fires after a real
            // edit. (Deleting the last slide leaves nothing to rewrite,
            // only files to remove.)
            return;
        }
        let prune = std::mem::take(&mut self.prune_orphans);
        // A picture being stored may have its file in place with no slide
        // naming it yet.
        let media = match media_in_use {
            Some(keep) if !self.pictures.busy() && std::mem::take(&mut self.media_cleanup_due) => self.unused_media(keep),
            _ => Vec::new(),
        };
        self.deleting_media = !media.is_empty();
        crate::perf::line(format!("autosave: copied {} slide(s) on the UI thread in {:.1} ms", dirty.len(), crate::perf::ms(copy_started.elapsed())));
        self.saving.store(true, std::sync::atomic::Ordering::Release);
        let done = SaveDone(std::sync::Arc::clone(&self.saving));
        std::thread::spawn(move || {
            // Cleared however the thread ends, panic included.
            let _done = done;
            for (i, c) in dirty {
                let t = std::time::Instant::now();
                if let Err(e) = crate::persistence::save_canvas(i, &c) {
                    log::warn!("failed to save canvas {i}: {e}");
                }
                if crate::perf::enabled() {
                    let size = crate::persistence::paths::canvases_dir()
                        .ok()
                        .and_then(|d| std::fs::metadata(d.join(format!("canvas_{i}.ron"))).ok())
                        .map_or(0, |m| m.len());
                    crate::perf::line(format!("autosave: slide {} written in {:.1} ms, {:.1} MB", i + 1, crate::perf::ms(t.elapsed()), size as f64 / 1e6));
                }
            }
            if prune {
                remove_stale_canvas_files(count);
            }
            delete_media_files(&media);
        });
    }

    /// Take out of `media_to_check` the files nothing uses — no slide, no
    /// undo history, nothing in `keep` — and return them for deletion.
    /// Files a slide uses are dropped from the list (they are not
    /// orphans); files only `keep` uses stay for a later check.
    fn unused_media(&mut self, keep: &HashSet<String>) -> Vec<String> {
        // A slide still being read may use any of them; check later.
        // (Deleting a slide reads them all first, so this is a guard.)
        if self.canvases.iter().any(Option::is_none) {
            return Vec::new();
        }
        let mut used = HashSet::new();
        for c in self.canvases.iter().flatten() {
            c.media_files(&mut used);
        }
        // The pins board's pictures and videos are in use too.
        self.board.media_files(&mut used);
        self.media_to_check.retain(|f| !used.contains(f));
        // A deleted slide that can still come back holds its files like
        // `keep` does: they stay listed, for the check at exit.
        let mut held = HashSet::new();
        for d in &self.deleted {
            d.canvas.media_files(&mut held);
        }
        let unused: Vec<String> = self.media_to_check.iter().filter(|f| !keep.contains(*f) && !held.contains(*f)).cloned().collect();
        for f in &unused {
            self.media_to_check.remove(f);
        }
        unused
    }

    /// Synchronous variant used at app shutdown — blocks until every
    /// dirty canvas hits disk so a forced kill after `on_exit` can't
    /// drop edits.
    pub fn save_all_blocking(&mut self) {
        // A background save may still be writing; writing the same slide
        // alongside it could corrupt the file. Wait it out.
        while self.saving.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // Should the renames fail, their record finishes them at the next
        // start; the slides below are written all the same, and a file
        // written meanwhile wins over the older copy it parked.
        self.apply_pending_move();
        if let Some(views) = self.take_changed_views() {
            if let Err(e) = crate::persistence::save_views(&views) {
                log::warn!("failed to save slide views: {e}");
            }
        }
        self.refresh_pins();
        if let Some(pins) = self.pins.take_changed(self.loading.is_none()) {
            if let Err(e) = crate::persistence::save_pins(&pins) {
                log::warn!("failed to save pins: {e}");
            }
        }
        if let Some(names) = self.take_changed_names() {
            if let Err(e) = crate::persistence::save_names(&names) {
                log::warn!("failed to save slide names: {e}");
            }
        }
        if self.board.dirty && self.view_swap.is_none() {
            match crate::persistence::save_board(&self.board) {
                Ok(()) => self.board.dirty = false,
                Err(e) => log::warn!("failed to save the pins board: {e}"),
            }
        }
        if let Some(locks) = self.take_changed_locks() {
            if let Err(e) = crate::persistence::save_locks(&locks) {
                log::warn!("failed to save slide locks: {e}");
            }
        }
        for (i, slot) in self.canvases.iter_mut().enumerate() {
            let Some(c) = slot else { continue };
            if !c.dirty || self.protected.contains(&i) { continue; }
            if let Err(e) = crate::persistence::save_canvas(i, c) {
                log::warn!("failed to save canvas {i}: {e}");
            } else {
                c.dirty = false;
            }
        }
        if std::mem::take(&mut self.prune_orphans) {
            remove_stale_canvas_files(self.canvases.len());
        }
        // The clipboard, any unfinished import, the undo history and the
        // deleted slides kept for undo end with the app, so only what the
        // slides' files name still counts.
        self.deleted.clear();
        if let Some(why) = self.sweep_blocker() {
            log::info!("media folder not swept at exit: {why}");
        }
        if self.may_sweep_media() {
            // Every file no slide uses goes: deleted pictures and layers,
            // pictures a pad drew over, deleted slides' media alike.
            self.media_to_check.clear();
            self.media_cleanup_due = false;
            if let Ok(dir) = crate::persistence::paths::media_dir() {
                let (n, bytes) = sweep_media_in(&dir, &self.saved_media(), SWEEP_GRACE);
                if n > 0 {
                    log::info!("removed {n} media files no slide uses ({:.1} MB)", bytes as f64 / 1e6);
                }
            }
        } else if !self.media_to_check.is_empty() {
            // Not every slide is known as written: only the media deleted
            // slides used, as during the run.
            self.media_cleanup_due = false;
            let unused = self.unused_media(&HashSet::new());
            delete_media_files(&unused);
        }
    }

    /// The media folder may lose every file no slide names (at exit, after
    /// `save_all_blocking` wrote them): every slide is read, none of them
    /// failed to read or is kept from being written, every one is on disk
    /// as it is in memory, and no picture is on its way into the folder.
    fn may_sweep_media(&self) -> bool {
        self.sweep_blocker().is_none()
    }

    /// Why `may_sweep_media` says no, if it does.
    fn sweep_blocker(&self) -> Option<&'static str> {
        if self.loading.is_some() || self.canvases.iter().any(Option::is_none) {
            Some("slides still being read")
        } else if self.canvases.iter().flatten().any(|c| c.dirty) {
            Some("a slide could not be written")
        } else if !self.protected.is_empty() || self.unreadable {
            Some("a slide could not be read this run")
        } else if self.board.dirty {
            Some("the pins board could not be written")
        } else if self.view_swap.is_some() {
            Some("a second window's frame is running")
        } else if self.pictures.busy() {
            Some("pictures are still being stored")
        } else {
            None
        }
    }

    /// Every media file the slides' files and the pins board name.
    fn saved_media(&self) -> HashSet<String> {
        let mut used = HashSet::new();
        for c in self.canvases.iter().flatten() {
            c.saved_media_files(&mut used);
        }
        self.board.saved_media_files(&mut used);
        used
    }
}

/// A file stored this recently is left for the next sweep: an import or a
/// picture being stored as the app closes may not be in a slide yet.
const SWEEP_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// Delete from `dir` the app's media files that `used` does not name and
/// that were not written in the last `grace`. Returns how many went and
/// their bytes. A file that cannot be deleted (open elsewhere) is logged
/// and left for next time. A file under its hidden name
/// (`persistence::media_files`) counts as the name the slides know it by;
/// nothing but the app's own media files is ever swept.
fn sweep_media_in(dir: &std::path::Path, used: &HashSet<String>, grace: std::time::Duration) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    let now = std::time::SystemTime::now();
    let (mut n, mut bytes) = (0, 0);
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(known) = crate::persistence::media_files::known_as(&name) else { continue };
        if used.contains(&known) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let recent = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_none_or(|age| age < grace);
        if !meta.is_file() || recent {
            continue;
        }
        match std::fs::remove_file(e.path()) {
            Ok(()) => {
                n += 1;
                bytes += meta.len();
            }
            Err(err) => log::warn!("could not delete unused media {}: {err}", e.path().display()),
        }
    }
    (n, bytes)
}

/// Clears `CanvasManager::saving` when the save thread ends.
struct SaveDone(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for SaveDone {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Where the slide at `i` ends up when the slide at `from` moves to `to`.
pub fn moved_index(from: usize, to: usize, i: usize) -> usize {
    if i == from {
        to
    } else if from < to && (from + 1..=to).contains(&i) {
        i - 1
    } else if to < from && (to..from).contains(&i) {
        i + 1
    } else {
        i
    }
}

fn view_of(c: &Canvas) -> SlideView {
    SlideView { pan: c.pan, zoom: c.zoom }
}

/// Give a slide a view from `views.ron`, unless it is not a usable one
/// (a damaged or hand-edited file); the view stored in the slide's own
/// file then stays.
fn apply_view(c: &mut Canvas, v: &SlideView) {
    use crate::interaction::zoom_pan::{MAX_ZOOM, MIN_ZOOM};
    if v.pan.iter().all(|p| p.is_finite()) && (MIN_ZOOM..=MAX_ZOOM).contains(&v.zoom) {
        c.pan = v.pan;
        c.zoom = v.zoom;
    }
}

#[cfg(test)]
fn apply_views(canvases: &mut [Canvas], views: &[SlideView]) {
    for (c, v) in canvases.iter_mut().zip(views) {
        apply_view(c, v);
    }
}

/// Delete these files from the media folder. Only the app's own copies
/// live there — the file the user originally dropped or picked is never
/// touched. A failure (say, the file is still open somewhere) is logged
/// and the file left in place.
fn delete_media_files(names: &[String]) {
    if names.is_empty() { return; }
    let Ok(dir) = crate::persistence::paths::media_dir() else { return };
    delete_media_files_in(&dir, names);
}

fn delete_media_files_in(dir: &std::path::Path, names: &[String]) {
    for name in names {
        // Names come from slide files; refuse anything that is not a
        // plain file name, so a damaged slide cannot point outside.
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            log::warn!("not deleting media {name:?}: not a plain file name");
            continue;
        }
        // Under its usual name or its hidden one (`media_files`).
        for path in crate::persistence::media_files::paths(dir, name) {
            match std::fs::remove_file(&path) {
                Ok(()) => log::info!("deleted unused media {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("could not delete unused media {}: {e}", path.display()),
            }
        }
    }
}

/// Remove `canvas_N.ron` files at and past `count`. Only ever called
/// right after the user deleted a canvas, when those slots are known to
/// hold content that has just been rewritten one index lower.
fn remove_stale_canvas_files(count: usize) {
    crate::persistence::remove_canvas_files_from(count);
}

#[cfg(test)]
mod media_cleanup_tests {
    use super::*;
    use crate::canvas::canvas::UndoEntry;
    use crate::canvas::shape::{fresh_media_id, MediaKind, MediaRef, RasterKind, Shape};
    use std::sync::Arc;

    fn video(file: &str) -> Shape {
        Shape::Raster {
            pos: [0.0, 0.0], size: [10.0, 10.0], png: Arc::new(vec![1]), px_size: [1, 1],
            color: [0; 4], rotation: 0.0, kind: RasterKind::Image,
            media: Some(Box::new(MediaRef {
                file: file.into(), kind: MediaKind::Video, source_name: String::new(), meta: None, id: fresh_media_id(),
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

    fn manager(canvases: Vec<Canvas>) -> CanvasManager {
        CanvasManager::for_tests(canvases)
    }

    fn names(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_pins_boards_media_counts_as_used() {
        let mut m = CanvasManager::for_tests(vec![Canvas::default()]);
        m.enter_board([0.0; 2], 1.0, false);
        m.edit_active(|c| c.layers[0].shapes.push(video("board.mp4")));
        m.leave_view();
        m.media_to_check.extend(names(&["board.mp4", "gone.mp4"]));
        assert_eq!(m.unused_media(&HashSet::new()), vec!["gone.mp4".to_string()]);
    }

    #[test]
    fn media_files_include_the_undo_history() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(video("a.mp4"));
        c.undo_log.push(UndoEntry::ObjectsRemoved(0, Vec::new(), vec![(0, video("b.mp4"))]));
        c.redo_log.push(UndoEntry::ShapeErased(0, 0, video("c.gif")));
        let mut out = HashSet::new();
        c.media_files(&mut out);
        assert_eq!(out, names(&["a.mp4", "b.mp4", "c.gif"]));
    }

    #[test]
    fn deleting_a_slide_frees_only_media_nothing_else_uses() {
        let mut gone = Canvas::default();
        gone.layers[0].shapes.extend([video("only-here.mp4"), video("shared.mp4"), video("copied.gif")]);
        gone.undo_log.push(UndoEntry::ShapeErased(0, 0, video("in-undo.mp4")));
        let mut other = Canvas::default();
        other.layers[0].shapes.push(video("shared.mp4"));
        let mut m = manager(vec![gone, other]);

        m.delete_active();
        assert!(m.media_cleanup_due);
        // While undo can still bring the slide back, none of its files go.
        assert!(m.unused_media(&names(&["copied.gif"])).is_empty());
        // Closing the app lets go of it (`save_all_blocking`).
        m.deleted.clear();
        let mut unused = m.unused_media(&names(&["copied.gif"]));
        unused.sort();
        assert_eq!(unused, vec!["in-undo.mp4".to_string(), "only-here.mp4".to_string()]);
        // Still on the clipboard: checked again later. In use on another
        // slide: no longer a candidate.
        assert_eq!(m.media_to_check, names(&["copied.gif"]));
        // At exit the clipboard is gone.
        assert_eq!(m.unused_media(&HashSet::new()), vec!["copied.gif".to_string()]);
    }

    #[test]
    fn clearing_the_last_slide_frees_its_media_too() {
        let mut only = Canvas::default();
        only.layers[0].shapes.push(video("v.mp4"));
        let mut m = manager(vec![only]);
        m.delete_active();
        assert!(m.unused_media(&HashSet::new()).is_empty(), "kept while it can come back");
        m.deleted.clear();
        assert_eq!(m.unused_media(&HashSet::new()), vec!["v.mp4".to_string()]);
    }

    #[test]
    fn the_exit_sweep_takes_only_the_apps_files_no_slide_uses() {
        let dir = std::env::temp_dir().join(format!("osn-media-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = [
            "0123456789abcdef.png", // used: stays
            "fedcba9876543210.jpg", // unused: goes
            "aaaaaaaaaaaaaaaa.mp4", // unused: goes
            "ABCDEFABCDEFABCD.png", // not a name the app writes: stays
            "notes.txt",            // likewise
            ".store-12-3.tmp",      // likewise (startup clears these)
        ];
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let used = names(&["0123456789abcdef.png"]);
        // Just written: left for the next sweep.
        assert_eq!(sweep_media_in(&dir, &used, std::time::Duration::from_secs(3600)), (0, 0));
        assert_eq!(sweep_media_in(&dir, &used, std::time::Duration::ZERO), (2, 2));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, vec![".store-12-3.tmp", "0123456789abcdef.png", "ABCDEFABCDEFABCD.png", "notes.txt"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_exit_sweep_knows_hidden_names() {
        use crate::persistence::media_files::hidden_name;
        let dir = std::env::temp_dir().join(format!("osn-media-sweep-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hidden = |n: &str| hidden_name(n).unwrap();
        let files = [
            hidden("0123456789abcdef.png"), // used, hidden: stays
            "1111111111111111.gif".to_string(), // used, usual name: stays
            hidden("fedcba9876543210.jpg"), // unused, hidden: goes
            hidden("aaaaaaaaaaaaaaaa.mp4"), // unused, hidden: goes
            "0123456789abcdef".to_string(), // not a name the app writes: stays
            "desktop".to_string(),          // likewise
        ];
        for f in &files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let used = names(&["0123456789abcdef.png", "1111111111111111.gif"]);
        assert_eq!(sweep_media_in(&dir, &used, std::time::Duration::from_secs(3600)), (0, 0));
        assert_eq!(sweep_media_in(&dir, &used, std::time::Duration::ZERO), (2, 2));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut want = vec![hidden("0123456789abcdef.png"), "1111111111111111.gif".into(), "0123456789abcdef".into(), "desktop".into()];
        want.sort();
        assert_eq!(left, want);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deleting_unused_media_takes_it_by_either_name() {
        use crate::persistence::media_files::hidden_name;
        let dir = std::env::temp_dir().join(format!("osn-media-delete-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let both = "0123456789abcdef.png";
        let kept = "1111111111111111.gif";
        for f in [both.to_string(), hidden_name(both).unwrap(), hidden_name("2222222222222222.mp4").unwrap(), hidden_name(kept).unwrap()] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        delete_media_files_in(&dir, &[both.into(), "2222222222222222.mp4".into(), "3333333333333333.png".into()]);
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, vec![hidden_name(kept).unwrap()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_what_the_slides_files_name_counts_at_exit() {
        let mut c = Canvas::default();
        c.layers[0].shapes.push(video("on-slide.mp4"));
        c.undo_log.push(UndoEntry::ObjectsRemoved(0, Vec::new(), vec![(0, video("deleted.mp4"))]));
        let m = manager(vec![c]);
        assert_eq!(m.saved_media(), names(&["on-slide.mp4"]), "the undo history ends with the app");
    }

    #[test]
    fn no_sweep_unless_every_slide_is_read_and_written() {
        let mut m = manager(vec![Canvas::default(), Canvas::default()]);
        for c in m.canvases.iter_mut().flatten() {
            c.dirty = false;
        }
        assert!(m.may_sweep_media());
        m.canvases[1].as_mut().unwrap().dirty = true;
        assert!(!m.may_sweep_media(), "a slide not written as it is");
        m.canvases[1].as_mut().unwrap().dirty = false;
        m.unreadable = true;
        assert!(!m.may_sweep_media(), "a slide that failed to read: its pictures are unknown");
        m.unreadable = false;
        m.canvases[1] = None;
        assert!(!m.may_sweep_media(), "a slide still being read");
    }

    #[test]
    fn a_deleted_layers_media_stays_in_use_while_undo_can_bring_it_back() {
        let mut c = Canvas::default();
        c.add_layer();
        c.layers[0].shapes.push(video("layer.mp4"));
        c.delete_layer(0);
        let mut m = manager(vec![c]);
        m.media_to_check.insert("layer.mp4".into());
        assert!(m.unused_media(&HashSet::new()).is_empty());
    }

    fn files_of(m: &CanvasManager, i: usize) -> HashSet<String> {
        let mut out = HashSet::new();
        m.slide(i).unwrap().media_files(&mut out);
        out
    }

    #[test]
    fn a_deleted_slide_comes_back_in_its_place_with_its_name_and_media() {
        let with = |f: &str| {
            let mut c = Canvas::default();
            c.layers[0].shapes.push(video(f));
            c
        };
        let mut m = manager(vec![with("a.mp4"), with("b.mp4"), with("c.mp4")]);
        m.rename(1, "Random Inspo 9");
        m.go_to(1);
        m.delete_active();
        assert_eq!(m.count(), 2);
        assert!(m.undo_restores_slide(), "nothing done since: undo brings it back");
        for c in m.canvases.iter_mut().flatten() {
            c.dirty = false;
        }

        assert_eq!(m.restore_deleted(), Ok(1));
        assert_eq!((m.count(), m.active_index()), (3, 1));
        assert_eq!(m.name(1), "Random Inspo 9");
        assert_eq!([files_of(&m, 0), files_of(&m, 1), files_of(&m, 2)], [names(&["a.mp4"]), names(&["b.mp4"]), names(&["c.mp4"])]);
        // From its slot on every file is rewritten, one slot up.
        let dirty: Vec<bool> = (0..3).map(|i| m.slide(i).unwrap().dirty).collect();
        assert_eq!(dirty, vec![false, true, true]);
        // Its video is in use again: no longer a candidate for deletion.
        assert!(m.unused_media(&HashSet::new()).is_empty());
        assert!(m.media_to_check.is_empty());
        assert!(m.restore_deleted().is_err(), "nothing left to bring back");
        assert!(!m.undo_restores_slide());
    }

    #[test]
    fn undo_brings_a_slide_back_only_until_the_next_edit() {
        let mut m = manager(vec![Canvas::default(), Canvas::default()]);
        m.delete_active();
        assert!(m.undo_restores_slide());
        m.edit_active(|c| c.add_layer());
        assert!(!m.undo_restores_slide(), "undo is the new edit's now");
        // Bringing it back on purpose still works.
        assert_eq!(m.restore_deleted(), Ok(0));
        assert_eq!(m.count(), 2);
    }

    /// A pad open while its slide is moved or deleted still finds it.
    #[test]
    fn a_slide_is_found_by_its_id_wherever_it_went() {
        let three = || manager(vec![Canvas::default(), Canvas::default(), Canvas::default()]);
        let mut m = three();
        let id = m.slide(1).unwrap().id;
        m.move_slide(1, 2).unwrap();
        assert!(m.slide(2).is_some_and(|c| c.id == id) && m.slide_by_id(id).is_some());
        // Deleted, it can still be written into, and comes back with that.
        let mut m = three();
        let id = m.slide(1).unwrap().id;
        let is_at = |m: &CanvasManager, i: usize| m.slide(i).is_some_and(|c| c.id == id);
        m.go_to(1);
        m.delete_active();
        assert!((0..m.count()).all(|i| !is_at(&m, i)));
        m.edit_slide_by_id(id, |c| c.layers[0].shapes.push(video("v.mp4"))).unwrap();
        assert_eq!(m.restore_deleted(), Ok(1));
        assert!(is_at(&m, 1));
        assert_eq!(files_of(&m, 1), names(&["v.mp4"]));
        // The pins board is one too.
        let board = m.board().id;
        assert!(m.slide_by_id(board).is_some());
    }

    #[test]
    fn the_only_slide_emptied_comes_back_in_place() {
        let mut only = Canvas::default();
        only.layers[0].shapes.push(video("v.mp4"));
        let mut m = manager(vec![only]);
        m.rename(0, "Only");
        m.delete_active();
        assert_eq!((m.count(), m.name(0)), (1, ""));
        assert_eq!(m.restore_deleted(), Ok(0));
        assert_eq!(m.count(), 1, "the emptied slide takes it back, no blank one left over");
        assert_eq!(m.name(0), "Only");
        assert_eq!(files_of(&m, 0), names(&["v.mp4"]));
    }

    /// The sweep at exit deletes what no slide names, so a stored poster
    /// has to be named as well as its video.
    #[test]
    fn the_exit_sweep_keeps_a_video_and_its_stored_poster() {
        use crate::canvas::shape::PictureRef;
        let dir = std::env::temp_dir().join(format!("osn-sweep-poster-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = video("00000000000000aa.mp4");
        if let Shape::Raster { picture, .. } = &mut s {
            *picture = Some(Box::new(PictureRef { file: "00000000000000bb.png".into(), size: [480, 270], crop: None, mirror: false }));
        }
        let mut c = Canvas::default();
        c.layers[0].shapes.push(s);
        let m = manager(vec![c]);
        // The poster under its hidden name, as "Hide media files" has it.
        let poster = crate::persistence::media_files::hidden_name("00000000000000bb.png").unwrap();
        for n in ["00000000000000aa.mp4", &poster, "00000000000000cc.png"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let gone = sweep_media_in(&dir, &m.saved_media(), std::time::Duration::ZERO);
        let left: Vec<bool> = ["00000000000000aa.mp4", &poster, "00000000000000cc.png"].iter().map(|n| dir.join(n).exists()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((gone.0, left), (1, vec![true, true, false]));
    }

    #[test]
    fn deletion_stays_inside_the_media_folder() {
        let root = std::env::temp_dir().join(format!("osn-media-gc-{}", std::process::id()));
        let media = root.join("media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("x.mp4"), b"x").unwrap();
        std::fs::write(root.join("outside.txt"), b"keep").unwrap();
        delete_media_files_in(&media, &["x.mp4".into(), "../outside.txt".into(), "missing.gif".into()]);
        assert!(!media.join("x.mp4").exists());
        assert!(root.join("outside.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;

    fn clean() -> Canvas {
        Canvas { dirty: false, ..Canvas::default() }
    }

    #[test]
    fn scaling_the_views_keeps_each_slide_where_it_is_on_screen() {
        let mut a = clean();
        a.pan = [10.0, -20.0];
        a.zoom = 2.0;
        let mut m = CanvasManager::for_tests(vec![a, clean()]);
        // The UI goes from 100 % to 125 %: a point is 1.25 × the pixels,
        // so every view shrinks by 1 / 1.25 to stay put.
        m.scale_views(1.0 / 1.25);
        let (pan, zoom) = m.active_view_mut();
        assert!((pan[0] - 8.0).abs() < 1e-4 && (pan[1] + 16.0).abs() < 1e-4, "{pan:?}");
        assert!((*zoom - 1.6).abs() < 1e-4, "{zoom}");
        m.go_to(1);
        let (_, zoom) = m.active_view_mut();
        assert!((*zoom - 0.8).abs() < 1e-4, "{zoom}");
        assert!(!m.active().dirty, "a view change is not an edit");
    }

    #[test]
    fn moving_the_view_saves_the_views_but_not_the_slide() {
        let mut m = CanvasManager::for_tests(vec![clean(), clean()]);
        assert_eq!(m.take_changed_views(), None);
        let (pan, zoom) = m.active_view_mut();
        pan[0] += 10.0;
        *zoom = 2.0;
        assert!(!m.active().dirty, "a view change is not an edit");
        let fresh = SlideView { pan: [0.0, 0.0], zoom: 1.0 };
        assert_eq!(m.take_changed_views(), Some(vec![SlideView { pan: [10.0, 0.0], zoom: 2.0 }, fresh]));
        assert_eq!(m.take_changed_views(), None, "written once, then quiet until the next change");
        // A real edit still flags the slide.
        m.active_mut();
        assert!(m.active().dirty);
    }

    #[test]
    fn a_save_waits_for_the_one_in_flight() {
        let mut m = CanvasManager::for_tests(vec![clean()]);
        m.active_mut();
        m.saving.store(true, std::sync::atomic::Ordering::Release);
        // Returns before touching the disk or the dirty flags.
        m.save_all(None);
        assert!(m.active().dirty, "kept for the save after this one");
        // The flag clears however the save thread ends.
        drop(SaveDone(std::sync::Arc::clone(&m.saving)));
        assert!(!m.saving.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn only_gestures_that_edit_flag_the_slide() {
        use crate::canvas::stroke::PenSample;
        use crate::tools::{ActiveTool, ToolKind};
        let mut m = CanvasManager::for_tests(vec![clean()]);
        let mut tool = ActiveTool::from_config(&crate::config::AppConfig::default());
        let gesture = |m: &mut CanvasManager, tool: &mut ActiveTool, from: [f32; 2], to: [f32; 2]| {
            m.edit_active(|c| tool.begin(PenSample::from_pos(from), c));
            m.edit_active(|c| tool.update(PenSample::from_pos(to), c));
            m.edit_active(|c| tool.end(PenSample::from_pos(to), c));
        };

        // A laser-pointer stroke leaves nothing on the slide.
        tool.kind = ToolKind::Laser;
        gesture(&mut m, &mut tool, [0.0, 0.0], [100.0, 0.0]);
        assert!(!m.active().dirty, "the laser is not an edit");

        // Ink is.
        tool.kind = ToolKind::Pen;
        gesture(&mut m, &mut tool, [0.0, 0.0], [100.0, 0.0]);
        assert!(m.active().dirty);
        assert_eq!(m.active().layers[0].strokes.len(), 1);
        m.active_mut().dirty = false;

        // Clicking the ink only selects it…
        tool.kind = ToolKind::Select;
        tool.select.sync(true, 0, m.active());
        gesture(&mut m, &mut tool, [50.0, 0.0], [50.0, 0.0]);
        assert!(!tool.select.sel.is_empty());
        assert!(!m.active().dirty, "selecting is not an edit");
        // …dragging it moves it.
        gesture(&mut m, &mut tool, [50.0, 0.0], [80.0, 30.0]);
        assert!(m.active().dirty);
    }

    #[test]
    fn stored_views_apply_unless_unusable() {
        let mut canvases = vec![clean(), clean(), clean()];
        canvases[2].zoom = 3.0;
        let views = [
            SlideView { pan: [5.0, -7.0], zoom: 0.25 },
            SlideView { pan: [f32::NAN, 0.0], zoom: 2.0 },
            SlideView { pan: [1.0, 1.0], zoom: 0.0 },
            SlideView { pan: [9.0, 9.0], zoom: 9.0 }, // no such slide
        ];
        apply_views(&mut canvases, &views);
        assert_eq!((canvases[0].pan, canvases[0].zoom), ([5.0, -7.0], 0.25));
        assert_eq!((canvases[1].pan, canvases[1].zoom), ([0.0, 0.0], 1.0));
        assert_eq!((canvases[2].pan, canvases[2].zoom), ([0.0, 0.0], 3.0));
        assert!(canvases.iter().all(|c| !c.dirty));
    }

    #[test]
    fn cycling_wraps_both_ways_without_growing_the_deck() {
        let mut m = CanvasManager::for_tests(vec![clean(), clean(), clean()]);
        m.prev();
        assert_eq!(m.active_index(), 2);
        m.cycle_next();
        assert_eq!((m.active_index(), m.count()), (0, 3));
        // `next` stops at the last slide: only the new-slide key adds one.
        m.go_to(2);
        assert!(!m.next());
        assert_eq!((m.active_index(), m.count()), (2, 3));
        m.go_to(0);
        assert!(m.next());
        assert_eq!(m.active_index(), 1);
    }

    #[test]
    fn recently_used_walk_flips_with_one_tap_and_goes_deeper_while_held() {
        let mut m = CanvasManager::for_tests((0..6).map(|_| clean()).collect());
        // Before a second slide is visited it steps by number.
        m.walk_recent(true);
        m.end_recent_walk();
        m.note_visit();
        assert_eq!(m.active_index(), 1);
        // Visit 3, then 5 (one frame each).
        for i in [3, 5] {
            m.go_to(i);
            m.note_visit();
        }
        // Tap: back to 3; tap again: back to 5.
        m.walk_recent(true);
        m.end_recent_walk();
        assert_eq!(m.active_index(), 3);
        m.walk_recent(true);
        m.end_recent_walk();
        assert_eq!(m.active_index(), 5);
        // Held: 3, then 1, then 0 — frames in between change nothing.
        m.walk_recent(true);
        m.note_visit();
        m.walk_recent(true);
        assert_eq!(m.active_index(), 1);
        m.walk_recent(true);
        assert_eq!(m.active_index(), 0);
        // Shift steps forward again.
        m.walk_recent(false);
        assert_eq!(m.active_index(), 1);
        m.end_recent_walk();
        assert_eq!(m.recent, [1, 5, 3, 0], "where the walk stopped is now the most recent");

        // Deleting a slide drops it and renumbers the rest.
        m.go_to(3);
        m.note_visit();
        m.delete_active();
        assert_eq!(m.recent, [1, 4, 0]);
    }

    #[test]
    fn locks_follow_their_slides_and_are_not_edits() {
        let mut m = CanvasManager::for_tests(vec![clean(), clean(), clean()]);
        assert_eq!(m.take_changed_locks(), None);
        m.set_locked(1, true);
        assert!(m.is_locked(1) && !m.is_locked(0));
        assert!(m.canvases.iter().flatten().all(|c| !c.dirty), "locking is not an edit");
        assert_eq!(m.take_changed_locks(), Some(vec![false, true, false]));
        assert_eq!(m.take_changed_locks(), None, "written once, then quiet until the next change");
        m.go_to(1);
        assert!(!m.active_editable());
        // It still pans and zooms.
        *m.active_view_mut().1 = 2.0;
        assert_eq!(m.active().zoom, 2.0);
        assert!(!m.active().dirty);

        // New slides come unlocked; a deleted slide takes its lock along.
        m.push_canvas(clean());
        m.go_to(0);
        m.delete_active();
        assert_eq!((m.is_locked(0), m.is_locked(1), m.is_locked(2)), (true, false, false));
        m.push_canvas(clean());
        assert_eq!((m.count(), m.is_locked(3)), (4, false));
    }

    #[test]
    fn a_layer_picked_on_a_locked_slide_is_not_saved() {
        let two_layers = || {
            let mut c = clean();
            c.layers.push(crate::canvas::canvas::Layer::default());
            c
        };
        let mut m = CanvasManager::for_tests(vec![two_layers(), two_layers()]);
        m.set_locked(0, true);
        m.set_active_layer(1);
        assert_eq!(m.active().active_layer, 1);
        assert!(!m.active().dirty, "the locked slide's file is left alone");
        m.look_active(|c| c.active_layer = 0);
        assert!(!m.active().dirty);
        m.go_to(1);
        m.set_active_layer(1);
        assert!(m.active().dirty, "where it takes edits the layer is saved");
    }

    #[test]
    fn names_follow_their_slides() {
        let mut m = CanvasManager::for_tests(vec![clean(), clean(), clean()]);
        assert_eq!(m.take_changed_names(), None);
        m.rename(1, "  Intro  ");
        m.rename(2, "Outro");
        assert_eq!(m.name(1), "Intro", "surrounding spaces dropped");
        assert!(m.canvases.iter().flatten().all(|c| !c.dirty), "naming is not an edit");
        assert_eq!(m.take_changed_names(), Some(vec!["".into(), "Intro".into(), "Outro".into()]));
        assert_eq!(m.take_changed_names(), None, "written once, then quiet until the next change");

        // New slides come unnamed; a deleted slide takes its name along.
        m.push_canvas(clean());
        m.go_to(1);
        m.delete_active();
        assert_eq!((m.name(0), m.name(1), m.name(2)), ("", "Outro", ""));
        m.push_canvas(clean());
        assert_eq!((m.count(), m.name(3)), (4, ""));

        // Deleting the only slide clears it, name included.
        let mut one = CanvasManager::for_tests(vec![clean()]);
        one.rename(0, "Only");
        one.delete_active();
        assert_eq!((one.count(), one.name(0)), (1, ""));
    }

    /// Slides told apart by their pan.
    fn tagged(n: usize) -> CanvasManager {
        let mut m = CanvasManager::for_tests((0..n).map(|i| {
            let mut c = clean();
            c.pan = [i as f32, 0.0];
            c
        }).collect());
        for i in 0..n {
            m.rename(i, &format!("s{i}"));
        }
        m.take_changed_names();
        m
    }

    fn tags(m: &CanvasManager) -> Vec<usize> {
        m.canvases.iter().flatten().map(|c| c.pan[0] as usize).collect()
    }

    #[test]
    fn a_moved_slide_takes_its_name_and_lock_and_the_one_shown_stays_shown() {
        let mut m = tagged(5);
        m.set_locked(1, true);
        m.go_to(3);
        m.note_visit();
        m.go_to(1);
        m.note_visit();
        // Slide 2 (index 1) to the end, then the last to the front.
        m.move_slide(1, 4).unwrap();
        assert_eq!(tags(&m), [0, 2, 3, 4, 1]);
        assert_eq!((m.name(4), m.is_locked(4), m.is_locked(1)), ("s1", true, false));
        assert_eq!(m.active_index(), 4, "still showing the slide it showed");
        assert_eq!(m.recent[..2], [4, 2], "recently used follows the slides");
        assert!(m.canvases.iter().flatten().all(|c| !c.dirty), "moving is not an edit of any slide");
        m.move_slide(4, 0).unwrap();
        assert_eq!(tags(&m), [1, 0, 2, 3, 4]);
        assert_eq!(m.active_index(), 0);
        // The files: one rename list from where they were, not two.
        assert_eq!(m.pending_move, Some(vec![1, 0, 2, 3, 4]));
        // Moving it back leaves nothing to rename.
        m.move_slide(0, 1).unwrap();
        assert_eq!(tags(&m), [0, 1, 2, 3, 4]);
        assert_eq!(m.pending_move, None);
    }

    #[test]
    fn slides_added_after_a_move_fold_into_it_and_a_fresh_delete_holds_moves_back() {
        let mut m = tagged(3);
        m.move_slide(0, 2).unwrap();
        m.push_canvas(clean());
        m.move_slide(3, 0).unwrap();
        // The new slide (no file yet, slot 3) first, then 1 2 0.
        assert_eq!(m.pending_move, Some(vec![3, 1, 2, 0]));
        assert_eq!(moved_index(1, 3, 0), 0);
        assert_eq!(moved_index(1, 3, 1), 3);
        assert_eq!(moved_index(1, 3, 3), 2);
        assert_eq!(moved_index(3, 1, 1), 2);

        let mut m = tagged(3);
        m.go_to(1);
        m.delete_active();
        assert!(m.move_slide(0, 1).is_err(), "the delete is not on disk yet");
        assert_eq!(tags(&m), [0, 2]);
    }

    /// The new-slide key: a blank slide added last, then moved to just
    /// after the active one (`app::slides::new_slide`).
    #[test]
    fn a_new_slide_goes_in_after_the_active_one_by_a_move() {
        let mut m = tagged(4);
        m.set_locked(2, true);
        m.go_to(1);
        assert!(m.moves_blocked().is_none());
        let mut blank = clean();
        blank.pan = [9.0, 0.0];
        let last = m.push_canvas(blank);
        assert_eq!((last, m.active_index()), (4, 4));
        m.move_slide(last, 2).unwrap();
        assert_eq!(tags(&m), [0, 1, 9, 2, 3]);
        assert_eq!(m.active_index(), 2, "the new slide is shown");
        assert_eq!((m.name(2), m.name(3), m.is_locked(2), m.is_locked(3)), ("", "s2", false, true));
        // The files after it are renamed up one; the new one has none yet.
        assert_eq!(m.pending_move, Some(vec![0, 1, 4, 2, 3]));
        assert!(m.canvases.iter().flatten().all(|c| !c.dirty), "no slide rewritten");

        // While slides can't move, it can't go in between either.
        m.go_to(0);
        m.delete_active();
        assert!(m.moves_blocked().is_some());
    }

    #[test]
    fn every_slide_locks_and_unlocks_at_once_but_not_the_pins_board() {
        let mut m = tagged(3);
        m.set_locked(1, true);
        assert!(!m.all_locked());
        m.set_all_locked(true);
        assert!(m.all_locked() && (0..3).all(|i| m.is_locked(i)));
        assert!(m.canvases.iter().flatten().all(|c| !c.dirty), "locking is not an edit");
        m.set_all_locked(false);
        assert!((0..3).all(|i| !m.is_locked(i)));

        // In the pins window's frame the board is the last slot: left out.
        m.enter_board([0.0, 0.0], 1.0, false).unwrap();
        assert_eq!(m.count(), 4);
        m.set_all_locked(true);
        assert!(m.all_locked());
        assert!(!m.is_locked(3), "the board takes no lock");
        m.leave_view();
        assert_eq!(m.count(), 3);
        assert!((0..3).all(|i| m.is_locked(i)));
    }
}

#[cfg(test)]
mod loader_tests {
    use super::*;

    /// One unreadable slide and one missing slide in the middle of the
    /// list must not hide, overwrite or delete anything.
    ///
    /// This is the only test that sets `OSN_DATA_DIR`; keep it that way,
    /// the variable is process-wide.
    #[test]
    fn a_bad_slide_does_not_cost_the_others() {
        let root = std::env::temp_dir().join(format!("osn-loader-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("canvases");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("OSN_DATA_DIR", &root);

        let good = crate::persistence::serialize_canvas(&Canvas::default()).unwrap();
        std::fs::write(dir.join("canvas_0.ron"), &good).unwrap();
        std::fs::write(dir.join("canvas_1.ron"), "this is not a canvas").unwrap();
        // canvas_2.ron deliberately absent.
        std::fs::write(dir.join("canvas_3.ron"), &good).unwrap();

        let mut m = CanvasManager::load_or_default(&AppConfig::default());
        assert_eq!(m.count(), 4, "every slot up to the highest file is kept");
        assert_eq!(m.take_load_errors().len(), 1);
        let kept_aside = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("canvas_1.ron.unreadable-"));
        assert!(kept_aside, "the unreadable file is copied aside");

        // A save with nothing edited must leave every file as it was.
        m.save_all_blocking();
        assert_eq!(std::fs::read_to_string(dir.join("canvas_1.ron")).unwrap(), "this is not a canvas");
        assert!(!dir.join("canvas_2.ron").exists());
        assert!(dir.join("canvas_3.ron").exists());
        assert!(!dir.join("views.ron").exists(), "no view moved, nothing to write");
        assert!(!dir.join("names.ron").exists(), "nothing renamed, nothing to write");
        assert!(!dir.join("locks.ron").exists(), "nothing locked, nothing to write");

        // Looking around a slide, or naming one, writes only the views
        // and names, which the next start picks up.
        let slide_0 = std::fs::read_to_string(dir.join("canvas_0.ron")).unwrap();
        *m.active_view_mut().1 = 4.0;
        m.rename(3, "Last");
        m.set_locked(0, true);
        m.save_all_blocking();
        assert_eq!(std::fs::read_to_string(dir.join("canvas_0.ron")).unwrap(), slide_0);
        let m = CanvasManager::load_or_default(&AppConfig::default());
        assert_eq!(m.active().zoom, 4.0);
        assert_eq!((m.name(0), m.name(3)), ("", "Last"));
        assert!(m.is_locked(0) && !m.is_locked(3), "locks come back with their slides");

        slides_still_loading_are_never_written(&dir);
        moved_slides_are_renamed_not_rewritten(&dir);
        a_new_slide_in_between_renames_the_ones_after(&dir);
        deleted_last_slides_stay_deleted(&dir);

        std::env::remove_var("OSN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Take in slides as the app does, once a frame, until the active one
    /// is in.
    fn until_open(m: &mut CanvasManager) {
        let t = Instant::now();
        while m.opening().is_some() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "the slide never opened");
            m.poll_loads();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Moving a slide renames the files at the next save and rewrites
    /// none; the order, names and views are there on the next start. Runs
    /// inside the test above, which owns `OSN_DATA_DIR`.
    fn moved_slides_are_renamed_not_rewritten(dir: &std::path::Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
        for i in 0..3 {
            let c = Canvas { pan: [i as f32, 0.0], ..Canvas::default() };
            std::fs::write(dir.join(format!("canvas_{i}.ron")), crate::persistence::serialize_canvas(&c).unwrap()).unwrap();
        }
        let modified = |i: usize| std::fs::metadata(dir.join(format!("canvas_{i}.ron"))).unwrap().modified().unwrap();
        let before: Vec<_> = (0..3).map(modified).collect();

        let mut m = CanvasManager::load_or_default(&AppConfig::default());
        m.rename(0, "First");
        m.move_slide(0, 2).unwrap();
        m.save_all(Some(&HashSet::new()));
        while m.saving.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(m.pending_move.is_none());
        let pan = |i: usize| crate::persistence::parse_canvas(&std::fs::read_to_string(dir.join(format!("canvas_{i}.ron"))).unwrap(), 3).unwrap().pan[0];
        assert_eq!((pan(0), pan(1), pan(2)), (1.0, 2.0, 0.0));
        // Renamed, not rewritten: each file is the one it was.
        assert_eq!([modified(0), modified(1), modified(2)], [before[1], before[2], before[0]]);
        assert!(!dir.join("moving.ron").exists());

        let m = CanvasManager::load_or_default(&AppConfig::default());
        assert_eq!((m.name(0), m.name(2)), ("", "First"));
        assert_eq!(m.slide(2).unwrap().pan, [0.0, 0.0]);
    }

    /// A new slide put in after the first (the new-slide key): the slides
    /// after it are renamed up one, not rewritten, and the new one is
    /// written in its place. Runs inside the test above, which owns
    /// `OSN_DATA_DIR`.
    fn a_new_slide_in_between_renames_the_ones_after(dir: &std::path::Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
        for i in 0..3 {
            let c = Canvas { pan: [i as f32, 0.0], ..Canvas::default() };
            std::fs::write(dir.join(format!("canvas_{i}.ron")), crate::persistence::serialize_canvas(&c).unwrap()).unwrap();
        }
        let modified = |i: usize| std::fs::metadata(dir.join(format!("canvas_{i}.ron"))).unwrap().modified().unwrap();
        let before: Vec<_> = (0..3).map(modified).collect();

        let mut m = CanvasManager::load_or_default(&AppConfig::default());
        m.rename(1, "Second");
        m.set_locked(2, true);
        m.go_to(0);
        assert!(m.moves_blocked().is_none());
        let last = m.push_canvas(Canvas { pan: [7.0, 0.0], ..Canvas::default() });
        m.move_slide(last, 1).unwrap();
        m.save_all(Some(&HashSet::new()));
        while m.saving.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let pan = |i: usize| crate::persistence::parse_canvas(&std::fs::read_to_string(dir.join(format!("canvas_{i}.ron"))).unwrap(), 3).unwrap().pan[0];
        assert_eq!((pan(0), pan(1), pan(2), pan(3)), (0.0, 7.0, 1.0, 2.0));
        assert_eq!([modified(0), modified(2), modified(3)], [before[0], before[1], before[2]], "renamed, not rewritten");
        assert!(!dir.join("moving.ron").exists());

        let m = CanvasManager::load_or_default(&AppConfig::default());
        assert_eq!(m.count(), 4);
        assert_eq!((m.name(1), m.name(2)), ("", "Second"));
        assert!(!m.is_locked(1) && !m.is_locked(2) && m.is_locked(3), "locks move with their slides");
    }

    /// Empty slides deleted off the end, several before one save, are
    /// gone at the next start: every file past the last slide goes, however
    /// far past, and the slides before them are not rewritten. Runs inside
    /// the test above, which owns `OSN_DATA_DIR`.
    fn deleted_last_slides_stay_deleted(dir: &std::path::Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
        let modified = |i: usize| std::fs::metadata(dir.join(format!("canvas_{i}.ron"))).unwrap().modified().unwrap();
        for i in 0..3 {
            let c = Canvas { pan: [i as f32, 0.0], ..Canvas::default() };
            std::fs::write(dir.join(format!("canvas_{i}.ron")), crate::persistence::serialize_canvas(&c).unwrap()).unwrap();
        }
        // Empty slides left far past the others, 3..=19 missing between.
        let empty = crate::persistence::serialize_canvas(&Canvas::default()).unwrap();
        for i in 20..26 {
            std::fs::write(dir.join(format!("canvas_{i}.ron")), &empty).unwrap();
        }
        let before: Vec<_> = (0..3).map(modified).collect();

        let mut m = CanvasManager::load_or_default(&AppConfig::default());
        assert_eq!(m.count(), 26);
        while m.count() > 3 {
            m.go_to(m.count() - 1);
            m.delete_active();
        }
        m.save_all(Some(&HashSet::new()));
        while m.saving.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut left: Vec<usize> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_prefix("canvas_")?.strip_suffix(".ron")?.parse().ok())
            .collect();
        left.sort_unstable();
        assert_eq!(left, [0, 1, 2], "no file past the last slide is left");
        assert_eq!((0..3).map(modified).collect::<Vec<_>>(), before, "the slides kept are not rewritten");
        assert_eq!(CanvasManager::load_or_default(&AppConfig::default()).count(), 3);
    }

    /// A slide the background loader has not read yet is never written,
    /// is read when the user goes to it, and is read before a delete
    /// shifts the slides down a slot. Runs inside the test above, which
    /// owns `OSN_DATA_DIR`.
    fn slides_still_loading_are_never_written(dir: &std::path::Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
        let slide = |x: f32| {
            let c = Canvas { pan: [x, 0.0], ..Canvas::default() };
            crate::persistence::serialize_canvas(&c).unwrap()
        };
        std::fs::write(dir.join("canvas_0.ron"), slide(10.0)).unwrap();
        std::fs::write(dir.join("canvas_1.ron"), slide(11.0)).unwrap();
        // canvas_2.ron deliberately absent.
        std::fs::write(dir.join("canvas_3.ron"), slide(13.0)).unwrap();
        let file = |i: usize| std::fs::read_to_string(dir.join(format!("canvas_{i}.ron"))).unwrap();
        let pan = |i: usize| crate::persistence::parse_canvas(&file(i), 3).unwrap().pan;
        let (one, three) = (file(1), file(3));

        // No loader threads, so slides 2-4 stay unread until visited.
        let mut m = CanvasManager::start_loading_with(&AppConfig::default(), 0);
        assert_eq!(m.count(), 4);
        assert_eq!(m.active().pan, [10.0, 0.0]);
        m.active_mut().pan = [20.0, 0.0];
        m.save_all_blocking();
        assert_eq!(pan(0), [20.0, 0.0]);
        assert_eq!(file(1), one, "an unread slide is not written");
        assert_eq!(file(3), three, "an unread slide is not written");
        assert!(!dir.join("canvas_2.ron").exists());

        // Back from the first slide wraps to the last, which opens then,
        // without holding up the caller.
        let mut wrap = CanvasManager::start_loading_with(&AppConfig::default(), 0);
        wrap.prev();
        assert_eq!(wrap.active_index(), 3);
        assert!(wrap.opening().is_some(), "still being read");
        assert!(!wrap.active_editable(), "nothing can be drawn on it yet");
        until_open(&mut wrap);
        assert_eq!(wrap.active().pan, [13.0, 0.0]);
        assert!(wrap.active_editable());

        // A slide can be named before it is read.
        m.rename(3, "Four");
        assert_eq!(file(3), three, "naming is not an edit of the slide");

        // Delete slide 2: slides 3 and 4 are read first, then all shift.
        m.next();
        until_open(&mut m);
        assert_eq!(m.active().pan, [11.0, 0.0]);
        m.delete_active();
        assert_eq!(m.count(), 3);
        m.save_all_blocking();
        assert_eq!(pan(0), [20.0, 0.0]);
        assert_eq!(pan(1), Canvas::default().pan, "the gap is now slot 1");
        assert_eq!(pan(2), [13.0, 0.0], "the last slide moved down, not lost");
        assert!(!dir.join("canvas_3.ron").exists());
        assert_eq!(crate::persistence::load_names(), ["", "", "Four"], "its name moved down with it");
        assert!(m.take_load_errors().is_empty());
    }
}

#[cfg(test)]
mod pin_tests {
    use super::*;
    use crate::canvas::shape::{BorderStyle, Shape};
    use crate::canvas::stroke::{PenSample, Stroke};

    fn line(x: f32) -> Shape {
        Shape::Line { a: [x, 0.0], b: [x + 10.0, 0.0], color: [255; 4], stroke_width: 4.0, border: BorderStyle::Solid, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 }
    }

    fn stroke(x: f32) -> Stroke {
        let mut s = Stroke::with_style([255; 4], 3.0, Default::default());
        s.push(PenSample::from_pos([x, 5.0]));
        s.push(PenSample::from_pos([x + 20.0, 5.0]));
        s
    }

    fn slide() -> Canvas {
        let mut c = Canvas::default();
        c.layers[0].shapes.extend([line(0.0), line(100.0)]);
        c.layers[0].strokes.push(stroke(0.0));
        c.dirty = false;
        c
    }

    #[test]
    fn pinning_is_one_undo_step_on_its_slide_and_shows_everywhere() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        let id = m.pin_objects(0, &[0], &[1], [24.0, 24.0], false).expect("pinned");
        assert!(m.active().dirty, "the tags are part of the slide");
        assert_eq!(m.active().layers[0].shapes[1].pin(), id);
        assert_eq!(m.active().layers[0].strokes[0].pin, id);
        assert_eq!(m.active().layers[0].shapes[0].pin(), 0);
        let pinned = m.pinned();
        assert_eq!(pinned.len(), 1);
        assert_eq!((pinned[0].pin.id, pinned[0].slide, pinned[0].members.len()), (id, 0, 2));
        drop(pinned);

        // Seen from the other slide too, and moving it there is no edit.
        m.next();
        m.pin_board().get_mut(id).unwrap().center = [500.0, 500.0];
        assert!(!m.active().dirty);
        assert_eq!(m.pinned().len(), 1);

        // Undo on its slide takes the objects out; redo puts them back,
        // where the pin was left.
        m.prev();
        m.active_mut().undo();
        m.refresh_pins();
        assert!(m.pinned().is_empty());
        m.active_mut().redo();
        m.refresh_pins();
        assert_eq!(m.pinned()[0].pin.center, [500.0, 500.0]);
    }

    #[test]
    fn moving_objects_to_another_slide_keeps_them_on_the_same_spot() {
        let mut a = slide();
        a.pan = [100.0, 50.0];
        a.zoom = 2.0;
        let mut b = slide();
        b.pan = [-40.0, 10.0];
        b.zoom = 0.5;
        let mut m = CanvasManager::for_tests(vec![a, b]);
        m.pin_objects(0, &[0], &[1], [0.0, 0.0], false).expect("pinned");
        let screen = |c: &Canvas, p: [f32; 2]| [c.pan[0] + p[0] * c.zoom, c.pan[1] + p[1] * c.zoom];
        let Shape::Line { a: start, .. } = m.active().layers[0].shapes[1] else { panic!("a line") };
        let before = screen(m.active(), start);
        let undo_a = m.active().edit_stamp().0;

        let placed = m.move_objects_to(1, 0, &[0], &[1]).expect("moved");
        assert_eq!((placed.strokes, placed.shapes), (vec![1], vec![2]), "where they landed, to select");
        let a = m.slide(0).unwrap();
        assert_eq!((a.layers[0].strokes.len(), a.layers[0].shapes.len()), (0, 1), "gone from slide 1");
        assert_eq!(a.edit_stamp().0, undo_a + 1, "one undo step there");
        let b = m.slide(1).unwrap();
        assert_eq!((b.layers[0].strokes.len(), b.layers[0].shapes.len()), (2, 3), "added to slide 2");
        let moved = &b.layers[0].shapes[2];
        let Shape::Line { a: start, .. } = moved else { panic!("a line") };
        let after = screen(b, *start);
        assert!((before[0] - after[0]).abs() < 1e-3 && (before[1] - after[1]).abs() < 1e-3, "same spot on screen");
        assert_eq!(moved.pin(), 0, "out of its pin");
        assert!(b.dirty);

        // Not onto itself, nor to or from a locked slide.
        assert!(m.move_objects_to(0, 0, &[], &[0]).is_none());
        m.set_locked(1, true);
        assert!(m.move_objects_to(1, 0, &[], &[0]).is_none());
    }

    /// Two boxes on slide 1 joined by an arrow, and an empty slide 2.
    fn joined_slides() -> CanvasManager {
        let mut a = Canvas::default();
        let rect = |x: f32| Shape::Rect { a: [x, 0.0], b: [x + 100.0, 100.0], color: [255; 4], stroke_width: 2.0, border: Default::default(), filled: true, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 };
        a.add_shape(rect(0.0));
        a.add_shape(rect(300.0));
        let (from, to) = (a.arrow_target([50.0, 30.0], 1.0, false), a.arrow_target([350.0, 70.0], 1.0, false));
        let line = Shape::Arrow { a: [50.0, 30.0], b: [350.0, 70.0], color: [255; 4], stroke_width: 4.0, border: Default::default(), pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None };
        a.add_arrow(line, arrow::RouteKind::Elbow, from, to);
        CanvasManager::for_tests(vec![a, Canvas::default()])
    }

    #[test]
    fn moving_joined_objects_to_another_slide_takes_their_arrow_along() {
        let mut m = joined_slides();
        let placed = m.move_objects_to(1, 0, &[], &[0, 1]).expect("moved");
        assert_eq!(placed.shapes.len(), 3, "the arrow too");
        assert!(m.slide(0).unwrap().layers[0].shapes.is_empty());
        let b = m.slide(1).unwrap();
        let shapes = &b.layers[0].shapes;
        let r = shapes.iter().find_map(Shape::route).expect("an arrow");
        assert!(r.is_held());
        assert!(r.holds().all(|id| shapes.iter().any(|s| s.anchor() == id)), "it holds on to the moved ones");

        // One of the two alone: the arrow has nowhere to go and goes with it.
        let mut m = joined_slides();
        m.move_objects_to(1, 0, &[], &[0]).expect("moved");
        assert_eq!((m.slide(0).unwrap().layers[0].shapes.len(), m.slide(1).unwrap().layers[0].shapes.len()), (1, 1));
        m.active_mut().undo();
        assert_eq!(m.slide(0).unwrap().layers[0].shapes.len(), 3, "one undo brings both back");
    }

    #[test]
    fn arrows_keeping_up_is_not_an_edit() {
        let mut m = joined_slides();
        m.settle_arrows();
        // The arrow's line gone, as from a file.
        for c in m.canvases.iter_mut().flatten() {
            c.dirty = false;
            c.settled = None;
            if let Some(r) = c.layers[0].shapes.iter_mut().find_map(Shape::route_mut) {
                r.path.clear();
            }
        }
        m.settle_arrows();
        let c = m.slide(0).unwrap();
        assert!(c.layers[0].shapes.iter().find_map(Shape::route).unwrap().path.len() >= 2);
        assert!(!c.dirty, "nothing to save");
        assert_eq!(c.undo_log.len(), 3, "nor to undo");
    }

    #[test]
    fn pins_show_inside_the_canvas_area_without_losing_their_place() {
        let mut m = CanvasManager::for_tests(vec![slide()]);
        let id = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        // Put it half past the right edge of an 800 × 600 area.
        m.pin_board().get_mut(id).unwrap().center = [790.0, 300.0];
        m.set_pin_area([800.0, 600.0]);
        let shown = m.pinned()[0];
        let [x0, y0, x1, y1] = shown.frame().aabb();
        assert!(x0 >= -1e-3 && y0 >= -1e-3 && x1 <= 800.0 + 1e-3 && y1 <= 600.0 + 1e-3, "wholly inside: {:?}", [x0, y0, x1, y1]);
        assert_eq!(m.pin_board().get_mut(id).unwrap().center, [790.0, 300.0], "its own place is kept");

        // A bigger window shows it where it was put.
        m.set_pin_area([2000.0, 1200.0]);
        assert_eq!(m.pinned()[0].pin.center, [790.0, 300.0]);

        // Too big for the area: its top-left corner shows.
        m.pin_board().get_mut(id).unwrap().scale = 100.0;
        m.set_pin_area([300.0, 200.0]);
        let [x0, y0, _, _] = m.pinned()[0].frame().aabb();
        assert!(x0.abs() < 1e-3 && y0.abs() < 1e-3, "from its top-left: {:?}", [x0, y0]);
    }

    #[test]
    fn the_pins_window_has_no_edge() {
        let mut m = CanvasManager::for_tests(vec![slide()]);
        let id = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        m.pin_board().get_mut(id).unwrap().center = [5000.0, -300.0];
        m.set_pin_area([800.0, 600.0]);
        m.set_pins_away(true);
        assert_eq!(m.window_pins()[0].pin.center, [5000.0, -300.0], "where it was put, far past the canvas area");
        assert!(m.enter_board([0.0, 0.0], 1.0, false).is_some());
        assert_eq!(m.pinned()[0].pin.center, [5000.0, -300.0]);
        m.leave_view();
    }

    #[test]
    fn a_pin_moved_in_the_pins_window_comes_back_with_undo_and_saves_no_slide() {
        let mut m = CanvasManager::for_tests(vec![slide()]);
        let id = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        m.set_pins_away(true);
        let was = m.pin_board().place(id).unwrap();
        m.canvases[0].as_mut().unwrap().dirty = false;
        assert!(m.enter_board([0.0, 0.0], 1.0, false).is_some());
        if let Some(c) = m.canvases[m.active].as_mut() {
            c.dirty = false;
        }
        let steps = m.undo_steps();
        m.pin_board().get_mut(id).unwrap().center = [400.0, 400.0];
        m.record_pins(pins::PinChange { places: vec![was], ..Default::default() }, steps);
        assert_eq!(m.undo_steps(), steps + 1, "one step");
        m.undo_active();
        assert_eq!(m.pin_board().place(id), Some(was), "back where it was");
        m.redo_active();
        assert_eq!(m.pin_board().place(id).unwrap().center, [400.0, 400.0], "and moved again");
        assert!(!m.active().dirty, "only pins.ron changes");
        m.leave_view();
        assert!(!m.canvases[0].as_ref().unwrap().dirty);
    }

    #[test]
    fn ink_moved_with_pins_is_one_step_with_them() {
        let mut m = CanvasManager::for_tests(vec![slide()]);
        let id = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        m.set_pins_away(true);
        let was = m.pin_board().place(id).unwrap();
        assert!(m.enter_board([0.0, 0.0], 1.0, false).is_some());
        m.edit_active(|c| c.layers[0].shapes.push(line(5.0)));
        let steps = m.undo_steps();
        m.edit_active(|c| c.transform_objects(0, &[], &[0], &affine::Affine::translate([50.0, 0.0])));
        m.pin_board().get_mut(id).unwrap().center[0] += 50.0;
        m.record_pins(pins::PinChange { places: vec![was], ..Default::default() }, steps);
        assert_eq!(m.undo_steps(), steps + 1, "the ink's step folded into the pins'");
        let moved = format!("{:?}", m.active().layers[0].shapes[0]);
        m.undo_active();
        assert_eq!(m.pin_board().place(id), Some(was));
        assert_ne!(format!("{:?}", m.active().layers[0].shapes[0]), moved, "the ink went back too");
        m.redo_active();
        assert_eq!(format!("{:?}", m.active().layers[0].shapes[0]), moved);
        assert_eq!(m.pin_board().place(id).unwrap().center[0], was.center[0] + 50.0);
        m.leave_view();
    }

    #[test]
    fn unpinning_in_the_pins_window_is_undone_there() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        let id = m.pin_objects(0, &[0], &[1], [0.0, 0.0], false).expect("pinned");
        m.set_pins_away(true);
        m.go_to(1);
        assert!(m.enter_board([0.0, 0.0], 1.0, false).is_some());
        let tag = m.pin_tag(id).expect("its objects");
        assert!(m.unpin(id));
        assert!(m.window_pins().is_empty());
        let steps = m.undo_steps();
        m.record_pins(pins::PinChange { tags: vec![tag], ..Default::default() }, steps);
        m.undo_active();
        assert_eq!(m.window_pins().len(), 1, "pinned again");
        assert_eq!(m.window_pins()[0].pin.id, id, "the same pin, at its place");
        m.redo_active();
        assert!(m.window_pins().is_empty(), "unpinned again");
        m.undo_active();
        // Objects changed meanwhile are not taken back into the pin.
        assert!(m.unpin(id));
        let tag = pins::PinTag { bounds: [0.0, 0.0, 1.0, 1.0], ..m.pin_tag(id).unwrap_or(pins::PinTag { id, slide: 0, members: Vec::new(), bounds: [0.0; 4], on: true }) };
        let back = m.apply_pin_change(pins::PinChange { tags: vec![tag], ..Default::default() });
        assert!(back.tags.is_empty() && m.window_pins().is_empty());
        m.leave_view();
    }

    #[test]
    fn pins_change_order_and_back() {
        let mut m = CanvasManager::for_tests(vec![slide()]);
        let a = m.pin_objects(0, &[], &[0], [0.0, 0.0], false).expect("pinned");
        let b = m.pin_objects(0, &[], &[1], [0.0, 0.0], false).expect("pinned");
        let order = m.pin_board().order();
        m.pin_board().bring(&[a], true);
        assert_eq!(m.pin_board().order().last(), Some(&a));
        m.pin_board().bring(&[a], false);
        assert_eq!(m.pin_board().order().first(), Some(&a));
        let back = m.apply_pin_change(pins::PinChange { order: Some(order.clone()), ..Default::default() });
        assert_eq!(m.pin_board().order(), order);
        assert!(back.order.is_some());
        assert!(order.contains(&b));
    }

    #[test]
    fn the_pins_board_is_worked_on_like_a_slide_and_put_back() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        m.go_to(1);
        let global = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        let before = m.pin_board().members(global).map(|(s, _)| s);

        assert!(m.enter_board([10.0, 20.0], 0.5, false).is_some());
        assert!(m.on_board() && m.active_editable());
        assert_eq!(m.active_index(), 2, "the board is the active slide for the frame");
        assert_eq!(m.count(), 3);
        // The global pin, as the window shows it.
        let shown: Vec<pins::Pin> = m.pinned().iter().map(|p| p.pin).collect();
        let stored = m.pin_board().get_mut(global).map(|p| *p).unwrap();
        assert_eq!(shown, vec![stored.viewed([10.0, 20.0], 0.5)]);
        // Ink drawn there lands on the board.
        m.edit_active(|c| c.layers[0].shapes.push(line(5.0)));
        // Nothing here may delete, move, go past or pin the board.
        m.delete_active();
        assert_eq!(m.count(), 3);
        assert!(m.move_slide(2, 0).is_err());
        m.next();
        m.go_to(0);
        assert_eq!(m.active_index(), 2);
        assert!(m.pin_objects(0, &[], &[0], [0.0, 0.0], false).is_none());
        // A new slide goes before it.
        let new = m.push_canvas(Canvas::default());
        assert_eq!((new, m.active_index()), (2, 3));

        assert_eq!(m.leave_view(), Some((BOARD, [10.0, 20.0], 0.5)));
        assert_eq!(m.count(), 3, "the new slide stays, the board went back");
        assert_eq!(m.active_index(), 1, "the main window's slide again");
        assert_eq!(m.board().layers[0].shapes.len(), 1, "the ink is on the board");
        assert!(m.board().dirty);
        assert_eq!(m.pin_board().members(global).map(|(s, _)| s), before, "the pin's objects stay on their slide");
    }

    #[test]
    fn a_second_window_works_on_its_slide_and_gives_the_view_back() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide(), slide()]);
        m.go_to(0);
        m.set_view(1, [5.0, 6.0], 0.5);
        m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        assert!(!m.pinned().is_empty());

        assert!(m.enter_view(1, [100.0, 200.0], 2.0, false).is_some());
        assert_eq!(m.active_index(), 1, "the window's slide is the active one");
        assert_eq!((m.active().pan, m.active().zoom), ([100.0, 200.0], 2.0), "seen through the window's view");
        assert!(m.pinned().is_empty(), "pins are the main window's");
        assert!(m.enter_view(2, [0.0; 2], 1.0, false).is_none(), "one at a time");
        let (pan, zoom) = m.active_view_mut();
        *pan = [110.0, 210.0];
        *zoom = 3.0;
        assert_eq!(m.leave_view(), Some((1, [110.0, 210.0], 3.0)), "the window's view as it left it");
        assert_eq!(m.active_index(), 0, "the main window's slide again");
        assert_eq!((m.slide(1).unwrap().pan, m.slide(1).unwrap().zoom), ([5.0, 6.0], 0.5), "slide 2 keeps its own view");
        assert!(!m.pinned().is_empty());

        // Locked: nothing on it takes edits.
        m.enter_view(1, [0.0; 2], 1.0, true);
        assert!(!m.active_editable() && m.view_locked());
        m.leave_view();
        assert!(m.active_editable());

        // The window goes to another slide meanwhile.
        m.enter_view(1, [0.0; 2], 1.0, false);
        m.go_to(2);
        let (now, _, _) = m.leave_view().unwrap();
        assert_eq!((now, m.active_index()), (2, 0));
    }

    #[test]
    fn a_slide_deleted_in_the_second_window_keeps_the_main_one_in_place() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide(), slide()]);
        m.go_to(2);
        m.enter_view(0, [0.0; 2], 1.0, false);
        m.delete_active();
        let (now, _, _) = m.leave_view().unwrap();
        assert_eq!(m.count(), 2);
        assert_eq!(m.active_index(), 1, "the main window's slide moved down one");
        assert_eq!(now, 0);
    }

    #[test]
    fn global_pins_go_to_the_pins_window_and_local_ones_stay_on_their_slide() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        let global = m.pin_objects(0, &[0], &[], [0.0, 0.0], false).expect("pinned");
        let local = m.pin_objects(0, &[], &[1], [0.0, 0.0], true).expect("pinned");
        let ids = |v: Vec<pins::Pinned>| v.iter().map(|p| p.pin.id).collect::<Vec<_>>();
        assert_eq!(ids(m.pinned()), [global, local]);

        m.set_pins_away(true);
        assert_eq!(ids(m.pinned()), [local], "the canvas keeps its local pin");
        assert!(m.has_pins());
        assert_eq!(ids(m.window_pins()), [global], "the pins window has the global one only");
        m.next();
        assert!(m.pinned().is_empty() && !m.has_pins(), "another slide: no pin on the canvas");
        assert_eq!(ids(m.window_pins()), [global], "the pins window shows it whatever the slide");
        // On the board, as the window shows them.
        m.enter_board([0.0; 2], 1.0, false);
        assert_eq!(ids(m.pinned()), [global]);
        m.leave_view();
        // The slide window shows none.
        m.prev();
        m.enter_view(0, [0.0; 2], 1.0, false);
        assert!(m.pinned().is_empty());
        m.leave_view();

        m.set_pins_hidden(true);
        assert!(m.window_pins().is_empty() && m.pinned().is_empty(), "hiding pins hides them everywhere");
        m.set_pins_hidden(false);
        m.set_pins_away(false);
        assert_eq!(ids(m.pinned()), [global, local], "back on the canvas");
    }

    #[test]
    fn a_local_pin_stays_on_its_slide_until_made_global() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        let id = m.pin_objects(0, &[], &[0], [0.0, 0.0], true).unwrap();
        assert_eq!(m.pinned().len(), 1);
        m.next();
        assert!(m.pinned().is_empty() && !m.has_pins(), "not on the other slide");
        m.prev();
        m.pin_board().get_mut(id).unwrap().local = false;
        m.next();
        assert_eq!(m.pinned().len(), 1);
        assert!(!m.active().dirty, "scope is the pin's, not a slide edit");
    }

    #[test]
    fn unpinning_from_another_slide_leaves_the_objects_where_they_are() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide()]);
        let id = m.pin_objects(0, &[0], &[0, 1], [0.0, 0.0], false).unwrap();
        let before = format!("{:?}", m.active().layers[0].shapes.iter().map(Shape::obb).collect::<Vec<_>>());
        m.next();
        assert!(m.unpin(id));
        assert!(m.pinned().is_empty());
        m.prev();
        let c = m.active();
        assert!(c.layers[0].shapes.iter().all(|s| s.pin() == 0) && c.layers[0].strokes[0].pin == 0);
        assert_eq!(format!("{:?}", c.layers[0].shapes.iter().map(Shape::obb).collect::<Vec<_>>()), before);
        // The unpin is an undo step on the objects' slide.
        m.active_mut().undo();
        m.refresh_pins();
        assert_eq!(m.pinned().len(), 1);
    }

    #[test]
    fn copies_are_in_no_pin_and_a_deleted_slide_takes_its_pins() {
        let mut m = CanvasManager::for_tests(vec![slide(), slide(), slide()]);
        let id = m.pin_objects(0, &[], &[0], [0.0, 0.0], false).unwrap();
        let shapes = m.active().layers[0].shapes.clone();
        let (copy, _) = Canvas::with_objects(Vec::new(), shapes, [0.0, 0.0], 1.0);
        assert!(copy.layers[0].shapes.iter().all(|s| s.pin() == 0));

        // Pins of slide 3 survive slide 2 going; slide 1's go with it.
        m.go_to(2);
        let later = m.pin_objects(0, &[], &[1], [0.0, 0.0], false).unwrap();
        m.go_to(0);
        m.delete_active();
        m.refresh_pins();
        let pinned = m.pinned();
        assert_eq!(pinned.iter().map(|p| (p.pin.id, p.slide)).collect::<Vec<_>>(), vec![(later, 1)]);
        assert!(!pinned.iter().any(|p| p.pin.id == id));
    }

    #[test]
    fn unpinned_objects_save_exactly_as_before() {
        let c = slide();
        let text = crate::persistence::serialize_canvas(&c).unwrap();
        assert!(!text.contains("pin"), "no pin field written for unpinned objects");
        let mut pinned = slide();
        pinned.set_pin(0, &[0], &[0], 42);
        let text = crate::persistence::serialize_canvas(&pinned).unwrap();
        let back = crate::persistence::parse_canvas(&text, 3).unwrap();
        assert_eq!((back.layers[0].shapes[0].pin(), back.layers[0].strokes[0].pin), (42, 42));
        assert_eq!(back.layers[0].shapes[1].pin(), 0);
    }

    #[test]
    fn screenshots_draw_pins_where_the_overlay_does() {
        let mut c = Canvas::default();
        // A thick horizontal line, pinned and turned a quarter: on
        // screen it stands upright through (50, 40..60).
        c.layers[0].shapes.push(line(0.0));
        let mut m = CanvasManager::for_tests(vec![c]);
        let id = m.pin_objects(0, &[], &[0], [0.0, 0.0], false).unwrap();
        {
            let pin = m.pin_board().get_mut(id).unwrap();
            pin.center = [50.0, 50.0];
            pin.scale = 2.0;
            pin.angle = std::f32::consts::FRAC_PI_2;
        }
        let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
        crate::canvas::render::render_pins(&mut pixmap.as_mut(), &m.pinned(), 1.0, None);
        let alpha = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().alpha();
        assert!(alpha(50, 44) > 0 && alpha(50, 56) > 0, "drawn upright");
        assert_eq!(alpha(42, 50), 0, "not where the unturned line would be");
    }

    #[test]
    fn a_faded_or_hidden_layer_leaves_its_pins_showing() {
        use crate::canvas::shape::RasterKind;
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut c = Canvas::default();
        c.layers[0].shapes.push(Shape::Raster {
            pos: [0.0, 0.0], size: [20.0, 20.0], png: std::sync::Arc::new(png.into_inner()), px_size: [4, 4],
            color: [0; 4], rotation: 0.0, kind: RasterKind::Image, media: None, picture: None, pin: 0,
            flip: false,
            group: 0,
            tags: Vec::new(),
            turn: 0.0,
            anchor: 0,
            link: 0,
            paper: None,
            grain: None,
        });
        c.layers[0].opacity = 0.25;
        let mut m = CanvasManager::for_tests(vec![c]);
        let id = m.pin_objects(0, &[], &[0], [0.0, 0.0], false).unwrap();
        m.pin_board().get_mut(id).unwrap().center = [50.0, 50.0];

        // The slide itself draws the picture faded…
        let mut slide = tiny_skia::Pixmap::new(100, 100).unwrap();
        crate::canvas::render::render_canvas(&mut slide.as_mut(), m.active(), None, None, 1.0, None);
        assert!(slide.pixel(10, 10).unwrap().alpha() < 128);
        // …its pin does not.
        let mut pinned = tiny_skia::Pixmap::new(100, 100).unwrap();
        crate::canvas::render::render_pins(&mut pinned.as_mut(), &m.pinned(), 1.0, None);
        assert_eq!(pinned.pixel(50, 50).unwrap().alpha(), 255);

        // Faded all the way out, and hidden, the pin still shows and can
        // be taken.
        m.active_mut().layers[0].opacity = 0.0;
        m.active_mut().layers[0].visible = false;
        let mut pinned = tiny_skia::Pixmap::new(100, 100).unwrap();
        crate::canvas::render::render_pins(&mut pinned.as_mut(), &m.pinned(), 1.0, None);
        assert_eq!(pinned.pixel(50, 50).unwrap().alpha(), 255);
        let mut tool = crate::canvas::pins::PinTool::default();
        assert_eq!(tool.press([50.0, 50.0], &m.pinned(), false), crate::canvas::pins::Press::Took { fresh: true });
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;
    use crate::canvas::shape::{tests_support::rect, Shape};

    fn tagged(tags: &[&str]) -> Shape {
        let mut s = rect([0.0, 0.0], [10.0, 10.0]);
        s.set_tags(&tags.iter().map(|t| t.to_string()).collect::<Vec<_>>());
        s
    }

    fn slide(shapes: Vec<Shape>) -> Canvas {
        let mut c = Canvas::default();
        c.layers[0].shapes = shapes;
        c
    }

    fn tags_of(m: &CanvasManager, idx: usize, shape: usize) -> Vec<String> {
        m.slide(idx).unwrap().layers[0].shapes[shape].tags().to_vec()
    }

    #[test]
    fn every_tag_is_counted_renamed_and_removed_but_locked_slides_are_left() {
        let mut m = CanvasManager::for_tests(vec![
            slide(vec![tagged(&["pose", "ref"]), tagged(&["Pose"])]),
            slide(vec![tagged(&["poses"])]),
            slide(vec![tagged(&["pose"])]),
        ]);
        m.set_locked(2, true);
        let (index, unread) = m.tag_index();
        assert_eq!(unread, 0);
        let count = |tag: &str, slides, objects| TagCount { tag: tag.into(), slides, objects };
        assert_eq!(index, vec![count("pose", 2, 3), count("poses", 1, 1), count("ref", 1, 1)]);

        // Renamed to a tag that exists, they merge.
        assert_eq!(m.rename_tag("poses", &["pose".into()]), (1, 0));
        assert_eq!(tags_of(&m, 1, 0), vec!["pose"]);
        assert_eq!(m.rename_tag("ref", &["pose".into(), "reference".into()]), (1, 0));
        assert_eq!(tags_of(&m, 0, 0), vec!["pose", "reference"]);

        // Removed everywhere, case aside — but the locked slide keeps it.
        assert_eq!(m.remove_tag("POSE"), (3, 1));
        assert_eq!(tags_of(&m, 0, 0), vec!["reference"]);
        assert!(tags_of(&m, 0, 1).is_empty() && tags_of(&m, 1, 0).is_empty());
        assert_eq!(tags_of(&m, 2, 0), vec!["pose"]);

        // Each slide undoes its own change in one step.
        m.active_mut().undo();
        assert_eq!(tags_of(&m, 0, 0), vec!["pose", "reference"]);
        assert_eq!(tags_of(&m, 0, 1), vec!["Pose"]);
    }
}
