//! Running the buttons' keys (`interaction::action_keys`) and the command palette's picks.

use super::*;

impl OnScreenNotesApp {
    /// Press the button a key is bound to (`interaction::action_keys`),
    /// as a click on it would. The arrange bar's and the pin bar's keys
    /// do something only while their bar would show.
    pub(super) fn apply_key_action(&mut self, action: interaction::action_keys::KeyAction, ctx: &egui::Context) {
        use crate::tools::arrange::Arrange;
        use interaction::action_keys::KeyAction as K;
        let say = |app: &mut Self, msg: String| app.toast = Some((msg, Instant::now()));
        let selecting = self.ws.tool.kind == crate::tools::ToolKind::Select
            && !self.ws.tool.select.sel.is_empty()
            && self.ws.tool.select.gesture.is_none();
        match action {
            K::Arrange(op) => {
                if selecting && self.may_edit() {
                    self.arrange_selection(op, ctx);
                }
            }
            K::Align(a) => {
                if selecting && self.may_edit() {
                    self.arrange_selection(if self.config.arrange_apart { Arrange::Slide(a) } else { Arrange::Align(a) }, ctx);
                }
            }
            K::Match(m) => {
                if selecting && self.may_edit() {
                    self.match_selection_size(m);
                }
            }
            K::KeepApart => {
                self.config.arrange_apart = !self.config.arrange_apart;
                let msg = if self.config.arrange_apart {
                    "Keep apart on: aligning slides objects until they touch"
                } else {
                    "Keep apart off: aligning lines objects up, even on top of each other"
                };
                say(self, msg.to_string());
            }
            K::DimUnselected => {
                self.config.dim_unselected = !self.config.dim_unselected;
                let msg = if self.config.dim_unselected {
                    "Dim the rest on: while objects are selected, everything else fades back"
                } else {
                    "Dim the rest off"
                };
                say(self, msg.to_string());
            }
            K::MoveToSlide => {
                if selecting && self.may_edit() {
                    self.ws.move_picker_pending = true;
                }
            }
            K::GoToLinked => match self.selected_portal().map(|p| p.id) {
                Some(id) => self.follow_portal(id, ctx),
                None => say(self, "Select a circle that leads to another slide first".to_string()),
            },
            K::Colour(i) => {
                if let Some(&c) = self.config.palette.get(i) {
                    let (color, size) = (self.ws.tool.color, self.ws.tool.size);
                    self.ws.tool.color = c;
                    self.restyle_selection(color, size);
                }
            }
            K::Size(n) => {
                let (color, size) = (self.ws.tool.color, self.ws.tool.size);
                interaction::zoom_pan::nudge_size(&mut self.ws.tool, f32::from(n));
                self.restyle_selection(color, size);
            }
            K::InsertMedia => self.open_media_dialog(),
            K::Highlight(t) => {
                let on = self.media_filter.flag(t);
                *on = !*on;
            }
            K::HighlightGroups => self.media_filter.groups = !self.media_filter.groups,
            K::HighlightTagged => self.media_filter.tagged = !self.media_filter.tagged,
            K::HighlightGone => self.media_filter.gone = !self.media_filter.gone,
            K::ResyncPureRef => {
                self.ws.commands.close();
                self.start_resync(self.canvases.active_index());
            }
            // Selecting changes nothing: a locked slide selects too.
            K::SelectHighlighted => self.select_media_matches(),
            K::SelectAll => self.select_all(),
            K::Hop(dir) => {
                if selecting {
                    // The way it looks, in a flipped view too.
                    use crate::tools::hop::Dir;
                    let f = self.ws.view_flip;
                    let dir = match dir {
                        Dir::Left if f.x => Dir::Right,
                        Dir::Right if f.x => Dir::Left,
                        Dir::Up if f.y => Dir::Down,
                        Dir::Down if f.y => Dir::Up,
                        d => d,
                    };
                    self.hop_selection(dir, ctx);
                }
            }
            K::StepIn => self.step_in(ctx),
            K::StepOut => {
                if selecting {
                    self.step_out(ctx);
                }
            }
            K::Background(n) => {
                self.config.bg_opacity = (self.config.bg_opacity + 0.1 * f32::from(n)).clamp(0.0, 1.0);
            }
            K::ResetBackground => self.config.bg_color = [0, 0, 0],
            K::UiScale(step) => {
                let to = if step == 0 { 1.0 } else { crate::config::ui_scale_step(self.config.ui_scale, step) };
                self.config.ui_scale = to;
                say(self, format!("UI size {:.0} %", to * 100.0));
            }
            K::NewSlide => self.new_slide(),
            K::LockAllSlides => self.toggle_lock_all(),
            K::ToggleSlidePanel => {
                self.config.slide_panel_open = !self.config.slide_panel_open;
                if self.config.slide_panel_open {
                    self.ws.ui_visible = true;
                }
            }
            K::ToggleSlideOrder => {
                use crate::config::SlideTabOrder;
                let recent = self.config.slide_tab_order == SlideTabOrder::RecentlyUsed;
                self.config.slide_tab_order = if recent { SlideTabOrder::Sequential } else { SlideTabOrder::RecentlyUsed };
                let msg = if recent { "Ctrl+Tab goes through slides in order" } else { "Ctrl+Tab goes to recently used slides" };
                say(self, msg.to_string());
            }
            K::SlideWindow => {
                if matches!(self.running, Some(WindowKind::Slide(_))) {
                    // Pressed in a slide window: it closes.
                    self.window_close = true;
                } else if !self.slide_windows.is_empty() {
                    // Pressed elsewhere: the one used last closes.
                    let last = self.last_window;
                    let at = self.slide_windows.iter().position(|s| s.win.id() == last).unwrap_or(self.slide_windows.len() - 1);
                    self.slide_windows.remove(at);
                } else {
                    self.open_slide_window(ctx, self.canvases.active_index(), true);
                }
            }
            // Once every window's frame is over (`cycle_window`): the
            // order needs all of them.
            K::CycleWindow(forward) => self.window_cycle = Some((self.running, forward)),
            K::NewSlideWindow => {
                // From a slide window: another on its slide.
                self.open_slide_window(ctx, self.canvases.active_index(), true);
            }
            K::SlideWindowRegion => self.begin_window_region(),
            K::NewLayer => {
                if self.may_edit() {
                    self.canvases.active_mut().add_layer();
                }
            }
            // Asks first when the layer has something on it.
            K::DeleteLayer => self.request_layer_delete(self.canvases.active().active_layer),
            K::MoveLayer(n) => {
                if self.may_edit() {
                    let c = self.canvases.active_mut();
                    let li = c.active_layer;
                    if let Some(to) = li.checked_add_signed(isize::from(n)).filter(|&to| to < c.layers.len()) {
                        c.move_layer(li, to);
                    }
                }
            }
            K::PinGoToSlide => {
                if let Some(id) = self.ws.pin_tool.one() {
                    let area = self.overlay_cache.canvas_rect(ctx).size();
                    self.open_pin_slide(id, area);
                }
            }
            K::PinThisSlideOnly => {
                if let Some(&id) = self.ws.pin_tool.selected.first() {
                    if let Some(local) = self.canvases.pinned().iter().find(|p| p.pin.id == id).map(|p| p.pin.local) {
                        self.set_picked_pins_local(!local);
                    }
                } else if selecting && self.selection_pinned() {
                    // Pinned objects selected where they are: their pins.
                    let local = self.selection_pin_local() != Some(true);
                    self.set_selection_pin_local(local);
                }
            }
            K::Nudge(px) => {
                // The way it looks: a flipped view moves it the other
                // way on the slide.
                let d = self.ws.view_flip.delta(egui::vec2(px[0], px[1]));
                // Picked pins move along (in the pins window, with ink).
                let pins = !self.ws.pin_tool.selected.is_empty() && self.ws.tool.kind == crate::tools::ToolKind::Select;
                let steps = self.canvases.undo_steps();
                if selecting && self.may_edit() {
                    self.nudge_selection([d.x, d.y], ctx.pixels_per_point());
                }
                if pins && self.canvases.active_editable() {
                    self.nudge_pins([d.x, d.y], ctx.pixels_per_point(), steps);
                }
            }
            K::ZoomToFit => self.zoom_to_fit(ctx),
            K::FlipView(upside_down) => self.toggle_view_flip(upside_down),
            K::ZoomToSelection => self.zoom_to_selection(ctx),
            K::Flip(vertical) => {
                if selecting {
                    self.flip_selection(vertical);
                }
            }
            K::Rotate(right) => {
                if selecting {
                    self.rotate_selection(right);
                }
            }
            K::Tag => {
                if selecting && self.may_edit() {
                    self.ws.ui_visible = true;
                    self.ws.tag_edit = Some(ui::arrange_bar::TagEdit::new(&self.selection_tags()));
                }
            }
            K::PictureColours => {
                if selecting {
                    self.toggle_picture_colours();
                }
            }
            K::FindSimilar => self.find_similar(),
            K::Crop => {
                if selecting {
                    self.start_crop();
                }
            }
            K::OpenInWindow => {
                if selecting {
                    self.show_selection_in_window(ctx);
                }
            }
            K::FindCopies => {
                self.ws.commands.close();
                self.ws.find.find_copies();
            }
            K::TextBox => {
                self.ws.tool.text_box = !self.ws.tool.text_box;
                self.apply_text_box_to_selection();
                let msg = if self.ws.tool.text_box { "Text in a box: on" } else { "Text in a box: off" };
                say(self, msg.to_string());
            }
            K::Onion => self.toggle_onion(),
            K::CommandPalette => self.ws.commands.open(),
            K::Find => {
                self.ws.commands.close();
                self.ws.find.open();
            }
            K::Group(on) => {
                if selecting {
                    self.group_selection(on);
                }
            }
            K::TagList => {
                self.ws.commands.close();
                self.ws.find.open_tags();
            }
            K::MoveSlide(step) => {
                let from = self.canvases.active_index();
                if let Some(to) = from.checked_add_signed(isize::from(step)).filter(|&to| to < self.canvases.count()) {
                    self.move_slide(from, to);
                }
            }
        }
    }

    /// Run what was picked in the command palette, as its key or button
    /// would.
    pub(super) fn run_command(&mut self, cmd: ui::command_palette::Command, ctx: &egui::Context, canvas_rect: egui::Rect) {
        use ui::command_palette::Command as C;
        let ppp = ctx.pixels_per_point();
        let sel = |app: &mut Self, action: SelAction| {
            // Copying changes nothing; the rest want a slide that takes edits.
            if matches!(action, SelAction::Copy | SelAction::CopyToNewSlide) || app.may_edit() {
                app.apply_sel_action(action, canvas_rect, ppp);
            }
        };
        // A pad put away earlier this frame is in its slide first.
        self.finish_pads();
        match cmd {
            C::Key(k) => self.apply_key_action(k, ctx),
            C::Tool(kind, style) => {
                self.ws.tool.kind = kind;
                if let Some(s) = style {
                    self.ws.tool.style = s;
                }
            }
            C::Eyedropper => self.ws.tool.eyedropper_pending = true,
            // An open pad takes undo and redo for its own strokes.
            C::Undo | C::Redo if self.ws.pad.is_open() => self.pad_undo(cmd == C::Redo),
            // While cropping they wait: Esc first.
            C::Undo | C::Redo if self.ws.crop.is_open() => {}
            // Right after a slide was deleted, undo brings it back.
            C::Undo if self.canvases.undo_restores_slide() => self.restore_deleted_slide(),
            C::RestoreSlide => self.restore_deleted_slide(),
            C::CompressPictures => self.request_compress(),
            C::DeleteOriginals => self.request_delete_originals(),
            C::PutBackOriginals => self.restore_originals(),
            C::Undo | C::Redo => {
                if self.may_edit() {
                    if cmd == C::Undo { self.canvases.undo_active() } else { self.canvases.redo_active() }
                    self.ws.restyle_run = None;
                    self.ws.nudge_run = None;
                }
            }
            C::ClearLayer => self.request_layer_clear(),
            C::DeleteSlide => {
                if self.may_edit() {
                    self.request_slide_delete();
                }
            }
            C::LockSlide => self.toggle_lock(),
            C::RenameSlide if self.canvases.in_view() => {
                self.toast = Some(("Name slides in the main window's slide panel".to_string(), Instant::now()));
            }
            C::RenameSlide => {
                let i = self.canvases.active_index();
                self.ws.slide_panel.start_rename(i, self.canvases.name(i));
                self.config.slide_panel_open = true;
                self.ws.ui_visible = true;
            }
            C::ResetView => {
                let (pan, zoom) = self.canvases.active_view_mut();
                *zoom = 1.0;
                *pan = [0.0, 0.0];
            }
            C::FreezeFrame => {
                if self.may_edit() {
                    self.queue_freeze(ppp);
                }
            }
            C::ToggleUi => self.ws.ui_visible = !self.ws.ui_visible,
            C::TogglePins => self.toggle_pins_window(),
            C::Duplicate => sel(self, SelAction::Duplicate),
            C::CopyToNewSlide => sel(self, SelAction::CopyToNewSlide),
            C::TogglePin => sel(self, SelAction::TogglePin),
            C::ToFront => sel(self, SelAction::ToFront),
            C::ToBack => sel(self, SelAction::ToBack),
            C::DeleteSelection => sel(self, SelAction::Delete),
            C::ShapeSnap => {
                self.config.shape_snap = !self.config.shape_snap;
                self.ws.tool.shape_snap = self.config.shape_snap;
                let msg = if self.config.shape_snap { "Shape snap on" } else { "Shape snap off" };
                self.toast = Some((msg.to_string(), Instant::now()));
            }
            C::ArrowRoute(kind) => {
                self.config.arrow_route = kind;
                self.ws.tool.route_kind = kind;
                self.apply_route_to_selection(kind);
                self.toast = Some((format!("Arrows: {}", kind.name().to_lowercase()), Instant::now()));
            }
            C::ArrowSnap => {
                self.config.arrow_snap = !self.config.arrow_snap;
                self.ws.tool.select.arrow_snap = self.config.arrow_snap;
                let msg = if self.config.arrow_snap { "Arrows attach to objects" } else { "Arrows stay where they are drawn" };
                self.toast = Some((msg.to_string(), Instant::now()));
            }
            C::FollowArrows => {
                self.config.follow_arrows = !self.config.follow_arrows;
                let msg = if self.config.follow_arrows { "The arrow keys follow arrows" } else { "The arrow keys go to the nearest object" };
                self.toast = Some((msg.to_string(), Instant::now()));
            }
            C::KeepProportions => {
                self.config.keep_proportions = !self.config.keep_proportions;
                self.ws.tool.select.keep_proportions = self.config.keep_proportions;
                let msg = if self.config.keep_proportions { "Keep proportions on" } else { "Keep proportions off: handles stretch" };
                self.toast = Some((msg.to_string(), Instant::now()));
            }
            C::GoTo(i) => self.canvases.go_to(i),
            C::NewPad => self.new_pad(ctx, canvas_rect),
            C::DrawOnPicture => self.draw_on_selected_picture(),
            C::FindArtist => self.find_artists(),
        }
    }
}
