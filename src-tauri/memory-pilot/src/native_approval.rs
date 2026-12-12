//! Native approval with a deny-only, generation-bound cancellation path.
//!
//! The caller supplies its existing native lifetime check. It cannot issue or
//! extend authority: a physical Yes remains tentative until the caller performs
//! its existing full post-prompt checks. Cancellation never clicks Yes or No.
use std::{
    cell::{Cell, RefCell}, ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::atomic::{AtomicU64, Ordering},
};

type R<T> = Result<T, String>;
type H = *mut c_void;
type DialogProc = unsafe extern "system" fn(H, u32, usize, isize) -> isize;
const IDYES: usize = 6;
const IDNO: usize = 7;
const IDCANCEL: usize = 2;
const TIMER: usize = 1;
const USERDATA: i32 = -21;
const WM_INITDIALOG: u32 = 0x110;
const WM_COMMAND: u32 = 0x111;
const WM_TIMER: u32 = 0x113;
const WM_CLOSE: u32 = 0x10;
const WM_NCDESTROY: u32 = 0x82;

#[link(name = "user32")]
extern "system" {
    fn DialogBoxIndirectParamW(instance: H, template: *const u32, owner: H,
        proc: Option<DialogProc>, parameter: isize) -> isize;
    fn EndDialog(dialog: H, result: isize) -> i32;
    fn IsWindow(window: H) -> i32;
    fn IsWindowVisible(window: H) -> i32;
    fn IsWindowEnabled(window: H) -> i32;
    fn GetWindowThreadProcessId(window: H, process: *mut u32) -> u32;
    fn SetPropW(window: H, name: *const u16, value: H) -> i32;
    fn GetPropW(window: H, name: *const u16) -> H;
    fn RemovePropW(window: H, name: *const u16) -> H;
    fn GetWindowLongPtrW(window: H, index: i32) -> isize;
    fn SetWindowLongPtrW(window: H, index: i32, value: isize) -> isize;
    fn GetDlgItem(window: H, id: i32) -> H;
    fn SetFocus(window: H) -> H;
    fn SetTimer(window: H, id: usize, milliseconds: u32, callback: H) -> usize;
    fn KillTimer(window: H, id: usize) -> i32;
    fn SendMessageW(window: H, message: u32, wparam: usize, lparam: isize) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetLastError() -> u32;
    fn SetLastError(error: u32);
    fn GetModuleHandleW(name: *const u16) -> H;
}

/// A private, unique property is removed by Windows when its owner is destroyed.
/// Thus a reused same-thread HWND does not silently become the original owner.
/// It is lifetime evidence only; the caller's native epoch is still mandatory.
struct Owner {
    hwnd: H, process: u32, thread: u32, name: Vec<u16>, marker: Box<u8>,
}
impl Owner {
    fn pin(hwnd: isize) -> R<Self> {
        let hwnd = hwnd as H;
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
        if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0
            || unsafe { IsWindowVisible(hwnd) } == 0 || thread == 0
            || process != unsafe { GetCurrentProcessId() } || unsafe { IsWindowEnabled(hwnd) } == 0 {
            return Err("native approval owner is unavailable".into());
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
            .map_err(|_| "native approval lifetime exhausted")?;
        let name: Vec<u16> = format!("LU.Phase8C.NativeApproval.{process}.{id}")
            .encode_utf16().chain(Some(0)).collect();
        let mut output = Self { hwnd, process, thread, name, marker: Box::new(0) };
        let marker = output.marker.as_mut() as *mut u8 as H;
        if unsafe { SetPropW(hwnd, output.name.as_ptr(), marker) } == 0 {
            return Err("native approval owner binding failed".into());
        }
        output.check()?;
        Ok(output)
    }
    fn check(&self) -> R<()> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(self.hwnd, &mut process) };
        if unsafe { IsWindow(self.hwnd) } == 0 || unsafe { IsWindowVisible(self.hwnd) } == 0
            || process != self.process || thread != self.thread
            || unsafe { GetPropW(self.hwnd, self.name.as_ptr()) } != self.marker.as_ref() as *const u8 as H {
            return Err("native approval owner lifetime changed".into());
        }
        Ok(())
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        // A replacement HWND cannot inherit or lose another invocation's pin.
        if unsafe { GetPropW(self.hwnd, self.name.as_ptr()) } == self.marker.as_ref() as *const u8 as H {
            unsafe { RemovePropW(self.hwnd, self.name.as_ptr()); }
        }
    }
}

struct State<'a> {
    owner: Owner, alive: &'a dyn Fn() -> R<()>, thread: u32,
    dialog: Cell<H>, timer: Cell<bool>, outcome: RefCell<Option<R<bool>>>,
    #[cfg(test)]
    created: Option<&'a dyn Fn(isize)>,
}
impl State<'_> {
    fn check(&self) -> R<()> {
        self.owner.check()?;
        catch_unwind(AssertUnwindSafe(|| (self.alive)()))
            .map_err(|_| "native approval lifetime check failed".to_owned())?
            .map_err(|_| "native approval context expired or revoked".to_owned())
    }
    fn finish(&self, result: R<bool>) {
        let dialog = self.dialog.get();
        if dialog.is_null() { return; }
        let empty = self.outcome.borrow().is_none();
        if empty { *self.outcome.borrow_mut() = Some(result); }
        // Do not hold the RefCell borrow while calling EndDialog: Win32 may
        // synchronously re-enter this DLGPROC with WM_NCDESTROY.
        let code = {
            let outcome = self.outcome.borrow();
            match outcome.as_ref() {
                Some(Ok(true)) => IDYES,
                Some(Ok(false)) => IDNO,
                _ => IDCANCEL,
            }
        };
        // EndDialog is called only by this dialog's own procedure/thread. It
        // ends a cancelled action with IDCANCEL, never a simulated No/Yes click.
        if unsafe { EndDialog(dialog, code as isize) } != 0 {
            if self.timer.replace(false) { unsafe { KillTimer(dialog, TIMER); } }
        } else {
            *self.outcome.borrow_mut() = Some(Err("native approval dialog cleanup failed".into()));
            // Keep a live timer for another deny-only cleanup attempt.
        }
    }
}

unsafe extern "system" fn procedure(hwnd: H, message: u32, wparam: usize, lparam: isize) -> isize {
    // State remains at a stable stack address until the modal call has returned.
    // Interior mutability avoids exclusive references across reentrant Win32 calls.
    let pointer = if message == WM_INITDIALOG { lparam } else { GetWindowLongPtrW(hwnd, USERDATA) };
    if pointer == 0 { return 0; }
    let state = &*(pointer as *const State<'_>);
    if GetCurrentThreadId() != state.thread { return 0; }
    if message != WM_INITDIALOG && state.dialog.get() != hwnd { return 0; }
    match catch_unwind(AssertUnwindSafe(|| handle(state, hwnd, message, wparam, lparam))) {
        Ok(value) => value,
        Err(_) => { state.finish(Err("native approval dialog callback failed".into())); 1 }
    }
}
unsafe fn handle(state: &State<'_>, hwnd: H, message: u32, wparam: usize, lparam: isize) -> isize {
    match message {
        WM_INITDIALOG => {
            if !state.dialog.replace(hwnd).is_null() {
                state.finish(Err("native approval dialog lifetime changed".into())); return 1;
            }
            SetLastError(0);
            if SetWindowLongPtrW(hwnd, USERDATA, state as *const State<'_> as isize) != 0 || GetLastError() != 0 {
                state.finish(Err("native approval dialog state unavailable".into())); return 1;
            }
            if let Err(error) = state.check() { state.finish(Err(error)); return 1; }
            if SetTimer(hwnd, TIMER, 100, std::ptr::null_mut()) == 0 {
                state.finish(Err("native approval cancellation timer unavailable".into())); return 1;
            }
            state.timer.set(true);
            SendMessageW(hwnd, 0x401 /* DM_SETDEFID */, IDNO, 0);
            let no = GetDlgItem(hwnd, IDNO as i32);
            if no.is_null() { state.finish(Err("native approval default denial unavailable".into())); return 1; }
            SetFocus(no);
            #[cfg(test)]
            if let Some(created) = state.created { created(hwnd as isize); }
            0 // Explicit default-No focus was set above.
        }
        WM_TIMER if wparam == TIMER => {
            let ended = state.outcome.borrow().is_some();
            if ended {
                state.finish(Err("native approval already ended".into()));
            } else if let Err(error) = state.check() { state.finish(Err(error)); }
            1
        }
        WM_COMMAND => {
            let id = wparam & 0xffff;
            if id == IDCANCEL { state.finish(Err("native approval cancelled".into())); return 1; }
            if (id == IDYES || id == IDNO) && wparam >> 16 == 0 {
                let button = GetDlgItem(hwnd, id as i32);
                if lparam as H != button || button.is_null() || IsWindowEnabled(button) == 0 {
                    state.finish(Err("native approval decision source invalid".into())); return 1;
                }
                if let Err(error) = state.check() { state.finish(Err(error)); }
                else { state.finish(Ok(id == IDYES)); }
                return 1;
            }
            0
        }
        WM_CLOSE => { state.finish(Err("native approval cancelled".into())); 1 }
        WM_NCDESTROY => {
            if state.timer.replace(false) { KillTimer(hwnd, TIMER); }
            let empty = state.outcome.borrow().is_none();
            if empty {
                *state.outcome.borrow_mut() = Some(Err("native approval closed before a decision".into()));
            }
            SetWindowLongPtrW(hwnd, USERDATA, 0);
            state.dialog.set(std::ptr::null_mut());
            0
        }
        _ => 0,
    }
}

fn template(title: &str, text: &str) -> R<Vec<u32>> {
    if title.is_empty() || title.contains('\0') || title.encode_utf16().count() > 240
        || text.is_empty() || text.contains('\0') || text.encode_utf16().count() > 16_384 {
        return Err("bounded native approval description required".into());
    }
    fn word(out: &mut Vec<u16>, value: u32) { out.push(value as u16); out.push((value >> 16) as u16); }
    fn string(out: &mut Vec<u16>, text: &str) { out.extend(text.encode_utf16()); out.push(0); }
    fn item(out: &mut Vec<u16>, style: u32, rect: [u16; 4], id: u16, class: u16, title: &str) {
        if out.len() % 2 != 0 { out.push(0); }
        word(out, style); word(out, 0); out.extend(rect); out.push(id);
        out.extend([0xffff, class]); string(out, title); out.push(0);
    }
    let mut words = Vec::new();
    // Standard dialog template, modal frame/caption/system close, Segoe UI9.
    word(&mut words, 0x8000_0000 | 0x00c0_0000 | 0x0008_0000 | 0x80 | 0x40 | 0x800);
    word(&mut words, 0); words.extend([3, 0, 0, 420, 240, 0, 0]);
    string(&mut words, title); words.push(9); string(&mut words, "Segoe UI");
    // A read-only multiline native edit retains the entire purpose text even
    // at large DPI. It scrolls rather than silently clipping long descriptions.
    item(&mut words, 0x4000_0000 | 0x1000_0000 | 0x0020_0000 | 0x4 | 0x40 | 0x800,
        [10, 10, 400, 190], 100, 0x81, text);
    item(&mut words, 0x4000_0000 | 0x1000_0000 | 0x0001_0000,
        [252, 214, 72, 16], IDYES as u16, 0x80, "Yes");
    item(&mut words, 0x4000_0000 | 0x1000_0000 | 0x0001_0000 | 1,
        [334, 214, 72, 16], IDNO as u16, 0x80, "No");
    if words.len() % 2 != 0 { words.push(0); }
    // Vec<u32> guarantees the DWORD alignment required by DLGTEMPLATE/items.
    Ok(words.chunks_exact(2).map(|w| u32::from(w[0]) | u32::from(w[1]) << 16).collect())
}

pub fn approve(owner: isize, title: &str, text: &str, alive: impl Fn() -> R<()>) -> R<bool> {
    approve_impl(owner, title, text, &alive, #[cfg(test)] None)
}
/// Test-only observer for the real Windows dialog. It never sends input and
/// cannot grant authority; tests only observe creation and trigger cancellation.
#[cfg(test)]
pub(crate) fn approve_with_test_observer(owner: isize, title: &str, text: &str,
    alive: impl Fn() -> R<()>, created: impl Fn(isize)) -> R<bool> {
    approve_impl(owner, title, text, &alive, Some(&created))
}
fn approve_impl<'a>(owner: isize, title: &str, text: &str, alive: &'a dyn Fn() -> R<()>,
    #[cfg(test)] created: Option<&'a dyn Fn(isize)>) -> R<bool> {
    let template = template(title, text)?;
    let state = State { owner: Owner::pin(owner)?, alive, thread: unsafe { GetCurrentThreadId() },
        dialog: Cell::new(std::ptr::null_mut()), timer: Cell::new(false), outcome: RefCell::new(None),
        #[cfg(test)] created };
    state.check()?;
    let code = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), template.as_ptr(),
        state.owner.hwnd, Some(procedure), &state as *const State<'_> as isize) };
    let outcome = state.outcome.into_inner();
    match outcome {
        Some(Ok(true)) if code == IDYES as isize => {
            // Recheck after modal teardown as well as before tentative Yes.
            state.owner.check()?;
            catch_unwind(AssertUnwindSafe(alive)).map_err(|_| "native approval lifetime check failed".to_owned())?
                .map_err(|_| "native approval context expired or revoked".to_owned())?;
            Ok(true)
        }
        Some(Ok(false)) if code == IDNO as isize => Ok(false),
        Some(Err(error)) => Err(error),
        _ => Err("native approval dialog did not complete".into()),
    }
}

#[cfg(test)]
mod tests;
