//! The operating system under title memory: the only place umem calls it (ROADMAP "Title memory on
//! Windows"). Everything else (chunks, pools, lookup, binds, the device) is shared.
//!
//! | | Linux (under Wine) | Windows |
//! |---|---|---|
//! | a chunk's handle | dma-buf fd (`VK_EXT_external_memory_dma_buf`) | `OPAQUE_WIN32` handle (`VK_KHR_external_memory_win32`) |
//! | map at a title address | `mmap(MAP_SHARED | MAP_FIXED)` over whatever is there | `MapViewOfFile3` replacing a placeholder |
//! | unmap, keeping the range | `mmap(PROT_NONE, MAP_FIXED)` | `UnmapViewOfFile2(MEM_PRESERVE_PLACEHOLDER)` |
//! | protection | `mprotect` | `VirtualProtect` |
//! | reservation | `mmap(PROT_NONE, MAP_NORESERVE)` | `VirtualAlloc2(MEM_RESERVE_PLACEHOLDER)` |
//!
//! Windows maps views at its allocation granularity (64 KiB) only: an address, offset or length off it is
//! an error ([`MAP_GRANULE`]), never rounded. The caller (the HLE) hands umem placeholders there, not
//! committed memory (winmem-probe `export-views`, learnings windows-nvidia.md).

#[cfg(unix)]
#[path = "os_unix.rs"]
mod imp;
#[cfg(windows)]
#[path = "os_windows.rs"]
mod imp;

pub(crate) use imp::*;

/// A monotonic clock in nanoseconds, the same for umem's logs and the renderer's (`bindlog_line`).
pub fn monotonic_ns() -> u64 {
    imp::monotonic_ns()
}

/// Ends the process at once, without unwinding or signal handlers (`VKB_STRICT` aborts).
pub fn kill_now() -> ! {
    imp::kill_now()
}
