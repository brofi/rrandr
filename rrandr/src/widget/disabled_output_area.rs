use config::Config;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::{closure_local, wrapper, Object};
use gtk::prelude::ObjectExt;
use gtk::{glib, Accessible, Buildable, ConstraintTarget, DrawingArea, Widget};

use crate::data::output::Output;
use crate::data::outputs::Outputs;

mod imp {
    use std::cell::{Cell, RefCell};
    use std::error::Error;
    use std::sync::OnceLock;

    use config::Config;
    use gdk::{
        ContentProvider, Drag, DragAction, Key, MemoryFormat, MemoryTexture, ModifierType,
        Paintable,
    };
    use glib::object::IsA;
    use glib::subclass::object::{ObjectImpl, ObjectImplExt};
    use glib::subclass::types::{ObjectSubclass, ObjectSubclassExt};
    use glib::subclass::Signal;
    use glib::value::ToValue;
    use glib::{
        clone, derived_properties, object_subclass, Bytes, Propagation, Properties, SignalHandlerId,
    };
    use gtk::prelude::{
        DrawingAreaExt, DrawingAreaExtManual, ListModelExtManual, ObjectExt, StaticType, WidgetExt,
    };
    use gtk::subclass::drawing_area::DrawingAreaImpl;
    use gtk::subclass::prelude::DerivedObjectProperties;
    use gtk::subclass::widget::WidgetImpl;
    use gtk::{
        gdk, glib, DirectionType, DragSource, DrawingArea, DropControllerMotion,
        EventControllerKey, EventControllerMotion, GestureClick,
    };
    use log::error;

    use crate::data::enums::{Reflection, Rotation};
    use crate::data::output::Output;
    use crate::data::outputs::Outputs;
    use crate::draw::DrawContext;
    use crate::widget::{output_for_tab, try_focus_output_area};
    use crate::window::PADDING;

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::DisabledOutputArea)]
    pub struct DisabledOutputArea {
        pub(super) config: RefCell<Config>,
        #[property(get, set = Self::set_outputs)]
        outputs: RefCell<Outputs>,
        output_changed_handlers: RefCell<Vec<(Output, SignalHandlerId)>>,
        pub(super) selected_output: RefCell<Option<Output>>,
        is_dragging: Cell<bool>,
    }

    #[object_subclass]
    impl ObjectSubclass for DisabledOutputArea {
        type ParentType = DrawingArea;
        type Type = super::DisabledOutputArea;

        const NAME: &'static str = "DisabledOutputArea";
    }

    #[derived_properties]
    impl ObjectImpl for DisabledOutputArea {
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
            obj.set_content_width(150);
            obj.connect_has_focus_notify(WidgetExt::queue_draw);

            obj.set_draw_func(clone!(
                #[weak(rename_to = this)]
                self,
                move |_d, cr, width, height| this.on_draw(cr, width, height)
            ));

            let drag_source = DragSource::builder().actions(DragAction::MOVE).build();
            drag_source.connect_prepare(clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or_panic]
                move |ds, x, y| this.on_drag_prepare(ds, x, y)
            ));
            drag_source.connect_drag_begin(clone!(
                #[weak(rename_to = this)]
                self,
                move |ds, d| this.on_drag_begin(ds, d)
            ));
            drag_source.connect_drag_end(clone!(
                #[weak(rename_to = this)]
                self,
                move |ds, d, del| this.on_drag_end(ds, d, del)
            ));
            obj.add_controller(drag_source);

            let gesture_click = GestureClick::new();
            gesture_click.connect_pressed(clone!(
                #[weak(rename_to = this)]
                self,
                move |gc, n_press, x, y| this.on_click(gc, n_press, x, y)
            ));
            obj.add_controller(gesture_click);

            let event_controller_motion = EventControllerMotion::new();
            event_controller_motion.connect_motion(clone!(
                #[weak(rename_to = this)]
                self,
                move |ecm, x, y| this.on_motion(ecm, x, y)
            ));
            obj.add_controller(event_controller_motion);

            let drop_controller_motion = DropControllerMotion::new();
            drop_controller_motion.connect_motion(Self::on_drop_motion);
            obj.add_controller(drop_controller_motion);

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

    impl WidgetImpl for DisabledOutputArea {
        fn focus(&self, direction: DirectionType) -> bool {
            let outputs = self.outputs.borrow().disabled();
            try_focus_output_area(&outputs, self.obj().has_focus(), direction, |o| {
                self.select_and_notify(o);
            })
        }
    }

    impl DrawingAreaImpl for DisabledOutputArea {}

    impl DisabledOutputArea {
        fn set_outputs(&self, outputs: &Outputs) {
            self.disconnect_output_handlers();
            self.outputs.replace(outputs.clone());
            for output in outputs.iter::<Output>().map(Result::unwrap) {
                self.connect_output_handlers(&output);
            }
            let selected = self.selected_output.take();
            self.selected_output.replace(
                selected.and_then(|s| outputs.find_by_id(s.id())).filter(|o| !o.enabled()),
            );
            self.obj().queue_draw();
        }

        fn connect_output_handlers(&self, output: &Output) {
            let sid = output.connect_enabled_notify(clone!(
                #[weak(rename_to = this)]
                self,
                move |o| {
                    if o.enabled() && this.selected_output.borrow().as_ref() == Some(o) {
                        this.deselect();
                    }
                    this.obj().queue_draw();
                }
            ));
            self.output_changed_handlers.borrow_mut().push((output.clone(), sid));
        }

        fn disconnect_output_handlers(&self) {
            for (output, sid) in self.output_changed_handlers.borrow_mut().drain(..) {
                output.disconnect(sid);
            }
        }

        pub(super) fn select(&self, output: &Output) {
            self.obj().grab_focus();
            self.selected_output.replace(Some(output.clone()));
        }

        pub(super) fn deselect(&self) { self.selected_output.replace(None); }

        fn select_and_notify(&self, output: &Output) {
            self.obj().emit_by_name::<()>("output-selected", &[output]);
            self.select(output);
            self.obj().queue_draw();
        }

        fn on_draw(&self, cr: &cairo::Context, width: i32, height: i32) {
            let outputs = self.outputs.borrow().disabled();
            let selected = self.selected_output.borrow();
            let context = DrawContext::new(cr, &self.config.borrow());
            let [width, height] = Self::get_output_dim(width, height, outputs.len());
            let mut j: usize = 0; // separate index for closing the gaps
            for o in outputs {
                if selected.is_none()
                    || selected
                        .as_ref()
                        .is_some_and(|s| !self.is_dragging.get() || s.id() != o.id())
                {
                    let [x, y] = Self::get_output_pos(j, height);
                    let rect = cairo::Rectangle::new(
                        f64::from(x),
                        f64::from(y),
                        f64::from(width),
                        f64::from(height),
                    );
                    context.draw_output(&rect);
                    context.draw_output_label(
                        &rect,
                        Rotation::Normal,
                        Reflection::Normal,
                        &o.name(),
                        o.product_name().as_deref(),
                    );
                    if let Some(s) = selected.as_ref() {
                        if s.id() == o.id() {
                            context.draw_selected_output(&rect, self.obj().has_focus());
                        }
                    }
                    j += 1;
                }
            }
        }

        fn get_output_pos(index: usize, output_height: u16) -> [i16; 2] {
            let index = u32::try_from(index).expect("less disabled outputs");
            let x = i16::try_from(PADDING).unwrap_or(i16::MAX);
            let y =
                i16::try_from((index + 1) * u32::from(PADDING) + index * u32::from(output_height))
                    .unwrap_or(i16::MAX);
            [x, y]
        }

        #[allow(clippy::cast_sign_loss)]
        #[allow(clippy::cast_possible_truncation)]
        fn get_output_dim(w: i32, h: i32, n_disabled: usize) -> [u16; 2] {
            if n_disabled == 0 {
                return [0, 0];
            }
            let w = u32::try_from(w).expect("drawing area width is positive");
            let h = u32::try_from(h).expect("drawing area height is positive");
            let n_disabled = u32::try_from(n_disabled).expect("less disabled outputs");
            let max_width = (w.saturating_sub(2 * u32::from(PADDING))) as u16;
            let max_height =
                ((h.saturating_sub((n_disabled + 1) * u32::from(PADDING))) / n_disabled) as u16;
            let width = max_width.min((f64::from(max_height) * 16. / 9.).round() as u16);
            let height = max_height.min((f64::from(max_width) * 9. / 16.).round() as u16);
            [width, height]
        }

        fn on_click(&self, _gc: &GestureClick, _n_press: i32, x: f64, y: f64) {
            if let Some(o) = self.get_output_at(x, y, self.obj().width(), self.obj().height()) {
                self.select_and_notify(&o);
            } else {
                self.deselect();
                self.obj().emit_by_name::<()>("output-deselected", &[]);
                self.obj().queue_draw();
            }
        }

        fn on_motion(&self, _ecm: &EventControllerMotion, x: f64, y: f64) {
            match self.get_output_at(x, y, self.obj().width(), self.obj().height()) {
                Some(_) => self.obj().set_cursor_from_name(Some("pointer")),
                None => self.obj().set_cursor_from_name(Some("default")),
            }
        }

        fn on_drop_motion(_dcm: &DropControllerMotion, _x: f64, _y: f64) {}

        fn on_key_pressed(&self, keyval: Key, state: ModifierType) -> Propagation {
            let next = output_for_tab(
                &self.outputs.borrow().disabled(),
                self.selected_output.borrow().as_ref(),
                keyval,
                state,
            );
            if let Some(next) = next {
                self.select_and_notify(&next);
                return Propagation::Stop;
            }
            Propagation::Proceed
        }

        #[allow(clippy::cast_possible_truncation)]
        fn on_drag_prepare(&self, ds: &DragSource, x: f64, y: f64) -> Option<ContentProvider> {
            let outputs = self.outputs.borrow().disabled();
            let width = self.obj().width();
            let height = self.obj().height();
            if let Some(o) = self.get_output_at(x, y, width, height) {
                let [width, height] = Self::get_output_dim(width, height, outputs.len());
                match self.create_drag_icon(width, height, &o.name(), o.product_name().as_deref()) {
                    Ok(icon) => {
                        let pos = outputs.iter().position(|other| other == &o).unwrap();
                        let [_, oy] = Self::get_output_pos(pos, height);
                        ds.set_icon(Some(&icon), x as i32, (y - f64::from(oy)) as i32);
                    }
                    Err(e) => error!("Failed to create drag icon: {e}"),
                }
                return Some(ContentProvider::for_value(&o.to_value()));
            }
            None
        }

        fn on_drag_begin(&self, _ds: &DragSource, _d: &Drag) {
            self.obj().queue_draw();
            self.is_dragging.set(true);
        }

        fn on_drag_end(&self, _ds: &DragSource, _d: &Drag, _del: bool) {
            self.obj().queue_draw();
            self.is_dragging.set(false);
        }

        fn create_drag_icon(
            &self,
            width: u16,
            height: u16,
            name: &str,
            product_name: Option<&str>,
        ) -> Result<impl IsA<Paintable>, Box<dyn Error>> {
            if width == 0 || height == 0 {
                return Err("Drag icon dimensions must be positive".into());
            }
            let surface = cairo::ImageSurface::create(
                cairo::Format::ARgb32,
                i32::from(width),
                i32::from(height),
            )?;
            {
                // Use separate scope for cairo and draw context since exclusive
                // access is needed to get data from surface
                let cr = cairo::Context::new(&surface)?;
                let rect = cairo::Rectangle::new(0., 0., f64::from(width), f64::from(height));
                let context = DrawContext::new(&cr, &self.config.borrow());
                context.draw_output(&rect);
                context.draw_output_label(
                    &rect,
                    Rotation::Normal,
                    Reflection::Normal,
                    name,
                    product_name,
                );
            }
            surface.flush();
            let stride = surface.stride().try_into()?;
            Ok(MemoryTexture::new(
                i32::from(width),
                i32::from(height),
                MemoryFormat::B8g8r8a8Premultiplied,
                &Bytes::from_owned(surface.take_data()?),
                stride,
            ))
        }

        fn get_output_at(&self, x: f64, y: f64, width: i32, height: i32) -> Option<Output> {
            let outputs = self.outputs.borrow().disabled();
            let [width, height] = Self::get_output_dim(width, height, outputs.len());
            for (i, o) in outputs.into_iter().enumerate() {
                let [ox, oy] = Self::get_output_pos(i, height);
                if x >= f64::from(ox)
                    && x <= f64::from(i32::from(ox) + i32::from(width))
                    && y >= f64::from(oy)
                    && y <= f64::from(i32::from(oy) + i32::from(height))
                {
                    return Some(o);
                }
            }
            None
        }
    }
}

wrapper! {
    pub struct DisabledOutputArea(ObjectSubclass<imp::DisabledOutputArea>)
        @extends DrawingArea, Widget,
        @implements Accessible, Buildable, ConstraintTarget;
}

impl DisabledOutputArea {
    pub fn new(outputs: &Outputs) -> Self { Object::builder().property("outputs", outputs).build() }

    pub fn set_config(&self, cfg: &Config) { self.imp().config.replace(cfg.clone()); }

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

    pub fn selected_output(&self) -> Option<Output> { self.imp().selected_output.borrow().clone() }

    pub fn select(&self, output: &Output) { self.imp().select(output); }

    pub fn deselect(&self) { self.imp().deselect(); }
}
