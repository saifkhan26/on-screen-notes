// On Windows, hide the spawn-a-console-window behaviour for release builds.
// `windows_subsystem = "windows"` says: "I'm a GUI app, not a console app".
// We only opt in for release; debug builds keep the console so `RUST_LOG`
// output is visible during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! On-Screen Notes — entry point.
//!
//! What happens here:
//!   1. Initialise the env-var driven logger.
//!   2. Build a `NativeOptions` describing our root window (transparent,
//!      borderless, resizable, "always on top").
//!   3. Hand control to `eframe::run_native`, which spins up an event loop
//!      and calls `OnScreenNotesApp::new` once on startup.

mod app;
mod browser_link;
mod canvas;
mod clipboard;
mod config;
mod error;
mod input;
mod interaction;
mod media;
mod ml;
mod perf;
mod persistence;
mod platform;
mod recording;
mod screenshot;
mod tools;
mod ui;

use crate::app::OnScreenNotesApp;
use crate::error::Result;

fn main() -> Result<()> {
    // env_logger reads the `RUST_LOG` env var. The default keeps things
    // quiet; users can run `RUST_LOG=on_screen_notes=debug cargo run` for
    // verbose internal logs.
    // Default filter: our crate at `info`, everything else at `warn`. This
    // hides the avalanche of wgpu/Vulkan loader chatter while still showing
    // our own startup messages without needing RUST_LOG. User can override:
    //   RUST_LOG=on_screen_notes=debug,wgpu=info
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,on_screen_notes=info"),
    )
    .init();
    log::info!("on-screen-notes booting");

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    run(&args)?;
    // Asked to open again: to move the data folder, or after it.
    if let Some(args) = persistence::location::take_start_again() {
        std::process::Command::new(std::env::current_exe()?).args(args).spawn()?;
    }
    Ok(())
}

/// Give the media files the names "Hide media files" asks for, before
/// anything reads one (`persistence::media_files`), and tell new files
/// which names to take. `alone`: no other copy of the app has the folder
/// open, so files may be renamed. With no config to go by (missing or
/// unreadable) nothing is renamed: the files are found by either name.
fn tidy_media(alone: bool) {
    use crate::persistence::{media_files, paths};
    let Some(config) = persistence::saved_config() else {
        log::info!("media files keep their names: no saved settings to go by");
        return;
    };
    let hide = config.hide_media_files;
    media_files::set_hidden(hide);
    if !alone {
        log::info!("media files keep their names this run: another copy of the app is open");
        return;
    }
    let Ok(dir) = paths::media_dir() else { return };
    let started = std::time::Instant::now();
    let done = media_files::tidy(&dir, hide);
    if done == media_files::Tidied::default() {
        log::debug!("media files: all named as the settings say, checked in {:.0} ms", started.elapsed().as_secs_f64() * 1000.0);
    } else {
        log::info!(
            "media files: {} given {} names, {} left as they were, in {:.0} ms",
            done.renamed,
            if hide { "hidden" } else { "their usual" },
            done.left,
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

/// Run the app, or the small window that stands in for it while the data
/// folder is moved or missing.
fn run(args: &[std::ffi::OsString]) -> Result<()> {
    use crate::persistence::location;

    // Before anything is read or written: which folder the slides are in.
    match location::start() {
        Ok(location::Start::Ready) => {}
        Ok(location::Start::Missing(dir)) => return ui::data_move::run_missing(dir),
        Err(e) => return ui::data_move::run_message("On-Screen Notes can't find your slides", format!("{e:#}. Nothing has been changed.")),
    }
    // A run on a folder of its own (`OSN_DATA_DIR`) has no part in moves.
    let _open = if location::set_by_env() {
        tidy_media(true);
        None
    } else {
        if let [flag, to, ..] = args {
            if flag == ui::data_move::MOVE_ARG {
                return ui::data_move::run_move(to.into());
            }
        }
        // Media files are renamed only while no other copy of the app has
        // the folder open: it could be about to read one by its old name.
        // The lock a move takes says so, and keeps one from starting
        // meanwhile.
        match location::hold_for_move() {
            Ok(Some(alone)) => {
                tidy_media(true);
                drop(alone);
            }
            _ => tidy_media(false),
        }
        // Held until the app has closed: a move waits for it. Another copy
        // of the app starting up holds the folder for a moment (above),
        // so a refusal is asked about again before it counts as a move.
        let mut held = location::hold_open();
        let asked = std::time::Instant::now();
        while matches!(held, Ok(None)) && asked.elapsed() < std::time::Duration::from_secs(3) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            held = location::hold_open();
        }
        match held {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                return ui::data_move::run_message("Your slides are being moved", "Wait for that to finish, then open On-Screen Notes again.".into());
            }
            Err(e) => {
                log::warn!("a move of the data folder would not see this run: {e:#}");
                None
            }
        }
    };

    // Use whichever backend wgpu was compiled with (Vulkan on Windows by
    // default, Metal on macOS, Vulkan/GL on Linux). Earlier we tried to
    // force DX12 on Windows to dodge OBS / NVIDIA Vulkan-layer stalls, but
    // wgpu's default feature set ships Vulkan only — restricting to DX12
    // gives "Failed to create surface for any enabled backend".
    // The real freeze was octotablet IRealTimeStylus subscribing during
    // App::new() before the window was shown; that is now fixed via
    // lazy init in `input::pen`.
    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        // wgpu present mode matters for input latency:
        //   * Fifo     = strict vsync; one frame queued — highest latency.
        //   * Mailbox  = vsynced but newest frame replaces queued; ~one frame
        //                less latency than Fifo, no tearing.
        //   * Immediate= no vsync; lowest latency but tearing possible.
        // Mailbox is the sweet-spot for a drawing app: feels closer to
        // Sticky Notes / OneNote without flicker on transparent windows.
        // wgpu falls back to Fifo silently if Mailbox isn't supported.
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            present_mode: eframe::wgpu::PresentMode::Mailbox,
            ..Default::default()
        },
        viewport: egui::ViewportBuilder::default()
            .with_title("on-screen-notes")
            // Borderless: removes the OS title bar and frame.
            .with_decorations(false)
            // Transparent: lets the desktop show through unpainted pixels.
            .with_transparent(true)
            // Resizable. With no frame, Windows gives the window no edge
            // to drag: the app draws its own (`ui::window_edges`).
            .with_resizable(true)
            // Initial size: large but not full-screen. User can resize.
            .with_inner_size([1200.0, 800.0])
            // NOTE: We deliberately do NOT set always-on-top on the main
            // window. On Windows, AlwaysOnTop + transparent + no-decorations
            // can produce a window that paints but never accepts focus —
            // looking "frozen" to the user. The tiny floating button is
            // still always-on-top so the user can summon the overlay.
            // Minimum size keeps the toolbar usable.
            .with_min_inner_size([320.0, 240.0])
            // Videos and GIFs can be dropped onto the canvas from Explorer.
            .with_drag_and_drop(true),
        // We rely on the OS compositor for transparency; tell eframe to
        // not paint a background colour itself.
        ..Default::default()
    };

    // PureRef boards named on the command line ("Open with" in
    // Explorer) open as new slides once the app is up.
    let boards: Vec<std::path::PathBuf> = args
        .iter()
        .map(std::path::PathBuf::from)
        .filter(|p| crate::media::pureref::is_pureref(p))
        .collect();

    // `run_native` returns `Result<(), eframe::Error>`; map into anyhow.
    eframe::run_native(
        "on-screen-notes",
        native_options,
        Box::new(|cc| {
            let mut app = OnScreenNotesApp::new(cc);
            for board in boards {
                app.start_pureref_open(board);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| crate::error::anyhow!("eframe failed: {e}"))?;

    Ok(())
}
