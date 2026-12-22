//! Keys for the buttons: the arrange bar's, the toolbar's (other than
//! the tools), and the slide panel's, layer panel's, slide window's and
//! pin bar's. Each binding is in `hotkeys.toml` (`[arrange]`,
//! `[toolbar]`, `[canvas]`), unbound until set; a key only says which
//! button it presses, and the app runs it as the click would. The
//! Select tool's nudge keys come through here too (bound by default);
//! its hop and step keys are read in `app::keys`, which lets them win
//! over the rest while objects are selected.

use crate::canvas::shape::MediaType;
use crate::input::hotkeys_config::{Binding, ParsedHotkeys};
use crate::tools::arrange::{Align, Arrange, Match};

/// A button pressed by its key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyAction {
    /// Pack, group by type or distribute the selection.
    Arrange(Arrange),
    /// Align it: lined up or kept apart, as the bar's switch says.
    Align(Align),
    Match(Match),
    /// Flip the arrange bar's "keep apart" switch.
    KeepApart,
    /// Flip the arrange bar's "dim the rest" switch.
    DimUnselected,
    /// Open "Move to slide…".
    MoveToSlide,
    /// Go to the slide the selected circle leads to.
    GoToLinked,
    /// Pick the palette's colour at this index.
    Colour(usize),
    /// Pen size (or the spotlight's) one wheel notch up (+1) or down (−1).
    Size(i8),
    InsertMedia,
    Highlight(MediaType),
    /// Highlight every group, or stop.
    HighlightGroups,
    /// Highlight everything tagged, or stop.
    HighlightTagged,
    SelectHighlighted,
    /// Background opacity 10 % up (+1) or down (−1).
    Background(i8),
    ResetBackground,
    /// A new slide after the active one.
    NewSlide,
    /// Lock every slide, or unlock them all.
    LockAllSlides,
    ToggleSlidePanel,
    ToggleSlideOrder,
    SlideWindow,
    /// Drag a box on the canvas for the slide window to show.
    SlideWindowRegion,
    NewSlideWindow,
    /// Focus the app's next window (`true`) or previous one.
    CycleWindow(bool),
    NewLayer,
    DeleteLayer,
    /// Move the active layer one place up (+1) or down (−1).
    MoveLayer(i8),
    PinGoToSlide,
    PinThisSlideOnly,
    /// Move the Select tool's selection by this many screen pixels.
    Nudge([f32; 2]),
    /// Glide the view to show the whole slide.
    ZoomToFit,
    /// Mirror the view left to right (`false`) or upside down, or back
    /// (`ui::view_flip`; the slide is not changed).
    FlipView(bool),
    /// Glide the view to show the selection.
    ZoomToSelection,
    /// Mirror the selection left to right (`false`) or top to bottom.
    Flip(bool),
    /// Turn the selection a quarter turn right (`true`) or left.
    Rotate(bool),
    /// Show the selected picture's colours.
    PictureColours,
    /// Type the selection's tags.
    Tag,
    /// Find pictures like the selected one, or else the copied one.
    FindSimilar,
    /// Crop the selected picture or pad.
    Crop,
    /// Show the selection in the slide window.
    OpenInWindow,
    /// Text labels in a box, or not.
    TextBox,
    /// Move the active slide one place toward the first (−1) or last (+1).
    MoveSlide(i8),
    /// Open find on the list of every tag.
    TagList,
    /// List every set of duplicate pictures.
    FindCopies,
    /// Resync the active slide from its PureRef board.
    ResyncPureRef,
    /// Highlight what is gone from the slide's PureRef board.
    HighlightGone,
    /// Make the selection one group (`true`), or take it out of its groups.
    Group(bool),
    /// Onion skin on / off for every GIF and video.
    Onion,
    /// Open the command palette.
    CommandPalette,
    /// Open the find bar.
    Find,
    /// Select everything on the active layer.
    SelectAll,
    /// Select the next object that way of the selection.
    Hop(crate::tools::hop::Dir),
    /// Select what is mid-view, or step inside the selected group.
    StepIn,
    /// Inside a group: select the whole group again.
    StepOut,
    /// The UI one step bigger (+1), smaller (−1), or back to 100 % (0).
    UiScale(i8),
}

/// The nudge keys' directions, in `CanvasBindings::nudge_1px` order.
const NUDGE_DIRS: [[f32; 2]; 4] = [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]];

/// Every button `key` with `mods` presses, in a fixed order.
pub fn collect(key: egui::Key, mods: egui::Modifiers, keys: &ParsedHotkeys, out: &mut Vec<KeyAction>) {
    let hit = |b: Option<Binding>| b.is_some_and(|b| b.matches(key, mods));
    let (a, t, c) = (&keys.arrange, &keys.toolbar, &keys.canvas);
    let table = [
        (a.pack, KeyAction::Arrange(Arrange::Pack)),
        (a.group_by_type, KeyAction::Arrange(Arrange::GroupByType)),
        (a.group_by_tags, KeyAction::Arrange(Arrange::GroupByTags)),
        (a.keep_apart, KeyAction::KeepApart),
        (a.align_left, KeyAction::Align(Align::Left)),
        (a.align_center_x, KeyAction::Align(Align::CenterX)),
        (a.align_right, KeyAction::Align(Align::Right)),
        (a.align_top, KeyAction::Align(Align::Top)),
        (a.align_center_y, KeyAction::Align(Align::CenterY)),
        (a.align_bottom, KeyAction::Align(Align::Bottom)),
        (a.distribute_x, KeyAction::Arrange(Arrange::DistributeX)),
        (a.distribute_y, KeyAction::Arrange(Arrange::DistributeY)),
        (a.match_narrowest_width, KeyAction::Match(Match::NarrowestWidth)),
        (a.match_widest_width, KeyAction::Match(Match::WidestWidth)),
        (a.match_shortest_height, KeyAction::Match(Match::ShortestHeight)),
        (a.match_tallest_height, KeyAction::Match(Match::TallestHeight)),
        (a.move_to_slide, KeyAction::MoveToSlide),
        (a.go_to_linked, KeyAction::GoToLinked),
        (a.flip_horizontal, KeyAction::Flip(false)),
        (a.flip_vertical, KeyAction::Flip(true)),
        (a.rotate_left, KeyAction::Rotate(false)),
        (a.rotate_right, KeyAction::Rotate(true)),
        (a.picture_colours, KeyAction::PictureColours),
        (a.tag, KeyAction::Tag),
        (a.find_similar, KeyAction::FindSimilar),
        (a.crop, KeyAction::Crop),
        (a.open_in_window, KeyAction::OpenInWindow),
        (a.dim_unselected, KeyAction::DimUnselected),
    ];
    out.extend(table.into_iter().filter(|(b, _)| hit(*b)).map(|(_, act)| act));
    for (i, b) in t.colour.iter().enumerate() {
        if hit(*b) {
            out.push(KeyAction::Colour(i));
        }
    }
    for (b, ty) in t.highlight.iter().zip(MediaType::ALL) {
        if hit(*b) {
            out.push(KeyAction::Highlight(ty));
        }
    }
    let table = [
        (t.size_up, KeyAction::Size(1)),
        (t.size_down, KeyAction::Size(-1)),
        (t.insert_media, KeyAction::InsertMedia),
        (t.select_highlighted, KeyAction::SelectHighlighted),
        (t.highlight_groups, KeyAction::HighlightGroups),
        (t.highlight_tagged, KeyAction::HighlightTagged),
        (t.background_up, KeyAction::Background(1)),
        (t.background_down, KeyAction::Background(-1)),
        (t.reset_background, KeyAction::ResetBackground),
        (t.text_box, KeyAction::TextBox),
        (c.zoom_to_fit, KeyAction::ZoomToFit),
        (c.flip_view_x, KeyAction::FlipView(false)),
        (c.flip_view_y, KeyAction::FlipView(true)),
        (c.zoom_to_selection, KeyAction::ZoomToSelection),
        (c.media_onion, KeyAction::Onion),
        (c.command_palette, KeyAction::CommandPalette),
        (c.find, KeyAction::Find),
        (c.select_all, KeyAction::SelectAll),
        (c.group, KeyAction::Group(true)),
        (c.ungroup, KeyAction::Group(false)),
        (c.move_slide_up, KeyAction::MoveSlide(-1)),
        (c.tag_list, KeyAction::TagList),
        (c.find_duplicates, KeyAction::FindCopies),
        (c.resync_pureref, KeyAction::ResyncPureRef),
        (c.move_slide_down, KeyAction::MoveSlide(1)),
        (c.new_slide, KeyAction::NewSlide),
        (c.lock_all_slides, KeyAction::LockAllSlides),
        (c.toggle_slide_panel, KeyAction::ToggleSlidePanel),
        (c.toggle_slide_order, KeyAction::ToggleSlideOrder),
        (c.slide_window, KeyAction::SlideWindow),
        (c.slide_window_region, KeyAction::SlideWindowRegion),
        (c.new_slide_window, KeyAction::NewSlideWindow),
        (c.next_window, KeyAction::CycleWindow(true)),
        (c.prev_window, KeyAction::CycleWindow(false)),
        (c.new_layer, KeyAction::NewLayer),
        (c.delete_layer, KeyAction::DeleteLayer),
        (c.move_layer_up, KeyAction::MoveLayer(1)),
        (c.move_layer_down, KeyAction::MoveLayer(-1)),
        (c.pin_go_to_slide, KeyAction::PinGoToSlide),
        (c.pin_this_slide_only, KeyAction::PinThisSlideOnly),
        (c.ui_scale_up, KeyAction::UiScale(1)),
        (c.ui_scale_down, KeyAction::UiScale(-1)),
        (c.ui_scale_reset, KeyAction::UiScale(0)),
    ];
    out.extend(table.into_iter().filter(|(b, _)| hit(*b)).map(|(_, act)| act));
    for (bindings, step) in [(&c.nudge_1px, 1.0), (&c.nudge_10px, 10.0)] {
        for (b, [x, y]) in bindings.iter().zip(NUDGE_DIRS) {
            if hit(*b) {
                out.push(KeyAction::Nudge([x * step, y * step]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::hotkeys_config::HotkeysConfig;

    fn press(keys: &ParsedHotkeys, key: egui::Key, mods: egui::Modifiers) -> Vec<KeyAction> {
        let mut out = Vec::new();
        collect(key, mods, keys, &mut out);
        out
    }

    #[test]
    fn unbound_by_default() {
        let keys = HotkeysConfig::default().parsed();
        for key in [egui::Key::A, egui::Key::Num1, egui::Key::OpenBracket, egui::Key::F5] {
            for mods in [egui::Modifiers::NONE, egui::Modifiers::ALT, egui::Modifiers::SHIFT] {
                assert_eq!(press(&keys, key, mods), vec![], "{key:?} {mods:?}");
            }
        }
    }

    #[test]
    fn a_bound_key_presses_its_button() {
        let cfg: HotkeysConfig = toml::from_str(
            "[arrange]\nalign_left = \"alt+a\"\nmatch_tallest_height = \"alt+shift+h\"\n\
             [toolbar]\ncolour_3 = \"shift+3\"\nhighlight_gifs = \"alt+g\"\nsize_down = \"[\"\n\
             [canvas]\nmove_layer_down = \"alt+end\"\n",
        )
        .unwrap();
        let keys = cfg.parsed();
        let alt = egui::Modifiers::ALT;
        assert_eq!(press(&keys, egui::Key::A, alt), vec![KeyAction::Align(Align::Left)]);
        assert_eq!(press(&keys, egui::Key::A, egui::Modifiers::NONE), vec![], "modifiers must match");
        assert_eq!(press(&keys, egui::Key::H, alt | egui::Modifiers::SHIFT), vec![KeyAction::Match(Match::TallestHeight)]);
        assert_eq!(press(&keys, egui::Key::Num3, egui::Modifiers::SHIFT), vec![KeyAction::Colour(2)]);
        assert_eq!(press(&keys, egui::Key::G, alt), vec![KeyAction::Highlight(MediaType::Gif)]);
        assert_eq!(press(&keys, egui::Key::OpenBracket, egui::Modifiers::NONE), vec![KeyAction::Size(-1)]);
        assert_eq!(press(&keys, egui::Key::End, alt), vec![KeyAction::MoveLayer(-1)]);
    }

    #[test]
    fn zoom_keys_are_bound_by_default() {
        let keys = HotkeysConfig::default().parsed();
        let ctrl = egui::Modifiers::CTRL;
        assert_eq!(press(&keys, egui::Key::Num1, ctrl), vec![KeyAction::ZoomToFit]);
        assert_eq!(press(&keys, egui::Key::Num2, ctrl), vec![KeyAction::ZoomToSelection]);
        assert_eq!(press(&keys, egui::Key::Num1, egui::Modifiers::NONE), vec![], "1 alone is the opacity key");
        assert_eq!(press(&keys, egui::Key::G, ctrl), vec![KeyAction::Group(true)]);
        assert_eq!(press(&keys, egui::Key::K, ctrl), vec![KeyAction::CommandPalette]);
        assert_eq!(press(&keys, egui::Key::F, ctrl), vec![KeyAction::Find]);
        assert_eq!(press(&keys, egui::Key::F, ctrl | egui::Modifiers::SHIFT), vec![], "Ctrl+Shift+F is the freeze");
        assert_eq!(press(&keys, egui::Key::G, ctrl | egui::Modifiers::SHIFT), vec![KeyAction::Group(false)]);
        assert_eq!(press(&keys, egui::Key::A, ctrl), vec![KeyAction::SelectAll]);
        assert_eq!(press(&keys, egui::Key::Backtick, ctrl), vec![KeyAction::CycleWindow(true)]);
        assert_eq!(press(&keys, egui::Key::Backtick, ctrl | egui::Modifiers::SHIFT), vec![KeyAction::CycleWindow(false)]);
        let cfg: HotkeysConfig = toml::from_str("[canvas]\nselect_all = \"alt+shift+a\"\n").unwrap();
        let rebound = cfg.parsed();
        assert_eq!(press(&rebound, egui::Key::A, ctrl), vec![], "rebound: Ctrl+A is free");
        assert_eq!(press(&rebound, egui::Key::A, egui::Modifiers::ALT | egui::Modifiers::SHIFT), vec![KeyAction::SelectAll]);
        let cfg: HotkeysConfig = toml::from_str("[canvas]\nmove_slide_up = \"alt+pageup\"\nmove_slide_down = \"alt+pagedown\"\n").unwrap();
        let keys = cfg.parsed();
        assert_eq!(press(&keys, egui::Key::PageUp, egui::Modifiers::ALT), vec![KeyAction::MoveSlide(-1)]);
        assert_eq!(press(&keys, egui::Key::PageDown, egui::Modifiers::ALT), vec![KeyAction::MoveSlide(1)]);
    }

    #[test]
    fn alt_arrows_nudge_by_one_and_shift_arrows_by_ten() {
        let keys = HotkeysConfig::default().parsed();
        let shift = egui::Modifiers::SHIFT;
        let alt = egui::Modifiers::ALT;
        assert_eq!(press(&keys, egui::Key::ArrowLeft, alt), vec![KeyAction::Nudge([-1.0, 0.0])]);
        assert_eq!(press(&keys, egui::Key::ArrowDown, alt), vec![KeyAction::Nudge([0.0, 1.0])]);
        assert_eq!(press(&keys, egui::Key::ArrowLeft, egui::Modifiers::NONE), vec![], "plain arrows hop (app::keys)");
        assert_eq!(press(&keys, egui::Key::ArrowUp, shift), vec![KeyAction::Nudge([0.0, -10.0])]);
        assert_eq!(press(&keys, egui::Key::ArrowRight, shift), vec![KeyAction::Nudge([10.0, 0.0])]);
        assert_eq!(press(&keys, egui::Key::ArrowRight, egui::Modifiers::CTRL), vec![], "Ctrl+arrows are not nudges");
        let cfg: HotkeysConfig = toml::from_str("[canvas]\nnudge_left_1px = \"j\"\nnudge_left_10px = \"\"\n").unwrap();
        let keys = cfg.parsed();
        assert_eq!(press(&keys, egui::Key::J, egui::Modifiers::NONE), vec![KeyAction::Nudge([-1.0, 0.0])]);
        assert_eq!(press(&keys, egui::Key::ArrowLeft, alt), vec![], "rebound");
        assert_eq!(press(&keys, egui::Key::ArrowLeft, shift), vec![], "unbound");
    }
}
