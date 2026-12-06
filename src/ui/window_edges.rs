//! Resizing a window that has no frame by dragging its edges.
//!
//! The app's windows are borderless (`with_decorations(false)`), and on
//! Windows winit gives such a window no resize border: its client area
//! covers the whole window, so the OS finds no edge to grab, whatever
//! `with_resizable` says. Each window draws its own bands instead.

/// Width of the band along each edge that resizes the window.
const EDGE: f32 = 6.0;

/// Bands along the window's edges and corners that resize it, as a frame
/// would: each a small area of its own over everything else, so presses
/// anywhere else still reach the canvas. None while the window is
/// maximized or full screen, which have no edges to drag.
pub fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized == Some(true) || i.viewport().fullscreen == Some(true)) {
        return;
    }
    let rect = ctx.screen_rect();
    let (l, r, t, b) = (rect.min.x, rect.max.x, rect.min.y, rect.max.y);
    // Corners take twice the band, so they are easy to catch.
    let c = EDGE * 2.0;
    let band = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
    let zones = [
        (band(l, t, l + c, t + c), D::NorthWest, C::ResizeNorthWest),
        (band(r - c, t, r, t + c), D::NorthEast, C::ResizeNorthEast),
        (band(l, b - c, l + c, b), D::SouthWest, C::ResizeSouthWest),
        (band(r - c, b - c, r, b), D::SouthEast, C::ResizeSouthEast),
        (band(l + c, t, r - c, t + EDGE), D::North, C::ResizeNorth),
        (band(l + c, b - EDGE, r - c, b), D::South, C::ResizeSouth),
        (band(l, t + c, l + EDGE, b - c), D::West, C::ResizeWest),
        (band(r - EDGE, t + c, r, b - c), D::East, C::ResizeEast),
    ];
    for (i, (zone, dir, cursor)) in zones.into_iter().enumerate() {
        egui::Area::new(egui::Id::new(("osn_window_edge", i)))
            .order(egui::Order::Foreground)
            .fixed_pos(zone.min)
            .constrain(false)
            .show(ctx, |ui| {
                let (_, response) = ui.allocate_exact_size(zone.size(), egui::Sense::drag());
                // egui hands a widget presses up to `interact_radius`
                // outside it too, where the canvas, which checks the
                // layer under the pointer, would start a stroke as well.
                // Only the band itself is the edge's.
                let (hover, origin) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin()));
                let on_band = |p: Option<egui::Pos2>| p.is_some_and(|p| zone.contains(p));
                let mine = if response.dragged() { on_band(origin) } else { response.hovered() && on_band(hover) };
                if mine {
                    ui.ctx().set_cursor_icon(cursor);
                }
                if response.drag_started_by(egui::PointerButton::Primary) && on_band(origin) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, PointerButton, ResizeDirection, ViewportCommand, ViewportId, ViewportInfo};

    /// Runs frames of a 1200×800 window showing only the edges, one per
    /// batch of events. Returns the cursor after each frame and every
    /// viewport command sent.
    fn run(maximized: bool, frames: Vec<Vec<Event>>) -> (egui::Context, Vec<egui::CursorIcon>, Vec<ViewportCommand>) {
        let ctx = egui::Context::default();
        let (mut cursors, mut commands) = (Vec::new(), Vec::new());
        for (i, events) in frames.into_iter().enumerate() {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                time: Some(i as f64 * 0.016),
                events,
                ..Default::default()
            };
            input.viewports.insert(ViewportId::ROOT, ViewportInfo { maximized: Some(maximized), ..Default::default() });
            let out = ctx.run(input, |ctx| resize_edges(ctx));
            cursors.push(out.platform_output.cursor_icon);
            if let Some(v) = out.viewport_output.get(&ViewportId::ROOT) {
                commands.extend(v.commands.iter().cloned());
            }
        }
        (ctx, cursors, commands)
    }

    fn press(p: egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// Dragging from `at` to `to`: the cursor shown over `at` and the
    /// resize asked for.
    fn drag(maximized: bool, at: egui::Pos2, to: egui::Pos2) -> (egui::Context, Vec<egui::CursorIcon>, Vec<ViewportCommand>) {
        run(maximized, vec![
            vec![Event::PointerMoved(at)],
            vec![Event::PointerMoved(at)],
            vec![press(at, true)],
            vec![Event::PointerMoved(to)],
            vec![press(to, false)],
        ])
    }

    /// A press at `p` is the UI's, as the canvas checks it
    /// (`app::pointer`).
    fn on_ui(ctx: &egui::Context, p: egui::Pos2) -> bool {
        ctx.layer_id_at(p).is_some_and(|l| l.order > egui::Order::Background)
    }

    fn resizes(commands: &[ViewportCommand]) -> Vec<ResizeDirection> {
        commands.iter().filter_map(|c| if let ViewportCommand::BeginResize(d) = c { Some(*d) } else { None }).collect()
    }

    #[test]
    fn dragging_an_edge_or_corner_resizes_that_way() {
        use egui::CursorIcon as C;
        use ResizeDirection as D;
        for (at, cursor, dir) in [
            (pos2(2.0, 400.0), C::ResizeWest, D::West),
            (pos2(1198.0, 400.0), C::ResizeEast, D::East),
            (pos2(600.0, 2.0), C::ResizeNorth, D::North),
            (pos2(600.0, 798.0), C::ResizeSouth, D::South),
            (pos2(1195.0, 795.0), C::ResizeSouthEast, D::SouthEast),
            (pos2(5.0, 5.0), C::ResizeNorthWest, D::NorthWest),
        ] {
            let (ctx, cursors, commands) = drag(false, at, at + egui::vec2(40.0, 40.0));
            assert_eq!(cursors[1], cursor, "cursor over {at:?}");
            assert_eq!(resizes(&commands), vec![dir], "drag from {at:?}");
            // The canvas treats a press there as the UI's, so it draws nothing.
            assert!(on_ui(&ctx, at), "{at:?} is UI");
        }
    }

    #[test]
    fn the_rest_of_the_window_is_left_to_the_canvas() {
        let at = pos2(600.0, 400.0);
        let (ctx, cursors, commands) = drag(false, at, pos2(640.0, 440.0));
        assert_eq!(cursors[1], egui::CursorIcon::Default);
        assert!(resizes(&commands).is_empty());
        assert!(!on_ui(&ctx, at));
        // Just inside the band is the canvas too, though egui hands the
        // band presses that near it.
        let (ctx, cursors, commands) = drag(false, pos2(EDGE + 1.0, 400.0), pos2(60.0, 400.0));
        assert_eq!(cursors[1], egui::CursorIcon::Default);
        assert_eq!(cursors[3], egui::CursorIcon::Default);
        assert!(resizes(&commands).is_empty());
        assert!(!on_ui(&ctx, pos2(EDGE + 1.0, 400.0)));
    }

    #[test]
    fn no_edges_while_maximized() {
        let at = pos2(2.0, 400.0);
        let (ctx, cursors, commands) = drag(true, at, pos2(40.0, 400.0));
        assert_eq!(cursors[1], egui::CursorIcon::Default);
        assert!(resizes(&commands).is_empty());
        assert!(!on_ui(&ctx, at));
    }
}
