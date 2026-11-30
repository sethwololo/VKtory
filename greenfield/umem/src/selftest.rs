//! Windows: the start-up check of what umem relies on there and the Vulkan spec does not promise
//! (ROADMAP "Title memory on Windows"; winmem-probe `sparse-any`, `window`, `span`; learnings windows-nvidia.md).
//! A driver that behaves otherwise stops umem at once with a clear error instead of a run that reads wrong.
//!
//! 1. The title windows are made first (before the renderer allocates anything, so the driver cannot place its
//!    own mappings there), at the bias asked for, and back to back: the title-window view that crosses their
//!    seam is one descriptor over both (out of spec; it reads correctly on NVIDIA 621.40, `span`).
//! 2. CPU-visible memory bound into a window: the windows' memory requirements offer only device-local memory,
//!    yet title memory is exported cached RAM, write-combined RAM or resizable-BAR VRAM. Checked once: 64 KiB of
//!    cached RAM bound at the last title page, the CPU's bytes read back by a GPU copy out of the window.
//!
//! Not checked here: the descriptor read across the seam itself (it needs a shader; vkback's start does).

use crate::{Error, Kind, Memory, Result, TITLE_ADDRESS_BITS, WIN_SIZE};
use ash::vk;

const PAGE: u64 = 64 << 10;

impl Memory {
    pub(crate) fn self_test(&self) -> Result<()> {
        let (_, da0) = self.title_window().ok_or_else(|| Error::Setup("self-test: the title windows were not made".into()))?;
        if da0 != crate::BIAS_REQUEST {
            return Err(Error::Setup(format!("self-test: the title window is at {da0:#x}, not at the bias asked for {:#x}", crate::BIAS_REQUEST)));
        }
        let windows: Vec<(vk::Buffer, u64)> = {
            let st = self.lock_state();
            (0..(1u64 << TITLE_ADDRESS_BITS) / WIN_SIZE).map(|i| st.windows.get(&i).map(|w| (w.buffer, w.da))).collect::<Option<_>>()
        }
        .ok_or_else(|| Error::Setup("self-test: a title window is missing".into()))?;
        for (i, w) in windows.iter().enumerate() {
            if w.1 != da0 + i as u64 * WIN_SIZE {
                return Err(Error::Setup(format!("self-test: title window {i} at {:#x}, not right after the one before it", w.1)));
            }
        }
        // SAFETY: our own device, idle (nothing else uses it yet); every object made here is freed here.
        unsafe { self.self_test_bind(*windows.last().unwrap()) }
    }

    unsafe fn self_test_bind(&self, (window, _): (vk::Buffer, u64)) -> Result<()> {
        let d = &self.device;
        let raw = unsafe { self.make_chunk(Kind::GttCached, PAGE)? };
        let at = WIN_SIZE - PAGE;
        let mut out = Ok(());
        let fence = unsafe { d.create_fence(&vk::FenceCreateInfo::default(), None)? };
        let bind = |memory: vk::DeviceMemory| -> Result<()> {
            let b = [vk::SparseMemoryBind { resource_offset: at, size: PAGE, memory, memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }];
            let bb = [vk::SparseBufferMemoryBindInfo::default().buffer(window).binds(&b)];
            unsafe {
                d.reset_fences(&[fence])?;
                d.queue_bind_sparse(self.sparse_queue, &[vk::BindSparseInfo::default().buffer_binds(&bb)], fence)?;
                d.wait_for_fences(&[fence], true, u64::MAX)?;
            }
            Ok(())
        };
        let pattern = |i: usize| (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x0ddc_0ffe;
        let result = (|| -> Result<()> {
            let p = unsafe { d.map_memory(raw.memory, 0, PAGE, vk::MemoryMapFlags::empty())? }.cast::<u32>();
            for i in 0..(PAGE / 4) as usize {
                unsafe { p.add(i).write_volatile(pattern(i)) };
            }
            unsafe { d.unmap_memory(raw.memory) };
            bind(raw.memory)?;
            let read = unsafe { self.self_test_copy(window, at) }?;
            if read.iter().enumerate().any(|(i, &w)| w != pattern(i)) {
                return Err(Error::Setup("self-test: CPU-visible memory bound into a sparse window does not read back on the GPU (the driver binds it differently: umem cannot run on this driver)".into()));
            }
            Ok(())
        })();
        if let Err(e) = result {
            out = Err(e);
        }
        let _ = bind(vk::DeviceMemory::null());
        unsafe {
            d.destroy_fence(fence, None);
            self.free_raw_chunk(raw);
        }
        out
    }

    /// A GPU copy of `PAGE` bytes at `at` in `window` into host memory, on the renderer's queue family.
    unsafe fn self_test_copy(&self, window: vk::Buffer, at: u64) -> Result<Vec<u32>> {
        let d = &self.device;
        unsafe {
            let queue = d.get_device_queue(self.queue_family, 0);
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(self.queue_family), None)?;
            let rb = d.create_buffer(&vk::BufferCreateInfo::default().size(PAGE).usage(vk::BufferUsageFlags::TRANSFER_DST), None)?;
            let req = d.get_buffer_memory_requirements(rb);
            let mp = self.instance.get_physical_device_memory_properties(self.pdev);
            let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let ty = (0..mp.memory_type_count).find(|&i| req.memory_type_bits & (1 << i) != 0 && mp.memory_types[i as usize].property_flags.contains(want));
            let done = (|| -> Result<Vec<u32>> {
                let ty = ty.ok_or(Error::NoMemoryType(Kind::GttCached))?;
                let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None)?;
                let r = (|| -> Result<Vec<u32>> {
                    d.bind_buffer_memory(rb, mem, 0)?;
                    let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1))?[0];
                    d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default())?;
                    d.cmd_copy_buffer(cb, window, rb, &[vk::BufferCopy { src_offset: at, dst_offset: 0, size: PAGE }]);
                    d.end_command_buffer(cb)?;
                    let fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
                    let cbs = [cb];
                    let s = d.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&cbs)], fence).and_then(|_| d.wait_for_fences(&[fence], true, u64::MAX));
                    d.destroy_fence(fence, None);
                    s?;
                    let p = d.map_memory(mem, 0, PAGE, vk::MemoryMapFlags::empty())?.cast::<u32>();
                    let v = (0..(PAGE / 4) as usize).map(|i| p.add(i).read_volatile()).collect();
                    d.unmap_memory(mem);
                    Ok(v)
                })();
                d.free_memory(mem, None);
                r
            })();
            d.destroy_buffer(rb, None);
            d.destroy_command_pool(pool, None);
            done
        }
    }
}
