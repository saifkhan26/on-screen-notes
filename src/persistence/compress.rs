//! Pictures in the media folder made smaller without changing a pixel.
//!
//! A PNG the app stored is saved again as lossless WebP, about 40 %
//! smaller. The file keeps its name: slides, the undo history and the
//! picture index know pictures by name, and the app reads every picture by
//! its bytes, not its extension (`media_files::open_image`), so nothing
//! else changes. Only PNGs are touched. JPGs, GIFs, videos and pictures
//! already WebP stay as they are, and so does a PNG the WebP would not
//! shrink or could not hold exactly (16 bits a channel).
//!
//! Nothing is written over in place. For each file the WebP is made in
//! memory and decoded again, and it goes on only when every pixel is the
//! PNG's. It is written beside the PNG under a temporary name and read back
//! to check the disk holds those very bytes. The PNG is kept in
//! `media-originals`, as a hard link (the same bytes on the disk under a
//! second name, so keeping it costs no copy), and then the WebP is renamed
//! over the PNG's name in one step. A crash at any point leaves the PNG or
//! the checked WebP under the name, never neither; a temporary file left
//! behind is removed by the next run.
//!
//! The originals stay until the user deletes them (`delete_originals`),
//! which is when the space comes free, or puts them back
//! (`restore_originals`).

use crate::error::{bail, Context, Result};
use crate::persistence::media_files;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The folder beside the media folder holding the PNGs that were
/// compressed, until they are deleted or put back.
pub const ORIGINALS: &str = "media-originals";

/// The end of a WebP's name while it is checked, before it takes the PNG's.
/// It starts with a dot too, so it is no media name: nothing sweeps,
/// renames or reads it.
const TMP_SUFFIX: &str = ".webp-tmp";

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// A file written less than this long ago is left for the next run: it may
/// be on its way in.
const SETTLE: Duration = Duration::from_secs(60);

/// Space left free on the drive while a run goes: it stops before less.
const KEEP_FREE: u64 = 2 << 30;

/// The originals folder for the media folder `media`: beside it.
pub fn originals_dir(media: &Path) -> PathBuf {
    media.parent().unwrap_or(media).join(ORIGINALS)
}

/// What became of one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Now WebP: its size before and after.
    Compressed { before: u64, after: u64 },
    /// Left as it is.
    Kept(Kept),
}

/// Why a file was left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Not a PNG: a JPG, GIF, video, or a picture already WebP.
    NotPng,
    /// 16 bits a channel, which WebP cannot hold.
    Deep,
    /// The WebP would not be smaller.
    NotSmaller,
    /// The WebP did not decode to the very same pixels.
    Differs,
}

/// Compress the PNG at `path` (in the media folder), keeping the PNG in
/// `originals`. An error leaves the PNG where it was.
pub fn compress_file(path: &Path, originals: &Path) -> Result<Outcome> {
    let png = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if !png.starts_with(&PNG_SIGNATURE) {
        return Ok(Outcome::Kept(Kept::NotPng));
    }
    let img = image::load_from_memory_with_format(&png, ImageFormat::Png).context("decoding the PNG")?;
    use image::ColorType as C;
    if !matches!(img.color(), C::L8 | C::La8 | C::Rgb8 | C::Rgba8) {
        return Ok(Outcome::Kept(Kept::Deep));
    }
    let (w, h) = (img.width(), img.height());
    // Grey widens to RGB, which loses nothing; the app reads every picture
    // as RGBA anyway.
    let alpha = img.color().has_alpha();
    let pixels = if alpha { img.to_rgba8().into_raw() } else { img.to_rgb8().into_raw() };
    drop(img);
    let kind = if alpha { ExtendedColorType::Rgba8 } else { ExtendedColorType::Rgb8 };
    let mut webp = Vec::new();
    WebPEncoder::new_lossless(&mut webp).write_image(&pixels, w, h, kind).context("encoding the WebP")?;
    if webp.len() >= png.len() {
        return Ok(Outcome::Kept(Kept::NotSmaller));
    }
    let back = image::load_from_memory_with_format(&webp, ImageFormat::WebP).context("decoding the WebP")?;
    let same = back.width() == w
        && back.height() == h
        && if alpha { back.into_rgba8().into_raw() == pixels } else { back.into_rgb8().into_raw() == pixels };
    drop(pixels);
    if !same {
        log::warn!("{}: its WebP did not decode to the same pixels; left as PNG", path.display());
        return Ok(Outcome::Kept(Kept::Differs));
    }

    let name = path.file_name().context("a media file has a name")?.to_string_lossy().into_owned();
    let tmp = path.with_file_name(format!(".{name}{TMP_SUFFIX}"));
    write_checked(&tmp, &webp)?;
    let swapped = keep_original(path, &originals.join(&name), &png).and_then(|()| {
        // One step: the name goes from the PNG to the WebP.
        std::fs::rename(&tmp, path).with_context(|| format!("putting the WebP in place of {}", path.display()))
    });
    if let Err(e) = swapped {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(Outcome::Compressed { before: png.len() as u64, after: webp.len() as u64 })
}

/// Write `bytes` to `path`, flushed to the disk, and read them back: the
/// file holds those very bytes, or this fails and removes it.
fn write_checked(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(path)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    let ok = written.is_ok() && std::fs::read(path).is_ok_and(|b| b == bytes);
    if !ok {
        let _ = std::fs::remove_file(path);
        match written {
            Err(e) => return Err(e).with_context(|| format!("writing {}", path.display())),
            Ok(()) => bail!("{} did not read back as written", path.display()),
        }
    }
    Ok(())
}

/// Keep the PNG at `path` as `kept`: a hard link, or where the drive has
/// none, a copy checked against `png`. One there already (a run cut
/// short) must hold the same bytes: names are the contents' hash.
fn keep_original(path: &Path, kept: &Path, png: &[u8]) -> Result<()> {
    if kept.exists() {
        if std::fs::read(kept).is_ok_and(|b| b == png) {
            return Ok(());
        }
        bail!("{} is there already and holds another file", kept.display());
    }
    std::fs::create_dir_all(kept.parent().unwrap_or(kept)).with_context(|| format!("making {}", kept.display()))?;
    if std::fs::hard_link(path, kept).is_ok() {
        return Ok(());
    }
    write_checked(kept, png)
}

/// The files in `media` a run compresses: the app's own picture files
/// named `.png` whose bytes are still a PNG, with their sizes. A file
/// written in the last minute waits for the next run. Temporary files a
/// run cut short left behind are removed.
pub fn pending(media: &Path) -> Vec<(PathBuf, u64)> {
    use std::io::Read;
    let Ok(entries) = std::fs::read_dir(media) else { return Vec::new() };
    let now = std::time::SystemTime::now();
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(TMP_SUFFIX) {
            let _ = std::fs::remove_file(e.path());
            continue;
        }
        if !media_files::known_as(&name).is_some_and(|n| n.ends_with(".png")) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let settled = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age >= SETTLE);
        if !meta.is_file() || !settled {
            continue;
        }
        let mut head = [0u8; 8];
        let is_png = std::fs::File::open(e.path()).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == PNG_SIGNATURE;
        if is_png {
            out.push((e.path(), meta.len()));
        }
    }
    out
}

/// How many originals are kept, and their bytes.
pub fn originals(media: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(originals_dir(media)) else { return (0, 0) };
    entries
        .flatten()
        .filter(|e| media_files::known_as(&e.file_name().to_string_lossy()).is_some())
        .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()))
        .fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
}

/// What `delete_originals` did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Deleted {
    pub files: usize,
    pub bytes: u64,
    /// Originals kept: their picture is no longer in the media folder, or
    /// is not the same size there.
    pub kept: usize,
}

/// Delete the kept originals whose compressed picture is in the media
/// folder, the same size in pixels. The space comes free.
pub fn delete_originals(media: &Path) -> Deleted {
    let dir = originals_dir(media);
    let mut done = Deleted::default();
    let Ok(entries) = std::fs::read_dir(&dir) else { return done };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(known) = media_files::known_as(&name) else { continue };
        let now = media_files::path(media, &known);
        let same = now.is_file() && size_of(&now).is_some() && size_of(&now) == size_of(&e.path());
        if !same {
            done.kept += 1;
            continue;
        }
        let bytes = e.metadata().map_or(0, |m| m.len());
        match std::fs::remove_file(e.path()) {
            Ok(()) => {
                done.files += 1;
                done.bytes += bytes;
            }
            Err(err) => {
                log::warn!("could not delete the original {}: {err}", e.path().display());
                done.kept += 1;
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
    done
}

/// A picture file's size in pixels, from its header.
fn size_of(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

/// What `restore_originals` did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Restored {
    pub files: usize,
    pub failed: usize,
}

/// Put every kept original back in the media folder, in place of its
/// compressed copy.
pub fn restore_originals(media: &Path) -> Restored {
    let dir = originals_dir(media);
    let mut done = Restored::default();
    let Ok(entries) = std::fs::read_dir(&dir) else { return done };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(known) = media_files::known_as(&name) else { continue };
        // Under the name the compressed copy has now, hidden or not.
        let now = media_files::path(media, &known);
        let to = if now.is_file() { now } else { media.join(&name) };
        match std::fs::rename(e.path(), &to) {
            Ok(()) => done.files += 1,
            Err(err) => {
                log::warn!("could not put back {}: {err}", e.path().display());
                done.failed += 1;
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
    done
}

/// How far a run has got. Read by the UI as it goes.
#[derive(Debug, Default)]
pub struct Progress {
    /// Files to do; known once they are listed.
    pub total: AtomicUsize,
    pub listed: AtomicBool,
    /// Files done, whatever became of them.
    pub done: AtomicUsize,
    pub compressed: AtomicUsize,
    /// Left as PNG: not smaller, 16-bit, or failed the check.
    pub kept: AtomicUsize,
    /// Could not be read or written; left as they were.
    pub failed: AtomicUsize,
    /// Bytes of the compressed files before and after.
    pub before: AtomicU64,
    pub after: AtomicU64,
    /// Stopped short: the drive was getting full.
    pub out_of_space: AtomicBool,
    pub finished: AtomicBool,
}

/// A run over the media folder, on its own threads. Stopping it, or the
/// app closing mid-file, leaves every file whole (see the module notes).
pub struct Run {
    pub progress: Arc<Progress>,
    stop: Arc<AtomicBool>,
}

impl Run {
    /// Compress every file `pending` lists in `media`, `workers` at a
    /// time, decoding at most about `memory` bytes of pixels at once.
    pub fn start(media: PathBuf, workers: usize, memory: u64) -> Run {
        let progress = Arc::new(Progress::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (Arc::clone(&progress), Arc::clone(&stop));
        let spawned = std::thread::Builder::new().name("osn-compress".into()).spawn(move || {
            run(&media, workers.max(1), memory, &p, &s);
            p.finished.store(true, Ordering::Release);
        });
        if let Err(e) = spawned {
            log::warn!("could not start compressing pictures: {e}");
            progress.listed.store(true, Ordering::Release);
            progress.finished.store(true, Ordering::Release);
        }
        Run { progress, stop }
    }

    /// Stop after the files under way.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        self.progress.finished.load(Ordering::Acquire)
    }
}

fn run(media: &Path, workers: usize, memory: u64, p: &Progress, stop: &AtomicBool) {
    let originals = originals_dir(media);
    let mut files = pending(media);
    // Big ones first: the run's end is not one huge file on one thread.
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    p.total.store(files.len(), Ordering::Release);
    p.listed.store(true, Ordering::Release);
    let started = std::time::Instant::now();
    let queue = Mutex::new(files.into_iter());
    let budget = Budget::new(memory);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Some((path, len)) = lock(&queue).next() else { break };
                // The WebP, at worst as big as the PNG, and room to spare.
                if crate::platform::free_bytes(media).is_some_and(|free| free < len + KEEP_FREE) {
                    p.out_of_space.store(true, Ordering::Release);
                    stop.store(true, Ordering::Release);
                    break;
                }
                // The PNG decoded, its pixels and the WebP decoded again.
                let cost = size_of(&path).map_or(len.saturating_mul(4), |(w, h)| u64::from(w) * u64::from(h) * 4 * 3);
                let held = budget.take(cost);
                let outcome = compress_file(&path, &originals);
                budget.give(held);
                match outcome {
                    Ok(Outcome::Compressed { before, after }) => {
                        p.compressed.fetch_add(1, Ordering::Relaxed);
                        p.before.fetch_add(before, Ordering::Relaxed);
                        p.after.fetch_add(after, Ordering::Relaxed);
                    }
                    Ok(Outcome::Kept(Kept::NotPng)) => {}
                    Ok(Outcome::Kept(_)) => {
                        p.kept.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => {
                        log::warn!("compressing {}: {e:#}", path.display());
                        p.failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
                p.done.fetch_add(1, Ordering::Release);
            });
        }
    });
    let (before, after) = (p.before.load(Ordering::Relaxed), p.after.load(Ordering::Relaxed));
    crate::perf::line(format!(
        "compressed {} pictures in {:.1} s: {:.1} -> {:.1} MB; {} kept as PNG, {} failed",
        p.compressed.load(Ordering::Relaxed),
        started.elapsed().as_secs_f64(),
        before as f64 / 1e6,
        after as f64 / 1e6,
        p.kept.load(Ordering::Relaxed),
        p.failed.load(Ordering::Relaxed),
    ));
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Bytes of pixels the workers may hold at once. One file bigger than all
/// of it still goes, alone.
struct Budget {
    total: u64,
    left: Mutex<u64>,
    freed: Condvar,
}

impl Budget {
    fn new(total: u64) -> Self {
        Budget { total, left: Mutex::new(total), freed: Condvar::new() }
    }

    fn take(&self, want: u64) -> u64 {
        let want = want.min(self.total);
        let mut left = lock(&self.left);
        while *left < want {
            left = self.freed.wait(left).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *left -= want;
        want
    }

    fn give(&self, n: u64) {
        *lock(&self.left) += n;
        self.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("osn-compress-{}-{name}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("media")).unwrap();
            Self(dir)
        }

        fn media(&self) -> PathBuf {
            self.0.join("media")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A picture with detail and a soft alpha edge, as a PNG the way the
    /// app writes them.
    fn picture(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            let a = if alpha { ((x * 255) / w.max(1)) as u8 } else { 255 };
            image::Rgba([(x * 7 + y) as u8, (y * 3) as u8, ((x ^ y) * 5) as u8, a])
        });
        let mut out = Vec::new();
        let img = if alpha { image::DynamicImage::ImageRgba8(img) } else { image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img).to_rgb8()) };
        img.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    fn pixels(path: &Path) -> Vec<u8> {
        media_files::open_image(path).unwrap().to_rgba8().into_raw()
    }

    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
    }

    #[test]
    fn a_png_becomes_a_smaller_webp_with_every_pixel_and_the_png_is_kept() {
        let dir = TempDir::new("one");
        for (name, alpha) in [("0123456789abcdef.png", true), ("1123456789abcdef.png", false)] {
            let png = picture(300, 200, alpha);
            let path = dir.media().join(name);
            std::fs::write(&path, &png).unwrap();
            let before = pixels(&path);
            let originals = originals_dir(&dir.media());
            let Outcome::Compressed { before: b, after } = compress_file(&path, &originals).unwrap() else { panic!("not compressed") };
            assert_eq!(b, png.len() as u64);
            assert!(after < b);
            assert_eq!(image::guess_format(&std::fs::read(&path).unwrap()).unwrap(), ImageFormat::WebP, "the name now holds a WebP");
            assert_eq!(pixels(&path), before, "every pixel the same, alpha too");
            assert_eq!(std::fs::read(originals.join(name)).unwrap(), png, "the PNG kept, byte for byte");
            // Done already: a second run leaves it.
            assert_eq!(compress_file(&path, &originals).unwrap(), Outcome::Kept(Kept::NotPng));
        }
        let names: Vec<_> = std::fs::read_dir(dir.media()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 2, "no temporary file left");
    }

    #[test]
    fn only_settled_pngs_are_listed_and_leftovers_go() {
        let dir = TempDir::new("pending");
        let m = dir.media();
        let png = picture(40, 30, true);
        std::fs::write(m.join("0000000000000001.png"), &png).unwrap();
        std::fs::write(m.join("0000000000000002.png"), &png).unwrap(); // just written
        std::fs::write(m.join("0000000000000003.jpg"), b"\xFF\xD8\xFF jpeg").unwrap();
        std::fs::write(m.join("0000000000000004.png"), b"RIFF....WEBP").unwrap(); // done before
        std::fs::write(m.join(media_files::hidden_name("0000000000000005.png").unwrap()), &png).unwrap();
        std::fs::write(m.join("notes.png"), &png).unwrap(); // not the app's
        std::fs::write(m.join(".0000000000000001.png.webp-tmp"), b"half").unwrap();
        for n in ["0000000000000001.png", "0000000000000003.jpg", "0000000000000004.png", "notes.png"] {
            age(&m.join(n));
        }
        age(&m.join(media_files::hidden_name("0000000000000005.png").unwrap()));
        let mut got: Vec<String> = pending(&m).into_iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        got.sort();
        assert_eq!(got, ["0000000000000001.png".to_string(), media_files::hidden_name("0000000000000005.png").unwrap()]);
        assert!(!m.join(".0000000000000001.png.webp-tmp").exists(), "a run cut short leaves nothing behind for long");
    }

    #[test]
    fn originals_are_put_back_or_deleted_only_beside_their_picture() {
        let dir = TempDir::new("originals");
        let m = dir.media();
        let names = ["000000000000000a.png", "000000000000000b.png", "000000000000000c.png"];
        let pngs: Vec<Vec<u8>> = (0..3).map(|i| picture(64 + i * 8, 48, true)).collect();
        for (n, png) in names.iter().zip(&pngs) {
            std::fs::write(m.join(n), png).unwrap();
            compress_file(&m.join(n), &originals_dir(&m)).unwrap();
        }
        assert_eq!(originals(&m).0, 3);
        // One picture since swept from the media folder: its original stays.
        std::fs::remove_file(m.join(names[2])).unwrap();
        // Put back: the PNGs return under their names.
        let r = restore_originals(&m);
        assert_eq!(r, Restored { files: 3, failed: 0 });
        for (n, png) in names.iter().zip(&pngs) {
            assert_eq!(&std::fs::read(m.join(n)).unwrap(), png);
        }
        assert!(!originals_dir(&m).exists());

        // Compressed again; this time the originals are deleted.
        for n in &names {
            compress_file(&m.join(n), &originals_dir(&m)).unwrap();
        }
        std::fs::remove_file(m.join(names[2])).unwrap();
        let shown: Vec<Vec<u8>> = names[..2].iter().map(|n| pixels(&m.join(n))).collect();
        let d = delete_originals(&m);
        assert_eq!((d.files, d.kept), (2, 1), "the one whose picture is gone is kept");
        assert!(d.bytes > 0);
        for (n, px) in names[..2].iter().zip(&shown) {
            assert_eq!(&pixels(&m.join(n)), px, "the pictures stay as they were");
        }
        assert!(originals_dir(&m).join(names[2]).exists());
    }

    #[test]
    fn a_run_compresses_the_folder_and_says_how_far_it_got() {
        let dir = TempDir::new("run");
        let m = dir.media();
        for i in 0..6u32 {
            let p = m.join(format!("{i:016x}.png"));
            std::fs::write(&p, picture(100 + i * 10, 80, i % 2 == 0)).unwrap();
            age(&p);
        }
        let run = Run::start(m.clone(), 3, 64 << 20);
        let t = std::time::Instant::now();
        while !run.finished() {
            assert!(t.elapsed() < Duration::from_secs(60), "the run never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        let p = &run.progress;
        assert_eq!((p.total.load(Ordering::Relaxed), p.done.load(Ordering::Relaxed), p.compressed.load(Ordering::Relaxed)), (6, 6, 6));
        assert!(p.after.load(Ordering::Relaxed) < p.before.load(Ordering::Relaxed));
        assert_eq!(originals(&m).0, 6);
        assert!(pending(&m).is_empty(), "nothing left to do");
    }

    #[test]
    fn the_memory_budget_lets_a_big_file_through_alone() {
        let b = Budget::new(100);
        let held = b.take(1_000);
        assert_eq!(held, 100, "bigger than the budget: takes all of it");
        b.give(held);
        let a = b.take(60);
        let c = b.take(40);
        b.give(a);
        b.give(c);
        assert_eq!(*lock(&b.left), 100);
    }
}
