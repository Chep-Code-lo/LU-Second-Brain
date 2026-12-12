use super::{WorkerIdentity, MODEL};
use super::super::path_authority::{DatabaseDisposition, DirectoryAuthority};
use crate::sql::R;
use std::io::ErrorKind;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub(super) fn turn_root(local: &Path) -> R<DirectoryAuthority> {
    #[cfg(not(test))]
    let path = local.join(super::super::ROOT_LEAF);
    #[cfg(test)]
    {
        let _ = local;
        let base = PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").ok_or("missing synthetic root")?);
        return Ok(DirectoryAuthority::open_existing(&base)?.open_or_create_private_directory("inference-test-root")?.0);
    }
    #[cfg(not(test))]
    {
        let root = DirectoryAuthority::open_existing(&path)?;
        root.verify_private()?;
        Ok(root)
    }
}

fn package_folder(local: &Path, id: &str) -> PathBuf {
    local.join("Packages").join(format!("lu.inference.{id}")).join("AC")
}

pub(super) fn begin(root: &DirectoryAuthority, local: &Path) -> R<WorkerIdentity> {
    root.verify_private()?;
    let journal = root.open_or_create_private_directory("inference-staging")?.0;
    recover(&journal, local)?;
    let mut worker = WorkerIdentity::create()?;
    let name = String::from_utf16(&worker.name[..worker.name.len()-1]).map_err(|_| "invalid worker name")?;
    let id = name.strip_prefix("LU.Inference.").ok_or("invalid worker namespace")?;
    let folder = DirectoryAuthority::open_existing(&worker.folder)?;
    if !super::super::same_path(&worker.folder, &package_folder(local, id)) {
        return Err("unexpected Windows model staging path".into());
    }
    // A complete name is published atomically before the first staged byte.
    // The handle's sharing mode distinguishes live turns across LU processes.
    let name = format!("{id}-{}", folder.binding()?);
    let receipt = journal.staging_receipt(&name, true)?.ok_or("staging receipt unavailable")?;
    receipt.file.sync_all().map_err(|_| "cannot synchronize staging receipt")?;
    worker.receipt = Some(receipt);
    Ok(worker)
}

pub(in crate::production_runtime) fn recover(journal: &DirectoryAuthority, local: &Path) -> R<()> {
    journal.verify_private()?;
    for item in std::fs::read_dir(journal.path()?).map_err(|_| "cannot enumerate staging receipts")? {
        let name = item.map_err(|_| "cannot read staging receipt name")?.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some((id, binding)) = name.split_once('-') else { continue };
        if id.len()!=32 || binding.len()!=64 || !id.bytes().chain(binding.bytes()).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            continue;
        }
        let Some(receipt) = journal.staging_receipt(name, false)? else { continue };
        let path = package_folder(local, id);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => { receipt.delete()?; continue; }
            Err(_) => return Err("cannot inspect recorded worker folder".into()),
            Ok(_) => (),
        }
        let folder = DirectoryAuthority::open_existing(&path)?;
        if folder.binding()? != binding { return Err("recorded worker folder identity changed".into()); }
        // Remove only the fixed, single-link model through its verified handle.
        match std::fs::symlink_metadata(path.join(MODEL)) {
            Ok(_) => folder.database_file(MODEL, DatabaseDisposition::Existing)?.delete()?,
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err("cannot inspect staged model".into()),
        }
        drop(folder);
        let package: Vec<u16> = format!("LU.Inference.{id}").encode_utf16().chain(Some(0)).collect();
        if unsafe { super::lu_drop_worker_identity(package.as_ptr()) } < 0 {
            return Err("Windows could not retire recorded worker identity".into());
        }
        receipt.delete()?;
    }
    Ok(())
}

pub(super) fn require_space(folder: &Path, bytes: u64) -> R<()> {
    extern "system" {
        fn GetDiskFreeSpaceExW(path: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0u64;
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
        return Err("staging capacity unavailable".into());
    }
    if available < bytes { return Err("insufficient space for private model staging".into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::{Child, Command}, time::{Duration, Instant}};

    struct Running(Child);
    impl Drop for Running {
        fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
    }

    #[test]
    fn staged_model_recovery_after_parent_exit() {
        const TEST: &str = "production_runtime::inference::staging::tests::staged_model_recovery_after_parent_exit";
        let local = &crate::runtime_isolation::known_folders().unwrap()["LocalAppData"];
        if let Some(seed) = std::env::var_os("LU_SYNTHETIC_STAGE_CUT") {
            let seed = PathBuf::from(seed);
            let root = DirectoryAuthority::open_existing(&seed.join("private")).unwrap();
            let worker = begin(&root, local).unwrap();
            let source = seed.join("source.bin");
            let content = fs::read(&source).unwrap();
            let ready = || {
                fs::write(seed.join("ready"), worker.folder.to_str().unwrap()).unwrap();
                std::thread::sleep(Duration::from_secs(45));
            };
            let view = super::super::model_view(&worker, &source, content.len() as u64, &crate::sha(&content), &|| {
                if seed.join("during-copy").exists() && fs::metadata(worker.folder.join(MODEL)).is_ok_and(|m| m.len()>0) { ready(); }
                Ok(())
            }).unwrap();
            ready();
            drop(view);
            return;
        }
        for interrupted_copy in [true, false] {
            let seed = crate::tests::dir();
            fs::create_dir_all(&seed).unwrap();
            let base = DirectoryAuthority::open_existing(&seed).unwrap();
            let root = base.create_private_directory("private").unwrap();
            let source = seed.join("source.bin");
            let bytes = vec![0x53; 2*1024*1024];
            fs::write(&source, &bytes).unwrap();
            if interrupted_copy { fs::write(seed.join("during-copy"), []).unwrap(); }
            let mut child = Running(Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"]).env("LU_SYNTHETIC_STAGE_CUT", &seed).spawn().unwrap());
            let until = Instant::now()+Duration::from_secs(20);
            let path = loop {
                if let Ok(v) = fs::read_to_string(seed.join("ready")) {
                    if !v.is_empty() { break PathBuf::from(v); }
                }
                assert!(Instant::now()<until && child.0.try_wait().unwrap().is_none(), "staging fixture did not initialize");
                std::thread::sleep(Duration::from_millis(50));
            };
            let journal = root.open_directory("inference-staging").unwrap();
            let size = fs::metadata(path.join(MODEL)).unwrap().len();
            if interrupted_copy { assert!(size>0 && size<bytes.len() as u64); } else { assert_eq!(size,bytes.len() as u64); }
            recover(&journal, local).unwrap();
            assert!(path.join(MODEL).exists());
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            assert!(path.join(MODEL).exists());
            assert!(require_space(&path, u64::MAX).is_err());
            recover(&journal, local).unwrap();
            assert!(!path.exists());
            assert_eq!(fs::read_dir(journal.path().unwrap()).unwrap().count(),0);
            assert_eq!(fs::read(&source).unwrap(), bytes);
            recover(&journal, local).unwrap();
        }
    }
}

#[cfg(test)]
#[test]
fn staging_cleanup_limits_and_identity_denial() {
    let local = &crate::runtime_isolation::known_folders().unwrap()["LocalAppData"];
    let seed = crate::tests::dir();
    std::fs::create_dir_all(&seed).unwrap();
    let base = DirectoryAuthority::open_existing(&seed).unwrap();
    let root = base.create_private_directory("private").unwrap();
    let source = seed.join("synthetic-source");
    let bytes = [0x77; 128];
    std::fs::write(&source, bytes).unwrap();
    let worker = begin(&root, local).unwrap();
    let path = worker.folder.join(MODEL);
    let journal = root.open_directory("inference-staging").unwrap();
    let name = std::fs::read_dir(journal.path().unwrap()).unwrap().next().unwrap().unwrap().file_name();
    let id = name.to_str().unwrap().split_once('-').unwrap().0;
    let false_name = format!("{id}-{}", "0".repeat(64));
    drop(journal.staging_receipt(&false_name, true).unwrap().unwrap());
    let hash = crate::sha(&bytes);
    let view = super::model_view(&worker, &source, bytes.len() as u64, &hash, &|| Ok(())).unwrap();
    assert!(recover(&journal, local).is_err());
    assert!(path.is_file());
    journal.staging_receipt(&false_name, false).unwrap().unwrap().delete().unwrap();
    drop(view);
    assert!(!path.exists());
    let stopped = super::model_view(&worker, &source, bytes.len() as u64, &hash, &|| {
        if path.exists() { Err("synthetic cancellation".into()) } else { Ok(()) }
    });
    assert!(stopped.is_err() && !path.exists());
    assert!(super::model_view(&worker, &source, u64::MAX, &hash, &|| Ok(())).is_err() && !path.exists());
    drop(worker);
    assert_eq!(std::fs::read_dir(journal.path().unwrap()).unwrap().count(), 0);
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
}
