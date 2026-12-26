//! The `sync` and `instances` module slots, named `<Module>_<Field>` after the fields of
//! `SyncApi` and `InstancesApi` in `dotnet/src/Ember.Scripting/Native/Abi.g.cs`, which is how
//! `tools/nds/tables.py` finds a slot's implementation. Signatures follow
//! `crates/ember-abi/api/sync.idl` and `instances.idl` (`nuint` is `usize`, booleans are `i32`).
//! Server, game-transport, hot-reload and instance-host slots return their "unsupported" result.
//!
//! Pointer arguments follow the engine's generated thunks: a null pointer reads as an empty
//! span, an output count is clamped to the caller's buffer, and an out-parameter is zeroed when
//! a slot returns false.

#![allow(non_snake_case)]

use core::slice;

use ember_sync::client::SceneLayout;

use crate::service::{RESULT_INVALID, RESULT_UNAVAILABLE, SyncField, service};

/// `InstanceId`: 8 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InstanceId {
    pub low: u32,
    pub high: u32,
}

/// `InstanceSceneInfo`: 36 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InstanceSceneInfo {
    pub generation: u32,
    pub route: u32,
    pub instance_low: u32,
    pub instance_high: u32,
    pub stage: u32,
    pub layout: u32,
    pub content_version: u32,
    pub spawn: u32,
    pub buffered_bytes: u32,
}

/// `InstanceCall`: 36 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InstanceCall {
    pub kind: u32,
    pub peer: u32,
    pub other_low: u32,
    pub other_high: u32,
    pub identity_low: u32,
    pub identity_high: u32,
    pub reason: u32,
    pub bytes: u32,
    pub despawns: u32,
}

/// `SyncServeOptions`: 16 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SyncServeOptions {
    pub port: u32,
    pub max_peers: u32,
    pub max_per_address: u32,
    pub tick_rate: u32,
}

unsafe fn bytes<'a>(p: *const u8, n: usize) -> &'a [u8] {
    // SAFETY: the caller passes `n` readable bytes at `p`, or a null pointer.
    if p.is_null() || n == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(p, n) }
    }
}

unsafe fn bytes_mut<'a>(p: *mut u8, n: u32) -> &'a mut [u8] {
    // SAFETY: the caller passes `n` writable bytes at `p`, or a null pointer.
    if p.is_null() || n == 0 {
        &mut []
    } else {
        unsafe { slice::from_raw_parts_mut(p, n as usize) }
    }
}

unsafe fn fields<'a>(p: *const SyncField, n: u32) -> &'a [SyncField] {
    // SAFETY: the caller passes `n` SyncField records at `p`, or a null pointer.
    if p.is_null() || n == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(p, n as usize) }
    }
}

fn copy_from(src: &[u8], offset: u32, dst: &mut [u8]) -> u32 {
    let Some(rest) = src.get(offset as usize..) else {
        return 0;
    };
    let n = rest.len().min(dst.len());
    dst[..n].copy_from_slice(&rest[..n]);
    n as u32
}

fn flag(b: bool) -> i32 {
    i32::from(b)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_RegisterEntity(
    name: *const u8,
    name_len: usize,
    relevance: u32,
    radius: f32,
    fields_ptr: *const SyncField,
    fields_count: u32,
    names: *const u8,
    names_len: usize,
) -> u32 {
    // SAFETY: spans as described by the ABI.
    unsafe {
        Sync_RegisterEntityEx(
            name,
            name_len,
            relevance,
            radius,
            fields_ptr,
            fields_count,
            names,
            names_len,
            0,
            0.,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_RegisterMessage(
    name: *const u8,
    name_len: usize,
    kind: u32,
    per_second: f32,
    burst: u32,
    fields_ptr: *const SyncField,
    fields_count: u32,
    names: *const u8,
    names_len: usize,
) -> u32 {
    // SAFETY: spans as described by the ABI.
    let (name, fs, names) = unsafe {
        (
            bytes(name, name_len),
            fields(fields_ptr, fields_count),
            bytes(names, names_len),
        )
    };
    service().register_message(name, kind, per_second, burst, fs, names)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_Serve(
    _options: *const SyncServeOptions,
    _bind: *const u8,
    _bind_len: usize,
    _origins: *const u8,
    _origins_len: usize,
) -> u32 {
    let s = service();
    if s.has_session() {
        s.fail("a sync session is running already");
        return crate::service::RESULT_BUSY;
    }
    s.fail("this platform cannot serve");
    RESULT_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_Join(url: *const u8, url_len: usize) -> u32 {
    // SAFETY: span as described by the ABI.
    service().join(unsafe { bytes(url, url_len) })
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_Stop() {
    service().stop();
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_Role() -> u32 {
    service().role()
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_Port() -> u32 {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_Flush(records: *const u8, records_count: u32) -> u32 {
    // SAFETY: span as described by the ABI.
    service().flush(unsafe { bytes(records, records_count as usize) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_Poll(records: *mut u8, records_count: u32) -> u32 {
    // SAFETY: span as described by the ABI.
    service().poll(unsafe { bytes_mut(records, records_count) })
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_PollNeed() -> u32 {
    service().poll_need()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_LastError(offset: u32, message: *mut u8, message_count: u32) -> u32 {
    // SAFETY: span as described by the ABI.
    copy_from(service().last_error().as_bytes(), offset, unsafe {
        bytes_mut(message, message_count)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_Capabilities() -> u32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_LaunchRole() -> u32 {
    crate::service::ROLE_NONE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_LaunchUrl(_offset: u32, _url: *mut u8, _url_count: u32) -> u32 {
    0
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Sync_Source(
    _kind: u32,
    _name: *const u8,
    _name_len: usize,
    _member: *const u8,
    _member_len: usize,
    _file: *const u8,
    _file_len: usize,
    _line: u32,
) {
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Sync_RegisterEntityEx(
    name: *const u8,
    name_len: usize,
    relevance: u32,
    radius: f32,
    fields_ptr: *const SyncField,
    fields_count: u32,
    names: *const u8,
    names_len: usize,
    flags: u32,
    quantization: f32,
) -> u32 {
    // SAFETY: spans as described by the ABI.
    let (name, fs, names) = unsafe {
        (
            bytes(name, name_len),
            fields(fields_ptr, fields_count),
            bytes(names, names_len),
        )
    };
    service().register_entity(name, relevance, radius, fs, names, flags, quantization)
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_ReloadBegin() -> u32 {
    RESULT_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_FormerName(
    _ty: *const u8,
    _ty_len: usize,
    _field: *const u8,
    _field_len: usize,
    _old: *const u8,
    _old_len: usize,
) -> u32 {
    RESULT_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_ReloadCommit() -> u32 {
    RESULT_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_ReloadCancel() {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_TransportStart(_role: u32, _options: *const SyncServeOptions) -> u32 {
    let s = service();
    if s.has_session() {
        s.fail("a sync session is running already");
        return crate::service::RESULT_BUSY;
    }
    s.fail("game transports are not available on the DS; join a ws:// URL");
    RESULT_INVALID
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_TransportAccept(
    _link: u32,
    _identity: u64,
    _address: *const u8,
    _address_len: usize,
) -> u32 {
    RESULT_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_TransportReceive(
    _link: u32,
    _packet: *const u8,
    _packet_count: u32,
) -> u32 {
    RESULT_INVALID
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_TransportClosed(_link: u32, _reason: u32) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Sync_TransportPoll(_records: *mut u8, _records_count: u32) -> u32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_TransportNeed() -> u32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Sync_TransportIdentity(_peer: u32) -> u64 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_Enable() -> i32 {
    flag(service().enable_instances())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_GetCurrent(id: *mut InstanceId) -> i32 {
    let value = service().session().and_then(|s| s.client.instance_id());
    if !id.is_null() {
        let v = value.unwrap_or(0);
        // SAFETY: a non-null out-parameter points to an InstanceId.
        unsafe {
            *id = InstanceId {
                low: v as u32,
                high: (v >> 32) as u32,
            }
        };
    }
    flag(value.is_some())
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_Route() -> u32 {
    service()
        .instance_client()
        .and_then(|s| s.client.route())
        .map_or(0, u32::from)
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_IsReady() -> i32 {
    flag(
        service()
            .instance_client()
            .is_some_and(|s| s.client.instance_ready()),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_Ready(route: u32) -> i32 {
    flag(service().with_instance_client(|c| c.ready(route)))
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_IsPeerReady(_peer: u32) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_ClaimIdentity(_peer: u32, _low: u32, _high: u32) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_QueueTransfer(
    _peer: u32,
    _destination: *const InstanceId,
    _data: *const u8,
    _data_count: u32,
    _despawns: *const u32,
    _despawns_count: u32,
) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_Callback(call: *mut InstanceCall) -> i32 {
    if !call.is_null() {
        // SAFETY: a non-null out-parameter points to an InstanceCall.
        unsafe { *call = InstanceCall::default() };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_ReadCallback(
    _offset: u32,
    _data: *mut u8,
    _data_count: u32,
) -> u32 {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_Complete(
    _accepted: u32,
    _data: *const u8,
    _data_count: u32,
    _despawns: *const u32,
    _despawns_count: u32,
) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_ConfigureScenes(enabled: u32) -> i32 {
    flag(service().configure_scenes(enabled))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Instances_GetSceneTransition(info: *mut InstanceSceneInfo) -> i32 {
    let scene = service()
        .instance_client()
        .and_then(|s| s.client.scene_transition());
    let value = scene.map(|scene| InstanceSceneInfo {
        generation: scene.generation,
        route: u32::from(scene.route),
        instance_low: scene.instance_id as u32,
        instance_high: (scene.instance_id >> 32) as u32,
        stage: scene.stage as u32 + 1,
        layout: scene.layout.map_or(0, |l| l.key),
        content_version: scene.layout.map_or(0, |l| l.version),
        spawn: scene.layout.map_or(0, |l| l.spawn),
        buffered_bytes: scene.buffered_bytes as u32,
    });
    if !info.is_null() {
        // SAFETY: a non-null out-parameter points to an InstanceSceneInfo.
        unsafe { *info = value.unwrap_or_default() };
    }
    flag(value.is_some())
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_ResolveScene(
    generation: u32,
    layout: u32,
    content_version: u32,
    spawn: u32,
) -> i32 {
    flag(service().with_instance_client(|c| {
        c.resolve_scene(
            generation,
            SceneLayout {
                key: layout,
                version: content_version,
                spawn,
            },
        )
    }))
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_InstallScene(generation: u32, content_version: u32) -> i32 {
    flag(service().with_instance_client(|c| c.install_scene(generation, content_version)))
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_ReadyScene(generation: u32) -> i32 {
    flag(service().with_instance_client(|c| c.ready_scene(generation)))
}

#[unsafe(no_mangle)]
pub extern "C" fn Instances_FailScene(generation: u32) -> i32 {
    flag(service().with_instance_client(|c| c.fail_scene(generation)))
}

/// Moves the connection without draining records, e.g. once per frame from the host loop while
/// the script does not poll. Optional: the script's `Sync_Poll` pumps once per frame anyway.
#[unsafe(no_mangle)]
pub extern "C" fn ember_nds_net_pump() {
    service().pump();
}

/// Mixes entropy (a hardware tick count, the RTC) into the WebSocket key and mask generator.
#[unsafe(no_mangle)]
pub extern "C" fn ember_nds_net_seed(low: u32, high: u32) {
    service().mix_seed(u64::from(low) | u64::from(high) << 32);
}

/// Socket call failures since start, for the host's diagnostics; `last_errno` (if not null)
/// receives the errno of the latest.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ember_nds_net_socket_errors(last_errno: *mut i32) -> u32 {
    let (count, errno) = crate::sys::errors();
    if !last_errno.is_null() {
        // SAFETY: a non-null out-parameter points to an int32_t.
        unsafe { *last_errno = errno };
    }
    count
}
