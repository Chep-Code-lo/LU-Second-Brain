//! Bounded duplex I/O for the owned parser child; this is not an OS sandbox.
use crate::sql::R;
use std::{
    io::{Read, Write},
    os::windows::io::AsRawHandle,
    process::Child,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 4096;

// On every exit, terminate/reap only the process created by the parser caller.
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct PipeWorker<T> {
    handle: Option<JoinHandle<R<T>>>,
    stop: Arc<AtomicBool>,
}
impl<T: Send + 'static> PipeWorker<T> {
    fn spawn(name: &str, work: impl FnOnce(Arc<AtomicBool>) -> R<T> + Send + 'static) -> R<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = thread::Builder::new().name(name.into()).spawn(move || work(flag))
            .map_err(|_| "parser I/O worker unavailable".to_owned())?;
        Ok(Self { handle: Some(handle), stop })
    }

    fn completed(&mut self) -> Option<R<T>> {
        if !self.handle.as_ref()?.is_finished() { return None; }
        Some(self.handle.take().unwrap().join().unwrap_or_else(|_| Err("parser I/O worker failed".into())))
    }
}
impl<T> Drop for PipeWorker<T> {
    fn drop(&mut self) {
        let Some(handle) = self.handle.take() else { return; };
        self.stop.store(true, Ordering::Release);
        #[link(name = "kernel32")]
        extern "system" { fn CancelSynchronousIo(thread: *mut std::ffi::c_void) -> i32; }
        // Repeated cancellation also covers a worker entering a pipe call while
        // shutdown begins. The owned child is dropped before these workers.
        while !handle.is_finished() {
            unsafe { CancelSynchronousIo(handle.as_raw_handle()); }
            thread::sleep(Duration::from_millis(1));
        }
        let _ = handle.join();
    }
}

pub(super) fn exchange(child: Child, raw: &[u8], deadline: Instant, check: &impl Fn() -> R<()>) -> R<Vec<u8>> {
    // Declaration order matters: error unwinding closes the child before joining
    // either worker, including a failure to create the second worker.
    let mut input_worker: PipeWorker<()>;
    let mut output_worker: PipeWorker<Vec<u8>>;
    let mut child = OwnedChild(child);
    check()?;
    if Instant::now() >= deadline { return Err("parser deadline".into()); }
    let mut input = child.0.stdin.take().ok_or("parser stdin")?;
    let mut output = child.0.stdout.take().ok_or("parser output")?;
    let bytes = raw.to_vec();
    input_worker = PipeWorker::spawn("parser-input", move |stop| {
        for chunk in bytes.chunks(4096) {
            if stop.load(Ordering::Acquire) { return Err("parser I/O cancelled".into()); }
            input.write_all(chunk).map_err(|_| "parser input failed".to_owned())?;
        }
        Ok(())
    })?;
    output_worker = PipeWorker::spawn("parser-output", move |stop| {
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            if stop.load(Ordering::Acquire) { return Err("parser I/O cancelled".into()); }
            let n = output.read(&mut chunk).map_err(|_| "parser output failed".to_owned())?;
            if n == 0 { return Ok(bytes); }
            if bytes.len() + n > MAX_OUTPUT { return Err("parser output limit".into()); }
            bytes.extend_from_slice(&chunk[..n]);
        }
    })?;
    let mut input_done = false;
    let mut output = None;
    let mut status = None;
    loop {
        check()?;
        if Instant::now() >= deadline { return Err("parser deadline".into()); }
        if !input_done {
            if let Some(done) = input_worker.completed() { done?; input_done = true; }
        }
        if output.is_none() {
            if let Some(done) = output_worker.completed() { output = Some(done?); }
        }
        if status.is_none() {
            status = child.0.try_wait().map_err(|_| "parser status".to_owned())?;
        }
        if let Some(status) = status {
            if !status.success() { return Err("parser rejected input".into()); }
            if input_done && output.is_some() {
                check()?;
                return Ok(output.unwrap());
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    // Child branches exercise real Windows pipes without invoking a document
    // parser, shell, model, or remote transport.
    #[test]
    fn bounded_duplex_io_deadline_cancellation_and_exit() {
        if let Ok(case) = std::env::var("LU_PARSER_PIPE_TEST") {
            match case.as_str() {
                "echo" => {
                    let mut bytes = Vec::new();
                    std::io::stdin().read_to_end(&mut bytes).unwrap();
                    assert_eq!(bytes, vec![b'x'; 128 * 1024]);
                    print!("PARSER_DUPLEX_OK");
                }
                "blocked-input" | "cancelled" => thread::sleep(Duration::from_secs(15)),
                "flood" => { let _ = std::io::stdout().write_all(&vec![b'x'; MAX_OUTPUT * 32]); }
                "reject" => std::process::exit(7),
                _ => panic!("unknown parser pipe fixture"),
            }
            return;
        }
        let run = |case: &str, bytes: &[u8], timeout: Duration, check: &dyn Fn() -> R<()>| {
            let deadline = Instant::now() + timeout;
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "library::parse::parser_io::tests::bounded_duplex_io_deadline_cancellation_and_exit", "--nocapture"])
                .env("LU_PARSER_PIPE_TEST", case)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
                .spawn().unwrap();
            exchange(child, bytes, deadline, &|| check())
        };
        let bytes = vec![b'x'; 128 * 1024];
        let out = run("echo", &bytes, Duration::from_secs(5), &|| Ok(())).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("PARSER_DUPLEX_OK"));
        let start = Instant::now();
        assert_eq!(run("blocked-input", &bytes, Duration::from_millis(200), &|| Ok(())).unwrap_err(), "parser deadline");
        assert!(start.elapsed() < Duration::from_secs(3), "blocked stdin escaped deadline cleanup");
        assert_eq!(run("flood", &[], Duration::from_secs(5), &|| Ok(())).unwrap_err(), "parser output limit");
        let start = Instant::now();
        assert_eq!(run("cancelled", &bytes, Duration::from_secs(5), &|| {
            if start.elapsed() > Duration::from_millis(100) { Err("grant revoked".into()) } else { Ok(()) }
        }).unwrap_err(), "grant revoked");
        assert!(start.elapsed() < Duration::from_secs(3), "cancellation escaped pipe cleanup");
        assert_eq!(run("reject", &[], Duration::from_secs(5), &|| Ok(())).unwrap_err(), "parser rejected input");
    }
}
