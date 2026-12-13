//! OS-specific glue that does not fit into a single subsystem.
//!
//! Currently holds the Win32 window helpers; macOS / Linux stubs
//! re-export no-op versions so the call sites can stay portable.

#[cfg(target_os = "windows")]
pub mod win32;

#[cfg(target_os = "windows")]
pub use win32::{client_rect, cursor_pos, free_bytes, is_own_window, lmb_down, own_window_titled, paste_chord_down, reclaim_foreground, refresh_rate_hz, round_corners, raise_window, copy_icons, set_window_capture_excluded, stop_raw_mouse_input, top_level_window_at, window_rect};

#[cfg(not(target_os = "windows"))]
pub fn own_window_titled(_prefix: &str, _except: isize, _known: &[isize]) -> isize { 0 }

#[cfg(not(target_os = "windows"))]
pub fn raise_window(_hwnd: isize) {}

#[cfg(not(target_os = "windows"))]
pub fn copy_icons(_from: isize, _to: isize) {}

#[cfg(not(target_os = "windows"))]
pub fn refresh_rate_hz(_hwnd: isize) -> Option<u32> { None }

#[cfg(not(target_os = "windows"))]
pub fn free_bytes(_dir: &std::path::Path) -> Option<u64> { None }

#[cfg(not(target_os = "windows"))]
pub fn top_level_window_at(_x: i32, _y: i32) -> isize { 0 }

#[cfg(not(target_os = "windows"))]
pub fn is_own_window(_hwnd: isize) -> bool { false }

#[cfg(not(target_os = "windows"))]
pub fn stop_raw_mouse_input() -> bool { false }

#[cfg(not(target_os = "windows"))]
pub fn set_window_capture_excluded(_hwnd: isize, _excluded: bool) {}

// ---- No-op stand-ins for non-Windows targets -----------------------------
// `app.rs` calls these unconditionally; they degrade to predictable
// "feature disabled" return values when we are not on Windows.

#[cfg(not(target_os = "windows"))]
pub fn reclaim_foreground(_hwnd: isize) {}

#[cfg(not(target_os = "windows"))]
pub fn window_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> { None }

#[cfg(not(target_os = "windows"))]
pub fn client_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> { None }

#[cfg(not(target_os = "windows"))]
pub fn cursor_pos() -> Option<(i32, i32)> { None }

#[cfg(not(target_os = "windows"))]
pub fn lmb_down() -> bool { false }

#[cfg(not(target_os = "windows"))]
pub fn paste_chord_down() -> bool { false }

#[cfg(not(target_os = "windows"))]
pub fn round_corners(_hwnd: isize) {}
