// SPDX-License-Identifier: MIT OR Apache-2.0
use openstreamxr_desktop_interaction::RigidPose;
use openxr::{self as xr, sys, sys::Handle as _};
use std::{mem, ptr};

const REQUEST_TIMEOUT_NS: i64 = 2_000_000_000;

type Uuid = [u8; 16];
type Session = xr::Session<xr::OpenGlEs>;

/// A single persistent, local reference for the workspace. Its pose is
/// independent of the origin chosen for each Desktop LOCAL space.
pub(crate) struct RoomAnchor<'a> {
    session: &'a Session,
    saved_uuid: Option<Uuid>,
    state: State<'a>,
}

enum State<'a> {
    Disabled,
    Idle,
    Load,
    Query(sys::AsyncRequestIdFB),
    Create(sys::AsyncRequestIdFB),
    Enable {
        anchor: Anchor<'a>,
        id: sys::AsyncRequestIdFB,
        component: sys::SpaceComponentTypeFB,
        loaded: bool,
    },
    Save(Anchor<'a>, sys::AsyncRequestIdFB),
    Ready(Anchor<'a>, bool),
}

struct Anchor<'a> {
    session: &'a Session,
    space: sys::Space,
    uuid: Uuid,
}

impl Drop for Anchor<'_> {
    fn drop(&mut self) {
        // SAFETY: Each successful create/query transfers one space handle.
        // The owning session remains alive until this borrowed guard drops.
        unsafe { (self.session.instance().fp().destroy_space)(self.space) };
    }
}

impl<'a> RoomAnchor<'a> {
    pub(crate) fn enable(extensions: &mut xr::ExtensionSet, available: &xr::ExtensionSet) {
        let supported = available.fb_spatial_entity
            && available.fb_spatial_entity_query
            && available.fb_spatial_entity_storage;
        extensions.fb_spatial_entity = supported;
        extensions.fb_spatial_entity_query = supported;
        extensions.fb_spatial_entity_storage = supported;
    }

    pub(crate) fn new(session: &'a Session, saved_uuid: Option<Uuid>) -> Self {
        let extensions = session.instance().exts();
        let state = if extensions.fb_spatial_entity.is_none()
            || extensions.fb_spatial_entity_query.is_none()
            || extensions.fb_spatial_entity_storage.is_none()
        {
            crate::log_message(4, "workspace_anchor=unavailable");
            State::Disabled
        } else if saved_uuid.is_some() {
            State::Load
        } else {
            State::Idle
        };
        Self { session, saved_uuid, state }
    }

    pub(crate) fn saved_uuid(&self) -> Option<Uuid> {
        self.saved_uuid
    }

    pub(crate) fn pending(&self) -> bool {
        !matches!(self.state, State::Disabled | State::Idle | State::Ready(_, true))
    }

    pub(crate) fn update(
        &mut self,
        world: &xr::Space,
        time: xr::Time,
        allow_create: bool,
    ) -> Option<(Uuid, RigidPose)> {
        match self.state {
            State::Load => {
                let result = self.query(self.saved_uuid.expect("load has a saved UUID"));
                self.state = next_state("query", result);
            }
            State::Idle if allow_create => {
                let result = self.create(world, time);
                self.state = next_state("create", result);
            }
            _ => {}
        }
        let State::Ready(anchor, located) = &mut self.state else { return None };
        let pose = anchor.locate(world, time)?;
        if !*located {
            crate::log_message(4, "workspace_anchor=located");
            *located = true;
        }
        Some((anchor.uuid, pose))
    }

    pub(crate) fn on_event(&mut self, event: &xr::Event<'_>) {
        match (&self.state, *event) {
            (State::Query(id), xr::Event::SpaceQueryResultsAvailableFB(event))
                if *id == event.request_id() =>
            {
                let uuid = self.saved_uuid.expect("query has a saved UUID");
                let result = self.retrieve(*id, uuid)
                    .and_then(|anchor| self.enable_locatable(anchor, true));
                self.state = next_state("query_results", result);
            }
            (State::Query(id), xr::Event::SpaceQueryCompleteFB(event))
                if *id == event.request_id() =>
            {
                // The runtime signals available results before completion.
                crate::log_message(4, &format!("workspace_anchor=query_empty result={:?}", event.result()));
                self.state = State::Disabled;
            }
            (State::Create(id), xr::Event::SpatialAnchorCreateCompleteFB(event))
                if *id == event.request_id() =>
            {
                let result = check(event.result())
                    .and_then(|()| self.take_anchor(event.space(), event.uuid().data))
                    .and_then(|anchor| self.enable_locatable(anchor, false));
                self.state = next_state("create_complete", result);
            }
            (State::Enable { anchor, id, component, .. }, xr::Event::SpaceSetStatusCompleteFB(event))
                if *id == event.request_id()
                    && *component == event.component_type()
                    && anchor.space == event.space()
                    && anchor.uuid == event.uuid().data =>
            {
                let State::Enable { anchor, component, loaded, .. } =
                    mem::replace(&mut self.state, State::Disabled) else { unreachable!() };
                let result = check(event.result()).and_then(|()| {
                    if !event.enabled() {
                        return Err(sys::Result::ERROR_SPACE_COMPONENT_NOT_ENABLED_FB);
                    }
                    if component == sys::SpaceComponentTypeFB::LOCATABLE {
                        self.finish_locatable(anchor, loaded)
                    } else {
                        self.save(anchor)
                    }
                });
                self.state = next_state("enable_component", result);
            }
            (State::Save(anchor, id), xr::Event::SpaceSaveCompleteFB(event))
                if *id == event.request_id()
                    && anchor.space == event.space()
                    && anchor.uuid == event.uuid().data
                    && event.location() == sys::SpaceStorageLocationFB::LOCAL =>
            {
                let State::Save(anchor, _) = mem::replace(&mut self.state, State::Disabled)
                    else { unreachable!() };
                self.state = next_state("save_complete", check(event.result()).map(|()| {
                    self.saved_uuid = Some(anchor.uuid);
                    crate::log_message(4, "workspace_anchor=saved_local");
                    State::Ready(anchor, false)
                }));
            }
            _ => {}
        }
    }

    fn query(&self, uuid: Uuid) -> xr::Result<State<'a>> {
        let functions = self.session.instance().exts().fb_spatial_entity_query.as_ref().unwrap();
        let storage = sys::SpaceStorageLocationFilterInfoFB {
            ty: sys::SpaceStorageLocationFilterInfoFB::TYPE,
            next: ptr::null(),
            location: sys::SpaceStorageLocationFB::LOCAL,
        };
        let mut uuid = sys::UuidEXT { data: uuid };
        let filter = sys::SpaceUuidFilterInfoFB {
            ty: sys::SpaceUuidFilterInfoFB::TYPE,
            next: (&raw const storage).cast(),
            uuid_count: 1,
            uuids: &mut uuid,
        };
        let query = sys::SpaceQueryInfoFB {
            ty: sys::SpaceQueryInfoFB::TYPE,
            next: ptr::null(),
            query_action: sys::SpaceQueryActionFB::LOAD,
            max_result_count: 1,
            timeout: xr::Duration::from_nanos(REQUEST_TIMEOUT_NS),
            filter: (&raw const filter).cast(),
            exclude_filter: ptr::null(),
        };
        let mut id = sys::AsyncRequestIdFB::default();
        // SAFETY: The OpenXR input chain and output request ID stay alive for
        // the call. The runtime owns the asynchronous work after it returns.
        check(unsafe {
            (functions.query_spaces)(self.session.as_raw(), (&raw const query).cast(), &mut id)
        })?;
        Ok(State::Query(id))
    }

    fn retrieve(&self, id: sys::AsyncRequestIdFB, uuid: Uuid) -> xr::Result<Anchor<'a>> {
        let functions = self.session.instance().exts().fb_spatial_entity_query.as_ref().unwrap();
        let mut results = sys::SpaceQueryResultsFB {
            ty: sys::SpaceQueryResultsFB::TYPE,
            next: ptr::null_mut(),
            result_capacity_input: 0,
            result_count_output: 0,
            results: ptr::null_mut(),
        };
        // SAFETY: Zero capacity asks for the size without supplying a buffer.
        check(unsafe {
            (functions.retrieve_space_query_results)(self.session.as_raw(), id, &mut results)
        })?;
        if results.result_count_output != 1 {
            return Err(sys::Result::ERROR_RUNTIME_FAILURE);
        }
        let mut result = sys::SpaceQueryResultFB {
            space: sys::Space::NULL,
            uuid: sys::UuidEXT { data: [0; 16] },
        };
        results.result_capacity_input = 1;
        results.results = &mut result;
        // SAFETY: The initialized output buffer holds the reported result count.
        check(unsafe {
            (functions.retrieve_space_query_results)(self.session.as_raw(), id, &mut results)
        })?;
        let anchor = self.take_anchor(result.space, result.uuid.data)?;
        if results.result_count_output != 1 || anchor.uuid != uuid {
            return Err(sys::Result::ERROR_RUNTIME_FAILURE);
        }
        Ok(anchor)
    }

    fn create(&self, world: &xr::Space, time: xr::Time) -> xr::Result<State<'a>> {
        let functions = self.session.instance().exts().fb_spatial_entity.as_ref().unwrap();
        let info = sys::SpatialAnchorCreateInfoFB {
            ty: sys::SpatialAnchorCreateInfoFB::TYPE,
            next: ptr::null(),
            space: world.as_raw(),
            pose_in_space: xr::Posef::IDENTITY,
            time,
        };
        let mut id = sys::AsyncRequestIdFB::default();
        // SAFETY: world belongs to this session and the info and ID are valid.
        check(unsafe { (functions.create_spatial_anchor)(self.session.as_raw(), &info, &mut id) })?;
        Ok(State::Create(id))
    }

    fn take_anchor(&self, space: sys::Space, uuid: Uuid) -> xr::Result<Anchor<'a>> {
        if space == sys::Space::NULL {
            return Err(sys::Result::ERROR_HANDLE_INVALID);
        }
        let anchor = Anchor { session: self.session, space, uuid };
        if uuid == [0; 16] {
            return Err(sys::Result::ERROR_RUNTIME_FAILURE);
        }
        Ok(anchor)
    }

    fn enable_locatable(&self, anchor: Anchor<'a>, loaded: bool) -> xr::Result<State<'a>> {
        let component = sys::SpaceComponentTypeFB::LOCATABLE;
        match anchor.enable_component(component)? {
            Some(id) => Ok(State::Enable { anchor, id, component, loaded }),
            None => self.finish_locatable(anchor, loaded),
        }
    }

    fn finish_locatable(&self, anchor: Anchor<'a>, loaded: bool) -> xr::Result<State<'a>> {
        if loaded {
            crate::log_message(4, "workspace_anchor=loaded_local");
            return Ok(State::Ready(anchor, false));
        }
        let component = sys::SpaceComponentTypeFB::STORABLE;
        match anchor.enable_component(component)? {
            Some(id) => Ok(State::Enable { anchor, id, component, loaded }),
            None => self.save(anchor),
        }
    }

    fn save(&self, anchor: Anchor<'a>) -> xr::Result<State<'a>> {
        let functions = self.session.instance().exts().fb_spatial_entity_storage.as_ref().unwrap();
        let info = sys::SpaceSaveInfoFB {
            ty: sys::SpaceSaveInfoFB::TYPE,
            next: ptr::null(),
            space: anchor.space,
            location: sys::SpaceStorageLocationFB::LOCAL,
            persistence_mode: sys::SpacePersistenceModeFB::INDEFINITE,
        };
        let mut id = sys::AsyncRequestIdFB::default();
        // SAFETY: anchor keeps the handle alive until the save event or teardown.
        check(unsafe { (functions.save_space)(self.session.as_raw(), &info, &mut id) })?;
        Ok(State::Save(anchor, id))
    }
}

impl Anchor<'_> {
    fn enable_component(&self, component: sys::SpaceComponentTypeFB) -> xr::Result<Option<sys::AsyncRequestIdFB>> {
        let functions = self.session.instance().exts().fb_spatial_entity.as_ref().unwrap();
        let info = sys::SpaceComponentStatusSetInfoFB {
            ty: sys::SpaceComponentStatusSetInfoFB::TYPE,
            next: ptr::null(),
            component_type: component,
            enabled: true.into(),
            timeout: xr::Duration::from_nanos(REQUEST_TIMEOUT_NS),
        };
        let mut id = sys::AsyncRequestIdFB::default();
        // SAFETY: self owns the space, and info and id are live for the call.
        let result = unsafe { (functions.set_space_component_status)(self.space, &info, &mut id) };
        if result == sys::Result::ERROR_SPACE_COMPONENT_STATUS_ALREADY_SET_FB {
            return Ok(None);
        }
        check(result)?;
        Ok(Some(id))
    }

    fn locate(&self, world: &xr::Space, time: xr::Time) -> Option<RigidPose> {
        let mut location = sys::SpaceLocation {
            ty: sys::SpaceLocation::TYPE,
            next: ptr::null_mut(),
            location_flags: sys::SpaceLocationFlags::EMPTY,
            pose: xr::Posef::IDENTITY,
        };
        // SAFETY: Both handles belong to this session and location is initialized
        // as an output structure.
        check(unsafe {
            (self.session.instance().fp().locate_space)(self.space, world.as_raw(), time, &mut location)
        }).ok()?;
        let required = sys::SpaceLocationFlags::POSITION_VALID
            | sys::SpaceLocationFlags::ORIENTATION_VALID
            | sys::SpaceLocationFlags::POSITION_TRACKED
            | sys::SpaceLocationFlags::ORIENTATION_TRACKED;
        if !location.location_flags.contains(required) {
            return None;
        }
        crate::desktop_ui::rigid(location.pose)
    }
}

fn check(result: sys::Result) -> xr::Result<()> {
    if result == sys::Result::SUCCESS { Ok(()) } else { Err(result) }
}

fn next_state<'a>(operation: &str, result: xr::Result<State<'a>>) -> State<'a> {
    match result {
        Ok(state) => state,
        Err(error) => {
            crate::log_message(5, &format!("workspace_anchor=fallback operation={operation} error={error:?}"));
            State::Disabled
        }
    }
}
