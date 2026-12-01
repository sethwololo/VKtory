//! VRAM replicas of title pages (docs/TASKS.md "VRAM replicas for title memory", decided 2026-12-01).
//!
//! Why: on Windows every title chunk is exported (its CPU views are `MapViewOfFile3` views of the exported
//! handle), and on NVIDIA any exported allocation runs at 21-27 GB/s for the GPU against 199 GB/s for
//! unexported VRAM (winmem-probe `gpu-bw`; learnings windows-nvidia.md). A replica is a 64 KiB page of
//! unexported device-local VRAM that the title window binds instead of the page's chunk, while the chunk
//! (the master) stays at the title address for the CPU. upstream's design: memory-placement.md "Refinement".
//!
//! This file holds the two pieces the mechanism stands on:
//! - [`Replicas`]: the pages, carved from 256 MiB blocks, within a budget (`UMEM_REPLICA_MB`);
//! - [`Copier`]: GPU copies between masters and replicas, recorded and submitted on umem's sparse queue as
//!   part of a bind flush (binds.rs `send`): the copies of a flush wait for what the flush waits for and
//!   signal the copier's timeline, and the flush's binds wait for that. So a bind that points the window at a
//!   replica never runs before the replica holds the bytes, and the reader's work after the flush (it waits
//!   for the flush, `bind_wait`) sees them.
use ash::vk;
use std::collections::VecDeque;

/// Bytes of a replica page (umem's view grid on Windows, and the sparse binding granule).
pub(crate) const PAGE: u64 = 64 << 10;
/// Bytes of a replica block (one vkAllocateMemory).
const BLOCK: u64 = 256 << 20;
const PAGES_PER_BLOCK: u32 = (BLOCK / PAGE) as u32;

/// `UMEM_REPLICA_MB`: the budget of VRAM replicas in MiB (option; default 6144 on Windows, 0 elsewhere; 0 =
/// no replicas). Owner: the Windows + NVIDIA port. Reason: exported title memory runs at PCIe speed on NVIDIA
/// (above); the budget leaves room on a 24 GB card for vkback's arena (~6.3 GB) and the title's own VRAM
/// chunks (~2.3 GB). Read once. Kept: the budget is a per-card choice.
pub(crate) fn budget() -> u64 {
    let default = if cfg!(windows) { 6144 } else { 0 };
    std::env::var("UMEM_REPLICA_MB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(default) << 20
}

/// A replica page: its block and its page in the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Page {
    pub(crate) block: u32,
    pub(crate) index: u32,
}

/// The replica pages: blocks of unexported device-local VRAM, each with a buffer for the copies.
pub(crate) struct Replicas {
    /// Device-local memory type without CPU access (None: no replicas on this device).
    ty: Option<u32>,
    budget: u64,
    blocks: Vec<(vk::DeviceMemory, vk::Buffer)>,
    free: Vec<Page>,
    /// Bytes of pages given out.
    pub(crate) used: u64,
    /// Pages asked for past the budget (they stay in their chunks).
    pub(crate) over_budget: u64,
}

impl Replicas {
    pub(crate) fn new(ty: Option<u32>, budget: u64) -> Replicas {
        Replicas { ty: ty.filter(|_| budget > 0), budget, blocks: vec![], free: vec![], used: 0, over_budget: 0 }
    }

    pub(crate) fn on(&self) -> bool {
        self.ty.is_some()
    }

    /// A free page, making a block if none is free and the budget allows. None: off, over the budget
    /// (counted) or out of VRAM.
    pub(crate) unsafe fn alloc(&mut self, dev: &ash::Device) -> Option<Page> {
        let ty = self.ty?;
        if self.used + PAGE > self.budget {
            self.over_budget += 1;
            return None;
        }
        if self.free.is_empty() {
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let memory = dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(BLOCK).memory_type_index(ty).push_next(&mut flags), None).ok()?;
            use vk::BufferUsageFlags as U;
            let Ok(buffer) = dev.create_buffer(&vk::BufferCreateInfo::default().size(BLOCK).usage(U::TRANSFER_SRC | U::TRANSFER_DST), None) else {
                dev.free_memory(memory, None);
                return None;
            };
            if dev.bind_buffer_memory(buffer, memory, 0).is_err() {
                dev.destroy_buffer(buffer, None);
                dev.free_memory(memory, None);
                return None;
            }
            let block = self.blocks.len() as u32;
            self.blocks.push((memory, buffer));
            self.free.extend((0..PAGES_PER_BLOCK).rev().map(|index| Page { block, index }));
        }
        let p = self.free.pop()?;
        self.used += PAGE;
        Some(p)
    }

    /// Gives a page back. The caller made sure no bind points at it any more and the GPU is past its use
    /// (the page is released when the flush that unbinds it is prepared, and the next user's binds come in a later
    /// flush, which waits for that one).
    pub(crate) fn release(&mut self, p: Page) {
        self.used -= PAGE;
        self.free.push(p);
    }

    /// The page's memory and offset (what the title window binds).
    pub(crate) fn memory(&self, p: Page) -> (vk::DeviceMemory, u64) {
        (self.blocks[p.block as usize].0, u64::from(p.index) * PAGE)
    }

    /// The page's buffer and offset (for copies).
    pub(crate) fn buffer(&self, p: Page) -> (vk::Buffer, u64) {
        (self.blocks[p.block as usize].1, u64::from(p.index) * PAGE)
    }

    pub(crate) unsafe fn destroy(&mut self, dev: &ash::Device) {
        for (m, b) in self.blocks.drain(..) {
            dev.destroy_buffer(b, None);
            dev.free_memory(m, None);
        }
        self.free.clear();
    }
}

/// One copy of a flush: `len` bytes from `src` at `src_off` to `dst` at `dst_off`.
#[derive(Clone, Copy)]
pub(crate) struct Copy {
    pub(crate) src: vk::Buffer,
    pub(crate) src_off: u64,
    pub(crate) dst: vk::Buffer,
    pub(crate) dst_off: u64,
    pub(crate) len: u64,
}

/// Records and submits the copies of bind flushes on umem's sparse queue (used under binds.rs `sending`).
pub(crate) struct Copier {
    pool: vk::CommandPool,
    /// Signalled with a flush's number once its copies ran; the flush's binds wait for it.
    pub(crate) tl: vk::Semaphore,
    /// Command buffers in flight, with the value that frees them.
    inflight: VecDeque<(u64, vk::CommandBuffer)>,
}

// SAFETY: plain Vulkan handles, used by one thread at a time (binds.rs `sending`).
unsafe impl Send for Copier {}

impl Copier {
    pub(crate) unsafe fn new(dev: &ash::Device, family: u32) -> Result<Copier, vk::Result> {
        let pool = dev.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
        let mut tli = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE).initial_value(0);
        let tl = match dev.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut tli), None) {
            Ok(s) => s,
            Err(e) => {
                dev.destroy_command_pool(pool, None);
                return Err(e);
            }
        };
        Ok(Copier { pool, tl, inflight: VecDeque::new() })
    }

    /// Submits `copies` on `queue` after `waits` (the flush's own waits), signalling [`Self::tl`] with `n`.
    pub(crate) unsafe fn submit(&mut self, dev: &ash::Device, queue: vk::Queue, copies: &[Copy], waits: &[vk::Semaphore], wvals: &[u64], n: u64) -> Result<(), vk::Result> {
        // A command buffer whose copies ran is reused.
        let done = dev.get_semaphore_counter_value(self.tl).unwrap_or(0);
        let cb = match self.inflight.front() {
            Some(&(v, cb)) if v <= done => {
                self.inflight.pop_front();
                dev.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())?;
                cb
            }
            _ => dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1))?[0],
        };
        dev.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
        for c in copies {
            dev.cmd_copy_buffer(cb, c.src, c.dst, &[vk::BufferCopy { src_offset: c.src_off, dst_offset: c.dst_off, size: c.len }]);
        }
        dev.end_command_buffer(cb)?;
        let stages = vec![vk::PipelineStageFlags::ALL_COMMANDS; waits.len()];
        let (sig, svals) = ([self.tl], [n]);
        let mut tsi = vk::TimelineSemaphoreSubmitInfo::default().wait_semaphore_values(wvals).signal_semaphore_values(&svals);
        let cbs = [cb];
        let si = vk::SubmitInfo::default().command_buffers(&cbs).wait_semaphores(waits).wait_dst_stage_mask(&stages).signal_semaphores(&sig).push_next(&mut tsi);
        let r = dev.queue_submit(queue, &[si], vk::Fence::null());
        self.inflight.push_back((n, cb));
        r
    }

    pub(crate) unsafe fn destroy(&mut self, dev: &ash::Device) {
        dev.destroy_command_pool(self.pool, None);
        dev.destroy_semaphore(self.tl, None);
    }
}
