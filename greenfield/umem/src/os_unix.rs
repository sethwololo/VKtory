//! [`crate::os`] on Linux: dma-buf fds, mmap. The behaviour umem had before the Windows port, unchanged.

use crate::{Error, Prot, Result};
use ash::vk;

/// A chunk's exported memory: a dma-buf fd.
pub(crate) type Handle = i32;

/// The external memory type chunks are exported as.
pub(crate) const EXPORT: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
/// Device extensions the export needs.
pub(crate) const EXPORT_EXTENSIONS: [&std::ffi::CStr; 2] = [ash::khr::external_memory_fd::NAME, ash::ext::external_memory_dma_buf::NAME];
/// The window-system surface extension a presenting device asks for.
pub(crate) const SURFACE_EXTENSION: &std::ffi::CStr = ash::khr::xcb_surface::NAME;
/// The CPU mapping granularity of addresses, offsets and lengths.
pub(crate) const MAP_GRANULE: u64 = 4096;

/// Gets the handle of exported device memory.
pub(crate) struct Exporter(ash::khr::external_memory_fd::Device);

impl Exporter {
    pub(crate) fn new(instance: &ash::Instance, device: &ash::Device) -> Exporter {
        Exporter(ash::khr::external_memory_fd::Device::new(instance, device))
    }
    pub(crate) unsafe fn export(&self, memory: vk::DeviceMemory) -> std::result::Result<Handle, vk::Result> {
        unsafe { self.0.get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(memory).handle_type(EXPORT)) }
    }
}

pub(crate) unsafe fn close(h: Handle) {
    unsafe { libc::close(h) };
}

fn bits(p: Prot) -> i32 {
    match p {
        Prot::None => libc::PROT_NONE,
        Prot::Read => libc::PROT_READ,
        Prot::ReadWrite => libc::PROT_READ | libc::PROT_WRITE,
    }
}

fn os_err() -> Error {
    Error::Os(std::io::Error::last_os_error())
}

/// Maps `len` bytes of `h` from `off` at exactly `at`, replacing whatever was there.
pub(crate) unsafe fn map_shared(h: Handle, off: u64, len: u64, at: usize, prot: Prot) -> Result<()> {
    let _t = crate::span!("sys mmap");
    let p = unsafe { libc::mmap(at as *mut _, len as usize, bits(prot), libc::MAP_SHARED | libc::MAP_FIXED, h, off as libc::off_t) };
    if p == libc::MAP_FAILED {
        return Err(os_err());
    }
    Ok(())
}

/// Replaces `[at, at + len)` by an inaccessible reservation.
pub(crate) unsafe fn map_none(at: usize, len: u64) {
    let _t = crate::span!("sys map_none");
    unsafe {
        libc::mmap(at as *mut _, len as usize, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED | libc::MAP_NORESERVE, -1, 0);
    }
}

pub(crate) unsafe fn protect(at: usize, len: usize, prot: Prot) -> Result<()> {
    if unsafe { libc::mprotect(at as *mut _, len, bits(prot)) } != 0 {
        return Err(os_err());
    }
    Ok(())
}

/// Reserves address space (no access). With `at`, exactly there or `Overlap`.
pub(crate) fn reserve(at: Option<usize>, len: u64) -> Result<usize> {
    let (hint, extra) = match at {
        Some(a) => (a, libc::MAP_FIXED_NOREPLACE),
        None => (0, 0),
    };
    let p = unsafe { libc::mmap(hint as *mut _, len as usize, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | extra, -1, 0) };
    if p == libc::MAP_FAILED {
        return Err(os_err());
    }
    if let Some(a) = at {
        if p as usize != a {
            unsafe { libc::munmap(p, len as usize) };
            return Err(Error::Overlap);
        }
    }
    Ok(p as usize)
}

/// Runs `f` on `len` bytes of `h` from `off` through a temporary read-only mapping.
pub(crate) unsafe fn with_read_view<R>(h: Handle, off: u64, len: usize, f: impl FnOnce(*const u8) -> R) -> Result<R> {
    let (base, pre) = (off / MAP_GRANULE * MAP_GRANULE, (off % MAP_GRANULE) as usize);
    let p = unsafe { libc::mmap(std::ptr::null_mut(), len + pre, libc::PROT_READ, libc::MAP_SHARED, h, base as libc::off_t) };
    if p == libc::MAP_FAILED {
        return Err(os_err());
    }
    let r = f(unsafe { (p as *const u8).add(pre) });
    unsafe { libc::munmap(p, len + pre) };
    Ok(r)
}

pub(crate) fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// SIGKILL, not abort(): under Wine a SIGABRT on a thread of the unix library goes into Wine's own signal
/// handler, which may turn it into an exception the title catches and runs on.
/// Ends the process now with exit code 1, without atexit or unwinding (a rejected sparse bind, binds.rs).
pub(crate) fn exit_failure() -> ! {
    unsafe { libc::_exit(libc::EXIT_FAILURE) }
}

pub(crate) fn kill_now() -> ! {
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    unreachable!("SIGKILL returned")
}
