use glib::object::ObjectExt;
use glib::{closure_local, wrapper, Object, ValueDelegate};
use gtk::subclass::prelude::ObjectSubclassIsExt;
use gtk::{glib, Accessible, Buildable, ConstraintTarget, Widget};

use crate::data::values::I16;

#[derive(ValueDelegate, Clone, Copy)]
#[value_delegate(from = u8)]
pub enum Axis {
    X,
    Y,
}

impl From<u8> for Axis {
    fn from(v: u8) -> Self {
        match v {
            0 => Axis::X,
            1 => Axis::Y,
            x => panic!("Not an axis value: {x}"),
        }
    }
}

impl<'a> From<&'a Axis> for u8 {
    fn from(v: &'a Axis) -> Self { *v as u8 }
}

impl From<Axis> for u8 {
    fn from(v: Axis) -> Self { v as u8 }
}

impl From<usize> for Axis {
    fn from(v: usize) -> Self {
        match v {
            0 => Axis::X,
            1 => Axis::Y,
            x => panic!("Not an axis value: {x}"),
        }
    }
}

impl From<Axis> for usize {
    fn from(v: Axis) -> Self { v as usize }
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::num::IntErrorKind;
    use std::sync::OnceLock;
    use std::time::Duration;

    use gettextrs::gettext;
    use glib::subclass::object::{ObjectImpl, ObjectImplExt};
    use glib::subclass::types::{ObjectSubclass, ObjectSubclassExt};
    use glib::subclass::Signal;
    use glib::types::StaticType;
    use glib::{clone, object_subclass, timeout_add_local_once, SignalHandlerId, SourceId};
    use gtk::prelude::{BoxExt, EditableExt, EditableExtManual, EntryExt, ObjectExt, WidgetExt};
    use gtk::subclass::widget::{WidgetClassExt, WidgetImpl};
    use gtk::{
        glib, BinLayout, Box, Entry, EventControllerFocus, InputPurpose, Orientation, Widget,
    };

    use super::Axis;
    use crate::data::values::I16;

    const UPDATE_DELAY: Duration = Duration::from_millis(500);

    pub struct PositionEntry {
        pub(super) max_x: Cell<i16>,
        pub(super) max_y: Cell<i16>,
        entries: [Entry; 2],
        pending: RefCell<[Option<(SourceId, i16)>; 2]>,
        insert_handler_ids: RefCell<[Option<SignalHandlerId>; 2]>,
        delete_handler_ids: RefCell<[Option<SignalHandlerId>; 2]>,
    }

    impl Default for PositionEntry {
        fn default() -> Self {
            Self {
                max_x: Cell::default(),
                max_y: Cell::default(),
                entries: [
                    create_entry(&gettext("Horizontal position"), "x"),
                    create_entry(&gettext("Vertical position"), "y"),
                ],
                pending: RefCell::default(),
                insert_handler_ids: RefCell::default(),
                delete_handler_ids: RefCell::default(),
            }
        }
    }

    #[object_subclass]
    impl ObjectSubclass for PositionEntry {
        type ParentType = Widget;
        type Type = super::PositionEntry;

        const NAME: &'static str = "RrrPositionEntry";

        fn class_init(klass: &mut Self::Class) { klass.set_layout_manager_type::<BinLayout>(); }
    }

    impl ObjectImpl for PositionEntry {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![Signal::builder("coordinate-changed")
                    .param_types([Axis::static_type(), I16::static_type()])
                    .build()]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let linkbox =
                Box::builder().orientation(Orientation::Horizontal).css_classes(["linked"]).build();
            linkbox.append(&self.entries[usize::from(Axis::X)]);
            linkbox.append(&self.entries[usize::from(Axis::Y)]);
            linkbox.set_parent(&*self.obj());

            for (i, entry) in self.entries.iter().enumerate() {
                if let Some(editable) = entry.delegate() {
                    let id = editable.connect_insert_text(clone!(
                        #[weak(rename_to = this)]
                        self,
                        move |editable, text, position| {
                            this.insert_coord(text, position, Axis::from(i));
                            editable.stop_signal_emission_by_name("insert-text");
                        }
                    ));
                    self.insert_handler_ids.borrow_mut()[i] = Some(id);
                    let id = editable.connect_delete_text(clone!(
                        #[weak(rename_to = this)]
                        self,
                        move |editable, start_pos, end_pos| {
                            this.delete_coord(start_pos, end_pos, Axis::from(i));
                            editable.stop_signal_emission_by_name("delete-text");
                        }
                    ));
                    self.delete_handler_ids.borrow_mut()[i] = Some(id);
                }
                entry.connect_activate(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| this.flush_pending(Axis::from(i))
                ));
                let focus_controller = EventControllerFocus::new();
                focus_controller.connect_leave(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| this.flush_pending(Axis::from(i))
                ));
                entry.add_controller(focus_controller);
            }
        }

        fn dispose(&self) {
            for (sid, _) in self.pending.take().into_iter().flatten() {
                sid.remove();
            }
            if let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PositionEntry {
        fn mnemonic_activate(&self, _: bool) -> bool {
            let x_focused =
                self.entries[usize::from(Axis::X)].delegate().is_some_and(|e| e.has_focus());
            self.entries[usize::from(if x_focused { Axis::Y } else { Axis::X })].grab_focus();
            true
        }
    }

    impl PositionEntry {
        pub(super) fn set_text(&self, text: &str, axis: Axis) {
            self.cancel_pending(axis);
            if self.entries[usize::from(axis)].text() != text {
                self.replace_text(text, axis);
            }
        }

        fn replace_text(&self, text: &str, axis: Axis) {
            let idx = usize::from(axis);
            if self.insert_handler_ids.borrow()[idx].is_some()
                && self.delete_handler_ids.borrow()[idx].is_some()
            {
                self.delete_text(0, -1, axis);
                self.insert_text(text, &mut 0, axis);
            }
        }

        fn insert_text(&self, text: &str, position: &mut i32, axis: Axis) {
            let idx = usize::from(axis);
            if let Some(handler_id) = &self.insert_handler_ids.borrow()[idx] {
                if let Some(editable) = self.entries[idx].delegate() {
                    editable.block_signal(handler_id);
                    self.entries[idx].insert_text(text, position);
                    editable.unblock_signal(handler_id);
                }
            }
        }

        fn delete_text(&self, start_pos: i32, end_pos: i32, axis: Axis) {
            let idx = usize::from(axis);
            if let Some(handler_id) = &self.delete_handler_ids.borrow()[idx] {
                if let Some(editable) = self.entries[idx].delegate() {
                    editable.block_signal(handler_id);
                    self.entries[idx].delete_text(start_pos, end_pos);
                    editable.unblock_signal(handler_id);
                }
            }
        }

        fn insert_coord(&self, text: &str, position: &mut i32, axis: Axis) {
            let cur_text = self.entries[usize::from(axis)].text();
            let idx = char_to_byte_idx(&cur_text, usize::try_from(*position).unwrap_or(usize::MAX));
            let (before, after) = cur_text.split_at(idx);
            let new_text = format!("{before}{text}{after}");
            let cursor_from_end = after.chars().count();

            if let Some(coord) = self.parse_coord(&new_text, axis) {
                self.apply_coord(axis, &cur_text, &new_text, coord, cursor_from_end, || {
                    self.insert_text(text, position, axis);
                });
            } else if cur_text.is_empty() {
                self.insert_text("0", &mut 0, axis);
            }
        }

        fn delete_coord(&self, start_pos: i32, end_pos: i32, axis: Axis) {
            let cur_text = self.entries[usize::from(axis)].text();
            let start_idx = char_to_byte_idx(&cur_text, usize::try_from(start_pos).unwrap_or(0));
            let end_idx =
                char_to_byte_idx(&cur_text, usize::try_from(end_pos).unwrap_or(usize::MAX));
            let new_text = format!("{}{}", &cur_text[..start_idx], &cur_text[end_idx..]);
            let cursor_from_end = cur_text[end_idx..].chars().count();

            if let Some(coord) = self.parse_coord(&new_text, axis) {
                self.apply_coord(axis, &cur_text, &new_text, coord, cursor_from_end, || {
                    self.delete_text(start_pos, end_pos, axis);
                });
            } else {
                self.delete_text(start_pos, end_pos, axis);
                if cur_text.parse::<i16>().unwrap_or(0) != 0 {
                    self.schedule_emit(axis, 0);
                }
            }
        }

        fn apply_coord(
            &self,
            axis: Axis,
            cur_text: &str,
            new_text: &str,
            coord: i16,
            cursor_from_end: usize,
            apply_raw: impl FnOnce(),
        ) {
            // cleaned, clamped new_text
            let coord_text = coord.to_string();
            if coord_text == new_text {
                // edit was fine
                apply_raw();
            } else if coord_text != cur_text {
                // edit was normalized and it changes the text
                self.replace_text(&coord_text, axis);
                let new_pos = coord_text.chars().count().saturating_sub(cursor_from_end);
                self.entries[usize::from(axis)].set_position(i32::try_from(new_pos).unwrap_or(-1));
            } // else edit was ignored

            if cur_text.parse::<i16>().unwrap_or(0) != coord {
                self.schedule_emit(axis, coord);
            }
        }

        fn schedule_emit(&self, axis: Axis, coord: i16) {
            self.cancel_pending(axis);
            let sid = timeout_add_local_once(
                UPDATE_DELAY,
                clone!(
                    #[weak(rename_to = this)]
                    self,
                    move || {
                        this.pending.borrow_mut()[usize::from(axis)].take();
                        this.obj()
                            .emit_by_name::<()>("coordinate-changed", &[&axis, &I16::from(coord)]);
                    }
                ),
            );
            self.pending.borrow_mut()[usize::from(axis)].replace((sid, coord));
        }

        fn flush_pending(&self, axis: Axis) {
            if let Some(coord) = self.cancel_pending(axis) {
                self.obj().emit_by_name::<()>("coordinate-changed", &[&axis, &I16::from(coord)]);
            }
        }

        fn cancel_pending(&self, axis: Axis) -> Option<i16> {
            self.pending.borrow_mut()[usize::from(axis)].take().map(|(sid, coord)| {
                sid.remove();
                coord
            })
        }

        fn parse_coord(&self, text: &str, axis: Axis) -> Option<i16> {
            let max = match axis {
                Axis::X => self.max_x.get(),
                Axis::Y => self.max_y.get(),
            };
            match text.chars().filter(char::is_ascii_digit).collect::<String>().parse::<i16>() {
                Ok(c) => Some(c.min(max)),
                Err(e) => match e.kind() {
                    IntErrorKind::PosOverflow => Some(max),
                    _ => None,
                },
            }
        }
    }

    fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
        s.char_indices().nth(char_idx).map_or(s.len(), |(i, _)| i)
    }

    fn create_entry(tooltip: &str, placeholder: &str) -> Entry {
        let entry = Entry::builder()
            .tooltip_text(tooltip)
            .placeholder_text(placeholder)
            .input_purpose(InputPurpose::Digits)
            .text("0")
            .max_length(6)
            .width_chars(5)
            .max_width_chars(5)
            .build();
        EntryExt::set_alignment(&entry, 1.);
        entry
    }
}

wrapper! {
    pub struct PositionEntry(ObjectSubclass<imp::PositionEntry>)
        @extends Widget,
        @implements Accessible, Buildable, ConstraintTarget;
}

impl PositionEntry {
    pub fn new() -> Self { Object::new() }

    pub fn set_max_x(&self, max_x: i16) { self.imp().max_x.set(max_x) }

    pub fn set_max_y(&self, max_y: i16) { self.imp().max_y.set(max_y) }

    pub fn set_x(&self, text: &str) { self.imp().set_text(text, Axis::X); }

    pub fn set_y(&self, text: &str) { self.imp().set_text(text, Axis::Y); }

    #[allow(clippy::redundant_closure)]
    pub fn connect_coordinate_changed(&self, callback: impl Fn(&Self, Axis, I16) + 'static) {
        self.connect_closure(
            "coordinate-changed",
            false,
            closure_local!(|position_entry, axis, coord| callback(position_entry, axis, coord)),
        );
    }
}

impl Default for PositionEntry {
    fn default() -> Self { Self::new() }
}
