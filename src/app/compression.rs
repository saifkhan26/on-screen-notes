//! Compressing the media folder's pictures (`persistence::compress`): the
//! run and how far it has got, what it did, and the originals it kept.

use super::*;
use crate::persistence::compress;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;

/// Threads a run started from the settings uses: half the cores, as the
/// slide loader does, so the app stays quick. One at startup, quietly.
fn workers(by_hand: bool) -> usize {
    if !by_hand {
        return 1;
    }
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 6))
}

/// Pixels the workers may hold decoded at once.
const MEMORY: u64 = 1536 << 20;

/// How long after the app opens the pictures added since are compressed:
/// the slides load first.
const AUTO_AFTER: Duration = Duration::from_secs(30);

/// A run under way.
pub(super) struct Compressing {
    run: compress::Run,
    /// Started from the settings, which says how it went; else at startup,
    /// which says only when it compressed something.
    by_hand: bool,
}

/// The originals kept, as last counted; counted on a thread.
#[derive(Default)]
pub(super) struct Originals {
    count: Option<(usize, u64)>,
    counting: Option<Receiver<(usize, u64)>>,
    counted_at: Option<Instant>,
    /// Deleting or putting them back, on a thread: what to say when done.
    job: Option<Receiver<String>>,
}

impl OnScreenNotesApp {
    /// Start compressing the media folder's pictures. From the settings it
    /// also turns on compressing new ones at each start.
    pub(super) fn start_compress(&mut self, by_hand: bool) {
        if self.compressing.is_some() || self.originals.job.is_some() {
            return;
        }
        let Ok(media) = crate::persistence::paths::media_dir() else { return };
        if by_hand {
            self.config.compress_pictures = true;
            self.toast = Some(("Compressing pictures — keep working meanwhile; the bar under the toolbar shows how far it has got".to_string(), Instant::now()));
        }
        let run = compress::Run::start(media, workers(by_hand), MEMORY);
        self.compressing = Some(Compressing { run, by_hand });
    }

    pub(super) fn stop_compress(&mut self) {
        if let Some(c) = &self.compressing {
            c.run.stop();
        }
    }

    /// Once a frame: start the run for new pictures when it is time, say
    /// how a run went once it ends, and take in the originals' count and a
    /// delete or put-back once done.
    pub(super) fn poll_compress(&mut self) {
        if !self.compress_auto_done
            && self.config.compress_pictures
            && !self.canvases.is_loading()
            && self.started_at.elapsed() >= AUTO_AFTER
        {
            self.compress_auto_done = true;
            self.start_compress(false);
        }
        if self.compressing.as_ref().is_some_and(|c| c.run.finished()) {
            let c = self.compressing.take().expect("checked above");
            if let Some(msg) = finished_message(&c) {
                self.toast = Some((msg, Instant::now()));
            }
            self.originals.counted_at = None;
        }
        if let Some(rx) = &self.originals.counting {
            if let Ok(n) = rx.try_recv() {
                self.originals.count = Some(n);
                self.originals.counting = None;
            }
        }
        if let Some(rx) = &self.originals.job {
            if let Ok(msg) = rx.try_recv() {
                self.originals.job = None;
                self.originals.counted_at = None;
                self.toast = Some((msg, Instant::now()));
            }
        }
    }

    /// The originals kept, for the settings: counted again now and then
    /// while they show, on a thread.
    pub(super) fn originals_count(&mut self) -> Option<(usize, u64)> {
        let stale = self.originals.counted_at.is_none_or(|t| t.elapsed() > Duration::from_secs(5));
        if stale && self.originals.counting.is_none() {
            if let Ok(media) = crate::persistence::paths::media_dir() {
                let (tx, rx) = std::sync::mpsc::channel();
                let spawned = std::thread::Builder::new().name("osn-count-originals".into()).spawn(move || {
                    let _ = tx.send(compress::originals(&media));
                });
                if spawned.is_ok() {
                    self.originals.counting = Some(rx);
                    self.originals.counted_at = Some(Instant::now());
                }
            }
        }
        self.originals.count.filter(|c| c.0 > 0)
    }

    /// What the settings say under "Compress pictures", and whether a run
    /// is going.
    pub(super) fn compress_status(&self) -> (String, bool) {
        if self.originals.job.is_some() {
            return ("Working on the originals…".to_string(), true);
        }
        let Some(c) = &self.compressing else {
            return ("Lossless WebP, about 40 % smaller; every pixel checked".to_string(), false);
        };
        let p = &c.run.progress;
        if !p.listed.load(Ordering::Acquire) {
            return ("Looking through the media folder…".to_string(), true);
        }
        let (done, total) = (p.done.load(Ordering::Acquire), p.total.load(Ordering::Acquire));
        let (before, after) = (p.before.load(Ordering::Relaxed), p.after.load(Ordering::Relaxed));
        let stopping = if c.run.stopping() { " · stopping" } else { "" };
        (format!("{done} of {total} · {} → {}{stopping}", size_label(before), size_label(after)), true)
    }

    /// For the bar under the toolbar while a run from the settings goes.
    pub(super) fn compress_work(&self) -> Option<(String, f32)> {
        let c = self.compressing.as_ref().filter(|c| c.by_hand)?;
        let p = &c.run.progress;
        let (done, total) = (p.done.load(Ordering::Acquire), p.total.load(Ordering::Acquire));
        if !p.listed.load(Ordering::Acquire) {
            return Some(("Compressing pictures · looking through the media folder".to_string(), 0.0));
        }
        let saved = p.before.load(Ordering::Relaxed).saturating_sub(p.after.load(Ordering::Relaxed));
        Some((format!("Compressing pictures · {done} of {total} · {} saved", size_label(saved)), done as f32 / total.max(1) as f32))
    }

    /// Ask before a run from the settings.
    pub(super) fn request_compress(&mut self) {
        if self.compressing.is_some() || self.originals.job.is_some() {
            return;
        }
        self.ws.confirm_edit = Some(confirm::PendingEdit::Compress);
    }

    /// Ask before deleting the originals.
    pub(super) fn request_delete_originals(&mut self) {
        if self.compressing.is_some() || self.originals.job.is_some() {
            self.toast = Some(("Wait for the compressing to end".to_string(), Instant::now()));
            return;
        }
        if let Some((files, bytes)) = self.originals.count.filter(|c| c.0 > 0) {
            self.ws.confirm_edit = Some(confirm::PendingEdit::DeleteOriginals { files, bytes });
        }
    }

    pub(super) fn ask_compress(&self, ctx: &egui::Context) -> Option<bool> {
        confirm::ask_click(
            ctx,
            "osn_confirm_compress",
            "Compress the pictures?",
            "Every PNG picture in the media folder is saved again as lossless WebP, about 40 % smaller. Each one is checked pixel by pixel before it takes the PNG's place: how they look does not change.",
            "The PNGs are kept in media-originals until you delete them in the settings; the space comes free then. It runs in the background, so keep working meanwhile.",
            "Compress",
        )
    }

    pub(super) fn ask_delete_originals(&self, ctx: &egui::Context, files: usize, bytes: u64) -> Option<bool> {
        let what = if files == 1 { "1 PNG picture".to_string() } else { format!("{files} PNG pictures") };
        confirm::ask_click(
            ctx,
            "osn_confirm_delete_originals",
            "Delete the originals?",
            &format!("{what}, {}. Each one's compressed copy in the media folder shows the very same pixels.", size_label(bytes)),
            "This frees the space and can't be undone. An original whose picture is no longer in the media folder is kept.",
            "Delete originals",
        )
    }

    /// Delete the originals, on a thread.
    pub(super) fn delete_originals(&mut self) {
        self.originals_job(|media| {
            let d = compress::delete_originals(media);
            let mut msg = format!("Originals deleted: {} freed", size_label(d.bytes));
            if d.kept > 0 {
                msg.push_str(&format!(" · {} kept: their picture is no longer in the media folder", d.kept));
            }
            msg
        });
    }

    /// Put the originals back in place of their compressed copies, on a
    /// thread.
    pub(super) fn restore_originals(&mut self) {
        if self.compressing.is_some() {
            self.toast = Some(("Wait for the compressing to end".to_string(), Instant::now()));
            return;
        }
        // Back to PNG: new pictures stay so too, until compressed by hand.
        self.config.compress_pictures = false;
        self.originals_job(|media| {
            let r = compress::restore_originals(media);
            let mut msg = format!("{} pictures are PNG again", r.files);
            if r.failed > 0 {
                msg.push_str(&format!(" · {} could not be put back (see the log); try again", r.failed));
            }
            msg
        });
    }

    fn originals_job(&mut self, job: impl FnOnce(&std::path::Path) -> String + Send + 'static) {
        if self.originals.job.is_some() {
            return;
        }
        let Ok(media) = crate::persistence::paths::media_dir() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("osn-originals".into()).spawn(move || {
            let _ = tx.send(job(&media));
        });
        if spawned.is_ok() {
            self.originals.job = Some(rx);
        }
    }
}

/// What to say when a run ends: always from the settings, and from a run
/// at startup only when it compressed something.
fn finished_message(c: &Compressing) -> Option<String> {
    let p = &c.run.progress;
    let n = p.compressed.load(Ordering::Relaxed);
    let (before, after) = (p.before.load(Ordering::Relaxed), p.after.load(Ordering::Relaxed));
    let (kept, failed) = (p.kept.load(Ordering::Relaxed), p.failed.load(Ordering::Relaxed));
    if !c.by_hand {
        return (n > 0).then(|| format!("{n} new pictures compressed ({} → {})", size_label(before), size_label(after)));
    }
    let mut msg = if n == 0 {
        "No picture left to compress".to_string()
    } else {
        format!("{n} pictures compressed: {} → {}. The originals are kept until you delete them in the settings", size_label(before), size_label(after))
    };
    if kept > 0 {
        msg.push_str(&format!(" · {kept} stay PNG (WebP was no smaller)"));
    }
    if failed > 0 {
        msg.push_str(&format!(" · {failed} could not be read or written (see the log)"));
    }
    if p.out_of_space.load(Ordering::Relaxed) {
        msg.push_str(" · stopped: the drive is nearly full — delete the originals, then compress again");
    } else if c.run.stopping() {
        let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
        msg.push_str(&format!(" · stopped at {done} of {total}; Compress goes on from there"));
    }
    Some(msg)
}
