//! Cross-platform path resolution.
//!
//! The data folder is the OS's usual one for our app
//! (`directories::ProjectDirs`):
//!   * Windows  → `%APPDATA%\OnScreenNotes\on-screen-notes\data\`
//!   * macOS    → `~/Library/Application Support/dev.OnScreenNotes.on-screen-notes/`
//!   * Linux    → `~/.local/share/on-screen-notes/`
//!
//! unless the user moved it (`location`).

use crate::error::{anyhow, Result};
use std::path::PathBuf;

/// Returns the directory we store config + canvases in.
///
/// The directory is created if it does not yet exist, so callers can pass the
/// returned path straight to `std::fs::write` etc. without worrying.
pub fn data_dir() -> Result<PathBuf> {
    // `OSN_DATA_DIR` redirects everything (config + canvases) to another
    // folder. Dev and test runs set it to a scratch copy so a build under
    // development never reads or writes the user's real slides.
    if let Some(dir) = std::env::var_os("OSN_DATA_DIR").filter(|d| !d.is_empty()) {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)?;
        return Ok(dir);
    }
    // The folder the user moved the slides to. Never made here: if it is
    // gone, so is its drive, and an empty one would look like lost slides.
    if let Some(dir) = super::location::chosen() {
        if !dir.is_dir() {
            return Err(anyhow!("the data folder {} is not there", dir.display()));
        }
        return Ok(dir.clone());
    }
    let dir = super::location::default_dir()?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Path to the AppConfig file inside `data_dir()`.
pub fn config_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("config.ron"))
}

/// Directory under `data_dir()` where individual canvas files live.
pub fn canvases_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("canvases");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Directory under `data_dir()` holding the copies of inserted videos
/// and GIFs. Slides refer to these files by name (`MediaRef::file`).
pub fn media_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("media");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Default screenshot output directory (Pictures/on-screen-notes/).
pub fn default_screenshot_dir() -> Result<PathBuf> {
    let user = directories::UserDirs::new()
        .ok_or_else(|| anyhow!("could not determine user pictures dir"))?;
    let pics = user
        .picture_dir()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let dir = pics.join("on-screen-notes");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
