//! Moving the data folder from the settings: the folder is picked, the
//! user is asked, and the app closes to do it (`persistence::location`,
//! `ui::data_move`).

use super::*;
use crate::persistence::location::{self, How, Plan};
use std::sync::mpsc::{Receiver, TryRecvError};

/// A folder being picked: what it comes to, or why not. The channel closes
/// empty when the dialog is cancelled.
pub(super) type Picking = Receiver<Result<Plan, String>>;

impl OnScreenNotesApp {
    /// Where the data folder is, for the settings. `None` when it cannot
    /// be moved from here (`OSN_DATA_DIR` names it).
    pub(super) fn data_folder_label(&self) -> Option<String> {
        if location::set_by_env() {
            return None;
        }
        crate::persistence::paths::data_dir().ok().map(|d| d.display().to_string())
    }

    /// Ask where the data folder should go.
    pub(super) fn pick_data_folder(&mut self) {
        if self.data_folder_picking.is_some() {
            return;
        }
        let from = match crate::persistence::paths::data_dir() {
            Ok(d) => d,
            Err(e) => {
                self.toast = Some((format!("{e:#}"), Instant::now()));
                return;
            }
        };
        let picked = ui::media_controls::pick_folder(self.osn_hwnd, "Move your slides to which folder?");
        let (tx, rx) = std::sync::mpsc::channel();
        // Sizing up thousands of files takes a moment: not on this thread.
        let spawned = std::thread::Builder::new().name("osn-plan-move".into()).spawn(move || {
            let Some(to) = picked.recv().ok().and_then(|p| p.into_iter().next()) else { return };
            let _ = tx.send(location::plan(&from, &to, crate::platform::free_bytes));
        });
        match spawned {
            Ok(_) => self.data_folder_picking = Some(rx),
            Err(e) => log::warn!("could not open the folder dialog: {e}"),
        }
    }

    /// Once a folder is picked, ask before anything is done with it.
    pub(super) fn poll_data_folder(&mut self) {
        let Some(rx) = &self.data_folder_picking else { return };
        match rx.try_recv() {
            Ok(Ok(plan)) => {
                self.data_folder_picking = None;
                self.ws.confirm_edit = Some(confirm::PendingEdit::MoveData(plan));
            }
            Ok(Err(why)) => {
                self.data_folder_picking = None;
                self.toast = Some((why, Instant::now()));
            }
            Err(TryRecvError::Disconnected) => self.data_folder_picking = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Ask about `plan`: `Some(true)` is a click on its button, nothing
    /// else.
    pub(super) fn ask_move_data(&self, ctx: &egui::Context, plan: &Plan) -> Option<bool> {
        let from = crate::persistence::paths::data_dir().map(|d| d.display().to_string()).unwrap_or_default();
        ask_move(ctx, plan, &from, self.canvases.count(), self.canvases.deleted_count())
    }

    /// The user said yes: close the app to do it.
    pub(super) fn move_data(&mut self, plan: Plan, ctx: &egui::Context) {
        let args = match plan.how {
            How::Copy { .. } => vec![ui::data_move::MOVE_ARG.into(), plan.to.into_os_string()],
            // This run goes on saving where it read from (`location::chosen`
            // is set once); the next one reads the other folder.
            How::Use { .. } => match location::set_folder(&plan.to) {
                Ok(()) => Vec::new(),
                Err(e) => {
                    self.toast = Some((format!("Couldn't switch folders: {e:#}"), Instant::now()));
                    return;
                }
            },
        };
        location::start_again(args);
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
    }
}

/// The question a picked folder asks: from where (`from`) to where, how
/// much, and what happens. `slides` are open now; `deleted` were deleted
/// this session and go for good once the app closes.
fn ask_move(ctx: &egui::Context, plan: &Plan, from: &str, slides: usize, deleted: usize) -> Option<bool> {
    let to = plan.to.display();
    let lost = match deleted {
        0 => String::new(),
        1 => "\n\nThe slide deleted this session can't be brought back after that.".to_string(),
        n => format!("\n\nThe {n} slides deleted this session can't be brought back after that."),
    };
    let (title, body, note, yes) = match &plan.how {
        How::Copy { files, bytes } => (
            "Move all your slides?",
            format!("From {from}\n\nTo {to}\n\n{slides} slides, {files} files, {}", size_label(*bytes)),
            format!("The app closes, copies everything and checks every file against the original, then can be opened again. It can take several minutes.\n\nThe old folder stays as it is: you delete it yourself when you are sure.{lost}"),
            "Move",
        ),
        How::Use { slides: there } => (
            "Open the slides in this folder instead?",
            format!("{to} holds {there} slides already. Nothing is copied: the app closes, and opens those from now on."),
            format!("The {slides} slides open now stay in {from}. Pick that folder here to come back to them.{lost}"),
            "Open those",
        ),
    };
    confirm::ask_click(ctx, "osn_confirm_move_data", title, &body, &note, yes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: &str = r"C:\Users\Someone\AppData\Roaming\OnScreenNotes\on-screen-notes\data";

    fn a_move() -> Plan {
        Plan { to: r"E:\OnScreenNotes".into(), how: How::Copy { files: 13166, bytes: 32 << 30 } }
    }

    /// Enter — the key that closes the folder dialog before it — never
    /// starts a move; Esc drops it.
    #[test]
    fn no_key_starts_a_move() {
        let ctx = egui::Context::default();
        ui::theme::apply(&ctx);
        let press = |key: Option<egui::Key>| {
            let events = key.map(|key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            let mut answer = None;
            let _ = ctx.run(egui::RawInput { events: events.into_iter().collect(), ..Default::default() }, |ctx| answer = ask_move(ctx, &a_move(), FROM, 77, 0));
            answer
        };
        assert_eq!(press(None), None);
        for key in [egui::Key::Enter, egui::Key::Space, egui::Key::M, egui::Key::Y] {
            assert_eq!(press(Some(key)), None, "{key:?}");
        }
        // Not with a button focused either.
        press(Some(egui::Key::Tab));
        assert_eq!(press(Some(egui::Key::Enter)), None);
        assert_eq!(press(Some(egui::Key::Escape)), Some(false));
    }

    #[test]
    #[ignore = "writes PNGs to OSN_SNAP_DIR"]
    fn snapshot_move_question() {
        use crate::ui::snapshot::{shoot, Step};
        shoot("ask-move", [700.0, 460.0], 1.0, &[Step::Idle, Step::Idle], |ctx| {
            ask_move(ctx, &a_move(), FROM, 77, 2);
        });
        let there = Plan { to: r"E:\OnScreenNotes".into(), how: How::Use { slides: 76 } };
        shoot("ask-switch", [700.0, 460.0], 1.0, &[Step::Idle, Step::Idle], |ctx| {
            ask_move(ctx, &there, FROM, 77, 0);
        });
    }
}
