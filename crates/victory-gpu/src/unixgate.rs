//! Calls into the Wine unix library (vkback-unix: umem and vkback live) and the end of the process.
//!
//! A thread that is inside a unix call when the process ends is ended by Wine with a forced unwind
//! (`pthread_exit`). That unwind runs into the library's `extern "C"` entry, which cannot unwind, and
//! Rust aborts the process: "panic in a function that cannot unwind" (port2 vk35 at the window's
//! close, vk38 and perf5 b-85a6021f after a title crash; correct/c1 with `RUST_BACKTRACE=1`:
//! `panic_cannot_unwind` <- `vkback_unix::live_done` <- `__wine_unix_call_dispatcher`). Making the
//! entries `extern "C-unwind"` is no fix: a forced unwind through frames with destructors or
//! `catch_unwind` (both are in the entries) is undefined behaviour.
//!
//! So every call goes through [`dispatch`], and every way the process ends calls [`close`] first:
//! from then on calls are refused at once, and `close` waits for the calls under way to come back
//! (the longest wait inside is the fence watcher's, 50 ms). No thread is in the library when the
//! threads end. Exits that call [`close`]: the title's `TerminateProcess` of itself and its
//! unhandled-exception filter (victory-hle kernel.rs), the end after a suspend (lifecycle.rs),
//! a removed device (d3d12x.rs), and the CRT's `exit` before the other threads end (the loader's
//! `detach_all`, through `victory_loader::before_threads_end`). The loader's `end_process` after its
//! 5 s detach deadline calls the same gate through `close_no_alloc` (no heap or lock); only a crash
//! of our own code is not covered.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

/// The status a refused call returns (`STATUS_PROCESS_IS_TERMINATING`).
pub const ENDING: i32 = 0xC000_010A_u32 as i32;

/// How long [`close`] waits for the calls under way.
const DRAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// Calls under way, and whether the gate is closed.
static INSIDE: AtomicU32 = AtomicU32::new(0);
static CLOSED: AtomicBool = AtomicBool::new(false);

/// The library's dispatcher, in ntdll's `__wine_unix_call_dispatcher` form.
pub type Dispatcher = unsafe extern "system" fn(u64, u32, *mut c_void) -> i32;

/// The renderer library (vkback-unix: umem and vkback live), loaded ([`load`]): its dispatcher and
/// its entry table.
#[derive(Clone, Copy)]
pub struct Library {
    pub dispatch: Dispatcher,
    pub funcs: u64,
}

/// Whether we run under Wine (its ntdll exports `wine_get_version`). Decided once, at the first call.
pub fn under_wine() -> bool {
    static WINE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // SAFETY: plain lookups in ntdll, always loaded.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
        }
    });
    *WINE
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQueryVirtualMemory(process: *mut c_void, at: *const c_void, class: u32, out: *mut c_void, len: usize, returned: *mut usize) -> i32;
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    max: u16,
    buffer: *const u16,
}

/// Loads the renderer library, once per caller (the HLE's umem and victory-gpu's live renderer load the
/// same one; the system hands out the same module both times). `VICTORY_UMEM_SO` names it:
/// - under Wine, the Linux path of `libvkback_unix.so` (default `default_so`), loaded as a unix library
///   through `NtQueryVirtualMemory(MemoryWineLoadUnixLibByName)` and called through ntdll's
///   `__wine_unix_call_dispatcher`;
/// - on Windows, the path of `vkback_unix.dll` (default: beside victory.exe), loaded with `LoadLibraryW`;
///   its exported `__wine_unix_call_funcs` table is called directly ([`native_dispatch`]). Same entries,
///   same codes (greenfield/wine/codes.rs).
pub fn load(default_so: &str) -> Result<Library, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryW};
    let named = std::env::var("VICTORY_UMEM_SO").ok().filter(|s| !s.is_empty());
    if under_wine() {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let so = named.unwrap_or_else(|| default_so.to_owned());
        // "/a/b.so" -> "\??\Z:\a\b.so"
        let name: Vec<u16> = format!("\\??\\Z:{}", so.replace('/', "\\")).encode_utf16().collect();
        let us = UnicodeString { length: (name.len() * 2) as u16, max: (name.len() * 2) as u16, buffer: name.as_ptr() };
        // SAFETY: lookups in ntdll; the query fills 16 bytes.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            let var = GetProcAddress(ntdll, c"__wine_unix_call_dispatcher".as_ptr().cast()).ok_or("ntdll has no __wine_unix_call_dispatcher")?;
            let dispatch: u64 = *(var as *const u64);
            let mut res = [0u64; 2];
            let st = NtQueryVirtualMemory(GetCurrentProcess() as *mut c_void, (&raw const us).cast(), 1002, res.as_mut_ptr().cast(), 16, std::ptr::null_mut());
            if st != 0 {
                return Err(format!("the unix library {so} did not load (status {st:#x})"));
            }
            Ok(Library { dispatch: std::mem::transmute::<u64, Dispatcher>(dispatch), funcs: res[1] })
        }
    } else {
        let dll = match named {
            Some(p) => std::path::PathBuf::from(p),
            None => std::env::current_exe().map_err(|e| format!("victory.exe's folder: {e}"))?.with_file_name("vkback_unix.dll"),
        };
        let wide: Vec<u16> = dll.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a library of ours; its table is a static array of entries.
        unsafe {
            let m = LoadLibraryW(wide.as_ptr());
            if m.is_null() {
                return Err(format!("{} did not load: {}", dll.display(), std::io::Error::last_os_error()));
            }
            let funcs = GetProcAddress(m, c"__wine_unix_call_funcs".as_ptr().cast()).ok_or_else(|| format!("{} has no __wine_unix_call_funcs", dll.display()))?;
            Ok(Library { dispatch: native_dispatch, funcs: funcs as usize as u64 })
        }
    }
}

/// On Windows: calls entry `op` of the table at `funcs` (what Wine's dispatcher does across the PE/unix
/// boundary). An op past the table is refused (`STATUS_INVALID_PARAMETER`), never called.
unsafe extern "system" fn native_dispatch(funcs: u64, op: u32, args: *mut c_void) -> i32 {
    type Entry = extern "C" fn(*mut c_void) -> i32;
    if op as usize >= crate::vklive::codes::LIVE_OP_COUNT {
        return 0xC000_000D_u32 as i32;
    }
    // SAFETY: `funcs` is the library's table of LIVE_OP_COUNT entries ([`load`]).
    let f = unsafe { *(funcs as *const Entry).add(op as usize) };
    f(args)
}

/// Calls entry `op` of the unix library `funcs` through ntdll's dispatcher `f`, unless the process
/// is ending ([`ENDING`]).
///
/// # Safety
/// As the dispatcher: `funcs` is the library's handle and `args` what entry `op` takes.
pub unsafe fn dispatch(f: Dispatcher, funcs: u64, op: u32, args: *mut c_void) -> i32 {
    // Counted before the look at the gate: a `close` that sees no call under way after closing
    // is never followed by a call that got in.
    INSIDE.fetch_add(1, SeqCst);
    if CLOSED.load(SeqCst) {
        INSIDE.fetch_sub(1, SeqCst);
        return ENDING;
    }
    // SAFETY: forwarded from the caller.
    let r = unsafe { f(funcs, op, args) };
    INSIDE.fetch_sub(1, SeqCst);
    r
}

/// The process is ending: refuses further calls and waits (2 s at most) for those under way.
/// Later calls do nothing.
pub fn close() {
    if CLOSED.swap(true, SeqCst) {
        return;
    }
    let started = std::time::Instant::now();
    drain(started);
    match INSIDE.load(SeqCst) {
        0 => tracing::info!(ms = started.elapsed().as_millis() as u64, "process ending: no thread is in the unix library"),
        n => tracing::warn!(threads = n, "process ending: threads still in the unix library after 2 s; the process may abort on the way out"),
    }
}

/// The loader's last-resort `end_process` (detach deadline): the same close, without logging. It
/// must not take the heap or a lock — a thread that ended can hold them — so this version only
/// touches the static atomics and the clock/sleep syscalls.
pub fn close_no_alloc() {
    CLOSED.store(true, SeqCst);
    drain(std::time::Instant::now());
}

/// Waits until no call is under way, `DRAIN` at most from `started`: atomics, the clock and sleeps only (no heap or
/// lock), so `close_no_alloc` may use it too.
fn drain(started: std::time::Instant) {
    while INSIDE.load(SeqCst) != 0 && started.elapsed() < DRAIN {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Whether [`close`] was called.
pub fn closed() -> bool {
    CLOSED.load(SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn fake(_: u64, op: u32, _: *mut c_void) -> i32 {
        op as i32
    }

    /// The bridge end to end on Windows: `vkback_unix.dll` loads, and OP_HELLO through the native
    /// dispatcher answers with this process's and this thread's ids; an op past the table is refused.
    /// Needs `VICTORY_UMEM_SO` = the DLL's path (skips without it, and under Wine).
    #[test]
    fn the_native_bridge_calls_the_library() {
        if std::env::var_os("VICTORY_UMEM_SO").is_none() || under_wine() {
            return;
        }
        use crate::vklive::codes::{Call, LIVE_OP_COUNT, OP_HELLO};
        let lib = load("").unwrap();
        let mut c = Call::default();
        // SAFETY: OP_HELLO takes a Call.
        let st = unsafe { (lib.dispatch)(lib.funcs, OP_HELLO, (&raw mut c).cast()) };
        assert_eq!((st, c.ret), (0, 0));
        assert_eq!(c.o[0], u64::from(std::process::id()));
        // SAFETY: plain call.
        assert_eq!(c.o[1], u64::from(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }));
        // SAFETY: refused before any entry is called.
        let past = unsafe { (lib.dispatch)(lib.funcs, LIVE_OP_COUNT as u32, (&raw mut c).cast()) };
        assert_eq!(past, 0xC000_000D_u32 as i32);
    }

    #[test]
    fn calls_pass_until_closed() {
        // SAFETY: the fake takes nothing.
        assert_eq!(unsafe { dispatch(fake, 0, 7, std::ptr::null_mut()) }, 7);
        close();
        assert!(closed());
        // SAFETY: as above.
        assert_eq!(unsafe { dispatch(fake, 0, 7, std::ptr::null_mut()) }, ENDING);
        assert_eq!(INSIDE.load(SeqCst), 0);
    }
}
