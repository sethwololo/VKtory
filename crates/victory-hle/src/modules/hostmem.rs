//! Title memory on Windows itself (no Wine): what umem's 64 KiB view grid needs from the HLE (ROADMAP
//! "Title memory on Windows"; greenfield/umem/src/os_windows.rs).
//!
//! Under Wine, umem maps its memory with mmap over ranges Wine committed, and the title's own
//! `VirtualProtect`/`VirtualAlloc` go to Wine, which handles any range. On Windows umem maps every 64 KiB
//! title page as a view of its own into placeholders, and Windows changes a view only as a whole: one
//! `VirtualProtect` across two views fails, and committing over a view is refused. So, on Windows and only for
//! ranges umem backs:
//! - the title's `VirtualProtect` and `VirtualAlloc(MEM_COMMIT)` are done page by grid page
//!   ([`title_virtual_protect`], [`title_virtual_alloc`]); everything else, and everything under Wine, goes to
//!   the host unchanged;
//! - a reservation umem is to back is a placeholder first; when umem does not take it (CPU attributes, a refusal),
//!   the placeholder becomes the ordinary memory it would have been, in one call ([`replace_placeholder`]:
//!   `MEM_REPLACE_PLACEHOLDER` with commit and write watch, checked on Windows 11);
//! - a release after umem's decommit frees every placeholder of the grid ([`release_placeholders`]).

use std::ffi::c_void;
use windows_sys::Win32::System::Memory::{
    MEM_FREE, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_PROTECTION_FLAGS,
    VIRTUAL_ALLOCATION_TYPE, VirtualAlloc, VirtualAlloc2, VirtualFree, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::core::BOOL;

/// umem's view grid and Windows' allocation granularity.
const GRID: usize = 64 << 10;

/// Whether title memory is umem's on Windows itself (not under Wine): the grid applies.
pub(crate) fn native() -> bool {
    super::umem::enabled() && !super::xmem::on_wine()
}

/// Whether umem backs all of `[at, at + len)`.
fn backed(at: usize, len: usize) -> bool {
    len != 0 && super::umem::backs(at) && super::umem::backs(at + len - 1)
}

/// `VirtualProtect` of `[at, at + len)` page by grid page (each a view of its own). The first page's old
/// protection goes to `old`.
fn protect_by_page(at: usize, len: usize, prot: PAGE_PROTECTION_FLAGS, old: *mut PAGE_PROTECTION_FLAGS) -> bool {
    let end = at + len;
    let mut a = at;
    let mut first = true;
    while a < end {
        let next = (a - a % GRID + GRID).min(end);
        let mut was = 0;
        // A range of umem's views (the one owner of title protection: replicas keep theirs).
        if victory_gpu::pageprot::protect(a, next - a, prot, &mut was) == 0 {
            return false;
        }
        if first && !old.is_null() {
            // SAFETY: the caller's out parameter.
            unsafe { *old = was };
            first = false;
        }
        a = next;
    }
    true
}

/// The title's `VirtualProtect`.
pub(crate) extern "system" fn title_virtual_protect(address: *const c_void, size: usize, new: PAGE_PROTECTION_FLAGS, old: *mut PAGE_PROTECTION_FLAGS) -> BOOL {
    if native() && backed(address as usize, size) {
        return protect_by_page(address as usize, size, new, old).into();
    }
    if old.is_null() {
        // As the system: an old protection is required.
        // SAFETY: the title's own arguments.
        return unsafe { VirtualProtect(address, size, new, old) };
    }
    // SAFETY: the title's out parameter, checked above.
    victory_gpu::pageprot::protect(address as usize, size, new, unsafe { &mut *old })
}

/// The title's `VirtualAlloc`: a commit inside memory umem backs is committed already (umem mapped the whole
/// reservation, as Wine's commit-whole did); only its protection changes, as a commit of committed pages does.
pub(crate) extern "system" fn title_virtual_alloc(address: *const c_void, size: usize, kind: VIRTUAL_ALLOCATION_TYPE, protect: PAGE_PROTECTION_FLAGS) -> *mut c_void {
    const MEM_COMMIT: u32 = 0x1000;
    if native() && !address.is_null() && kind & MEM_COMMIT != 0 && backed(address as usize, size) {
        let mut old = 0;
        return if protect_by_page(address as usize, size, protect, &mut old) { address as *mut c_void } else { std::ptr::null_mut() };
    }
    // SAFETY: the title's own arguments.
    unsafe { VirtualAlloc(address, size, kind, protect) }
}

/// `XMemVirtualAlloc` with a base: on Windows itself a commit inside memory umem backs changes its
/// protection only ([`title_virtual_alloc`]); `None` where that does not apply (the caller goes on as usual).
pub(crate) fn commit_in_backed(at: usize, len: usize, kind: VIRTUAL_ALLOCATION_TYPE, protect: PAGE_PROTECTION_FLAGS) -> Option<*mut c_void> {
    const MEM_COMMIT: u32 = 0x1000;
    if !native() || kind & MEM_COMMIT == 0 || !backed(at, len) {
        return None;
    }
    let mut old = 0;
    Some(if protect_by_page(at, len, protect, &mut old) { at as *mut c_void } else { std::ptr::null_mut() })
}

/// The placeholder `[at, at + len)` (made for umem, which did not take it) becomes what the title asked for:
/// `kind` (MEM_COMMIT, MEM_WRITE_WATCH as asked) with `protect`, in place.
pub(crate) fn replace_placeholder(at: usize, len: usize, kind: VIRTUAL_ALLOCATION_TYPE, protect: PAGE_PROTECTION_FLAGS) -> bool {
    // SAFETY: our own placeholder, replaced whole.
    let p = unsafe { VirtualAlloc2(GetCurrentProcess(), at as *const c_void, len, MEM_RESERVE | MEM_REPLACE_PLACEHOLDER | kind, protect, std::ptr::null_mut(), 0) };
    if p as usize != at {
        tracing::warn!(at = format_args!("{at:#x}"), len, error = %std::io::Error::last_os_error(), "a placeholder did not become ordinary memory");
        return false;
    }
    true
}

/// Frees every placeholder in `[at, at + len)` (umem's grid after its decommit): a release of the
/// reservation, as `VirtualFree(at, 0, MEM_RELEASE)` frees one allocation only.
pub(crate) fn release_placeholders(at: usize, len: usize) -> bool {
    let end = at + len;
    let mut a = at;
    let mut all = true;
    while a < end {
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query of our own address space.
        if unsafe { VirtualQuery(a as *const c_void, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            return false;
        }
        let next = m.BaseAddress as usize + m.RegionSize;
        if m.State != MEM_FREE && m.AllocationBase as usize == a {
            // SAFETY: a placeholder of the title's reservation, which it gives up.
            all &= unsafe { VirtualFree(a as *mut c_void, 0, MEM_RELEASE) } != 0;
        }
        a = next.max(a + 1);
    }
    all
}
