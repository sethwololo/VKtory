//! The one owner of the CPU protection of title data pages (docs/TASKS.md 6a, "VRAM replicas"; grillings of
//! 2026-12-01).
//!
//! Three parties change the protection of title memory: the guards of the texture write watch (`watch.rs`,
//! `watch/live.rs`: read-only blocks, write access back on a fault), the title itself (`VirtualProtect`, victory-hle
//! `hostmem.rs`) and the runtime when it shows a view (victory-hle `xmem.rs`). A VRAM replica adds a fourth wish: a
//! page whose GPU copy lives in VRAM must not be touched by the CPU at all (`PAGE_NOACCESS`), or the CPU reads and
//! writes a stale master. With each party calling `VirtualProtect` itself, any of them would undo that silently (a
//! guard's re-arm makes the page read-only again, a write fault's open makes it writable).
//!
//! So every protection change of title data goes through [`protect`]. For a 64 KiB block without a replica it is the
//! same `VirtualProtect` call as before, with the same answer. For a block with a replica the CPU's access stays
//! `PAGE_NOACCESS`: what was asked is kept as the block's *shadow* (and is what the caller is told was there next
//! time), and comes into force when the replica goes ([`replica_off`]). The parties keep combining their wishes as
//! they did before this module; the replica is the layer on top.
//!
//! Granularity: 64 KiB, umem's view grid on Windows (one `VirtualProtect` covers one view; the callers already split
//! at the grid, victory-hle `hostmem.rs`) and the guards' block.
use std::collections::BTreeMap;
use std::sync::Mutex;

use windows_sys::Win32::System::Memory::{PAGE_NOACCESS, PAGE_NOCACHE, PAGE_PROTECTION_FLAGS, PAGE_WRITECOMBINE, VirtualProtect};

/// A replica block's unit (umem's view grid, the guards' block, the console's page).
pub const BLOCK: usize = 64 << 10;

/// The kernel's page: the title protects at this granularity inside a block (run 20261201-122452: a block whose first
/// 4 KiB page was without access and the rest writable; a shadow per block made all of it without access on return).
const PAGE: usize = 4096;
/// A block's shadow: the protection the other parties last asked for, per 4 KiB page, in force once the replica goes.
type Shadow = [PAGE_PROTECTION_FLAGS; BLOCK / PAGE];

/// Blocks (address / [`BLOCK`]) with a replica, and their shadow.
static REPLICAS: Mutex<BTreeMap<usize, Shadow>> = Mutex::new(BTreeMap::new());
/// Whether [`REPLICAS`] has ever held a block: until then [`protect`] takes no lock.
static ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn replicas() -> std::sync::MutexGuard<'static, BTreeMap<usize, Shadow>> {
    REPLICAS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `VirtualProtect(at, len, prot, old)` for title data. Blocks with a replica keep `PAGE_NOACCESS`: `prot` becomes
/// their shadow, and `old` is their shadow before (for the first page, as `VirtualProtect` answers). Returns what `VirtualProtect` returns (nonzero: done).
pub fn protect(at: usize, len: usize, prot: PAGE_PROTECTION_FLAGS, old: &mut PAGE_PROTECTION_FLAGS) -> i32 {
    // Every call under the lock, the plain ones too: a replica made between a look and the call would be overwritten
    // (review of 6e423ce). Uncontended it costs a lock per call; the guards make some 4,000 calls a second at most.
    let mut r = replicas();
    let (first, end) = (at / BLOCK, (at + len).div_ceil(BLOCK));
    if len == 0 || r.range(first..end).next().is_none() {
        // SAFETY: the caller's range of title memory; protection only.
        return unsafe { VirtualProtect(at as *const _, len, prot, old) };
    }
    // Block by block: the replica blocks' shadow, the others' protection.
    let mut a = at;
    let mut answered = false;
    while a < at + len {
        let next = ((a / BLOCK + 1) * BLOCK).min(at + len);
        let mut was = 0;
        match r.get_mut(&(a / BLOCK)) {
            Some(shadow) => {
                was = shadow[a % BLOCK / PAGE];
                for p in &mut shadow[a % BLOCK / PAGE..(next - 1) % BLOCK / PAGE + 1] {
                    *p = prot;
                }
            }
            None => {
                // SAFETY: as above.
                if unsafe { VirtualProtect(a as *const _, next - a, prot, &mut was) } == 0 {
                    return 0;
                }
            }
        }
        if !answered {
            *old = was;
            answered = true;
        }
        a = next;
    }
    1
}

/// Block `block` gets a replica: its CPU access goes (`PAGE_NOACCESS`), what was there becomes its shadow. False if
/// the protection could not be changed (then nothing changed).
pub fn replica_on(block: usize) -> bool {
    // The handler first: a touch right after the protection below must find it.
    install();
    let mut r = replicas();
    if r.contains_key(&block) {
        return true;
    }
    let Some(shadow) = protections(block * BLOCK) else { return false };
    let mut was = 0;
    // SAFETY: a block of title memory umem maps; protection only.
    if unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, PAGE_NOACCESS, &mut was) } == 0 {
        return false;
    }
    r.insert(block, shadow);
    EVER.lock().unwrap_or_else(|e| e.into_inner()).insert(block);
    ANY.store(true, std::sync::atomic::Ordering::Release);
    true
}

/// Block `block`'s replica went (its bytes are in the master again): the shadow comes into force.
pub fn replica_off(block: usize) -> bool {
    let mut r = replicas();
    let Some(shadow) = r.remove(&block) else { return true };
    // Runs of 4 KiB pages with the same shadow, one call each.
    let mut i = 0;
    let mut done = true;
    while i < shadow.len() {
        let j = (i..shadow.len()).find(|&j| shadow[j] != shadow[i]).unwrap_or(shadow.len());
        let mut was = 0;
        // The caching type (`PAGE_WRITECOMBINE`, `PAGE_NOCACHE`) is the view's, which `VirtualQuery` reports and
        // `VirtualProtect` refuses on a mapped view (error 87, run 20261201-122743: a write-combined block kept no access).
        let prot = shadow[i] & !(PAGE_NOCACHE | PAGE_WRITECOMBINE);
        // SAFETY: as in `replica_on`.
        if unsafe { VirtualProtect((block * BLOCK + i * PAGE) as *const _, (j - i) * PAGE, prot, &mut was) } == 0 {
            // The pages keep no access with nothing to bring it back: a CPU touch there is fatal (rule 9).
            tracing::error!(at = format_args!("{:#x}", block * BLOCK + i * PAGE), shadow = format_args!("{:#x}", shadow[i]), error = %std::io::Error::last_os_error(), "rule32: pageprot: a replica block's protection did not come back");
            done = false;
        }
        i = j;
    }
    done
}

/// The protection of each 4 KiB page of the block at `at` (None: part of it is not committed).
fn protections(at: usize) -> Option<Shadow> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut out = [0; BLOCK / PAGE];
    let mut a = at;
    while a < at + BLOCK {
        // SAFETY: plain data filled in by the query.
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        if unsafe { VirtualQuery(a as *const _, &mut m, size_of_val(&m)) } == 0 || m.State != MEM_COMMIT {
            return None;
        }
        let end = (m.BaseAddress as usize + m.RegionSize).min(at + BLOCK);
        for p in &mut out[(a - at) / PAGE..(end - at) / PAGE] {
            *p = m.Protect;
        }
        a = end;
    }
    Some(out)
}

/// Whether `at` lies in a block with a replica.
pub fn has_replica(at: usize) -> bool {
    ANY.load(std::sync::atomic::Ordering::Acquire) && replicas().contains_key(&(at / BLOCK))
}

/// Whether a replica has ever been made (the HLE asks umem about new views only then).
pub fn any() -> bool {
    ANY.load(std::sync::atomic::Ordering::Acquire)
}

/// The view at `[at, at + len)` goes away (the runtime unmaps it): its blocks' replica layer goes with it, without a
/// protection change (what is mapped there next is other memory).
fn forget(at: usize, len: usize) {
    if !any() || len == 0 {
        return;
    }
    let mut r = replicas();
    let gone: Vec<usize> = r.range(at / BLOCK..(at + len).div_ceil(BLOCK)).map(|(&b, _)| b).collect();
    for b in gone {
        r.remove(&b);
        FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner()).insert(b);
    }
}

/// Blocks whose replica layer went with their view (`forget`): a fault there names it (diagnostics).
static FORGOTTEN: Mutex<std::collections::BTreeSet<usize>> = Mutex::new(std::collections::BTreeSet::new());
/// Blocks that ever had the replica layer (diagnostics: a fault on a block without access names whether it had one).
static EVER: Mutex<std::collections::BTreeSet<usize>> = Mutex::new(std::collections::BTreeSet::new());

/// The title's memory with console protection `PAGE_GRAPHICS_COHERENT` (0x20000, winnt.h): start -> end. The title
/// and the GPU exchange data there while both run, so no page with a view there gets a replica (TASKS 6a).
static COHERENT: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// victory-hle (xmem): the title asked for `[at, at + len)` with console protection `protect`.
pub fn title_protection(at: usize, len: usize, protect: u32) {
    const PAGE_GRAPHICS_COHERENT: u32 = 0x20000;
    if protect & PAGE_GRAPHICS_COHERENT != 0 && len != 0 {
        COHERENT.lock().unwrap_or_else(|e| e.into_inner()).insert(at, at + len);
    }
}

/// Whether `at` lies in memory the title asked to be coherent.
pub fn coherent(at: usize) -> bool {
    COHERENT.lock().unwrap_or_else(|e| e.into_inner()).range(..=at).next_back().is_some_and(|(_, &e)| at < e)
}

/// Brings a page back from its replica (vklive.rs: umem's `OP_REPLICA_RETURN`): the CPU views of its backing page.
type Returner = Box<dyn Fn(usize) -> Option<Vec<usize>> + Send + Sync>;
static RETURNER: std::sync::OnceLock<Returner> = std::sync::OnceLock::new();

/// vklive.rs at start: how a page comes back from its replica.
pub fn set_returner(f: Returner) {
    let _ = RETURNER.set(f);
}

/// Pages brought back, by cause: a fault of the title's or our code, our announced writes (`writing`).
static RETURNS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The page at `at` comes back from its replica: umem copies its bytes into the master and binds every view to it
/// again; then every CPU view of it gets its shadow protection. Not on the faulting thread's stack (`on_fault` hands
/// it to [`worker`]): it calls into umem and the driver.
fn give_back(at: usize) {
    let Some(views) = RETURNER.get().and_then(|f| f(at)) else {
        // umem did not answer: the page keeps its replica and its views no access (the access faults again and,
        // still a replica, ends in the crash reporter: rule 9).
        tracing::error!(at = format_args!("{at:#x}"), "rule32: pageprot: a page's return from its replica failed");
        return;
    };
    for v in &views {
        replica_off(v / BLOCK);
    }
    if !views.iter().any(|&v| v / BLOCK == at / BLOCK) {
        // umem had no replica there any more (another thread brought it back first), or the view is not one of its
        // own any more: the layer goes all the same.
        replica_off(at / BLOCK);
    }
}

/// Requests to [`worker`]: addresses, and how many were handled so far.
static WORK: Mutex<(std::collections::VecDeque<usize>, u64)> = Mutex::new((std::collections::VecDeque::new(), 0));
static WORK_CV: std::sync::Condvar = std::sync::Condvar::new();

/// Brings back the page at `at` on the worker thread and waits for it.
fn give_back_waiting(at: usize) {
    let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
    w.0.push_back(at);
    let ticket = w.1 + w.0.len() as u64;
    WORK_CV.notify_all();
    while w.1 < ticket {
        w = WORK_CV.wait(w).unwrap_or_else(|e| e.into_inner());
    }
}

fn worker() {
    loop {
        let at = {
            let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
            while w.0.is_empty() {
                w = WORK_CV.wait(w).unwrap_or_else(|e| e.into_inner());
            }
            w.0[0]
        };
        give_back(at);
        let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
        w.0.pop_front();
        w.1 += 1;
        WORK_CV.notify_all();
    }
}

/// victory-gpu's guards and the kernel's writers: `[at, at + len)` is about to be written by the kernel or by our
/// own code (a file read into title memory: the kernel refuses a page without access instead of faulting). Pages with
/// a replica come back first.
pub fn writing(at: usize, len: usize) {
    if !any() || len == 0 {
        return;
    }
    let blocks: Vec<usize> = replicas().range(at / BLOCK..(at + len).div_ceil(BLOCK)).map(|(&b, _)| b).collect();
    for b in blocks {
        RETURNS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        give_back(b * BLOCK);
    }
}

/// The CPU touched a page with a replica: it comes back, and the access runs again. Registered ahead of every other
/// handler (the guards', the crash reporter's): an access to a replica page is never theirs.
unsafe extern "system" fn on_fault(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: the system passes the exception being dispatched.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
        return CONTINUE_SEARCH;
    }
    let at = r.ExceptionInformation[1];
    let write = r.ExceptionInformation[0] == 1;
    // The access starts at `at` and may run into the next block (a 32-byte store at 0x..ffe8, run 20261201-122608: the
    // system names the access's start, not its faulting byte). Its own block first; the next one only when its own
    // block allows the access, so a guard's fault near a block's end does not bring back the neighbour's replica.
    const WIDEST: usize = 64;
    let end = at + WIDEST - 1;
    let touched: Vec<usize> = if has_replica(at) {
        vec![at / BLOCK * BLOCK]
    } else if end / BLOCK != at / BLOCK && has_replica(end) && allowed_now(at, write) {
        vec![end / BLOCK * BLOCK]
    } else {
        vec![]
    };
    if touched.is_empty() {
        // Another thread brought the page back between this thread's fault and this look (several threads copying
        // into neighbouring pages at load did, run 20261201-122158): run the access again if it is allowed now.
        if allowed_now(at, write) && allowed_now(at + WIDEST - 1, write) {
            return CONTINUE_EXECUTION;
        }
        let b = at / BLOCK;
        let ever = [b, (at + WIDEST - 1) / BLOCK].iter().any(|b| EVER.lock().unwrap_or_else(|e| e.into_inner()).contains(b));
        let forgotten = FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner()).contains(&b);
        // (A read-only block is the guards' to open: their handler comes next.)
        if ever && [at, at + WIDEST - 1].iter().any(|&a| protection(a) & 0xff == PAGE_NOACCESS) {
            tracing::error!(address = format_args!("{at:#x}"), write, forgotten, protect = format_args!("{:#x}/{:#x}", protection(at), protection(at + WIDEST - 1)), "rule32: pageprot: a fault on a block that had a replica layer and has no access now");
        }
        return CONTINUE_SEARCH;
    }
    let n = RETURNS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n < 16 {
        tracing::info!(address = format_args!("{at:#x}"), write, rip = format_args!("{:#x}", r.ExceptionAddress as usize), "a CPU touch of a page with a VRAM replica: it comes back");
    }
    for &a in &touched {
        give_back_waiting(a);
    }
    // Still a replica: its return failed (logged); the fault goes on to the crash reporter.
    if touched.iter().any(|&a| has_replica(a)) { CONTINUE_SEARCH } else { CONTINUE_EXECUTION }
}

/// The protection of the page at `at` now (0: not committed).
fn protection(at: usize) -> u32 {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    if unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } == 0 { 0 } else { m.Protect }
}

/// Whether the page at `at` allows a read (or a write) now.
fn allowed_now(at: usize, write: bool) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READONLY, PAGE_READWRITE,
        VirtualQuery,
    };
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    if unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } == 0 || m.State != MEM_COMMIT {
        return false;
    }
    let p = m.Protect & 0xff;
    if write { matches!(p, PAGE_READWRITE | PAGE_EXECUTE_READWRITE) } else { matches!(p, PAGE_READONLY | PAGE_READWRITE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE) }
}

/// The fault handler and the worker, once (at the first replica).
fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // A helper that must run (rule 33): without it every fault on a replica would wait forever.
        if let Err(e) = std::thread::Builder::new().name("pageprot-return".into()).spawn(worker) {
            panic!("pageprot: the return thread did not start: {e}");
        }
        // SAFETY: a handler that only looks at replica blocks.
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(on_fault)) };
    });
}

/// Pages brought back since the start: by a CPU fault, by an announced write.
pub fn returns() -> [u64; 2] {
    [RETURNS[0].load(std::sync::atomic::Ordering::Relaxed), RETURNS[1].load(std::sync::atomic::Ordering::Relaxed)]
}

/// victory-hle: the runtime is about to unmap `[at, at + len)` (the guards' `title_memory_unmapping`, and the
/// replica layer of its blocks goes).
pub fn title_memory_unmapping(at: usize, len: usize) {
    forget(at, len);
    crate::watch::title_memory_unmapping(at, len);
}

/// victory-hle: the kernel or our code is about to write `[at, at + len)` (replica pages come back first, then the
/// guards' `writing`).
pub fn kernel_will_write(at: usize, len: usize) {
    writing(at, len);
    crate::watch::writing(at, len);
}

/// victory-hle: the kernel writes `[at, at + len)` while the returned guard lives (replica pages come back first, then
/// the guards' `kernel_writing`).
pub fn kernel_writing(at: usize, len: usize) -> crate::watch::KernelWrite {
    writing(at, len);
    crate::watch::kernel_writing(at, len)
}

/// Blocks a kernel read still writes after its call returned (an overlapped `ReadFile`, victory-hle files.rs): the
/// kernel locked their pages at the call and writes them when it pleases, so they never get a replica (a copy to it
/// before the kernel's write would miss the write).
static PINNED: Mutex<std::collections::BTreeSet<usize>> = Mutex::new(std::collections::BTreeSet::new());

/// victory-hle: a kernel read into `[at, at + len)` goes on after its call.
pub fn pin(at: usize, len: usize) {
    PINNED.lock().unwrap_or_else(|e| e.into_inner()).extend(at / BLOCK..(at + len).div_ceil(BLOCK));
}

/// Whether block `block` may get a replica: not pinned by a kernel read, not in coherent memory.
pub fn may_replicate(at: usize) -> bool {
    !PINNED.lock().unwrap_or_else(|e| e.into_inner()).contains(&(at / BLOCK)) && !coherent(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc,
        VirtualFree, VirtualQuery,
    };

    fn now(at: usize) -> PAGE_PROTECTION_FLAGS {
        // SAFETY: plain data filled in by the query.
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) };
        m.Protect
    }

    /// Three blocks; the middle one gets a replica. A guard's read-only over all three and an open back to
    /// read-write leave the middle one without access, its shadow following; the replica going brings the shadow.
    #[test]
    fn a_replica_block_keeps_no_access_and_its_shadow_follows_the_others() {
        // SAFETY: a fresh allocation of our own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * BLOCK, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let at = base.next_multiple_of(BLOCK);
        let mid = at / BLOCK + 1;
        assert!(replica_on(mid));
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS);
        let mut old = 0;
        assert_ne!(protect(at, 3 * BLOCK, PAGE_READONLY, &mut old), 0);
        assert_eq!(old, PAGE_READWRITE, "the first block's protection before");
        assert_eq!(now(at), PAGE_READONLY);
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS, "the replica block keeps no access");
        assert_eq!(now(at + 2 * BLOCK), PAGE_READONLY);
        assert_ne!(protect(mid * BLOCK, BLOCK, PAGE_READWRITE, &mut old), 0);
        assert_eq!(old, PAGE_READONLY, "the shadow is what was asked last");
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS);
        assert!(has_replica(mid * BLOCK + 5));
        assert!(replica_off(mid));
        assert_eq!(now(mid * BLOCK), PAGE_READWRITE, "the shadow in force");
        assert!(!has_replica(mid * BLOCK));
        // SAFETY: our own allocation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// The incident of run 20261201-122452: a block whose first 4 KiB page has no access and the rest is writable keeps
    /// both after its replica goes; a protection asked for one 4 KiB page meanwhile lands on that page only.
    #[test]
    fn a_shadow_is_kept_per_4_kib_page() {
        // SAFETY: a fresh allocation of our own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 2 * BLOCK, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let at = base.next_multiple_of(BLOCK);
        let mut old = 0;
        // SAFETY: our own allocation.
        assert_ne!(unsafe { VirtualProtect(at as *const _, PAGE, PAGE_NOACCESS, &mut old) }, 0);
        assert!(replica_on(at / BLOCK));
        assert_ne!(protect(at + 2 * PAGE, PAGE, PAGE_READONLY, &mut old), 0);
        assert_eq!(old, PAGE_READWRITE);
        assert_eq!(now(at + 2 * PAGE), PAGE_NOACCESS, "still the replica's");
        assert!(replica_off(at / BLOCK));
        assert_eq!(now(at), PAGE_NOACCESS, "the first page as the title left it");
        assert_eq!(now(at + PAGE), PAGE_READWRITE);
        assert_eq!(now(at + 2 * PAGE), PAGE_READONLY, "what was asked for one page");
        assert_eq!(now(at + BLOCK - PAGE), PAGE_READWRITE, "the block's last page writable again");
        // SAFETY: our own allocation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// Without a replica in the range, `protect` is `VirtualProtect`: the same answer for a range it refuses.
    #[test]
    fn without_a_replica_it_is_virtual_protect() {
        let mut old = 0;
        // Not committed: refused by both.
        let free = 0x7ff0_0000_0000usize;
        // SAFETY: a query of the system's answer for the same range.
        let direct = unsafe { VirtualProtect(free as *const _, BLOCK, PAGE_READONLY, &mut old) };
        assert_eq!(protect(free, BLOCK, PAGE_READONLY, &mut old), direct);
    }
}
