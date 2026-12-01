//! The second windows: any number of slide windows, and the one pins
//! window. Each is a `SlideWindow` with the app state it works in (its
//! own tool, selection and panels, `app::workspace`).
//!
//! A slide or region opened from the main window goes to the slide window
//! used last; with Shift held (or the "another slide window" key) it gets
//! a window of its own.

use super::*;

/// A second window and its own state.
pub(super) struct Second {
    pub win: ui::slide_window::SlideWindow,
    /// Its tool, selection and panels, made on its first frame.
    pub ws: Option<workspace::Workspace>,
}

impl Second {
    pub fn new(win: ui::slide_window::SlideWindow) -> Self {
        Self { win, ws: None }
    }

    /// Something is being drawn or moved in it: frames come as fast as
    /// they can, as for the overlay's own pen.
    pub fn busy(&self) -> bool {
        self.win.busy()
            || self.ws.as_ref().is_some_and(|w| w.tool.in_progress_stroke.is_some() || w.tool.select.gesture.is_some() || w.pin_tool.busy())
    }
}

impl OnScreenNotesApp {
    /// The slide window used last, if one is open: the one `last_window`
    /// names, else the newest.
    pub(super) fn last_slide_window(&mut self) -> Option<&mut Second> {
        let i = self
            .slide_windows
            .iter()
            .position(|s| s.win.id() == self.last_window)
            .or(self.slide_windows.len().checked_sub(1))?;
        self.slide_windows.get_mut(i)
    }

    /// Show slide `idx` in a slide window: the one used last, brought to
    /// the front, or a new one when `new` or none is open.
    pub(super) fn open_slide_window(&mut self, ctx: &egui::Context, idx: usize, new: bool) {
        if !new {
            if let Some(s) = self.last_slide_window() {
                s.win.set_slide(idx);
                let vp = s.win.viewport();
                ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Focus);
                return;
            }
        }
        let win = ui::slide_window::SlideWindow::new(idx, &self.config);
        self.add_slide_window(win);
    }

    /// Open `win` as a slide window of its own; it is the last used.
    pub(super) fn add_slide_window(&mut self, win: ui::slide_window::SlideWindow) {
        self.last_window = win.id();
        self.slide_windows.push(Second::new(win));
    }

    /// Open the pins window if it is not, unless its own frame is running.
    pub(super) fn ensure_pins_window(&mut self) {
        if self.pins_window.is_none() && self.running != Some(WindowKind::Pins) {
            self.pins_window = Some(Second::new(ui::slide_window::SlideWindow::pins_window(&self.config)));
        }
    }

    /// The native handles of the second windows found so far, but `except`.
    pub(super) fn window_hwnds(&self, except: isize) -> Vec<isize> {
        self.slide_windows
            .iter()
            .chain(self.pins_window.as_ref())
            .map(|s| s.win.hwnd())
            .filter(|&h| h != 0 && h != except)
            .collect()
    }

    /// `hwnd` is one of the app's windows: the overlay or a second one.
    pub(super) fn is_app_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && (hwnd == self.osn_hwnd || self.slide_windows.iter().chain(self.pins_window.as_ref()).any(|s| s.win.hwnd() == hwnd))
    }

    /// Every second window, slide windows first.
    pub(super) fn seconds_mut(&mut self) -> impl Iterator<Item = &mut Second> {
        self.slide_windows.iter_mut().chain(self.pins_window.as_mut())
    }

    /// Focus the window after (or before) the one the window-cycle key
    /// was pressed in: main, the slide windows oldest first, the pins
    /// window, round again. The main window is left out while hidden.
    pub(super) fn cycle_window(&mut self, ctx: &egui::Context) {
        let Some((from, forward)) = self.window_cycle.take() else { return };
        let mut order: Vec<(Option<WindowKind>, egui::ViewportId)> = Vec::new();
        if self.overlay_visible {
            order.push((None, egui::ViewportId::ROOT));
        }
        order.extend(self.slide_windows.iter().map(|s| (Some(WindowKind::Slide(s.win.id())), s.win.viewport())));
        order.extend(self.pins_window.iter().map(|s| (Some(WindowKind::Pins), s.win.viewport())));
        let kinds: Vec<Option<WindowKind>> = order.iter().map(|o| o.0).collect();
        let Some(i) = next_window(&kinds, from, forward) else {
            self.toast = Some(("No other window to go to — open a slide window or the pins window".to_string(), Instant::now()));
            return;
        };
        let (kind, vp) = order[i];
        ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Focus);
        if let Some(WindowKind::Slide(id)) = kind {
            self.last_window = id;
        }
    }

    /// Slide `idx` was deleted: each slide window follows its slide to its
    /// new number, or closes with it.
    pub(super) fn windows_slide_removed(&mut self, idx: usize) {
        self.slide_windows.retain_mut(|s| s.win.slide_removed(idx));
    }

    /// Slides were renumbered by `map`: each slide window keeps its slide.
    pub(super) fn windows_renumber(&mut self, map: impl Fn(usize) -> usize) {
        for s in &mut self.slide_windows {
            s.win.renumber(&map);
        }
    }
}

/// Which of the windows `order` comes after (`forward`) or before `from`,
/// round the end; the first when `from` is not among them. `None` when
/// there is no other window.
fn next_window(order: &[Option<WindowKind>], from: Option<WindowKind>, forward: bool) -> Option<usize> {
    let n = order.len();
    match order.iter().position(|&k| k == from) {
        Some(_) if n < 2 => None,
        Some(i) if forward => Some((i + 1) % n),
        Some(i) => Some((i + n - 1) % n),
        None => (n > 0).then_some(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cycle_goes_round_every_window_both_ways() {
        let order = [None, Some(WindowKind::Slide(4)), Some(WindowKind::Slide(9)), Some(WindowKind::Pins)];
        assert_eq!(next_window(&order, None, true), Some(1), "main to the first slide window");
        assert_eq!(next_window(&order, Some(WindowKind::Pins), true), Some(0), "round to main");
        assert_eq!(next_window(&order, None, false), Some(3), "back from main to the pins window");
        assert_eq!(next_window(&order, Some(WindowKind::Slide(9)), false), Some(1));
        assert_eq!(next_window(&order[..1], None, true), None, "nowhere else to go");
        // From a window not in the order (the main one, hidden): the first.
        assert_eq!(next_window(&order[1..], None, true), Some(0));
    }
}
