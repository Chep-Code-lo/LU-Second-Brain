//! Opt-in Windows ETW metadata. Capture this provider by GUID in a bounded
//! circular ETW session. The application neither opens a trace file nor exposes
//! a trace IPC endpoint. An observer must check ETW's lost-event counters.
use std::{cell::Cell, sync::{OnceLock, atomic::{AtomicU64, Ordering}}};

pub const PROVIDER_GUID: &str = "{59c2a5e4-8066-42cf-a101-d205a90b8a2d}";

#[repr(C)]
struct Guid { data1: u32, data2: u16, data3: u16, data4: [u8; 8] }
const PROVIDER: Guid = Guid { data1: 0x59c2a5e4, data2: 0x8066, data3: 0x42cf,
    data4: [0xa1, 0x01, 0xd2, 0x05, 0xa9, 0x0b, 0x8a, 0x2d] };
#[link(name="advapi32")]
extern "system" {
    fn EventRegister(id: *const Guid, callback: *const std::ffi::c_void,
        context: *const std::ffi::c_void, handle: *mut u64) -> u32;
    fn EventProviderEnabled(handle: u64, level: u8, keyword: u64) -> u8;
    fn EventWriteString(handle: u64, level: u8, keyword: u64, value: *const u16) -> u32;
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    CommandStarted, CallerDenied, BrowserDenied, RouteAdmitted, BrowserAdmitted, GrantDenied, GrantAdmitted,
    NativeWorkStarted, NativeWorkEnded, WorkerCancelled, DeliveryAllowed, DeliverySuppressed,
    RequestEnded, WindowRevoked, BrowserRevoked, GraphProgress, GraphAuthorityCancelled, GraphDeadline,
    GraphCompleted, GraphFailed, ProfileCreate, ProfileExisting, ProfilePublished,
    KeyWrapped, KeyUnwrapped, KeyDenied, WitnessMatched, WitnessDenied, EnvelopeDenied, ProfileBindingDenied,
    MainPinned, WalPinned, ShmPinned, JournalPinned, MainViewOpened, WalViewOpened,
    JournalViewOpened, ViewClosed, SidecarDeleted, StorageInvalidated, CommitJournalFound,
    CommitRecoveredPrevious, CommitRecoveredCurrent, PinReleased, ConnectionReady,
    ConnectionCloseAccepted, ConnectionCloseDenied, DirectoryVerified, DirectoryDenied,
}

pub fn next_resource_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// IDs are local to a process. Zero means no observed binding. Grant generation
/// is assigned only after the native grant validator accepts the lease.
#[derive(Clone, Copy, Default)]
pub struct Operation { id: u64, generation: u64, window: u64, command: u8 }
thread_local! { static CURRENT: Cell<Operation> = const { Cell::new(Operation { id:0, generation:0, window:0, command:0 }) }; }
impl Operation {
    pub fn new(generation: u64) -> Self {
        Self { id: next_resource_id(), generation, ..Self::default() }
    }
    pub fn for_window(self, window: u64) -> Self { Self { window, ..self } }
    pub(crate) fn with_grant(self, generation: u64) -> Self { Self { generation, ..self } }
    pub(crate) fn command(self, command: u8) -> Self { Self { command, ..self } }
    /// Bind only synchronous work on this thread; never span an await.
    pub fn within<T>(self, work: impl FnOnce() -> T) -> T {
        struct Restore(Operation);
        impl Drop for Restore { fn drop(&mut self) { CURRENT.set(self.0); } }
        let _restore = Restore(CURRENT.replace(self));
        work()
    }
    pub fn event(self, event: Event) { self.emit(event, 0) }
    fn emit(self, event: Event, resource: u64) {
        static HANDLE: OnceLock<u64> = OnceLock::new();
        let handle = *HANDLE.get_or_init(|| {
            let mut value = 0;
            // Process-lifetime provider in the main executable, no callbacks.
            let status = unsafe { EventRegister(&PROVIDER, std::ptr::null(), std::ptr::null(), &mut value) };
            if status == 0 { value } else { 0 }
        });
        if handle == 0 || unsafe { EventProviderEnabled(handle, 4, 1) } == 0 { return; }
        // EventWriteString's ETW header supplies timestamp, PID and TID. Only
        // vocabulary from Event and numbers generated inside native code enter
        // this record. No renderer text, handle, GUID, path, or token.
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let fields = format!("v=1 seq={seq} op={} generation={} window={} cmd={} resource={resource} event={event:?}",
            self.id, self.generation, self.window, self.command);
        let value: Vec<u16> = fields.encode_utf16().chain(Some(0)).collect();
        unsafe { EventWriteString(handle, 4, 1, value.as_ptr()); }
    }
}
pub(crate) fn current_window() -> u64 { CURRENT.get().window }
pub fn current_event(event: Event) { CURRENT.get().event(event); }
pub fn current_resource_event(event: Event, resource: u64) { CURRENT.get().emit(event, resource); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_and_unwound_scopes_restore_the_thread_binding() {
        assert_eq!(current_window(), 0);
        Operation::new(7).for_window(9).within(|| {
            let _ = std::panic::catch_unwind(|| Operation::new(8).for_window(10).within(|| {
                assert_eq!(current_window(), 10);
                panic!("synthetic unwind")
            }));
            assert_eq!(current_window(), 9);
        });
        assert_eq!(current_window(), 0);
    }
}
