// SPDX-License-Identifier: MIT OR Apache-2.0
use openxr::{
    self as xr,
    sys::{self, Handle as _},
};
use std::ptr;

pub(crate) struct Passthrough<'a> {
    session: &'a xr::Session<xr::OpenGlEs>,
    handles: Option<Handles<'a>>,
    available: bool,
    requested: bool,
    foreground: bool,
    suspended: bool,
}

impl<'a> Passthrough<'a> {
    pub(crate) fn new(
        session: &'a xr::Session<xr::OpenGlEs>,
        system: xr::SystemId,
        max_layers: u32,
        required_layers: u32,
    ) -> Self {
        let instance = session.instance();
        let available = if instance.exts().fb_passthrough.is_none() {
            crate::log_message(4, "passthrough=unavailable reason=missing_extension");
            false
        } else if max_layers < required_layers {
            crate::log_message(4, "passthrough=unavailable reason=composition_layer_limit");
            false
        } else {
            match supports_passthrough(instance, system) {
                Ok(true) => {
                    crate::log_message(4, "passthrough=available");
                    true
                }
                Ok(false) => {
                    crate::log_message(4, "passthrough=unavailable reason=system_capability");
                    false
                }
                Err(error) => {
                    crate::log_message(
                        5,
                        &format!("passthrough=unavailable reason=system_query error={error:?}"),
                    );
                    false
                }
            }
        };
        Self {
            session,
            handles: None,
            available,
            requested: false,
            foreground: false,
            suspended: false,
        }
    }

    pub(crate) fn toggle(&mut self) {
        if !self.available {
            crate::log_message(4, "passthrough=toggle_unavailable");
            return;
        }
        self.requested = !self.requested;
        self.reconcile();
    }

    pub(crate) fn requested(&self) -> bool {
        self.requested
    }

    pub(crate) fn set_foreground(&mut self, foreground: bool) {
        if self.foreground != foreground {
            self.foreground = foreground;
            self.reconcile();
        }
    }

    pub(crate) fn state_changed(&mut self, flags: xr::PassthroughStateChangedFlagsFB) {
        use xr::PassthroughStateChangedFlagsFB as Flags;
        crate::log_message(4, &format!("passthrough=runtime_state flags={flags:?}"));
        if flags.contains(Flags::NON_RECOVERABLE_ERROR) {
            self.handles = None;
            self.available = false;
            self.requested = false;
            return;
        }
        if flags.contains(Flags::REINIT_REQUIRED) {
            self.handles = None;
        }
        if flags.contains(Flags::RESTORED_ERROR) {
            self.suspended = false;
        }
        if flags.contains(Flags::RECOVERABLE_ERROR) {
            self.suspended = true;
        }
        self.reconcile();
    }

    pub(crate) fn active(&self) -> bool {
        self.available
            && self.requested
            && self.foreground
            && !self.suspended
            && self
                .handles
                .as_ref()
                .is_some_and(|handles| handles.layer_running)
    }

    pub(crate) fn layer(&self) -> Option<&xr::CompositionLayerBase<'_, xr::OpenGlEs>> {
        if !self.active() {
            return None;
        }
        let handles = self.handles.as_ref()?;
        // SAFETY: OpenXR layer structs begin with CompositionLayerBaseHeader,
        // and the pinned wrapper is transparent over that header. This is the
        // same prefix cast the public layer builders use. The borrowed storage
        // and the live XR handle remain valid through frame submission.
        Some(unsafe { &*(&raw const handles.composition).cast() })
    }

    fn reconcile(&mut self) {
        let wanted = self.available && self.requested && self.foreground && !self.suspended;
        let running = self
            .handles
            .as_ref()
            .is_some_and(|handles| handles.layer_running);
        if running == wanted {
            return;
        }
        let result = if wanted {
            self.start()
        } else {
            self.handles
                .as_mut()
                .expect("running passthrough has handles")
                .pause()
        };
        match result {
            Ok(()) => crate::log_message(
                4,
                if wanted {
                    "passthrough=active"
                } else {
                    "passthrough=paused"
                },
            ),
            Err(error) => {
                crate::log_message(5, &format!("passthrough=fallback_vr error={error:?}"));
                self.handles = None;
                // A failed activation requires a new user toggle. When the
                // runtime suspends a feature, allow a later restoration event.
                if wanted {
                    self.requested = false;
                }
            }
        }
    }

    fn start(&mut self) -> xr::Result<()> {
        if self.handles.is_none() {
            self.handles = Some(Handles::create(self.session)?);
        }
        self.handles
            .as_mut()
            .expect("created passthrough handles")
            .start()
    }
}

fn supports_passthrough(instance: &xr::Instance, system: xr::SystemId) -> xr::Result<bool> {
    // The original capability structure works with every revision of the
    // extension. This feature needs reconstruction, regardless of color mode.
    let mut passthrough = sys::SystemPassthroughPropertiesFB {
        ty: sys::SystemPassthroughPropertiesFB::TYPE,
        next: ptr::null(),
        supports_passthrough: false.into(),
    };
    let mut properties = sys::SystemProperties::out((&raw mut passthrough).cast());
    // SAFETY: both output structures live for this synchronous runtime call.
    checked(unsafe {
        (instance.fp().get_system_properties)(instance.as_raw(), system, properties.as_mut_ptr())
    })?;
    Ok(passthrough.supports_passthrough.into())
}

struct Handles<'a> {
    fp: &'a xr::raw::PassthroughFB,
    feature: sys::PassthroughFB,
    composition: sys::CompositionLayerPassthroughFB,
    feature_running: bool,
    layer_running: bool,
}

impl<'a> Handles<'a> {
    fn create(session: &'a xr::Session<xr::OpenGlEs>) -> xr::Result<Self> {
        let fp = session
            .instance()
            .exts()
            .fb_passthrough
            .as_ref()
            .ok_or(xr::sys::Result::ERROR_EXTENSION_NOT_PRESENT)?;
        let create = sys::PassthroughCreateInfoFB {
            ty: sys::PassthroughCreateInfoFB::TYPE,
            next: ptr::null(),
            flags: xr::PassthroughFlagsFB::EMPTY,
        };
        let mut feature = sys::PassthroughFB::NULL;
        // SAFETY: the extension is enabled and the session owns the output.
        checked(unsafe { (fp.create_passthrough)(session.as_raw(), &create, &mut feature) })?;
        // Establish ownership before attempting layer creation so a partial
        // initialization always destroys the feature.
        let mut handles = Self {
            fp,
            feature,
            composition: sys::CompositionLayerPassthroughFB {
                ty: sys::CompositionLayerPassthroughFB::TYPE,
                next: ptr::null(),
                flags: xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA,
                space: sys::Space::NULL,
                layer_handle: sys::PassthroughLayerFB::NULL,
            },
            feature_running: false,
            layer_running: false,
        };
        let create = sys::PassthroughLayerCreateInfoFB {
            ty: sys::PassthroughLayerCreateInfoFB::TYPE,
            next: ptr::null(),
            passthrough: feature,
            flags: xr::PassthroughFlagsFB::EMPTY,
            purpose: xr::PassthroughLayerPurposeFB::RECONSTRUCTION,
        };
        let mut layer = sys::PassthroughLayerFB::NULL;
        // SAFETY: the feature handle was created in this same session.
        checked(unsafe { (fp.create_passthrough_layer)(session.as_raw(), &create, &mut layer) })?;
        handles.composition.layer_handle = layer;
        Ok(handles)
    }

    fn start(&mut self) -> xr::Result<()> {
        // SAFETY: these are live handles owned by self and all calls occur
        // on the XR session thread. The pinned openxr 0.22 safe start method
        // erroneously dispatches xrPassthroughPauseFB.
        checked(unsafe { (self.fp.passthrough_start)(self.feature) })?;
        self.feature_running = true;
        checked(unsafe { (self.fp.passthrough_layer_resume)(self.composition.layer_handle) })?;
        self.layer_running = true;
        Ok(())
    }

    fn pause(&mut self) -> xr::Result<()> {
        // SAFETY: pause the child first while both handles remain live.
        if self.layer_running {
            checked(unsafe { (self.fp.passthrough_layer_pause)(self.composition.layer_handle) })?;
            self.layer_running = false;
        }
        if self.feature_running {
            checked(unsafe { (self.fp.passthrough_pause)(self.feature) })?;
            self.feature_running = false;
        }
        Ok(())
    }
}

impl Drop for Handles<'_> {
    fn drop(&mut self) {
        let _ = self.pause();
        // SAFETY: no borrowed composition layer survives self. Destroy the
        // layer before the feature, while the session is still live.
        unsafe {
            if self.composition.layer_handle != sys::PassthroughLayerFB::NULL {
                (self.fp.destroy_passthrough_layer)(self.composition.layer_handle);
            }
            (self.fp.destroy_passthrough)(self.feature);
        }
    }
}

fn checked(result: sys::Result) -> xr::Result<()> {
    if result.into_raw() >= 0 {
        Ok(())
    } else {
        Err(result)
    }
}
