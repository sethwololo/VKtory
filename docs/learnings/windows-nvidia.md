# Windows + NVIDIA

Running VKtory natively on Windows with an NVIDIA GPU (no Wine). Plan and open items: the "Windows + NVIDIA
(fork)" section of [../ROADMAP.md](../ROADMAP.md).

Machine: NVIDIA GeForce RTX 4090 (24 GB), Windows 11 Pro 10.0.26300, NVIDIA driver 621.40 (Vulkan 1.4.357).
Every number below comes from this machine. Probes: `greenfield/tools/winmem-probe` (docs/tools.md).

## Current state (2026-11-30)

- Nothing runs on Windows yet. Device capabilities and the title-memory model are probed (below).
- **Title memory has a working model on Windows, with exact identity:** Vulkan memory of the kind's type is
  allocated at the title address as its opaque capture address, exported as a Win32 handle and mapped by Windows
  at the title address (`MapViewOfFile3` into a placeholder). The GPU reads it at **device address = title
  address** (bias 0, where RADV needs a bias). Another view of the same pages at another title address works on
  both sides: a second Windows view of the handle for the CPU, and a re-import of the handle with that address
  as its capture address for the GPU. All three umem kinds (VRAM through resizable BAR, cached RAM,
  write-combined RAM) work. No sparse binding is needed.
- **Sparse windows cannot hold CPU-visible memory:** a sparse buffer accepts only the device-local,
  non-host-visible type, whatever external handle type it declares, and imports of CPU-visible memory under
  that type fail. The Linux title window (one 128 GiB sparse buffer) is not possible here.
- **One storage-buffer descriptor across several allocations placed back to back works** (descriptor buffer, as
  vkback): a compute shader reads correctly on both sides of the seam. This is outside the Vulkan spec (a
  descriptor's range must lie inside one buffer); it is what this driver does. Not tested: an access that lands
  in a hole (no allocation at that address). Without sparse residency there is nothing there to read zeros, so
  expect an MMU fault (device lost).
- The GPU runs only 32-lane subgroups. **Every one of the title's 26,180 programs translates for a 32-lane host;
  137 compute programs (0.5 %) come out wrong or unusable there** (wave census below):
  - 20 still require 64 lanes and cannot run;
  - 10 take an approximate per-half-wave form;
  - 107 keep lane branches per lane that a 64-lane host takes wave-wide.

  All 8,765 mesh, 10,946 pixel and 2,193 vertex wave64 programs need no particular wave size. vkback's forced
  64-lane mesh/task stages (`pipejob.rs` `stage_size`) are a RADV choice, not a requirement of the
  translations.
- Every feature bit the live device uses is on (it enables every feature the driver reports, `umem::Memory::new`
  `full_features`). `maxSamplerAllocationCount` is 4000; vkback shares samplers by description
  (`sampler_cache`), so only more than 4000 distinct descriptions would hit it.
- `cargo build -p victory` without `--features diagnostics` does not compile (`victory-gpu`
  `descriptor/sync.rs`: module `sent` not declared). Build with the feature, as `tools/build.sh` does.

## Device capabilities (vulkaninfo, 2026-11-30) - *Solid*

What umem and vkback depend on, against what the RX 9070 XT / RADV reference offers:

| Capability | RTX 4090, Windows | Meaning for the port |
| --- | --- | --- |
| `VK_EXT_map_memory_placed` | **absent** | VkDeviceMemory cannot be mapped at a chosen CPU address by Vulkan; Windows maps the exported handle instead (below). |
| `VK_EXT_external_memory_host` | present, `minImportedHostPointerAlignment` 4 KiB | Works on section views, but imports only as host types, which sparse buffers do not take. Superseded by the export model for title memory. |
| `VK_KHR_external_memory_win32` | present | `OPAQUE_WIN32` handles of the host-visible types are sections Windows can map. |
| `sparseBinding`, `sparseResidencyBuffer`, `sparseResidencyAliased`, `residencyNonResidentStrict` | true | Only for device-local, non-host-visible memory (see above). |
| `bufferDeviceAddressCaptureReplay` | true | Memory accepts an arbitrary capture address (the title address); a plain buffer's address is its memory's. |
| `sparseAddressSpaceSize` | 1 TiB | |
| Subgroup size | min = max = 32 | No 64-lane subgroups: `requiredSubgroupSize` 64 is invalid here. |
| `maxComputeWorkgroupSubgroups` | 32 | |
| Mesh / task invocations | 128 / 128 | |
| `VK_EXT_descriptor_buffer` | present, resource and sampler ranges 1 TiB, 32 bindings; storage-buffer descriptor 16 bytes | `maxSamplerAllocationCount` is 4000. |
| `maxStorageBufferRange` | 4 GiB - 1 | A 2 GiB + 64 KiB title-window view fits. |
| `maxMemoryAllocationCount` | 2^32 - 1 | Per-allocation title memory is not capped by the count. |
| `VK_EXT_mesh_shader`, `custom_border_color`, `image_view_min_lod`, `conservative_rasterization`, `depth_clip_enable`, `depth_range_unrestricted`, `robustness2` (`nullDescriptor`), `memory_budget`, `fragment_shader_interlock`, `device_memory_report`, `device_address_binding_report`, `swapchain_maintenance1`, `subgroup_size_control`; `KHR_maintenance5`, `fragment_shader_barycentric`, `shader_quad_control`, `shader_maximal_reconvergence`, `pipeline_executable_properties`, `swapchain`, `win32_surface`; `EXT_debug_utils` | present | Every other extension the live device asks for (`umem::Memory::new`, `greenfield/umem/src/lib.rs`; `vkback/src/dev.rs` for vk-replay). Only the Linux-only `KHR_external_memory_fd`, `EXT_external_memory_dma_buf` and `KHR_xcb_surface` have no use here. Feature bits inside the extensions are not checked yet. |
| Memory heaps | 23.57 GiB device-local, 15.81 GiB host | Resizable BAR is on: type 4 (device-local + host-visible + coherent) covers the whole VRAM heap. |

## Title memory probes (winmem-probe, 2026-11-30) - *Solid* (one run each, deterministic results)

Memory types on this device: 1 device-local; 2 host-visible + coherent (write-combined RAM); 3 host-visible +
coherent + cached (RAM); 4 device-local + host-visible + coherent (VRAM through resizable BAR).

**Host-pointer import (`host`, `sparse-host`).** A 64 MiB pagefile section mapped at two fixed addresses
(placeholders + `MapViewOfFile3`) imports with `HOST_ALLOCATION_EXT` (`HOST_MAPPED_FOREIGN_MEMORY_EXT` is
refused). GPU copies and fills are seen by the CPU through the other view. The import offers types 2 and 3 only,
and a sparse buffer takes only type 1, so the import cannot be bound into a sparse window.

**Capture addresses (`capture`, `identity`).**
- A sparse buffer accepts the title address itself (0x20_0000_0000 gave device address 0x20_0000_0000), and a
  neighbour 64 GiB higher lands contiguously. It refuses 2^40 + title and above (2^42 to 2^48, RADV's
  0xffff_a000_0000_0000 + title).
- Without a request, the driver's own allocations start at 0xe0_0000_0000.
- Memory (types 1 and 3) accepts an arbitrary capture address: 0x20_0000_0000, or an unused one near the driver's
  own. A plain buffer's opaque capture address is 0, and its device address is its memory's.
- A plain buffer that asks for a non-zero capture address is refused (`ERROR_INVALID_OPAQUE_CAPTURE_ADDRESS`):
  on this driver the address goes on the memory, not the buffer.

**Export (`export`, `export-views`).** Types 2, 3 and 4 export as `OPAQUE_WIN32`, and the handle maps with
`MapViewOfFile`/`MapViewOfFile3`. Types 0 and 1 export, but their handles do not map (error 6). Mapped at two
title addresses: the CPU alias works, and a GPU fill is seen through the other view. CPU speed through the views,
from a 4-byte volatile loop (indicative only, not a bandwidth test):

| Type | Write | Read |
| --- | --- | --- |
| 2 RAM write-combined | 6.1 GB/s | 0.05 GB/s |
| 3 RAM cached | 5.5 GB/s | 4.67 GB/s |
| 4 VRAM (resizable BAR) | 5.5 GB/s | 0.05 GB/s |

The same pattern as the Linux kinds (greenfield/README.md): VRAM and write-combined memory must never be read by
the CPU.

**The full model (`alias`).** For each of types 4, 3 and 2:
1. Exportable memory is allocated at capture address A, and its buffer gets device address A.
2. Windows maps the handle at A and B.
3. The handle is imported again with capture address B, and that buffer gets device address B.
4. Check: CPU writes through A, the GPU copies from B's buffer into A's buffer at +1 MiB, and the CPU reads it
   back through B. It matches for all three types.

**No CPU-visible memory in sparse windows (`identity`, `window-import`).** A sparse buffer at the title address
offers only type 1, whether it declares no external memory, `OPAQUE_WIN32` or `HOST_ALLOCATION`. Importing an
exported type-2, -3 or -4 handle as type 1 fails (`ERROR_OUT_OF_DEVICE_MEMORY`).

**Sparse bind cost (`bind-cost`, device-local memory, 64 KiB pages).** One bind per `vkQueueBindSparse` with a
fence wait costs 214 us, and one unbind 184 us (RADV: ~16 us). Batched, binds cost 24 us each in a call of 64
and 34 us each in a call of 1024. The export model needs no binds.

**Descriptor across allocations (`span`).** Two 64 MiB cached allocations sit back to back at 0x50_0000_0000
and 0x50_0400_0000. One storage-buffer descriptor (`vkGetDescriptorEXT`, range 128 MiB) is read by a compute
shader: words across the seam, only in the second allocation, and only in the first. All match.

## Wave census: the title's shaders on a 32-lane host (2026-11-30) - *Solid* (deterministic)

`victory translate` over the whole dump (26,599 containers, 26,180 programs; `--jobs 6`, ~2 min a run), once as
vkback's host (`VICTORY_HOST_MAX_WAVE=64 VICTORY_HOST_RDNA=1`) and once as this card
(`VICTORY_HOST_MAX_WAVE=32 VICTORY_HOST_RDNA=0`). The summary's `waves` lines count each emitted program by
stage, console wave size, the form the translation took (`emit::take_wave_form`) and the host wave size it
requires. `per-lane` lines count `HostShader::kept_per_lane`.

Every program emits on both hosts. The difference is only in the 1,166 console wave64 compute programs:

| Console wave64 compute programs | 64-lane host | 32-lane host |
| --- | --- | --- |
| Need no particular wave size | 636 | 703 |
| Exact: the first form, two host waves exchanging through LDS | n/a | 162 |
| Exact: lane branches taken wave-wide (scalar splits) | 290 | 184 |
| Exact: retried without early-outs / without skips / scalars followed | n/a | 18 / 42 / 22 |
| Exact: each host wave alone, allocation idiom | n/a | 5 |
| **Approximate:** each host wave alone, other wave operations | n/a | **10** |
| **Still require 64 lanes:** cannot run on a 32-lane host | 240 (fine there) | **20** |

Lane branches kept per lane (lanes that skip such a region read old scalars and lose its lane writes: the class
of the distant-shadow bug):
- 64-lane host: 21, from the shared causes (descriptors read as data, a lane mask read as data, a waterfall loop).
- 32-lane host: 128. Besides those 21, 88 are "wave-wide branches in a thread group of several console waves"
  and 19 are "it needs 64-lane host waves".

Console wave32 compute (1,597), mesh (8,765, all wave64), pixel and vertex programs are the same on both hosts,
and none requires a wave size beyond what it states.

Not known yet: which of the 137 programs the standard scenes run. vkback counts `kept_per_lane` pipelines
when it creates them.

## victory-shader tests on the card (2026-11-30) - *Inconclusive* (one run; which tests touched the GPU not split out)

`cargo test -p victory-shader --lib` natively on Windows on this card: 339 passed, 0 failed, 5 ignored, 348 s. On
Windows the on-card tests (wave64, VALU, waterfall) create a host D3D12 device, here the RTX 4090, instead of
skipping as on Linux. A few VALU checks are tied to an AMD vendor id (`valu_tests.rs`), so not every check runs here.

D3D12 here is only the test harness for the translator's output: victory-shader emits DXIL, and the tests run that
DXIL on a D3D12 device to check that it computes what the console instruction computes (on this card with 32-lane
waves, so the wave64-on-32 lowering is exercised). The game does not use D3D12. Its route is DXIL -> dxil-spirv ->
SPIR-V -> Vulkan, with title memory shared with the GPU at the title's addresses. So these tests prove the
translator's semantics, not the dxil-spirv step, vkback's binding model or the memory model; the ROADMAP item "On-card
tests on the Vulkan path" covers that.
