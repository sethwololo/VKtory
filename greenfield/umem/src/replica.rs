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
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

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
    static B: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        let default = if cfg!(windows) { 6144 } else { 0 };
        match std::env::var("UMEM_REPLICA_MB") {
            Err(_) => default << 20,
            Ok(v) => v.trim().parse::<u64>().unwrap_or_else(|_| {
                // Rule 2: a value that does not parse stops the start.
                eprintln!("umem: UMEM_REPLICA_MB={v:?} is not a number of MiB");
                crate::os::exit_failure()
            }) << 20,
        }
    })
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
    /// Backing pages (chunk, 64 KiB offset in it) with a replica, and those that went back after a CPU touch (not
    /// promoted again; see `Memory::replica_take`).
    pub(crate) by_backing: HashMap<(u32, u64), Page>,
    pub(crate) returned: HashSet<(u32, u64)>,
    /// Taken for promotion (`replica_take`), with every view (title address, CPU-mapped) at that time.
    pub(crate) promoting: HashMap<(u32, u64), Vec<(usize, bool)>>,
    /// Counters: pages promoted, returned, refused at commit (views changed, coherent, no budget), synced reads.
    pub(crate) counts: [u64; 4],
}

impl Replicas {
    pub(crate) fn new(ty: Option<u32>, budget: u64) -> Replicas {
        Replicas { ty: ty.filter(|_| budget > 0), budget, blocks: vec![], free: vec![], used: 0, over_budget: 0,
            by_backing: HashMap::new(), returned: HashSet::new(), promoting: HashMap::new(), counts: [0; 4] }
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

/// Whether any page has had a replica: until then the hot paths (`replicated_in`, `bind_mapping`) take no lock.
pub(crate) static ANY: AtomicBool = AtomicBool::new(false);

/// Title pages vkback saw bound for GPU writes (`Memory::replica_propose`): new ones waiting for `replica_take`, and
/// every one proposed so far (so a page is proposed once). A lock of its own: proposing runs per descriptor write on
/// the renderer thread and must not wait for the state lock the title's mapping threads hold.
static PROPOSED: Mutex<(BTreeSet<usize>, Option<HashSet<usize>>)> = Mutex::new((BTreeSet::new(), None));

/// Held through a copy back and its wait (`Memory::copy_back`). Order: this, then the gate, then the state lock.
static RETURNING: Mutex<()> = Mutex::new(());

/// A candidate handed to the PE side (`Memory::replica_take`): the page and every view of its backing page (title
/// address, CPU-mapped).
pub struct Candidate {
    pub page: usize,
    pub views: Vec<(usize, bool)>,
}

impl crate::Memory {
    /// vkback: `[at, at + len)` is bound where the GPU may write it (an unordered view). Its 64 KiB pages become
    /// candidates for a replica, once each.
    pub fn replica_propose(&self, at: usize, len: u64) {
        if len == 0 || budget() == 0 {
            return;
        }
        let mut p = PROPOSED.lock().unwrap_or_else(|e| e.into_inner());
        let (pending, ever) = &mut *p;
        let ever = ever.get_or_insert_with(HashSet::new);
        let mut a = at / PAGE as usize * PAGE as usize;
        while a < at + len as usize {
            if ever.insert(a) {
                pending.insert(a);
            }
            a += PAGE as usize;
        }
    }

    /// The backing page of title page `at` (64 KiB aligned): (chunk, offset), if one mapping covers all of it.
    fn backing_page(st: &crate::State, at: usize) -> Option<(u32, u64)> {
        let (&ms, m) = st.maps.range(..=at).next_back()?;
        (at + PAGE as usize <= ms + m.len as usize).then(|| (m.chunk, m.chunk_off + (at - ms) as u64)).filter(|k| k.1.is_multiple_of(PAGE))
    }

    /// Every view (title address, CPU-mapped) of each of `keys`, in one pass over the mappings.
    fn views_of(st: &crate::State, keys: &HashSet<(u32, u64)>) -> HashMap<(u32, u64), Vec<(usize, bool)>> {
        let mut out: HashMap<(u32, u64), Vec<(usize, bool)>> = HashMap::new();
        let chunks: HashSet<u32> = keys.iter().map(|k| k.0).collect();
        for (&ms, m) in st.maps.iter().filter(|(_, m)| chunks.contains(&m.chunk)) {
            let mut off = m.chunk_off.next_multiple_of(PAGE);
            while off + PAGE <= m.chunk_off + m.len {
                if keys.contains(&(m.chunk, off)) {
                    out.entry((m.chunk, off)).or_default().push((ms + (off - m.chunk_off) as usize, m.cpu));
                }
                off += PAGE;
            }
        }
        out
    }

    /// Up to `max` proposed pages that can get a replica now, each with every view of its backing page; they are
    /// marked as being promoted until `replica_commit`. Skipped: pages not mapped whole by one mapping, backing pages
    /// with a replica or one that went back, views not on the 64 KiB grid.
    pub fn replica_take(&self, max: usize) -> Vec<Candidate> {
        let pending: Vec<usize> = {
            let mut p = PROPOSED.lock().unwrap_or_else(|e| e.into_inner());
            let take: Vec<usize> = p.0.iter().copied().take(max).collect();
            for a in &take {
                p.0.remove(a);
            }
            take
        };
        if pending.is_empty() {
            return vec![];
        }
        let mut st = crate::lockwait::lock(&self.state).unwrap();
        if !st.replicas.on() {
            return vec![];
        }
        let mut keys: HashMap<(u32, u64), usize> = HashMap::new();
        for a in pending {
            let Some(k) = Self::backing_page(&st, a) else { continue };
            let r = &st.replicas;
            if !r.by_backing.contains_key(&k) && !r.returned.contains(&k) && !r.promoting.contains_key(&k) {
                keys.entry(k).or_insert(a);
            }
        }
        let set: HashSet<(u32, u64)> = keys.keys().copied().collect();
        let views = Self::views_of(&st, &set);
        let mut out = vec![];
        for (k, page) in keys {
            let Some(v) = views.get(&k) else { continue };
            if v.iter().any(|&(a, _)| !a.is_multiple_of(PAGE as usize)) {
                continue;
            }
            st.replicas.promoting.insert(k, v.clone());
            out.push(Candidate { page, views: v.clone() });
        }
        out
    }

    /// Promotes the taken pages in `accept` (the PE side made their CPU views `PAGE_NOACCESS` first) and drops the
    /// others it took: for each, a replica page, the copy master -> replica after the reader's submitted work, and
    /// every view of the backing page bound to the replica, in one flush. Returns the accepted pages that were not
    /// promoted (their views changed since `replica_take`, or no budget): the PE side gives their CPU views back.
    pub fn replica_commit(&self, accept: &[usize]) -> Vec<usize> {
        let _gate = self.gate.write().unwrap_or_else(|e| e.into_inner());
        let mut st = crate::lockwait::lock(&self.state).unwrap();
        let taken = std::mem::take(&mut st.replicas.promoting);
        let mut failed = vec![];
        let want: HashSet<(u32, u64)> = accept.iter().filter_map(|&a| Self::backing_page(&st, a)).collect();
        let now = Self::views_of(&st, &want);
        for &a in accept {
            let Some(k) = Self::backing_page(&st, a) else { failed.push(a); continue };
            let (Some(before), Some(views)) = (taken.get(&k), now.get(&k)) else { failed.push(a); continue };
            if before != views {
                st.replicas.counts[2] += 1;
                failed.push(a);
                continue;
            }
            // SAFETY: the device is ours; the page is new.
            let Some(p) = (unsafe { st.replicas.alloc(&self.device) }) else { st.replicas.counts[2] += 1; failed.push(a); continue };
            let src = st.chunks[&k.0].buffer;
            let (rb, roff) = st.replicas.buffer(p);
            let (rm, rmoff) = st.replicas.memory(p);
            st.pending_copies.push(Copy { src, src_off: k.1, dst: rb, dst_off: roff, len: PAGE });
            for &(v, _) in views {
                if let Err(e) = self.queue_bind(&mut st, v, PAGE, rm, rmoff) {
                    crate::loud::fail("umem: a replica's bind not queued", || format!("view {v:#x}: {e:?}"));
                }
            }
            st.replicas.by_backing.insert(k, p);
            st.replicas.counts[0] += 1;
            ANY.store(true, Ordering::Release);
        }
        self.flush_binds(&mut st);
        drop(st);
        self.send(true);
        failed
    }

    /// The title pages of `[at, at + len)` whose backing page has a replica (a new view of one: the PE side makes
    /// its CPU access go).
    pub fn replicated_in(&self, at: usize, len: u64) -> Vec<usize> {
        if !ANY.load(Ordering::Acquire) {
            return vec![];
        }
        let st = crate::lockwait::lock(&self.state).unwrap();
        let mut out = vec![];
        let mut a = at / PAGE as usize * PAGE as usize;
        while a < at + len as usize {
            if Self::backing_page(&st, a).is_some_and(|k| st.replicas.by_backing.contains_key(&k)) {
                out.push(a);
            }
            a += PAGE as usize;
        }
        out
    }

    /// Copies the replicas of `keys` back into their masters after the reader's submitted work (one flush; with
    /// `rebind` every view of each also goes back to its master and the replica is released). Waits until the copies
    /// ran. Returns the CPU views of the pages handled.
    fn copy_back(&self, keys: &[(u32, u64)], rebind: bool) -> Vec<usize> {
        // One copy back at a time, its wait included: a second return of the same page would find no replica while the
        // first one's copy still runs, and its caller would give the CPU the master before the bytes are there.
        let _one = RETURNING.lock().unwrap_or_else(|e| e.into_inner());
        let gate = self.gate.write().unwrap_or_else(|e| e.into_inner());
        let mut st = crate::lockwait::lock(&self.state).unwrap();
        let keys: Vec<(u32, u64)> = keys.iter().copied().filter(|k| st.replicas.by_backing.contains_key(k)).collect();
        if keys.is_empty() {
            return vec![];
        }
        let views = Self::views_of(&st, &keys.iter().copied().collect());
        let mut cpu = vec![];
        for k in &keys {
            let p = st.replicas.by_backing[k];
            let (rb, roff) = st.replicas.buffer(p);
            let (dst, mem) = (st.chunks[&k.0].buffer, st.chunks[&k.0].memory);
            st.pending_copies.push(Copy { src: rb, src_off: roff, dst, dst_off: k.1, len: PAGE });
            for &(v, c) in views.get(k).map_or(&[][..], |v| v.as_slice()) {
                if c {
                    cpu.push(v);
                }
                if rebind {
                    if let Err(e) = self.queue_bind(&mut st, v, PAGE, mem, k.1) {
                        crate::loud::fail("umem: a returned page's bind not queued", || format!("view {v:#x}: {e:?}"));
                    }
                }
            }
            if rebind {
                st.replicas.by_backing.remove(k);
                st.replicas.release(p);
                st.replicas.returned.insert(*k);
                st.replicas.counts[1] += 1;
            } else {
                st.replicas.counts[3] += 1;
            }
        }
        self.flush_binds(&mut st);
        let n = self.last_flush();
        drop(st);
        self.send(true);
        drop(gate);
        let tl = crate::lockwait::lock(&self.copier).unwrap().as_ref().map(|c| c.tl);
        if let Some(tl) = tl {
            let (s, v) = ([tl], [n]);
            // SAFETY: our own timeline; the flush that signals `n` is on the queue (`send` returned).
            if let Err(e) = unsafe { self.device.wait_semaphores(&vk::SemaphoreWaitInfo::default().semaphores(&s).values(&v), u64::MAX) } {
                crate::loud::fail("umem: waiting for a replica's copy back failed", || format!("flush {n}: {e}"));
            }
        }
        cpu
    }

    /// The page at title address `at` goes back to its master (a CPU touch): its bytes copied back, every view bound
    /// to the master again, the replica released; not promoted again. Returns the CPU views of its backing page (the
    /// PE side gives them their access back). Empty: it had no replica (another thread returned it).
    pub fn replica_return(&self, at: usize) -> Vec<usize> {
        let k = {
            let mut st = crate::lockwait::lock(&self.state).unwrap();
            let Some(k) = Self::backing_page(&st, at / PAGE as usize * PAGE as usize) else { return vec![] };
            // Touched between `replica_take` and `replica_commit` (its views lost their access, it has no replica yet):
            // it is not promoted (`replica_commit` finds it gone) and its views get their access back now.
            if let Some(views) = st.replicas.promoting.remove(&k) {
                st.replicas.returned.insert(k);
                st.replicas.counts[1] += 1;
                return views.into_iter().filter(|v| v.1).map(|v| v.0).collect();
            }
            k
        };
        self.copy_back(&[k], true)
    }

    /// Candidates taken that did not fit the caller's answer: not promoting any more, and proposed again.
    pub fn replica_requeue(&self, pages: &[usize]) {
        {
            let mut st = crate::lockwait::lock(&self.state).unwrap();
            for &a in pages {
                if let Some(k) = Self::backing_page(&st, a) {
                    st.replicas.promoting.remove(&k);
                }
            }
        }
        PROPOSED.lock().unwrap_or_else(|e| e.into_inner()).0.extend(pages.iter().copied());
    }

    /// `out.len()` bytes at title address `at` as the GPU left them, for our own CPU reads of a range with replicas
    /// (vkback `peek_small`, `read_self`): the replicas are copied into their masters (they stay replicas) and the
    /// bytes read from the masters. False: no replica in the range (read it as before).
    pub fn read_synced(&self, at: usize, out: &mut [u8]) -> bool {
        let pages = self.replicated_in(at, out.len() as u64);
        if pages.is_empty() {
            return false;
        }
        let keys: Vec<(u32, u64)> = {
            let st = crate::lockwait::lock(&self.state).unwrap();
            pages.iter().filter_map(|&a| Self::backing_page(&st, a)).collect()
        };
        self.copy_back(&keys, false);
        if let Err(e) = self.read_backing(at, out) {
            crate::loud::fail("umem: a synced read of a replicated page failed", || format!("{at:#x}+{:#x}: {e:?}", out.len()));
        }
        true
    }

    /// A chunk range is freed: its replicas go with it (the unbinds of its views were queued before, `free_piece`).
    pub(crate) fn replicas_freed(st: &mut crate::State, chunk: u32, off: u64, len: u64) {
        if !ANY.load(Ordering::Acquire) {
            return;
        }
        let gone: Vec<(u32, u64)> = st.replicas.by_backing.keys().copied().filter(|&(c, o)| c == chunk && o >= off && o < off + len).collect();
        for k in gone {
            let p = st.replicas.by_backing.remove(&k).unwrap();
            st.replicas.release(p);
        }
        st.replicas.returned.retain(|&(c, o)| !(c == chunk && o >= off && o < off + len));
    }

    /// `queue_bind` of a new mapping `[start, start + len)` of chunk bytes from `chunk_off`, its pages with a
    /// replica bound to the replica.
    pub(crate) fn bind_mapping(&self, st: &mut crate::State, start: usize, len: u64, chunk: u32, chunk_off: u64) -> crate::Result<()> {
        let mem = st.chunks[&chunk].memory;
        if !ANY.load(Ordering::Acquire) || st.replicas.by_backing.is_empty() {
            return self.queue_bind(st, start, len, mem, chunk_off);
        }
        let rep = |st: &crate::State, s: u64| {
            let off = chunk_off + s;
            (off.is_multiple_of(PAGE) && s + PAGE <= len).then(|| st.replicas.by_backing.get(&(chunk, off)).copied()).flatten()
        };
        // Runs of master bytes, and each replica page on its own.
        let mut s = 0u64;
        while s < len {
            if let Some(p) = rep(st, s) {
                let (rm, rmoff) = st.replicas.memory(p);
                self.queue_bind(st, start + s as usize, PAGE, rm, rmoff)?;
                s += PAGE;
                continue;
            }
            let mut e = ((chunk_off + s) / PAGE + 1) * PAGE - chunk_off;
            while e < len && rep(st, e).is_none() {
                e += PAGE;
            }
            let e = e.min(len);
            self.queue_bind(st, start + s as usize, e - s, mem, chunk_off + s)?;
            s = e;
        }
        Ok(())
    }

    /// The umem line's replica part: pages with a replica (MiB), promoted, returned, refused, synced reads, asked past
    /// the budget. None: replicas off.
    pub fn replica_line(&self) -> Option<String> {
        let st = crate::lockwait::lock(&self.state).unwrap();
        let r = &st.replicas;
        r.on().then(|| format!("replicas: {} pages ({} MiB), promoted {}, returned {}, refused {}, synced reads {}, past the budget {}",
            r.by_backing.len(), r.used >> 20, r.counts[0], r.counts[1], r.counts[2], r.counts[3], r.over_budget))
    }
}
