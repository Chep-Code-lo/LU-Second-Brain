//! Test-only native-adapter decisions exercise final authority checks. These
//! callbacks are not physical approval evidence for any candidate executable.
use super::*;
use super::projects::ProjectAction;
use std::cell::RefCell;

fn fixture() -> (LocalIdentity, NativeWindow) {
    let identity = LocalIdentity::open_adapter_fixture(&crate::tests::dir()).unwrap();
    let window = identity.attach_native_window(Caller {
        app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into(),
    }).unwrap();
    (identity, window)
}

fn unlock(identity: &LocalIdentity, window: &NativeWindow) -> Lease {
    let ticket = identity.begin_approval(window, IdentityMode::LocalDeviceOnly, false).unwrap();
    identity.finish_approval(window, ticket, Duration::from_secs(120), |description| {
        description.prompt_lifetime.check()?;
        Ok(true)
    }, || Ok(window.clone())).unwrap()
}

#[test]
fn late_yes_after_native_revocation_cannot_issue_a_lease_and_fresh_approval_works() {
    let (identity, window) = fixture();
    let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
    let result = identity.finish_approval(&window, ticket, Duration::from_secs(120), |description| {
        description.prompt_lifetime.check().unwrap();
        identity.revoke(&window).unwrap();
        assert!(description.prompt_lifetime.check().is_err());
        Ok(true) // A late affirmative adapter result must remain tentative.
    }, || Ok(window.clone()));
    assert!(result.is_err());
    assert!(identity.current_lease(&window).unwrap().is_none());
    let fresh = unlock(&identity, &window);
    assert!(identity.begin_operation(&window, &fresh, Purpose::Read).is_ok());
}

#[test]
fn replaced_pending_ticket_cancels_old_lifetime_without_consuming_new_approval() {
    let (identity, window) = fixture();
    let old = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
    let replacement = RefCell::new(None);
    let result = identity.finish_approval(&window, old, Duration::from_secs(120), |description| {
        description.prompt_lifetime.check().unwrap();
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        assert!(description.prompt_lifetime.check().is_err());
        *replacement.borrow_mut() = Some(ticket);
        Ok(true)
    }, || Ok(window.clone()));
    assert!(result.is_err());
    let fresh = identity.finish_approval(&window, replacement.into_inner().unwrap(), Duration::from_secs(120),
        |description| { description.prompt_lifetime.check()?; Ok(true) }, || Ok(window.clone())).unwrap();
    assert!(identity.begin_operation(&window, &fresh, Purpose::Read).is_ok());
}

#[test]
fn native_current_resolver_can_invalidate_without_deadlocking_or_publishing_yes() {
    let (identity, window) = fixture();
    let identity = Arc::new(identity);
    let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
    let worker_identity = Arc::clone(&identity);
    let worker_window = window.clone();
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = worker_identity.finish_approval(&worker_window, ticket, Duration::from_secs(120), |_| Ok(true), || {
            // This mirrors a production resolver discovering a lost browser
            // boundary and synchronously performing deny-only invalidation.
            worker_identity.revoke(&worker_window)?;
            Ok(worker_window.clone())
        });
        send.send(result.map(|_| ())).unwrap();
    });
    let result = receive.recv_timeout(Duration::from_secs(5))
        .expect("current-window invalidation deadlocked behind approval serialization");
    assert!(result.is_err());
    worker.join().unwrap();
    assert!(identity.current_lease(&window).unwrap().is_none());
    let fresh = unlock(&identity, &window);
    assert!(identity.begin_operation(&window, &fresh, Purpose::Read).is_ok());
}

#[test]
fn queued_approval_waiting_for_state_cannot_delay_native_revocation_publication() {
    let (identity, window) = fixture();
    let identity = Arc::new(identity);
    let _lease = unlock(&identity, &window);
    let held = identity.state.lock().unwrap();
    let expected = identity.native_cancellation.load(Ordering::Acquire);
    let queued_identity = Arc::clone(&identity);
    let queued_window = window.clone();
    let queued = std::thread::spawn(move || queued_identity.begin_approval(&queued_window, IdentityMode::LocalDeviceOnly, false));
    let revoke_identity = Arc::clone(&identity);
    let revoke_window = window.clone();
    let revoking = std::thread::spawn(move || revoke_identity.revoke(&revoke_window));
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut early = false;
    while Instant::now() < deadline {
        if identity.native_cancellation.load(Ordering::Acquire) != expected { early = true; break; }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Always release state before reporting a failure, so a bad implementation
    // does not leave test workers holding test resources indefinitely.
    drop(held);
    let _ = queued.join().unwrap();
    revoking.join().unwrap().unwrap();
    assert!(early, "queued approval prevented early deny-only native revocation");
    assert!(identity.current_lease(&window).unwrap().is_none());
    let fresh = unlock(&identity, &window);
    assert!(identity.begin_operation(&window, &fresh, Purpose::Read).is_ok());
}

#[test]
fn valid_project_transition_uses_post_transition_epoch_and_remains_locked() {
    let (identity, window) = fixture();
    let lease = unlock(&identity, &window);
    let before = identity.projects(&window, &lease).unwrap();
    let selected = RefCell::new(None);
    identity.change_project(&window, &lease, ProjectAction::Create, |description| {
        // The project flow deliberately advanced its old grant before this
        // prompt. That internal transition must not invalidate its own prompt.
        description.prompt_lifetime.check()?;
        assert!(!before.contains(&description.project));
        *selected.borrow_mut() = Some(description.project.clone());
        Ok(true)
    }, || Ok(window.clone())).unwrap();
    assert!(identity.current_lease(&window).unwrap().is_none());
    assert!(identity.begin_operation(&window, &lease, Purpose::Read).is_err());
    let fresh = unlock(&identity, &window);
    let projects = identity.projects(&window, &fresh).unwrap();
    assert_eq!(projects.len(), before.len() + 1);
    let selected = selected.into_inner().unwrap();
    assert!(projects.contains(&selected));
    assert_eq!(identity.scope().project.as_deref(), Some(selected.as_str()));
}

#[test]
fn superseded_project_yes_does_not_commit_or_cancel_replacement_approval() {
    let (identity, window) = fixture();
    let lease = unlock(&identity, &window);
    let before = identity.projects(&window, &lease).unwrap();
    let replacement = RefCell::new(None);
    let result = identity.change_project(&window, &lease, ProjectAction::Create, |description| {
        description.prompt_lifetime.check().unwrap();
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        assert!(description.prompt_lifetime.check().is_err());
        *replacement.borrow_mut() = Some(ticket);
        Ok(true)
    }, || Ok(window.clone()));
    assert!(result.is_err());
    let fresh = identity.finish_approval(&window, replacement.into_inner().unwrap(), Duration::from_secs(120),
        |description| { description.prompt_lifetime.check()?; Ok(true) }, || Ok(window.clone())).unwrap();
    assert_eq!(identity.projects(&window, &fresh).unwrap(), before);
}

#[cfg(feature = "encrypted-storage")]
fn encrypted_fixture() -> (LocalIdentity, NativeWindow, Lease) {
    let identity = LocalIdentity::open_isolated_candidate(&crate::tests::dir()).unwrap();
    let window = identity.attach_native_window(Caller {
        app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into(),
    }).unwrap();
    let lease = unlock(&identity, &window);
    let entry = Entry { id: "pending-snapshot-cancellation".into(), title: "Synthetic source".into(),
        content: "Synthetic snapshot cancellation preserves this record".into(), evidence: "explicit-user/test".into(),
        kind: "user-fact".into(), tags: vec![], keywords: vec![], confidence: 0.0, pinned: false, sensitive: false };
    identity.create(&window, &lease, &entry).unwrap();
    (identity, window, lease)
}

#[cfg(feature = "encrypted-storage")]
#[test]
fn snapshot_late_yes_after_revoke_cannot_create_receipt_and_next_snapshot_succeeds() {
    let (identity, window, lease) = encrypted_fixture();
    assert!(identity.snapshot_catalog(&window, &lease).unwrap().is_empty());
    let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create, |description| {
        description.prompt_lifetime.check().unwrap();
        identity.revoke(&window).unwrap();
        assert!(description.prompt_lifetime.check().is_err());
        Ok(true)
    }, || Ok(window.clone()));
    assert!(result.is_err());
    assert!(identity.storage_locked());
    let fresh = unlock(&identity, &window);
    assert!(identity.snapshot_catalog(&window, &fresh).unwrap().is_empty());
    let created = identity.execute_snapshot(&window, &fresh, SnapshotAction::Create,
        |description| { description.prompt_lifetime.check()?; Ok(true) }, || Ok(window.clone())).unwrap();
    let id = identity.complete_snapshot(&created).unwrap();
    let fresh = unlock(&identity, &window);
    let catalog = identity.snapshot_catalog(&window, &fresh).unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, id);
}

#[cfg(feature = "encrypted-storage")]
#[test]
fn snapshot_active_native_boundary_loss_denies_receipt_commit() {
    use std::sync::atomic::AtomicBool;
    let (identity, window, lease) = encrypted_fixture();
    let armed = Arc::new(AtomicBool::new(false));
    let observed = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&armed);
    let seen = Arc::clone(&observed);
    let publication_gate = Arc::clone(&window.commit_gate);
    // This additional test-only observation can only deny native authority.
    // It lets the prompt complete, then revokes boundary admission during the
    // real action's native grant/storage path, before any receipt is committed.
    *identity.host.auth.boundary_probe.lock().unwrap() = Some(Arc::new(move || {
        if gate.load(Ordering::Acquire) && publication_gate.try_write().is_ok() {
            // The native purpose grant's short publication gate has been
            // released. This is a check in actual interruptible snapshot I/O,
            // not an arbitrary count of authority-helper invocations.
            seen.store(true, Ordering::Release);
            return Err("synthetic native boundary lost during snapshot".into());
        }
        Ok(())
    }));
    let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create, |description| {
        description.prompt_lifetime.check()?;
        armed.store(true, Ordering::Release);
        Ok(true)
    }, || Ok(window.clone()));
    assert!(result.is_err());
    assert!(observed.load(Ordering::Acquire), "active snapshot I/O must recheck the native boundary");
    assert!(identity.storage_locked());
    *identity.host.auth.boundary_probe.lock().unwrap() = None;
    let fresh = unlock(&identity, &window);
    assert!(identity.snapshot_catalog(&window, &fresh).unwrap().is_empty());
}
