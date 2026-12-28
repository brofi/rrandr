use config::Config;
use glib::object::ObjectExt;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::{closure_local, wrapper, Object};
use gtk::prelude::WidgetExt;
use gtk::subclass::drawing_area::DrawingAreaImpl;
use gtk::{glib, Accessible, Buildable, ConstraintTarget, DrawingArea, Widget};

use crate::data::output::Output;

mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::OnceLock;

    use config::Config;
    use gdk::{DragAction, Key, ModifierType};
    use glib::subclass::object::{ObjectImpl, ObjectImplExt};
    use glib::subclass::Signal;
    use glib::{
        clone, derived_properties, object_subclass, Propagation, Properties, SignalHandlerId, Value,
    };
    use gtk::prelude::{
        DrawingAreaExtManual, GestureDragExt, ListModelExtManual, ObjectExt, StaticType, WidgetExt,
    };
    use gtk::subclass::drawing_area::{DrawingAreaImpl, DrawingAreaImplExt};
    use gtk::subclass::prelude::{DerivedObjectProperties, ObjectSubclass, ObjectSubclassExt};
    use gtk::subclass::widget::WidgetImpl;
    use gtk::{
        gdk, glib, DirectionType, DrawingArea, DropTarget, EventControllerKey,
        EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureClick,
        GestureDrag,
    };
    use x11rb::protocol::randr::Output as OutputId;

    use crate::data::output::Output;
    use crate::data::outputs::Outputs;
    use crate::draw::DrawContext;
    use crate::math::{Point, Rect};
    use crate::widget::{output_for_tab, try_focus_output_area};
    use crate::window::PADDING;

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::OutputArea)]
    pub struct OutputArea {
        pub(super) config: RefCell<Config>,
        #[property(get, set = Self::set_outputs)]
        outputs: RefCell<Outputs>,
        draw_order: RefCell<Vec<OutputId>>,
        output_changed_handlers: RefCell<Vec<(Output, Vec<SignalHandlerId>)>>,
        pub(super) screen_max_width: Cell<u16>,
        pub(super) screen_max_height: Cell<u16>,
        pub(super) selected_output: RefCell<Option<Output>>,
        grab_offset: Cell<Option<[f64; 2]>>,
        scale: Cell<f64>,
        translate: Cell<[i16; 2]>,
        bounds: RefCell<Rect>,
        pub(super) resizing: Cell<bool>,
        should_cycle: Cell<bool>,
    }

    #[object_subclass]
    impl ObjectSubclass for OutputArea {
        type ParentType = DrawingArea;
        type Type = super::OutputArea;

        const NAME: &'static str = "OutputArea";
    }

    #[derived_properties]
    impl ObjectImpl for OutputArea {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("output-selected").param_types([Output::static_type()]).build(),
                    Signal::builder("output-deselected").build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.connect_has_focus_notify(WidgetExt::queue_draw);

            obj.set_draw_func(clone!(
                #[weak(rename_to = this)]
                self,
                move |_d, cr, width, height| this.on_draw(cr, width, height)
            ));

            let gesture_drag = GestureDrag::new();
            gesture_drag.connect_drag_begin(clone!(
                #[weak(rename_to = this)]
                self,
                move |g, start_x, start_y| this.on_drag_begin(g, start_x, start_y)
            ));
            gesture_drag.connect_drag_update(clone!(
                #[weak(rename_to = this)]
                self,
                move |g, offset_x, offset_y| this.on_drag_update(g, offset_x, offset_y)
            ));
            gesture_drag.connect_drag_end(clone!(
                #[weak(rename_to = this)]
                self,
                move |g, offset_x, offset_y| this.on_drag_end(g, offset_x, offset_y)
            ));
            obj.add_controller(gesture_drag);

            let event_controller_motion = EventControllerMotion::new();
            event_controller_motion.connect_motion(clone!(
                #[weak(rename_to = this)]
                self,
                move |ecm, x, y| this.on_motion(ecm, x, y)
            ));
            event_controller_motion.connect_enter(Self::on_enter);
            event_controller_motion.connect_leave(Self::on_leave);
            obj.add_controller(event_controller_motion);

            let drop_target = DropTarget::new(Output::static_type(), DragAction::MOVE);
            drop_target.connect_drop(clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or_panic]
                move |dt, v, x, y| this.on_drop(dt, v, x, y)
            ));
            drop_target.connect_motion(Self::on_drop_motion);
            obj.add_controller(drop_target);

            let gesture_click = GestureClick::new();
            gesture_click.connect_pressed(clone!(
                #[weak(rename_to = this)]
                self,
                move |gc, n_press, x, y| this.on_click(gc, n_press, x, y)
            ));
            obj.add_controller(gesture_click);

            let event_controller_scroll = EventControllerScroll::builder()
                .flags(EventControllerScrollFlags::DISCRETE | EventControllerScrollFlags::VERTICAL)
                .build();
            event_controller_scroll.connect_scroll(clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or_panic]
                move |ecs, x, y| this.on_discrete_vertical_scroll(ecs, x, y)
            ));
            obj.add_controller(event_controller_scroll);

            let event_controller_key = EventControllerKey::new();
            event_controller_key.connect_key_pressed(clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or_panic]
                move |_eck, keyval, _keycode, state| this.on_key_pressed(keyval, state)
            ));
            obj.add_controller(event_controller_key);
        }
    }

    impl WidgetImpl for OutputArea {
        fn focus(&self, direction: DirectionType) -> bool {
            let outputs = self.outputs_in_tab_order();
            try_focus_output_area(&outputs, self.obj().has_focus(), direction, |o| {
                self.select_and_notify(o);
            })
        }
    }

    impl DrawingAreaImpl for OutputArea {
        #[allow(clippy::cast_possible_truncation)]
        fn resize(&self, w: i32, h: i32) {
            if self.resizing.replace(true) {
                return;
            }
            self.parent_resize(w, h);

            let outputs = self.outputs.borrow().enabled();
            // Translate to x = y = 0
            let bounds = Self::get_bounds(&outputs);
            for output in &outputs {
                let max_x =
                    i16::try_from(self.screen_max_width.get().saturating_sub(output.width().get()))
                        .unwrap_or(i16::MAX);
                let x = output.x().saturating_sub(bounds.x()).min(max_x);
                if x != output.x() {
                    output.set_x(x);
                }
                let max_y = i16::try_from(
                    self.screen_max_height.get().saturating_sub(output.height().get()),
                )
                .unwrap_or(i16::MAX);
                let y = output.y().saturating_sub(bounds.y()).min(max_y);
                if y != output.y() {
                    output.set_y(y);
                }
            }
            let bounds = Self::get_bounds(&outputs);

            let scr_line_width = self.get_screen_line_width(w, h, outputs.len());
            self.scale.set(if bounds.width() > 0 && bounds.height() > 0 {
                let margin = (f64::from(PADDING) + scr_line_width) * 2.;
                let width = 0_f64.max(f64::from(w) - margin);
                let height = 0_f64.max(f64::from(h) - margin);
                (width / f64::from(bounds.width())).min(height / f64::from(bounds.height()))
            } else {
                0.
            });
            let dxy = i16::try_from(PADDING).unwrap() + scr_line_width.round() as i16;
            self.translate.set([dxy, dxy]);
            *self.bounds.borrow_mut() = bounds;
            self.resizing.set(false);
        }
    }

    impl OutputArea {
        fn set_outputs(&self, outputs: &Outputs) {
            self.disconnect_output_handlers();
            self.outputs.replace(outputs.clone());
            self.draw_order
                .replace(outputs.iter::<Output>().map(Result::unwrap).map(|o| o.id()).collect());
            for output in outputs.iter::<Output>().map(Result::unwrap) {
                self.connect_output_handlers(&output);
            }
            let selected = self.selected_output.take();
            self.selected_output
                .replace(selected.and_then(|s| outputs.find_by_id(s.id())).filter(Output::enabled));
            self.resize(self.obj().width(), self.obj().height());
            self.obj().queue_draw();
        }

        fn connect_output_handlers(&self, output: &Output) {
            let resize_and_redraw = clone!(
                #[weak(rename_to = this)]
                self,
                move |_: &Output| {
                    this.resize(this.obj().width(), this.obj().height());
                    this.obj().queue_draw();
                }
            );
            let redraw = clone!(
                #[weak(rename_to = this)]
                self,
                move |_: &Output| this.obj().queue_draw()
            );
            let ids = vec![
                output.connect_enabled_notify(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |o| {
                        if !o.enabled() && this.selected_output.borrow().as_ref() == Some(o) {
                            this.deselect();
                        }
                        this.resize(this.obj().width(), this.obj().height());
                        this.obj().queue_draw();
                    }
                )),
                output.connect_width_notify(resize_and_redraw.clone()),
                output.connect_height_notify(resize_and_redraw.clone()),
                output.connect_pos_x_notify(resize_and_redraw.clone()),
                output.connect_pos_y_notify(resize_and_redraw),
                output.connect_primary_notify(redraw.clone()),
                output.connect_rotation_notify(redraw.clone()),
                output.connect_reflection_notify(redraw),
            ];
            self.output_changed_handlers.borrow_mut().push((output.clone(), ids));
        }

        fn disconnect_output_handlers(&self) {
            for (output, ids) in self.output_changed_handlers.borrow_mut().drain(..) {
                for sid in ids {
                    output.disconnect(sid);
                }
            }
        }

        pub(super) fn select(&self, output: &Output) {
            let mut order = self.draw_order.borrow_mut();
            if let Some(pos) = order.iter().position(|&id| id == output.id()) {
                let id = order.remove(pos);
                order.push(id);
            }
            self.obj().grab_focus();
            self.selected_output.replace(Some(output.clone()));
        }

        pub(super) fn deselect(&self) { self.selected_output.replace(None); }

        fn select_and_notify(&self, output: &Output) {
            self.obj().emit_by_name::<()>("output-selected", &[output]);
            self.select(output);
            self.obj().queue_draw();
        }

        fn get_screen_line_width(&self, w: i32, h: i32, n_enabled: usize) -> f64 {
            if n_enabled > 1 {
                let max = 0_f64.max((f64::from(w.min(h)) - 2. * f64::from(PADDING)) / 2.);
                self.config.borrow().display.screen_line_width.clamp(0., max)
            } else {
                0.
            }
        }

        fn get_bounds(outputs: &[Output]) -> Rect {
            Rect::bounds(outputs.iter().map(Output::rect).collect())
        }

        fn outputs_in_draw_order(&self) -> Vec<Output> {
            let mut outputs = self.outputs.borrow().enabled();
            let order = self.draw_order.borrow();
            outputs.sort_by_key(|o| order.iter().position(|&id| id == o.id()));
            outputs
        }

        fn outputs_in_tab_order(&self) -> Vec<Output> {
            let mut outputs = self.outputs.borrow().enabled();
            outputs.sort_by_key(|o| (o.x(), o.y(), o.id()));
            outputs
        }

        fn on_draw(&self, cr: &cairo::Context, w: i32, h: i32) {
            let outputs = self.outputs_in_draw_order();
            let bounds = self.bounds.borrow();
            let scale = self.scale.get();
            let translate = self.translate.get();
            let context = DrawContext::new(cr, &self.config.borrow());

            let screen_rect = bounds.transform(scale, translate);
            context.draw_screen(&screen_rect, self.get_screen_line_width(w, h, outputs.len()));

            for o in outputs {
                let output_rect = o.rect().transform(scale, translate);
                context.draw_output(&output_rect);
                if let Some(selected) = self.selected_output.borrow().as_ref() {
                    if o == *selected {
                        context.draw_selected_output(&output_rect, self.obj().has_focus());
                    }
                }
                let mut name = o.name();
                let mut product_name = o.product_name();
                if o.primary() {
                    name = format!("[{name}]");
                    product_name = product_name.map(|s| format!("[{s}]"));
                }
                context.draw_output_label(
                    &output_rect,
                    o.rotation(),
                    o.reflection(),
                    &name,
                    product_name.as_deref(),
                );
            }
        }

        fn on_drag_begin(&self, _g: &GestureDrag, start_x: f64, start_y: f64) {
            if let Some(output) = self.get_output_at(start_x, start_y) {
                let scale = self.scale.get();
                let [dx, dy] = self.translate.get().map(f64::from);

                // Grab offset to output origin in global coordinates
                self.grab_offset.set(Some([
                    f64::from(output.x()) - (start_x - dx) / scale,
                    f64::from(output.y()) - (start_y - dy) / scale,
                ]));

                let was_selected = self.selected_output.borrow().as_ref() == Some(&output);
                self.should_cycle.set(was_selected);
                self.obj().emit_by_name::<()>("output-selected", &[&output]);
                self.select(&output);

                // Update cursor
                self.obj().set_cursor_from_name(Some("grabbing"));
            } else {
                self.should_cycle.set(false);
                self.deselect();
                self.obj().emit_by_name::<()>("output-deselected", &[]);
            }
            self.obj().queue_draw();
        }

        #[allow(clippy::cast_possible_truncation)]
        fn on_drag_update(&self, g: &GestureDrag, offset_x: f64, offset_y: f64) {
            let Some(grab) = self.grab_offset.get() else {
                return;
            };
            if let Some(output) = self.selected_output.borrow().as_ref() {
                let outputs = self.outputs.borrow().enabled();

                let snap_strength =
                    self.config.borrow().display.snap_strength.unwrap_or_else(|| {
                        let mut min_side = f64::MAX;
                        for output in &outputs {
                            let mode = output.mode().expect("dragged output has mode");
                            min_side = min_side.min(f64::from(mode.height()));
                            min_side = min_side.min(f64::from(mode.width()));
                        }
                        // Snap to all snap values should be possible on all
                        // scaled sizes. Give some leeway so it doesn't have to
                        // be pixel perfect.
                        (min_side / 4.) - (min_side / 12.)
                    });

                // Calculate snap
                let snap = Self::calculate_snap(&outputs, output);

                // Calculate new position
                let scale = self.scale.get();
                if scale <= 0. {
                    return;
                }
                let Some(start) = g.start_point() else {
                    return;
                };
                let [dx, dy] = self.translate.get().map(f64::from);
                let mut new_x = (((start.0 + offset_x - dx) / scale) + grab[0]).round() as i16;
                let mut new_y = (((start.1 + offset_y - dy) / scale) + grab[1]).round() as i16;

                // Apply snap
                if snap.x == 0 {
                    if f64::from((i32::from(new_x) - i32::from(output.x())).unsigned_abs())
                        < snap_strength
                    {
                        new_x = output.x();
                    }
                } else if f64::from(snap.x.unsigned_abs()) < snap_strength {
                    new_x = i32::from(output.x())
                        .saturating_add(snap.x)
                        .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                        as i16;
                }
                if snap.y == 0 {
                    if f64::from((i32::from(new_y) - i32::from(output.y())).unsigned_abs())
                        < snap_strength
                    {
                        new_y = output.y();
                    }
                } else if f64::from(snap.y.unsigned_abs()) < snap_strength {
                    new_y = i32::from(output.y())
                        .saturating_add(snap.y)
                        .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                        as i16;
                }

                // Update new position
                if new_x != output.x() || new_y != output.y() {
                    self.should_cycle.set(false);
                    output.set_x(new_x);
                    output.set_y(new_y);
                }
            }
        }

        fn calculate_snap(outputs: &[Output], selected_output: &Output) -> Point {
            let output_r = &selected_output.rect();
            let output_center = output_r.center();
            let mut dist = Point::max();
            let mut snap = Point::default();
            for other in outputs {
                if selected_output != other {
                    let other_r = other.rect();
                    let other_center = other_r.center();

                    // Horizontal snap
                    for dist_h in [
                        other_r.left() - output_r.left(),
                        other_r.right() - output_r.left(),
                        other_r.left() - output_r.right(),
                        other_r.right() - output_r.right(),
                        other_center.x - output_center.x,
                    ] {
                        if dist_h.abs() < dist.x {
                            dist.x = dist_h.abs();
                            snap.x = dist_h;
                        }
                    }

                    // Vertical snap
                    for dist_v in [
                        other_r.top() - output_r.top(),
                        other_r.bottom() - output_r.top(),
                        other_r.top() - output_r.bottom(),
                        other_r.bottom() - output_r.bottom(),
                        other_center.y - output_center.y,
                    ] {
                        if dist_v.abs() < dist.y {
                            dist.y = dist_v.abs();
                            snap.y = dist_v;
                        }
                    }
                }
            }
            snap
        }

        #[allow(clippy::cast_sign_loss)]
        #[allow(clippy::cast_possible_truncation)]
        pub(super) fn mind_the_gap_and_overlap(outputs: &[Output]) {
            let mut data = HashMap::new();
            let bounds = Self::get_bounds(outputs);
            let bc = bounds.center();

            for output in outputs {
                let r = output.rect();
                let c = r.center();
                let mut e = [0., 0.];
                if bc != c {
                    let d = [f64::from(bc.x - c.x), f64::from(bc.y - c.y)];
                    let d_len = (d[0].powi(2) + d[1].powi(2)).sqrt();
                    e = [d[0] / d_len, d[1] / d_len];
                }
                data.insert(output.id(), (r, e));
            }

            let step = 50.;
            let mut moved = Vec::new();
            let max_loops = (f64::from(bounds.width().max(bounds.height())) / step) as u16;
            for _ in 0..max_loops {
                for output in outputs {
                    // Current position
                    let mut r = data[&output.id()].0.clone();
                    // Unit direction
                    let e = data[&output.id()].1;
                    // Signs
                    let sx = e[0].signum();
                    let sy = e[1].signum();
                    // Next move
                    let dx = step * e[0];
                    let dy = step * e[1];

                    // let mut dx = step * e[0];
                    // let mut dy = step * e[1];

                    // let cdx = bc.x() - r.x();
                    // dx = if dx >= 0. {
                    //     dx.min(cdx as f64)
                    // } else {
                    //     dx.max(cdx as f64)
                    // };

                    // let cdy = bc.y() - r.y();
                    // dy = if dy >= 0. {
                    //     dy.min(cdy as f64)
                    // } else {
                    //     dy.max(cdy as f64)
                    // };

                    // Move
                    r.translate(dx.round() as i16, dy.round() as i16);

                    // Check if move has caused an overlap with other rects
                    for other in outputs {
                        if other.id() == output.id() {
                            continue;
                        }
                        if let Some(intersect) = r.intersect(&data[&other.id()].0) {
                            let mut dx = -sx * f64::from(intersect.width());
                            let mut dy = -sy * f64::from(intersect.height());

                            if e[1].abs() > 0. {
                                // Calculate the x where a line in the flipped
                                // direction towards center intersects the
                                // bottom of the intersection rectangle.
                                let ix = sx * e[0] * f64::from(intersect.height()) / (sy * e[1]);
                                // If the intersection rectangle bottom is
                                // intersected
                                if ix.abs() <= f64::from(intersect.width()) {
                                    dx = -sx * ix;
                                }
                            }
                            if e[0].abs() > 0. {
                                // Calculate the y where a line in the flipped
                                // direction towards center intersects the right
                                // of the intersection rectangle.
                                let iy = sy * e[1] * f64::from(intersect.width()) / (sx * e[0]);
                                // If the intersection rectangle right side is
                                // intersected
                                if iy.abs() <= f64::from(intersect.height()) {
                                    dy = -sy * iy;
                                }
                            }
                            // Move back to remove the overlap
                            r.translate(dx.round() as i16, dy.round() as i16);
                        }
                    }
                    // Check if rect has moved
                    let old_r = &data[&output.id()].0;
                    if r.x() != old_r.x() || r.y() != old_r.y() {
                        moved.push(true);
                    }
                    data.insert(output.id(), (r, e));
                }
                if !moved.iter().any(|&b| b) {
                    // No more moves to make
                    break;
                }
                moved.clear();
            }
            for output in outputs {
                let x = data[&output.id()].0.x();
                if x != output.x() {
                    output.set_x(x);
                }
                let y = data[&output.id()].0.y();
                if y != output.y() {
                    output.set_y(y);
                }
            }
        }

        fn on_drag_end(&self, g: &GestureDrag, offset_x: f64, offset_y: f64) {
            self.grab_offset.set(None);
            let should_cycle = self.should_cycle.replace(false);
            if let Some((x, y)) = g.start_point() {
                if should_cycle {
                    let hits = self.get_outputs_at(x, y);
                    if hits.len() > 1 {
                        self.select_and_notify(hits.last().unwrap());
                    }
                }
                // Update cursor
                match self.get_output_at(x + offset_x, y + offset_y) {
                    Some(_) => self.obj().set_cursor_from_name(Some("pointer")),
                    None => self.obj().set_cursor_from_name(Some("default")),
                }
            }
        }

        fn on_motion(&self, _ecm: &EventControllerMotion, x: f64, y: f64) {
            if !self.is_dragging() {
                // Update cursor
                match self.get_output_at(x, y) {
                    Some(_) => self.obj().set_cursor_from_name(Some("pointer")),
                    None => self.obj().set_cursor_from_name(Some("default")),
                }
            }
        }

        fn is_dragging(&self) -> bool { self.grab_offset.get().is_some() }

        fn on_enter(_ecm: &EventControllerMotion, _x: f64, _y: f64) {}

        fn on_leave(_ecm: &EventControllerMotion) {}

        #[allow(clippy::cast_possible_truncation)]
        fn on_drop(&self, _dt: &DropTarget, v: &Value, x: f64, y: f64) -> bool {
            let Ok(output) = v.get::<Output>() else {
                return false;
            };

            let scale = self.scale.get();
            let [dx, dy] = self.translate.get().map(f64::from);
            output.enable_at(
                ((x - dx).max(0.) / scale).round() as i16,
                ((y - dy).max(0.) / scale).round() as i16,
            );
            self.select(&output);
            self.obj().emit_by_name::<()>("output-selected", &[&output]);

            true
        }

        fn on_drop_motion(_dt: &DropTarget, _x: f64, _y: f64) -> DragAction { DragAction::MOVE }

        fn on_click(&self, _gc: &GestureClick, n_press: i32, x: f64, y: f64) {
            if n_press == 2 {
                self.should_cycle.set(false);
                if let Some(output) = self.get_output_at(x, y) {
                    output.set_primary(!output.primary());
                }
            }
        }

        fn on_discrete_vertical_scroll(
            &self,
            _ecs: &EventControllerScroll,
            _x: f64,
            y: f64,
        ) -> Propagation {
            if let Some(selected) = self.selected_output.borrow().as_ref() {
                let mode = selected.mode().expect("output should have a mode");
                let next = if y > 0. {
                    selected.modes().next_scroll_mode(&mode)
                } else {
                    selected.modes().prev_scroll_mode(&mode)
                };
                if let Some(next) = next {
                    selected.set_mode(Some(&next));
                    return Propagation::Stop;
                }
            }
            Propagation::Proceed
        }

        fn on_key_pressed(&self, keyval: Key, state: ModifierType) -> Propagation {
            if matches!(keyval, Key::Tab | Key::ISO_Left_Tab) {
                let next = output_for_tab(
                    &self.outputs_in_tab_order(),
                    self.selected_output.borrow().as_ref(),
                    keyval,
                    state,
                );
                if let Some(next) = next {
                    self.select_and_notify(&next);
                    return Propagation::Stop;
                }
                return Propagation::Proceed;
            }
            if let Some(selected) = self.selected_output.borrow().as_ref() {
                let [x, y] = [selected.x(), selected.y()];
                let move_dist = self.config.borrow().display.pos_move_dist;
                let update_pos = match keyval {
                    Key::Up | Key::k => {
                        selected.set_y(y.saturating_sub_unsigned(move_dist));
                        true
                    }
                    Key::Down | Key::j => {
                        selected.set_y(y.saturating_add_unsigned(move_dist));
                        true
                    }
                    Key::Left | Key::h => {
                        selected.set_x(x.saturating_sub_unsigned(move_dist));
                        true
                    }
                    Key::Right | Key::l => {
                        selected.set_x(x.saturating_add_unsigned(move_dist));
                        true
                    }
                    _ => false,
                };
                if update_pos {
                    return Propagation::Stop;
                }
            }
            Propagation::Proceed
        }

        fn get_outputs_at(&self, x: f64, y: f64) -> Vec<Output> {
            let scale = self.scale.get();
            let [dx, dy] = self.translate.get();

            self.outputs_in_draw_order()
                .into_iter()
                .rev()
                .filter(|output| {
                    let mut scaled_rect = output.rect();
                    scaled_rect.scale(scale);
                    scaled_rect.translate(dx, dy);
                    scaled_rect.contains(x, y)
                })
                .collect()
        }

        fn get_output_at(&self, x: f64, y: f64) -> Option<Output> {
            self.get_outputs_at(x, y).into_iter().next()
        }
    }
}

wrapper! {
    pub struct OutputArea(ObjectSubclass<imp::OutputArea>)
        @extends DrawingArea, Widget,
        @implements Accessible, Buildable, ConstraintTarget;
}

impl OutputArea {
    pub fn new() -> Self { Object::new() }

    pub fn set_config(&self, cfg: &Config) { self.imp().config.replace(cfg.clone()); }

    pub fn set_screen_max_width(&self, screen_max_width: u16) {
        let imp = self.imp();
        imp.screen_max_width.set(screen_max_width);
        imp.resize(self.width(), self.height());
        self.queue_draw();
    }

    pub fn set_screen_max_height(&self, screen_max_height: u16) {
        let imp = self.imp();
        imp.screen_max_height.set(screen_max_height);
        imp.resize(self.width(), self.height());
        self.queue_draw();
    }

    #[allow(clippy::redundant_closure)]
    pub fn connect_output_selected(&self, callback: impl Fn(&Self, &Output) + 'static) {
        self.connect_closure(
            "output-selected",
            false,
            closure_local!(|details, output| callback(details, output)),
        );
    }

    #[allow(clippy::redundant_closure)]
    pub fn connect_output_deselected(&self, callback: impl Fn(&Self) + 'static) {
        self.connect_closure(
            "output-deselected",
            false,
            closure_local!(|details| callback(details)),
        );
    }

    pub fn apply_layout(&self) {
        let imp = self.imp();
        let enabled = self.outputs().enabled();
        if enabled.len() <= 1 || imp.resizing.replace(true) {
            return;
        }
        imp::OutputArea::mind_the_gap_and_overlap(&enabled);
        imp.resizing.set(false);
        imp.resize(self.width(), self.height());
        self.queue_draw();
    }

    pub fn selected_output(&self) -> Option<Output> { self.imp().selected_output.borrow().clone() }

    pub fn select(&self, output: &Output) { self.imp().select(output); }

    pub fn deselect(&self) { self.imp().deselect(); }
}

impl Default for OutputArea {
    fn default() -> Self { Self::new() }
}
