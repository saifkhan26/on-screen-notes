//! The small window shown instead of the app while its data folder is
//! being moved, or when that folder is not there
//! (`persistence::location`).
//!
//! The app itself is closed the whole time: nothing can be drawn, or
//! written to the old folder, halfway through a move.

use crate::error::{anyhow, Result};
use crate::persistence::{location, paths};
use crate::ui::theme;
use eframe::egui;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

/// The argument that starts a move, before the folder to move to.
pub const MOVE_ARG: &str = "--move-data";

/// Move the data folder to `to`, showing how far it is.
pub fn run_move(to: PathBuf) -> Result<()> {
    let from = paths::data_dir()?;
    let job = Job::start(from.clone(), to.clone());
    open(Screen::Moving { from, to, job })
}

/// The data folder the user picked, `dir`, is not there.
pub fn run_missing(dir: PathBuf) -> Result<()> {
    open(Screen::Missing { dir, note: String::new(), picking: None })
}

/// Say why the app cannot start, with a button to close.
pub fn run_message(title: &str, text: String) -> Result<()> {
    open(Screen::Message { title: title.to_string(), text })
}

fn open(screen: Screen) -> Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        viewport: egui::ViewportBuilder::default().with_title("On-Screen Notes").with_inner_size(SIZE).with_resizable(false).with_maximize_button(false),
        ..Default::default()
    };
    eframe::run_native(
        "on-screen-notes-data",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(DataWindow { screen }))
        }),
    )
    .map_err(|e| anyhow!("eframe failed: {e}"))
}

const SIZE: [f32; 2] = [520.0, 300.0];

/// A move on its own thread.
struct Job {
    progress: Arc<location::Progress>,
    /// Set while the app that asked for the move is still closing.
    waiting: Arc<std::sync::atomic::AtomicBool>,
    done: Receiver<Result<bool>>,
}

impl Job {
    fn start(from: PathBuf, to: PathBuf) -> Self {
        let progress = Arc::new(location::Progress::default());
        let waiting = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (tx, done) = mpsc::channel();
        let (p, w) = (progress.clone(), waiting.clone());
        let spawned = std::thread::Builder::new().name("osn-move-data".into()).spawn({
            let tx = tx.clone();
            move || {
                let _ = tx.send(move_data(&from, &to, &p, &w));
            }
        });
        if let Err(e) = spawned {
            let _ = tx.send(Err(anyhow!("could not start the move: {e}")));
        }
        Self { progress, waiting, done }
    }
}

/// Wait for the app to close, copy, and only once the whole copy is
/// checked, use it from now on. `Ok(false)`: stopped.
fn move_data(from: &Path, to: &Path, p: &location::Progress, waiting: &std::sync::atomic::AtomicBool) -> Result<bool> {
    let _alone = loop {
        if p.stop.load(Relaxed) {
            return Ok(false);
        }
        match location::hold_for_move()? {
            Some(lock) => break lock,
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    waiting.store(false, Relaxed);
    if !location::copy_data(from, to, p)? {
        return Ok(false);
    }
    location::set_folder(to)?;
    Ok(true)
}

enum Screen {
    Moving { from: PathBuf, to: PathBuf, job: Job },
    Moved { from: PathBuf, to: PathBuf },
    /// Stopped, or failed with `why`: the old folder is still the one used.
    NotMoved { from: PathBuf, to: PathBuf, why: Option<String> },
    Missing { dir: PathBuf, note: String, picking: Option<Receiver<Vec<PathBuf>>> },
    Message { title: String, text: String },
}

struct DataWindow {
    screen: Screen,
}

/// What a button asks for, once the window is drawn.
enum Act {
    Show(Screen),
    /// Close, and start the app with these arguments.
    Start(Vec<OsString>),
    Close,
}

impl eframe::App for DataWindow {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The progress, the dialog and the thread are looked at here.
        ctx.request_repaint_after(Duration::from_millis(100));
        let frame = egui::Frame::none().fill(egui::Color32::from_gray(24)).inner_margin(egui::Margin::same(22.0));
        let act = egui::CentralPanel::default().frame(frame).show(ctx, |ui| show(ui, &mut self.screen)).inner;
        match act {
            None => {}
            Some(Act::Show(s)) => self.screen = s,
            Some(Act::Start(args)) => {
                location::start_again(args);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Act::Close) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(theme::semibold(16.0)));
    ui.add_space(4.0);
}

fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text).color(theme::TEXT_MUTED));
}

/// The main button, filled with the accent.
fn main_button(ui: &mut egui::Ui, text: &str) -> bool {
    let label = egui::RichText::new(text).color(theme::accent_ink());
    ui.add(egui::Button::new(label).fill(theme::accent())).clicked()
}

/// The buttons, at the window's foot.
fn buttons<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| ui.horizontal(add).inner).inner
}

fn show(ui: &mut egui::Ui, screen: &mut Screen) -> Option<Act> {
    match screen {
        Screen::Moving { from, to, job } => {
            match job.done.try_recv() {
                Ok(Ok(true)) => return Some(Act::Show(Screen::Moved { from: from.clone(), to: to.clone() })),
                Ok(Ok(false)) => return Some(Act::Show(Screen::NotMoved { from: from.clone(), to: to.clone(), why: None })),
                Ok(Err(e)) => {
                    log::warn!("the data folder was not moved: {e:#}");
                    return Some(Act::Show(Screen::NotMoved { from: from.clone(), to: to.clone(), why: Some(format!("{e:#}")) }));
                }
                Err(TryRecvError::Disconnected) => {
                    let why = Some("the copying stopped unexpectedly".to_string());
                    return Some(Act::Show(Screen::NotMoved { from: from.clone(), to: to.clone(), why }));
                }
                Err(TryRecvError::Empty) => {}
            }
            let p = &job.progress;
            let (bytes, of) = (p.bytes.load(Relaxed), p.of_bytes.load(Relaxed));
            let checking = p.checking.load(Relaxed);
            title(ui, if checking { "Checking the copy" } else { "Copying your slides" });
            muted(ui, format!("To {}", to.display()));
            ui.add_space(8.0);
            let done = if of == 0 { 0.0 } else { (bytes as f64 / of as f64) as f32 };
            ui.add(egui::ProgressBar::new(done).fill(theme::accent()).desired_height(8.0));
            if job.waiting.load(Relaxed) {
                ui.label("Waiting for On-Screen Notes to close. If it is open in another window, close that too.");
            } else {
                let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
                ui.label(format!("{} of {} files · {:.1} of {:.1} GB", p.files.load(Relaxed), p.of_files.load(Relaxed), gb(bytes), gb(of)));
            }
            muted(ui, "Every file is compared with the original before the new folder is used. The old folder is not changed.");
            let stopping = p.stop.load(Relaxed);
            buttons(ui, |ui| {
                let label = if stopping { "Stopping…" } else { "Cancel" };
                if ui.add_enabled(!stopping, egui::Button::new(label)).clicked() {
                    p.stop.store(true, Relaxed);
                }
            });
            None
        }
        Screen::Moved { from, to } => {
            title(ui, "Your slides have moved");
            ui.label(format!("They are in {} now. Every file was checked against the original.", to.display()));
            ui.add_space(4.0);
            muted(ui, format!("The old copy is still in {}. Nothing uses it any more: once you have seen that your slides are all here, you can delete that folder to free the space.", from.display()));
            buttons(ui, |ui| {
                let open = main_button(ui, "Open On-Screen Notes");
                if ui.button("Show the old folder").clicked() {
                    show_folder(from);
                }
                open.then(|| Act::Start(Vec::new()))
            })
        }
        Screen::NotMoved { from, to, why } => {
            title(ui, if why.is_some() { "The move did not finish" } else { "The move was stopped" });
            if let Some(why) = why {
                ui.label(why.as_str());
            }
            ui.label(format!("Nothing is lost: your slides are still in {}, and used from there.", from.display()));
            muted(ui, format!("An unfinished copy may be left in {}. Moving there again carries on with it, or you can delete it.", to.display()));
            buttons(ui, |ui| {
                let open = main_button(ui, "Open On-Screen Notes");
                let again = ui.button("Try again").clicked();
                if again {
                    let job = Job::start(from.clone(), to.clone());
                    return Some(Act::Show(Screen::Moving { from: from.clone(), to: to.clone(), job }));
                }
                open.then(|| Act::Start(Vec::new()))
            })
        }
        Screen::Missing { dir, note, picking } => {
            // As it was started: a PureRef board may be waiting to open.
            let args = || std::env::args_os().skip(1).collect::<Vec<_>>();
            if let Some(rx) = picking {
                match rx.try_recv() {
                    Ok(picked) => {
                        *picking = None;
                        if let Some(p) = picked.first() {
                            match location::slides_at(p).map(|d| location::set_folder(&d)) {
                                Some(Ok(())) => return Some(Act::Start(args())),
                                Some(Err(e)) => *note = format!("That could not be saved: {e:#}"),
                                None => *note = format!("There are no slides in {}", p.display()),
                            }
                        }
                    }
                    Err(TryRecvError::Disconnected) => *picking = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
            title(ui, "Your slides' folder is not there");
            ui.label(format!("They are kept in {}, which can't be found right now.", dir.display()));
            muted(ui, "Nothing has been changed. If it is on another drive, connect that and look again. If you moved or renamed the folder, pick it.");
            if !note.is_empty() {
                ui.label(note.as_str());
            }
            buttons(ui, |ui| {
                let mut act = None;
                if main_button(ui, "Look again") {
                    if location::holds_slides(dir) {
                        act = Some(Act::Start(args()));
                    } else {
                        *note = "Still not there.".to_string();
                    }
                }
                if ui.add_enabled(picking.is_none(), egui::Button::new("Pick the folder…")).clicked() {
                    *picking = Some(crate::ui::media_controls::pick_folder(0, "Where are your slides?"));
                }
                if ui.button("Close").clicked() {
                    act = Some(Act::Close);
                }
                act
            })
        }
        Screen::Message { title: t, text } => {
            title(ui, t);
            ui.label(text.as_str());
            buttons(ui, |ui| main_button(ui, "Close").then_some(Act::Close))
        }
    }
}

/// Open `dir` in the system's file manager.
fn show_folder(dir: &Path) {
    let with = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(with).arg(dir).spawn() {
        log::warn!("could not show {}: {e}", dir.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of the window's faces, with folder names as long as they get.
    #[test]
    #[ignore = "writes PNGs to OSN_SNAP_DIR"]
    fn snapshot_data_window() {
        use crate::ui::snapshot::{shoot, Step};
        let from = PathBuf::from(r"C:\Users\Someone\AppData\Roaming\OnScreenNotes\on-screen-notes\data");
        let to = PathBuf::from(r"E:\OnScreenNotes");
        let (_tx, done) = mpsc::channel();
        let job = Job { progress: Default::default(), waiting: Default::default(), done };
        job.progress.files.store(4120, Relaxed);
        job.progress.of_files.store(13166, Relaxed);
        job.progress.bytes.store(11 << 30, Relaxed);
        job.progress.of_bytes.store(30 << 30, Relaxed);
        let screens = [
            ("moving", Screen::Moving { from: from.clone(), to: to.clone(), job }),
            ("moved", Screen::Moved { from: from.clone(), to: to.clone() }),
            ("stopped", Screen::NotMoved { from: from.clone(), to: to.clone(), why: None }),
            ("failed", Screen::NotMoved { from, to: to.clone(), why: Some(r"copying C:\Users\Someone\AppData\Roaming\OnScreenNotes\on-screen-notes\data\media\0123456789abcdef.png to E:\OnScreenNotes\media\0123456789abcdef.png.osn-part: There is not enough space on the disk. (os error 112)".into()) }),
            ("missing", Screen::Missing { dir: to, note: "Still not there.".into(), picking: None }),
        ];
        for (name, mut screen) in screens {
            shoot(&format!("data-{name}"), SIZE, 1.0, &[Step::Idle], |ctx| {
                let frame = egui::Frame::none().fill(egui::Color32::from_gray(24)).inner_margin(egui::Margin::same(22.0));
                egui::CentralPanel::default().frame(frame).show(ctx, |ui| show(ui, &mut screen));
            });
        }
    }
}
