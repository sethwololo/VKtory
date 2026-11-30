//! The game window on Windows itself (no Wine): the title's own HWND, which the PE side hands over as the
//! window id (victory-gpu vklive.rs `send_window`). The surface is made on it directly
//! (`VK_KHR_win32_surface`); there is no child window and no event connection: its state is read at each
//! frame (`IsWindow`, `IsIconic`, `GetClientRect`: cheap, no message pumping, and never from the title's
//! window thread's queue). The title's window procedure keeps its input, as winex11's whole window does.

use super::Followed;
use ash::vk;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};

pub(super) struct Native {
    hwnd: HWND,
    /// What the last `follow` saw (its changes are reported).
    size: (u32, u32),
    shown: bool,
}

// SAFETY: an HWND is a plain window id, usable from any thread for these calls.
unsafe impl Send for Native {}

fn client_size(hwnd: HWND) -> Option<(u32, u32)> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: a read of a window's client area into `r`.
    (unsafe { GetClientRect(hwnd, &mut r) } != 0).then(|| ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32))
}

impl Native {
    /// The title's window `window` (an HWND): it and its client size.
    pub(super) fn open(window: u64, log: &mut dyn FnMut(&str)) -> Result<(Native, u32, u32), String> {
        let hwnd = window as HWND;
        // SAFETY: a window id check.
        if unsafe { IsWindow(hwnd) } == 0 {
            return Err(format!("{window:#x} is no window"));
        }
        let (w, h) = client_size(hwnd).ok_or_else(|| format!("the game window {window:#x} cannot be read: {}", std::io::Error::last_os_error()))?;
        log(&format!("vkback live: presenting into the game window {window:#x} ({w}x{h}) directly (Windows)"));
        // SAFETY: as above.
        let shown = unsafe { IsIconic(hwnd) } == 0;
        Ok((Native { hwnd, size: (w, h), shown }, w, h))
    }

    /// A surface on the window.
    pub(super) unsafe fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> Result<vk::SurfaceKHR, String> {
        let f = ash::khr::win32_surface::Instance::new(entry, instance);
        // SAFETY: our own module's handle; the title's window, checked at `open`.
        unsafe {
            let hinstance = GetModuleHandleW(std::ptr::null()) as vk::HINSTANCE;
            f.create_win32_surface(&vk::Win32SurfaceCreateInfoKHR::default().hinstance(hinstance).hwnd(self.hwnd as vk::HWND), None)
        }
        .map_err(|e| format!("win32 surface: {e}"))
    }

    /// The window's state since the last call: gone, minimised or shown again, a new client size.
    pub(super) fn follow(&mut self, _log: &mut dyn FnMut(&str)) -> Followed {
        // SAFETY: window state reads.
        if unsafe { IsWindow(self.hwnd) } == 0 {
            return Followed { destroyed: true, ..Default::default() };
        }
        let mut seen = Followed::default();
        let shown = unsafe { IsIconic(self.hwnd) } == 0;
        if shown != self.shown {
            self.shown = shown;
            seen.mapped = Some(shown);
        }
        // A minimised window reports a client area of 0x0: kept as it was until shown again.
        if let Some(s) = client_size(self.hwnd).filter(|&(w, h)| shown && w > 0 && h > 0)
            && s != self.size
        {
            self.size = s;
            seen.size = Some(s);
        }
        seen
    }

    /// The surface follows the window by itself (its current extent is the client area).
    pub(super) fn resize(&mut self, _w: u32, _h: u32) {}
}
