//! The operating system under the renderer: clocks, reads of this process's own memory, RenderDoc's
//! in-app API. One place per host (Linux under Wine, Windows), as umem's `os` (ROADMAP "Build on Windows").

use std::ffi::c_void;

/// The calling thread's CPU time, in nanoseconds.
pub fn thread_cpu_ns() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (z, z, z, z);
        unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
        let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) * 100;
        t(k) + t(u)
    }
}

/// The calling thread's voluntary and involuntary context switches and minor and major page faults
/// (getrusage). Windows keeps no such per-thread counts: there they are `None`.
pub fn thread_counters() -> Option<[i64; 4]> {
    #[cfg(unix)]
    {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut ru) };
        Some([ru.ru_nvcsw, ru.ru_nivcsw, ru.ru_minflt, ru.ru_majflt])
    }
    #[cfg(windows)]
    {
        None
    }
}

/// The title's `QueryPerformanceCounter`, in 100 ns ticks. Under Wine that is CLOCK_MONOTONIC_RAW counted in
/// 100 ns ticks; on Windows the counter itself, at its own frequency.
pub fn title_counter_100ns() -> u64 {
    #[cfg(unix)]
    {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut t) };
        t.tv_sec as u64 * 10_000_000 + t.tv_nsec as u64 / 100
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        let (mut c, mut f) = (0i64, 0i64);
        unsafe {
            QueryPerformanceFrequency(&mut f);
            QueryPerformanceCounter(&mut c);
        }
        (c as u128 * 10_000_000 / f.max(1) as u128) as u64
    }
}

/// The local wall clock: hours, minutes, seconds, milliseconds.
pub fn local_time() -> (u32, u32, u32, u32) {
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let t = now.as_secs() as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r writes only into `tm`.
        unsafe { libc::localtime_r(&t, &mut tm) };
        (tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32, now.subsec_millis())
    }
    #[cfg(windows)]
    {
        let mut st = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
        (u32::from(st.wHour), u32::from(st.wMinute), u32::from(st.wSecond), u32::from(st.wMilliseconds))
    }
}

/// Reads `out.len()` bytes at `addr` of this process without faulting; false when any of it is unreadable.
/// Linux: process_vm_readv (refuses umem's PFN mappings: VRAM, write-combined GTT). Windows:
/// ReadProcessMemory on the own process.
pub fn read_own(addr: u64, out: &mut [u8]) -> bool {
    #[cfg(unix)]
    {
        let local = libc::iovec { iov_base: out.as_mut_ptr().cast(), iov_len: out.len() };
        let remote = libc::iovec { iov_base: addr as *mut c_void, iov_len: out.len() };
        let n = unsafe { libc::process_vm_readv(libc::getpid(), &local, 1, &remote, 1, 0) };
        n == out.len() as isize
    }
    #[cfg(windows)]
    {
        read_own_windows(addr, out)
    }
}

#[cfg(windows)]
fn read_own_windows(addr: u64, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, out.as_mut_ptr().cast(), out.len(), &mut got) };
    ok != 0 && got == out.len()
}

/// A fault-safe reader of this process's memory for small reads that also works on umem's mappings
/// (`selfread::peek_small`). Linux: a pipe, whose write copies from our own address space with the kernel's
/// fault-safe copy (EFAULT, never a signal). Windows: ReadProcessMemory, which already is.
pub(crate) struct Peeker {
    #[cfg(unix)]
    r: i32,
    #[cfg(unix)]
    w: i32,
}

impl Peeker {
    pub(crate) fn new() -> Option<Peeker> {
        #[cfg(unix)]
        {
            let mut fds = [0i32; 2];
            // SAFETY: `fds` takes the two descriptors.
            (unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } == 0).then_some(Peeker { r: fds[0], w: fds[1] })
        }
        #[cfg(windows)]
        {
            Some(Peeker {})
        }
    }

    /// Reads `out.len()` bytes (at most 32 KiB) at `addr`; false when any of it is not mapped.
    pub(crate) fn peek(&self, addr: u64, out: &mut [u8]) -> bool {
        if addr == 0 || out.is_empty() || out.len() > 32768 {
            return false;
        }
        #[cfg(unix)]
        {
            let (r, w) = (self.r, self.w);
            let n = out.len();
            let mut done = 0;
            while done < n {
                // SAFETY: the kernel copies from our address space with its fault-safe copy (EFAULT, never a
                // signal); `out` has room for the bytes after `done`.
                let wrote = unsafe { libc::write(w, (addr as *const u8).add(done).cast(), n - done) };
                if wrote <= 0 {
                    // EFAULT: a byte in the range is not mapped. EAGAIN: the pipe held bytes from a
                    // failed read. Either way nothing may stay in the pipe.
                    self.drain();
                    return false;
                }
                let wrote = wrote as usize;
                let mut got = 0;
                while got < wrote {
                    // SAFETY: the pipe holds `wrote` bytes and `out` has room for them.
                    let rn = unsafe { libc::read(r, out[done + got..].as_mut_ptr().cast(), wrote - got) };
                    if rn <= 0 {
                        self.drain();
                        return false;
                    }
                    got += rn as usize;
                }
                done += wrote;
                // A short write is a full pipe (8 KiB here, `ulimit -p 8`) or an unmapped page after
                // `done`; the next write tells which (gi-chain run t1 was the unmapped case). Upstream 6dc6499.
            }
            true
        }
        #[cfg(windows)]
        {
            read_own_windows(addr, out)
        }
    }
}

#[cfg(unix)]
impl Peeker {
    /// Empties the pipe after a failed read, so the next peek starts from an empty one.
    fn drain(&self) {
        let mut junk = [0u8; 4096];
        loop {
            // SAFETY: `junk` is ours; the pipe is non-blocking.
            let n = unsafe { libc::read(self.r, junk.as_mut_ptr().cast(), junk.len()) };
            if n <= 0 {
                return;
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Peeker {
    fn drop(&mut self) {
        // SAFETY: the descriptors are this pipe's own.
        unsafe {
            libc::close(self.r);
            libc::close(self.w);
        }
    }
}

/// `RENDERDOC_GetAPI` of RenderDoc's library if it is already loaded into this process (its layer is
/// active), never loading it.
pub fn renderdoc_get_api() -> Option<*const c_void> {
    #[cfg(unix)]
    unsafe {
        let lib = libc::dlopen(c"librenderdoc.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if lib.is_null() {
            return None;
        }
        let get = libc::dlsym(lib, c"RENDERDOC_GetAPI".as_ptr());
        (!get.is_null()).then_some(get as *const c_void)
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        let lib = GetModuleHandleA(c"renderdoc.dll".as_ptr().cast());
        if lib.is_null() {
            return None;
        }
        GetProcAddress(lib, c"RENDERDOC_GetAPI".as_ptr().cast()).map(|f| f as *const c_void)
    }
}

/// `dlopen` of a shared library (Linux); `global`: RTLD_GLOBAL. Windows has none of the libraries this
/// opens (libxcb): null there.
pub(crate) unsafe fn dl_open(name: &std::ffi::CStr, global: bool) -> *mut c_void {
    #[cfg(unix)]
    unsafe {
        libc::dlopen(name.as_ptr(), libc::RTLD_NOW | if global { libc::RTLD_GLOBAL } else { 0 })
    }
    #[cfg(windows)]
    {
        let _ = (name, global);
        std::ptr::null_mut()
    }
}

/// `dlsym` in a library from [`dl_open`].
pub(crate) unsafe fn dl_sym(lib: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void {
    #[cfg(unix)]
    unsafe {
        libc::dlsym(lib, name)
    }
    #[cfg(windows)]
    {
        let _ = (lib, name);
        std::ptr::null_mut()
    }
}

/// The C runtime's `free`, for memory a C library returned.
pub(crate) unsafe fn c_free(p: *mut c_void) {
    unsafe extern "C" {
        fn free(p: *mut c_void);
    }
    unsafe { free(p) }
}

/// Where caches go: Linux `$XDG_CACHE_HOME`, else `~/.cache`; Windows `%LOCALAPPDATA%` (as victory.toml's
/// defaults).
pub fn cache_home() -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
    }
}

/// Where kept data goes: Linux `~/.local/share`; Windows `%LOCALAPPDATA%`.
pub fn data_home() -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
    }
}

/// Whether process `pid` is running.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE as u32;
        CloseHandle(h);
        alive
    }
}

/// This process's id.
pub fn process_id() -> u64 {
    u64::from(std::process::id())
}

/// The calling thread's id as the system names it (Linux tid; Windows thread id).
pub fn thread_id() -> u64 {
    #[cfg(unix)]
    {
        (unsafe { libc::gettid() }) as u64
    }
    #[cfg(windows)]
    {
        u64::from(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() })
    }
}
