//! winmem-probe: can title memory on Windows be what umem makes it on Linux, i.e. pages at the title's
//! CPU address that the GPU reads at `title address + bias`? (docs/learnings/windows-nvidia.md, phase 0)
//!
//! Probes, each independent and reported on its own:
//! 1. `host`: a pagefile section mapped at two fixed addresses (placeholders + `MapViewOfFile3`, the HLE's
//!    native path) is imported with `VK_EXT_external_memory_host`; GPU writes are seen through the other view.
//! 2. `capture`: which opaque capture addresses a plain and a sparse buffer accept, and what device address
//!    they get (on RADV: any `bias + title address` in the free middle of the VA, see greenfield/README.md).
//! 3. `sparse-host`: the imported section bound into a sparse buffer with `vkQueueBindSparse`, read by the GPU.
//! 4. `bind-cost`: 64 KiB sparse binds, one per call with a fence wait and batched.
//! 5. `export`: device-local memory exported as a Win32 handle, mapped with `MapViewOfFile`.
//! 6. `identity`: plain buffers asking for the title address itself, on host-imported, device-local and
//!    aliased memory.
//! 7. `export-views`: every exportable memory type mapped by Windows at two title addresses (the Linux
//!    dma-buf model), with CPU alias, GPU coherence and CPU bandwidth.
//!
//! Usage: `winmem-probe [probe ...]` (default: all). Prints one result line per question.
use ash::vk;
use std::ffi::c_void;
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER,
    MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, MapViewOfFile3, PAGE_NOACCESS, PAGE_READWRITE, SEC_COMMIT, UnmapViewOfFile,
    VirtualAlloc2, VirtualFree,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Title-like CPU addresses for the two views (below 2^40, as the title's are).
mod gpubw;
const VIEW_A: usize = 0x20_0000_0000;
const VIEW_B: usize = 0x21_0000_0000;
const SECTION: usize = 64 << 20;
const MIB: u64 = 1 << 20;

type R<T> = Result<T, String>;

struct Gpu {
    _entry: ash::Entry,
    instance: ash::Instance,
    phys: vk::PhysicalDevice,
    dev: ash::Device,
    queue: vk::Queue,
    pool: vk::CommandPool,
    host: ash::ext::external_memory_host::Device,
    win32: ash::khr::external_memory_win32::Device,
    db: ash::ext::descriptor_buffer::Device,
    mem: vk::PhysicalDeviceMemoryProperties,
}

/// `UMEM_PROBE_BINDLOG`: one stderr line per reported device-address binding.
unsafe extern "system" fn binding_report(
    _sev: vk::DebugUtilsMessageSeverityFlagsEXT,
    _ty: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut c_void,
) -> vk::Bool32 {
    unsafe {
        let mut p = (*data).p_next as *const vk::BaseInStructure<'_>;
        while !p.is_null() {
            if (*p).s_type == vk::StructureType::DEVICE_ADDRESS_BINDING_CALLBACK_DATA_EXT {
                let b = &*(p as *const vk::DeviceAddressBindingCallbackDataEXT<'_>);
                let obj = if (*data).object_count > 0 { format!("{:?}", (*(*data).p_objects).object_type) } else { "-".into() };
                eprintln!("bind {:?} {:#x}+{:#x} {obj} flags {:?}", b.binding_type, b.base_address, b.size, b.flags);
            }
            p = (*p).p_next;
        }
    }
    vk::FALSE
}

fn vkr<T>(what: &str, r: Result<T, vk::Result>) -> R<T> {
    r.map_err(|e| format!("{what}: {e}"))
}

impl Gpu {
    fn new() -> R<Gpu> {
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("vulkan loader: {e}"))?;
            let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
            // `UMEM_PROBE_BINDLOG=1` (debug): every device-address binding the driver reports, its own
            // included (VK_EXT_device_address_binding_report), on stderr. Owner: the Windows port
            // (windows-nvidia.md). Reason: it showed where the driver places its own mappings. Removal:
            // with the probe, once umem's own bind log (UMEM_BINDLOG) runs on Windows.
            let bindlog = std::env::var_os("UMEM_PROBE_BINDLOG").is_some();
            let iexts = [ash::ext::debug_utils::NAME.as_ptr()];
            let mut ici = vk::InstanceCreateInfo::default().application_info(&app);
            if bindlog {
                ici = ici.enabled_extension_names(&iexts);
            }
            let instance = vkr("instance", entry.create_instance(&ici, None))?;
            if bindlog {
                let du = ash::ext::debug_utils::Instance::new(&entry, &instance);
                let mi = vk::DebugUtilsMessengerCreateInfoEXT::default()
                    .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::INFO | vk::DebugUtilsMessageSeverityFlagsEXT::VERBOSE | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR)
                    .message_type(vk::DebugUtilsMessageTypeFlagsEXT::DEVICE_ADDRESS_BINDING)
                    .pfn_user_callback(Some(binding_report));
                vkr("messenger", du.create_debug_utils_messenger(&mi, None))?;
            }
            let phys = *vkr("devices", instance.enumerate_physical_devices())?.first().ok_or("no device")?;
            let props = instance.get_physical_device_properties(phys);
            println!("device: {:?}, driver 0x{:x}", props.device_name_as_c_str().unwrap_or_default(), props.driver_version);
            let fam = instance
                .get_physical_device_queue_family_properties(phys)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::SPARSE_BINDING))
                .ok_or("no graphics+compute+sparse queue family")? as u32;
            let mut exts = vec![ash::ext::external_memory_host::NAME.as_ptr(), ash::khr::external_memory_win32::NAME.as_ptr(), ash::ext::descriptor_buffer::NAME.as_ptr()];
            if bindlog {
                exts.push(ash::ext::device_address_binding_report::NAME.as_ptr());
            }
            let mut fab = vk::PhysicalDeviceAddressBindingReportFeaturesEXT::default().report_address_binding(bindlog);
            let mut fdb = vk::PhysicalDeviceDescriptorBufferFeaturesEXT::default().descriptor_buffer(true);
            let feats = vk::PhysicalDeviceFeatures::default().sparse_binding(true).sparse_residency_buffer(true);
            let mut f12 = vk::PhysicalDeviceVulkan12Features::default().buffer_device_address(true).buffer_device_address_capture_replay(true);
            let prio = [1.0];
            let qci = [vk::DeviceQueueCreateInfo::default().queue_family_index(fam).queue_priorities(&prio)];
            let ci = vk::DeviceCreateInfo::default().queue_create_infos(&qci).enabled_extension_names(&exts).enabled_features(&feats).push_next(&mut f12).push_next(&mut fdb).push_next(&mut fab);
            let dev = vkr("device", instance.create_device(phys, &ci, None))?;
            let queue = dev.get_device_queue(fam, 0);
            let pool = vkr("pool", dev.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(fam), None))?;
            let host = ash::ext::external_memory_host::Device::new(&instance, &dev);
            let win32 = ash::khr::external_memory_win32::Device::new(&instance, &dev);
            let db = ash::ext::descriptor_buffer::Device::new(&instance, &dev);
            let mem = instance.get_physical_device_memory_properties(phys);
            Ok(Gpu { _entry: entry, instance, phys, dev, queue, pool, host, win32, db, mem })
        }
    }

    fn type_index(&self, bits: u32, want: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem.memory_type_count).find(|&i| bits & (1 << i) != 0 && self.mem.memory_types[i as usize].property_flags.contains(want))
    }

    fn describe_types(&self, bits: u32) -> String {
        (0..self.mem.memory_type_count)
            .filter(|i| bits & (1 << i) != 0)
            .map(|i| format!("{i}:{:?}", self.mem.memory_types[i as usize].property_flags))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Records `f` into a one-time command buffer, submits it and waits.
    fn run(&self, f: impl FnOnce(vk::CommandBuffer)) -> R<()> {
        unsafe {
            let cb = vkr("cb", self.dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1)))?[0];
            vkr("begin", self.dev.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()))?;
            f(cb);
            vkr("end", self.dev.end_command_buffer(cb))?;
            let fence = vkr("fence", self.dev.create_fence(&vk::FenceCreateInfo::default(), None))?;
            let cbs = [cb];
            let r = self.dev.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cbs)], fence);
            let r = r.and_then(|_| self.dev.wait_for_fences(&[fence], true, u64::MAX));
            self.dev.destroy_fence(fence, None);
            self.dev.free_command_buffers(self.pool, &cbs);
            vkr("submit", r)
        }
    }

    fn bind_sparse(&self, buffer: vk::Buffer, binds: &[vk::SparseMemoryBind]) -> R<()> {
        unsafe {
            let fence = vkr("fence", self.dev.create_fence(&vk::FenceCreateInfo::default(), None))?;
            let bb = [vk::SparseBufferMemoryBindInfo::default().buffer(buffer).binds(binds)];
            let r = self.dev.queue_bind_sparse(self.queue, &[vk::BindSparseInfo::default().buffer_binds(&bb)], fence);
            let r = r.and_then(|_| self.dev.wait_for_fences(&[fence], true, u64::MAX));
            self.dev.destroy_fence(fence, None);
            vkr("vkQueueBindSparse", r)
        }
    }

    /// A host-visible buffer of `size` bytes, mapped.
    fn readback(&self, size: u64) -> R<(vk::Buffer, vk::DeviceMemory, *mut u8)> {
        unsafe {
            let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC;
            let b = vkr("buffer", self.dev.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage), None))?;
            let req = self.dev.get_buffer_memory_requirements(b);
            let t = self.type_index(req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT).ok_or("no host-visible type")?;
            let m = vkr("alloc", self.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(t), None))?;
            vkr("bind", self.dev.bind_buffer_memory(b, m, 0))?;
            let p = vkr("map", self.dev.map_memory(m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast();
            Ok((b, m, p))
        }
    }
}

/// A pagefile section shown at two fixed addresses, as the HLE maps title views.
struct Section {
    handle: HANDLE,
    views: Vec<usize>,
}

impl Section {
    fn new(len: usize, at: &[usize]) -> R<Section> {
        unsafe {
            let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_COMMIT, (len as u64 >> 32) as u32, len as u32, std::ptr::null());
            if handle.is_null() {
                return Err(format!("CreateFileMappingW: error {}", GetLastError()));
            }
            let mut s = Section { handle, views: vec![] };
            for &a in at {
                let p = VirtualAlloc2(GetCurrentProcess(), a as *const c_void, len, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
                if p as usize != a {
                    return Err(format!("placeholder at {a:#x}: got {p:?}, error {}", GetLastError()));
                }
                let v = MapViewOfFile3(handle, GetCurrentProcess(), a as *const c_void, 0, len, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
                if v.Value as usize != a {
                    VirtualFree(a as *mut c_void, 0, MEM_RELEASE);
                    return Err(format!("MapViewOfFile3 at {a:#x}: got {:?}, error {}", v.Value, GetLastError()));
                }
                s.views.push(a);
            }
            Ok(s)
        }
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        unsafe {
            for &a in &self.views {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: a as *mut c_void });
            }
            CloseHandle(self.handle);
        }
    }
}

/// Imports `ptr..ptr+len` as device memory; returns the memory and the type bits the driver offered.
fn import_host(g: &Gpu, ptr: *mut c_void, len: u64, kind: vk::ExternalMemoryHandleTypeFlags, buffer_bits: u32, addr: bool) -> R<(vk::DeviceMemory, u32)> {
    unsafe {
        let mut hp = vk::MemoryHostPointerPropertiesEXT::default();
        // (ash 0.38 has no wrapper for this one: the raw entry point.)
        let r = (g.host.fp().get_memory_host_pointer_properties_ext)(g.dev.handle(), kind, ptr, &mut hp);
        vkr("vkGetMemoryHostPointerPropertiesEXT", r.result())?;
        let bits = hp.memory_type_bits & buffer_bits;
        let t = (0..g.mem.memory_type_count).find(|i| bits & (1 << i) != 0).ok_or_else(|| {
            format!("no common type: host pointer {}, buffer {}", g.describe_types(hp.memory_type_bits), g.describe_types(buffer_bits))
        })?;
        let mut imp = vk::ImportMemoryHostPointerInfoEXT::default().handle_type(kind).host_pointer(ptr);
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let mut ai = vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut imp);
        if addr {
            ai = ai.push_next(&mut flags);
        }
        let m = vkr("vkAllocateMemory (host import)", g.dev.allocate_memory(&ai, None))?;
        Ok((m, hp.memory_type_bits))
    }
}

fn host_buffer(g: &Gpu, len: u64) -> R<vk::Buffer> {
    unsafe {
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut ext), None))
    }
}

fn pattern(i: usize) -> u32 {
    (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x5a5a_0000
}

/// 1. A section view imported as host memory; GPU copy and fill seen by the CPU through the other view.
fn probe_host(g: &Gpu) -> R<()> {
    let s = Section::new(SECTION, &[VIEW_A, VIEW_B])?;
    let len = SECTION as u64;
    let words = SECTION / 4;
    // The CPU writes through view A; view B must show it (same pages).
    let a = VIEW_A as *mut u32;
    let b = VIEW_B as *mut u32;
    unsafe {
        for i in 0..words {
            a.add(i).write_volatile(pattern(i));
        }
        if b.add(12345).read_volatile() != pattern(12345) {
            return Err("view B does not show view A's write".into());
        }
    }
    println!("host: section {} MiB at {VIEW_A:#x} and {VIEW_B:#x}, CPU alias works", SECTION >> 20);
    for kind in [vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT, vk::ExternalMemoryHandleTypeFlags::HOST_MAPPED_FOREIGN_MEMORY_EXT] {
        unsafe {
            let buf = host_buffer(g, len)?;
            let req = g.dev.get_buffer_memory_requirements(buf);
            match import_host(g, VIEW_A as *mut c_void, len, kind, req.memory_type_bits, true) {
                Err(e) => println!("host: import {kind:?} of a section view: FAILED: {e}"),
                Ok((m, bits)) => {
                    println!("host: import {kind:?} of a section view: ok, host-pointer types [{}]", g.describe_types(bits));
                    vkr("bind", g.dev.bind_buffer_memory(buf, m, 0))?;
                    let da = g.dev.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buf));
                    // GPU: copy the first MiB to the second, fill the third with a constant.
                    g.run(|cb| {
                        g.dev.cmd_copy_buffer(cb, buf, buf, &[vk::BufferCopy { src_offset: 0, dst_offset: MIB, size: MIB }]);
                        g.dev.cmd_fill_buffer(cb, buf, 2 * MIB, MIB, 0xC0FF_EE00);
                    })?;
                    let w = (MIB / 4) as usize;
                    let copy_ok = (0..w).all(|i| b.add(w + i).read_volatile() == pattern(i));
                    let fill_ok = (0..w).all(|i| b.add(2 * w + i).read_volatile() == 0xC0FF_EE00);
                    println!("host: device address {da:#x}; GPU copy seen through view B: {copy_ok}; GPU fill seen: {fill_ok}");
                    // Restore for the next handle type.
                    for i in w..3 * w {
                        a.add(i).write_volatile(pattern(i));
                    }
                    g.dev.destroy_buffer(buf, None);
                    g.dev.free_memory(m, None);
                    continue;
                }
            }
            g.dev.destroy_buffer(buf, None);
        }
    }
    // A plain VirtualAlloc'd range at a fixed address, for comparison (no alias possible).
    unsafe {
        let p = windows_sys::Win32::System::Memory::VirtualAlloc(0x22_0000_0000 as *const c_void, SECTION, MEM_RESERVE | windows_sys::Win32::System::Memory::MEM_COMMIT, PAGE_READWRITE);
        if !p.is_null() {
            let buf = host_buffer(g, len)?;
            let req = g.dev.get_buffer_memory_requirements(buf);
            match import_host(g, p, len, vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT, req.memory_type_bits, false) {
                Ok((m, _)) => {
                    println!("host: import of a VirtualAlloc range: ok");
                    g.dev.free_memory(m, None);
                }
                Err(e) => println!("host: import of a VirtualAlloc range: FAILED: {e}"),
            }
            g.dev.destroy_buffer(buf, None);
            VirtualFree(p, 0, MEM_RELEASE);
        }
    }
    drop(s);
    Ok(())
}

fn sparse_buffer(g: &Gpu, size: u64, request: u64) -> Result<vk::Buffer, vk::Result> {
    unsafe {
        let mut cap = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(request);
        let flags = vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY | vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY;
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        g.dev.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage).flags(flags).push_next(&mut cap), None)
    }
}

fn addresses(g: &Gpu, b: vk::Buffer) -> (u64, u64) {
    unsafe {
        let i = vk::BufferDeviceAddressInfo::default().buffer(b);
        (g.dev.get_buffer_opaque_capture_address(&i), g.dev.get_buffer_device_address(&i))
    }
}

/// 2. Which capture addresses sparse buffers accept, and the device addresses they get.
fn probe_capture(g: &Gpu) -> R<()> {
    const WINDOW: u64 = 64 << 30;
    let free = sparse_buffer(g, WINDOW, 0).map_err(|e| format!("sparse buffer without request: {e}"))?;
    let (op, da) = addresses(g, free);
    println!("capture: sparse 64 GiB, no request: opaque {op:#x}, device address {da:#x}");
    unsafe { g.dev.destroy_buffer(free, None) };
    let title = VIEW_A as u64;
    let mut asks: Vec<(String, u64)> = vec![("title address itself".into(), title)];
    for bits in [40u32, 42, 44, 46, 47, 48] {
        asks.push((format!("2^{bits} + title"), (1u64 << bits) + title));
    }
    asks.push(("RADV's request (0xffff_a000_0000_0000 + title)".into(), 0xffff_a000_0000_0000 + title));
    asks.push(("driver's own opaque + 1 TiB".into(), op.wrapping_add(1 << 40)));
    for (what, ask) in asks {
        match sparse_buffer(g, WINDOW, ask) {
            Err(e) => println!("capture: {what} ({ask:#x}): refused: {e}"),
            Ok(b) => {
                let (op, da) = addresses(g, b);
                let rel = da.wrapping_sub(title) as i64;
                println!("capture: {what} ({ask:#x}): opaque {op:#x}, device address {da:#x} (device - title = {rel:#x})");
                // A second window right behind the first, as umem places neighbours.
                match sparse_buffer(g, WINDOW, ask + WINDOW) {
                    Ok(b2) => {
                        let (_, da2) = addresses(g, b2);
                        println!("capture:   neighbour at +64 GiB: device address {da2:#x} (contiguous: {})", da2 == da + WINDOW);
                        unsafe { g.dev.destroy_buffer(b2, None) };
                    }
                    Err(e) => println!("capture:   neighbour at +64 GiB: refused: {e}"),
                }
                unsafe { g.dev.destroy_buffer(b, None) };
            }
        }
    }
    Ok(())
}

/// 3. The imported section bound into a sparse window; the GPU reads it there.
fn probe_sparse_host(g: &Gpu) -> R<()> {
    let s = Section::new(SECTION, &[VIEW_A])?;
    let len = SECTION as u64;
    let a = VIEW_A as *mut u32;
    unsafe {
        for i in 0..SECTION / 4 {
            a.add(i).write_volatile(pattern(i));
        }
        let win = sparse_buffer(g, 1 << 30, 0).map_err(|e| format!("sparse buffer: {e}"))?;
        let req = g.dev.get_buffer_memory_requirements(win);
        println!("sparse-host: sparse buffer alignment {:#x}, types [{}]", req.alignment, g.describe_types(req.memory_type_bits));
        let (m, bits) = match import_host(g, VIEW_A as *mut c_void, len, vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT, req.memory_type_bits, false) {
            Ok(x) => x,
            Err(e) => {
                g.dev.destroy_buffer(win, None);
                return Err(format!("import for sparse: {e}"));
            }
        };
        println!("sparse-host: host types [{}] usable for the sparse buffer", g.describe_types(bits & req.memory_type_bits));
        // Bound at 256 MiB into the window, then the GPU copies it out.
        let at = 256 * MIB;
        let r = g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: at, size: len, memory: m, memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }]);
        match r {
            Err(e) => println!("sparse-host: bind of imported memory: FAILED: {e}"),
            Ok(()) => {
                let (rb, rm, p) = g.readback(MIB)?;
                g.run(|cb| g.dev.cmd_copy_buffer(cb, win, rb, &[vk::BufferCopy { src_offset: at + 4 * MIB, dst_offset: 0, size: MIB }]))?;
                let w = (MIB / 4) as usize;
                let base = (4 * MIB / 4) as usize;
                let ok = (0..w).all(|i| p.cast::<u32>().add(i).read_volatile() == pattern(base + i));
                println!("sparse-host: GPU read of the section through the sparse window: {}", if ok { "matches" } else { "WRONG" });
                // And the other way: GPU fill through the window, CPU reads the section.
                g.run(|cb| g.dev.cmd_fill_buffer(cb, win, at + 8 * MIB, MIB, 0xABCD_1234))?;
                let ok = (0..w).all(|i| a.add((8 * MIB / 4) as usize + i).read_volatile() == 0xABCD_1234);
                println!("sparse-host: GPU fill through the window seen by the CPU at the title address: {ok}");
                g.dev.destroy_buffer(rb, None);
                g.dev.free_memory(rm, None);
            }
        }
        g.dev.destroy_buffer(win, None);
        g.dev.free_memory(m, None);
    }
    drop(s);
    Ok(())
}

/// 4. The cost of 64 KiB sparse binds of device-local memory.
fn probe_bind_cost(g: &Gpu) -> R<()> {
    unsafe {
        let win = sparse_buffer(g, 16 << 30, 0).map_err(|e| format!("sparse buffer: {e}"))?;
        let req = g.dev.get_buffer_memory_requirements(win);
        let t = g.type_index(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or("no device-local type")?;
        let pages = 1024u64;
        let page = req.alignment.max(64 << 10);
        let m = vkr("alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(pages * page).memory_type_index(t), None))?;
        // Scattered window offsets, as views land.
        let off = |i: u64| ((i * 7919) % 200_000) * page;
        let n = 256;
        let t0 = Instant::now();
        for i in 0..n {
            g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: off(i), size: page, memory: m, memory_offset: (i % pages) * page, flags: vk::SparseMemoryBindFlags::empty() }])?;
        }
        let one = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("bind-cost: one {} KiB bind per call + fence wait: {one:.1} us each ({n} binds)", page >> 10);
        for batch in [64u64, 1024] {
            let binds: Vec<_> = (0..batch)
                .map(|i| vk::SparseMemoryBind { resource_offset: off(i + 300_000 / 7), size: page, memory: m, memory_offset: (i % pages) * page, flags: vk::SparseMemoryBindFlags::empty() })
                .collect();
            let t0 = Instant::now();
            g.bind_sparse(win, &binds)?;
            let us = t0.elapsed().as_secs_f64() * 1e6;
            println!("bind-cost: {batch} binds in one call: {us:.0} us ({:.1} us a bind)", us / batch as f64);
        }
        // Unbinding (memory null) as umem's unview does.
        let t0 = Instant::now();
        for i in 0..n {
            g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: off(i), size: page, memory: vk::DeviceMemory::null(), memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }])?;
        }
        println!("bind-cost: one unbind per call + fence wait: {:.1} us each", t0.elapsed().as_secs_f64() * 1e6 / n as f64);
        g.dev.destroy_buffer(win, None);
        g.dev.free_memory(m, None);
    }
    Ok(())
}

/// 5. Device-local memory exported as a Win32 handle: can Windows map it as a section?
fn probe_export(g: &Gpu) -> R<()> {
    unsafe {
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32);
        let buf = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(SECTION as u64).usage(vk::BufferUsageFlags::TRANSFER_DST).push_next(&mut ext), None))?;
        let req = g.dev.get_buffer_memory_requirements(buf);
        for want in [vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE, vk::MemoryPropertyFlags::DEVICE_LOCAL] {
            let Some(t) = g.type_index(req.memory_type_bits, want) else {
                println!("export: no {want:?} type for an exportable buffer");
                continue;
            };
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32);
            let m = vkr("alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(t).push_next(&mut ex), None))?;
            let h = vkr("vkGetMemoryWin32HandleKHR", g.win32.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(m).handle_type(vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32)))?;
            let v = MapViewOfFile(h as HANDLE, FILE_MAP_ALL_ACCESS, 0, 0, 1 << 20);
            if v.Value.is_null() {
                println!("export: {want:?}: handle {h:?}, MapViewOfFile FAILED (error {})", GetLastError());
            } else {
                println!("export: {want:?}: handle {h:?}, MapViewOfFile ok at {:?}", v.Value);
                UnmapViewOfFile(v);
            }
            CloseHandle(h as HANDLE);
            g.dev.free_memory(m, None);
        }
        g.dev.destroy_buffer(buf, None);
    }
    Ok(())
}

/// A plain (not sparse) buffer of `size` bytes that asks for device address `request` (0: none).
fn capture_buffer(g: &Gpu, size: u64, request: u64, handles: vk::ExternalMemoryHandleTypeFlags) -> Result<vk::Buffer, vk::Result> {
    unsafe {
        let mut cap = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(request);
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(handles);
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let mut ci = vk::BufferCreateInfo::default().size(size).usage(usage).flags(vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY).push_next(&mut cap);
        if !handles.is_empty() {
            ci = ci.push_next(&mut ext);
        }
        g.dev.create_buffer(&ci, None)
    }
}

/// Binds `buf` to `m` and reports whether it got device address `want`.
fn bind_report(g: &Gpu, what: &str, buf: vk::Buffer, m: vk::DeviceMemory, want: u64) -> bool {
    unsafe {
        if let Err(e) = g.dev.bind_buffer_memory(buf, m, 0) {
            println!("{what}: bind FAILED: {e}");
            return false;
        }
        let (op, da) = addresses(g, buf);
        let ok = da == want;
        println!("{what}: opaque {op:#x}, device address {da:#x}: {}", if ok { "= title address" } else { "NOT the title address" });
        ok
    }
}

/// 6. What capture addresses plain memory and buffers accept: an arbitrary title address, or only values
/// the driver handed out before (replay). And which memory types a sparse buffer takes when it declares
/// external memory (Win32 export, host import).
fn probe_identity(g: &Gpu) -> R<()> {
    let len = SECTION as u64;
    let none = vk::ExternalMemoryHandleTypeFlags::empty();
    unsafe {
        let probe = vkr("buffer", capture_buffer(g, len, 0, none))?;
        let req = g.dev.get_buffer_memory_requirements(probe);
        g.dev.destroy_buffer(probe, None);
        for want in [vk::MemoryPropertyFlags::DEVICE_LOCAL, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_CACHED] {
            let Some(t) = g.type_index(req.memory_type_bits, want) else { continue };
            let alloc = |ask: u64| {
                let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS | vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY);
                let mut mcap = vk::MemoryOpaqueCaptureAddressAllocateInfo::default().opaque_capture_address(ask);
                g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut flags).push_next(&mut mcap), None)
            };
            let what = format!("identity: type {t} {want:?}");
            let m = vkr("alloc", alloc(0))?;
            let opm = g.dev.get_device_memory_opaque_capture_address(&vk::DeviceMemoryOpaqueCaptureAddressInfo::default().memory(m));
            let b = vkr("buffer", capture_buffer(g, len, 0, none))?;
            vkr("bind", g.dev.bind_buffer_memory(b, m, 0))?;
            let (opb, da) = addresses(g, b);
            println!("{what}: no request: memory opaque {opm:#x}, buffer opaque {opb:#x}, device address {da:#x}");
            g.dev.destroy_buffer(b, None);
            g.dev.free_memory(m, None);
            // Replay of the same values.
            match alloc(opm) {
                Err(e) => println!("{what}: replay of memory opaque {opm:#x}: refused: {e}"),
                Ok(m) => {
                    match capture_buffer(g, len, opb, none) {
                        Err(e) => println!("{what}: replay of buffer opaque {opb:#x}: refused: {e}"),
                        Ok(b) => {
                            bind_report(g, &format!("{what}: replay"), b, m, da);
                            g.dev.destroy_buffer(b, None);
                        }
                    }
                    g.dev.free_memory(m, None);
                }
            }
            // An address the driver never handed out, near its own.
            for ask in [opm + (16 << 30), VIEW_A as u64] {
                match alloc(ask) {
                    Err(e) => println!("{what}: memory at unused {ask:#x}: refused: {e}"),
                    Ok(m) => {
                        let opm2 = g.dev.get_device_memory_opaque_capture_address(&vk::DeviceMemoryOpaqueCaptureAddressInfo::default().memory(m));
                        println!("{what}: memory at unused {ask:#x}: accepted, opaque {opm2:#x}");
                        g.dev.free_memory(m, None);
                    }
                }
            }
        }
        // Sparse buffers that declare external memory: which types can they bind?
        for (name, h) in [("none", none), ("OPAQUE_WIN32", vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32), ("HOST_ALLOCATION", vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT)] {
            let mut cap = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(VIEW_A as u64);
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(h);
            let flags = vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY | vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY;
            let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
            let mut ci = vk::BufferCreateInfo::default().size(1 << 30).usage(usage).flags(flags).push_next(&mut cap);
            if !h.is_empty() {
                ci = ci.push_next(&mut ext);
            }
            match g.dev.create_buffer(&ci, None) {
                Err(e) => println!("identity: sparse buffer at the title address, external {name}: refused: {e}"),
                Ok(b) => {
                    let r = g.dev.get_buffer_memory_requirements(b);
                    let (_, da) = addresses(g, b);
                    println!("identity: sparse buffer at the title address, external {name}: device address {da:#x}, types [{}]", g.describe_types(r.memory_type_bits));
                    g.dev.destroy_buffer(b, None);
                }
            }
        }
    }
    Ok(())
}

/// 7. Memory exported as a Win32 handle and mapped by Windows at two fixed (title) addresses: the Linux
/// model (dma-buf mmap MAP_FIXED). Per memory type: CPU alias, GPU fill seen by the CPU, CPU speed.
fn probe_export_views(g: &Gpu) -> R<()> {
    let len = SECTION as u64;
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    unsafe {
        let probe = vkr("buffer", capture_buffer(g, len, 0, opaque))?;
        let req = g.dev.get_buffer_memory_requirements(probe);
        g.dev.destroy_buffer(probe, None);
        println!("export-views: exportable buffer types [{}]", g.describe_types(req.memory_type_bits));
        for t in 0..g.mem.memory_type_count {
            if req.memory_type_bits & (1 << t) == 0 {
                continue;
            }
            let fl = g.mem.memory_types[t as usize].property_flags;
            let what = format!("export-views: type {t} {fl:?}");
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let ai = vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut ex).push_next(&mut flags);
            let m = match g.dev.allocate_memory(&ai, None) {
                Ok(m) => m,
                Err(e) => {
                    println!("{what}: allocate FAILED: {e}");
                    continue;
                }
            };
            let h = vkr("handle", g.win32.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(m).handle_type(opaque)))? as HANDLE;
            let mut views = vec![];
            for a in [VIEW_A, VIEW_B] {
                let p = VirtualAlloc2(GetCurrentProcess(), a as *const c_void, SECTION, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
                if p as usize != a {
                    println!("{what}: placeholder at {a:#x} failed ({})", GetLastError());
                    continue;
                }
                let v = MapViewOfFile3(h, GetCurrentProcess(), a as *const c_void, 0, SECTION, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
                if v.Value as usize == a {
                    views.push(a);
                } else {
                    println!("{what}: MapViewOfFile3 at {a:#x} FAILED (error {})", GetLastError());
                    VirtualFree(a as *mut c_void, 0, MEM_RELEASE);
                }
            }
            if views.len() == 2 {
                let (a, b) = (VIEW_A as *mut u32, VIEW_B as *const u32);
                let words = SECTION / 4;
                let t0 = Instant::now();
                for i in 0..words {
                    a.add(i).write_volatile(pattern(i));
                }
                let wr = len as f64 / t0.elapsed().as_secs_f64() / 1e9;
                let t0 = Instant::now();
                let mut x = 0u32;
                for i in 0..words {
                    x ^= b.add(i).read_volatile();
                }
                let rd = len as f64 / t0.elapsed().as_secs_f64() / 1e9;
                let alias = b.add(777).read_volatile() == pattern(777);
                let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
                let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
                let buf = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut ext), None))?;
                vkr("bind", g.dev.bind_buffer_memory(buf, m, 0))?;
                g.run(|cb| g.dev.cmd_fill_buffer(cb, buf, 0, MIB, 0x5EED_5EED))?;
                let seen = (0..(MIB / 4) as usize).all(|i| b.add(i).read_volatile() == 0x5EED_5EED);
                println!("{what}: two Windows views ok, CPU alias {alias}, GPU fill seen through view B {seen}; CPU write {wr:.1} GB/s, read {rd:.2} GB/s (x={x:x})");
                g.dev.destroy_buffer(buf, None);
            }
            for a in views {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: a as *mut c_void });
            }
            CloseHandle(h);
            g.dev.free_memory(m, None);
        }
    }
    Ok(())
}

/// 8. The full Linux model without sparse: memory of each kind allocated at the title address (capture
/// address), exported, mapped by Windows at view A and view B, and imported again at view B's address, so the
/// GPU sees the same pages at both title addresses too.
fn probe_alias(g: &Gpu) -> R<()> {
    let len = SECTION as u64;
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
    let mk_buf = || {
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
        unsafe { g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).flags(vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY).push_next(&mut ext), None) }
    };
    unsafe {
        let probe = vkr("buffer", mk_buf())?;
        let req = g.dev.get_buffer_memory_requirements(probe);
        g.dev.destroy_buffer(probe, None);
        for want in [
            vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_CACHED,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ] {
            let Some(t) = (0..g.mem.memory_type_count).find(|&i| req.memory_type_bits & (1 << i) != 0 && g.mem.memory_types[i as usize].property_flags == want | if want.contains(vk::MemoryPropertyFlags::HOST_CACHED) || want.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) { vk::MemoryPropertyFlags::HOST_COHERENT } else { vk::MemoryPropertyFlags::empty() }) else {
                println!("alias: no type {want:?}");
                continue;
            };
            let what = format!("alias: type {t} {:?}", g.mem.memory_types[t as usize].property_flags);
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS | vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY);
            let mut mcap = vk::MemoryOpaqueCaptureAddressAllocateInfo::default().opaque_capture_address(VIEW_A as u64);
            let ai = vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut ex).push_next(&mut flags).push_next(&mut mcap);
            let m = match g.dev.allocate_memory(&ai, None) {
                Ok(m) => m,
                Err(e) => {
                    println!("{what}: exportable memory at view A's address: FAILED: {e}");
                    continue;
                }
            };
            let ba = vkr("buffer", mk_buf())?;
            let at_a = bind_report(g, &format!("{what}: exported memory, buffer"), ba, m, VIEW_A as u64);
            let h = vkr("handle", g.win32.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(m).handle_type(opaque)))? as HANDLE;
            let mut views = vec![];
            for a in [VIEW_A, VIEW_B] {
                let p = VirtualAlloc2(GetCurrentProcess(), a as *const c_void, SECTION, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
                let v = MapViewOfFile3(h, GetCurrentProcess(), a as *const c_void, 0, SECTION, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
                if p as usize == a && v.Value as usize == a {
                    views.push(a);
                } else {
                    println!("{what}: Windows view at {a:#x} FAILED ({})", GetLastError());
                }
            }
            // Second import of the same handle, at view B's address.
            let mut imp = vk::ImportMemoryWin32HandleInfoKHR::default().handle_type(opaque).handle(h as vk::HANDLE);
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS | vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY);
            let mut mcap = vk::MemoryOpaqueCaptureAddressAllocateInfo::default().opaque_capture_address(VIEW_B as u64);
            let ai = vk::MemoryAllocateInfo::default().allocation_size(req.size.max(len)).memory_type_index(t).push_next(&mut imp).push_next(&mut flags).push_next(&mut mcap);
            match g.dev.allocate_memory(&ai, None) {
                Err(e) => println!("{what}: re-import at view B's address: FAILED: {e}"),
                Ok(m2) => {
                    let bb = vkr("buffer", mk_buf())?;
                    let at_b = bind_report(g, &format!("{what}: re-imported memory, buffer"), bb, m2, VIEW_B as u64);
                    if views.len() == 2 {
                        // CPU writes through view A; GPU copies B's buffer (the same pages) into A's buffer at +1 MiB;
                        // the CPU reads that through view B.
                        let a = VIEW_A as *mut u32;
                        for i in 0..(MIB / 4) as usize {
                            a.add(i).write_volatile(pattern(i));
                        }
                        g.run(|cb| g.dev.cmd_copy_buffer(cb, bb, ba, &[vk::BufferCopy { src_offset: 0, dst_offset: MIB, size: MIB }]))?;
                        let w = (MIB / 4) as usize;
                        let ok = (0..w).all(|i| (VIEW_B as *const u32).add(w + i).read_volatile() == pattern(i));
                        println!("{what}: identity A {at_a}, B {at_b}; CPU A -> GPU via B -> GPU via A -> CPU B: {}", if ok { "matches" } else { "WRONG" });
                    }
                    g.dev.destroy_buffer(bb, None);
                    g.dev.free_memory(m2, None);
                }
            }
            for a in views {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: a as *mut c_void });
            }
            CloseHandle(h);
            g.dev.destroy_buffer(ba, None);
            g.dev.free_memory(m, None);
        }
    }
    Ok(())
}

/// 9. The title window as on Linux: CPU-visible memory exported, mapped by Windows at the title address, and
/// the handle imported again under the sparse buffer's memory type (only device-local is offered) and bound
/// into an identity sparse window.
fn probe_window_import(g: &Gpu) -> R<()> {
    let len = SECTION as u64;
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    unsafe {
        let mut cap = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(0x40_0000_0000);
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
        let flags = vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY | vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY;
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let win = vkr("sparse window", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(64 << 30).usage(usage).flags(flags).push_next(&mut cap).push_next(&mut ext), None))?;
        let wreq = g.dev.get_buffer_memory_requirements(win);
        let (_, wda) = addresses(g, win);
        let mut eb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
        let plain = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut eb), None))?;
        let preq = g.dev.get_buffer_memory_requirements(plain);
        g.dev.destroy_buffer(plain, None);
        for t in [4u32, 3, 2] {
            if preq.memory_type_bits & (1 << t) == 0 {
                continue;
            }
            let what = format!("window-import: type {t} {:?}", g.mem.memory_types[t as usize].property_flags);
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
            let m = vkr("alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut ex), None))?;
            let h = vkr("handle", g.win32.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(m).handle_type(opaque)))?;
            for it in (0..g.mem.memory_type_count).filter(|i| wreq.memory_type_bits & (1 << i) != 0) {
                let mut imp = vk::ImportMemoryWin32HandleInfoKHR::default().handle_type(opaque).handle(h);
                match g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(it).push_next(&mut imp), None) {
                    Err(e) => println!("{what}: import as sparse type {it}: FAILED: {e}"),
                    Ok(m2) => {
                        let at = 0x2000_0000u64;
                        match g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: at, size: len, memory: m2, memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }]) {
                            Err(e) => println!("{what}: import as sparse type {it}: ok; bind FAILED: {e}"),
                            Ok(()) => {
                                let mut eb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
                                let direct = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut eb), None))?;
                                vkr("bind", g.dev.bind_buffer_memory(direct, m, 0))?;
                                g.run(|cb| g.dev.cmd_fill_buffer(cb, direct, 0, MIB, 0x7777_0001))?;
                                g.run(|cb| g.dev.cmd_copy_buffer(cb, win, direct, &[vk::BufferCopy { src_offset: at, dst_offset: MIB, size: MIB }]))?;
                                let p = vkr("map", g.dev.map_memory(m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast::<u32>();
                                let ok = (0..(MIB / 4) as usize).all(|i| p.add((MIB / 4) as usize + i).read_volatile() == 0x7777_0001);
                                println!("{what}: import as sparse type {it} and bind into the window (at {:#x}): ok; window reads the pages: {ok}", wda + at);
                                g.dev.unmap_memory(m);
                                g.dev.destroy_buffer(direct, None);
                                g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: at, size: len, memory: vk::DeviceMemory::null(), memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }])?;
                            }
                        }
                        g.dev.free_memory(m2, None);
                    }
                }
            }
            CloseHandle(h as HANDLE);
            g.dev.free_memory(m, None);
        }
        g.dev.destroy_buffer(win, None);
    }
    Ok(())
}

/// A buffer with a device address on fresh memory of a type with `want` (no capture address).
fn addr_buffer(g: &Gpu, size: u64, usage: vk::BufferUsageFlags, want: vk::MemoryPropertyFlags) -> R<(vk::Buffer, vk::DeviceMemory, u64)> {
    unsafe {
        let b = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS), None))?;
        let req = g.dev.get_buffer_memory_requirements(b);
        let t = g.type_index(req.memory_type_bits, want).ok_or("no memory type")?;
        let mut fl = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let m = vkr("alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(t).push_next(&mut fl), None))?;
        vkr("bind", g.dev.bind_buffer_memory(b, m, 0))?;
        let da = g.dev.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(b));
        Ok((b, m, da))
    }
}

/// 10. One storage-buffer descriptor (descriptor buffer, as vkback) whose range covers two allocations placed
/// back to back at title addresses: does a compute shader read across the seam? (Out of spec: a descriptor's
/// range must lie inside one buffer. This asks what the driver does, not what the spec promises.)
fn probe_span(g: &Gpu) -> R<()> {
    const BASE: u64 = 0x50_0000_0000;
    let len = SECTION as u64;
    let words = (len / 4) as u32;
    unsafe {
        // Two cached host allocations at BASE and BASE + len, each owning its addresses through a buffer.
        let mut parts = vec![];
        for k in 0..2u64 {
            let b = vkr("buffer", capture_buffer(g, len, 0, vk::ExternalMemoryHandleTypeFlags::empty()))?;
            let req = g.dev.get_buffer_memory_requirements(b);
            let t = g.type_index(req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_CACHED).ok_or("no cached type")?;
            let mut fl = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS | vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY);
            let mut mc = vk::MemoryOpaqueCaptureAddressAllocateInfo::default().opaque_capture_address(BASE + k * len);
            let m = vkr("alloc at title address", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut fl).push_next(&mut mc), None))?;
            vkr("bind", g.dev.bind_buffer_memory(b, m, 0))?;
            let (_, da) = addresses(g, b);
            if da != BASE + k * len {
                return Err(format!("part {k} at {da:#x}, not {:#x}", BASE + k * len));
            }
            let p = vkr("map", g.dev.map_memory(m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast::<u32>();
            for i in 0..words as usize {
                p.add(i).write(pattern(i + k as usize * words as usize));
            }
            g.dev.unmap_memory(m);
            parts.push((b, m));
        }
        let n: u32 = 4096;
        let (out, out_m, out_da) = addr_buffer(g, u64::from(n) * 4, vk::BufferUsageFlags::STORAGE_BUFFER, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?;
        // Layout, pipeline.
        let bindings = [0u32, 1].map(|i| vk::DescriptorSetLayoutBinding::default().binding(i).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE));
        let sl = vkr("set layout", g.dev.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::DESCRIPTOR_BUFFER_EXT).bindings(&bindings), None))?;
        let pc = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(4)];
        let sls = [sl];
        let pl = vkr("pipeline layout", g.dev.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sls).push_constant_ranges(&pc), None))?;
        let code = include_bytes!(concat!(env!("OUT_DIR"), "/span.spv"));
        let words_spv: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let sm = vkr("module", g.dev.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words_spv), None))?;
        let st = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(sm).name(c"main");
        let ci = vk::ComputePipelineCreateInfo::default().flags(vk::PipelineCreateFlags::DESCRIPTOR_BUFFER_EXT).stage(st).layout(pl);
        let pipe = g.dev.create_compute_pipelines(vk::PipelineCache::null(), &[ci], None).map_err(|(_, e)| format!("pipeline: {e}"))?[0];
        // Descriptor buffer with the two descriptors.
        let size = g.db.get_descriptor_set_layout_size(sl);
        let (dbuf, dmem, dda) = addr_buffer(g, size.max(256), vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?;
        let dp = vkr("map", g.dev.map_memory(dmem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast::<u8>();
        let mut dbp = vk::PhysicalDeviceDescriptorBufferPropertiesEXT::default();
        let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut dbp);
        g.instance.get_physical_device_properties2(g.phys, &mut p2);
        let ssz = dbp.storage_buffer_descriptor_size;
        for (binding, addr, range) in [(0u32, BASE, 2 * len), (1, out_da, u64::from(n) * 4)] {
            let ai = vk::DescriptorAddressInfoEXT::default().address(addr).range(range);
            let gi = vk::DescriptorGetInfoEXT::default().ty(vk::DescriptorType::STORAGE_BUFFER).data(vk::DescriptorDataEXT { p_storage_buffer: &ai });
            let off = g.db.get_descriptor_set_layout_binding_offset(sl, binding) as usize;
            g.db.get_descriptor(&gi, std::slice::from_raw_parts_mut(dp.add(off), ssz));
        }
        for first in [words - 2048, words + 100, 0] {
            g.run(|cb| {
                g.db.cmd_bind_descriptor_buffers(cb, &[vk::DescriptorBufferBindingInfoEXT::default().address(dda).usage(vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT)]);
                g.db.cmd_set_descriptor_buffer_offsets(cb, vk::PipelineBindPoint::COMPUTE, pl, 0, &[0], &[0]);
                g.dev.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipe);
                g.dev.cmd_push_constants(cb, pl, vk::ShaderStageFlags::COMPUTE, 0, &first.to_le_bytes());
                g.dev.cmd_dispatch(cb, n / 64, 1, 1);
            })?;
            let op = vkr("map", g.dev.map_memory(out_m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast::<u32>();
            let bad = (0..n as usize).filter(|&i| op.add(i).read_volatile() != pattern(first as usize + i)).count();
            g.dev.unmap_memory(out_m);
            let what = if first < words && first + n > words { "across the seam" } else if first >= words { "in the second allocation only" } else { "in the first allocation only" };
            println!("span: one descriptor over both allocations, reads {what} (words {first}..{}): {}", first + n, if bad == 0 { "all match".to_string() } else { format!("{bad} WRONG") });
        }
        g.dev.destroy_pipeline(pipe, None);
        g.dev.destroy_shader_module(sm, None);
        g.dev.destroy_pipeline_layout(pl, None);
        g.dev.destroy_descriptor_set_layout(sl, None);
        for (b, m) in [(dbuf, dmem), (out, out_m)].into_iter().chain(parts) {
            g.dev.destroy_buffer(b, None);
            g.dev.free_memory(m, None);
        }
    }
    Ok(())
}

/// Imports `len` bytes at `addr` (a host pointer) as device memory whose capture address is `addr` itself,
/// and a buffer on it; returns them and the buffer's device address.
fn import_at(g: &Gpu, addr: usize, len: u64, usage: vk::BufferUsageFlags) -> R<(vk::Buffer, vk::DeviceMemory, u64)> {
    let host = vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT;
    unsafe {
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(host);
        let b = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS).flags(vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY).push_next(&mut ext), None))?;
        let req = g.dev.get_buffer_memory_requirements(b);
        let mut hp = vk::MemoryHostPointerPropertiesEXT::default();
        vkr("host pointer properties", (g.host.fp().get_memory_host_pointer_properties_ext)(g.dev.handle(), host, addr as *const c_void, &mut hp).result())?;
        let t = (0..g.mem.memory_type_count)
            .filter(|i| hp.memory_type_bits & req.memory_type_bits & (1 << i) != 0)
            .max_by_key(|&i| g.mem.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::HOST_CACHED))
            .ok_or("no common type")?;
        let mut imp = vk::ImportMemoryHostPointerInfoEXT::default().handle_type(host).host_pointer(addr as *mut c_void);
        let mut fl = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS | vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY);
        let mut mc = vk::MemoryOpaqueCaptureAddressAllocateInfo::default().opaque_capture_address(addr as u64);
        let m = match g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut imp).push_next(&mut fl).push_next(&mut mc), None) {
            Ok(m) => m,
            Err(e) => {
                g.dev.destroy_buffer(b, None);
                return Err(format!("import at {addr:#x} with capture address: {e}"));
            }
        };
        vkr("bind", g.dev.bind_buffer_memory(b, m, 0))?;
        let (_, da) = addresses(g, b);
        Ok((b, m, da))
    }
}

/// 11. The page pool as the title uses it: physical pages (a section) shown as 64 KiB views at scattered title
/// addresses, each view made GPU-visible at its own address by a host-pointer import whose capture address is
/// that address (the counterpart of a sparse bind on Linux). Checks identity and aliasing, and times it.
fn probe_pool(g: &Gpu) -> R<()> {
    const PAGE: usize = 64 << 10;
    const BASE: usize = 0x60_0000_0000;
    let pages = 1024usize;
    unsafe {
        // Physical pages: one pagefile section of `pages` pages.
        let h = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_COMMIT, 0, (pages * PAGE) as u32, std::ptr::null());
        if h.is_null() {
            return Err(format!("section: error {}", GetLastError()));
        }
        // Views: page i at a scattered address (every other 64 KiB slot, shuffled), as XMemMapPhysicalPages scatters.
        let slot = |i: usize| BASE + ((i * 7919) % (4 * pages)) * PAGE;
        let mut views = vec![];
        let t0 = Instant::now();
        for i in 0..pages {
            let a = slot(i);
            let p = VirtualAlloc2(GetCurrentProcess(), a as *const c_void, PAGE, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
            let v = MapViewOfFile3(h, GetCurrentProcess(), a as *const c_void, (i * PAGE) as u64, PAGE, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
            if p as usize != a || v.Value as usize != a {
                return Err(format!("view {i} at {a:#x}: error {}", GetLastError()));
            }
            views.push(a);
        }
        let cpu = t0.elapsed();
        // Where the driver puts plain allocations (no capture address), before and during the imports.
        let plain = |when: &str| -> R<()> {
            let (b, m, da) = addr_buffer(g, 16 << 20, vk::BufferUsageFlags::TRANSFER_DST, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            println!("pool: a plain 16 MiB device-local buffer {when}: device address {da:#x}");
            g.dev.destroy_buffer(b, None);
            g.dev.free_memory(m, None);
            Ok(())
        };
        plain("before the imports")?;
        let t0 = Instant::now();
        let mut gpu = vec![];
        let mut refused = vec![];
        for (i, &a) in views.iter().enumerate() {
            match import_at(g, a, PAGE as u64, vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST) {
                Ok((b, m, da)) => {
                    if da != a as u64 {
                        println!("pool: view at {a:#x} got device address {da:#x}: NOT identity");
                    }
                    gpu.push((b, m));
                }
                Err(_) => refused.push(i),
            }
            if i == 8 {
                plain("after 9 imports")?;
            }
        }
        plain("after all imports")?;
        if !refused.is_empty() {
            // Is a refused view's neighbour (the slot just below or above) one already imported?
            let taken: std::collections::HashSet<usize> = (0..pages).filter(|i| !refused.contains(i)).map(&slot).collect();
            let below = refused.iter().filter(|&&i| taken.contains(&(slot(i) - PAGE))).count();
            let above = refused.iter().filter(|&&i| taken.contains(&(slot(i) + PAGE))).count();
            let at2m = refused.iter().filter(|&&i| (slot(i) + PAGE) % (2 << 20) == 0).count();
            println!(
                "pool: {} of {pages} imports refused (first: {:?}); imported neighbour below {below}, above {above}; ending on a 2 MiB boundary {at2m}",
                refused.len(),
                refused.iter().take(8).map(|&i| format!("{:#x}", slot(i))).collect::<Vec<_>>()
            );
        }
        let imp = t0.elapsed();
        println!(
            "pool: {pages} views of 64 KiB at scattered addresses: Windows views {:.1} us each, imports at their own address {:.1} us each ({} made)",
            cpu.as_secs_f64() * 1e6 / pages as f64,
            imp.as_secs_f64() * 1e6 / gpu.len().max(1) as f64,
            gpu.len()
        );
        if !gpu.is_empty() {
            // A second view of physical page 5 at another address, imported too: GPU write through it, CPU read
            // through the first view.
            let alias = BASE + 4 * pages * PAGE + PAGE;
            let p = VirtualAlloc2(GetCurrentProcess(), alias as *const c_void, PAGE, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
            let v = MapViewOfFile3(h, GetCurrentProcess(), alias as *const c_void, (5 * PAGE) as u64, PAGE, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
            if p as usize == alias && v.Value as usize == alias {
                let (b, m, da) = import_at(g, alias, PAGE as u64, vk::BufferUsageFlags::TRANSFER_DST)?;
                g.run(|cb| g.dev.cmd_fill_buffer(cb, b, 0, PAGE as u64, 0xA11A_5005))?;
                let seen = (0..PAGE / 4).all(|i| (views[5] as *const u32).add(i).read_volatile() == 0xA11A_5005);
                println!("pool: alias of page 5 at {alias:#x}: device address {da:#x} (identity {}), GPU write seen through the first view: {seen}", da == alias as u64);
                g.dev.destroy_buffer(b, None);
                g.dev.free_memory(m, None);
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: alias as *mut c_void });
            }
            // Submission cost with all those allocations alive: an empty submit, and one copy.
            let (rb, rm, _) = g.readback(PAGE as u64)?;
            let n = 200;
            let t0 = Instant::now();
            for _ in 0..n {
                g.run(|_| {})?;
            }
            let empty = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            let t0 = Instant::now();
            for i in 0..n {
                let src = gpu[i % gpu.len()].0;
                g.run(|cb| g.dev.cmd_copy_buffer(cb, src, rb, &[vk::BufferCopy { src_offset: 0, dst_offset: 0, size: PAGE as u64 }]))?;
            }
            let copy = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            println!("pool: with {} imported allocations alive: empty submit + wait {empty:.0} us, 64 KiB copy + wait {copy:.0} us", gpu.len());
            g.dev.destroy_buffer(rb, None);
            g.dev.free_memory(rm, None);
        }
        let t0 = Instant::now();
        for (b, m) in gpu {
            g.dev.destroy_buffer(b, None);
            g.dev.free_memory(m, None);
        }
        println!("pool: freeing the imports {:.1} us each", t0.elapsed().as_secs_f64() * 1e6 / pages as f64);
        // One import over a run of views of scattered physical pages (one XMemMapPhysicalPages call).
        let run = 16usize;
        let at = 0x68_0000_0000usize;
        let mut ok = true;
        for k in 0..run {
            let a = at + k * PAGE;
            let p = VirtualAlloc2(GetCurrentProcess(), a as *const c_void, PAGE, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
            let v = MapViewOfFile3(h, GetCurrentProcess(), a as *const c_void, (((k * 37) % pages) * PAGE) as u64, PAGE, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
            ok &= p as usize == a && v.Value as usize == a;
        }
        if ok {
            match import_at(g, at, (run * PAGE) as u64, vk::BufferUsageFlags::TRANSFER_DST) {
                Ok((b, m, da)) => {
                    g.run(|cb| g.dev.cmd_fill_buffer(cb, b, 0, (run * PAGE) as u64, 0x0B0B_0B0B))?;
                    let seen = (0..run).all(|k| ((at + k * PAGE) as *const u32).read_volatile() == 0x0B0B_0B0B);
                    println!("pool: one import over {run} views of scattered physical pages: ok at {da:#x}, GPU fill seen in every view: {seen}");
                    g.dev.destroy_buffer(b, None);
                    g.dev.free_memory(m, None);
                }
                Err(e) => println!("pool: one import over {run} views of scattered physical pages: FAILED: {e}"),
            }
        }
        for k in 0..run {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: (at + k * PAGE) as *mut c_void });
        }
        for a in views {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: a as *mut c_void });
        }
        CloseHandle(h);
    }
    Ok(())
}

/// 12. The granule of capture addresses: two imports of `size` bytes `gap` apart (from a 2 MiB-aligned base).
fn probe_granule(g: &Gpu) -> R<()> {
    const BASE: usize = 0x70_0000_0000;
    unsafe {
        for (size, gap) in [(64usize << 10, 64usize << 10), (64 << 10, 1 << 20), (64 << 10, 2 << 20), (2 << 20, 2 << 20), (1 << 20, 1 << 20), (64 << 10, 4 << 20)] {
            let len = gap + size;
            let p = windows_sys::Win32::System::Memory::VirtualAlloc(BASE as *const c_void, len, MEM_RESERVE | windows_sys::Win32::System::Memory::MEM_COMMIT, PAGE_READWRITE);
            if p as usize != BASE {
                return Err(format!("VirtualAlloc at {BASE:#x}: {}", GetLastError()));
            }
            let a = import_at(g, BASE, size as u64, vk::BufferUsageFlags::TRANSFER_DST);
            let b = import_at(g, BASE + gap, size as u64, vk::BufferUsageFlags::TRANSFER_DST);
            let show = |r: &R<(vk::Buffer, vk::DeviceMemory, u64)>| match r {
                Ok((_, _, da)) => format!("ok at {da:#x}"),
                Err(e) => format!("FAILED ({e})"),
            };
            println!("granule: two {} KiB imports {} KiB apart: first {}, second {}", size >> 10, gap >> 10, show(&a), show(&b));
            for (bf, m, _) in [a, b].into_iter().flatten() {
                g.dev.destroy_buffer(bf, None);
                g.dev.free_memory(m, None);
            }
            VirtualFree(p, 0, MEM_RELEASE);
        }
        // Runs of 64 KiB imports over one 4 MiB range, in several orders: which ones are refused?
        const PAGE: usize = 64 << 10;
        let n = 64usize;
        let orders: [(&str, Vec<usize>); 3] = [
            ("ascending", (0..n).collect()),
            ("descending", (0..n).rev().collect()),
            ("odd then even", (0..n).filter(|i| i % 2 == 1).chain((0..n).filter(|i| i % 2 == 0)).collect()),
        ];
        for (name, order) in orders {
            let p = windows_sys::Win32::System::Memory::VirtualAlloc(BASE as *const c_void, n * PAGE, MEM_RESERVE | windows_sys::Win32::System::Memory::MEM_COMMIT, PAGE_READWRITE);
            if p as usize != BASE {
                return Err(format!("VirtualAlloc: {}", GetLastError()));
            }
            let mut made = vec![];
            let mut refused = vec![];
            for i in order {
                match import_at(g, BASE + i * PAGE, PAGE as u64, vk::BufferUsageFlags::TRANSFER_DST) {
                    Ok(x) => made.push(x),
                    Err(_) => refused.push(i),
                }
            }
            println!("granule: 64 KiB pages 0..{n} of a 4 MiB range, {name}: {} made, refused pages {refused:?}", made.len());
            for (bf, m, _) in made {
                g.dev.destroy_buffer(bf, None);
                g.dev.free_memory(m, None);
            }
            VirtualFree(p, 0, MEM_RELEASE);
        }
    }
    Ok(())
}

/// 13. CPU-visible memory bound into a sparse window although the window's memory requirements offer only the
/// device-local type (out of spec, as `span`): does the driver bind it, and does the GPU read and write it there?
/// Exported memory (types 4, 3, 2) and a host-pointer import of a section view.
fn probe_sparse_any(g: &Gpu) -> R<()> {
    let len = SECTION as u64;
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    unsafe {
        let win = sparse_buffer(g, 64 << 30, 0x40_0000_0000).map_err(|e| format!("sparse window: {e}"))?;
        let (_, wda) = addresses(g, win);
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
        let mut eb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
        let plain = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut eb), None))?;
        let preq = g.dev.get_buffer_memory_requirements(plain);
        g.dev.destroy_buffer(plain, None);
        let check = |what: &str, m: vk::DeviceMemory, cpu: *mut u32| -> R<()> {
            let at = 0x1000_0000u64;
            match g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: at, size: len, memory: m, memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }]) {
                Err(e) => println!("sparse-any: {what}: bind FAILED: {e}"),
                Ok(()) => {
                    for i in 0..(MIB / 4) as usize {
                        cpu.add(i).write_volatile(pattern(i));
                    }
                    let (rb, rm, p) = g.readback(MIB)?;
                    g.run(|cb| {
                        g.dev.cmd_copy_buffer(cb, win, rb, &[vk::BufferCopy { src_offset: at, dst_offset: 0, size: MIB }]);
                        g.dev.cmd_fill_buffer(cb, win, at + 2 * MIB, MIB, 0x5A5A_A5A5);
                    })?;
                    let read = (0..(MIB / 4) as usize).all(|i| p.cast::<u32>().add(i).read_volatile() == pattern(i));
                    let wrote = (0..(MIB / 4) as usize).all(|i| cpu.add((2 * MIB / 4) as usize + i).read_volatile() == 0x5A5A_A5A5);
                    println!("sparse-any: {what}: bound at {:#x}; GPU reads the CPU's bytes there: {read}; CPU sees the GPU's fill: {wrote}", wda + at);
                    g.dev.destroy_buffer(rb, None);
                    g.dev.free_memory(rm, None);
                    g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: at, size: len, memory: vk::DeviceMemory::null(), memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }])?;
                }
            }
            Ok(())
        };
        for t in [4u32, 3, 2] {
            if preq.memory_type_bits & (1 << t) == 0 {
                continue;
            }
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
            let m = vkr("alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut ex), None))?;
            let cpu = vkr("map", g.dev.map_memory(m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))?.cast::<u32>();
            check(&format!("exported type {t} {:?}", g.mem.memory_types[t as usize].property_flags), m, cpu)?;
            g.dev.unmap_memory(m);
            g.dev.free_memory(m, None);
        }
        let s = Section::new(SECTION, &[VIEW_A])?;
        match import_host(g, VIEW_A as *mut c_void, len, vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT, u32::MAX, false) {
            Ok((m, _)) => {
                check("host import of a section view", m, VIEW_A as *mut u32)?;
                g.dev.free_memory(m, None);
            }
            Err(e) => println!("sparse-any: host import: {e}"),
        }
        drop(s);
        g.dev.destroy_buffer(win, None);
    }
    Ok(())
}

/// 14. The title window as umem makes it on Linux (2^37 bytes, `umem::TITLE_ADDRESS_BITS`) at candidate biases,
/// first thing after device creation; then where plain allocations land (they must stay out of it).
fn probe_window(g: &Gpu) -> R<()> {
    const TITLE_BITS: u32 = 37;
    for gib in [32u64, 64, 65, 96] {
        match sparse_buffer(g, gib << 30, 0x40_0000_0000) {
            Ok(b) => {
                println!("window: one sparse buffer of {gib} GiB at 0x40_0000_0000: ok at {:#x}", addresses(g, b).1);
                unsafe { g.dev.destroy_buffer(b, None) };
            }
            Err(e) => println!("window: one sparse buffer of {gib} GiB at 0x40_0000_0000: refused: {e}"),
        }
    }
    {
        let a = sparse_buffer(g, 64 << 30, 0x40_0000_0000);
        let b = sparse_buffer(g, 64 << 30, 0x50_0000_0000);
        let show = |r: &Result<vk::Buffer, vk::Result>| match r {
            Ok(x) => format!("ok at {:#x}", addresses(g, *x).1),
            Err(e) => format!("refused ({e})"),
        };
        println!("window: two 64 GiB windows back to back (2^37 in all) at 0x40_0000_0000: {}, {}", show(&a), show(&b));
        // While they are held: plain allocations of assorted sizes must land outside them.
        let mut inside = 0;
        let mut made = vec![];
        for i in 0..300u64 {
            let size = (64 << 10) << (i % 9);
            let (bf, m, da) = addr_buffer(g, size, vk::BufferUsageFlags::TRANSFER_DST, if i % 2 == 0 { vk::MemoryPropertyFlags::DEVICE_LOCAL } else { vk::MemoryPropertyFlags::HOST_VISIBLE })?;
            if (0x40_0000_0000..0x60_0000_0000).contains(&da) {
                inside += 1;
            }
            made.push((bf, m));
        }
        println!("window: 300 plain allocations (64 KiB..16 MiB) while the windows are held: {inside} inside them");
        unsafe {
            for (bf, m) in made {
                g.dev.destroy_buffer(bf, None);
                g.dev.free_memory(m, None);
            }
            for x in [a, b].into_iter().flatten() {
                g.dev.destroy_buffer(x, None);
            }
        }
    }
    let mut kept = vec![];
    for bias in [0u64, 0x40_0000_0000, 0x80_0000_0000] {
        match sparse_buffer(g, 1 << TITLE_BITS, bias) {
            Ok(b) => {
                let (_, da) = addresses(g, b);
                println!("window: 2^{TITLE_BITS} bytes at bias {bias:#x}: device address {da:#x} ({})", if da == bias { "as asked" } else { "MOVED" });
                if da == bias && bias != 0 && kept.is_empty() {
                    kept.push(b);
                } else {
                    unsafe { g.dev.destroy_buffer(b, None) };
                }
            }
            Err(e) => println!("window: 2^{TITLE_BITS} bytes at bias {bias:#x}: refused: {e}"),
        }
    }
    // With a window held: a few hundred plain allocations of assorted sizes must land outside it.
    let mut inside = 0;
    let mut made = vec![];
    for i in 0..300u64 {
        let size = (64 << 10) << (i % 9);
        let (b, m, da) = addr_buffer(g, size, vk::BufferUsageFlags::TRANSFER_DST, if i % 2 == 0 { vk::MemoryPropertyFlags::DEVICE_LOCAL } else { vk::MemoryPropertyFlags::HOST_VISIBLE })?;
        if kept.iter().any(|_| (0x40_0000_0000..0x40_0000_0000 + (1u64 << TITLE_BITS)).contains(&da)) {
            inside += 1;
        }
        made.push((b, m));
    }
    println!("window: 300 plain allocations (64 KiB..16 MiB) with the window held: {inside} inside it");
    unsafe {
        for (b, m) in made {
            g.dev.destroy_buffer(b, None);
            g.dev.free_memory(m, None);
        }
        for b in kept {
            g.dev.destroy_buffer(b, None);
        }
    }
    Ok(())
}

/// 15. How many 64 KiB views Windows maps of exported memory (umem's view grid): per memory type, allocations
/// of 64 MiB mapped page by page into placeholders until a view is refused (or 16 allocations, 16k views).
fn probe_view_count(g: &Gpu) -> R<()> {
    const PAGE: usize = 64 << 10;
    const ALLOC: usize = 64 << 20;
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    unsafe {
        for t in [4u32, 3, 2] {
            let base = 0x30_0000_0000usize + t as usize * 0x2_0000_0000;
            let total = 16 * ALLOC;
            let res = VirtualAlloc2(GetCurrentProcess(), base as *const c_void, total, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0);
            if res as usize != base {
                println!("view-count: type {t}: no placeholder at {base:#x} ({})", GetLastError());
                continue;
            }
            let mut mems = vec![];
            let mut mapped = vec![];
            let mut failed = None;
            let t0 = Instant::now();
            'all: for k in 0..16usize {
                let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
                let m = match g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(ALLOC as u64).memory_type_index(t).push_next(&mut ex), None) {
                    Ok(m) => m,
                    Err(e) => {
                        failed = Some(format!("allocation {k}: {e}"));
                        break;
                    }
                };
                let h = vkr("handle", g.win32.get_memory_win32_handle(&vk::MemoryGetWin32HandleInfoKHR::default().memory(m).handle_type(opaque)))? as HANDLE;
                mems.push((m, h));
                for i in 0..ALLOC / PAGE {
                    let p = base + k * ALLOC + i * PAGE;
                    // split the page off the big placeholder (the last one is what remains)
                    if !(k == 15 && i == ALLOC / PAGE - 1) {
                        VirtualFree(p as *mut c_void, PAGE, MEM_RELEASE | windows_sys::Win32::System::Memory::MEM_PRESERVE_PLACEHOLDER);
                    }
                    let v = MapViewOfFile3(h, GetCurrentProcess(), p as *const c_void, (i * PAGE) as u64, PAGE, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
                    if v.Value as usize != p {
                        failed = Some(format!("view {} (allocation {k}, page {i}): error {}", mapped.len(), GetLastError()));
                        break 'all;
                    }
                    mapped.push(p);
                }
            }
            println!(
                "view-count: type {t} {:?}: {} views of 64 KiB mapped in {:.0} ms; {}",
                g.mem.memory_types[t as usize].property_flags,
                mapped.len(),
                t0.elapsed().as_secs_f64() * 1e3,
                failed.as_deref().unwrap_or("no refusal")
            );
            for p in mapped {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: p as *mut c_void });
            }
            for (m, h) in mems {
                CloseHandle(h);
                g.dev.free_memory(m, None);
            }
            // (the placeholders stay reserved: the probe ends)
        }
    }
    Ok(())
}

/// 16. Where 64 GiB sparse windows may lie: each 64 GiB slot from 0 to 1 TiB asked for on its own, then all
/// of the accepted ones held together (the driver's own replayable range starts at 0xe0_0000_0000).
fn probe_window_range(g: &Gpu) -> R<()> {
    const W: u64 = 64 << 30;
    let mut ok = vec![];
    for k in 0..16u64 {
        let at = k * W;
        match sparse_buffer(g, W, at) {
            Ok(b) => {
                let (_, da) = addresses(g, b);
                ok.push(k);
                println!("window-range: 64 GiB at {at:#x}: ok at {da:#x}");
                unsafe { g.dev.destroy_buffer(b, None) };
            }
            Err(e) => println!("window-range: 64 GiB at {at:#x}: refused ({e})"),
        }
    }
    let mut held = vec![];
    for &k in &ok {
        match sparse_buffer(g, W, k * W) {
            Ok(b) => held.push(b),
            Err(e) => println!("window-range: held together, slot {k} refused ({e})"),
        }
    }
    println!("window-range: {} of {} accepted slots held together", held.len(), ok.len());
    unsafe {
        for b in held {
            g.dev.destroy_buffer(b, None);
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |p: &str| args.is_empty() || args.iter().any(|a| a == p);
    let g = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("winmem-probe: {e}");
            std::process::exit(1);
        }
    };
    let probes: [(&str, fn(&Gpu) -> R<()>); 17] = [
        ("gpu-bw", gpubw::probe_gpu_bw),
        ("window-range", probe_window_range),
        ("view-count", probe_view_count),
        ("window", probe_window),
        ("sparse-any", probe_sparse_any),
        ("granule", probe_granule),
        ("pool", probe_pool),
        ("span", probe_span),
        ("alias", probe_alias),
        ("window-import", probe_window_import),
        ("host", probe_host),
        ("capture", probe_capture),
        ("sparse-host", probe_sparse_host),
        ("bind-cost", probe_bind_cost),
        ("export", probe_export),
        ("identity", probe_identity),
        ("export-views", probe_export_views),
    ];
    for (name, f) in probes {
        if want(name) {
            if let Err(e) = f(&g) {
                println!("{name}: FAILED: {e}");
            }
        }
    }
    unsafe {
        g.dev.destroy_command_pool(g.pool, None);
        g.dev.destroy_device(None);
        g.instance.destroy_instance(None);
    }
    let _ = g.phys;
}
