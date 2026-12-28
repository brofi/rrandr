use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt::{self, Write};
use std::thread::{self, JoinHandle};

use async_channel::Sender;
use gtk::prelude::{ListModelExt, ListModelExtManual};
use log::{debug, error, warn};
use x11rb::connection::{Connection as XConnection, RequestConnection};
use x11rb::cookie::{Cookie, VoidCookie};
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::randr::{
    self, get_crtc_info, get_crtc_transform, get_output_info, get_output_primary,
    get_output_property, get_screen_resources_current, get_screen_size_range, query_version,
    select_input, set_crtc_config, set_crtc_transform, set_output_primary, set_screen_size,
    Connection, Crtc as CrtcId, CrtcChange, GetCrtcInfoReply, GetCrtcTransformReply,
    GetOutputInfoReply, GetOutputPrimaryReply, GetScreenResourcesCurrentReply,
    GetScreenSizeRangeReply, Mode as ModeId, ModeInfo, Notify, NotifyData, NotifyEvent, NotifyMask,
    Output as OutputId, OutputChange, QueryVersionReply, Rotation as RRotation,
    ScreenChangeNotifyEvent, ScreenSize, SetConfig,
};
use x11rb::protocol::render::Transform;
use x11rb::protocol::xproto::{intern_atom, query_extension, AtomEnum, Window as WindowId};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::TryParse;
use x11rb::CURRENT_TIME;

use super::x_error_to_string;
use crate::data::enums::Rotation;
use crate::data::mode::Mode;
use crate::data::modes::Modes;
use crate::data::output::{Output, PPI_DEFAULT};
use crate::data::outputs::Outputs;
use crate::math::{Rect, MM_PER_INCH};
use crate::utils::nearly_eq;

type Version = QueryVersionReply;
pub type ScreenSizeRange = GetScreenSizeRangeReply;
type ScreenResources = GetScreenResourcesCurrentReply;
pub type OutputInfo = GetOutputInfoReply;
type CrtcInfo = GetCrtcInfoReply;
type Primary = GetOutputPrimaryReply;
type Edid = Vec<u8>;

pub const DISPLAY: Option<&str> = None;
// pub const DISPLAY: Option<&str> = Some(":1");

const MIN_VERSION: [u32; 2] = [1, 3];
const CLIENT_VERSION: [u32; 2] = [1, 5];

pub struct Snapshot {
    root: WindowId,
    screen_size: ScreenSize,
    primary: OutputId,
    crtcs: HashMap<CrtcId, CrtcInfo>,
    transforms: HashMap<CrtcId, Transform>,
}

pub struct Randr {
    conn: RustConnection,
    root: WindowId,
    screen_size: Cell<ScreenSize>,
    screen_size_range: ScreenSizeRange,
    primary: Cell<Primary>,
    crtcs: RefCell<HashMap<CrtcId, CrtcInfo>>,
    outputs: RefCell<HashMap<OutputId, OutputInfo>>,
    modes: RefCell<HashMap<ModeId, ModeInfo>>,
    transforms: RefCell<HashMap<CrtcId, Transform>>,
    edids: RefCell<HashMap<OutputId, Edid>>,
}

impl Default for Randr {
    fn default() -> Self { Self::new() }
}

impl Randr {
    pub fn new() -> Self {
        let (conn, screen_num) = x11rb::connect(DISPLAY).expect("connection to X Server");
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let screen_size = ScreenSize {
            width: screen.width_in_pixels,
            height: screen.height_in_pixels,
            mwidth: screen.width_in_millimeters,
            mheight: screen.height_in_millimeters,
        };
        debug!(
            "Init screen size to {}x{} px, {}x{} mm",
            screen_size.width, screen_size.height, screen_size.mwidth, screen_size.mheight
        );

        let res =
            get_screen_resources_current(&conn, root).expect("cookie to request screen resources");
        let res = res.reply().expect("reply for screen resources");

        let primary = get_output_primary(&conn, root).expect("cookie to request primary output");
        let primary = primary.reply().expect("reply for primary output");

        let screen_size_range =
            get_screen_size_range(&conn, root).expect("cookie to request screen size range");
        let screen_size_range = screen_size_range.reply().expect("reply for screen size range");

        let outputs = request_outputs(&conn, &res).expect("cookies to request outputs");
        let crtcs = request_crtcs(&conn, &res).expect("cookies to request crtcs");
        let transforms = request_transforms(&conn, &res).expect("cookies to request transforms");

        let outputs: HashMap<OutputId, OutputInfo> =
            get_outputs(outputs).expect("reply for outputs");
        let crtcs: HashMap<CrtcId, CrtcInfo> = get_crtcs(crtcs).expect("reply for crtcs");
        let modes: HashMap<ModeId, ModeInfo> = res.modes.iter().map(|m| (m.id, *m)).collect();
        let transforms = get_transforms(transforms).expect("reply for transforms");

        let edids: HashMap<OutputId, Edid> = res
            .outputs
            .iter()
            .filter_map(|&o| match get_edid(&conn, o) {
                Ok(edid) => edid.map(|e| (o, e)),
                Err(e) => {
                    warn!("Failed to get EDID for output {o}: {e}");
                    None
                }
            })
            .collect();

        #[cfg(debug_assertions)]
        log_crtcs(&crtcs, &modes, &transforms, &edids);
        #[cfg(debug_assertions)]
        log_outputs(&outputs, &modes, &edids);

        Self {
            conn,
            root,
            screen_size: Cell::new(screen_size),
            screen_size_range,
            primary: Cell::new(primary),
            crtcs: RefCell::new(crtcs),
            outputs: RefCell::new(outputs),
            modes: RefCell::new(modes),
            transforms: RefCell::new(transforms),
            edids: RefCell::new(edids),
        }
    }

    pub fn handle_event(&self, event: &Event) {
        match *event {
            Event::RandrScreenChangeNotify(e) => self.handle_screen_change(&e),
            Event::RandrNotify(NotifyEvent { sub_code, u: data, .. }) => match sub_code {
                Notify::CRTC_CHANGE => self.handle_crtc_change(&data),
                Notify::OUTPUT_CHANGE => self.handle_output_change(&data),
                _ => return,
            }
            .unwrap_or_else(|e| error!("{e}")),
            _ => (),
        }
    }

    fn handle_screen_change(&self, event: &ScreenChangeNotifyEvent) {
        let ScreenChangeNotifyEvent {
            rotation: rot,
            root,
            request_window: window,
            width,
            height,
            mwidth,
            mheight,
            ..
        } = *event;

        debug!("ScreenChangeNotifyEvent: {width}x{height} px, {mwidth}x{mheight} mm, {rot:#?}");

        if root != window || root != self.root {
            warn!("Unknown window");
            return;
        }

        self.screen_size.set(if rot.intersects(RRotation::ROTATE90 | RRotation::ROTATE270) {
            ScreenSize { height, width, mheight, mwidth }
        } else {
            ScreenSize { width, height, mwidth, mheight }
        });
    }

    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    fn handle_crtc_change(&self, data: &NotifyData) -> Result<(), RandrError> {
        let CrtcChange { window, crtc, mode, rotation: rot, x, y, width, height, .. } =
            data.as_cc();

        debug!("CrtcChangeNotify for CRTC: {crtc}");

        if self.root != window {
            warn!("Unknown window");
            return Ok(());
        }

        debug!("Mode: {mode}");
        debug!("Rotation: {rot:#?}");
        debug!("Position: ({x},{y})");
        debug!("Dimension: {width}x{height}");

        let transform = with_err_msg(
            reply(get_crtc_transform(&self.conn, crtc)),
            &format!("get transform for CRTC {crtc}"),
        )?
        .current_transform;

        let mut is_new = true;
        if let Some(crtc_info) = self.crtcs.borrow_mut().get_mut(&crtc) {
            crtc_info.mode = mode;
            crtc_info.rotation = rot;
            crtc_info.x = x;
            crtc_info.y = y;

            let sx = f64::from(Fixed(transform.matrix11));
            let sy = f64::from(Fixed(transform.matrix22));
            let [w, h] = if rot.intersects(RRotation::ROTATE90 | RRotation::ROTATE270) {
                [height, width]
            } else {
                [width, height]
            }
            .map(f64::from);

            crtc_info.width = (w * sx).round() as u16;
            crtc_info.height = (h * sy).round() as u16;
            is_new = false;
        }
        if is_new {
            debug!("New CRTC found: {crtc}");
            let res = with_err_msg(
                reply(get_screen_resources_current(&self.conn, self.root)),
                "get screen resources",
            )?;
            let crtc_info = with_err_msg(
                reply(get_crtc_info(&self.conn, crtc, res.config_timestamp)).and_then(|info| {
                    check_status(info.status)?;
                    Ok(info)
                }),
                &format!("get info for CRTC {crtc}"),
            )?;
            self.crtcs.borrow_mut().insert(crtc, crtc_info);
        }
        self.transforms.borrow_mut().insert(crtc, transform);
        Ok(())
    }

    fn handle_output_change(&self, data: &NotifyData) -> Result<(), RandrError> {
        let OutputChange {
            window, output, crtc, mode, connection: conn, subpixel_order: subp, ..
        } = data.as_oc();

        if self.root != window {
            warn!("Unknown window");
            return Ok(());
        }

        let prev_label = self.output_label(output);

        let res = with_err_msg(
            reply(get_screen_resources_current(&self.conn, self.root)),
            "get screen resources",
        )?;

        let new_output_info = with_err_msg(
            reply(get_output_info(&self.conn, output, res.config_timestamp)).and_then(|info| {
                check_status(info.status)?;
                Ok(info)
            }),
            &format!("get info for output {prev_label}"),
        )?;

        let primary =
            with_err_msg(reply(get_output_primary(&self.conn, self.root)), "get primary output")?;

        let connected = new_output_info.connection == Connection::CONNECTED;
        let new_edid = if connected {
            match get_edid(&self.conn, output) {
                Ok(edid) => edid,
                Err(e) => {
                    warn!("Failed to get EDID for output {prev_label}: {e}");
                    None
                }
            }
        } else {
            None
        };

        // Update modes (there can be new and/or deleted modes)
        *self.modes.borrow_mut() = res.modes.iter().map(|m| (m.id, *m)).collect::<HashMap<_, _>>();
        if let Some(edid) = new_edid {
            self.edids.borrow_mut().insert(output, edid);
        } else {
            self.edids.borrow_mut().remove(&output);
        }
        self.primary.set(primary);

        let label = if connected { self.output_label(output) } else { prev_label };
        debug!("OutputChangeNotify for output: {label}");
        debug!("CRTC: {crtc}");
        debug!("Mode: {mode}");
        debug!("Connection: {conn:#?}");
        debug!("Subpixel order: {subp:#?}");

        let new_crtc = new_output_info.crtc;
        let old_crtc = self.outputs.borrow_mut().insert(output, new_output_info).map_or_else(
            || {
                debug!("New output found: {label}");
                0
            },
            |o| o.crtc,
        );

        // Update CRTC association
        if old_crtc != new_crtc {
            let mut crtcs = self.crtcs.borrow_mut();
            // Remove output from old CRTC
            if old_crtc > 0 {
                if let Some(crtc_info) = crtcs.get_mut(&old_crtc) {
                    crtc_info.outputs.retain(|o| *o != output);
                }
            }
            // Add output to new CRTC
            if new_crtc > 0 {
                if let Some(crtc_info) = crtcs.get_mut(&new_crtc) {
                    if !crtc_info.outputs.contains(&output) {
                        crtc_info.outputs.push(output);
                    }
                }
            }
        }

        Ok(())
    }

    pub fn screen_size_range(&self) -> ScreenSizeRange { self.screen_size_range }

    pub fn output_model(&self) -> Outputs {
        let outputs = Outputs::default();
        for (id, output_info) in self.outputs.borrow().iter() {
            if output_info.connection != Connection::CONNECTED {
                continue;
            }

            let enabled = output_info.crtc > 0;
            let modes: Modes = Modes::new();
            let mut mode = None;
            for mode_id in &output_info.modes {
                if let Some(mode_info) = self.modes.borrow().get(mode_id) {
                    modes.append(&Mode::from(*mode_info));
                } else {
                    error!("Couldn't find mode {mode_id} for output {}", self.output_label(*id));
                }
            }
            let mut rotation = RRotation::ROTATE0;
            let mut pos = [0, 0];
            let mut dim = [0, 0];
            let mut scale = [1., 1.];
            if enabled {
                let crtcs = self.crtcs.borrow();
                let Some(crtc_info) = crtcs.get(&output_info.crtc) else {
                    error!(
                        "Missing CRTC {} for output {}",
                        output_info.crtc,
                        self.output_label(*id)
                    );
                    continue;
                };
                let transforms = self.transforms.borrow();
                let Some(transform) = transforms.get(&output_info.crtc) else {
                    error!(
                        "Missing transform for CRTC {} (output {})",
                        output_info.crtc,
                        self.output_label(*id)
                    );
                    continue;
                };
                mode = modes.find_by_id(crtc_info.mode);
                rotation = crtc_info.rotation;
                pos = [crtc_info.x, crtc_info.y];
                dim = [crtc_info.width, crtc_info.height];
                scale =
                    [f64::from(Fixed(transform.matrix11)), f64::from(Fixed(transform.matrix22))];
            }
            let product_name = self.edids.borrow().get(id).and_then(|edid| get_product_name(edid));
            outputs.append(&Output::new(
                *id,
                String::from_utf8_lossy(&output_info.name).into_owned(),
                product_name,
                enabled,
                *id == self.primary.get().output,
                pos,
                mode,
                modes,
                rotation.into(),
                rotation.into(),
                scale,
                dim,
                [output_info.mm_width, output_info.mm_height],
            ));
        }
        outputs
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            root: self.root,
            screen_size: self.screen_size.get(),
            primary: self.primary.get().output,
            crtcs: self.crtcs.borrow().clone(),
            transforms: self.transforms.borrow().clone(),
        }
    }

    pub fn apply(&self, outputs: &Outputs) -> bool {
        if let Err(e) = self.try_apply(outputs) {
            error!("{e}");
            return false;
        }
        true
    }

    fn try_apply(&self, outputs: &Outputs) -> Result<(), RandrError> {
        debug!("Applying changes");
        let primary = outputs.iter::<Output>().map(Result::unwrap).find(Output::primary);
        let screen_size = self.get_screen_size(outputs, primary.as_ref());
        let output_infos = self.outputs.borrow();
        let crtc_infos = self.crtcs.borrow();
        let transforms = self.transforms.borrow();

        let (mut empty_crtcs, disabled_crtcs) = self.disable_conflicting_crtcs(
            outputs,
            &output_infos,
            &crtc_infos,
            &transforms,
            screen_size,
        )?;
        self.apply_screen_size(&crtc_infos, &disabled_crtcs, screen_size)?;
        self.apply_enabled_outputs(outputs, &output_infos, &crtc_infos, &mut empty_crtcs)?;

        let primary_id = primary.map_or(0, |p| p.id());
        with_err_msg(self.set_output_primary(primary_id), "set primary output")
    }

    fn disable_conflicting_crtcs<'a>(
        &self,
        outputs: &Outputs,
        output_infos: &HashMap<OutputId, OutputInfo>,
        crtc_infos: &'a HashMap<CrtcId, CrtcInfo>,
        transforms: &HashMap<CrtcId, Transform>,
        screen_size: ScreenSize,
    ) -> Result<(HashMap<CrtcId, &'a CrtcInfo>, HashSet<CrtcId>), RandrError> {
        let mut empty_crtcs: HashMap<CrtcId, &CrtcInfo> = crtc_infos
            .iter()
            .filter(|(_, c)| c.outputs.is_empty())
            .map(|(&id, c)| (id, c))
            .collect();
        let mut disabled_crtcs: HashSet<CrtcId> = HashSet::new();
        let cur_size = self.screen_size.get();
        let screen_size_px_changed =
            cur_size.width != screen_size.width || cur_size.height != screen_size.height;

        for output in outputs.iter::<Output>().map(Result::unwrap) {
            let Some(crtc_id) = output_infos.get(&output.id()).map(|o| &o.crtc) else {
                return Err(RandrError::Message(format!(
                    "Unknown output {}",
                    self.output_label(output.id())
                )));
            };

            if *crtc_id == 0 {
                // Output already disabled
                continue;
            }
            let Some(crtc) = crtc_infos.get(crtc_id) else {
                return Err(RandrError::Message(format!("Unknown CRTC {crtc_id}")));
            };
            // Even though the crtc dimension contains the transformation, a
            // match error occurs when setting the screen size, so disable
            // scaled CRTCs.
            let Some(transform) = transforms.get(crtc_id) else {
                return Err(RandrError::Message(format!("Unknown transform for CRTC {crtc_id}")));
            };
            let has_scale = transform.matrix11 != FIXED_ONE || transform.matrix22 != FIXED_ONE;
            if !output.enabled()
                || has_scale
                || (screen_size_px_changed
                    && (i32::from(crtc.x) + i32::from(crtc.width) > i32::from(screen_size.width)
                        || i32::from(crtc.y) + i32::from(crtc.height)
                            > i32::from(screen_size.height)))
            {
                // Disable outputs that are still enabled but shouldn't be and
                // outputs that stay enabled but currently don't fit the new
                // screen size. The latter needs to be done to avoid an invalid
                // intermediate configuration when actually setting the
                // new screen size.
                if disabled_crtcs.insert(*crtc_id) {
                    with_err_msg(self.disable_crtc(*crtc_id), &format!("disable CRTC {crtc_id}"))?;
                }
                // If the output stays disabled and it is the first output on
                // its CRTC, it becomes free.
                if !output.enabled() && crtc.outputs.first().is_some_and(|id| *id == output.id()) {
                    empty_crtcs.insert(*crtc_id, crtc);
                }
            }
        }

        Ok((empty_crtcs, disabled_crtcs))
    }

    fn apply_screen_size(
        &self,
        crtc_infos: &HashMap<CrtcId, CrtcInfo>,
        disabled_crtcs: &HashSet<CrtcId>,
        screen_size: ScreenSize,
    ) -> Result<(), RandrError> {
        let cur_size = self.screen_size.get();
        if cur_size.width == screen_size.width
            && cur_size.height == screen_size.height
            && cur_size.mwidth == screen_size.mwidth
            && cur_size.mheight == screen_size.mheight
        {
            return Ok(());
        }

        debug!(
            "Setting screen size to {}x{} px, {}x{} mm",
            screen_size.width, screen_size.height, screen_size.mwidth, screen_size.mheight
        );

        match self.set_screen_size(self.root, screen_size) {
            Ok(()) => Ok(()),
            // Some drivers reject SetScreenSize with BadMatch when multiple
            // CRTCs are active, even if they all fit inside the new screen
            // size.
            Err(e) if is_bad_match(&e) => {
                let active_crtcs: Vec<CrtcId> = crtc_infos
                    .iter()
                    .filter_map(|(&id, c)| {
                        (!c.outputs.is_empty() && !disabled_crtcs.contains(&id)).then_some(id)
                    })
                    .collect();
                // No active CRTCs left to disable, so retrying won't help.
                if active_crtcs.is_empty() {
                    return with_err_msg(Err(e), "set screen size");
                }
                warn!(
                    "SetScreenSize failed with BadMatch; disabling remaining active CRTCs and \
                     retrying"
                );
                for crtc_id in active_crtcs {
                    with_err_msg(self.disable_crtc(crtc_id), &format!("disable CRTC {crtc_id}"))?;
                }
                with_err_msg(self.set_screen_size(self.root, screen_size), "set screen size")
            }
            Err(e) => with_err_msg(Err(e), "set screen size"),
        }
    }

    fn apply_enabled_outputs(
        &self,
        outputs: &Outputs,
        output_infos: &HashMap<OutputId, OutputInfo>,
        crtc_infos: &HashMap<CrtcId, CrtcInfo>,
        empty_crtcs: &mut HashMap<CrtcId, &CrtcInfo>,
    ) -> Result<(), RandrError> {
        for output in outputs.iter::<Output>().map(Result::unwrap).filter(Output::enabled) {
            let Some(oi) = output_infos.get(&output.id()) else {
                return Err(RandrError::Message(format!(
                    "Unknown output {}",
                    self.output_label(output.id())
                )));
            };
            let mut crtc_id = oi.crtc;
            if crtc_id == 0
                || crtc_infos.get(&crtc_id).is_some_and(|ci: &CrtcInfo| {
                    ci.outputs.len() > 1 && ci.outputs[0] != output.id()
                })
            {
                // If this output was disabled before get it a new empty CRTC.
                // If this output is enabled, shares a CRTC with other outputs
                // and it's not the first one listed, move it to a new empty
                // CRTC.
                crtc_id = 0;
                for cid in &oi.crtcs {
                    if let Some(ci) = empty_crtcs.get(cid) {
                        if ci.possible.contains(&output.id())
                            && ci.rotations.contains(output.randr_rotation())
                        {
                            crtc_id = *cid;
                            empty_crtcs.remove(cid);
                            break;
                        }
                    }
                }
                if crtc_id == 0 {
                    return Err(RandrError::Message(format!(
                        "Failed to get empty CRTC for output {}",
                        self.output_label(output.id())
                    )));
                }
            }

            let transform = Transform {
                matrix11: Fixed::from(output.scale_x()).0,
                matrix22: Fixed::from(output.scale_y()).0,
                matrix33: FIXED_ONE,
                ..Default::default()
            };

            with_err_msg(
                self.set_crtc_transform(crtc_id, transform),
                &format!("set transform for CRTC {crtc_id}"),
            )?;

            with_err_msg(
                self.update_crtc(
                    crtc_id,
                    output.x(),
                    output.y(),
                    output.mode().map_or(0, |m| m.id()),
                    output.randr_rotation(),
                    &[output.id()],
                ),
                &format!("update CRTC {crtc_id}"),
            )?;
        }

        Ok(())
    }

    #[allow(clippy::cast_sign_loss)]
    #[allow(clippy::cast_possible_truncation)]
    fn get_screen_size(&self, outputs: &Outputs, primary: Option<&Output>) -> ScreenSize {
        let enabled = outputs
            .iter::<Output>()
            .map(Result::unwrap)
            .filter(Output::enabled)
            .collect::<Vec<_>>();
        let bounds = Rect::bounds(enabled.iter().map(Output::rect).collect());
        let width = self
            .screen_size_range
            .min_width
            .max(self.screen_size_range.max_width.min(bounds.width()));
        let height = self
            .screen_size_range
            .min_height
            .max(self.screen_size_range.max_height.min(bounds.height()));

        let mut mm_dim = [0, 0];
        if enabled.len() == 1 {
            let o = enabled.first().unwrap();
            if let (Ok(w), Ok(h)) = (u16::try_from(o.mm_width()), u16::try_from(o.mm_height())) {
                mm_dim = match o.rotation() {
                    Rotation::Left | Rotation::Right => [h, w],
                    _ => [w, h],
                }
            }
        }

        if mm_dim[0] == 0 || mm_dim[1] == 0 {
            let ppi = primary.map_or(PPI_DEFAULT, |p| match p.rotation() {
                Rotation::Left | Rotation::Right => {
                    let mut ppi = p.ppi();
                    ppi.reverse();
                    ppi
                }
                _ => p.ppi(),
            });
            debug!("Using PPI {:.2}x{:.2}", ppi[0], ppi[1]);
            mm_dim = [
                ((MM_PER_INCH * f64::from(width)) / ppi[0]).ceil() as u16,
                ((MM_PER_INCH * f64::from(height)) / ppi[1]).ceil() as u16,
            ];
        }

        ScreenSize { width, height, mwidth: mm_dim[0], mheight: mm_dim[1] }
    }

    fn set_screen_size(&self, root: WindowId, size: ScreenSize) -> Result<(), RandrError> {
        check(set_screen_size(
            &self.conn,
            root,
            size.width,
            size.height,
            size.mwidth.into(),
            size.mheight.into(),
        ))
    }

    fn disable_crtc(&self, crtc: CrtcId) -> Result<(), RandrError> {
        self.update_crtc(crtc, 0, 0, 0, RRotation::ROTATE0, &[])
    }

    fn update_crtc(
        &self,
        crtc: CrtcId,
        x: i16,
        y: i16,
        mode: ModeId,
        rotation: RRotation,
        outputs: &[OutputId],
    ) -> Result<(), RandrError> {
        if mode == 0 && !outputs.is_empty() || mode > 0 && outputs.is_empty() {
            return Err(RandrError::Message(
                "Output must be set if mode is set and vice versa".to_owned(),
            ));
        }

        match rotation & 0xf {
            RRotation::ROTATE0
            | RRotation::ROTATE90
            | RRotation::ROTATE180
            | RRotation::ROTATE270 => (),
            _ => {
                return Err(RandrError::Message(
                    "Invalid rotation: multiple rotation bits set".to_owned(),
                ));
            }
        }

        let crtcs = self.crtcs.borrow();
        let Some(crtc_info) = crtcs.get(&crtc) else {
            return Err(RandrError::Message(format!("Unknown CRTC {crtc}")));
        };

        if mode > 0 && !self.modes.borrow().contains_key(&mode) {
            return Err(RandrError::Message(format!("Unknown mode {mode}")));
        }

        if !outputs.is_empty() && mode > 0 {
            if !crtc_info.rotations.contains(rotation) {
                return Err(RandrError::Message(format!(
                    "Rotation {rotation:#?} not valid for CRTC {crtc}"
                )));
            }
            let output_infos = self.outputs.borrow();
            for &id in outputs {
                let Some(output_info) = output_infos.get(&id) else {
                    return Err(RandrError::Message(format!(
                        "Unknown output {}",
                        self.output_label(id)
                    )));
                };
                if !crtc_info.possible.contains(&id) || !output_info.crtcs.contains(&crtc) {
                    return Err(RandrError::Message(format!(
                        "Cannot attach output {} to CRTC {crtc}",
                        self.output_label(id)
                    )));
                }
                if !output_info.modes.contains(&mode) {
                    return Err(RandrError::Message(format!(
                        "Mode {mode} not valid for output {}",
                        self.output_label(id)
                    )));
                }
            }
        }

        if outputs.is_empty() {
            debug!("Disabling crtc {crtc}");
        } else {
            let labels =
                outputs.iter().map(|&id| self.output_label(id)).collect::<Vec<_>>().join(", ");
            debug!(
                "Attaching output(s) {labels} to CRTC {crtc} at position +{x}+{y} with mode {mode}"
            );
        }

        check_status(
            set_crtc_config(
                &self.conn,
                crtc,
                CURRENT_TIME,
                CURRENT_TIME,
                x,
                y,
                mode,
                rotation,
                outputs,
            )?
            .reply()?
            .status,
        )
    }

    fn set_output_primary(&self, output: OutputId) -> Result<(), RandrError> {
        check(set_output_primary(&self.conn, self.root, output))
    }

    fn set_crtc_transform(&self, crtc: CrtcId, transform: Transform) -> Result<(), RandrError> {
        check(set_crtc_transform(&self.conn, crtc, transform, "bilinear".as_bytes(), &[]))
    }

    pub fn revert(&self, snapshot: Snapshot) {
        debug!("Reverting changes");

        for crtc_id in self.crtcs.borrow().keys() {
            log_err(self.disable_crtc(*crtc_id), &format!("disable CRTC {crtc_id}"));
        }

        let ScreenSize { width, height, mwidth, mheight } = snapshot.screen_size;
        debug!("Reverting screen size to {width}x{height} px, {mwidth}x{mheight} mm");
        log_err(
            self.set_screen_size(snapshot.root, snapshot.screen_size),
            &format!("revert screen size to {width}x{height} px, {mwidth}x{mheight} mm"),
        );

        for (crtc_id, crtc_info) in snapshot.crtcs {
            if crtc_info.mode == 0 {
                continue;
            }

            let mut mode = 0;
            if self.modes.borrow().contains_key(&crtc_info.mode) {
                mode = crtc_info.mode;
            } else {
                warn!(
                    "Mode {} is no longer available (trying to select next best mode)",
                    crtc_info.mode
                );
                let outputs = self.outputs.borrow();
                if let Some(m) = crtc_info
                    .outputs
                    .first()
                    .and_then(|output_id| outputs.get(output_id))
                    .and_then(|output_info| output_info.modes.first())
                {
                    debug!("Selecting replacement mode {m}");
                    mode = *m;
                }
            }

            if mode > 0 {
                if let Some(&transform) = snapshot.transforms.get(&crtc_id) {
                    log_err(
                        self.set_crtc_transform(crtc_id, transform),
                        &format!("set transform for CRTC {crtc_id}"),
                    );
                } else {
                    error!("Missing transform for CRTC {crtc_id}");
                }
                log_err(
                    self.update_crtc(
                        crtc_id,
                        crtc_info.x,
                        crtc_info.y,
                        mode,
                        crtc_info.rotation,
                        &crtc_info.outputs,
                    ),
                    &format!("revert CRTC {crtc_id}"),
                );
            } else {
                error!("No mode for CRTC {crtc_id}");
            }
        }

        if snapshot.primary == 0 {
            debug!("Clearing primary output");
            log_err(self.set_output_primary(0), "clear primary output");
        } else {
            let label = self.output_label(snapshot.primary);
            debug!("Reverting primary output to {label}");
            log_err(
                self.set_output_primary(snapshot.primary),
                &format!("revert primary output to {label}"),
            );
        }
    }

    fn output_label(&self, id: OutputId) -> String { output_label(id, &self.edids.borrow()) }
}

pub fn check_support() -> Result<(), Box<dyn Error>> {
    let (conn, _) =
        x11rb::connect(DISPLAY).map_err(|e| format!("Failed to connect to X Server: {e}"))?;
    let extension: x11rb::protocol::xproto::QueryExtensionReply =
        query_extension(&conn, randr::X11_EXTENSION_NAME.as_bytes())?.reply()?;
    if !extension.present {
        return Err("RandR extension not found".into());
    }
    let Version { major_version: major, minor_version: minor, .. } =
        query_version(&conn, CLIENT_VERSION[0], CLIENT_VERSION[1])?.reply()?;
    if major < MIN_VERSION[0] || (major == MIN_VERSION[0] && minor < MIN_VERSION[1]) {
        return Err(format!("RandR version {major}.{minor} not supported").into());
    }
    Ok(())
}

pub fn run_event_loop(sender: Sender<Event>) -> Result<JoinHandle<()>, Box<dyn Error>> {
    let (conn, screen_num) = x11rb::connect(DISPLAY)?;
    let root = conn.setup().roots[screen_num].root;

    select_input(
        &conn,
        root,
        NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE,
    )?
    .check()?;

    let handle = thread::spawn(move || loop {
        match conn.wait_for_event() {
            Ok(event) => {
                if sender.send_blocking(event).is_err() {
                    debug!("RandR event receiver closed, stopping event loop");
                    break;
                }
            }
            Err(e) => {
                error!("RandR event loop error: {e}");
                break;
            }
        }
    });

    Ok(handle)
}

fn get_edid(conn: &RustConnection, output: OutputId) -> Result<Option<Edid>, RandrError> {
    let property = intern_atom(conn, true, b"EDID")?.reply()?.atom;
    if property == AtomEnum::NONE.into() {
        return Ok(None);
    }
    let data =
        get_output_property(conn, output, property, AtomEnum::INTEGER, 0, 256, false, false)?
            .reply()?
            .data;
    Ok((!data.is_empty()).then_some(data))
}

fn get_product_name(edid: &[u8]) -> Option<String> {
    if edid.len() >= 128 {
        let version = edid[0x12];
        let revision = edid[0x13];
        if version == 1 && (revision == 3 || revision == 4) {
            let mut i = 0x48;
            while i <= 0x6C {
                // This 18 byte descriptor is a used as a display descriptor
                // with a tag 0xFC (display product name).
                if edid[i..(i + 3)] == [0, 0, 0] && edid[i + 3] == 0xFC && edid[i + 4] == 0 {
                    return Some(
                        String::from_utf8_lossy(&edid[(i + 5)..(i + 18)]).trim_end().to_owned(),
                    );
                }
                i += 18;
            }
        }
    }
    None
}

fn request_outputs<'a, Conn: RequestConnection>(
    conn: &'a Conn,
    res: &ScreenResources,
) -> Result<HashMap<OutputId, Cookie<'a, Conn, OutputInfo>>, ConnectionError> {
    let mut cookies = HashMap::new();
    for output in &res.outputs {
        cookies.insert(*output, get_output_info(conn, *output, res.config_timestamp)?);
    }
    Ok(cookies)
}

fn request_crtcs<'a, Conn: RequestConnection>(
    conn: &'a Conn,
    res: &ScreenResources,
) -> Result<HashMap<CrtcId, Cookie<'a, Conn, CrtcInfo>>, ConnectionError> {
    let mut cookies = HashMap::new();
    for crtc in &res.crtcs {
        cookies.insert(*crtc, get_crtc_info(conn, *crtc, res.config_timestamp)?);
    }
    Ok(cookies)
}

fn request_transforms<'a, Conn: RequestConnection>(
    conn: &'a Conn,
    res: &ScreenResources,
) -> Result<HashMap<CrtcId, Cookie<'a, Conn, GetCrtcTransformReply>>, ConnectionError> {
    let mut cookies = HashMap::new();
    for crtc in &res.crtcs {
        cookies.insert(*crtc, get_crtc_transform(conn, *crtc)?);
    }
    Ok(cookies)
}

fn get_outputs(
    cookies: HashMap<OutputId, Cookie<impl RequestConnection, OutputInfo>>,
) -> Result<HashMap<OutputId, OutputInfo>, RandrError> {
    let mut outputs = HashMap::new();
    for (output, c) in cookies {
        let info = c.reply()?;
        check_status(info.status)?;
        outputs.insert(output, info);
    }
    Ok(outputs)
}

fn get_crtcs(
    cookies: HashMap<CrtcId, Cookie<impl RequestConnection, CrtcInfo>>,
) -> Result<HashMap<CrtcId, CrtcInfo>, RandrError> {
    let mut crtcs = HashMap::new();
    for (crtc, c) in cookies {
        let info = c.reply()?;
        check_status(info.status)?;
        crtcs.insert(crtc, info);
    }
    Ok(crtcs)
}

fn get_transforms(
    cookies: HashMap<CrtcId, Cookie<impl RequestConnection, GetCrtcTransformReply>>,
) -> Result<HashMap<CrtcId, Transform>, ReplyError> {
    let mut crtcs = HashMap::new();
    for (crtc, c) in cookies {
        crtcs.insert(crtc, c.reply()?.current_transform);
    }
    Ok(crtcs)
}

fn output_label(id: OutputId, edids: &HashMap<OutputId, Edid>) -> String {
    match edids.get(&id).and_then(|edid| get_product_name(edid)) {
        Some(name) => format!("{id} ({name})"),
        None => id.to_string(),
    }
}

fn with_err_msg<T>(res: Result<T, RandrError>, action: &str) -> Result<T, RandrError> {
    res.map_err(|e| match e {
        RandrError::Reply(ReplyError::X11Error(ref x)) if x.request_name.is_some() => e,
        RandrError::Message(_) => e,
        other => RandrError::Message(format!("Failed to {action}: {other}")),
    })
}

fn log_err(res: Result<(), RandrError>, action: &str) {
    if let Err(e) = with_err_msg(res, action) {
        error!("{e}");
    }
}

fn reply<T: TryParse>(
    res: Result<Cookie<'_, RustConnection, T>, ConnectionError>,
) -> Result<T, RandrError> {
    Ok(res?.reply()?)
}

fn check(res: Result<VoidCookie<RustConnection>, ConnectionError>) -> Result<(), RandrError> {
    res?.check()?;
    Ok(())
}

fn check_status(status: SetConfig) -> Result<(), RandrError> {
    match status {
        SetConfig::SUCCESS => Ok(()),
        other => Err(RandrError::Status(other)),
    }
}

pub fn gen_xrandr_command(outputs: &Outputs) -> String {
    let mut cmd = "xrandr".to_owned();
    for (i, output) in outputs.iter::<Output>().map(Result::unwrap).enumerate() {
        let pad = if i == 0 { 1 } else { 7 };
        let nl = if u32::try_from(i).unwrap() < outputs.n_items() - 1 { " \\\n" } else { "" };
        let _ = write!(cmd, "{:>pad$}--output {}", "", output.name());
        if let Some(mode) = output.mode() {
            let _ = write!(cmd, " --mode {}x{}", mode.width(), mode.height());
            let _ = write!(cmd, " --rate {:.2}", mode.refresh());
            let _ = write!(cmd, " --pos {}x{}", output.x(), output.y());
            let _ = write!(cmd, " --rotate {}", output.rotation().xrandr());
            let _ = write!(cmd, " --reflect {}", output.reflection().xrandr());
            if nearly_eq(output.scale_x(), output.scale_y()) {
                let _ = write!(cmd, " --scale {:.2}", output.scale_x());
            } else {
                let _ = write!(cmd, " --scale {:.2}x{:.2}", output.scale_x(), output.scale_y());
            }
            if output.primary() {
                cmd += " --primary";
                let _ = write!(cmd, " --dpi {}", output.name());
            }
            cmd += nl;
        } else {
            let _ = write!(cmd, " --off{nl}");
        }
    }
    cmd
}

const FIXED_ONE: i32 = 1 << 16;

struct Fixed(i32);

impl From<Fixed> for f64 {
    fn from(f: Fixed) -> Self { f64::from(f.0) / 65536. }
}

impl From<f64> for Fixed {
    #[allow(clippy::cast_possible_truncation)]
    fn from(f: f64) -> Self { Self((f * 65536.) as i32) }
}

#[derive(Debug)]
enum RandrError {
    Reply(ReplyError),
    Status(SetConfig),
    Message(String),
}

impl From<ReplyError> for RandrError {
    fn from(err: ReplyError) -> Self { Self::Reply(err) }
}

impl From<ConnectionError> for RandrError {
    fn from(err: ConnectionError) -> Self { Self::Reply(err.into()) }
}

impl fmt::Display for RandrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reply(ReplyError::X11Error(e)) => f.write_str(&x_error_to_string(e)),
            Self::Reply(e) => write!(f, "{e}"),
            Self::Status(SetConfig::FAILED) => f.write_str("configuration failed"),
            Self::Status(status) => write!(f, "{status:#?}"),
            Self::Message(msg) => f.write_str(msg),
        }
    }
}

impl Error for RandrError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reply(e) => Some(e),
            Self::Status(_) | Self::Message(_) => None,
        }
    }
}

fn is_bad_match(err: &RandrError) -> bool {
    matches!(err, RandrError::Reply(ReplyError::X11Error(e)) if e.error_kind == ErrorKind::Match)
}

#[cfg(debug_assertions)]
#[allow(clippy::use_debug)]
fn log_crtcs(
    crtcs: &HashMap<CrtcId, CrtcInfo>,
    modes: &HashMap<ModeId, ModeInfo>,
    transforms: &HashMap<CrtcId, Transform>,
    edids: &HashMap<OutputId, Edid>,
) {
    for (crtc_id, crtc) in crtcs {
        debug!("{:-^40}", format!(" CRTC {crtc_id} "));
        debug!("XID:       {crtc_id}");
        debug!("Pos:       +{}+{}", crtc.x, crtc.y);
        debug!("Dim:       {}x{}", crtc.width, crtc.height);
        if let Some(m) = modes.get(&crtc.mode) {
            debug!("Mode:      {}: {}", crtc.mode, Mode::from(*m));
        }
        let outputs: Vec<_> = crtc.outputs.iter().map(|&id| output_label(id, edids)).collect();
        debug!("Outputs:   [{}]", outputs.join(", "));
        debug!("Rot:       {:#?}", crtc.rotation);
        let possible: Vec<_> = crtc.possible.iter().map(|&id| output_label(id, edids)).collect();
        debug!("Possible:  [{}]", possible.join(", "));
        log_transform(&transforms[crtc_id]);
    }
}

#[cfg(debug_assertions)]
#[allow(clippy::use_debug)]
fn log_transform(transform: &Transform) {
    let Transform {
        matrix11: a11,
        matrix12: a12,
        matrix13: a13,
        matrix21: a21,
        matrix22: a22,
        matrix23: a23,
        matrix31: a31,
        matrix32: a32,
        matrix33: a33,
    } = transform;
    debug!("Transform: | {a11:^5} {a12:^5} {a13:^5} |");
    debug!("           | {a21:^5} {a22:^5} {a23:^5} |");
    debug!("           | {a31:^5} {a32:^5} {a33:^5} |");
}

#[cfg(debug_assertions)]
#[allow(clippy::use_debug)]
fn log_outputs(
    outputs: &HashMap<OutputId, OutputInfo>,
    modes: &HashMap<ModeId, ModeInfo>,
    edids: &HashMap<OutputId, Edid>,
) {
    for (output_id, output) in outputs {
        if output.connection == Connection::CONNECTED {
            debug!("{:-^40}", format!(" Output {} ", output_label(*output_id, edids)));
            debug!("XID:   {output_id}");
            debug!("Name:  {}", String::from_utf8_lossy(&output.name));
            debug!("CRTC:  {}", output.crtc);
            debug!("CRTCs: {:?}", output.crtcs);
            debug!("Dim:   {}x{} mm", output.mm_width, output.mm_height);
            debug!("Preferred modes:");
            for mode_id in &output.modes[0..output.num_preferred.into()] {
                if let Some(m) = modes.get(mode_id) {
                    debug!("    {}: {}", mode_id, Mode::from(*m));
                }
            }
            debug!("Modes:");
            for mode_id in &output.modes {
                if let Some(m) = modes.get(mode_id) {
                    debug!("    {}: {}", mode_id, Mode::from(*m));
                }
            }
            debug!("Clones: {:?}", output.clones);
        }
    }
}
