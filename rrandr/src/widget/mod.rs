pub mod checkbutton;
pub mod details_box;
pub mod details_child;
pub mod dialog;
pub mod disabled_output_area;
pub mod icon_text;
pub mod mode_selector;
pub mod output_area;
pub mod position_entry;
pub mod switch;

use gtk::gdk::{Key, ModifierType};
use gtk::DirectionType;

use crate::data::output::Output;

/// Selects the first or last output when entering an unfocused area via
/// keyboard navigation. Returns `true` if focus was handled.
pub(crate) fn try_focus_output_area(
    outputs: &[Output],
    has_focus: bool,
    direction: DirectionType,
    select: impl FnOnce(&Output),
) -> bool {
    if has_focus || outputs.is_empty() {
        return false;
    }
    let next = match direction {
        DirectionType::TabBackward | DirectionType::Up | DirectionType::Left => outputs.last(),
        _ => outputs.first(),
    };
    if let Some(next) = next {
        select(next);
        return true;
    }
    false
}

pub(crate) fn output_for_tab(
    outputs: &[Output],
    selected: Option<&Output>,
    keyval: Key,
    state: ModifierType,
) -> Option<Output> {
    if !matches!(keyval, Key::Tab | Key::ISO_Left_Tab) {
        return None;
    }
    let reverse = keyval == Key::ISO_Left_Tab || state.contains(ModifierType::SHIFT_MASK);
    let cur = selected.and_then(|s| outputs.iter().position(|o| o == s));
    let next_idx = match (cur, reverse) {
        (Some(i), false) if i + 1 < outputs.len() => Some(i + 1),
        (Some(i), true) if i > 0 => Some(i - 1),
        (None, false) if !outputs.is_empty() => Some(0),
        (None, true) if !outputs.is_empty() => Some(outputs.len() - 1),
        _ => None,
    };
    next_idx.map(|i| outputs[i].clone())
}
