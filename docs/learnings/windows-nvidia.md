# Windows + NVIDIA

Running VKtory natively on Windows with an NVIDIA GPU (no Wine). Plan and open items: the "Windows + NVIDIA
(fork)" section of [../TASKS.md](../TASKS.md).

Machine: NVIDIA GeForce RTX 4090 (24 GB), Windows 11 Pro 10.0.26300, NVIDIA driver 621.40 (Vulkan 1.4.357).
Every number below comes from this machine. Probes: `greenfield/tools/winmem-probe` (docs/tools.md).

## Current state (2026-12-01)

- **M1 (correctness) is closed** (2026-12-01, TASKS "Windows + NVIDIA (fork)"): the title boots, plays its intro
  and renders the world (the house scene) with no device loss and no loud-fail lines (run 20261201-101902, after
  the upstream merge 6780e86). Left for after M2: the validation VUIDs (TASKS item 3 lists the 27 of 2026-11-30),
  the prison cell and boat scenes, the wave32 leftovers.
- **The world runs at ~2.5 fps (~390 ms of GPU a frame) with VRAM replicas of the pages the GPU writes** (6e423ce,
  on by default on Windows; ~1.8 fps / ~540 ms without them, A B B A below, "VRAM replicas of the pages the GPU
  writes"). Every title chunk is exported, and any export reads at 21-27 GB/s against 199 GB/s unexported on the 4090
  (winmem-probe `gpu-bw`); the BVH refit, which reads memory the CPU writes, is half the frame now.
  *Superseded 2026-12-01:* "~1.2 fps (~810 ms of GPU a frame); the fix under way is VRAM replicas".
- **The costliest dispatches (the GI gathers, the BVH copy) read and write write-combined memory** (the 0x2404 heap
  and the pool's write-combined space), which the title's CPU also writes every frame; the pool's 0x2004 pages hardly
  appear (below, "Where the hot dispatches' memory lives"). Replicas must carry CPU writes over for that memory.
- The read fault that lost the device was vkback's own overlay shader (`present/blend.frag`, efd5e6f; below,
  "The read fault was vkback's overlay shader").
  *Superseded 2026-12-01:* "8-11 fps in some runs and about 1 fps in others, cause not measured" (the 8-11 fps
  runs read zeros) and "a read fault still loses the device in some runs".
  *Superseded 2026-11-30:* "nothing runs on Windows yet".
- **BCPack textures decode once `VICTORY_BCPACK_TABLES` names a tables file** (77,982 bytes, never in the repo):
  the noise textures (a tattooed arm) were BCPack requests failing without it (run 204004, below).
- **Title memory can work as umem's Linux model, sparse windows included** (`sparse-any`, `window`): on Linux,
  dma-buf memory is mmapped at the title address and bound into sparse windows at `title address + bias`. Here:
  - CPU side: Vulkan memory of the kind's type, exported as a Win32 handle and mapped by Windows at the title
    address with `MapViewOfFile3`. All three kinds work: VRAM through resizable BAR, cached RAM, write-combined
    RAM.
  - GPU side: that memory bound into sparse windows. The windows' memory requirements offer only the
    device-local type, but **the driver binds CPU-visible memory anyway and the GPU reads and writes it there**.
    This is outside the Vulkan spec. Exported memory of each type and host-pointer imports of section views all
    work.
  - The title window: two 64 GiB windows back to back at bias 0x40_0000_0000 (one sparse buffer of 128 GiB is
    refused; 96 GiB is accepted).
  - With the windows held, the driver's plain allocations land outside them. *Superseded 2026-11-30:* the
    earlier model (identity by re-importing at capture addresses, no sparse) breaks because the driver places
    its own mappings among title addresses (pool probe below). The windows reserve the range.
  - Binds cost 214 us one per call, 24-34 us each batched (RADV: ~16 us).
- **The driver places its own mappings among title addresses** unless a sparse window holds them. Every memory
  object gets a mapping at an address the driver picks, often right after the most recent one, beside the
  buffer mapping at its capture address (`UMEM_PROBE_BINDLOG`).
- **One storage-buffer descriptor across several allocations placed back to back works** (descriptor buffer, as
  vkback): a compute shader reads correctly on both sides of the seam. This is outside the Vulkan spec (a
  descriptor's range must lie inside one buffer). With two 64 GiB windows, the title-window view that crosses
  their seam relies on it.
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

## umem and the HLE on Windows, on the card (2026-11-30) - *Solid* (tests; not the game yet)

- umem's own GPU tests pass on Windows with the 64 KiB view grid and the two title windows: `gpu` 12,
  `sparse_mode` 14 (1 ignored probe), lib 15. Three tests use a GRAIN (64 KiB on Windows) instead of literal
  4 KiB pieces, and the 4 KiB hole inside a 64 KiB view stays Linux-only.
- victory-hle's `umem_backs_gpu_allocations` against `vkback_unix.dll`: three GPU-attribute reservations go
  through umem (placeholder, grid views, CPU read and write); the CPU-only one (0x4) is refused by umem and
  becomes ordinary memory in place. The title's `VirtualProtect` over a whole 2 MiB allocation (32 views)
  works page by page, and a release leaves the whole range free.
- **Write-combined views keep `PAGE_WRITECOMBINE`:** `VirtualProtect` on a view of write-combined memory (VRAM
  through resizable BAR, write-combined RAM) returns an old protection of `0x402` (`PAGE_READONLY |
  PAGE_WRITECOMBINE`). The caching modifier comes with the exported memory, and the title's protection changes
  only the base bits.
- `MEM_REPLACE_PLACEHOLDER` with `MEM_COMMIT | MEM_WRITE_WATCH` works on Windows 11 in one call, and
  `GetWriteWatch` sees writes to the result: the fallback for memory umem does not take, without a gap.
- The test needs a run of its own: the library is loaded once, so in the whole suite another test reaches umem
  first; it then says so and stops (`umem::loaded`).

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

**No CPU-visible memory in sparse windows (`identity`, `window-import`).** *Superseded 2026-11-30 (`sparse-any`): the requirements say so, but binding it works.* A sparse buffer at the title address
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

## The page pool and the driver's own addresses (winmem-probe `pool`, `granule`, 2026-11-30) - *Solid*

The title shows physical pages as 64 KiB views at scattered addresses (`XMemMapPhysicalPages`). The export model
gives the GPU a title address only by importing a whole allocation again, so a view of part of an allocation has
no GPU address of its own. Host-pointer imports cover that case:
- **A host-pointer import whose capture address is the pointer itself gets device address = that address**, also
  for views of a pagefile section. One import may span a run of views of scattered physical pages: 16 views over
  pages 0, 37, 74, ... imported as one 1 MiB range at 0x68_0000_0000 work, and a GPU fill is seen in every view.
  A second view of a page, imported at its own address, aliases on the GPU too.
- Cost: an import of 64 KiB at its own address takes 240-315 us, freeing it 156-164 us (RADV sparse view: 41
  us). Windows' own view takes 1.4-1.8 us. With 768 imports alive, an empty submit + wait takes 43-55 us and a
  64 KiB copy + wait 52-64 us: many allocations do not make a plain submission slow.
- Imports are host types only (RAM), so this serves the cached pool, not VRAM.
- Adjacent 64 KiB imports work in any order (ascending, descending, odd then even): there is no 2 MiB granule.

**The blocker: the driver places its own allocations among ours.**
- A plain 16 MiB device-local buffer (no capture address) gets 0x740_0000 before any import: low addresses
  inside the title's range. After 9 imports at 0x60_0000_0000.., it gets 0x60_0deb_0000, in the middle of
  them.
- With 1,024 scattered imports over a 256 MiB range, 256 of them, in one contiguous 16 MiB block from
  0x60_0ddf_0000, are refused (`ERROR_INVALID_OPAQUE_CAPTURE_ADDRESS`): the driver had put something of its own
  there during the imports (the same block whether or not the probe made plain buffers).

So title addresses on the GPU are only safe where nothing else can be placed. Vulkan's only way to hold
addresses without memory is a sparse resource, and a sparse buffer cannot hold the CPU-visible memory that must
then go there. Open: how to keep the driver out of the title's address ranges.

## CPU-visible memory in sparse windows, and the window size (`sparse-any`, `window`, 2026-11-30) - *Solid*

`sparse-any`: a 64 GiB sparse window at 0x40_0000_0000, and 64 MiB of memory bound at +256 MiB with
`vkQueueBindSparse`, although the window's requirements offer only type 1. For exported memory of types 4, 3
and 2, and for a host-pointer import of a pagefile section view: the bind succeeds, a GPU copy out of the window
reads the bytes the CPU wrote, and a GPU fill through the window is seen by the CPU. Out of spec, like `span`.

`window`, sparse buffers with a requested capture address:

| Size at 0x40_0000_0000 | Result |
| --- | --- |
| 32, 64, 65, 96 GiB | accepted |
| 128 GiB (2^37) | refused (`ERROR_INVALID_OPAQUE_CAPTURE_ADDRESS`, also at 0x80_0000_0000) |
| 128 GiB without a request | refused (out of device memory) |
| Two 64 GiB windows at 0x40_0000_0000 and 0x50_0000_0000 | accepted; together they cover 2^37 |

With the two windows held, 300 plain allocations of 64 KiB to 16 MiB, half device-local and half host-visible,
all land outside them.

## First runs of the title on Windows (2026-11-30) - *Solid* (each fix checked by the next run)

`scripts/play.ps1` runs (RTX 4090, 621.40; no BCPack tables, so BCPack reads fail loudly). In order, what stopped
each run and the fix:
1. **The title's own placeholders were made ordinary reservations** (`STATUS_BREAKPOINT`, run 175135-175724): the
   title asks `XMemVirtualAlloc` for `MEM_RESERVE | MEM_RESERVE_PLACEHOLDER` without the 64 KiB page bits, then
   splits it and maps physical pages into it. The grid path took it for memory umem was to back and, umem not
   taking it, replaced it with an ordinary reservation; the views there were refused (487). Fix: the grid path
   applies only to reservations the title did not ask as placeholders (xmem.rs `grid`).
2. **D16_UNORM_S8_UINT does not exist on NVIDIA**, and its driver divides by zero inside `vkCreateImage` (no
   error code; found with the validation layer, run 180637). Fix: D32_SFLOAT_S8_UINT there (fmt.rs), as RADV's
   missing D24S8 already is.
3. **Replacing a view of the grid is not atomic** (access violation in an HLE `memcpy`, run 180842): two threads
   showing one page of the pool window at once made the second unmap and map again, and a write fell in
   between. Fix: a table of what each grid page shows; showing the same again does nothing (os_windows.rs `GRID`).
   Measured beside it: 16,384 views of 64 KiB per memory type map without refusal, ~13 us each (winmem-probe
   `view-count`).
4. **A sparse window placed late collided with the driver's own allocations** (DirectStorage writes failed,
   2,492 retries, title stuck at load, run 181122): the pool window at 2^39 needed window 9 (GPU 832-896 GiB),
   made at the HLE's pool creation, by then refused. Every 64 GiB slot below 1 TiB is accepted on its own
   (winmem-probe `window-range`). Fix: the pool window at 2^38, its windows made at start with the title's
   (codes.rs `NATIVE_POOL_WINDOW`).
5. **victory-gpu's upload arenas were committed memory** (17 "not the card's memory", run 181720): umem maps only
   into placeholders on Windows. Fix: placeholders there, committed in place if umem refuses (upload.rs).
6. **Device loss: descriptors of address 0** (VK_EXT_device_fault `WRITE_INVALID` at 0, run 183443; also
   `READ_INVALID` at 0x11e4f6000 entering the world in run 183008): texel-buffer descriptors were made with
   address 0 and range 0, which RADV treats as null and the validation layer reports
   (`VkDescriptorAddressInfoEXT-range-08940`, `-nullDescriptor-08938`; on upstream's list too). NVIDIA made real
   descriptors of them. Fix: the spec's null descriptor, a null info pointer (descjob.rs `buf_blob`). Run
   183850 then reached the world (414 draws, 591 dispatches a frame) with no device loss for 200 s.

On NVIDIA a GPU access at an address nothing is bound to loses the device, where RADV logs a VM fault and goes
on: every such bug the reference tolerates is fatal here. `VK_EXT_device_fault` is now on: at the first device
loss vkback logs each fault's kind and address (host.rs `report_fault`). The GPU-assisted validation layer
disabled itself here (internal error) and then crashed; it is no help with descriptor buffers and sparse windows.

## Entering the world: the shader wait and the next device loss (2026-11-30) - *Partial* (cause of the long waits in runs 190029-191934 not settled)

- **translate-dir panicked on every failing translation** (runs before 185033: "0 shaders translated in this run", the
  title behind "Compiling shaders" forever): it wrote `failures.tsv` into an output folder it made only on
  success. Fix: the folder first (translate/src/main.rs). Run 185033 translated 1,243 shaders.
- **"Compiling shaders N/M" is vkback's own line** (pipewait.rs), shown while a draw waits for its pipeline. A
  stack dump of a run stuck behind it (`cdb`, run 191934) had the renderer in that wait loop, every
  translation and pipeline worker idle, and the GPU idle (nvidia-smi, 1 %). Run 192512 got past it after
  71.7 s ("271/273 of the frame's made") with 327 shaders translated in the run: a cold store for the world's
  first frame. Runs 190029-191934 translated 0 and did not get past in minutes; why is not known. Added to say
  it next time: a draw waiting 5 s for its translations or its pipeline is reported at once with each
  shader's state (lib.rs, xlate.rs `pending_report`, pipewait.rs `wait_made`), and queues holding work 3 s
  with no present report what they wait for (live.rs `report_held`).
- **Next device loss, at present 883 (run 192512): `WRITE_INVALID` at title address 0x24_6170_0000**, past the
  title window (2^37). Some program wrote through a wild pointer; which one is not known. Candidates, none
  measured: the five compute programs that do not run here (three need 64 lanes, two do not translate for a
  32-lane host) leaving data other programs read, and the programs kept per lane ("lane writes lost").
- **Where the driver puts vkback's own objects** (`UMEM_BINDLOG`, run 195652; 62,310 `va` lines): GPU addresses
  0x60_0000_0000-0x66_xxxx_xxxx, between the title windows (0x40-0x60_0000_0000) and the pool window
  (0x80_0000_0000); arena images are bound and unbound there by the thousand (7,346 unbinds in 0x65xx_xxxx_xxxx
  alone). Small buffers and memory sit below 4 GiB. The two `WRITE_INVALID` faults above (GPU 0x64_6170_0000, run
  192512; 0x65_18d1_0000, run 195144, translator 11) fall in that range: writes into vkback's own images or
  buffers that were gone or that the write ran past, not wild title pointers. The vk.log of those runs counts
  "image destroyed or superseded while descriptors show it"; not tied to the faults yet (the bind log was off).
- Run 195652 (bind log on) lost the device at the same point (present 862) another way: `READ_INVALID` at GPU
  0x11eab6000 and `INSTRUCTION_POINTER_FAULT` at 0x2016fba10, addresses the driver reports no binding for (its
  internal memory: shader code, heaps). Run 183008 had `READ_INVALID` at 0x11e4f6000 at the same point.
- **The world renders on Windows** (2026-11-30, the user's screenshots of the house and the balcony, RTX 4090)
  after three fixes, each measured by the run after it:
  - *Copies between two depth formats* (D32S8 -> D32): plane by plane through a buffer (copysub.rs); the
    `WRITE_INVALID` past a 15 MiB image is gone (run 200720: 115 such copies, in the world to the end).
  - *Buffer-view alignment by kind* (bufview.rs `view_align`): the 4090's limits are storage 16, texel 16,
    uniform 64; vkback used 64 for every view, so every shader view off 64 bytes took an exact copy, its 256 MiB
    filled and later views were null: 1.7 million "without room for a copy" in 3 minutes, a black world at
    2 fps (run 201600). With SRV/UAV at 16 and CBVs at 64: 7.9-11 fps in the world, no such error (run 201909).
  - *The page pool's window held from the process's start* (victory-hle umem.rs `hold_pool_window`): reserved
    when the pool was made, its address (0x40_0000_0000) was taken in one run of four (os error 487, run
    201909); the pool stayed on sections umem does not back and 38 million views over it were null (a red
    picture). Held first thing in `run`, it is umem's in every run since.
  Left: textures that show noise (a tattooed arm; BCPack textures without the tables are the first suspect,
  `VICTORY_BCPACK_TABLES` is not set), the read fault (`READ_INVALID` in vkback's object range, runs 201147 and
  202438), and the frame rate. *Superseded 2026-11-30:* the noise was the missing tables (next section).
- Two other Windows + NVIDIA efforts, for comparison (read 2026-11-30): readmet3xt-lab/foxhound runs the title
  through host D3D12 on RTX; its victory-shader has `with_pair_meetings` (the two host waves of each console
  wave meet on their own in a group of several console waves), which this tree lacks and which the refusal
  "wave-wide branches in a thread group of several console waves" asks for. nevasouls/VKtory-NVIDIA (branch
  `nvidia`, RTX 3080) has not run the title; it backs title memory with host-pointer imports and measured the
  GPU reading them at 25.4 GB/s against 229.7 GB/s for device-local memory, which the exported device-local
  memory here avoids.

## BCPack textures with the tables (2026-11-30) - *Solid* (one run; screenshots of the house and the balcony)

- **The noise textures were BCPack textures left undecoded.** Without `VICTORY_BCPACK_TABLES` every BCPack
  request fails (run 202438: "BCPack requests fail: VICTORY_BCPACK_TABLES is not set" at start-up), and the
  destination keeps whatever was in it. With a tables file set (run 204004, `play.ps1 -Extra
  @{VICTORY_BCPACK_TABLES='<file>'}`): no BCPack warning, no dstorage failure, and the house and balcony shots
  show the tattooed arm, the skin, the wood and the water decoded. The control run with the same build and no
  tables (204437) has the noise again on the arms and legs in the balcony shot. The file stays outside the repository
  (docs/asset-policy.md); how players get one is "BCPack tables from the player's own files" in TASKS.md.
- **The tables file is 77,982 bytes** (`bcpack::TABLES_SIZE`: 2,304 model bytes + 704 rank bytes + 1,024 BC7
  control bytes + 255 x 290 dictionary bytes). TASKS.md said 73,902; that was wrong. With the file set,
  victory-formats' two tests that need it pass (`the_supplied_tables_parse`, `bc7_dictionary_indices_line_up`).
- Lead, not measured: another decoder that reads the same file layout takes the u16 that `Tables::parse` skips in
  each BC7 dictionary entry (after the two index widths) as pixel 0's index, so its indices sit one pixel
  earlier than ours and its last one spills into set 1. Ours keeps every entry's anchor index in range
  (`bc7_dictionary_indices_line_up`). Which reading the console's decoder uses is not known; the difference would
  be BC7 blocks that reference a dictionary entry with their indices off by one pixel, not noise.
- **The world often runs at about 1 fps, tables or not** (not caused by them; cause not measured). The
  frame line's GPU time in the world, median after the first 10 samples: 204004 (tables) 1.3 fps / 782 ms,
  204437 (no tables, same build da2eb23) 1.1 fps / 874 ms, 202438 (b704bb1, no tables) about 1 fps / 930 ms;
  201909 (b704bb1) ran at 10 fps / 94 ms. No device loss in 204004 or 204437 (240 s each).
- `scripts\build.ps1` stops at "missing glslc on PATH" in a shell opened before the Vulkan SDK was installed;
  `$env:Path = "C:\VulkanSDK\<version>\Bin;$env:Path"` (or a new shell) fixes it.

## The read fault: an address nothing was bound to (2026-11-30) - *Partial* (the reading program not known)

- **How often:** 9 runs on da2eb23/ee95412 since the world fixes, 100-300 s each: two device losses, both in
  100 s runs. Run 211125: `READ_INVALID` at GPU 0x67_345f_7000 with an `INSTRUCTION_POINTER_FAULT` (a shader
  instruction) at 0x2_018d_af10, present 866, about 40 s after the world showed. Run 211337: lost at a submit at
  present 1253 with no fault report at all (no address lines). Earlier faults (b704bb1 and before) came 0 s, 4 s
  and about 105 s after the world showed (runs 195652, 201147, 202438).
- **Nothing was bound at 0x67_345f_7000 in that run, at any time.** In run 211125's bind log (with the arena
  lines below), no `va` range ever held it. The highest object ever bound below the pool window
  (0x80_0000_0000) ends at 0x66_5a1e_8000, 3.4 GiB lower. In none of ten bind logs of this build did anything
  end above 0x66_5c00_0000. Run 201147's fault (0x67_31a6_0000) lies in the same empty stretch. So these reads
  are not of a freed image or buffer (the suspect in TASKS). They go to an address that never held anything:
  - minus the title bias it is title address 0x27_345f_7000, past the title window (2^37 = 0x20_0000_0000). The
    flat path (victory-shader `memory`) sends such addresses to the null view and counts them, and buffer views
    over no title memory are null (`write_buffer` -> descjob `Uncommitted`). So the read, if it was a title
    address, took another path.
  - or a range that starts in vkback's objects (0x60-0x66xx_xxxx_xxxx) and runs on past them: a descriptor
    longer than its buffer, up to the 4 GiB a storage view can span. Not measured.

  On RADV the bias carries the PRT bit, so an unbound address there probably reads zeros instead of faulting
  (not checked); that would be why Linux never showed this.
- **The bind log cannot name an arena image by itself:** NVIDIA reports every image placed in an arena block
  with the block's whole range (57,257 `va bind IMAGE` lines of 0x1000_0000 in run 195652). vkback now writes
  `arena place` / `retire` / `arena free` lines with the bind log on, and `greenfield/tools/bindlog/faultwho.py`
  joins them (docs/tools.md "What was at a GPU fault address").
- Arena blocks get about the same addresses run to run: 0x66_4a7e_f000 (run 202438's fault) lies in an arena
  block in run 205136 too.
- `report_fault` says `VK_INCOMPLETE` because it asks for no vendor binary (`vendor_binary_size = 0`) while the
  driver has one. The address list is complete (2 of 2).
- **Next:** name the program. NVIDIA's `VK_NV_device_diagnostic_checkpoints` reports, after a loss, the last
  marker each queue passed; one marker per draw or dispatch names the pipeline that faulted.
- **First loss with checkpoints (run 230918, f2707cd, `VKB_CHECKPOINTS=1`):** `READ_INVALID` at GPU 0x1_042c_1000
  (nothing ever bound there, as before) with an `INSTRUCTION_POINTER_FAULT`, present 896. TOP_OF_PIPE and
  BOTTOM_OF_PIPE both stopped at marker 40502, the `end` mark of a list at serial 1923. 174 later markers
  (submissions up to serial 1931) never reached TOP_OF_PIPE. Every title draw, dispatch and copy has a
  checkpoint (`mark`), so **the faulting shader ran in work without one: vkback's own command buffers between
  lists** (`record_setup` jobs: texture fills, the GPU detile, clears, uploads; or the present), not a title
  program. Next: checkpoints in `record_setup` and the fill/detile jobs (fillgpu.rs), then the same run again.
- **Second loss with checkpoints, setup jobs included (run 232110, 2b8789a):** `READ_INVALID` at 0x64_db73_f000
  (nothing ever bound there, no arena image at or below it either) with an `INSTRUCTION_POINTER_FAULT`, at serial
  37 (the intro). The GPU again stopped after a list's `end` mark (1739); none of the 26 later markers ran,
  setup-job checkpoints included. So the faulting shader is in neither a title op nor a `record_setup` job.
  What has no checkpoint yet: the present (present.rs, the scale shader in present/scale.rs), which runs after
  each frame's lists. Next: a checkpoint in the present's command buffer.
- *Superseded 2026-12-01 (next bullets but one): these mesh-shader losses were made by the diagnostics' own
  `ENABLE_SHADER_ERROR_REPORTING`, not by the read fault.*
- **The crash dump names the shaders (devfault.bin, 99137c1):** the VK_EXT_device_fault vendor binary minus its
  56-byte Vulkan header is an Aftermath `.nv-gpudmp`; Nsight Graphics' `nv-aftermath-format -j` decodes it
  (docs/tools.md). Two losses so far, both at world entry (presents 930 and 901, like most earlier ones,
  862-930):
  - run 20261201-000107: two faulted warps, both "Shader Instruction Error" (an instruction failed, not a read
    at a bad address: no `READ_INVALID` that time), in two mesh shaders. The executing Aftermath marker is our
    checkpoint 235101: a G-buffer draw with mesh `792314eae4f7da777a79d771cf238e15`.
  - run 20261201-002144: four faulted warps, all "Shader Instruction Error", in four mesh shaders (checkpoint:
    a draw with mesh `d27a28b2a81e6227506fb7da330ec22e`).
  So it is mesh shaders as a class, not one program. Ruled out by measurement or by reading mesh `792314ea`'s
  SPIR-V: derivative execution modes (validation's 10153 is another shader), `SetMeshOutputs` (once, uniform,
  128/128), triangle indices (out-of-range ones become (0,0,0)), shared memory (none), reads past the title
  window (none counted), root views off 4 bytes (vkback now counts them loudly, `root_view_aligned`: none in
  run 002144). The dump's "Shader mapping" is empty; the faulting instruction needs the shaders' binaries and
  debug info, which the Aftermath Monitor (`nv-aftermath-monitor.exe`, settings need administrator rights)
  or the Aftermath SDK (bundled with Nsight Graphics) record.
- **Named with the Aftermath Monitor (shader debug info, 2026-12-01):** decoding a dump with `-D <DebugInfo>
  -B <folder of the store's mesh SPIR-V>` fills "Shader mapping"; bisecting the folder names the store shader.
  - runs 002144 and 002926: mesh `56a84ca73fca9a9c8886930c28db35ff` @ 0xf560 (the same instruction both times).
  - run 003706, with that shader skipped (`VKB_SKIP_FILE`): the loss moves to mesh
    `adb3ace598f95ee286d81409830060b9` @ 0x2540 (also the `mesh_01` of run 000107).
  So several mesh programs fail the same way. Both mappings land on the same construct, the console's legacy
  multiply (`FMul` with zero tests); a multiply does not fail, so the error is reported late, at the first use
  of a loaded value (operands come from BindlessCBV, SSBO and raw-pointer root-view loads). Also ruled out: CBV
  tables outside the CBV heap (vkback now counts them loudly, `cbv_table_word`: none), local arrays (none).
  The dumps hold no SASS ("Shader Instructions Hash: 0"), so the failing machine instruction is not known yet.
- **The every-run losses of 99137c1-d584574 were the diagnostics' `ENABLE_SHADER_ERROR_REPORTING` (2026-12-01):**
  from 99137c1 on, every run (7 of 7) lost the device at world entry (presents 850-930), always "Shader
  Instruction Error" in mesh shaders and never a `READ_INVALID`; before it, about 1 run in 5 lost the device, with
  `READ_INVALID`. The same build with `VKB_CHECKPOINTS=0` (no diagnostics config) reached the world without a
  loss (run 004357), and so did the diagnostics without that one flag (run 004550). So the flag turns shader
  errors the GPU otherwise tolerates into device losses. umem now leaves it out; the crash dump, checkpoints,
  shader debug info and resource tracking stay on in `play.ps1`.
  - Left open: mesh `56a84ca7…` and `adb3ace5…` (and more) do something NVIDIA counts as a shader instruction error
    (undefined behaviour, tolerated): worth finding later with the flag on purpose.
  - The read fault (`READ_INVALID` at addresses nothing was bound to, ~1 run in 5) is the device loss to chase;
    its next crash dump names its shader.
  - Three runs right after the upstream merge (f2707cd-fd41a97) lost the device early (presents 896, 27 and 3,
    the last one with the validation layer): too few to blame the merge; watch it.

## Where the GPU time goes in the world (gpuprof, run 20261201-005205, 2026-12-01) - *Partial* (one profiled frame)

- **The 8-11 fps of the first world runs was an artifact.** Run 201909 (10 fps, 94 ms of GPU) logged 2.4 million
  "root view over memory that is not committed" and 12 million "buffer view ... over no title memory (null)": its
  shaders read zeros and null views (the page-pool window bug of that day). Runs since read real data and take
  550-930 ms of GPU a frame (~1 fps). *Superseded 2026-12-01:* "the world at 8-11 fps".
- One profiled frame (`<run>\shot.gpuprof`, attr.py with names.py's table built from the Windows store; the table
  is title data and stays outside the repo): 726 ms serialised. RT/GI compute 284 ms (44 %), geometry/screen 107,
  other compute 60, BVH refit 60, characters' G-buffer 51, BVH build 18.
- **A few dispatches hold most of it:** `CS_IrradianceCache_GatherCopy` 116 ms in one indirect dispatch,
  `CS_Primary_GatherCopy` 59 ms in one, `BVH_CopyForBVHUpdate` 49 ms in 27. Upstream on RADV has the gather families
  at 0.7-0.9 ms each. The IrradianceCache one is a 360-line program without loops (64 lanes a group) over 15,717
  groups (~1 million threads, a normal size): ~110 ns a thread. It writes six texels a thread into a storage texel
  buffer over title memory (by address, through the sparse window) and nine into a 2D image.
- **More than half of the title's GPU memory is system RAM:** umem's line in that run, `vram 2294 MB, gtt 2445 MB,
  gtt-wc 0`. `GttCached` is the title's cached GPU memory (attribute 0x2004), which its CPU also reads, so it cannot
  simply move to VRAM (the CPU reads VRAM through the BAR at 0.05 GB/s; with every pool chunk in VRAM the Linux boot
  never reached the world, umem.rs `TITLE_VRAM_MAX`). Suspect, not measured: the GPU reads and writes that memory
  slowly here (PCIe, and the out-of-spec binding of CPU-visible memory into sparse windows). The GPU's speed on each
  kind through a sparse window has never been measured (winmem-probe measures the CPU's).
- Turning the BVH builder off (a test switch, not committed) took one slow run from 843 to 557 ms (one run each).
- **Why: exported host-visible VRAM is as slow for the GPU as system RAM (winmem-probe `gpu-bw`, 2026-12-01,
  deterministic).** 256 MiB copies to and from device-local memory, GPU timestamps:

  | memory type (4090) | not exported | exported `OPAQUE_WIN32` (as umem) |
  |---|---|---|
  | 1 VRAM, no CPU access | 199 GB/s | 199 GB/s |
  | 4 VRAM through resizable BAR (umem `Vram`) | 199 GB/s | **21-27 GB/s** |
  | 3 RAM cached (umem `GttCached`) | 23 GB/s | 23 GB/s |
  | 2 RAM write-combined (umem `GttWriteCombined`) | 23 GB/s | 22 GB/s |

  The sparse window costs nothing (same figures bound in it). umem exports every title chunk to map it at the
  title's address (`MapViewOfFile3`), so on Windows all title memory, the 2.3 GB umem counts as VRAM included,
  runs at PCIe speed for the GPU: the 116 ms gather and the ~1 fps. Exported VRAM *without* CPU access (type 1)
  keeps its speed.
  `OPAQUE_WIN32_KMT` is as slow (21-24 GB/s): any export does it. The driver offers no `VK_EXT_map_memory_placed`
  (vulkaninfo), so there is no fast memory at a fixed CPU address. Scattered shader stores into host RAM are far
  slower than copies (0.7 GB/s against 134 GB/s in VRAM, D3D12 on a 4090, fork-compare.md), which is what the
  IrradianceCache gather does. The planned way out is upstream's own design (memory-placement.md "Refinement":
  GPU-only pages in VRAM, GTT master + VRAM replica, migration on first CPU touch; built in issue #17's fork,
  +16-21 %): here the sparse window can point a page at an unexported VRAM replica while the CPU keeps the
  exported chunk at the title address. Pool pages only ever shown through GPU views: 2,365 MB (run 005205).

## VRAM replicas: the experiment without coherence, and the read fault named (2026-12-01) - *Partial*

- **A one-shot replication without coherence cannot be measured** (a measurement-only `replicate` trigger, not
  kept). Pointing every `GttCached` title mapping at a VRAM replica of its current bytes (98,304 pages, the 6 GB
  budget; 43,564 more past it) and leaving the CPU on the RAM master hung the GPU twice ("Device state: Hung",
  runs 012332 and 013021): first one flush with 6 GB of copies and ~170k binds; then, in 256 MiB steps a present,
  14 presents into the sweep. Likely (not proved): the title reads GPU-written results (the BVH builder's sizes,
  indirect counts) from the stale master and asks for runaway work. *Superseded 2026-12-01:* not proved; see "Where the
  hot dispatches' memory lives" (the experiment replicated the coherent heaps too). So the replica design needs its way back
  (GPU -> master) before any measurement; the payoff stays estimated from the bandwidth (8.6x) and the gather.
- **Page protection has three owners already:** victory-gpu's guards (watch.rs, read-only blocks for the texture
  write watch, umem ranges included), the title's own `VirtualProtect` (hostmem.rs), and the CPU probe
  (cpuprobe.rs). A replica's `PAGE_NOACCESS` needs one owner that computes the effective protection, or a guard's
  re-arm silently lets CPU reads through to a stale master. *Superseded 2026-12-01:* decided and built: victory-gpu
  `pageprot.rs` is the one caller of `VirtualProtect` for title data (guards, the title's `VirtualProtect`, the
  runtime's view show); a block with a replica keeps `PAGE_NOACCESS` and what the others ask becomes its shadow, in
  force once the replica goes. The guards already left alone blocks that were neither read-only nor read-write
  (`protect_alias`, `set_read_only`), but their open (`unguard`, `live_reopen`) and the live re-arm (`live_protect`)
  set read-write / read-only without looking. The CPU probe (cpuprobe.rs) was removed.
- **The read fault is a fragment shader** (run 012737, before any replica): Aftermath "MMU Fault Error", fragment
  shader at offset 0x90 (early in the program), `READ_INVALID` at 0x67_3fe4_0000 (never bound; the same 0x67_3xxx
  range as runs 201147 and 211125). Not named yet: the Aftermath Monitor writes debug info only for shaders compiled
  while it runs, and this one came from the pipeline cache. Next: one run with vkback's and the driver's shader
  caches off, so the dump maps to a store shader.

## The read fault was vkback's overlay shader (2026-12-01) - *Solid* (fault named, address explained, fixed)

- **Named:** with the driver's shader cache off (NVIDIA App, "Shader Cache Size: Disabled") and vkback's skipped
  (`MESA_VK_TRACE=1`), the Aftermath Monitor wrote debug info, and `nv-aftermath-format -D <DebugInfo> -B <folder>`
  with vkback's own helper SPIR-V (`greenfield/target/**/out/*.spv`) mapped the fault to `frag.10000.spv:71` of
  `present/blend.frag`, the "Compiling shaders N/M" overlay: its read of the panel's pixel by device address.
  Mapping against the store's 816 fragment shaders said "No mapping": the culprit was not a title shader.
- **Why:** the panel buffer was at `0x42c2000` (logged), the fault at `0x1_042c_1000` = buffer + 0xFFFF_F000: an
  index of -1 taken as 2^32 - 1. The scissor keeps covered pixels inside the panel, but the 2x2 quads on its edge
  have helper lanes outside it when the panel starts on an odd row (y = 1440 - 36 - 27 = 1377 at 2560x1440): their
  `q.y` is -1. NVIDIA executes the helper lanes' load and faults on the unbound address; RADV does not fault on
  unbound reads, so Linux never showed it.
- **Why "1 run in 5" and the earlier leads:** the overlay is drawn only while the renderer waits for shaders, so
  warm runs rarely drew it and cold ones at every world entry; the losses came "after a list's end, no checkpoint
  passed" because the present carries no checkpoints; the 0x67_3xxx and 0x1_042c addresses are the panel's
  address + 4 GiB in each run. *Superseded:* the leads on freed images, title addresses past the window and mesh
  shaders in the sections above.
- **Fix:** blend.frag reads only inside the panel (its height is in the push constants now) and writes transparent
  elsewhere. Two cold runs with the overlay shown, no loss (20261201-083407, 084409); the two cold runs before the
  fix both lost the device (080929 at present 854, 082216 at present 123).
- Class to watch: vkback's own shaders that read by address must not form out-of-range addresses in helper lanes.

## Where the hot dispatches' memory lives, and replicas of it (2026-12-01) - *Partial* (one run each; frames not comparable 1:1)

Build a36c376 (step 1) and a36c376 plus a local experiment patch (step 2, not kept). House scene, gpuprof plus the
per-op binding dump (`VKB_WATCH='0:0' VKB_WATCH_SHADER=<hash prefixes>`, then `frames 1` in `<run>/shot.watch`).

- **The title's address map** (the HLE's "title memory asked for as protection" lines, run 20261201-110707; the same in
  101902): CPU view space 0x4 at 0x1_0000_0000 (24 GiB); view space 0x801 at 0x7_0000_0000 (24 GiB); heaps 0x22004 at
  0xd_0000_0000 (1,172 MB) and 0xd_d2c0_0000 (563 MB); a write-combined heap 0x2404 at 0xd_4940_0000 (2,199 MB, XMem
  flags 0x283, GPU-optimal bandwidth required); the pool's 0x2004 view space at 0xe_2080_0000 (6,236 MB); the pool's
  write-combined view space 0x2404 at 0xf_ac20_0000 (3,378 MB). 0x22004 carries `PAGE_GRAPHICS_COHERENT` (0x20000,
  winnt.h); 0x2004 and 0x2404 do not.
- **The three costliest dispatches read and write write-combined memory, not the pool's 0x2004 pages** (run 110707,
  their root-table views): `CS_IrradianceCache_GatherCopy` (114 ms) reads 16 MB and writes (UAV) 12 MB in the 0x2404
  heap; `CS_Primary_GatherCopy` (60 ms) reads 10 MB and writes 6 MB there; `BVH_CopyForBVHUpdate` (73 ms over 56 ops)
  writes 36 MB in the pool's write-combined space and reads 43 MB below 4 GiB and 5 MB in the 0x2404 heap. umem places
  0x2404 memory as `Vram`, which is exported, so 21-27 GB/s (above). Consequence: replicas of the pool's 0x2004 pages
  alone (the first scope of TASKS 6a) would not touch these dispatches.
- **The title's CPU writes the write-combined buffers these dispatches read, every frame.** Replicating all their
  views (2,026 pages, 126 MB; CPU views `PAGE_NOACCESS`, copy master -> replica after the submitted GPU work, then
  the window rebind) ended at the first present: the title's code wrote 0xd_c6ab_f680 (a 0x550-byte parameter buffer
  `BVH_CopyForBVHUpdate` reads) and took the access violation (run 112103). Write-combined memory is CPU-write memory:
  its replica needs the CPU's writes carried over, not a way back on fault.
- **The pages those dispatches write (UAV) were not touched by the CPU** in 45 s after replication (871 pages, 54 MB;
  no fault, picture right; run 112610). `CS_Primary_GatherCopy` went from 59.8 to 32.2 ms;
  `CS_IrradianceCache_GatherCopy` from 115 to 157 ms and `BVH_CopyForBVHUpdate` from 63 (42 ops) to 209 ms (64 ops).
  The two profiled frames show different views (50,158 against 31,898 marks; the house view switches by itself) and
  the gathers are indirect dispatches whose group count changes per frame, so only the direction for the Primary
  gather is suggestive; no gain is claimed. A clean measure needs the ops' group counts beside their times.
- *Superseded 2026-12-01:* "Likely: the title reads GPU-written results from the stale master" as the cause of the
  hang in the experiment above (section "VRAM replicas: the experiment without coherence"). Not proved either way;
  that experiment replicated every `GttCached` mapping, the coherent 0x22004 heaps included, where the title and the
  GPU exchange data while both run.

## VRAM replicas of the pages the GPU writes: built and measured (2026-12-01) - *Solid* (A B B A, pairs agree)

Built in 46876c8 (one owner of page protection, victory-gpu `pageprot.rs`) and 6e423ce (replicas: vkback proposes
the pages it binds as unordered views, the PE side protects, umem copies and rebinds; a CPU touch brings a page back).

- **Measured** (house scene, ~105 world s each, `VKB_CHECKPOINTS=0`, `VKB_LAT` + frames.py, A = `UMEM_REPLICA_MB=0`):

  | run | replicas | frame mean | fps | p50 / p90 / p99 ms | GPU busy a frame |
  |---|---|---|---|---|---|
  | A1 20261201-131307 | off | 543.8 ms | 1.84 | 712 / 864 / 1270 | 531 ms |
  | B1 20261201-131541 | on | 389.8 ms | 2.57 | 464 / 485 / 961 | 380 ms |
  | B2 20261201-131814 | on | 401.7 ms | 2.49 | 467 / 574 / 1025 | 391 ms |
  | A2 20261201-132047 | off | 552.2 ms | 1.81 | 700 / 865 / 1409 | 541 ms |

  -28 % frame time and GPU time, +38 % fps. umem line in each B run: ~11,860 pages (741 MiB) with a replica, 13,184
  promoted, ~1,330 brought back by a CPU touch, none refused, no synced read. (The house is no performance scene, AGENTS.md;
  both pairs agree within 3 %.)
- **Where it went** (gpuprof, run 20261201-130848, the balcony view, 31,984 marks): 533 ms serialised against 921 ms for
  the same view without replicas (run 112610's second frame, 31,898 marks). RT/GI compute 58 ms (258-284 ms before);
  `CS_IrradianceCache_GatherCopy` and `CS_Primary_GatherCopy` (114-157 and 60 ms before) are no longer among the 60
  costliest families. **The BVH refit is half the frame now** (245 ms; `BVH_CopyForBVHUpdate` 212 ms in 63 ops): it
  reads memory the CPU writes (below 4 GiB and the write-combined heap), which this step leaves exported.
- **The title protects title memory per 4 KiB page inside a 64 KiB block** (run 20261201-122452: a block whose first page
  had no access and the rest was writable). A replica's saved protection per block made the whole block inaccessible on
  return and the title's next write crashed. `pageprot` keeps it per 4 KiB page.
- **`VirtualQuery` reports a write-combined view as 0x404 (`PAGE_READWRITE | PAGE_WRITECOMBINE`), and `VirtualProtect`
  refuses that value on a mapped view** (error 87, run 20261201-122743): the caching type is the section's. Restoring
  a protection takes the caching bits off.
- **The system names an access's start, not its faulting byte** (32-byte stores at 0x..ffe8 into the next block, runs
  122452-122608): the handler brings back every replica block in `[address, address + 64)`.
- **The title's CPU writes the pages the GPU writes, at load**: ~1,330 pages come back by a write, nearly all within
  seconds of the world's load (memcpy from the runtime's copy routine), and are not promoted again; the 16 logged
  were writes.
- Not seen in ~10 minutes of world: a return during play, a synced read by vkback, a replica past the budget.
- **Review of 6e423ce (a read-only agent over the last 43 commits) found two races, fixed before the measurement was
  taken as final** (the A B B A above ran on 6e423ce; a functional run on the fixed build, 20261201-133212, gave the
  same counters): a second return of a page found no replica while the first one's copy back still ran, and gave the
  CPU the master early (returns now one at a time, their wait included); a CPU touch between the PE side's protection
  and umem's commit gave the view its access back and the commit then promoted the page (a return now drops a page
  being promoted). Also: every `pageprot::protect` runs under its lock (a replica made between a look and the call
  was overwritten); the fault handler is installed before the first `PAGE_NOACCESS`; a guard's fault near a block's
  end no longer brings back the next block's replica; a failed return keeps the replica layer (loud) instead of
  giving the CPU a stale master.
- **Validation (rule 30), runs 20261201-132354 (replicas on) and 132739 (off), house, core checks: the same 27
  distinct VUIDs in both.** Replicas add none. The list differs from the 2026-11-30 run (TASKS item 3).
