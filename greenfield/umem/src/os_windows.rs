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

/// `VirtualFree` flag that merges adjacent placeholders (winnt.h `MEM_COALESCE_PLACEHOLDERS`; not in
/// windows-sys 0.61).
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;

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

/// Makes `[at, end)` exactly one placeholder: views wholly inside it are unmapped (their placeholders kept),
/// placeholders reaching past it are split, several are coalesced. Errors on anything else there: free
/// address space, committed private memory, or a view only partly inside (Windows cannot unmap part of a
/// view; umem must not ask for that).
unsafe fn make_placeholder(at: usize, end: usize) -> Result<()> {
    let mut a = at;
    let mut pieces = 0;
    while a < end {
        let Some((base, top, m)) = allocation_at(a) else { return Err(os_err()) };
        if m.State == MEM_FREE {
            return Err(Error::Invalid("windows: title range has no placeholder (free address space)"));
        }
        if m.Type == MEM_MAPPED {
            if base < at || top > end {
                return Err(Error::Invalid("windows: a view reaches past the range to replace (only whole views can go)"));
            }
            if unsafe { UnmapViewOfFile2(GetCurrentProcess(), MEMORY_MAPPED_VIEW_ADDRESS { Value: base as *mut c_void }, MEM_PRESERVE_PLACEHOLDER) } == 0 {
                return Err(os_err());
            }
            continue;
        }
        if m.State == MEM_COMMIT {
            return Err(Error::Invalid("windows: title range is committed memory, not a placeholder"));
        }
        debug_assert_eq!(m.State, MEM_RESERVE);
        if base < a {
            // split off what lies before `at`
            if unsafe { VirtualFree(a as *mut c_void, top.min(end).max(a + 1) - a, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) } == 0 {
                return Err(os_err());
            }
            continue;
        }
        if top > end {
            if unsafe { VirtualFree(base as *mut c_void, end - base, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) } == 0 {
                return Err(os_err());
            }
            continue;
        }
        pieces += 1;
        a = top;
    }
    if pieces > 1 && unsafe { VirtualFree(at as *mut c_void, end - at, MEM_RELEASE | MEM_COALESCE_PLACEHOLDERS) } == 0 {
        return Err(os_err());
    }
    Ok(())
}

/// Maps `len` bytes of `h` from `off` at exactly `at`, replacing the placeholder (or whole views) there.
pub(crate) unsafe fn map_shared(h: Handle, off: u64, len: u64, at: usize, prot: Prot) -> Result<()> {
    let _t = crate::span!("sys MapViewOfFile3");
    if off_granule(at as u64) || off_granule(off) || off_granule(len) {
        return Err(Error::Invalid("windows: views map at 64 KiB granularity (address, offset and length)"));
    }
    unsafe { make_placeholder(at, at + len as usize)? };
    let v = unsafe {
        MapViewOfFile3(h as HANDLE, GetCurrentProcess(), at as *const c_void, off, len as usize, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0)
    };
    if v.Value as usize != at {
        return Err(os_err());
    }
    if prot != Prot::ReadWrite {
        unsafe { protect(at, len as usize, prot)? };
    }
    Ok(())
}

/// Unmaps the views wholly inside `[at, at + len)`, keeping their placeholders (an inaccessible
/// reservation). A view reaching past the range stays mapped and is reported: Windows cannot unmap part
/// of a view.
pub(crate) unsafe fn map_none(at: usize, len: u64) {
    let _t = crate::span!("sys map_none");
    let end = at + len as usize;
    let mut a = at;
    while a < end {
        let Some((base, top, m)) = allocation_at(a) else { return };
        if m.Type == MEM_MAPPED {
            if base < at || top > end {
                crate::warn(&format!("umem: map_none [{at:#x}, {end:#x}) over part of the view [{base:#x}, {top:#x}): left mapped (Windows unmaps whole views only)"));
            } else {
                unsafe { UnmapViewOfFile2(GetCurrentProcess(), MEMORY_MAPPED_VIEW_ADDRESS { Value: base as *mut c_void }, MEM_PRESERVE_PLACEHOLDER) };
            }
        }
        a = top.max(a + 1);
    }
}

pub(crate) unsafe fn protect(at: usize, len: usize, prot: Prot) -> Result<()> {
    let mut old = 0;
    if unsafe { VirtualProtect(at as *const c_void, len, bits(prot), &mut old) } == 0 {
        return Err(os_err());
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

pub(crate) fn kill_now() -> ! {
    unsafe { TerminateProcess(GetCurrentProcess(), 3) };
    unreachable!("TerminateProcess returned")
}
