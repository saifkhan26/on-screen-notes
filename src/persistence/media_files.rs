//! Where a media file is on disk.
//!
//! Slides name their media files `<16 hex digits>.<ext>`: a hash of the
//! contents and the kind of file. With "Hide media files" on
//! (`AppConfig::hide_media_files`) the file on disk goes by a hidden name
//! instead: the same hash, then the extension's letters as hex, with no
//! dot. `0123456789abcdef.png` is kept as `0123456789abcdef706e67`.
//! Explorer then knows no file type for it, so it shows no preview and
//! opens nothing on a double-click, and the media folder itself is hidden.
//! The app reads the format from the bytes, as ffmpeg does.
//!
//! Only the name on disk changes. The bytes, and every name the slides,
//! the undo history, the picture index and the picture sources keep, stay
//! as they were, so turning it off again gives back exactly what was there.
//!
//! Files are renamed in one place only, `tidy`, at startup, before anything
//! reads a media file: a file never changes its name while the app runs.
//! While it runs, the setting decides only the name a new file gets. Every
//! reader finds a file by either name (`path`), so a folder holding both
//! kinds (the setting just changed, another copy of the app was open, an
//! older build wrote one) still works.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether new media files get hidden names: the setting, as the app
/// last saw it.
static HIDE: AtomicBool = AtomicBool::new(false);

/// Give new media files hidden names (`true`) or their usual ones.
pub fn set_hidden(on: bool) {
    HIDE.store(on, Ordering::Relaxed);
}

/// Whether new media files get hidden names.
pub fn hidden() -> bool {
    HIDE.load(Ordering::Relaxed)
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// Whether `name` is one of the app's own media file names: 16 lowercase
/// hex digits (a hash of the contents) and an extension. Nothing else in
/// the folder is ever swept or renamed.
pub fn is_app_media_name(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    stem.len() == 16
        && stem.bytes().all(is_lower_hex)
        && (1..=5).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The hidden name of the media file the slides call `name`. `None` for a
/// name that is not one of the app's media names: such a file keeps its
/// name.
pub fn hidden_name(name: &str) -> Option<String> {
    if !is_app_media_name(name) {
        return None;
    }
    let (stem, ext) = name.split_once('.')?;
    let mut out = String::with_capacity(stem.len() + 2 * ext.len());
    out.push_str(stem);
    for b in ext.bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    Some(out)
}

/// The name the slides know a hidden file by. `None` for any name
/// `hidden_name` does not make.
pub fn usual_name(hidden: &str) -> Option<String> {
    let len = hidden.len();
    if !(18..=26).contains(&len) || len % 2 != 0 || !hidden.bytes().all(is_lower_hex) {
        return None;
    }
    let (stem, code) = hidden.split_at(16);
    let ext = (0..code.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&code[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let name = format!("{stem}.{}", String::from_utf8(ext).ok()?);
    // Only what `hidden_name` makes, so the two always agree.
    (hidden_name(&name).as_deref() == Some(hidden)).then_some(name)
}

/// The name the slides know the file `file_name` in the media folder by:
/// its own for a usual name, the usual one for a hidden one, `None` for
/// anything else (half-written files, files the app did not make).
pub fn known_as(file_name: &str) -> Option<String> {
    if is_app_media_name(file_name) {
        Some(file_name.to_string())
    } else {
        usual_name(file_name)
    }
}

/// Where the file the slides call `name` is in `dir`: under its usual name
/// or its hidden one, whichever is there. The usual one when both are, or
/// neither (then the caller's error names the file as the slides do).
pub fn path(dir: &Path, name: &str) -> PathBuf {
    let usual = dir.join(name);
    if let Some(hidden) = hidden_name(name) {
        if !usual.exists() {
            let hidden = dir.join(hidden);
            if hidden.exists() {
                return hidden;
            }
        }
    }
    usual
}

/// Whether the file the slides call `name` is in `dir`, by either name.
pub fn is_file(dir: &Path, name: &str) -> bool {
    path(dir, name).is_file()
}

/// Every path in `dir` the file the slides call `name` can be at: its
/// usual one, then its hidden one.
pub fn paths(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut v = vec![dir.join(name)];
    v.extend(hidden_name(name).map(|h| dir.join(h)));
    v
}

/// Where a new file the slides will call `name` goes in `dir`: under its
/// hidden name when `hide` (the setting, `hidden()`, passed in so tests
/// need not change the global one the tests alongside them read).
pub fn new_path_as(dir: &Path, name: &str, hide: bool) -> PathBuf {
    match hidden_name(name).filter(|_| hide) {
        Some(h) => dir.join(h),
        None => dir.join(name),
    }
}

/// Decode a picture file whatever its name says: the format comes from
/// its first bytes, as a hidden name has no extension to go by.
/// (`image::open` goes by the extension alone.)
pub fn open_image(path: &Path) -> image::ImageResult<image::DynamicImage> {
    image::ImageReader::open(path)?.with_guessed_format()?.decode()
}

/// What `tidy` did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tidied {
    /// Files given the name the setting wants.
    pub renamed: usize,
    /// Files that keep the other name: the name was taken (the same
    /// picture kept under both, written by an older build), or the
    /// rename failed (open in another program). Both names are found.
    pub left: usize,
}

/// Give every one of the app's media files in `dir` the name the setting
/// wants (hidden names when `hide`, usual ones when not), and hide or show
/// the folder itself. Only ever renames: no file is written or deleted,
/// and a name already taken is never replaced.
///
/// Called once, at startup, before anything reads a media file, and only
/// when no other copy of the app has the folder open (`main`).
pub fn tidy(dir: &Path, hide: bool) -> Tidied {
    let mut done = Tidied::default();
    let Ok(entries) = std::fs::read_dir(dir) else { return done };
    // Listed first: renaming while reading the folder could list a
    // renamed file again.
    let names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    for name in names {
        let target = if hide { hidden_name(&name) } else { usual_name(&name) };
        let Some(target) = target else { continue };
        let (from, to) = (dir.join(&name), dir.join(&target));
        if to.exists() {
            log::warn!("media file {name} keeps its name: {target} is there too");
            done.left += 1;
            continue;
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => done.renamed += 1,
            Err(e) => {
                log::warn!("could not rename media file {name} to {target}: {e}");
                done.left += 1;
            }
        }
    }
    set_folder_hidden(dir, hide);
    done
}

/// Give `dir` the Hidden attribute, or take it away. Explorer leaves hidden
/// folders out unless "Hidden items" is ticked.
#[cfg(target_os = "windows")]
fn set_folder_hidden(dir: &Path, hide: bool) {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_FLAGS_AND_ATTRIBUTES};
    const HIDDEN: u32 = 0x2;
    const DIRECTORY: u32 = 0x10;
    const NORMAL: u32 = 0x80;
    let Ok(meta) = std::fs::metadata(dir) else { return };
    let was = meta.file_attributes();
    let mut now = if hide { was | HIDDEN } else { was & !HIDDEN };
    if now == was {
        return;
    }
    // Not one SetFileAttributes sets; with nothing else left, it asks
    // for NORMAL.
    now &= !DIRECTORY;
    if now == 0 {
        now = NORMAL;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call.
    if let Err(e) = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(now)) } {
        log::warn!("could not {} the media folder {}: {e}", if hide { "hide" } else { "show" }, dir.display());
    }
}

#[cfg(not(target_os = "windows"))]
fn set_folder_hidden(_dir: &Path, _hide: bool) {}

/// Whether `dir` has the Hidden attribute.
#[cfg(all(test, target_os = "windows"))]
fn folder_is_hidden(dir: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::metadata(dir).is_ok_and(|m| m.file_attributes() & 0x2 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("osn-media-files-{}-{name}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn files(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            set_folder_hidden(&self.0, false);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PNG: &str = "0123456789abcdef.png";

    #[test]
    fn a_hidden_name_has_no_dot_and_gives_the_usual_one_back() {
        assert_eq!(hidden_name(PNG).as_deref(), Some("0123456789abcdef706e67"));
        assert_eq!(hidden_name("00000000000000ff.jpg").as_deref(), Some("00000000000000ff6a7067"));
        for name in [PNG, "fedcba9876543210.jpeg", "0000000000000000.mp4", "1111111111111111.webm", "2222222222222222.GIF", "3333333333333333.b"] {
            let h = hidden_name(name).unwrap();
            assert!(!h.contains('.'), "{h}");
            assert!(!is_app_media_name(&h), "a hidden name is never taken for a usual one: {h}");
            assert_eq!(usual_name(&h).as_deref(), Some(name));
            assert_eq!(known_as(&h).as_deref(), Some(name));
            assert_eq!(known_as(name).as_deref(), Some(name));
        }
    }

    #[test]
    fn other_names_are_left_alone() {
        for name in ["notes.txt", ".store-12-0.tmp", ".import-3-1.tmp", "0123456789ABCDEF.png", "0123456789abcde.png", "0123456789abcdef.toolong", "0123456789abcdef.p-g", "desktop.ini", ""] {
            assert_eq!(hidden_name(name), None, "{name}");
            assert_eq!(known_as(name), None, "{name}");
        }
        for name in ["0123456789abcdef", "0123456789abcdef7", "0123456789abcdef2e", "0123456789abcdef706e6", "0123456789abcdefzz", "0123456789ABCDEF706e67", "0123456789abcdef706e67706e67706e67", "desktop"] {
            assert_eq!(usual_name(name), None, "{name}");
            assert_eq!(known_as(name), None, "{name}");
        }
    }

    #[test]
    fn a_file_is_found_by_either_name() {
        let dir = TempDir::new("find");
        let d = &dir.0;
        assert_eq!(path(d, PNG), d.join(PNG), "neither there: the usual name");
        assert!(!is_file(d, PNG));
        std::fs::write(d.join("0123456789abcdef706e67"), b"hidden").unwrap();
        assert_eq!(path(d, PNG), d.join("0123456789abcdef706e67"));
        assert!(is_file(d, PNG));
        std::fs::write(d.join(PNG), b"usual").unwrap();
        assert_eq!(path(d, PNG), d.join(PNG), "both there: the usual one");
        assert_eq!(paths(d, PNG), vec![d.join(PNG), d.join("0123456789abcdef706e67")]);
        assert_eq!(path(d, "x.txt"), d.join("x.txt"));
        assert_eq!(paths(d, "x.txt"), vec![d.join("x.txt")]);
    }

    #[test]
    fn new_files_take_the_name_the_setting_says() {
        let d = Path::new("m");
        assert_eq!(new_path_as(d, PNG, false), d.join(PNG));
        assert_eq!(new_path_as(d, PNG, true), d.join("0123456789abcdef706e67"));
        assert_eq!(new_path_as(d, "x.txt", true), d.join("x.txt"));
    }

    #[test]
    fn tidy_hides_and_shows_again_byte_for_byte() {
        let dir = TempDir::new("tidy");
        let d = &dir.0;
        let files = [(PNG, &b"png bytes"[..]), ("fedcba9876543210.mp4", b"video"), ("1111111111111111.gif", b"gif")];
        for (n, b) in files {
            std::fs::write(d.join(n), b).unwrap();
        }
        std::fs::write(d.join("notes.txt"), b"mine").unwrap();
        std::fs::write(d.join(".store-1-0.tmp"), b"half").unwrap();
        std::fs::create_dir(d.join("0000000000000000.png")).unwrap();
        let before = dir.files();

        assert_eq!(tidy(d, true), Tidied { renamed: 3, left: 0 });
        let hidden = dir.files();
        assert!(hidden.contains(&"0123456789abcdef706e67".to_string()), "{hidden:?}");
        assert!(hidden.iter().all(|n| n.contains('.') == ["notes.txt", ".store-1-0.tmp", "0000000000000000.png"].contains(&n.as_str())), "only the app's files lose their dot: {hidden:?}");
        for (n, b) in files {
            assert_eq!(std::fs::read(path(d, n)).unwrap(), b, "{n}");
            assert_eq!(path(d, n), d.join(hidden_name(n).unwrap()));
        }
        #[cfg(target_os = "windows")]
        assert!(folder_is_hidden(d));
        assert_eq!(tidy(d, true), Tidied::default(), "nothing left to do");

        assert_eq!(tidy(d, false), Tidied { renamed: 3, left: 0 });
        assert_eq!(dir.files(), before);
        for (n, b) in files {
            assert_eq!(std::fs::read(d.join(n)).unwrap(), b, "{n}");
        }
        #[cfg(target_os = "windows")]
        assert!(!folder_is_hidden(d));
        assert_eq!(tidy(d, false), Tidied::default());
    }

    #[test]
    fn tidy_never_replaces_a_file() {
        let dir = TempDir::new("taken");
        let d = &dir.0;
        std::fs::write(d.join(PNG), b"usual").unwrap();
        std::fs::write(d.join("0123456789abcdef706e67"), b"hidden").unwrap();
        assert_eq!(tidy(d, true), Tidied { renamed: 0, left: 1 });
        assert_eq!(tidy(d, false), Tidied { renamed: 0, left: 1 });
        assert_eq!(std::fs::read(d.join(PNG)).unwrap(), b"usual");
        assert_eq!(std::fs::read(d.join("0123456789abcdef706e67")).unwrap(), b"hidden");
    }

    #[test]
    fn a_missing_folder_is_left_alone() {
        let dir = TempDir::new("gone");
        let gone = dir.0.join("media");
        assert_eq!(tidy(&gone, true), Tidied::default());
        assert!(!gone.exists(), "not made");
    }

    #[test]
    fn pictures_open_by_their_bytes_whatever_the_name() {
        let dir = TempDir::new("open");
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        for (format, ext) in [(image::ImageFormat::Png, "png"), (image::ImageFormat::Jpeg, "jpg"), (image::ImageFormat::Bmp, "bmp"), (image::ImageFormat::WebP, "webp")] {
            let mut bytes = Vec::new();
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            rgb.write_to(&mut std::io::Cursor::new(&mut bytes), format).unwrap();
            let name = format!("00000000000000a1.{ext}");
            let hidden = dir.0.join(hidden_name(&name).unwrap());
            std::fs::write(&hidden, &bytes).unwrap();
            assert!(image::open(&hidden).is_err(), "image::open goes by the extension alone");
            let read = open_image(&path(&dir.0, &name)).unwrap();
            assert_eq!((read.width(), read.height()), (3, 2), "{ext}");
        }
    }
}
