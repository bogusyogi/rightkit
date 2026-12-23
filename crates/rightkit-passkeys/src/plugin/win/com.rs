//! The COM surface: `IPluginAuthenticator` (as the OS calls it), its class factory, and the bookkeeping that lets the
//! out-of-process server exit when nothing uses it.
//!
//! The interface is declared from `pluginauthenticator.h` of Windows SDK 10.0.26100.0: IID
//! `d26bcf6f-b54c-43ff-9f06-d5bf148625f7`, methods in vtable order `MakeCredential`, `GetAssertion`, `CancelOperation`,
//! `GetLockStatus` (after the three `IUnknown` slots). `MakeCredential` and `GetAssertion` take a
//! `PCWEBAUTHN_PLUGIN_OPERATION_REQUEST` and a `PWEBAUTHN_PLUGIN_OPERATION_RESPONSE` the caller owns (`[retval][out]`,
//! one level of pointer, not a pointer to a pointer). `GetLockStatus` writes a `PLUGIN_LOCK_STATUS` (`PluginLocked = 0`,
//! `PluginUnlocked = 1`). The header also declares an `EXPERIMENTAL_IPluginAuthenticator` (a different IID, three
//! methods, no request type); this crate implements only the final one.
//!
//! Every method catches panics: unwinding across the COM boundary is undefined behaviour.

use core::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use windows::core::{
    implement, interface, IUnknown, IUnknown_Vtbl, Interface, Ref, BOOL, GUID, HRESULT,
};
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER, S_OK};
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};

use super::ffi::{CancelRequest, OperationRequest, OperationResponse};
use crate::plugin::ceremony::{
    self, Deps, Operation, Refusal, Registry, E_FAIL, E_INVALIDARG, NTE_NOT_FOUND,
};
use crate::plugin::host::{bounded_len, Activity};
use crate::plugin::request::MAX_REQUEST_BYTES;
use crate::plugin::verify::MAX_SIGNATURE_BYTES;

// Methods are snake_case: a COM vtable is matched by slot order, not by name, so the Rust names need not be the
// header's `MakeCredential`, `GetAssertion`, `CancelOperation`, `GetLockStatus`.
#[interface("d26bcf6f-b54c-43ff-9f06-d5bf148625f7")]
pub unsafe trait IPluginAuthenticator: IUnknown {
    unsafe fn make_credential(
        &self,
        request: *const OperationRequest,
        response: *mut OperationResponse,
    ) -> HRESULT;
    unsafe fn get_assertion(
        &self,
        request: *const OperationRequest,
        response: *mut OperationResponse,
    ) -> HRESULT;
    unsafe fn cancel_operation(&self, request: *const CancelRequest) -> HRESULT;
    /// `PLUGIN_LOCK_STATUS`: 0 locked, 1 unlocked.
    unsafe fn get_lock_status(&self, status: *mut i32) -> HRESULT;
}

/// What every COM object of the server shares.
pub struct Shared {
    pub deps: Deps,
    pub registry: Arc<Registry>,
    pub activity: Activity,
}

#[derive(Clone, Copy)]
enum Kind {
    Make,
    Get,
}

/// The GUID's bytes in canonical (textual) order. Used for both the operation and its cancel, so they match.
pub fn guid_bytes(guid: &GUID) -> [u8; 16] {
    guid.to_u128().to_be_bytes()
}

/// A byte range from the OS, bounded and non-empty, as a slice.
///
/// SAFETY: the caller guarantees that a non-null `ptr` points to `len` readable bytes for the call's duration (the
/// OS owns the request buffers for the duration of the COM call).
unsafe fn bounded<'a>(ptr: *const u8, len: u32, max: usize) -> Result<&'a [u8], Refusal> {
    let len = bounded_len(len, max).ok_or(Refusal::Malformed)?;
    if ptr.is_null() {
        return Err(Refusal::Malformed);
    }
    // SAFETY: `ptr` is non-null and the caller guarantees `len` readable bytes for the call's duration.
    Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
}

/// SAFETY: `request` is a valid `OperationRequest` for the duration of the call (checked non-null by the caller).
unsafe fn read_operation(request: &OperationRequest) -> Result<Operation, Refusal> {
    // SAFETY: the OS owns the request buffers, `cb_encoded_request` bytes at `pb_encoded_request`, for the call.
    let encoded = unsafe {
        bounded(
            request.pb_encoded_request,
            request.cb_encoded_request,
            MAX_REQUEST_BYTES,
        )
    }?;
    // SAFETY: as above, for the signature buffer.
    let signature = unsafe {
        bounded(
            request.pb_request_signature,
            request.cb_request_signature,
            MAX_SIGNATURE_BYTES,
        )
    }?;
    Ok(Operation {
        window: request.hwnd as isize,
        transaction: guid_bytes(&request.transaction_id),
        encoded_request: encoded.to_vec(),
        request_signature: signature.to_vec(),
    })
}

/// Copies `bytes` into a `CoTaskMemAlloc` buffer owned by the OS from here on (the Microsoft sample hands the OS a
/// COM-allocated buffer the same way).
///
/// SAFETY: `response` is a valid, writable `OperationResponse`.
unsafe fn publish(response: *mut OperationResponse, bytes: &[u8]) -> Result<(), Refusal> {
    let len = u32::try_from(bytes.len()).map_err(|_| Refusal::EngineRefused)?;
    // SAFETY: CoTaskMemAlloc has no preconditions; a null result is checked below.
    let buffer = unsafe { CoTaskMemAlloc(bytes.len()) }.cast::<u8>();
    if buffer.is_null() {
        return Err(Refusal::EngineRefused);
    }
    // SAFETY: `buffer` is a fresh allocation of `bytes.len()` bytes, so it cannot overlap `bytes`, and the caller
    // guarantees `response` is valid and writable.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len());
        (*response).cb_encoded_response = len;
        (*response).pb_encoded_response = buffer;
    }
    Ok(())
}

/// SAFETY: `request` and `response` are the pointers the OS passed to the COM method.
unsafe fn run(
    shared: &Shared,
    kind: Kind,
    request: *const OperationRequest,
    response: *mut OperationResponse,
) -> HRESULT {
    if request.is_null() || response.is_null() {
        return HRESULT(E_INVALIDARG);
    }
    // The OS must never see a half-filled response, whatever happens next.
    // SAFETY: `response` is non-null and the caller guarantees it is the OS's writable response.
    unsafe {
        (*response).cb_encoded_response = 0;
        (*response).pb_encoded_response = core::ptr::null_mut();
    }

    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, Refusal> {
        // SAFETY: `request` is non-null and the caller guarantees it is the OS's valid request for the call.
        let op = unsafe { read_operation(&*request) }?;
        // Registered before anything slow, so a cancel can reach this operation at any later point.
        let flight = shared.registry.begin(op.transaction)?;
        match kind {
            Kind::Make => ceremony::make_credential(&shared.deps, &op, &flight.token),
            Kind::Get => ceremony::get_assertion(&shared.deps, &op, &flight.token),
        }
    }));
    match outcome {
        // SAFETY: `response` is non-null and the caller guarantees it is valid and writable.
        Ok(Ok(bytes)) => match unsafe { publish(response, &bytes) } {
            Ok(()) => S_OK,
            Err(refusal) => HRESULT(refusal.hresult()),
        },
        Ok(Err(refusal)) => HRESULT(refusal.hresult()),
        Err(_) => HRESULT(E_FAIL),
    }
}

#[implement(IPluginAuthenticator)]
pub struct PluginAuthenticator {
    shared: Arc<Shared>,
}

impl PluginAuthenticator {
    pub fn new(shared: Arc<Shared>) -> Self {
        shared.activity.object_created();
        PluginAuthenticator { shared }
    }
}

impl Drop for PluginAuthenticator {
    fn drop(&mut self) {
        self.shared.activity.object_dropped();
    }
}

impl IPluginAuthenticator_Impl for PluginAuthenticator_Impl {
    unsafe fn make_credential(
        &self,
        request: *const OperationRequest,
        response: *mut OperationResponse,
    ) -> HRESULT {
        // SAFETY: `request` and `response` are the pointers the OS passed to this COM method.
        unsafe { run(&self.shared, Kind::Make, request, response) }
    }

    unsafe fn get_assertion(
        &self,
        request: *const OperationRequest,
        response: *mut OperationResponse,
    ) -> HRESULT {
        // SAFETY: `request` and `response` are the pointers the OS passed to this COM method.
        unsafe { run(&self.shared, Kind::Get, request, response) }
    }

    unsafe fn cancel_operation(&self, request: *const CancelRequest) -> HRESULT {
        if request.is_null() {
            return HRESULT(E_INVALIDARG);
        }
        // An id that is not in flight is `NTE_NOT_FOUND`, as in the Microsoft sample: the operation may just have
        // finished, and the OS needs no more than that.
        // SAFETY: `request` is non-null and is the OS's valid cancel request for the call.
        let transaction = guid_bytes(unsafe { &(*request).transaction_id });
        if self.shared.registry.cancel(&transaction) {
            S_OK
        } else {
            HRESULT(NTE_NOT_FOUND)
        }
    }

    unsafe fn get_lock_status(&self, status: *mut i32) -> HRESULT {
        if status.is_null() {
            return HRESULT(E_INVALIDARG);
        }
        let unlocked = catch_unwind(AssertUnwindSafe(|| {
            ceremony::vault_unlocked(self.shared.deps.engine.as_ref(), &self.shared.deps.methods)
        }))
        .unwrap_or(false);
        // SAFETY: `status` is non-null and is the OS's writable out parameter.
        unsafe { *status = i32::from(unlocked) };
        S_OK
    }
}

#[implement(IClassFactory)]
pub struct Factory {
    shared: Arc<Shared>,
    locks: AtomicUsize,
}

impl Factory {
    pub fn new(shared: Arc<Shared>) -> Self {
        Factory {
            shared,
            locks: AtomicUsize::new(0),
        }
    }
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<'_, IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        let (Some(iid), Some(object)) = (NonNull::new(iid.cast_mut()), NonNull::new(object)) else {
            return Err(E_POINTER.into());
        };
        // SAFETY: `object` is the caller's out-pointer, checked non-null.
        unsafe { object.as_ptr().write(core::ptr::null_mut()) };
        // Aggregation is not supported.
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let unknown: IUnknown = PluginAuthenticator::new(Arc::clone(&self.shared)).into();
        // SAFETY: valid IID and out-pointer; `query` adds the reference the caller receives, and `unknown` is
        // dropped here, leaving exactly the caller's reference.
        unsafe { unknown.query(iid.as_ptr(), object.as_ptr()) }.ok()
    }

    fn LockServer(&self, lock: BOOL) -> windows::core::Result<()> {
        if lock.as_bool() {
            self.locks.fetch_add(1, Ordering::SeqCst);
            self.shared.activity.lock_added();
        } else if self
            .locks
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            self.shared.activity.lock_removed();
        }
        Ok(())
    }
}
