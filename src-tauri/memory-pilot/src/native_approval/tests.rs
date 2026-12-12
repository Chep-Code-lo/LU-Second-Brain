//! Real unanswered native modal tests run in child test processes. They never
//! send a button command or physical Yes/No input, and touch no candidate GUI.
use super::*;
use std::{
    process::{Command, Stdio},
    sync::{Arc, atomic::{AtomicBool, AtomicU64}, mpsc::{self, Receiver}},
    thread::{self, JoinHandle}, time::{Duration, Instant},
};

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }
#[repr(C)]
struct Message { hwnd: H, message: u32, wparam: usize, lparam: isize, time: u32, point: Point, private: u32 }
#[link(name = "user32")]
extern "system" {
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32,
        x: i32, y: i32, width: i32, height: i32, parent: H, menu: H, instance: H, param: H) -> H;
    fn DestroyWindow(window: H) -> i32;
    fn ShowWindow(window: H, command: i32) -> i32;
    fn PostMessageW(window: H, message: u32, wparam: usize, lparam: isize) -> i32;
    fn PeekMessageW(message: *mut Message, window: H, first: u32, last: u32, remove: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn GetFocus() -> H;
    fn GetWindowTextW(window: H, text: *mut u16, size: i32) -> i32;
}
struct TestOwner(H);
impl TestOwner {
    fn new() -> Self {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let name: Vec<u16> = "TEST ONLY native approval cancellation owner\0".encode_utf16().collect();
        let window = unsafe { CreateWindowExW(0, class.as_ptr(), name.as_ptr(),
            0x00cf_0000 | 0x1000_0000, -20_000, -20_000, 600, 400,
            std::ptr::null_mut(), std::ptr::null_mut(), GetModuleHandleW(std::ptr::null()), std::ptr::null_mut()) };
        assert!(!window.is_null(), "native test owner creation failed");
        Self(window)
    }
}
impl Drop for TestOwner {
    fn drop(&mut self) { if unsafe { IsWindow(self.0) } != 0 { unsafe { DestroyWindow(self.0); } } }
}
fn pump() {
    let mut message: Message = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) } != 0 {
        unsafe { TranslateMessage(&message); DispatchMessageW(&message); }
    }
}
fn wait<T>(rx: &Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        pump();
        match rx.try_recv() {
            Ok(value) => return value,
            Err(mpsc::TryRecvError::Disconnected) => panic!("native test worker disconnected"),
            Err(mpsc::TryRecvError::Empty) => (),
        }
        assert!(Instant::now() < deadline, "native modal cancellation did not finish within8seconds");
        thread::sleep(Duration::from_millis(5));
    }
}
fn pause(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline { pump(); thread::sleep(Duration::from_millis(5)); }
}
struct Worker { created: Receiver<isize>, done: Receiver<R<bool>>, join: JoinHandle<()> }
fn worker(owner: &TestOwner, alive: impl Fn() -> R<()> + Send + 'static) -> Worker {
    let owner = owner.0 as isize;
    let (created_tx, created) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    let join = thread::spawn(move || {
        let result = approve_impl(owner, "TEST ONLY unanswered native approval",
            "Synthetic native cancellation regression. Do not click either button. No repository, key, memory or authorization is opened.",
            &alive, Some(&|hwnd| {
                // Inspect native default-denial controls, without invoking them.
                assert_eq!(unsafe { SendMessageW(hwnd as H, 0x400 /* DM_GETDEFID */, 0, 0) } & 0xffff, IDNO as isize);
                assert_eq!(unsafe { GetFocus() }, unsafe { GetDlgItem(hwnd as H, IDNO as i32) });
                for (id, expected) in [(IDYES, "Yes"), (IDNO, "No")] {
                    let button = unsafe { GetDlgItem(hwnd as H, id as i32) };
                    let mut text = [0u16; 16];
                    let length = unsafe { GetWindowTextW(button, text.as_mut_ptr(), text.len() as i32) };
                    assert_eq!(String::from_utf16(&text[..length as usize]).unwrap(), expected);
                    // WM_INITDIALOG runs just before Windows shows the parent;
                    // inspect the actual visible style, not transient HWND visibility.
                    assert_ne!(unsafe { GetWindowLongPtrW(button, -16) } & 0x1000_0000, 0);
                }
                created_tx.send(hwnd).unwrap();
            }));
        done_tx.send(result).unwrap();
    });
    Worker { created, done, join }
}
fn finish(worker: Worker, dialog: isize) -> R<bool> {
    let result = wait(&worker.done);
    worker.join.join().unwrap();
    assert_eq!(unsafe { IsWindow(dialog as H) }, 0, "ended dialog remains alive");
    result
}
fn isolated(name: &str, body: impl FnOnce()) {
    const CHILD: &str = "LU_NATIVE_APPROVAL_TEST_CASE";
    if std::env::var(CHILD).as_deref() == Ok(name) { body(); return; }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("native_approval::tests::{name}"), "--nocapture"])
        .env(CHILD, name).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if child.try_wait().unwrap().is_some() { break; }
        if Instant::now() >= deadline {
            // Only this intentionally bounded child test can be stopped. Never
            // a candidate, fixture, shared test process or WebView2 process.
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            panic!("native approval child timed out: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "native approval child failed: {} {}",
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
fn unanswered_native_dialog_cancellation_ends_worker_and_reenables_owner() {
    isolated("unanswered_native_dialog_cancellation_ends_worker_and_reenables_owner", || {
        let owner = TestOwner::new();
        let cancelled = Arc::new(AtomicBool::new(false));
        let gate = Arc::clone(&cancelled);
        let request = worker(&owner, move || if gate.load(Ordering::Acquire) { Err("test cancelled".into()) } else { Ok(()) });
        let dialog = wait(&request.created);
        assert_ne!(unsafe { IsWindow(dialog as H) }, 0);
        cancelled.store(true, Ordering::Release);
        assert!(finish(request, dialog).is_err());
        assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0);
        assert_ne!(unsafe { IsWindowVisible(owner.0) }, 0);
    });
}

#[test]
fn unanswered_native_dialog_owner_loss_is_terminal_denial() {
    isolated("unanswered_native_dialog_owner_loss_is_terminal_denial", || {
        let owner = TestOwner::new();
        let request = worker(&owner, || Ok(()));
        let dialog = wait(&request.created);
        // WM_CLOSE is sent only to our own disposable owner, never to a Yes/No
        // control. Its owning thread destroys it through normal native dispatch.
        assert_ne!(unsafe { PostMessageW(owner.0, WM_CLOSE, 0, 0) }, 0);
        assert!(finish(request, dialog).is_err());
        assert_eq!(unsafe { IsWindow(owner.0) }, 0);
    });
}

#[test]
fn native_owner_pin_rejects_destroyed_and_same_thread_replacement() {
    isolated("native_owner_pin_rejects_destroyed_and_same_thread_replacement", || {
        let old = TestOwner::new();
        let pin = Owner::pin(old.0 as isize).unwrap();
        assert_ne!(unsafe { DestroyWindow(old.0) }, 0);
        let replacement = TestOwner::new();
        assert!(pin.check().is_err());
        let fresh = Owner::pin(replacement.0 as isize).unwrap();
        drop(pin); // Old cleanup cannot remove the replacement invocation pin.
        fresh.check().unwrap();
    });
}

#[test]
fn independent_native_dialogs_cannot_cancel_each_other() {
    isolated("independent_native_dialogs_cannot_cancel_each_other", || {
        let one = TestOwner::new(); let two = TestOwner::new();
        let cancelled_one = Arc::new(AtomicBool::new(false));
        let cancelled_two = Arc::new(AtomicBool::new(false));
        let gate = Arc::clone(&cancelled_one);
        let first = worker(&one, move || if gate.load(Ordering::Acquire) { Err("one ended".into()) } else { Ok(()) });
        let first_dialog = wait(&first.created);
        let gate = Arc::clone(&cancelled_two);
        let second = worker(&two, move || if gate.load(Ordering::Acquire) { Err("two ended".into()) } else { Ok(()) });
        let second_dialog = wait(&second.created);
        cancelled_one.store(true, Ordering::Release);
        assert!(finish(first, first_dialog).is_err());
        pause(250);
        assert_ne!(unsafe { IsWindow(second_dialog as H) }, 0);
        assert!(matches!(second.done.try_recv(), Err(mpsc::TryRecvError::Empty)));
        cancelled_two.store(true, Ordering::Release);
        assert!(finish(second, second_dialog).is_err());
        assert_ne!(unsafe { IsWindowEnabled(one.0) }, 0);
        assert_ne!(unsafe { IsWindowEnabled(two.0) }, 0);
    });
}

#[test]
fn old_native_generation_cannot_end_a_fresh_pending_dialog() {
    isolated("old_native_generation_cannot_end_a_fresh_pending_dialog", || {
        let owner = TestOwner::new(); let generation = Arc::new(AtomicU64::new(1));
        let gate = Arc::clone(&generation);
        let old = worker(&owner, move || if gate.load(Ordering::Acquire) == 1 { Ok(()) } else { Err("old generation".into()) });
        let old_dialog = wait(&old.created);
        generation.store(2, Ordering::Release);
        assert!(finish(old, old_dialog).is_err());
        let gate = Arc::clone(&generation);
        let fresh = worker(&owner, move || if gate.load(Ordering::Acquire) == 2 { Ok(()) } else { Err("fresh generation ended".into()) });
        let fresh_dialog = wait(&fresh.created);
        pause(250);
        assert_ne!(unsafe { IsWindow(fresh_dialog as H) }, 0);
        assert!(matches!(fresh.done.try_recv(), Err(mpsc::TryRecvError::Empty)));
        generation.store(3, Ordering::Release);
        assert!(finish(fresh, fresh_dialog).is_err());
    });
}

#[test]
fn native_pending_deadline_expires_without_a_button_decision() {
    isolated("native_pending_deadline_expires_without_a_button_decision", || {
        let owner = TestOwner::new(); let deadline = Instant::now() + Duration::from_millis(700);
        let request = worker(&owner, move || if Instant::now() < deadline { Ok(()) } else { Err("existing action expired".into()) });
        let dialog = wait(&request.created);
        assert!(finish(request, dialog).is_err());
        assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0);
    });
}

#[test]
fn native_lifetime_callback_panic_is_denial_not_ffi_unwind() {
    isolated("native_lifetime_callback_panic_is_denial_not_ffi_unwind", || {
        let owner = TestOwner::new(); let panic_after_creation = Arc::new(AtomicBool::new(false));
        let gate = Arc::clone(&panic_after_creation);
        let request = worker(&owner, move || { assert!(!gate.load(Ordering::Acquire), "synthetic native gate panic"); Ok(()) });
        let dialog = wait(&request.created);
        panic_after_creation.store(true, Ordering::Release);
        assert!(finish(request, dialog).is_err());
        assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0);
    });
}

#[test]
fn invalid_hidden_or_already_revoked_owner_never_opens_a_dialog() {
    isolated("invalid_hidden_or_already_revoked_owner_never_opens_a_dialog", || {
        assert!(approve(0, "Synthetic", "No valid owner", || Ok(())).is_err());
        let owner = TestOwner::new();
        unsafe { ShowWindow(owner.0, 0); }
        assert!(approve(owner.0 as isize, "Synthetic", "Hidden owner", || Ok(())).is_err());
        unsafe { ShowWindow(owner.0, 5); }
        assert!(approve_impl(owner.0 as isize, "Synthetic", "Revoked context", &|| Err("revoked before creation".into()),
            Some(&|_| panic!("revoked action created a dialog"))).is_err());
        assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0);
    });
}

#[test]
fn native_description_is_bounded_and_template_is_dword_aligned() {
    assert!(template("", "text").is_err());
    assert!(template("Synthetic", "\0").is_err());
    assert!(template("Synthetic", &"x".repeat(16_385)).is_err());
    let words = template("Synthetic", "Purpose\nProject\nNo authorization yet.").unwrap();
    assert_eq!(words.as_ptr() as usize % 4, 0);
    assert!(words.len() > 50);
}

/// Integration regression through the actual isolated LocalIdentity project
/// transition and the real owned OS dialog. Revocation must dismiss the
/// unanswered prompt as cancellation and prevent the project transition.
#[test]
fn actual_native_project_approval_revocation_closes_modal_without_commit() {
    isolated("actual_native_project_approval_revocation_closes_modal_without_commit", || {
        use crate::{
            authority::Caller,
            local_identity::{IdentityMode, LocalIdentity, CANDIDATE_APP, CANDIDATE_WINDOW},
        };
        use crate::local_identity::projects::ProjectAction;
        let identity = Arc::new(LocalIdentity::open_adapter_fixture(&crate::tests::dir()).unwrap());
        let native = identity.attach_native_window(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() }).unwrap();
        let ticket = identity.begin_approval(&native, IdentityMode::LocalDeviceOnly, false).unwrap();
        let lease = identity.finish_approval(&native, ticket, Duration::from_secs(900), |_| Ok(true), || Ok(native.clone())).unwrap();
        let baseline = identity.projects(&native, &lease).unwrap();
        assert_eq!(baseline.len(), 1);

        let owner = TestOwner::new();
        let hwnd = owner.0 as isize;
        let (created_tx, created_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker_identity = Arc::clone(&identity);
        let worker_native = native.clone();
        let worker = thread::spawn(move || {
            let result = worker_identity.change_project(&worker_native, &lease, ProjectAction::Create,
                |description| approve_impl(hwnd, "TEST ONLY revoked project scope", "Synthetic isolated project scope. This unanswered dialog must close on revocation; no Yes/No is sent.",
                    &|| description.prompt_lifetime.check(), Some(&|dialog| created_tx.send(dialog).unwrap())),
                || Ok(worker_native.clone()));
            done_tx.send(result).unwrap();
        });
        let dialog = wait(&created_rx);
        assert_ne!(unsafe { IsWindow(dialog as H) }, 0);

        // The real authority revocation advances the native generation before
        // waiting for normal cleanup. The timer is deny-only and owns this HWND.
        identity.revoke(&native).unwrap();
        assert!(wait(&done_rx).is_err());
        worker.join().unwrap();
        assert_eq!(unsafe { IsWindow(dialog as H) }, 0);
        assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0);

        // A new native epoch remains usable; the old cancellation did not
        // authorize or mutate a project and cannot cancel the fresh lifetime.
        let fresh = identity.begin_approval(&native, IdentityMode::LocalDeviceOnly, false).unwrap();
        let fresh = identity.finish_approval(&native, fresh, Duration::from_secs(900), |_| Ok(true), || Ok(native.clone())).unwrap();
        assert_eq!(identity.projects(&native, &fresh).unwrap(), baseline);
    });
}

#[test]
fn actual_native_unlock_prompt_is_cancelled_when_a_new_ticket_supersedes_it() {
    isolated("actual_native_unlock_prompt_is_cancelled_when_a_new_ticket_supersedes_it", || {
        use crate::{authority::Caller, local_identity::{IdentityMode, LocalIdentity, CANDIDATE_APP, CANDIDATE_WINDOW}};
        let identity=Arc::new(LocalIdentity::open_adapter_fixture(&crate::tests::dir()).unwrap());
        let native=identity.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();
        let old=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        let owner=TestOwner::new(); let hwnd=owner.0 as isize;
        let (created_tx,created_rx)=mpsc::channel(); let (done_tx,done_rx)=mpsc::channel();
        let worker_identity=Arc::clone(&identity); let worker_native=native.clone();
        let worker=thread::spawn(move||{
            let result=worker_identity.finish_approval(&worker_native,old,Duration::from_secs(900),
                |d|approve_with_test_observer(hwnd,"TEST ONLY superseded unlock","Synthetic only; no protected operation.",||d.prompt_lifetime.check(),|dialog|created_tx.send(dialog).unwrap()),
                ||Ok(worker_native.clone()));
            done_tx.send(result).unwrap();
        });
        let dialog=wait(&created_rx); assert_ne!(unsafe{IsWindow(dialog as H)},0);
        let fresh=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        assert!(wait(&done_rx).is_err()); worker.join().unwrap();
        assert_eq!(unsafe{IsWindow(dialog as H)},0);
        assert!(identity.current_lease(&native).unwrap().is_none());
        // Test-only callback accepts the fresh ticket so the new epoch is
        // proven usable; this is not candidate human-approval evidence.
        let lease=identity.finish_approval(&native,fresh,Duration::from_secs(900),|_|Ok(true),||Ok(native.clone())).unwrap();
        assert!(identity.current_lease(&native).unwrap().is_some());
        identity.revoke(&native).unwrap(); drop(lease);
    });
}

#[test]
fn stale_yes_after_native_revocation_cannot_open_or_issue_a_lease() {
    isolated("stale_yes_after_native_revocation_cannot_open_or_issue_a_lease", || {
        use crate::{authority::Caller, local_identity::{IdentityMode, LocalIdentity, CANDIDATE_APP, CANDIDATE_WINDOW}};
        let identity=LocalIdentity::open_adapter_fixture(&crate::tests::dir()).unwrap();
        let native=identity.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();
        let ticket=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        let result=identity.finish_approval(&native,ticket,Duration::from_secs(900),|_|Ok(true),||{
            identity.revoke(&native)?; Ok(native.clone())
        });
        assert!(result.is_err());
        assert!(identity.current_lease(&native).unwrap().is_none());
    });
}

#[test]
fn actual_native_project_prompt_is_cancelled_when_unlock_supersedes_it() {
    isolated("actual_native_project_prompt_is_cancelled_when_unlock_supersedes_it", || {
        use crate::{authority::Caller, local_identity::{IdentityMode, LocalIdentity, CANDIDATE_APP, CANDIDATE_WINDOW}};
        use crate::local_identity::projects::ProjectAction;
        let identity=Arc::new(LocalIdentity::open_adapter_fixture(&crate::tests::dir()).unwrap());
        let native=identity.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();
        let ticket=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        let lease=identity.finish_approval(&native,ticket,Duration::from_secs(900),|_|Ok(true),||Ok(native.clone())).unwrap();
        let baseline=identity.projects(&native,&lease).unwrap();
        let owner=TestOwner::new();let hwnd=owner.0 as isize;
        let (created_tx,created_rx)=mpsc::channel();let (done_tx,done_rx)=mpsc::channel();
        let worker_identity=Arc::clone(&identity);let worker_native=native.clone();
        let worker=thread::spawn(move||{
            let result=worker_identity.change_project(&worker_native,&lease,ProjectAction::Create,
                |d|approve_with_test_observer(hwnd,"TEST ONLY superseded project","Synthetic project scope; no project change yet.",||d.prompt_lifetime.check(),|dialog|created_tx.send(dialog).unwrap()),
                ||Ok(worker_native.clone()));done_tx.send(result).unwrap();
        });
        let dialog=wait(&created_rx);assert_ne!(unsafe{IsWindow(dialog as H)},0);
        let fresh=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        assert!(wait(&done_rx).is_err());worker.join().unwrap();assert_eq!(unsafe{IsWindow(dialog as H)},0);
        let lease=identity.finish_approval(&native,fresh,Duration::from_secs(900),|_|Ok(true),||Ok(native.clone())).unwrap();
        assert_eq!(identity.projects(&native,&lease).unwrap(),baseline);
        identity.revoke(&native).unwrap();
    });
}

#[cfg(feature="encrypted-storage")]
#[test]
fn actual_native_snapshot_prompt_revocation_cannot_create_or_restore_snapshot() {
    isolated("actual_native_snapshot_prompt_revocation_cannot_create_or_restore_snapshot", || {
        use crate::{authority::Caller, local_identity::{IdentityMode, LocalIdentity, SnapshotAction, CANDIDATE_APP, CANDIDATE_WINDOW}};
        let identity=Arc::new(LocalIdentity::open_isolated_candidate(&crate::tests::dir()).unwrap());
        let native=identity.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();
        let unlock=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        let lease=identity.finish_approval(&native,unlock,Duration::from_secs(900),|_|Ok(true),||Ok(native.clone())).unwrap();
        let owner=TestOwner::new();let hwnd=owner.0 as isize;
        let (created_tx,created_rx)=mpsc::channel();let (done_tx,done_rx)=mpsc::channel();
        let worker_identity=Arc::clone(&identity);let worker_native=native.clone();let worker_lease=lease.clone();
        let worker=thread::spawn(move||{
            let result=worker_identity.execute_snapshot(&worker_native,&worker_lease,SnapshotAction::Create,
                |d|approve_with_test_observer(hwnd,"TEST ONLY revoked snapshot","Synthetic snapshot purpose; cancellation must prevent work.",||d.prompt_lifetime.check(),|dialog|created_tx.send(dialog).unwrap()),
                ||Ok(worker_native.clone()));done_tx.send(result).unwrap();
        });
        let dialog=wait(&created_rx);assert_ne!(unsafe{IsWindow(dialog as H)},0);
        identity.revoke(&native).unwrap();
        assert!(wait(&done_rx).is_err());worker.join().unwrap();assert_eq!(unsafe{IsWindow(dialog as H)},0);
        assert!(identity.storage_locked());
        let fresh=identity.begin_approval(&native,IdentityMode::LocalDeviceOnly,false).unwrap();
        let fresh=identity.finish_approval(&native,fresh,Duration::from_secs(900),|_|Ok(true),||Ok(native.clone())).unwrap();
        assert!(identity.snapshot_catalog(&native,&fresh).unwrap().is_empty());
        identity.revoke(&native).unwrap();
    });
}
