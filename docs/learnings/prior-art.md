# Prior art: other projects

## Current state (2026-11-27)

- Read-only studies of shadPS4, AnyPS5, AnyBox and XCL (2026-11-26), from source unless a
  number is given. Nobody else has a direct Vulkan backend for Xbox Series titles.
- Licences: shadPS4 code is reusable (GPL-2.0-or-later); AnyPS5, AnyBox and XCL are ideas
  only (GPL-2.0-only).
- What carries over, ranked: "What carries over to vkback, ranked" below. Kernel limits
  (uffd and PAGEMAP_SCAN can't see umem's PFN-mapped views; imports don't escape the GTT cap):
  "Kernel facts".
- Not re-checked since: which of the ranked ideas docs/TASKS.md has taken up.

Local clones: `<scratch>/research/{shadPS4,AnyPS5,AnyBox,xcl}`.
Full research notes, with file:line pointers:
`<scratch>/research-notes.md` (2026-11-26).

## Licences (2026-11-26)

- VIctory is GPL-3.0-or-later, and the maintainer is fine releasing under GPL.
- **shadPS4 is GPL-2.0-or-later**, so its code may be reused, with attribution.
- **AnyPS5, AnyBox and XCL are GPL-2.0-only**, which is incompatible with GPLv3:
  ideas only, unless their authors relicense.
- VIctory forks are GPL-3.0, so their code can be taken directly. dxil-spirv is
  MIT.

## Who did what

- **Nobody has built a direct Vulkan backend for Xbox Series titles** (as of
  2026-11-25, from code, issues and READMEs, not Discord). All VIctory forks and
  XCL go through D3D12/vkd3d. XCL deliberately keeps game memory in RAM and
  copies selected parts to VRAM.
- **Correction:** I first said that AnyPS5 also keeps guest memory in RAM and
  copies. In fact AnyPS5 imports guest memory in place
  (VK_EXT_external_memory_host, udmabuf lists from memfd, sparse buffers for
  scattered runs), including several views of the same pages. That's the same
  idea as umem, just always in system RAM. On NVIDIA/Windows it found in-place
  vertex reads sometimes slower than copies (164 vs 45 ms per frame on one
  title), so it stages draw inputs there. **Measure in-place versus
  device-local on RADV before assuming.**
- AnyBox (Xbox Series to Windows) doesn't render a frame yet.

## Techniques worth taking (summary; details in the research notes)

- **Sync without vkQueueWaitIdle** (AnyPS5): one timeline semaphore carries a
  serial per submit, and a watcher thread wakes the waiting game threads. Guest
  labels are written with vkCmdUpdateBuffer at the end of a batch, between
  barriers. A CPU wait on a pending label is answered from a pending table.
- **Do not copy** shadPS4's CPU-side EOP write: it writes the label before the
  GPU finishes. That's an approximation.
- **Descriptors during recording:** shadPS4 uses push descriptors, or a fresh set
  per draw. AnyPS5 reuses sets keyed by serial and coalesces barriers at submit
  time (BarrierBatch).
- **Write tracking without SIGSEGV:** AnyPS5 uses userfaultfd
  UFFD_FEATURE_WP_ASYNC plus the PAGEMAP_SCAN ioctl (kernel 6.7 or newer). Under
  Wine this has to live in the unixlib.
- **Sparse arena plus a BDA page table plus a GPU fault buffer** (shadPS4
  buffer_cache.cpp, fault_manager.cpp): portable, but it copies data into its
  pages.
- **Pipelines:** GPL fast-link, with an LTO relink in the background (AnyPS5).
- **Present:** FIFO_LATEST_READY where available (AnyPS5). shadPS4's blit helpers
  are portable.

## What the forks are still good for

- Shader-translator fixes (victory-shader) carry over to the Vulkan path, because
  we reuse that translator.
- Game-side and HLE fixes (audio, saves, crashes) still apply.
- Their knowledge of how the game behaves: fences, present, the memory pool.

## Memory, textures and coherency (2026-11-26, second study)

Fresh clones: `<scratch>/prior-art/shadPS4` (0579998) and `.../AnyPS5`
(a4ed870). shadPS4 paths below are relative to `shadPS4/src`, AnyPS5 paths to `AnyPS5/core`.
Kernel files (torvalds master, 7.4-rc4) in `.../prior-art/kernel`; the uffd probe is
`.../prior-art/probes/uffd-probe.c` (CPU only, built against the running kernel's uapi).
Read from source, not run, unless a number is given.

### shadPS4: where guest memory lives

- **All guest memory is plain host RAM**: one memfd ("BackingDmem") mapped `MAP_SHARED`, guest
  views `mmap(MAP_FIXED)` over it (core/address_space.cpp:751-790). No
  `VK_EXT_external_memory_host` anywhere in the tree. The GPU never reads guest memory in place.
  *Solid (from source).*
- **Buffers are copies** in a device-local sparse arena that mirrors the 40-bit guest space
  (4 GiB arena pages, block size >= 16 KiB; video_core/buffer_cache/buffer_cache.h:50-55,
  buffer_cache.cpp:78-99). Blocks become resident on first use and are never released
  (`EnsureResident`, buffer_cache.cpp:384-448); binds are batched per submit and ordered by a
  timeline semaphore (537-574). CPU-dirty pages are memcpy'd into a host staging buffer and
  copied on the GPU (`SynchronizeMemory`, 450-472). Read-only ranges up to 16 KiB go through a
  128 MiB stream buffer instead (215-227). Shaders reach the arena by BDA through a device-local
  page table; a miss sets a bit in a fault buffer that is read back once per frame
  (fault_manager.cpp:87-140).
- **Placement rule: guest memory where the CPU is fast, GPU copies in VRAM.** There is no
  VRAM-vs-host decision per guest range at all; only the caches choose (arena: device-local,
  staging: host, downloads: host cached; buffer.cpp:34-62).

### shadPS4: tracking CPU writes and reads

- 4 KiB pages, two bitmaps per 16 MiB region (CPU-dirty, GPU-dirty) with summary words
  (buffer_cache/region_definitions.h:13-81, region_manager.h:83-163). Protection changes are
  coalesced into runs before the syscall (page_manager.cpp:118-188). *Solid (from source).*
- Writes: userfaultfd write-protect in **synchronous** mode, one handler thread, `UFFDIO_WAKE`
  per fault (page_manager.cpp:281-412), or a SIGSEGV handler with `mprotect`
  (415-446). Each first write per page costs a round trip to that thread.
- **Reads are only trapped for GPU-written pages, only in "Precise" mode, and only with the
  signal backend**: GPU-modified pages go PROT_NONE and a read fault downloads a 512 KiB window
  (region_manager.h:305-318, page_manager.cpp:434-445, buffer_cache.cpp:134-159). The uffd
  backend only knows write faults. **The default is readbacks Disabled**
  (core/emulator_settings.h:33-37, 421): out of the box shadPS4 never copies GPU results back
  for the CPU, except DMA copies that stay on the CPU when neither side is on the GPU
  (renderer_vulkan/vk_rasterizer.cpp:1276-1283). It never asks "which ranges does the CPU
  read", because every range is in RAM.

### shadPS4: texture cache

- **Detiling is a GPU compute pass**: guest bytes are memcpy'd on the CPU into a host staging
  buffer (`ObtainBufferForImage`, buffer_cache.cpp:242-251), a tiling shader specialised per
  tile mode and bpp detiles into a device-local scratch buffer (texture_cache/tile_manager.cpp:
  87-160, 196-275, host_shaders/tiling.comp), then a buffer-to-image copy
  (texture_cache.cpp:863-934). The reverse (`TileImage`) writes images back.
- **Originals and copies are both kept, but the original is pageable RAM** outside every
  GPU limit, so the VkImage is a pure cache: it can be dropped at any time and refilled from
  RAM. GC: thresholds from `VK_EXT_memory_budget` (trigger/pressure/critical,
  texture_cache.cpp:62-92); LRU by tick, 10/20/40 deletions per frame and minimum ages of
  16/80/160 ticks as pressure rises; images with GPU-written data are downloaded (re-tiled into
  guest RAM) before they go, others are just freed (1095-1199).
- **False refills are filtered**: an image is tracked per 4 KiB page; a write to an edge page it
  shares with other data untracks only that page and stores a hash of the image's part of it
  (`UntrackImageHead/Tail`, 1038-1093); the hash decides at the next use. Images inside one page
  get an 8x8-texel hash check (`MaybeCpuDirty`, 871-886).
- **Aliasing**: the same address in another format reuses the image if Vulkan-compatible, else
  expands or (after 32 frames unused) frees it (`ResolveOverlap`, 337-..., `ExpandImage`,
  575-601). A texel-buffer read of an image re-tiles the image into the buffer arena on the GPU
  (buffer_cache.cpp:474-535); GPU buffer writes over an image mark it GPU-dirty
  (texture_cache.cpp:226-252).
- Render targets and storage images are flagged GpuModified; with "readback linear images" on,
  linear/narrow ones are downloaded at every fence (726-738, 765-772, vk_rasterizer.cpp:427-429).

### shadPS4: pipelines

- Compiled **synchronously** on first draw (renderer_vulkan/vk_pipeline_cache.cpp:382-410), no
  placeholder. Two levers instead: wide dynamic state (viewport, depth/stencil, cull, blend
  constants, vertex input, colour write mask; vk_graphics_pipeline.cpp:143-170), which keeps the
  key small, and a key database replayed at start (`WarmUp`,
  vk_pipeline_serialization.cpp:304-...). AnyPS5 does more: pipeline journal replayed on
  hardware_concurrency/2 threads while the title loads, GPL fast-link with a background LTO
  relink, fragment libraries prebuilt at shader registration (docs/dev/ARCHITECTURE.md:144, 154,
  159). Our docs/TASKS.md "Fossilize-style warm-up" is the same idea as both journals. *Solid (from
  source).*

### AnyPS5: write and read tracking

- Writes: `UFFD_FEATURE_WP_ASYNC | WP_UNPOPULATED`, regions registered `MODE_WP`; the kernel
  resolves the first write itself (no message, no signal), and a collect is one `PAGEMAP_SCAN`
  with `PM_SCAN_WP_MATCHING | PM_SCAN_CHECK_WPASYNC` that returns the written runs and re-arms
  them atomically (libs/prx/libc/src/GuestWriteWatch.cpp:66-100, 343-366, 374-452). Collects
  are widened to 64 KiB blocks per epoch. **No read detection in this path.**
- Reads: separate "read traps", `mprotect(PROT_NONE)` plus a SIGSEGV handler and a resolver
  thread (GuestWriteWatch.cpp:516-600). Used for lazy readback: at a label, a small or linear
  GPU-written storage image gets a trap instead of a copy-back; the first CPU touch copies it
  (libs/prx/libSceAgcDriver/Graphics/src/Texture.cpp:5325-5341, 6025-6045;
  docs/dev/debt/libSceAgcDriver.md:244).
- On Linux, a plain host-pointer import loses write tracking; AnyPS5 imports memfd memory
  through `/dev/udmabuf` so the CPU view stays shmem and watchable (debt/libSceAgcDriver.md:267).
  Imports are 64 MiB windows under a budget, least recently used retired first
  (ARCHITECTURE.md:163, debt/libSceAgcDriver.md:413). Ideas only (GPL-2.0-only).

### Kernel facts that decide what carries over (2026-11-26)

- **uffd and PAGEMAP_SCAN cannot see umem's CPU views.** TTM maps every BO, VRAM or GTT, with
  `VM_PFNMAP | VM_IO` (kernel/ttm_bo_vm.c:511); uffd registers only mm-backed VMAs
  (userfaultfd.c:2141-2143) and PAGEMAP_SCAN skips `VM_PFNMAP` (task_mmu.c:2623). They work on
  plain RAM: anonymous memory and memfd/shmem, i.e. demoted pages (live3-demote's tier.rs memfd)
  and Wine sections. The live3-demote read probe (PROT_NONE sampling on GPU mappings) is
  therefore the only kind of read detection possible on umem's dma-buf views. *Solid (from
  source).*
- **The running kernel has async read tracking too**: Linux 7.3.5 offers
  `UFFD_FEATURE_RWP | RWP_ASYNC` (features 0x7ffff); `UFFDIO_RWPROTECT` takes all access away and
  the kernel restores it on first touch, read or write, without a message; `PAGEMAP_SCAN` reports
  `PAGE_IS_ACCESSED`. Probe, 64 MiB, 4,096 of 16,384 pages touched, native (not under Wine),
  unprivileged with `UFFD_USER_MODE_ONLY`: arming 1.0-1.7 ms, first touch 0.6-1.1 us per page
  (read or write, anon and memfd alike), scan 17-80 us, every touched page reported, none
  before. *Solid* (two runs); not tried inside Wine.
- **Importing RAM does not escape the GTT cap.** Imported dma-bufs and userptr BOs are
  `TTM_TT_FLAG_EXTERNAL` and skip the global TTM page limit (ttm_tt.c:381-385,
  amdgpu_ttm.c:1357), but every BO placed in GTT counts against amdgpu's GTT manager, whose size
  is the same half of RAM (amdgpu_gtt_mgr.c:150-156, amdgpu_ttm.c:2211). Only memory that is not
  GPU-bound at the moment (plain RAM, or an import that was destroyed) is outside the cap.
  *Solid (from source).* `/dev/udmabuf` is usable here (group kvm, size limit unlimited).

### What carries over to vkback, ranked (2026-11-26)

Against three problems: doubled texture memory and the GTT overflow, not seeing the title's CPU
reads, CPU time per frame. Estimates, not measurements.

1. **Texture originals in RAM, the VkImage as an evictable cache** (shadPS4's model). Gain: high
   (every converted texture's source leaves GTT; the copy in VRAM can be dropped and refilled
   under pressure). Effort: medium; live3-demote does the first half. What shadPS4 adds: refill
   by memcpy into a bounded staging ring plus the GPU detile, instead of a CPU detile
   (buffer_cache.cpp:242-251, tile_manager.cpp:196-275; code reusable); download GPU-written
   images before eviction (texture_cache.cpp:1095-1199); a GPU texel-buffer read of a demoted
   texture re-tiles from the image instead of promoting the pages (buffer_cache.cpp:474-535).
2. **Read census by tier move.** Demote a candidate range to memfd, arm `RWP_ASYNC`, scan after
   N seconds: every page the title touched is known exactly (not sampled), at under 1 us per
   touched page. Never-read ranges are promoted to VRAM; read ones stay in RAM or GTT cached.
   Gain: high (answers the VRAM question that frees GTT). Effort: medium, given tier.rs; the
   unixlib owns the uffd. Caveat: while demoted, the GPU cannot read the range in place (the
   promote-on-locate path pays that). Kernel API, no licence issue.
3. **Async write tracking on RAM-resident title memory** (AnyPS5's WP_ASYNC + PAGEMAP_SCAN). For
   demoted texture sources and Wine sections, replaces guard faults (a Wine exception per first
   write) with an in-kernel minor fault, and gives 4 KiB instead of 64 KiB granularity, with
   one scan per batch. Add shadPS4's edge hash (texture_cache.cpp:1038-1093) for textures
   sharing pages. Gain: medium on the world switch's refill and guard churn. Effort: medium.
   Idea only from AnyPS5; shadPS4's sync uffd code (page_manager.cpp:281-412) is reusable as
   scaffolding. Never hash VRAM (0.02 GB/s).
4. **GTT windows over RAM instead of whole-range GTT** (AnyPS5 import windows + shadPS4 sparse
   binds): keep CPU-touched kinds in memfd and bind udmabuf imports of only the windows the GPU
   uses into a sparse buffer (stable device address), retiring idle ones. The GTT manager then
   counts the working set, not the 11.7 GB. Gain: high for the overflow. Effort: high (directory
   updates, pinning by in-flight work). Sparse bind code reusable from buffer_cache.cpp:537-574.
5. **Pipeline flood**: the planned warm-up journal (both projects do it), plus more dynamic state
   so fewer distinct pipelines exist, plus GPL fast-link for first runs (AnyPS5, idea only).
   Gain: high on second starts, medium on first. Effort: small (journal) to high (GPL).

Lower: shadPS4's tiered GC on top of our budget and idle sweep (small); AnyPS5's lazy readback
by read traps (our read-back is 0.06 MB per frame); shadPS4's sparse arena (umem already does
in-place).

### Where prior art disagrees with our approach

- **Neither project puts guest memory in VRAM behind CPU views.** Both keep it in RAM, where
  CPU reads are fast and (as memfd) observable; the GPU gets copies (shadPS4) or imports
  (AnyPS5). Our VRAM placement is what makes title CPU reads both slow and invisible to uffd, so
  a range should be in VRAM only once it is known not to be CPU-read (idea 2).
- **shadPS4 runs with GPU->CPU readbacks off by default** and most PS4 titles cope; full
  coherence for GPU results is not what titles need most.
- **Changing the import method does not help the GTT cap** (kernel facts above): only less
  GPU-bound memory does.
