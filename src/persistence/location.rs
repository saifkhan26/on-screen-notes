//! Where the data folder is, and moving it to another folder or drive.
//!
//! The slides live in the OS's usual place (`paths::data_dir`) until the
//! user moves them (Settings → General → Data folder). The folder picked
//! is then named in `data-folder.txt`, which stays in the app's config
//! folder, outside the data, and is read once at start.
//!
//! Nothing here may lose a slide:
//!   * A move copies, then reads every file back and compares it byte for
//!     byte with the original. Only then is `data-folder.txt` written. The
//!     old folder is never changed; the user deletes it.
//!   * A move runs with the app closed (`--move-data`, `ui::data_move`),
//!     held apart from a running app by a lock file, so nothing is written
//!     to the old folder while it is copied.
//!   * A copy that did not finish is marked (`UNFINISHED`) and never
//!     opened as slides.
//!   * When the folder named is not there (its drive is unplugged, say),
//!     the app does not start: it would otherwise show no slides, and save
//!     that.

use crate::error::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// Names the data folder in use, when it is not the default one.
const POINTER: &str = "data-folder.txt";
/// Locked by every running app (shared) and by a move (alone).
const LOCK: &str = "in-use.lock";
/// In a folder a move is still copying into, or stopped copying into.
const UNFINISHED: &str = "UNFINISHED-COPY.txt";
/// The ending of a file still being copied.
const PART: &str = ".osn-part";
/// Made in a picked folder that has other things in it.
const SUBFOLDER: &str = "OnScreenNotes";

/// The folder `data-folder.txt` names, once `start` has found it there.
static CHOSEN: OnceLock<PathBuf> = OnceLock::new();

/// The data folder picked by the user, if they picked one. `None` until
/// `start` has run: only the app itself follows `data-folder.txt`, never
/// the tests.
pub fn chosen() -> Option<&'static PathBuf> {
    CHOSEN.get()
}

/// `OSN_DATA_DIR` names the data folder: `data-folder.txt` is not read,
/// and the folder cannot be moved from the settings.
pub fn set_by_env() -> bool {
    std::env::var_os("OSN_DATA_DIR").is_some_and(|d| !d.is_empty())
}

/// `OSN_HOME`, a scratch folder standing in for the app's own folders (the
/// default data folder and the config folder), to try a move out without
/// the user's slides.
fn home() -> Option<PathBuf> {
    std::env::var_os("OSN_HOME").filter(|d| !d.is_empty()).map(PathBuf::from)
}

fn project_dirs() -> Result<directories::ProjectDirs> {
    // A "qualifier.organization.application" tuple gives a stable path.
    // Pick a unique qualifier so we don't clash with another app of the
    // same name.
    directories::ProjectDirs::from("dev", "OnScreenNotes", "on-screen-notes")
        .ok_or_else(|| anyhow!("could not determine user config directory"))
}

/// The data folder until the user picks another.
pub fn default_dir() -> Result<PathBuf> {
    match home() {
        Some(h) => Ok(h.join("data")),
        None => Ok(project_dirs()?.data_dir().to_path_buf()),
    }
}

/// Where `data-folder.txt` and the lock file are, made if need be.
fn config_dir() -> Result<PathBuf> {
    let dir = match home() {
        Some(h) => h.join("config"),
        // Not `config_dir`: on macOS that is the data folder, which the
        // user may delete after a move.
        None => project_dirs()?.preference_dir().to_path_buf(),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// What `start` found.
#[derive(Debug, PartialEq)]
pub enum Start {
    /// The data folder is there, whichever it is.
    Ready,
    /// The folder picked is not there, or holds no slides.
    Missing(PathBuf),
}

/// Find the data folder. Run once, before anything is read or written.
pub fn start() -> Result<Start> {
    if set_by_env() {
        return Ok(Start::Ready);
    }
    Ok(match read_pointer(&config_dir()?.join(POINTER))? {
        None => Start::Ready,
        Some(dir) if holds_slides(&dir) => {
            let _ = CHOSEN.set(dir);
            Start::Ready
        }
        Some(dir) => Start::Missing(dir),
    })
}

/// The folder named in the file at `pointer`; `None` when there is no such
/// file. One that cannot be read, or names nothing, is an error: guessing
/// the default folder could open slides from before a move.
fn read_pointer(pointer: &Path) -> Result<Option<PathBuf>> {
    let text = match std::fs::read_to_string(pointer) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", pointer.display())),
    };
    // Notepad may have put a mark in front and a line end after it.
    let path = text.trim_start_matches('\u{feff}').trim();
    if path.is_empty() {
        bail!("{} names no folder", pointer.display());
    }
    Ok(Some(PathBuf::from(path)))
}

/// Use the data folder at `dir` from the next start on.
pub fn set_folder(dir: &Path) -> Result<()> {
    let text = dir.to_str().ok_or_else(|| anyhow!("{} has a name that can't be written down", dir.display()))?;
    super::atomic_write(&config_dir()?.join(POINTER), text.as_bytes())
}

/// `dir` is a data folder: it has slides in it, all of them.
pub fn holds_slides(dir: &Path) -> bool {
    dir.join("canvases").is_dir() && !dir.join(UNFINISHED).exists()
}

/// The data folder `picked` means: itself, or the `OnScreenNotes` in it.
pub fn slides_at(picked: &Path) -> Option<PathBuf> {
    [picked.to_path_buf(), picked.join(SUBFOLDER)].into_iter().find(|d| holds_slides(d))
}

// ---- One at a time -------------------------------------------------------

/// Held by a running app for as long as it runs, so no move starts.
/// `Ok(None)`: a move is running now.
pub fn hold_open() -> Result<Option<File>> {
    lock(File::try_lock_shared)
}

/// Held by a move. `Ok(None)`: the app is still open.
pub fn hold_for_move() -> Result<Option<File>> {
    lock(File::try_lock)
}

fn lock(how: fn(&File) -> std::result::Result<(), TryLockError>) -> Result<Option<File>> {
    let path = config_dir()?.join(LOCK);
    let file = File::options().read(true).write(true).create(true).truncate(false).open(&path).with_context(|| format!("opening {}", path.display()))?;
    match how(&file) {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

/// What to start the app again with, once it has closed (`main`).
static AGAIN: Mutex<Option<Vec<OsString>>> = Mutex::new(None);

/// Start the app again with `args` once it has closed.
pub fn start_again(args: Vec<OsString>) {
    *AGAIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(args);
}

/// The arguments `start_again` was given, if it was.
pub fn take_start_again() -> Option<Vec<OsString>> {
    AGAIN.lock().unwrap_or_else(|e| e.into_inner()).take()
}

// ---- Planning a move -----------------------------------------------------

/// What picking a folder for the data comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub to: PathBuf,
    pub how: How,
}

#[derive(Debug, Clone, PartialEq)]
pub enum How {
    /// Copy everything there: so many files and bytes.
    Copy { files: usize, bytes: u64 },
    /// It holds slides already: only open those from now on.
    Use { slides: usize },
}

/// What moving the data folder at `from` to the folder `picked` takes, or
/// why it cannot go there (for the user). Nothing is written.
pub fn plan(from: &Path, picked: &Path, free: impl Fn(&Path) -> Option<u64>) -> std::result::Result<Plan, String> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if picked.to_str().is_none() {
        return Err("That folder's name can't be written down. Pick another".into());
    }
    if same(from, picked) || same(from, &picked.join(SUBFOLDER)) {
        return Err("Your slides are kept there already".into());
    }
    if let (Ok(f), Ok(p)) = (from.canonicalize(), picked.canonicalize()) {
        if p.starts_with(&f) {
            return Err("That folder is inside the data folder itself. Pick another".into());
        }
    }
    if let Some(to) = slides_at(picked) {
        let slides = std::fs::read_dir(to.join("canvases")).map_or(0, |d| d.flatten().filter(|e| is_slide(&e.file_name().to_string_lossy())).count());
        return Ok(Plan { to, how: How::Use { slides } });
    }
    let sub = picked.join(SUBFOLDER);
    let empty = |d: &Path| std::fs::read_dir(d).is_ok_and(|mut d| d.next().is_none());
    let to = if [picked, &sub].iter().any(|d| d.join(UNFINISHED).exists()) {
        // A copy stopped part way: carry on with it.
        if picked.join(UNFINISHED).exists() { picked.to_path_buf() } else { sub }
    } else if empty(picked) {
        picked.to_path_buf()
    } else if !sub.exists() || empty(&sub) {
        sub
    } else {
        return Err(format!("{} has other things in it. Pick an empty folder", sub.display()));
    };
    let all = list(from).map_err(|e| format!("Couldn't read the data folder: {e:#}"))?;
    let bytes: u64 = all.files.iter().map(|e| e.len).sum();
    // What an unfinished copy already holds needs no more room.
    let there: u64 = if to.exists() { list(&to).map_or(0, |l| l.files.iter().map(|e| e.len).sum()) } else { 0 };
    let need = bytes.saturating_sub(there).saturating_add(SPARE);
    if let Some(free) = free(picked) {
        if free < need {
            let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
            return Err(format!("Not enough room there: {:.1} GB free, {:.1} GB needed", gb(free), gb(need)));
        }
    }
    Ok(Plan { to, how: How::Copy { files: all.files.len(), bytes } })
}

/// Room left over after a move, for new slides.
const SPARE: u64 = 512 << 20;

fn is_slide(name: &str) -> bool {
    name.strip_prefix("canvas_").and_then(|n| n.strip_suffix(".ron")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

// ---- Copying -------------------------------------------------------------

/// How far a move is, for its window, and the way to stop it.
#[derive(Default)]
pub struct Progress {
    /// Comparing the copy with the original, after copying.
    pub checking: AtomicBool,
    pub files: AtomicU64,
    pub of_files: AtomicU64,
    pub bytes: AtomicU64,
    pub of_bytes: AtomicU64,
    pub stop: AtomicBool,
}

impl Progress {
    fn begin(&self, checking: bool, files: u64, bytes: u64) {
        self.files.store(0, Relaxed);
        self.bytes.store(0, Relaxed);
        self.of_files.store(files, Relaxed);
        self.of_bytes.store(bytes, Relaxed);
        self.checking.store(checking, Relaxed);
    }

    fn one(&self, bytes: u64) {
        self.files.fetch_add(1, Relaxed);
        self.bytes.fetch_add(bytes, Relaxed);
    }
}

/// A file under the data folder, and what tells whether it changed.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    rel: PathBuf,
    len: u64,
    modified: SystemTime,
}

#[derive(Debug, Default)]
struct Listing {
    files: Vec<Entry>,
    dirs: Vec<PathBuf>,
}

/// Everything under `root`, leaving out this module's own files. Anything
/// that cannot be read is an error, never skipped.
fn list(root: &Path) -> Result<Listing> {
    let mut out = Listing::default();
    let mut todo = vec![PathBuf::new()];
    while let Some(dir) = todo.pop() {
        let at = root.join(&dir);
        for e in std::fs::read_dir(&at).with_context(|| format!("reading {}", at.display()))? {
            let e = e.with_context(|| format!("reading {}", at.display()))?;
            let rel = dir.join(e.file_name());
            if dir.as_os_str().is_empty() && [POINTER, LOCK, UNFINISHED].iter().any(|n| e.file_name() == *n) {
                continue;
            }
            // Through a link, to what it points at.
            let meta = std::fs::metadata(e.path()).with_context(|| format!("reading {}", e.path().display()))?;
            if meta.is_dir() {
                out.dirs.push(rel.clone());
                todo.push(rel);
            } else {
                let modified = meta.modified().with_context(|| format!("reading {}", e.path().display()))?;
                out.files.push(Entry { rel, len: meta.len(), modified });
            }
        }
    }
    Ok(out)
}

/// Copy the data folder `from` to `to`, which is empty, missing, or an
/// unfinished copy, and compare every file with its original. `Ok(false)`:
/// stopped (`Progress::stop`), leaving an unfinished copy. `from` is only
/// read. The app keeps using `from` until `set_folder`.
pub fn copy_data(from: &Path, to: &Path, p: &Progress) -> Result<bool> {
    let marker = to.join(UNFINISHED);
    std::fs::create_dir_all(to).with_context(|| format!("making {}", to.display()))?;
    if !marker.exists() {
        if std::fs::read_dir(to).with_context(|| format!("reading {}", to.display()))?.next().is_some() {
            bail!("{} is not empty", to.display());
        }
        std::fs::write(&marker, "On-Screen Notes was copying its slides here and has not finished.\r\nThey are still in use where they were. This folder can be deleted.\r\n")
            .with_context(|| format!("writing {}", marker.display()))?;
    }
    let mut checked: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
    // Again until the original is as it was when its copy was checked.
    // Once is enough unless something else writes there.
    for _ in 0..5 {
        let all = list(from)?;
        for d in all.dirs.iter().map(PathBuf::as_path).chain([Path::new("canvases")]) {
            let d = to.join(d);
            std::fs::create_dir_all(&d).with_context(|| format!("making {}", d.display()))?;
        }
        let left: Vec<&Entry> = all.files.iter().filter(|e| checked.get(&e.rel) != Some(&(e.len, e.modified))).collect();
        if left.is_empty() {
            remove_leftovers(to, &all)?;
            std::fs::remove_file(&marker).with_context(|| format!("removing {}", marker.display()))?;
            return Ok(true);
        }
        let bytes = left.iter().map(|e| e.len).sum();
        p.begin(false, left.len() as u64, bytes);
        for e in &left {
            if p.stop.load(Relaxed) {
                return Ok(false);
            }
            // There from a move that was stopped; still compared below.
            let there = std::fs::metadata(to.join(&e.rel)).is_ok_and(|m| m.len() == e.len && m.modified().is_ok_and(|t| t == e.modified));
            if !there {
                copy_file(&from.join(&e.rel), &to.join(&e.rel))?;
            }
            p.one(e.len);
        }
        p.begin(true, left.len() as u64, bytes);
        for e in &left {
            if p.stop.load(Relaxed) {
                return Ok(false);
            }
            let (a, b) = (from.join(&e.rel), to.join(&e.rel));
            if !same_bytes(&a, &b)? {
                copy_file(&a, &b)?;
                if !same_bytes(&a, &b)? {
                    bail!("the copy of {} differs from the original, twice: the drive may be failing", a.display());
                }
            }
            checked.insert(e.rel.clone(), (e.len, e.modified));
            p.one(e.len);
        }
    }
    bail!("the files in {} keep changing: is the app open somewhere else?", from.display())
}

/// Copy under another name first, so a file with its own name is whole.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let mut part = to.as_os_str().to_owned();
    part.push(PART);
    let part = PathBuf::from(part);
    std::fs::copy(from, &part).with_context(|| format!("copying {} to {}", from.display(), part.display()))?;
    std::fs::rename(&part, to).with_context(|| format!("renaming {}", part.display()))
}

/// Whether two files hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> Result<bool> {
    let open = |p: &Path| File::open(p).with_context(|| format!("reading {}", p.display()));
    let (mut fa, mut fb) = (open(a)?, open(b)?);
    const CHUNK: u64 = 1 << 20;
    let (mut ba, mut bb) = (Vec::with_capacity(CHUNK as usize), Vec::with_capacity(CHUNK as usize));
    loop {
        ba.clear();
        bb.clear();
        // `take` + `read_to_end` fills the chunk: a short one is the end.
        fa.by_ref().take(CHUNK).read_to_end(&mut ba).with_context(|| format!("reading {}", a.display()))?;
        fb.by_ref().take(CHUNK).read_to_end(&mut bb).with_context(|| format!("reading {}", b.display()))?;
        if ba != bb {
            return Ok(false);
        }
        if ba.is_empty() {
            return Ok(true);
        }
    }
}

/// Clear from a finished copy what an earlier, stopped one left: half
/// copied files, and slides deleted from the original since, which would
/// come back. (Pictures no slide uses go when the app next closes.)
fn remove_leftovers(to: &Path, original: &Listing) -> Result<()> {
    let keep: HashSet<&Path> = original.files.iter().map(|e| e.rel.as_path()).collect();
    for e in list(to)?.files {
        let part = e.rel.to_string_lossy().ends_with(PART);
        if !keep.contains(e.rel.as_path()) && (part || e.rel.starts_with("canvases")) {
            let path = to.join(&e.rel);
            std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder, removed when done.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("osn-location-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A small data folder in it.
        fn data(&self) -> PathBuf {
            let d = self.0.join("data");
            put(&d, "config.ron", b"(a: 1)");
            put(&d, "canvases/canvas_0.ron", b"first");
            put(&d, "canvases/canvas_1.ron", b"second");
            put(&d, "canvases/views.ron", b"[]");
            put(&d, "media/0123456789abcdef.png", &vec![7; (2 << 20) + 13]);
            put(&d, "media/empty.bin", b"");
            std::fs::create_dir_all(d.join("incoming")).unwrap();
            d
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Every file under `root` with its bytes.
    fn held(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut v: Vec<_> = list(root).unwrap().files.into_iter().map(|e| (e.rel.clone(), std::fs::read(root.join(&e.rel)).unwrap())).collect();
        v.sort();
        v
    }

    #[test]
    fn a_move_copies_everything_and_leaves_the_original() {
        let s = Scratch::new("copy");
        let (from, to) = (s.data(), s.0.join("new"));
        let before = held(&from);
        let p = Progress::default();
        assert!(copy_data(&from, &to, &p).unwrap());
        assert_eq!(held(&to), before);
        assert_eq!(held(&from), before);
        assert!(to.join("incoming").is_dir());
        assert!(holds_slides(&to), "the mark of an unfinished copy is gone");
        assert_eq!((p.files.load(Relaxed), p.bytes.load(Relaxed)), (p.of_files.load(Relaxed), p.of_bytes.load(Relaxed)));
    }

    #[test]
    fn a_stopped_copy_is_never_opened_and_can_be_carried_on() {
        let s = Scratch::new("stop");
        let (from, to) = (s.data(), s.0.join("new"));
        let p = Progress::default();
        p.stop.store(true, Relaxed);
        assert!(!copy_data(&from, &to, &p).unwrap());
        assert!(to.join("canvases").is_dir() && !holds_slides(&to));
        assert_eq!(slides_at(&to), None);
        // What the stopped copy left: a damaged file that looks right by
        // its size and time, a half copied one, and a slide that is
        // deleted before the move is tried again.
        let first = std::fs::metadata(from.join("canvases/canvas_0.ron")).unwrap().modified().unwrap();
        put(&to, "canvases/canvas_0.ron", b"fi?st");
        File::options().write(true).open(to.join("canvases/canvas_0.ron")).unwrap().set_modified(first).unwrap();
        put(&to, "media/0123456789abcdef.png.osn-part", b"7");
        put(&to, "canvases/canvas_2.ron", b"deleted since");
        assert!(matches!(plan(&from, &to, |_| None), Ok(Plan { how: How::Copy { files: 6, .. }, .. })));
        assert!(copy_data(&from, &to, &Progress::default()).unwrap());
        assert_eq!(held(&to), held(&from));
        assert!(holds_slides(&to));
    }

    #[test]
    fn a_folder_with_other_things_in_it_is_never_copied_into() {
        let s = Scratch::new("full");
        let (from, to) = (s.data(), s.0.join("new"));
        put(&to, "mine.txt", b"keep");
        assert!(copy_data(&from, &to, &Progress::default()).is_err());
        assert_eq!(held(&to), [(PathBuf::from("mine.txt"), b"keep".to_vec())]);
    }

    #[test]
    fn a_picked_folder_comes_to_a_copy_a_switch_or_a_no() {
        let s = Scratch::new("plan");
        let from = s.data();
        let plenty = |_: &Path| Some(u64::MAX);
        let copy = |to: PathBuf| Plan { to, how: How::Copy { files: 6, bytes: (2 << 20) + 13 + 6 + 5 + 6 + 2 } };
        // Empty: right in it. Other things in it: a folder of its own.
        let empty = s.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(plan(&from, &empty, plenty), Ok(copy(empty.clone())));
        let drive = s.0.join("drive");
        put(&drive, "Models/a.bin", b"x");
        assert_eq!(plan(&from, &drive, plenty), Ok(copy(drive.join(SUBFOLDER))));
        put(&drive, "OnScreenNotes/other.txt", b"x");
        assert!(plan(&from, &drive, plenty).is_err());
        // Too little room.
        assert!(plan(&from, &empty, |_| Some(1 << 20)).unwrap_err().contains("room"));
        // Where the slides are, or inside it.
        assert!(plan(&from, &from, plenty).is_err());
        assert!(plan(&from, &from.join("incoming"), plenty).is_err());
        // Slides there already, in it or in its own folder: used as they
        // are.
        let other = s.0.join("other");
        put(&other, "OnScreenNotes/canvases/canvas_0.ron", b"x");
        put(&other, "OnScreenNotes/canvases/pins.ron", b"x");
        let there = other.join(SUBFOLDER);
        let switch = Ok(Plan { to: there.clone(), how: How::Use { slides: 1 } });
        assert_eq!(plan(&from, &other, plenty), switch);
        assert_eq!(plan(&from, &there, plenty), switch);
        // Nothing was written by asking.
        assert_eq!(held(&empty), []);
    }

    #[test]
    fn the_folder_named_is_read_back_and_never_guessed() {
        let s = Scratch::new("pointer");
        let file = s.0.join(POINTER);
        assert_eq!(read_pointer(&file).unwrap(), None);
        std::fs::write(&file, "\u{feff}E:\\On Screen Notes\r\n").unwrap();
        assert_eq!(read_pointer(&file).unwrap(), Some(PathBuf::from("E:\\On Screen Notes")));
        std::fs::write(&file, " \r\n").unwrap();
        assert!(read_pointer(&file).is_err());
    }
}
