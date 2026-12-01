//! [`crate::os`] on Windows: `OPAQUE_WIN32` handles mapped as views into placeholders (winmem-probe
//! `export-views`, `sparse-any`; learnings windows-nvidia.md).

use crate::{Error, Prot, Result};
use ash::vk;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEM_COMMIT, MEM_FREE, MEM_MAPPED, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE,
    MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, MapViewOfFile3, PAGE_NOACCESS, PAGE_PROTECTION_FLAGS, PAGE_READONLY, PAGE_READWRITE, UnmapViewOfFile,
    UnmapViewOfFile2, VirtualAlloc2, VirtualFree, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

/// A chunk's exported memory: an NT handle (a section Windows can map).
pub(crate) type Handle = isize;

pub(crate) const EXPORT: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
pub(crate) const EXPORT_EXTENSIONS: [&std::ffi::CStr; 1] = [ash::khr::external_memory_win32::NAME];
pub(crate) const SURFACE_EXTENSION: &std::ffi::CStr = ash::khr::win32_surface::NAME;
/// Windows' allocation granularity: views start, end and read their section only on it.
pub(crate) const MAP_GRANULE: u64 = 64 << 10;

pub(crate) struct Exporter(ash::khr::external_memory_win32::Device);

impl Exporter {
    pub(crate) fn new(instance: &ash::Instance, device: &ash::Device) -> Exporter {
        Exporter(ash::khr::external_memory_win32::Device::new(instance, device))
    }
    pub(crate) unsafe fn export(&self, memory: vk::DeviceMemory) -> std::result::Result<Handle, vk::Result> {
        unsafe { self.0.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(memory).handle_type(EXPORT)) }.map(|h| h as Handle)
    }
}

pub(crate) unsafe fn close(h: Handle) {
    unsafe { CloseHandle(h as HANDLE) };
}

fn bits(p: Prot) -> PAGE_PROTECTION_FLAGS {
    match p {
        Prot::None => PAGE_NOACCESS,
        Prot::Read => PAGE_READONLY,
        Prot::ReadWrite => PAGE_READWRITE,
    }
}

fn os_err() -> Error {
    Error::Os(std::io::Error::last_os_error())
}

/// The last OS error with what umem was doing and what lies at `p` (rule 9: full context; it travels as the
/// error's text to the caller's log, `last_error`).
fn os_err_at(what: &str, p: usize) -> Error {
    let e = std::io::Error::last_os_error();
    let there = query(p).map_or_else(
        || "nothing readable".to_string(),
        |m| format!("region [{:#x}, +{:#x}) of allocation {:#x}: state {:#x}, type {:#x}, protect {:#x}, allocation protect {:#x}", m.BaseAddress as usize, m.RegionSize, m.AllocationBase as usize, m.State, m.Type, m.Protect, m.AllocationProtect),
    );
    Error::Os(std::io::Error::new(e.kind(), format!("{what} at {p:#x}: {e} ({there})")))
}

fn off_granule(v: u64) -> bool {
    v % MAP_GRANULE != 0
}

fn query(a: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let n = unsafe { VirtualQuery(a as *const c_void, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    (n != 0).then_some(m)
}

/// The whole allocation (placeholder or view) `a` lies in: its start and end, and the first region's info.
fn allocation_at(a: usize) -> Option<(usize, usize, MEMORY_BASIC_INFORMATION)> {
    let first = query(a)?;
    let base = first.AllocationBase as usize;
    let mut end = first.BaseAddress as usize + first.RegionSize;
    while let Some(m) = query(end) {
        if m.AllocationBase as usize != base || m.State == MEM_FREE {
            break;
        }
        end = m.BaseAddress as usize + m.RegionSize;
    }
    Some((if first.State == MEM_FREE { first.BaseAddress as usize } else { base }, end, first))
}

/// What each grid page shows: page address -> (chunk handle, offset). Under its lock every grid change is made,
/// so a check and the mapping that follows it are one step. A page asked to show again what it shows already is
/// left alone: replacing a view is an unmap and a map, and in between an access faults, where Linux's MAP_FIXED
/// replaces at once. Two threads showing one page of the HLE's pool window at the same moment did exactly that
/// (Windows run 20261130-180842: DirectStorage's writes faulted there).
static GRID: std::sync::Mutex<std::collections::BTreeMap<usize, (Handle, u64)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

fn grid() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<usize, (Handle, u64)>> {
    GRID.lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes the 64 KiB page at `p` exactly one placeholder of its own (the grid, module doc): a grid view
/// there is unmapped (its placeholder kept), a bigger placeholder is split. Errors on anything else: free
/// address space, committed private memory, or a view that is not one grid page (not umem's).
unsafe fn grid_placeholder(p: usize) -> Result<()> {
    let g = MAP_GRANULE as usize;
    loop {
        let Some((base, top, m)) = allocation_at(p) else { return Err(os_err_at("VirtualQuery", p)) };
        if m.State == MEM_FREE {
            return Err(Error::Invalid("windows: title range has no placeholder (free address space)"));
        }
        if m.Type == MEM_MAPPED {
            if base != p || top != p + g {
                return Err(Error::Invalid("windows: a view that is not one 64 KiB grid page lies there (not umem's)"));
            }
            if unsafe { UnmapViewOfFile2(GetCurrentProcess(), MEMORY_MAPPED_VIEW_ADDRESS { Value: base as *mut c_void }, MEM_PRESERVE_PLACEHOLDER) } == 0 {
                return Err(os_err_at("UnmapViewOfFile2 (grid view)", p));
            }
            continue;
        }
        if m.State == MEM_COMMIT {
            return Err(Error::Invalid("windows: title range is committed memory, not a placeholder"));
        }
        if base == p && top == p + g {
            return Ok(());
        }
        // Split the page off its placeholder (into up to three).
        if unsafe { VirtualFree(p as *mut c_void, g, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) } == 0 {
            // (A reservation that is no placeholder refuses this.)
            return Err(os_err_at(&format!("splitting the page off [{base:#x}, {top:#x})"), p));
        }
    }
}

/// Maps `len` bytes of `h` from `off` at exactly `at`, replacing what is there, as one view per 64 KiB page
/// (the grid: Windows unmaps whole views only, and no title operation then cuts a view; the title's own page
/// is 64 KiB, learnings windows-nvidia.md). The GPU side is unaffected: one bind per mapping.
pub(crate) unsafe fn map_shared(h: Handle, off: u64, len: u64, at: usize, prot: Prot) -> Result<()> {
    let _t = crate::span!("sys MapViewOfFile3");
    if off_granule(at as u64) || off_granule(off) || off_granule(len) {
        return Err(Error::Invalid("windows: views map at 64 KiB granularity (address, offset and length)"));
    }
    let g = MAP_GRANULE as usize;
    let mut done = 0usize;
    let mut table = grid();
    let res = (|| {
        while done < len as usize {
            let p = at + done;
            let want = (h, off + done as u64);
            if table.get(&p) == Some(&want) && query(p).is_some_and(|m| m.Type == MEM_MAPPED) {
                done += g;
                continue;
            }
            unsafe { grid_placeholder(p)? };
            table.remove(&p);
            let v = unsafe {
                MapViewOfFile3(h as HANDLE, GetCurrentProcess(), p as *const c_void, off + done as u64, g, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0)
            };
            if v.Value as usize != p {
                return Err(os_err_at(&format!("MapViewOfFile3 (offset {:#x})", off + done as u64), p));
            }
            table.insert(p, want);
            done += g;
        }
        Ok(())
    })();
    if let Err(e) = res {
        unmap_grid(&mut table, at, done as u64);
        return Err(e);
    }
    drop(table);
    if prot != Prot::ReadWrite {
        unsafe { protect(at, len as usize, prot)? };
    }
    Ok(())
}

/// Unmaps the grid views in `[at, at + len)`, keeping their placeholders (an inaccessible reservation).
/// Anything else mapped there (not umem's) stays and is reported.
pub(crate) unsafe fn map_none(at: usize, len: u64) {
    let _t = crate::span!("sys map_none");
    unmap_grid(&mut grid(), at, len);
}

/// [`map_none`] under the grid's lock.
fn unmap_grid(table: &mut std::collections::BTreeMap<usize, (Handle, u64)>, at: usize, len: u64) {
    let g = MAP_GRANULE as usize;
    let mut p = at - at % g;
    while p < at + len as usize {
        table.remove(&p);
        if let Some(m) = query(p) {
            if m.Type == MEM_MAPPED {
                let base = m.AllocationBase as usize;
                if base == p && allocation_at(p).is_some_and(|(_, top, _)| top == p + g) {
                    // SAFETY: a grid view of ours, back to its placeholder.
                    unsafe { UnmapViewOfFile2(GetCurrentProcess(), MEMORY_MAPPED_VIEW_ADDRESS { Value: base as *mut c_void }, MEM_PRESERVE_PLACEHOLDER) };
                } else {
                    crate::warn(&format!("umem: map_none at {p:#x}: a view that is not one grid page, left mapped"));
                }
            }
        }
        p += g;
    }
}

/// Changes the protection of `[at, at + len)`, page by grid page (VirtualProtect stays inside one view).
pub(crate) unsafe fn protect(at: usize, len: usize, prot: Prot) -> Result<()> {
    let g = MAP_GRANULE as usize;
    let end = at + len;
    let mut a = at;
    while a < end {
        let next = (a - a % g + g).min(end);
        let mut old = 0;
        if unsafe { VirtualProtect(a as *const c_void, next - a, bits(prot), &mut old) } == 0 {
            return Err(os_err());
        }
        a = next;
    }
    Ok(())
}

/// Reserves address space as one placeholder. With `at`, exactly there or `Overlap`.
pub(crate) fn reserve(at: Option<usize>, len: u64) -> Result<usize> {
    let want = at.unwrap_or(0) as *const c_void;
    let p = unsafe { VirtualAlloc2(GetCurrentProcess(), want, len as usize, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0) };
    if p.is_null() {
        return Err(if at.is_some() { Error::Overlap } else { os_err() });
    }
    if let Some(a) = at {
        if p as usize != a {
            unsafe { VirtualFree(p, 0, MEM_RELEASE) };
            return Err(Error::Overlap);
        }
    }
    Ok(p as usize)
}

/// Runs `f` on `len` bytes of `h` from `off` through a temporary read-only view.
pub(crate) unsafe fn with_read_view<R>(h: Handle, off: u64, len: usize, f: impl FnOnce(*const u8) -> R) -> Result<R> {
    let (base, pre) = (off / MAP_GRANULE * MAP_GRANULE, (off % MAP_GRANULE) as usize);
    let v = unsafe { MapViewOfFile(h as HANDLE, FILE_MAP_READ, (base >> 32) as u32, base as u32, len + pre) };
    if v.Value.is_null() {
        return Err(os_err());
    }
    let r = f(unsafe { (v.Value as *const u8).add(pre) });
    unsafe { UnmapViewOfFile(v) };
    Ok(r)
}

pub(crate) fn monotonic_ns() -> u64 {
    static FREQ: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let f = *FREQ.get_or_init(|| {
        let mut f = 0i64;
        unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1) as u64
    });
    let mut c = 0i64;
    unsafe { QueryPerformanceCounter(&mut c) };
    (c as u128 * 1_000_000_000 / f as u128) as u64
}

/// Ends the process now with exit code 1, without atexit or unwinding (a rejected sparse bind, binds.rs).
pub(crate) fn exit_failure() -> ! {
    unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    unreachable!("TerminateProcess returned")
}

pub(crate) fn kill_now() -> ! {
    unsafe { TerminateProcess(GetCurrentProcess(), 3) };
    unreachable!("TerminateProcess returned")
}
