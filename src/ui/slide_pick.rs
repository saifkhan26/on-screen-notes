//! The list of slides that opens where an arrow from an object is let go
//! in the open: the arrow goes on to the slide picked (`app::portals`).

use egui::{Color32, Rounding, Vec2};

use crate::canvas::CanvasManager;
use crate::ui::theme;

/// The list, while it is up.
#[derive(Debug, Default)]
pub struct SlidePick {
    /// What was typed to narrow a long list down.
    query: String,
    /// It has been drawn: the field has the keys, and the list is scrolled.
    shown: bool,
}

/// What the user did with the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    /// This slide (an index).
    Slide(usize),
    /// Put it away: Esc, or a click elsewhere.
    Nothing,
}

const WIDTH: f32 = 216.0;
const ROW_H: f32 = 28.0;
/// Width of the slide-number column.
const NUM_W: f32 = 30.0;
/// The most rows in view.
const ROWS: f32 = 9.0;
/// With more slides than this the list has a field to narrow it down.
const SHORT: usize = 8;

/// Whether slide `i`, called `name`, is one `query` asks for: by its number
/// or by words of its name, in any order.
fn asked(query: &str, i: usize, name: &str) -> bool {
    let query = query.trim().to_lowercase();
    let name = name.to_lowercase();
    (i + 1).to_string().starts_with(&query) || query.split_whitespace().all(|w| name.contains(w))
}

/// Draw the list with its corner beside `at`, a point on screen, where it
/// fits. Every slide is on it; the one the user is on, and locked ones, are
/// there but cannot be picked. Enter takes the first that can.
pub fn show(ctx: &egui::Context, state: &mut SlidePick, at: egui::Pos2, slides: &CanvasManager) -> Option<Picked> {
    let first = !std::mem::replace(&mut state.shown, true);
    let active = slides.active_index();
    let open = |i: usize| i != active && !slides.is_locked(i);
    let mut picked = None;
    let id = egui::Id::new("osn_slide_pick").with(ctx.viewport_id());
    let area = egui::Area::new(id).order(egui::Order::Foreground).constrain(true).fixed_pos(at + egui::vec2(16.0, -18.0)).show(ctx, |ui| {
        let frame = egui::Frame { fill: theme::POPUP_FILL, inner_margin: egui::Margin::same(8.0), ..theme::card_frame() };
        frame.show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
            if slides.count() > SHORT {
                let edit = egui::TextEdit::singleline(&mut state.query)
                    .hint_text("Connect to slide…")
                    .margin(egui::vec2(8.0, 6.0))
                    .frame(false)
                    .desired_width(f32::INFINITY);
                let r = ui.add(edit);
                if first || !r.has_focus() {
                    r.request_focus();
                }
                let rule = ui.available_rect_before_wrap();
                ui.painter().hline(rule.x_range(), rule.top(), egui::Stroke::new(1.0, theme::HAIRLINE));
                ui.add_space(6.0);
            } else {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Connect to slide").small().color(theme::TEXT_MUTED));
                });
                ui.add_space(2.0);
            }
            let rows: Vec<usize> = (0..slides.count()).filter(|&i| asked(&state.query, i, slides.name(i))).collect();
            if rows.is_empty() {
                ui.label(egui::RichText::new("  No slide of that name").color(theme::TEXT_MUTED));
                return;
            }
            // What Enter takes, once something is typed.
            let enter = rows.iter().copied().find(|&i| open(i)).filter(|_| !state.query.trim().is_empty());
            // Taken off the input: Enter steps into groups on the slide.
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                picked = enter.map(Picked::Slide);
            }
            // Whole rows, however little room the area had the frame before.
            let tall = (ROWS * (ROW_H + 2.0)).min(ctx.screen_rect().height() - 90.0).max(ROW_H);
            egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
                for i in rows {
                    let note = if i == active { Some("This slide") } else { (!open(i)).then_some("Locked") };
                    let r = row(ui, i, slides.name(i), note, enter == Some(i));
                    // A long list opens at the slide the user is on: what
                    // it leads to is likely near.
                    if first && i == active {
                        r.scroll_to_me(Some(egui::Align::Center));
                    }
                    if r.clicked() && note.is_none() {
                        picked = Some(Picked::Slide(i));
                    }
                }
            });
        });
    });
    if first {
        // The first frame only measures it.
        ctx.request_repaint();
        return None;
    }
    let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    picked.or((esc || area.response.clicked_elsewhere()).then_some(Picked::Nothing))
}

/// One slide: its number, its name and, when it cannot be picked, why.
fn row(ui: &mut egui::Ui, i: usize, name: &str, note: Option<&str>, lit: bool) -> egui::Response {
    let sense = if note.is_none() { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), sense);
    let fill = if note.is_some() {
        Color32::TRANSPARENT
    } else if response.is_pointer_button_down_on() {
        theme::PRESSED
    } else if response.hovered() {
        theme::HOVER
    } else if lit {
        theme::on_fill()
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(theme::CONTROL_ROUNDING), fill);
    let small = egui::FontId::proportional(11.0);
    let mid = rect.center().y;
    p.text(egui::pos2(rect.min.x + NUM_W - 8.0, mid), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), small.clone(), theme::TEXT_FAINT);
    let right = match note {
        Some(note) => p.text(egui::pos2(rect.max.x - 8.0, mid), egui::Align2::RIGHT_CENTER, note, small, theme::TEXT_FAINT).min.x,
        None => rect.max.x,
    };
    let (text, ink) = match (name, note) {
        ("", None) => ("Untitled", theme::TEXT_MUTED),
        ("", Some(_)) => ("Untitled", theme::TEXT_FAINT),
        (name, None) => (name, theme::TEXT_PRIMARY),
        (name, Some(_)) => (name, theme::TEXT_FAINT),
    };
    let width = right - 8.0 - (rect.min.x + NUM_W);
    let galley = egui::WidgetText::from(egui::RichText::new(text).color(ink)).into_galley(ui, Some(egui::TextWrapMode::Truncate), width, egui::TextStyle::Body);
    let pos = egui::pos2(rect.min.x + NUM_W, mid - galley.size().y * 0.5);
    ui.painter().galley(pos, galley, ink);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::canvas::Canvas;

    /// Run the list for one frame with these events.
    fn frame(ctx: &egui::Context, state: &mut SlidePick, m: &CanvasManager, events: Vec<egui::Event>) -> Option<Picked> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            events,
            focused: true,
            ..Default::default()
        };
        let mut out = None;
        let _ = ctx.run(input, |ctx| out = show(ctx, state, egui::pos2(300.0, 200.0), m));
        out
    }

    fn click(ctx: &egui::Context, state: &mut SlidePick, m: &CanvasManager, pos: egui::Pos2) -> Option<Picked> {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let down = frame(ctx, state, m, vec![egui::Event::PointerMoved(pos), button(true)]);
        assert_eq!(down, None, "a press alone picks nothing");
        frame(ctx, state, m, vec![button(false)])
    }

    fn key(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]
    }

    fn slides(n: usize) -> CanvasManager {
        CanvasManager::for_tests((0..n).map(|_| Canvas::default()).collect())
    }

    /// The list drawn until it stands still, and where row `k` is.
    fn opened(m: &CanvasManager) -> (egui::Context, SlidePick, impl Fn(usize) -> egui::Pos2) {
        let (ctx, mut state) = (crate::ui::snapshot::context(), SlidePick::default());
        for _ in 0..3 {
            assert_eq!(frame(&ctx, &mut state, m, vec![]), None, "it stays up by itself");
        }
        let rect = ctx.memory(|mem| mem.area_rect(egui::Id::new("osn_slide_pick").with(ctx.viewport_id()))).unwrap();
        assert!(rect.height() >= (m.count() as f32).min(ROWS) * (ROW_H + 2.0) + 14.0, "every row of a short list is whole: {rect:?}");
        let (n, bottom, x) = (m.count(), rect.max.y - 8.0, rect.center().x);
        (ctx, state, move |k| egui::pos2(x, bottom - (n - k) as f32 * (ROW_H + 2.0) + ROW_H * 0.5))
    }

    #[test]
    fn a_click_picks_a_slide_that_can_be_connected_to() {
        let mut m = slides(4);
        m.set_locked(2, true);
        let (ctx, mut state, at) = opened(&m);
        assert_eq!(click(&ctx, &mut state, &m, at(0)), None, "the slide it is drawn on");
        assert_eq!(click(&ctx, &mut state, &m, at(2)), None, "a locked one");
        assert_eq!(click(&ctx, &mut state, &m, at(1)), Some(Picked::Slide(1)));
        assert_eq!(click(&ctx, &mut state, &m, at(3)), Some(Picked::Slide(3)));
    }

    #[test]
    fn esc_or_a_click_elsewhere_puts_it_away() {
        let m = slides(3);
        let (ctx, mut state, _) = opened(&m);
        assert_eq!(click(&ctx, &mut state, &m, egui::pos2(900.0, 650.0)), Some(Picked::Nothing));
        let (ctx, mut state, _) = opened(&m);
        assert_eq!(frame(&ctx, &mut state, &m, key(egui::Key::Escape)), Some(Picked::Nothing));
        assert!(!ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    }

    #[test]
    fn a_long_list_is_narrowed_down_by_typing() {
        let mut m = slides(40);
        m.rename(0, "Hands");
        m.rename(24, "Hands in motion");
        let (ctx, mut state, _) = opened(&m);
        assert_eq!(frame(&ctx, &mut state, &m, key(egui::Key::Enter)), None, "nothing typed yet");
        assert_eq!(frame(&ctx, &mut state, &m, vec![egui::Event::Text("hands".into())]), None);
        assert_eq!(frame(&ctx, &mut state, &m, key(egui::Key::Enter)), Some(Picked::Slide(24)), "not the slide it is drawn on");
        assert!(!ctx.input(|i| i.key_pressed(egui::Key::Enter)), "the slide gone to never sees the Enter");
    }

    #[test]
    fn slides_are_asked_for_by_number_or_by_words() {
        assert!(asked("", 4, "") && asked("5", 4, "") && asked(" 1", 11, "Poses"));
        assert!(asked("walk pos", 2, "Poses for the walk"));
        assert!(!asked("6", 4, "Poses") && !asked("walk run", 2, "Poses for the walk"));
    }
}
