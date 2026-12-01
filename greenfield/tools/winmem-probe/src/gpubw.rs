//! 17. `gpu-bw`: how fast the GPU reads and writes each kind of title memory, in a buffer of its own and through a
//! sparse window (as umem binds title memory on Windows). The question (learnings windows-nvidia.md "Where the GPU
//! time goes in the world"): more than half of the title's GPU memory is `GttCached` (host-cached system RAM), and a
//! trivial program writing into it took 116 ms in the world. Copies of 256 MiB to and from a device-local buffer,
//! timed with GPU timestamps, best of three.
use crate::{vkr, Gpu, R, MIB};
use ash::vk;

const LEN: u64 = 256 * MIB;
const AT: u64 = 0x1000_0000;

/// The memory types umem's kinds use on Windows, by their flags (umem `Kind`): VRAM through resizable BAR,
/// host-cached RAM (`GttCached`), write-combined RAM (`GttWriteCombined`), and plain device-local VRAM.
fn kinds(g: &Gpu, bits: u32) -> Vec<(&'static str, u32)> {
    use vk::MemoryPropertyFlags as F;
    let find = |want: F, not: F| (0..g.mem.memory_type_count).find(|&t| bits & (1 << t) != 0 && g.mem.memory_types[t as usize].property_flags.contains(want) && !g.mem.memory_types[t as usize].property_flags.intersects(not));
    let mut out = vec![];
    for (name, want, not) in [
        ("VRAM (device-local, no CPU access)", F::DEVICE_LOCAL, F::HOST_VISIBLE),
        ("VRAM (resizable BAR, umem Vram)", F::DEVICE_LOCAL | F::HOST_VISIBLE, F::empty()),
        ("RAM cached (umem GttCached)", F::HOST_VISIBLE | F::HOST_CACHED, F::DEVICE_LOCAL),
        ("RAM write-combined (umem GttWriteCombined)", F::HOST_VISIBLE | F::HOST_COHERENT, F::DEVICE_LOCAL | F::HOST_CACHED),
    ] {
        if let Some(t) = find(want, not) {
            out.push((name, t));
        }
    }
    out
}

/// GPU time of `f`'s commands in ms, best of three runs.
fn timed(g: &Gpu, pool: vk::QueryPool, period: f64, f: impl Fn(vk::CommandBuffer)) -> R<f64> {
    let mut best = f64::MAX;
    for _ in 0..3 {
        g.run(|cb| unsafe {
            g.dev.cmd_reset_query_pool(cb, pool, 0, 2);
            g.dev.cmd_write_timestamp(cb, vk::PipelineStageFlags::TOP_OF_PIPE, pool, 0);
            f(cb);
            g.dev.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, pool, 1);
        })?;
        let mut t = [0u64; 2];
        unsafe { vkr("timestamps", g.dev.get_query_pool_results(pool, 0, &mut t, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT))? };
        best = best.min((t[1] - t[0]) as f64 * period / 1e6);
    }
    Ok(best)
}

pub(crate) fn probe_gpu_bw(g: &Gpu) -> R<()> {
    let opaque = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
    let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
    unsafe {
        let period = f64::from(g.instance.get_physical_device_properties(g.phys).limits.timestamp_period);
        let pool = vkr("query pool", g.dev.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None))?;
        // The other end of every copy: plain device-local memory.
        let scratch = vkr("scratch", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(LEN).usage(usage), None))?;
        let sreq = g.dev.get_buffer_memory_requirements(scratch);
        let st = g.type_index(sreq.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or("no device-local type")?;
        let sm = vkr("scratch alloc", g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(sreq.size).memory_type_index(st), None))?;
        vkr("scratch bind", g.dev.bind_buffer_memory(scratch, sm, 0))?;
        let win = crate::sparse_buffer(g, 64 << 30, 0x40_0000_0000).map_err(|e| format!("sparse window: {e}"))?;
        let mut eb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
        let probe = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(LEN).usage(usage).push_next(&mut eb), None))?;
        let bits = g.dev.get_buffer_memory_requirements(probe).memory_type_bits;
        g.dev.destroy_buffer(probe, None);
        let gbs = |ms: f64| LEN as f64 / (ms / 1e3) / 1e9;
        for (name, t) in kinds(g, bits) {
            let mut ex = vk::ExportMemoryAllocateInfo::default().handle_types(opaque);
            let m = match g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(LEN).memory_type_index(t).push_next(&mut ex), None) {
                Ok(m) => m,
                Err(e) => {
                    println!("gpu-bw: type {t} {name}: alloc {e}");
                    continue;
                }
            };
            let mut eb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(opaque);
            let own = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(LEN).usage(usage).push_next(&mut eb), None))?;
            vkr("bind", g.dev.bind_buffer_memory(own, m, 0))?;
            let copy = |src: vk::Buffer, so: u64, dst: vk::Buffer, d: u64| move |cb| g.dev.cmd_copy_buffer(cb, src, dst, &[vk::BufferCopy { src_offset: so, dst_offset: d, size: LEN }]);
            // The same type without the export umem needs (its title views are the exported handle's views).
            if let Ok(pm) = g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(LEN).memory_type_index(t), None) {
                let pb = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(LEN).usage(usage), None))?;
                vkr("bind", g.dev.bind_buffer_memory(pb, pm, 0))?;
                let (r, w) = (timed(g, pool, period, copy(pb, 0, scratch, 0))?, timed(g, pool, period, copy(scratch, 0, pb, 0))?);
                println!("gpu-bw: type {t} {name}, not exported: read {:6.1} GB/s write {:6.1} GB/s", gbs(r), gbs(w));
                g.dev.destroy_buffer(pb, None);
                g.dev.free_memory(pm, None);
            }
            // The other Win32 handle type: whether the slowdown belongs to the export as such.
            let kmt = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32_KMT;
            let mut kx = vk::ExportMemoryAllocateInfo::default().handle_types(kmt);
            if let Ok(km) = g.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(LEN).memory_type_index(t).push_next(&mut kx), None) {
                let mut kb = vk::ExternalMemoryBufferCreateInfo::default().handle_types(kmt);
                let b = vkr("buffer", g.dev.create_buffer(&vk::BufferCreateInfo::default().size(LEN).usage(usage).push_next(&mut kb), None))?;
                vkr("bind", g.dev.bind_buffer_memory(b, km, 0))?;
                let (r, w) = (timed(g, pool, period, copy(b, 0, scratch, 0))?, timed(g, pool, period, copy(scratch, 0, b, 0))?);
                println!("gpu-bw: type {t} {name}, exported OPAQUE_WIN32_KMT: read {:6.1} GB/s write {:6.1} GB/s", gbs(r), gbs(w));
                g.dev.destroy_buffer(b, None);
                g.dev.free_memory(km, None);
            }
            let own_read = timed(g, pool, period, copy(own, 0, scratch, 0))?;
            let own_write = timed(g, pool, period, copy(scratch, 0, own, 0))?;
            let sparse = g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: AT, size: LEN, memory: m, memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }]);
            let bound = sparse.is_ok();
            let (win_read, win_write) = match sparse {
                Ok(()) => (Some(timed(g, pool, period, copy(win, AT, scratch, 0))?), Some(timed(g, pool, period, copy(scratch, 0, win, AT))?)),
                Err(e) => {
                    println!("gpu-bw: type {t} {name}: sparse bind {e}");
                    (None, None)
                }
            };
            let show = |ms: Option<f64>| ms.map_or("-".to_string(), |ms| format!("{:6.1} GB/s ({ms:6.2} ms)", gbs(ms)));
            println!("gpu-bw: type {t} {name}: own buffer read {} write {}; sparse window read {} write {}", show(Some(own_read)), show(Some(own_write)), show(win_read), show(win_write));
            if bound {
                g.bind_sparse(win, &[vk::SparseMemoryBind { resource_offset: AT, size: LEN, memory: vk::DeviceMemory::null(), memory_offset: 0, flags: vk::SparseMemoryBindFlags::empty() }])?;
            }
            g.dev.destroy_buffer(own, None);
            g.dev.free_memory(m, None);
        }
        g.dev.destroy_buffer(win, None);
        g.dev.destroy_buffer(scratch, None);
        g.dev.free_memory(sm, None);
        g.dev.destroy_query_pool(pool, None);
    }
    Ok(())
}
