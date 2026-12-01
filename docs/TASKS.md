# VKtory tasks

Open work for contributors, grouped by area. Each item has a goal, what is already known, and where to start.
Measurements and the reasoning behind them live in `docs/learnings/`; read the "Current state" section of the
topic file before you start. Every number below was measured on the reference system (AMD RX 9070 XT / RDNA4,
16 GB VRAM, Ryzen 7 5800X, 32 GB DDR4-3600 CL18 (2x16 GB), Mesa/RADV 26.3, Linux, KWin/Wayland via Xwayland, Proton 11), unless noted. Re-measure on
other hardware before you rely on one.

Ground rules that apply to every item:

- **The console is the reference.** A fix names the console mechanism it reproduces; a guess that only hides a
  symptom is not a fix.
- **Measure before you change, and after.** Single runs vary a lot (the same binary spans 42.7-51.5 ms a frame in
  one scene). Compare interleaved runs of each build, and judge by frame time, not by one thread's time.
- **Fail loudly.** A clamp, default, zero or skip of title data is either quoted console behaviour or a counted,
  logged error (see "Loud-fail counters" below). No silent fallbacks.
- **A bug item names the commit it was seen on** (`Seen on:`). Before working on it, retest on current main:
  a later fix may already have removed it.

---

## Current status (2026-11-30)

| Scene | fps | Frame time | Notes |
| --- | --- | --- | --- |
| Boat scene: world start with its cutscenes, every frame counted | **23.1** | mean 43.5 ms, p99 164 ms, max 382 ms | 2026-11-29, warm caches, one run; before the last change 20.9 fps, p50 34.3, p90 72.7, p99 194 ms |
| Prison cell scene, steady state after its cutscenes | **22-23** (one slow run 19.4) | mean 42.7-45.1 ms, p90 58-61 ms | 2026-11-29, three interleaved runs |
| House scene: free roam at the house/dock | 17.4-19.1 fps standing (2026-11-30 baseline) | | renderer CPU ~55 ms/frame (index slots ~19, draw recording ~10), GPU ~43 ms/frame; see "House scene: 30 fps" |

- How to reach and run each scene: `docs/SCENES.md`.
- Goal: a stable 30 fps (every frame at or under 33.3 ms). No scene is there yet. In the boat run, about two
  thirds of all frames were over 33.3 ms before the last change.
- Where a frame goes in the prison cell: the GPU is busy ~35 ms a present and the renderer thread is on the CPU
  ~33-34 ms a present, so both must drop to reach 30 fps. In the boat run the slowest frames are the present
  waiting for page remaps during streaming (up to ~200 ms), then renderer volume, then GPU (~30 ms a frame).
- Run-to-run spread is large: other boat runs on builds from the same day measured 20.9-25.7 fps.
- The old D3D12 path ran the same world at 62-68 ms a frame.
- VRAM peak is ~12.7-12.9 GB of 16 GB in both scenes; title memory is ~11 GB, of which ~3 GB is in VRAM.
- The prison cell numbers predate three later merges (flat title address model, arena blocks made ahead, distant
  shadow fix); it has not been re-measured since.

What renders correctly (judged against console footage and a picture gate in both scenes):

- The prison cell with ray-traced indirect light at the console's wave sizes, the ray-tracing structure builder on.
- The boat intro and cutscenes, including the shore and sea (indirect mesh dispatches fixed), the boat floating
  (shader-written textures copied back for the title's CPU), animated faces, hair, the glass jar and other dithered
  glass (helper-lane fix), the night close-up.
- Video playback (Bink), audio, saves (autosaves are written and load), free roam after the boat mission.
- Shader compilation never drops draws: a draw waits for its pipeline while a small overlay shows progress. With a
  warm shader store, compiles during play are rare (3-6 translations and ~12 pipelines a run).

Known visible issues:

- Car headlights show their glare but cast no light on the road (street lamps do).
- In long sessions (30+ minutes of mixed play) parts of the static world slowly turn black and stay black; a reload
  from a save made at that spot looks fine.
- LOD cross-fades draw both levels at every pixel (the title's per-pixel sample mask is ignored), so fades can
  look doubled or z-fight.
- Streaming dips and hitches while the world streams in, and seconds-long stalls now and then.
- Occasionally (about 1 in 5 boat test runs) the boat scene shows no world for a few frames, as if the mission
  failed and restarted.
- The first run after a translator change is slow: shaders are translated again on both sides (see "One
  translation" below).

Stability: no crash in a 45-minute play session on a build from 2026-11-29. A rare title crash and a rare GPU device
loss are open (see Stability).

---

## Performance

Goal: a stable 30 fps in every reference scene (`docs/SCENES.md`), every frame at or under 33.3 ms with warm caches. Frames that had
to translate or compile new shaders are exempt and reported separately.

### House scene: 30 fps
- **Goal:** every frame at or under 33.3 ms in the house scene (free roam), warm caches; steady state while standing
  plus every frame of a short walk counted.
- **Known (baseline 2026-11-30, standing, warm caches, 150 s):** 55.7 ms mean (p99 113), 99 % of frames over the line.
  Both walls are above 33.3 ms: renderer CPU ~55 ms a frame (index slot reads at Execute ~19 ms, draw/dispatch
  recording ~10, run_list ~7, slot reads in lists ~6) and GPU ~43 ms a frame. Frames get slower the longer the run
  goes (5-35 s: 52.4 ms, renderer 45.6; 100-150 s: 57.4 ms, renderer 54.8), mostly in the slot reads and recording.
- **Reference view: the city (maintainer 2026-11-30).** The first seconds of the house save look at the city; that is the
  hard case and the target, not the water view. Baseline, world 2-4 s: 77.8 ms (12.9 fps). Three walls run side by
  side and each must get under 33.3 ms:
  - renderer thread (vkback) 65 ms: index slot reads at Execute 25 ms, draw/dispatch recording 14.5, run_list +
    in-list slot reads ~15. Fix shape: reuse a slot's resolution across frames unless the title wrote it (today slots
    that are not views are resolved again every frame); shrink the work, threads alone did not help (prison30).
  - GPU 50 ms: per-pass split of the city view still missing (prison: RT/GI compute largest).
  - title thread ~50 ms CPU a frame, part of it ours (victory_gpu record, `slot_dedupable`, `SentSlots::send`):
    ours-vs-game split still missing.
- **Next steps, in order:** (1) one measuring run of the house city view: gpuprof armed for world 2-4 s
  (`VKB_FREC_ARM`), perf on the title thread; gives the GPU pass list and the title-thread split. (2) Up to three
  agents, one per wall: index slot reuse first (largest, best understood), then the GPU passes, then the
  title-thread recording.
- **Lead: the creep over time.** Find what grows while the player stands still (slot counts, tables, caches): it
  costs ~5 ms a frame over two minutes, and may be what the black-world report after long sessions is about. The "black world after long sessions" report came from this area.
  Also seen in normal play (2026-11-30, own save, three minutes of free roam): 18.9 -> 14.5 fps. Most of it is the
  scene (5.5k -> 7.5k draws a frame), but the cost per draw grew too: renderer 8.5 -> 10.7 ms and GPU 8.0 -> 9.1 ms
  per 1000 draws.
- **Start:** `docs/SCENES.md`, `tools/frec/frames.py`, `docs/learnings/boat30.md` (method).

### Remaps during streaming: GPU binds
- **Goal:** the present no longer waits for page remaps in the streaming phase.
- **Known:** done so far: page-mapping copies into the title's GPU-only memory (no CPU access on the console) now
  bind only on the GPU, with no host mapping (host mmap calls per boat run 650k -> 296k, mapping work 22.5 -> 15.8 s).
  What is left is the GPU side: `vkQueueBindSparse` takes ~37 s summed over ~97k flushes (~0.38 ms each). Fewer,
  larger merged bind flushes are the next lever.
- **Start:** `greenfield/umem/src/` (binds, views), `crates/victory-hle/src/modules/xmem.rs`;
  `docs/learnings/boat30.md`, `docs/learnings/stream-spikes.md`.

### Remap release behind the submission thread
- **Goal:** a finished remap is released without waiting behind `vkQueueSubmit` and sparse-bind flushes.
- **Known:** reached-to-released p99 45.7 ms, max 181 ms, 12.8 s per boat run. Also: page-mapping copies on the
  streaming queue took up to 371 ms per call in an earlier run.
- **Start:** `greenfield/vkback/src/submit.rs`, `greenfield/umem/src/binds.rs`; `docs/learnings/boat30.md`
  ("Remap steps"), `docs/learnings/title-waits.md`.

### Renderer CPU: index slots
- **Goal:** cut the ~11-13 ms a present spent resolving descriptor index slots.
- **Known:** per present ~129k slot reads, ~84k slot-cache hits, ~33k writes, and ~11.5k slots that are "not a
  view", resolved again every frame because only resolved slots are cached. No single hot spot: `slot_reads`,
  slot cache `holds`, malloc, `decode_call`, umem lookups and `ViewTable::resolve` each take 3-7 %.
- **Start:** `greenfield/vkback/src/live/slots.rs`, `greenfield/vkback/src/slotcache.rs`,
  `greenfield/vkback/src/slotwrite.rs`; `docs/learnings/prison30.md`, `docs/learnings/cpu-perf-1.md`.

### Renderer CPU: list execution and draw recording
- **Goal:** cut `run_list` (~16 ms a present in the prison cell: recording ~7.5 ms, in-list slot reads ~3.5 ms).
- **Known:** splitting work onto more threads alone has not raised fps three times; the frame is a serial chain
  (see below), so measure the whole chain.
- **Start:** `greenfield/vkback/src/live.rs`, `greenfield/vkback/src/listrec.rs`,
  `greenfield/vkback/src/live/liststage.rs`; `docs/learnings/perf-spikes.md`, `docs/learnings/vkback-live-cpu.md`.

### The serial frame chain
- **Goal:** explain and remove the ~8-9 ms per frame in the prison cell where neither the GPU nor the renderer is
  the limit (frame 43-45 ms vs GPU ~35 and renderer ~33 ms).
- **Known:** the title sends a frame within ~20 ms, the renderer then works without a gap, and the GPU starts late
  (GPU idle 7.9 ms a present: recording 2.7, handed over 1.7, not begun 2.8). The heap sync on the title's
  submitting thread is down to ~12 ms a frame; sending early sync rounds as they are found is still open.
- **Start:** `crates/victory-gpu/src/descriptor/sync.rs`, `crates/victory-gpu/src/vklive.rs`,
  `greenfield/vkback/src/frec.rs`; `docs/learnings/cpu-perf-1.md`, `docs/learnings/prison30.md`.

### Texture refill loop
- **Goal:** bound texture refills so a faster title does not mean more refill work.
- **Known:** refill "fill prepare" took 75-84 ms in burst frames of the boat run and ~10 s over all slow frames;
  ~150 textures and 10-13 MB are refilled a present in the prison cell. Refills grew 3-10x whenever the title
  delivered frames faster.
- **Start:** `greenfield/vkback/src/fill.rs`, `greenfield/vkback/src/refresh.rs`,
  `greenfield/vkback/src/texwatch.rs`; `docs/learnings/cpu-perf-1.md` ("The refill loop").

### GPU time: ray tracing and GI compute
- **Goal:** GPU time per present well under 33 ms (prison cell now ~35 ms, boat ~30 ms).
- **Known:** prison cell, serialised: RT/GI compute 11.4 ms, other compute 7.5, geometry/screen 5.4, characters 5.2,
  BVH build 2.1, refit 0.9, shadows 1.9. Biggest families: `CS_RaytracingResolve` 2.0 ms in 1,262 dispatches,
  ray binning 1.7, screen-probe trace 1.2, gathers 0.7-0.9 each. Translation cost is the main suspect: the BVH
  builder and VBuffer walkers run 3-7x the console's instruction count (waterfall loops on by-address loads), and
  large RT programs spill 120-160 registers. An earlier experiment removed most builder loops with no GPU-time
  change, so measure each step on the card. RGP works on stock RADV now that the process has one Vulkan device
  (issue #35: RX 6800, Mesa 26.3.1, `MESA_VK_TRACE=rgp` + `MESA_VK_TRACE_TRIGGER`, per-instruction timing; how in
  `docs/learnings/gpu-time.md`); a full-frame capture on the reference card is still to take.
  Issue #35 (RDNA2 thread trace of the top walker, f22a76fc, hardware node test on): once the node test's ALU work is
  gone the walker waits on memory (s_waitcnt 68 % of its time), ~37 % on two dependent loads of instance-node data
  after the node test; direct addressing for those loads gained nothing (-0.07 ms). Seen on: 3a0b738 + patches.
  Issue #43 (reference card, Series S mode against Series X): the walker dispatches take about the same time at a
  quarter of the pixels, so their cost is per-wave latency, not the number of waves; resolution is no lever on this
  path. Seen on: 1da3463 (a contributor build with open PRs, not main).
  #9 also reports many tiny latency-bound compute dispatches (400-660 us each) on a 9070.
- **Start:** `crates/victory-shader/src/emit/lower.rs`, `greenfield/tools/xlcost/` (ranking tool),
  `greenfield/tools/gpuprof/`; `docs/learnings/gpu-time.md`, `docs/learnings/xlcost.md`, `docs/learnings/prison30.md`.

### Hardware BVH node test
- **Goal:** run the console's `image_bvh_intersect_ray` / `image_bvh64_intersect_ray` on the card's own
  instruction instead of emulating it in software, on stock RADV.
- **Known:** today `emit/intersect.rs` emulates the node test (formats in `bvh.rs`). SPIR-V has no inline assembly
  and no instruction for it; RADV already has the NIR intrinsic and ACO lowering (its own ray queries use them),
  so the missing piece is a narrow SPIR-V instruction mapped onto that intrinsic in `vtn_amd.c` (the `SPV_AMD_*`
  model, not generic inline assembly: the compiler must keep handling registers, scheduling and memory waits).
  lobomfz/VIctory-xmem ships such a patch inside its patched Mesa (commit "hw rt", mixed with its memory-alias
  extension); nobody has proposed it to Mesa. Unverified: whether RDNA4 runs the console's RDNA2 node format
  exactly (xmem runs it on a 9070 XT). Steps: (1) local experiment only: our translator against a Mesa with a
  minimal patch, ray-tracing passes timed against the software test on the card; (2) only if the win is large,
  write the extension cleanly (spec text, tests) and propose it upstream; players never need a patched Mesa.
  Step 1 on RDNA2 (issue #35, RX 6800, minimal Mesa and dxil-spirv patches): the execute holding the RT walkers
  14.8 -> 13.1-13.2 ms (-11 %, ~4-5 % of the GPU frame), no faults in 19 runs. Next: step 1 on the reference card
  (RDNA4) before step 2 is decided; it also answers whether RDNA4 runs the console's node format exactly.
  Seen on: 3a0b738 + patches. Same issue: two code-generation changes (ACO minimum waves for one walker,
  `ACO_DEBUG=nosched-ilp`) each hung the GPU on that build (a UTCL2 read fault past the title window, then a ring
  reset), which suggests a translated program reads a value the console leaves undefined, so its result depends on
  register allocation; not located.
- **Start:** `crates/victory-shader/src/emit/intersect.rs`, `crates/victory-shader/src/bvh.rs`, Mesa
  `src/compiler/spirv/vtn_amd.c`, `src/amd/compiler/` (bvh64_intersect_ray_amd); xmem `patches/mesa.patch`.

### Memory placement: VRAM vs GTT
- **Goal:** GPU-heavy title pages in VRAM without making CPU access slow, and one VRAM budget for title pages and
  our own images.
- **Known:** the title's write-combined heaps (~3 GB) now sit in VRAM (-6 ms GPU a present); the rest of title
  memory (~8.9 GB cached pool and heaps) is in GTT. Putting every pool chunk in VRAM made boot unusable, because the
  title and our HLE read it through cached views at load. Planned: GTT master plus VRAM replica for pages the CPU
  rarely reads. Outside measurements (issue #9, another fork on a 9070): the 192 MB `0x280` pool is read by the CPU
  every frame (moving it to VRAM cost 36 -> 8.5 fps there), so it stays in GTT with at most a replica; of the main
  pool 1,988 MB were never touched by the CPU and 4,248 MB were, which supports moving pages on first CPU touch. The same reporter then built GTT master + VRAM replica in their fork (issue #17, prison cell, 9070): GPU-only
  VRAM copies of pool pages the CPU never touched, the CPU keeps the RAM page, the card's view goes back to RAM on the
  first CPU access. +16-21 % at 1080p/1440p (34.9 -> 42.2 fps), about 3 ms a frame per GB moved, nothing at 4K (no VRAM
  left). Free VRAM is the limit: in the open world ~1.4 GB fit (+5-9 %), with tens of thousands of pages a minute going
  back because DirectStorage rewrites them. The untouched pages are scattered (no 64 MB block without a CPU-touched
  page), so the replica works per 64 KiB page. The ~4 % of returns whose RAM page had changed before their own write
  were most likely a race in their write hooks (they did not lock the page during the copy), not verified; they have
  since moved the idea into their residency as real moves (smaller gain than the copy). The image arena keeps
  1.7-2.2 GB free inside its blocks (largest free range 138-256 MB), and texture copies duplicate ~1.8 GB of title
  bytes. Giving that slack back: only whole emptied blocks free card memory (a half-empty block gives back nothing),
  so it needs compaction out of the sparsest blocks (issue #17, from a D3D12 fork's measurements).
- **Start:** `greenfield/umem/src/lib.rs`, `crates/victory-hle/src/modules/umem.rs` (`TITLE_VRAM_MAX`),
  `greenfield/vkback/src/arena.rs`, `greenfield/vkback/src/residency.rs`; `docs/learnings/memory-placement.md`,
  `docs/learnings/prison30.md`, `docs/learnings/vram-3.md`.

### Seconds-long title stalls
- **Goal:** find what the title waits for when it delivers no frame for 0.3-2.6 s.
- **Known:** seen at 13-43 s and ~104 s into the boat run; the presenting thread is blocked, not busy (on the CPU
  18 ms of a 2,572 ms frame). Needs a stack dump of the presenting thread triggered when no title batch arrives for
  over 500 ms.
- **Start:** `greenfield/vkback/src/frec.rs`, `greenfield/wine/vkback-unix/src/lib.rs` (ptrace permission for
  dumps); `docs/learnings/boat30.md`.

### Small items
- File polling for debug triggers runs on the renderer thread at every present (6-8 `stat` calls): move it to the
  screenshot request thread (`greenfield/vkback/src/live/present.rs`).
- Every pipeline gets nine embedded immutable samplers even when it declares fewer; cost unmeasured
  (`greenfield/vkback/src/layout.rs`).
- About 9 % of sparse binds go to a CPU-only pool window the GPU never reads (`docs/learnings/known-wrong.md`).

---

## Present pacing and frame delivery

### Vsync with full-screen VRR (implemented, in review)
- **Goal:** even frame delivery without tearing, and without the double-buffered snap from 30 to 20 or 15 fps.
- **Known:** the title asks for a 33.333 ms frame interval. On a 165 Hz display that is 5.5 refreshes a frame, so
  even perfect frames alternate 5 and 6 refreshes apart; on 60 Hz it is exactly 2. The pending change uses a FIFO
  swapchain with 4 images, presents from the submission thread (the title never waits for the display), and makes
  the title window borderless full screen so the compositor enables VRR. Windowed mode goes away with it.
- **Start:** `greenfield/vkback/src/present.rs`, `crates/victory-hle/src/modules/lifecycle.rs`;
  `docs/learnings/present.md`.

### Pacing on displays without VRR
- **Goal:** on fixed-refresh displays, pace on-time frames to the title's interval, while a late frame shows at the
  next refresh rather than the next interval boundary.
- **Known:** `VK_KHR_present_wait`, `present_id` and `VK_EXT_present_timing` are offered by RADV on the reference
  system. Not started.
- **Start:** `greenfield/vkback/src/present.rs`; `docs/learnings/present.md`.

### Native Wayland presentation
- **Goal:** present without depending on winex11.
- **Known:** vkback presents into the title's own Wine window through a child X window on its own xcb connection.
  Low priority.
- **Start:** `greenfield/vkback/src/present/`; `docs/learnings/present.md`.

---

## Parity and correctness

### Headlights cast no light
- **Goal:** car headlights light the road as street lamps do.
- **Known:** the lamp glare draws, so the light source exists; the projected or spot light contribution is missing.
  Not known whether it is a regression. Start with a capture of the bad frame, then look at spot/projected light
  passes.
- **Seen on:** a build from 2026-11-29, before VKtory's first public commit. Not rechecked since; PR #19 (draws
  without a render target) may have fixed it, so retest on current main first.
- **Start:** `docs/learnings/running-the-game.md` (captures), `greenfield/vkback/src/pixprobe.rs`.

### Black world after long sessions
- **Goal:** the static world stays lit over hours of play.
- **Known:** the black areas grow over ~30 minutes of mixed play (cutscenes, day/night, location changes) and
  vanish after a reload, so it is state that goes bad, not a translation bug. Image arena size stays flat (no
  leak), but fragmentation grows (free space inside blocks 0.8 -> 2.0 GB). Suspects: texture lifetime bookkeeping
  (about 11 maps per texture, four different let-go sequences), GI/irradiance cache state, remaps. Try to force it
  early with a smaller VRAM budget.
- **Start:** `greenfield/vkback/src/residency.rs`, `greenfield/vkback/src/srclife.rs`,
  `greenfield/vkback/src/placed.rs`; `docs/learnings/memory-timeline.md`, `docs/learnings/tex-letgo.md`.

### Per-pixel sample mask for LOD cross-fades
- **Goal:** implement the console's per-quad-pixel coverage mask (`OMSetSampleMaskX`, list slot 0x470).
- **Known:** called ~75 times a frame in the world, 30 % with non-trivial masks: complementary 2x2 dither pairs
  that cross-fade two LODs. Ignored today, so both LODs draw every pixel (double draw, z-fighting, extra GPU cost).
  A Vulkan sample mask is per sample, not per quad pixel; a masked pixel-shader variant that discards by quad bit is
  the likely route (early depth then needs care).
- **Start:** `crates/victory-gpu/src/list.rs` (ignored method), `greenfield/vkback/src/pipestate.rs`,
  `crates/victory-shader/src/emit/`.

### The Series S version at parity
- **Goal:** the title's Series S version (`--console series-s`) runs as on a real Series S, as the Series X version
  runs as on a Series X (AGENTS.md "Goal", maintainer 2026-12-01).
- **Known:** the launcher passes `--console series-s` through to the title (victory-hle `xgame.rs`), but
  `tools/play.sh` selects it with `VKTORY_CONSOLE=series-s` since PR #74 (the run folder's `console.txt` says
  which version ran); no reference scene, screenshot set or validation run covers it here yet; every run and measurement of ours so far is the Series X version. A contributor's
  Series S validation run (issue #67) found one error the Series X version does not show (07033, fixed by PR #69). Issue #43 measured Series S
  mode on the reference card: the geometry passes scale with its lower resolution, the RT/GI walkers do not.
- **Next:** the standard scenes, the validation run
  and loud summary in Series S mode, and a list of what differs from the Series S console.
- **Start:** `crates/victory-hle/src/modules/xgame.rs`, `tools/play.sh`, `docs/SCENES.md`.

### Ray tracing and GI parity
- **Goal:** the ray-traced lighting matches the console.
- **Known:** the structure builder now gets valid headers and the prison cell is lit with directional bounce light.
  Open: a structure checker for box and child pointers (headers are checked), whether streamed structures are ever
  unpacked twice, and whether unbound pages in the title window should read as zero nodes (deliberate, not proven
  against the console). A side-by-side with console footage of the cell lighting is still to do.
- **Start:** `greenfield/vkback/src/rtcheck.rs`, `crates/victory-shader/src/bvh.rs`;
  `docs/learnings/wave-scan.md`, `docs/learnings/gi-chain.md`, `docs/learnings/instance-node.md`.

### Vulkan validation errors
- **Goal:** the house scene runs under the Khronos validation layer with no errors, so the validation run
  (AGENTS.md "validation run") can demand zero instead of "nothing new".
- **Known:** first baseline on 2026-11-30 (house, 52 world s; core checks, thread safety and shader checks, errors
  only): 28 distinct errors (most fixed since by PRs #18-#28; what is left is listed). RADV accepts all of them today, which is why nothing looked wrong. Until each is fixed
  it stays on this list, and the validation run accepts only the errors listed here. Remove a line with its fix.
  - Descriptor limits: every stage counts 12,910,592 resources against `maxPerStageResources` 8,388,606
    (`VkGraphicsPipelineCreateInfo-layout-01688`, `VkComputePipelineCreateInfo-layout-01687`,
    `VkRayTracingPipelineCreateInfoKHR-layout-03428`); owner "Descriptor heap as one array, not seven typed ones".
  - A 128 GiB buffer; the device maximum is 4 GiB (`VkBufferCreateInfo-size-06409`). Splitting the window into
    2 GiB sparse buffers at contiguous capture addresses works mechanically (one bias), but a title storage view of
    2 GiB + 64 KiB starts at a segment boundary and crosses the seam (`VkDescriptorAddressInfoEXT-range-08045`,
    `VkDeviceAddress-size-11364` with `WIN_SHIFT = 31`), so views must be splittable too; the split alone is not a
    fix (issue #58).
  - A colour attachment whose view format differs from the pipeline's (`B10G11R11_UFLOAT` view, `A2B10G10R10_UNORM`
    pipeline: `vkCmdDraw-dynamicRenderingUnusedAttachments-08910`), issue #37. Seen on: 73ee0ab (RX 6800 XT, not the
    house scene).
- **Start:** the validation run in `docs/tools.md` ("Vulkan validation run"); `greenfield/vkback/src/dev.rs`
  (device features), `greenfield/vkback/src/layout.rs`, `greenfield/vkback/src/present.rs`.

### Pool-empty asserts patched away
- **Goal:** the title's pools never run full, so the loader no longer has to silence the title's own "pool empty"
  check; the patch, its switch and its site list are deleted.
- **Known:** when one of the title's fixed-size pools has no free slot, the title stops on an `int3`. With
  `VICTORY_POOL_NO_ASSERT=1` (set by every run setup today) the loader turns those `int3`s into NOPs, so a full
  pool returns null instead: two sites named in the loader plus 2,622 inlined allocator copies, which need a
  per-build site list. This hides a title assert (AGENTS.md: a crash beats a good-looking wrong run), and a
  caller that does not expect null may fault later. The fill it was made for (`INSTANCE_LIST` at 45000/45000 in
  the opening cutscene, ~frame 950) came from the old D3D12 host dropping culling work, which this renderer no
  longer has. Step 1: count the sites hit instead of patching them (boat with cutscenes, house); if no pool
  fills, delete everything. If one does, find why (on the console it does not) and fix that; a stopgap that
  stays meanwhile finds the sites in the loaded executable itself instead of reading a list.
- **Start:** `crates/victory-loader/src/hooks.rs` (`disarm_pool_asserts`, `POOL_ASSERTS`).

### Pipeline and view state gaps
- **Goal:** apply every pipeline and view state the title sets, or count it loudly.
- **Known:** an audit listed state the old D3D12 path applied that vkback did not: depth bounds, alpha to coverage,
  primitive restart, fragment shader interlock (ROVs), viewports beyond the first, stencil-aspect views, component
  swizzles (A8, X8), integer-correct clears. Some were ported and are not used in the reference scenes; check each
  row's current state before starting.
- **Start:** `docs/learnings/parity.md` ("Ranked gaps"), `greenfield/vkback/src/pipestate.rs`,
  `greenfield/vkback/src/viewdesc.rs`.

### Descriptor heap as one array, not seven typed ones
- **Goal:** the title's descriptor heap maps to Vulkan the way the console has it: one array whose slots hold any
  kind of view, within the device's `maxPerStageResources` (8,388,606).
- **Known:** the console's heap is plain memory (slot × 32 bytes) with no declared size and no types. Vulkan arrays are
  typed and sized in the layout, so vkback declares one array per descriptor type (set 0, bindings 0-6), each
  `heap_slots` long (1,245,184, the count the title passes to `CreateDescriptorHeap`), plus the raw twins on
  bindings 4/5. Every slot is reserved once per type although it holds one view at a time: 12,910,592 descriptors per
  stage after PR #34, 54 % over the limit (the per-stage validation errors in "Vulkan validation errors"). RADV accepts
  it today; another driver may refuse the pipelines. The layout is made at startup, before the title creates its
  heap, so `heap_slots` is a constant checked against the title's count.
- **Options:** `VK_EXT_mutable_descriptor_type` (one array of mutable descriptors, as vkd3d-proton does), or
  `VK_EXT_descriptor_heap` (D3D12-style heaps without typed arrays or a declared size, the closer match to the
  console). RADV on the reference system offers both. Check what each needs from victory-shader's descriptor
  addressing and the raw twins before choosing; the change touches every translated shader (TRANSLATOR_VERSION bump,
  whole-store diff).
- **Renderer cost** (issue #44, reference card, standing in the world): slot reads at Execute ~12 ms of the
  renderer's ~37 ms a present; the ~170k slots the title rewrites a frame also cost ~13 ms on the title's submitting
  thread (victory-gpu `sync_heaps`) before vkback sees them. One array takes out both halves. Seen on: 1da3463
  (a contributor build with open PRs, not main).
- **Feasibility (issue #57, a contributor's pass on the reference card):** RADV accepts set 0 as one mutable binding
  of `heap_slots + RAW_TWIN` = 3,342,336 with all seven types in its list: stride 32 bytes, layout 106,954,752 bytes,
  ~3.34M per stage, under the limit (probe in PR #68). The backend half (extension, feature, one binding, 32-byte
  records) is easy. **The blocker is the translator:** dxil-spirv makes one bindless `OpVariable` per (kind, format,
  descriptor type) at the binding dxil-probe's remapper gives it (`greenfield/vkback/tools/probe.cpp`, `B_SAMPLED=0 ..
  B_UBO=6`), and differently typed variables on one binding are not allowed in SPIR-V. So the port needs either
  (1) one bindless variable of raw 32-byte records with the shader reading the type (a lowering change in our
  dxil-probe / dxil-spirv path), or (2) a raw-device-address descriptor scheme without those variables, or
  `VK_EXT_descriptor_heap`. But vkd3d-proton (`libs/vkd3d/state.c` ~8168-8195) puts SRV, UAV, buffer, image and
  usually CBV views into **one** `VK_DESCRIPTOR_TYPE_MUTABLE_EXT` binding with shaders from the same dxil-spirv:
  differently typed variables on one set/binding are valid descriptor aliasing in Vulkan when each statically used
  one matches the binding's (mutable) type list. If that holds here, the port needs only the remapper's binding
  constants pointed at the one binding, not a lowering change; proof first: one shader with two aliased types under
  validation. **Proof done (issue #57 comment, PR #68 tests):** a sampled image and a storage buffer on one
  `MUTABLE` binding pass `spirv-val --target-env vulkan1.3` and pipeline creation under validation with an empty
  log, so aliasing holds on RADV + dxil-spirv and the translator is no longer a blocker: the port is the remapper's
  binding constants plus the backend.
  **Runtime facts (issue #57, `vk-mutprobe` on the reference card):** a mutable slot holds one descriptor at its
  start (ACO loads the 32-byte slot once); within a family every op works on one descriptor (an image descriptor
  serves sampled and storage, a buffer descriptor serves texel, raw SSBO and UBO), but reading an image descriptor
  through a buffer op or the reverse, or a half-written slot, **faults the GPU** (twice), where the console reads
  defined garbage. So a strict one array risks device loss on any kind mismatch and can hold only one family's null.
  Proposed shape: two mutable family bindings as vkd3d-proton's `VKD3D_BINDLESS_MUTABLE_TYPE_SPLIT_RAW_TYPED`
  (`state.c` ~8174-8203): images at `heap_slots`, buffers (both texel types, SSBO, UBO) at `heap_slots + RAW_TWIN`;
  4,589,577 per stage (01688/01687/03428 go), set 0 89 MiB, 3 write positions instead of 9, nulls per family.
  Open before a game run: structured reads of a non-R32 texel-form descriptor. **Design decision open (the
  maintainer's: two families, one array, raw records or raw addresses), before any code.**
- **Design notes:** issue #57 has a checklist (one mutable binding of `heap_slots + RAW_TWIN`, the translator's
  binding constants, `maxMutableDescriptorSize`, null records per type, `SlotMasks`, translator version + store diff).
- **Seen on:** a535d5c (validation run of PR #34).
- **Start:** `greenfield/vkback/src/layout.rs`, `desc_counts` (`lib.rs`), `descjob.rs`; vkd3d-proton's
  mutable-descriptor setup (`device.c`, `resource.c`).

### Descriptors read at record time
- **Goal:** answer whether snapshotting descriptor words when a list is recorded differs from the console, whose
  GPU reads them from memory at execution.
- **Known:** a title that rewrites a descriptor after recording but before execution would see a difference. Not
  checked whether this happens.
- **Start:** `crates/victory-gpu/src/descriptor/`, `greenfield/vkback/src/descjob.rs`.

### Destroy order
- **Goal:** no list reads a slot naming a resource vkback already destroyed.
- **Known:** 1-2 hits a run (one destroyed 38 ms earlier in the same frame). Either stale table entries the shaders
  never sample, or a destroy applied ahead of an earlier-recorded list.
- **Start:** `greenfield/vkback/src/lib.rs` (object destruction), `crates/victory-gpu/src/maporder.rs`.

### Null views read an unfilled image
- **Goal:** a null SRV/UAV (resource 0) reads 0, through the robustness2 null descriptor like every other empty slot.
- **Known:** `slotwrite.rs:421` calls `null_view` (`imgview.rs:42`), which makes a 1x1 image per view dimension
  with no fill, so what it reads is not proven to be 0; the same function writes null descriptors
  (`write_null_slot`) for every other "nothing there" case, and the device has `nullDescriptor`. Check the old
  D3D12 path's null-view handling first (rule 8), then `resource == 0` -> `write_null_slot`; delete `null_view`
  and its `nulls` cache.
- **Start:** `greenfield/vkback/src/slotwrite.rs`, `greenfield/vkback/src/imgview.rs`.

### Silent defaults for title values
- **Goal:** a title value outside D3D12's set fails loudly (rule 32) instead of becoming a default.
- **Done (#82):** unknown blend factor, blend op, sampler address mode and copy footprint format now count a rule-32
  error (D3D12's ADD and CLAMP are explicit arms).
- **Known (left):** `pipestate.rs` clamps the render-target count to 8 silently (`pipejob.rs` indexes past it; use
  `beyond_d3d12` where the description is decoded). The extra words of the ListResetX, CopyResourceX and
  CopyTextureRegionX records are ignored (`live.rs`, "not decoded yet"): decode them or show they carry nothing.
- **Start:** the sites above.

### CopyResource onto itself
- **Goal:** find out why the title calls CopyResource with the same resource as source and destination
  (D3D12 requires two different resources; vkback skips it, the console's result, and reports it loudly:
  "CopyResource onto itself").
- **Known:** seen in a contributor's validation run (`VUID-vkCmdCopyImage-pRegions-00124` before PR #24), not yet
  in ours. The picture does not depend on it: the bytes stay as they were.
- **First:** check our side before calling it a title bug: the HLE decoding of the console call's arguments (which
  registers or stack slots hold destination and source; does the console form take extra arguments?) and that both
  ids are the title's resource objects. Only if the decoding is right, look at the title's caller.
- **Start:** `greenfield/vkback/src/live.rs` (`Call::CopyResource`), the HLE side that records the call,
  `greenfield/vkback/src/lib.rs` `copy_resource`.

### Newly made images show empty for a frame
- **Goal:** an image the title creates is visible to the next draw that uses it, as on the console.
- **Known:** the stats line counts "slot of an image made while batches sent before it ran: null until they ran
  (victory-gpu show_new_later)": a new image's slot stays null until earlier GPU work has run, about 2,600 times
  in 3 s while playing. In play on 2026-12-01, objects popped in or went black for what felt like one frame and
  were fine again; this is the candidate, not proven (the F9 mark came seconds later). First: F9 or a capture at
  the moment it happens, then match the null slots to the objects.
- **Start:** `crates/victory-gpu` (`show_new_later`), `greenfield/vkback/src/slotwrite.rs`.

### Loud-fail counters
- **Goal:** every clamp, default, zero or skip of title data is either quoted console behaviour or a counted error.
- **Known:** an inventory of ~330 sites exists; ~90 now report through one sink, and `VKB_STRICT=1` aborts on the
  first error with a stack. Next: run both reference scenes under strict mode, rank what fires, fix the causes.
  `XMemGetWorkingSetStatistics` is suspected to over-report the title's usage ~2x, which could change the title's
  own streaming or LOD choices.
- **Errors that fire today** (a normal play run, prison save, 2026-11-30; each needs its cause found and fixed, or
  shown to be what the console does and turned into a note):
  - "buffer view not on 4 bytes over no title memory (null)": 16 logged. Views at addresses in pages the title
    never mapped, or mapped a minute later (words with a zeroed low dword).
  - "buffer view not on 4 bytes past its title memory (tail reads 0)": 4 logged. An unaligned view whose tail runs
    past the title memory it starts in; cause not looked at yet.
  - "buffer view of an unknown buffer": 2 logged. A view of a buffer the renderer has no record of.
  - "title memory by address at or past the title window's end (shaders read 0, stores dropped)": in 10 runs
    (agent runs, 11-29/11-30). A shader address past the end of the title window.
  - "buffer view not on 4 bytes: title memory gone before its copy (stale copy read)": in 4 runs. The view's own
    copy outlived the title memory it was made from.
  - "mapping past the end of the address directory (shaders read 0 there)": 43,000-49,000 hits in two play sessions
    on 2026-11-29. A page mapping beyond the directory that resolves shader addresses.
  - "address 0 handed to the GPU: root address (maintainer word 0x104)": about 1,000 hits in the same two sessions.
  - "view of a resource without an image": 63 logged in one prison session on 2026-12-01, 51-141 in sessions on
    2026-11-30 (none in the house validation runs). A view names a resource destroyed tens of ms to seconds earlier
    (the message says when). Open: the title using a view of a destroyed resource, or our destroy order (see
    "Destroy order"); check which before handling it.
  - "memory copy over memory that is not committed": seen in the house scene. A copy whose range includes
    uncommitted title memory.
  - "pipeline with a program whose lane branches stayed per lane": owned by "Wave-wide regions with per-path
    descriptors" below.
- **Guarded, never fired:** "label write into memory umem does not back (dropped)" (`landing.rs` `write_label`): a
  bottom-of-pipe label write into memory umem does not back. Never seen in our runs, so it stays a loud error. On
  the console the GPU writes it and the title polls the value; if a run ever shows it, the console behaviour to
  reproduce is a deferred write: record (address, value, timeline serial) and apply it from a worker once the serial
  completes, with a counted timeout. Prior art: XCL `hle/d3d12x/cpu_writes.rs` (per-queue fence, writes applied in
  submission order; without it a title there hung after its second frame). Re-implement with umem's timeline, not
  their D3D12 shape (issue #72). Seen on: 541713298 (main, read).
- **Start:** `greenfield/umem/src/loud.rs`, `crates/victory-hle/src/loud.rs`, `crates/victory-hle/src/modules/xmem.rs`;
  `docs/learnings/loud-fail.md`.

### The title exits with code 1 seconds after reaching the world
- **Goal:** find why the title's main thread returns 1 shortly after world entry, and fix the cause.
- **Known:** issue #16 (RX 9070 XT, Mesa 26.3.1): 7 of 7 runs reach the world and end 5-22 s later with
  `title exited with 1`, no panic, no device loss, no error line. We saw the same signature twice on 2026-11-27
  (~15 s after the world; `docs/learnings/shader-store.md`, `docs/learnings/exposure-pair.md`), not since, and a
  45-minute session on a 2026-11-29 build ran without it, so it is not proven fixed. The line means the title's
  entry point returned (`apps/victory/src/run.rs`); the CRT exit, terminate and abort paths are hooked and would log
  their own line with the caller.
- **Next:** catch the return: log the title threads' last HLE calls and the caller chain when the entry point
  returns, then find the title code path that chose 1 (a failed check of something we answer: a file, a service,
  a memory or GPU query). Ask #16's reporter for the logs listed in the reply.
  A contributor's investigation (issue #16, reference card, GE-Proton11-15): one run hit a stack overflow on
  `title-main` (1 MiB reserve from the image); an 8 MiB reserve removed that line but 2 of 3 runs still exited ~40 s
  after the world, so the stack is at most one instance. With `WINEDEBUG=+process` the child logs no
  `NtTerminateProcess` and none of our exit lines, and the parent `start.exe` reports exit code 1 after the child is
  gone: the process may end on the Unix side, not through the title's entry point. No amdgpu ring timeout.
  `VICTORY_STACKS` (suspends threads) adds a nested exception in Wine's SIGUSR1 handler: an artifact, not the cause.
  Rechecked on: b53e3b5 (main; issue #16 comment): a scripted camera walk from the house save ended with exit 1
  ~16 s after the world, 0.75 s after a turn, during a burst of first-bind pipelines and shader translations for
  newly visible geometry (the last present was the frame before the burst); nothing in the validation log, the loud
  summary or dmesg. Each new view direction brings such a burst, so it is a repro, not one key.
- **Start:** `apps/victory/src/run.rs`, `crates/victory-loader/src/windows.rs` (`spawn_main`),
  `crates/victory-hle/src/modules/kernel.rs`.

### Every exit closes the unix gate first
- **Goal:** no process exit lets Wine unwind a thread that is inside a unix call, so a teardown never adds
  `panic in a function that cannot unwind` (from `vkback_unix::live_done`) on top of the real cause.
- **Known:** `crates/victory-gpu/src/unixgate.rs` lists the exit paths that close the gate; the loader's detach-deadline
  `end_process` does too since PR #64 (`close_no_alloc`). Left: a crash of our own code (issue #60).
- **Start:** `crates/victory-gpu/src/unixgate.rs`, `crates/victory-loader/src/threads.rs`, `apps/victory/src/run.rs`.

### The title drops to one draw a frame (boat runs, after a cutscene)
- **Goal:** find why the title sometimes draws only one draw a frame (a black screen) and, once, never leaves it.
- **Known:**
  - Boat: about 1 in 5 gate runs show a few such frames (looks like a mission fail and retry); not proven to be new.
  - Free play, 2026-11-30: at the end of a cutscene, where control goes to the character, the title went to one draw
    a frame at a steady 30 fps and stayed black for 32 s until the window was closed. The renderer was healthy (all
    fences reached, no waits, no warnings). Reloading the same save went through: one second of one-draw frames, then
    normal. So the title waits on something at that handoff (streaming, an async call, audio?).
  - Lead: the XAsync completion race fixed in the cool_fox fork is present in ours (see the fork notes).
- **Next time it hangs:** keep the game open and take thread stack dumps of the title: they show what it waits on.
- **Start:** `greenfield/tools/frec/frames.py`, `docs/learnings/boat30.md`.

### Phone calls, TVs and reverb through the audio DSP
- **Goal:** everything the title sends through the audio DSP is heard as on the console, at the console's level.
- **Known:** in phone calls the caller's side was silent (the player's lines and the ring tones played; this item
  first had it the wrong way round, maintainer 2026-12-01). The world's speakers (TVs, phone
  calls) and the reverb returns go through the audio DSP's convolutions alone; our DSP module completed every
  convolution with silence, so they were silent.
- **Done (2026-11-30, verified in the game the same evening):** mono 1024-frame convolutions are computed,
  ported from trustno1 eca45ac / foxhound 4349ab56e (`docs/learnings/fork-compare.md`); the impulse-response
  layout and the algorithm are written down in `docs/learnings/dsp-convolve.md`. Left silent loudly (counted
  at activation, `crate::loud`) instead of silently: stereo and 512-frame convolutions, other block
  transforms, an impulse response not in the coprocessor's layout, and non-finite words in a response or a
  block's input. Scaling is the textbook 1/2048 (`VICTORY_DSP_GAIN`, default 1); the fork's by-ear 2.0 was
  refused per rule 15. A session runs ~9-10 streams at once, which cost ~40 % duty on the title's audio
  thread (mean 1.2-1.4 ms a block) and broke the audio up — the work now runs on one worker thread per
  stream (`victory-dsp-convolve`): the worker builds the convolution from the response's activation-time
  copy (parse and allocations off the audio thread), computes the queued blocks, and publishes the
  completion after the output, exactly the tolerance the title's status-block polling is built on ("one
  block later", late commands counted as overruns); the title's audio thread only copies the input into the
  queue. Verified in the game (23:39 run): mean 110-220 µs a block on the workers, ~10 % aggregate duty, no
  worker failures. The MAC loop is AVX2+FMA (1.7x; the loop is memory-bound). Per-block compute time is
  logged every ~10 s (`audio DSP convolve:` line) against the 21.3 ms block budget. The remaining slight
  breakup is not this item's: its four F9 marks (2026-12-01) all landed on 57-237 ms frame stalls (one
  655 ms into a frame) while the convolution compute stayed at or under 2 ms, and an 85 ms PipeWire buffer
  changed nothing (`docs/learnings/dsp-convolve.md`) — it belongs to the slow-frame and streaming topics.
- **Next:** settle the gain from the hardware, not by ear (rule 15): read the schedule block's word 0xFFFFACE1 for
  the hardware's scaling, or compare against a console reference; then make it a constant and drop
  `VICTORY_DSP_GAIN`.
- **Start:** `crates/victory-hle/src/modules/dsp.rs`, then `audio.rs`.

---

## Shader translator

Route today: console RDNA ISA -> victory-shader -> DXIL -> dxil-spirv -> SPIR-V -> RADV.

### New direct SPIR-V translator (planned)
- **Goal:** translate console ISA -> IR -> SPIR-V directly, with no DXIL and no dxil-spirv, and delete the old
  route once the new one covers the shader store.
- **Known:** fresh architecture; clean, correct parts of victory-shader may be copied in. Design requirements:
  buffer device addresses for title memory (the flat title window); a first-class wave/EXEC model, where every
  instruction class that ignores EXEC (lane writes/reads, DPP, swizzles) is either covered or excluded by a test;
  wave-wide regions with per-path descriptors (see below); the console's 64-lane wave is a property of the IR,
  not of the host, and every cross-lane operation and lane mask goes through one lowering step, so wave64 emulation
  on 32-lane hosts (NVIDIA, Intel Arc) can be added later as a second lowering without re-architecting. The RDNA4
  wave64 path pays nothing for it, and none of it is built now (issues #1, #3). Steps: (1) design doc covering IR, wave model, address
  model and test plan; (2) skeleton, ray-tracing walkers first; (3) full store coverage plus on-card tests; (4) the
  old translator stays only as a differential reference; (5) switch over and delete the old crate and dxil-spirv.
  Not started; planned after the 30 fps work.
- **Start:** `crates/victory-shader/src/` (reference), `greenfield/vkback/translate/`,
  `docs/learnings/shaders-dxil-spirv.md`, `docs/learnings/flatimpl.md`, `docs/learnings/distshadow.md`.

### Loop limits: no silent cuts
- **Goal:** no translated loop is cut short where the console runs it to the end, and any cut that stays as a
  hang guard is a loud, counted error. After the new translator above: built into it, not retrofitted into the
  DXIL route.
- **Known:** every translated loop is left after N iterations per entry, and the lane leaves the program (a
  pixel is discarded); nothing records it, so a cut shows only as a wrong picture. Defaults per stage: pixel
  128, vertex and mesh 256, compute 4,096 (set 2026-11-24/26 because loops over data the host had not
  mirrored yet hung the GPU until the driver reset it; marked as a shortcut). Every run setup today also sets
  `VICTORY_SHADER_LOOP_LIMIT=4096`, which makes it 4,096 for all stages. Steps: (1) report each cut (a counter
  and the shader/loop id in a small buffer the renderer reads after each frame, logged as an error); (2) run
  the reference scenes and list which loops are cut; (3) fix the causes (data not there yet), then raise or drop
  the limits; a guard that stays logs every hit. The switch goes with step 3.
- **Start:** `crates/victory-shader/src/emit/lower.rs` (`count_iteration`, `abort_block`, `LOOP_LIMIT`) as the
  reference for the new translator; `crates/victory-shader/src/emit/mod.rs` (`loop_limit`).

### Wave-wide regions with per-path descriptors
- **Goal:** the 22 store shaders that keep per-lane branches (the console runs them wave-wide) translate
  wave-wide.
- **Known:** the game uses 5 of them: `CS_RaytracingResolve` (two variants), `CS_AlphTransmissionPrefilterMip`,
  `CS_Alpha_Schedule`, `CS_ProjDecalResolve_Scalarized`. Cause: resource tracking prunes descriptor phis by the
  lanes that reach an access, but in a wave-wide region every lane reaches every block. Each pipeline built from
  such a program is counted at run time (loud error "pipeline with a program whose lane branches stayed per lane").
  Fix: guard-aware reach in resource tracking plus waterfall detection. Fold
  this into the new translator if that starts first.
- **Start:** `crates/victory-shader/src/resource.rs`, `crates/victory-shader/src/emit/`;
  `docs/learnings/distshadow.md`.

### DPP and swizzles reading inactive lanes
- **Goal:** model the console's result when DPP16/DPP8 or `ds_swizzle` read an inactive source lane (zero or old
  value, or fetch-inactive).
- **Known:** neither case is modelled; in a per-lane region a non-running source is undefined.
- **Start:** `crates/victory-shader/src/emit/lower.rs`.

### Distant-shadow residue
- **Goal:** explain one remaining burst of out-of-window reads in `CS_RTDistantShadowTrace32`.
- **Known:** after the lane-write fix (from millions of bad accesses per 150 presents to one burst), 64 accesses
  remain in one boat run, at a BLAS base of -FLT_MAX read as an instance: a bounds sentinel or empty slot that the
  console never follows, or an EXEC-ignoring op that is not covered yet.
- **Start:** `greenfield/vkback/src/flatviews.rs` (past-window report), `docs/learnings/distshadow.md`.

### Register spills and waterfall loops in RT programs
- **Goal:** bring the heaviest RT programs closer to the console's code size (see "GPU time" above).
- **Known:** ranking by GPU ms x code-size ratio: ray binning (3.1x, 339 loops), BVH refit (4.9x), distant shadow
  trace (122 spilled registers), BVH copy (6.9x), screen-probe trace (3.5x). Uniform root-buffer accesses are
  lowered as per-lane lookups.
- **Start:** `greenfield/tools/xlcost/`, `crates/victory-shader/src/emit/lower.rs`, `crates/victory-shader/src/spill.rs`;
  `docs/learnings/xlcost.md`.

### On-card tests on the Vulkan path
- **Goal:** run the translator's ~100 on-card tests through the Vulkan route the game uses.
- **Known:** today they are Windows-only and run translated DXIL through host D3D12 under Proton, so they test
  instruction semantics but not vkback's binding model. One test (`rdna_forms`, "mad_legacy: written alike") fails
  and has not been investigated.
- **Start:** `crates/victory-shader/src/emit/host.rs`.

---

## Architecture cleanups

### One translation
- **Goal:** vkback alone translates shaders and computes the descriptor slot reads at execute time; the PE-side
  translation, `draw::State`, `shader_cache` and pipeline bookkeeping go.
- **Known:** every shader is translated twice today, with two caches, two keys and different settings. After a
  translator change the PE side alone retranslated 1,573 shaders in the boat run (~112 s CPU, 8-10 cores busy). The
  check: identical slot sets on the same scene before and after.
- **Start:** `crates/victory-gpu/src/draw.rs`, `crates/victory-gpu/src/shader_cache.rs`,
  `greenfield/vkback/src/live/liststage.rs`.

### Texture images that differ from their title memory
- **Goal:** every texture image holds what its title memory holds after its fill.
- **Known:** a `shot.texcheck` at one house-save view found four images with fewer non-zero bytes than their title
  memory: a 1024x1024 BC7 mip chain (title 18.7 % non-zero, image 1.2 %), two 512x512 BC7 chains (22.9 % against
  5.7/5.8 %) and a 49 KB float table (28 % of bytes differ), issue #59. Either a fill is partial or the image was
  filled from another texture's bytes. Seen on: feb6d04 (a contributor build); recheck on main first (AGENTS.md
  rule 37). `VKB_VALDUMP` could not patch the pass ("no Int64 type").
  Rechecked on: a2d52e2 (main, BCPack tables set; issue #59 comment): three textures (2,088,960 / 522,240 /
  522,240 B), both sides ~100 % non-zero now, but 86-98 % of the bytes differ. With both sides full, a layout
  difference (tiled against linear) is as likely as a wrong fill: check what layout `texcheck` compares first. Its
  report lines did not reach vk.log before the run ended (the bins were written).
- **Next:** confirm `texcheck` compares like with like (tiling); then name the textures by id and compare their fill
  against title memory.
- **Start:** `greenfield/vkback/src/texcheck.rs`, `greenfield/vkback/src/fill.rs`.

### One texture entry
- **Goal:** one `TexEntry` per texture with one `let_go` / `forget`, and one slot-retry type that always uncaches.
- **Known:** texture state is spread over ~11 maps; four let-go paths each skip different entries; three
  slot-retry queues. A candidate contributor to long-session bugs. ~1.5-2 days, medium risk; needs a picture check.
- **Start:** `greenfield/vkback/src/lib.rs`, `greenfield/vkback/src/residency.rs`, `greenfield/vkback/src/srclife.rs`,
  `greenfield/vkback/src/placed.rs`, `greenfield/vkback/src/arena.rs`.

### One tiling and format table
- **Goal:** console tiling and format facts in one place (victory-formats), re-exported where needed.
- **Known:** `greenfield/frame/src/tiling.rs` duplicates `crates/victory-formats/src/texture.rs` and has already
  drifted (three formats exist only in victory-formats, so the HLE can describe a layout vkback cannot fill). Six
  format tables in total; one computes the wrong bytes per pixel for four formats. Low risk, ~1 day.
  The DXGI-to-Vulkan table is one since PR #77 (`fmt::dxgi`; frame's `vkformat.rs` is gone), and a test holds its
  bytes per texel to the layout table, except the depth-stencil formats (combined Vulkan texel vs the console's
  depth plane).
- **Start:** the two files above, `greenfield/vkback/src/fmt.rs`.

### The renderer outside `diagnostics`
- **Goal:** the vkback recorder and transport build unconditionally; the `diagnostics` feature keeps only real
  diagnostics.
- **Known:** the only renderer route compiles only with `--features diagnostics` (about 200 cfg sites), so every
  build uses it.
- **Start:** `crates/victory-gpu/src/lib.rs`, `crates/victory-gpu/Cargo.toml`.

### Slim victory-gpu
- **Goal:** remove D3D12-era layers no run uses.
- **Known:** opt-in paths nobody enables (`port_descriptors.rs`, 519 lines; `titlewrite` + decode, ~1,100 lines),
  a test-only `Written::Value`, root-signature tests that fail on every run because the host D3D12 serializer is
  gone, write watching requested on every title reservation although nothing reads it (removal decided).
  victory-gpu's own shader cache (`shader_cache.rs`, 578 lines, set up at every start by `apps/victory/src/run.rs`
  `use_shader_cache`, read by `pipeline.rs`, `queue.rs`, `vklive.rs`) is the D3D12 path's: vkback has its own store
  (`vkback/src/shader.rs` `cache_folder`, keyed on every translator switch). Its hand-kept switch list misled a PR
  review (#36, 2026-12-01). Check what of it a run still reaches, then delete it (or keep only what vkback calls).
- **Start:** `crates/victory-gpu/src/`, `crates/victory-hle/src/modules/xmem.rs` (`MEM_WRITE_WATCH`).

### The root workspace's rustc lints everywhere
- **Goal:** greenfield and greenfield/wine deny `unsafe_op_in_unsafe_fn` and `unused_must_use` as the root workspace
  does, and xtask's lint-table check covers the rustc table too.
- **Known:** with the lint on, ~95 unsafe operations inside `unsafe fn` bodies need their own `unsafe {}` block and
  SAFETY note, most in umem-unix, umem-pe and vkback-unix (issue #41). Mechanical. Seen on: 2dd59da.
  An attempted pass (issue #41 comment): ~39 sites in umem, then vkback/frame, ~16 in the wine crates. Not a scripted
  mass wrap (wrapping a `let` changes scope; each site needs its own SAFETY note): file by file, umem first,
  compiling after each.
- **Start:** `Cargo.toml` (`[workspace.lints.rust]`), `greenfield/Cargo.toml`, `greenfield/wine/Cargo.toml`.

### victory-hle's switches in the toggle inventory
- **Goal:** every environment switch victory-hle reads is in `greenfield/tools/policy/toggles.txt` with its owner,
  reason and removal at its definition, and the policy test enforces it (AGENTS.md rule 2).
- **Known:** the toggle walk in `greenfield/vkback/tests/policy.rs` covers only `greenfield` and
  `crates/victory-gpu` (`ROOTS`), so victory-hle's switches (`VICTORY_DSP_*`, `VICTORY_XMA_DUMP`,
  `VICTORY_AUDIO_CAPTURE`, ...) are never checked: 44 `VICTORY_*` names there are not in `toggles.txt`, and
  listing one fails the test because nothing in `ROOTS` reads it (issue #65). Seen on: 2e913f9d3 (main, counted).
  Since PR #79 the walk covers victory-hle and its 28 switches are listed, so a new one can't slip in unlisted.
  Most definitions give a reason but no owner or removal condition yet.
- **Next:** give each switch an owner and a removal condition at its definition, or delete it (rule 2). First the
  `ab` ones whose question looks answered (default on, `0` turns off): `VICTORY_MAP_LEAN`, `VICTORY_SECTION_WINDOW`,
  `VICTORY_INPLACE_COMMIT`, `VICTORY_PORT_CONSTANTS`, `VICTORY_DSP_CONVOLVE`. `VICTORY_DSP_GAIN` falls back to its
  default when the value does not parse, which rule 2 now forbids, and it tunes a constant (rule 9b).
- **Start:** `greenfield/vkback/tests/policy.rs`, `greenfield/tools/policy/toggles.txt`, `crates/victory-hle/src/`.

### One unix library
- **Goal:** fold the older `umem-unix` / `umem-pe` pair into `vkback-unix`; one loader, one table of call codes.
- **Start:** `greenfield/wine/`, `greenfield/wine/codes.rs`.

### Code for cases nothing produces
- **Goal:** no handling for formats, values or callers that cannot occur (AGENTS.md "Less code wins", existing
  code too); where the case is impossible, it fails loudly instead.
- **Known (sweep 2026-12-01):**
  - ~~Format arms no producer reaches~~ removed by #83.
  - Items with no caller: `zero_range` (`lib.rs:1907`), trait `GpuMemory` (`frame/src/backend.rs:168`),
    `Warm::is_known`, `vicrec` `Entry::is_draw`, `umem` `Memory::lookup_table`, the `_unused` stub (`lib.rs:4244`),
    the unread `_sample` parameter of `view_for`.
  - Slot-mask arms for slots >= RAW_TWIN (`descjob.rs:97,115,123`) and the clamp at `lib.rs:827`: slots are
    refused at `heap_slots` (1,245,184 < 2^21). With `VKB_HEAP_SLOTS` a constant, one assert replaces them.
  - Decode and replay arms for capture record kinds the recorder no longer writes (`BarrierGroups` 47,
    `CopyPageMappings` 104 in `frame/src/decode.rs`, `frame/src/replay.rs`): delete once no kept capture predates
    the switch.
  - Fallbacks for a failed worker-thread start (`tape.rs:248,320,343`, `submit.rs:302`): a run that cannot start
    its threads is broken; fail loudly at start instead.
- **Start:** the sites above; one small change per group, a validation run at the end.

### Oversized files
- **Goal:** every file under the 1,500-line limit, and the size check covering every crate in the game build.
- **Known:** `greenfield/vkback/src/lib.rs` 4,385 lines (a split by responsibility is mapped out),
  `crates/victory-shader/src/emit/lower.rs` 14,481, `crates/victory-shader/src/resource.rs` 4,064,
  `crates/victory-hle/src/modules/xmem.rs` 3,437. The size check only covers greenfield and victory-gpu.
- **Start:** `greenfield/vkback/tests/policy.rs`.

### Dead and answered toggles
- **Goal:** remove switches that have only one used setting, and the byte-watch probes that overlap `VKB_WATCH`.
- **Known:** 16 switches with an answered question or a single used setting are still read (sweep 2026-12-01; PR #81
  removed `UMEM_BIND_COALESCE`, `VKB_ARENA_BLOCK_MB`, `VKB_CLEAR_CONVERT`, `VKB_HEAP_SLOTS`, `VKB_KEEP_DESTROYED` and
  `VKB_LINEAR_INPLACE`): `VKB_FAULT_SITES` (gone), `VKB_GPUCMP` (gone), `VKB_MARKS`
  (marks only in a profile frame and vk-replay), `VKB_MERGE_PASS` (on), `VKB_NARROW` (on; 5 branches in `sync.rs`),
  `VKB_PIPE_THREADS` and `VKB_TRANSLATE_THREADS` (constants), `VKB_PRESENT_CALL` (off), `VKB_ROOT_VRAM` (off),
  `VKB_STATS` (pick always on or off), `VKB_SYNC` (precise only; global and title-all go), `VKB_TEX_LAZY` and
  `VKB_TITLE_KIND` (vk-replay, default), `VKB_TEX_POLL` (off, the pre-texwatch poll path goes), `VKB_WINDOW`
  (constant), `VKB_XOR_DETILE` (on). Value in brackets: what stays. Also stale switch names in docs: `lib.rs:502`
  `batch` says VKB_BATCH (it is `!VKB_SYNC_OPS`), `watch.rs:5` VKB_WATCH_ZERO (read nowhere), `srclife.rs:43`
  "spill off" (the switch is gone).
- **Start:** `greenfield/vkback/src/switches.rs`, `greenfield/tools/policy/toggles.txt`, `docs/learnings/cleanup.md`.

### Event stream
- **Goal:** one definition of the event stream (vicrec's format) shared by the recording side and vkback live;
  decode once only if a measurement shows the cost.
- **Start:** `greenfield/vicrec/`, `crates/victory-gpu/src/record.rs`, `greenfield/vkback/src/live.rs`.

### Retire the file-capture toolchain
- **Goal:** delete everything that only reads capture files.
- **Known:** captures to a file (`VICTORY_RECORD`) were removed on 2026-11-29 and no capture is left to read, so
  these tools have nothing to run on: vkback's `vk-replay`, `vk-texdiff` and `vk-restore-test`; frame's
  `frame-decode`, `-indirect`, `-passes`, `-replay`, `-textures` and its examples; the capture-only parts of
  `frame` (`Replayer`, `memrestore`, snapshots), `vicrec::restore`, the capture fill in `vkback/src/tmem.rs`,
  and the `VKB_*` switches only they read. Kept: vicrec's event format (vkback live streams the title's calls
  in it), `vk-store`, `vk-xlcost`, `greenfield/tools`. Check each live maintainer before deleting (scan, tmem and
  residency share types with live). The one-shader hang repro (`VKB_TEST_SHADER`, dummy descriptors) comes back
  only when needed, as a small tool that reads the shader store.
- **Start:** `greenfield/vkback/src/bin/`, `greenfield/frame/`, `greenfield/vicrec/src/restore.rs`,
  `greenfield/tools/policy/toggles.txt`; `docs/learnings/replay-and-capture.md`.

### Texture writes without page guards
- **Goal:** detect title writes to textures without page guards (1.5-4.6 ms a frame of refresh work, and a race),
  for example from the title's own copy/upload calls plus GPU-written ranges; then retire the page watch from the
  Vulkan build.
- **Start:** `crates/victory-gpu/src/watch.rs`, `greenfield/vkback/src/texwatch.rs`.

---

## Tooling and run setup

### Build and run scripts: from minimal to complete
- **Goal:** the scripts in `tools/` (build.sh, build-dxil-probe.sh, store-warm.sh, play.sh, proton-run.sh,
  lock.sh, driven by `vktory.conf`) grow into the one way to build, run and measure: scene starts from a save,
  a measure mode (no shots, build lock held, fixed world window), warm caches, shot points.
- **Known:** the first version builds everything into one folder and starts a manual run with the standard
  switch set. The measurement helpers `greenfield/tools/frec/` (flight recorder reader, samplers) and
  `greenfield/tools/gpuprof/` are in the repo; scene starts, the picture gate and the measurement harness are not.
  vkback finds rect-gs next to translate-dir; a translate-dir copied alone brings back a triangle-grid artifact.
- **Start:** `tools/`, `docs/learnings/running-the-game.md`, `docs/learnings/picture-gate.md`, `docs/tools.md`.

### BCPack tables from the player's own files
- **Goal:** players get the BCPack format tables (`VICTORY_BCPACK_TABLES`) without anything shipping in the repo.
- **Known:** the decoder needs the format's constant tables (entropy models, rank tables, BC7 control words,
  dictionaries); they are not in this repository (docs/asset-policy.md). A raw search of the title's executable
  and DLLs did not find them as one block. A piecewise search (2026-11-30: the 30 distinctive 32-byte windows of
  the table file, also widened to 32 bits and byte-swapped) found none of them in the executable or any DLL: the
  title carries no BCPack decoder. `gameos.xvd`, the console OS image, is an encrypted XVD (header flags; 8.0
  bits/byte), so it cannot be searched without console keys. On the console the decode may run in the hardware
  decompression block. The remaining source is the GDK's BCPack tools, available only to GDK licensees.
- **Start:** `crates/victory-formats/src/bcpack.rs` (`Tables::parse` documents the file layout).

### Picture gate
- **Goal:** every run judges its own picture at fixed shot points against approved references.
- **Known:** the design and judge exist (tile SSIM, crop exposure, histogram, "scene present"). Open: wait until
  the picture is stable before judging (geometry streams in late under load), report loading-screen shots as "no
  evidence" rather than failures, refuse a reused run directory, one reference set holding both scenes.
- **Start:** `docs/learnings/picture-gate.md`.

### Lockstep title clock
- **Goal:** repeatable screenshots of the same scene: each present advances the title's clock by a fixed 1/30 s.
- **Known:** designed (census of the title's time sources, ~15 time-import wrappers, shots keyed by title frame).
- **Start:** `docs/learnings/picture-gate.md` (section A).

### Present overlay as a list of items
- **Goal:** the compile-progress line becomes the first of several overlay items drawn on the swapchain image
  after the title's output (for example an aim mark for pixel probes).
- **Start:** `greenfield/vkback/src/present/`, `greenfield/vkback/src/pipewait.rs`.

### Failing and flaky tests
- **Goal:** a clean test run.
- **Known:** a victory-hle save-game link-limit test needs an NTFS temp folder; an xmem test is flaky (failed 1 of
  2); the victory-gpu root-signature tests (see Slim victory-gpu).
- **Start:** `crates/victory-hle/src/modules/xgamesave.rs`, `crates/victory-hle/src/modules/xmem.rs`.

---

## Stability

### Title crash: upload-chunk node list
- **Goal:** find and fix the corruption behind a rare title crash.
- **Known:** a use-after-release of a title upload chunk's node list: words in a released chunk get zeroed (often
  the first 12 bytes, the size of an indirect dispatch's arguments), and the title crashes when it walks the list
  to reuse the chunk. Earlier one crash per 2-3 world minutes; not seen in a recent 45-minute session, so the
  current rate is unknown. Corrupted words of the same pattern also show up as invalid views (nulled and counted
  today). Best lead: GPU writes through a raw UAV view that starts at the heap base.
- **Start:** `docs/learnings/title-crash.md`, `docs/learnings/memory-timeline.md`.

### Rare device loss on a command buffer page
- **Goal:** explain a one-time GPU page fault (SQC data read of a command-buffer page) during streaming.
- **Known:** not reproduced in 7 runs (~16 world minutes), including runs under the validation layer with GPU-assisted
  descriptor checks and a descriptor-buffer sentinel; none of vkback's own candidates is supported by evidence. Turn
  on the bind log in long runs so the next fault decodes.
  **Reproduced on another card (issue #75):** RX 9060 XT (RDNA4, GFX1200), Mesa 26.3.1, Proton Experimental 11,
  4K output, warm store, standing in the open world: 2 of 3 long runs fault, SQC data read with `PERMISSION_FAULTS 3`
  in RADV's own VA range (`0x80001e96a000`, `0x80001e800000`; kernel: thread `vkback-submit`), then device loss.
  Series X faulted ~6 min after world entry, **Series S ~30 s after** (the fastest repro so far). Not a title-window
  address; loud summary shows only owned kinds. Seen on: 445a596 (first on d084757).
  **Decoded (issue #75, bind log, Rechecked on: 7a713d2; 16 GB card):** Series S faults 3 of 3 runs at the same page
  `0x80001e800000` after ~750-800 presents. No bind ever covers that page (no unbind either): a stray read into a
  hole of RADV's 32-bit window, not a freed object. The only large object below is one 235.0 MiB buffer at the
  window base (`0xffff800000000000`, length `0xeb00000`); the fault is 488 MiB past its start. *Guess, not measured:*
  235 MiB is our descriptor set 0 with the seven typed bindings (issue #57), so this would be a scalar descriptor
  load at an index ~16M slots past the heap (`heap_slots` 1,245,184): a garbage or mis-scaled slot index in a
  translated shader.
  **Reproduced on the reference card (2 of 2 Series S runs, boat and prison starts, main 440caf954):** GPUVM fault at
  `0x80001f000000`, device lost at present ~920. Bind log: two 235.0 MiB buffers in the 32-bit window, the descriptor
  buffer before and after `use_direct_descriptors` moves it (the first, at the window base, is unbound; the second
  at `0x0f800000` stays, ending `0x1e300000`); nothing ever covers the fault page, 13 MiB past the second's end.
  (The fault address being twice the second buffer's was a coincidence; see the RDNA2 log below.) vkback's own
  descriptor-buffer offsets are 0 (tape.rs). Next: find the dispatch/draw that faults (the last submission's pipelines; a bound check on
  descriptor indices in a diagnostics build) and whether its index or its base is wrong. Runs: <scratch>/ss75.
  **Third card (issue #75 comment):** RX 6650 XT (RDNA2, 8 GB): Series S always faults seconds into loading, Series X
  never; same SQC data read, `PERMISSION_FAULTS 3`, at `0x800023000000`, device lost at present 820.
  **Its bind log (Seen on: 900b465) rules out "twice the address":** the descriptor buffer is `0x11100000` long
  there, moved to `0x11200000`, ending `0x22300000`; the fault is `0xd00000` (13 MiB) past that end, **the same
  distance past the end as on the reference card** (`0x1e300000` -> `0x1f000000`), with a different buffer size.
  So: a read a fixed number of bytes past the end of the moved descriptor buffer, not a descriptor-size-scaled
  index (that would scale with RDNA2's bigger descriptors). The RX 9060 XT faults (`0x1e800000`, `0x1e96a000`) are
  5-6.4 MiB past the same end. Its cursor image freezes after the loss on X11 (xmonad), probably the GPU
  reset's effect on the display; a clean quit leaves it fine.
- **Start:** `greenfield/vkback/src/desccheck.rs`, `greenfield/vkback/src/cbpool.rs`;
  `docs/learnings/cmdpool-fault.md`, `docs/learnings/device-loss.md`.

### Renderer failure handling
- **Goal:** a stopped renderer ends the process with the reason in the log and the exit code, instead of leaving the
  title waiting forever; a failed submit without device loss cannot leave a fence value that is never reached.
- **Start:** `greenfield/wine/vkback-unix/src/lib.rs` (landings), `greenfield/vkback/src/submit.rs`.

### Long sessions and VRAM headroom
- **Goal:** hours of play without VRAM pressure on the desktop.
- **Known:** at ~14 GB of VRAM use the compositor once failed to pin a framebuffer and the desktop froze (before
  textures could spill to GTT). Spilling now replaces refusals, but driver-internal VRAM grew 0.45 -> 2.7 GB with
  texture churn in one measurement. Keep room for the compositor on both heaps, and track memory by owner over long
  runs (`UMEM_MEMREPORT=1`).
- **Start:** `greenfield/vkback/src/residency.rs`, `greenfield/umem/src/memreport.rs`; `docs/learnings/vram.md`,
  `docs/learnings/vram-3.md`.

### Save calls on the title thread
- **Goal:** the save submit no longer blocks the title thread (~72 ms per save today); async queue termination and
  per-callback threads behave as on the console.
- **Start:** `crates/victory-hle/src/modules/xgamesave.rs`, `crates/victory-hle/src/modules/xasync.rs`;
  `docs/learnings/save.md`.

---

## Windows + NVIDIA (fork)

Native Windows 11 on an NVIDIA RTX 4090, no Wine. Windows execution comes first; keeping the Linux + AMD path
unchanged is preferred (compile-time or startup seams, no vendor branches in hot paths) but not a gate, and
Linux validation comes later. Milestone 1 is correctness: the title boots, plays its intro and renders the
prison cell and the boat start with no loud-fail errors. Performance is milestone 2. Findings and probe results:
`docs/learnings/windows-nvidia.md`.

**Status (2026-12-01, branch `win/m1`, 6780e86):** **M1 is closed** (the user's call, 2026-12-01): the title
boots, plays its intro and renders the world (the house scene and its balcony) with no device loss (item 2) and
no loud-fail lines (run 20261201-101902); BCPack textures decode with the local tables file, which `play.ps1`
passes from `$VKTORY_BCPACK_TABLES` in `vktory.local.ps1` (44c2a0a). Left open from M1, after M2: the validation
leftovers (item 3), the scenes (item 4: the user's save is past the prison cell and the boat start, so the house
stands in for them until a new save reaches them) and the wave32 leftovers (item 5). The world runs at ~1.2 fps
(~810 ms GPU per frame): M2 (items 6a, 6) is next. Upstream is merged up to f6ce4d0 (6780e86; earlier 007d2c0,
open PRs #18-#27 cherry-picked, #23 in part). Commits since a6910a5 are mostly unsigned (the user's call); sign
them again before any push. Run: `scripts\play.ps1` (store warm, autopress until the world; `-RunSecs N`); a screenshot
without F9: create `<run>\shot.req`; a stuck run's stacks: `cdbX64 -p <pid> -c "~*kc 60; qd"` with
`-y <bin>;greenfield\wine\target\release;target\diag` (WinDbg is installed).

### Next, in order
1. **Noise textures: the BCPack tables (local test, nothing committed).** *Done 2026-11-30 (run 204004):* with
   a local tables file (77,982 bytes, not 73,902 as this item said; outside the repo) passed as
   `play.ps1 -Extra @{VICTORY_BCPACK_TABLES='<file>'}`, BCPack requests decode and the noise is gone (house and
   balcony shots); the control run without them (204437, same build) has it again. Open: the public justification and how players get the file ("BCPack tables from the
   player's own files"); which BC7 dictionary index reading the console uses (a one-pixel lead,
   `docs/learnings/windows-nvidia.md` "BCPack textures with the tables").
2. **The read fault that still loses the device.** *Done 2026-12-01:* it was vkback's own overlay shader
   (present/blend.frag): helper lanes outside the panel read 4 GiB past its buffer; fixed by a bounds check
   (learnings "The read fault was vkback's overlay shader"). The notes below are the hunt that led there.
   - **Goal:** no device loss in a 5-minute world run.
   - **Known:** runs 195652, 201147, 202438: `READ_INVALID` at GPU 0x66_4a7e_f000 / 0x67_31a6_0000 (vkback's
     own objects, 0x60-0x67xx_xxxx on NVIDIA) or 0x11eab6000 (driver-internal), each with an
     `INSTRUCTION_POINTER_FAULT` line, which is only the faulting shader instruction's address. The write fault of
     the same kind was a copy past an image's end, found by matching the address to the driver's binding log.
     Suspect: a shader reading an image or buffer already freed or past its end ("image destroyed or superseded
     while descriptors show it" is counted in those runs).
   - **Start:** run with `-Extra @{UMEM_BINDLOG='<file>'}` until it faults; find the `va bind`/`va unbind`
     lines around the address (the object ending right below it, or unbound shortly before); then that object's
     life in vkback (`arena.rs`, `retire_image`, `placed.rs`).
   - *2026-11-30:* done that way (run 211125, `faultwho.py`): **nothing was ever bound at the fault address**
     (0x67_345f_7000, 3.4 GiB above vkback's highest object), so it is not a freed object. It is a read of an
     empty address: a title address past the window on a path that does not guard it, or a descriptor that runs
     past its buffer. 2 losses in 9 runs of 100-300 s. Next: `VK_NV_device_diagnostic_checkpoints` to name the
     draw or dispatch (learnings "The read fault").
   - *2026-11-30, run 230918 (checkpoints):* the GPU stopped after a list's `end` mark with no later
     checkpoint reached: the faulting shader is in vkback's own work between lists (setup jobs: fills, GPU
     detile, clears; or the present), not a title program. Run 232110 with setup checkpoints (2b8789a): not a
     setup job either. Next: a checkpoint in the present's command buffer (present.rs, present/scale.rs).
   - *2026-12-01, crash dumps (99137c1):* the losses are "Shader Instruction Error" in **mesh shaders**
     (several per loss, at world entry); ruled out: derivatives, SetMeshOutputs, indices, shared memory, root
     views off 4 bytes. Next: the Aftermath Monitor with shader binaries + debug info, so the dump names the
     faulting instruction (learnings "The crash dump names the shaders").
   - *Superseded 2026-12-01:* those mesh-shader losses came from the diagnostics' `ENABLE_SHADER_ERROR_REPORTING`
     (every run with it, none without; umem leaves it out now). Back to the `READ_INVALID` (~1 run in 5); with the
     crash dump on, its next loss names the shader.
3. **A validation run on Windows.** *Run 2026-11-30 (before the 6780e86 merge); M1 leftover, after M2.*
   - **Goal:** the Khronos layer's errors on NVIDIA that upstream's list (above, "Vulkan validation errors")
     does not have; each is a device-loss or wrong-picture candidate here.
   - **Known:** core checks worked here (they found the D16S8 crash); GPU-assisted checks crashed (internal
     error). `docs/tools.md` "Vulkan validation run" has the environment variables. The 2026-11-30 run (house
     scene, core checks) reported **27 distinct VUIDs**:
     - *Probably fixed by the merge, not yet rechecked:* `VkSparseMemoryBind-memory-02730` (sparse windows
       declared no handle type; upstream #52, with `os::EXPORT` in 6780e86);
       `VkPhysicalDeviceMeshShaderFeaturesEXT-primitiveFragmentShadingRateMeshShader-07033` (#69);
       `VkShaderModuleCreateInfo-pCode-08740` / `-08742` (compute derivatives SPIR-V without the extension
       enabled; #33).
     - *Known and accepted on NVIDIA:* `VkSparseMemoryBind-memory-01096` (GTT memory, type 3, bound into a
       sparse window whose mask allows only type 1: the out-of-spec route the umem self-test checks at start).
     - *Open:* `vkBindImageMemory-memory-02728` (images bound to exported title memory declare no handle type;
       #30 covers only linear in-place images); 18 `VkPipelineLayoutCreateInfo-*` limits (descriptorType-03017
       ... -06939, pSetLayouts-03037 ... -03042: set 0's 1,245,184-slot bindings exceed NVIDIA's 1,048,576
       per-stage and per-set limits; issue #57's one-array heap may answer it);
       `VkBindSparseInfo-pSignalSemaphores-03249` (a bind signals the value already pending on its timeline,
       997); `VkBindSparseInfo-pWaitSemaphores-03250` and `VkSubmitInfo-pSignalSemaphores-03242` (a timeline
       semaphore at `u64::MAX` is then waited at 7 and signalled at 8); `VkDescriptorAddressInfoEXT-range-08045`
       (a 2 GiB storage-buffer descriptor at 0x4f_8000_0000 covered by no buffer);
       `RuntimeSpirv-meshAndTaskShaderDerivatives-10153` (mesh shaders use derivatives; NVIDIA lacks
       `meshAndTaskShaderDerivatives`).
   - **Start:** a new run on 6780e86 or later with
     `play.ps1 -Extra @{VK_INSTANCE_LAYERS='VK_LAYER_KHRONOS_validation'; ...}`, house scene; compare with the
     list above (the 2026-11-30 output is not in the repository).
   - **Rechecked 2026-12-01 on 6e423ce** (runs 20261201-132354 with replicas, 132739 without; the same 27 distinct
     VUIDs in both). Gone since 2026-11-30: `VkSparseMemoryBind-memory-02730`, `...-07033`, `VkShaderModuleCreateInfo-
     pCode-08740`/`-08742`, `vkBindImageMemory-memory-02728`, `VkBindSparseInfo-pSignalSemaphores-03249`,
     `-pWaitSemaphores-03250`, `VkSubmitInfo-pSignalSemaphores-03242`. New, not investigated:
     `RuntimeSpirv-shaderDenormPreserveFloat64-06298`, `VkGraphicsPipelineCreateInfo-renderPass-06062` and `-06582`,
     `VkImageCreateInfo-pNext-01443`, `VkImageViewCreateInfo-pNext-02662` and `-usage-08931`,
     `vkCmdDrawMeshTasksEXT-blendEnable-04727`, `vkCreateSampler-maxSamplerAllocationCount-04110` (vkback's
     `sampler_cache` should keep it under 4000). Still: 01096, 08045, 10153 and the 18 `VkPipelineLayoutCreateInfo-*`.
4. **M1 scenes.** *M1 leftover, after M2.* Screenshots of the prison cell and the boat start against the Linux
   reference; list what differs (`shot.req`). The user's save is past both; the house scene stands in until a new
   save reaches them.
6a. **VRAM replicas of the pages the GPU writes (2026-12-01; done, step 1).** Built: one owner of CPU page protection
   (46876c8, victory-gpu `pageprot.rs`) and replicas (6e423ce + the review fixes after it): vkback proposes the pages it
   binds as unordered views, the PE side drops coherent (`PAGE_GRAPHICS_COHERENT`) and kernel-pinned pages and takes the
   CPU access away, umem copies and rebinds under a gate; a CPU touch brings a page back (not promoted again). On by
   default on Windows (`UMEM_REPLICA_MB`, 6144), off elsewhere. Measured A B B A in the house: 1.83 -> 2.53 fps, GPU
   536 -> 386 ms a frame; ~741 MiB of replicas, ~1,330 pages brought back (at load). Validation: the same 27 VUIDs
   with and without. Learnings windows-nvidia.md, "VRAM replicas of the pages the GPU writes".
   - **Known gaps (not seen in the runs; each a wrong-picture or lost-write candidate):** kernel *reads* of title
     buffers (WriteFile and similar) are not hooked and fail on a replicated page; a page promoted while a synchronous
     ReadFile into it runs is not serialised against it; linear textures bound in place (vkback `imgmake.rs`,
     `memory_of`) use the master's memory directly, so one over a replicated page diverges; vkback's `read_synced`
     waits for all submitted GPU work (no synced read seen yet); `PROPOSED`/`COHERENT`/`PINNED` are never pruned
     (a freed and reused address is not proposed again).
6c. **umem's GPU test `span_of_follows_view_changes` fails on Windows** (seen on a36c376 and 6e423ce): the test
   binary ends at "vkQueueBindSparse failed for batch 3 (1 binds): ERROR_VALIDATION_FAILED_EXT", alone or with the
   others (`cargo test -p umem --test gpu`); the other 13 pass with `--skip span_of_follows_view_changes`. Not looked
   into.
6b. **Step 2: the memory the CPU writes and the GPU reads (M2, next).** The BVH refit is half the frame now (245 ms,
   `BVH_CopyForBVHUpdate` 212 ms): it reads memory below 4 GiB and the write-combined heap, which the title's CPU writes
   every frame. Replicas there need the CPU's writes carried to the replica before the GPU uses them (the guards' write
   watch, 4 KiB parts, copies at each submission; pages both sides write). A design change: grill it first.
5. **Wave32 leftovers.** *M1 leftover, after M2.* Five compute pipelines do not run (three need 64 lanes, two do not translate for a
   32-lane host) and some keep lane branches per lane ("wave-wide branches in a thread group of several console
   waves"). readmet3xt-lab/foxhound (GPL-3) has `with_pair_meetings` for the latter. A port is a big decision:
   grill it first (CLAUDE.md).
6. **Performance (M2).** ~2.5 fps in the world after 6a (2026-12-01; next 6b). Before 6a: ~1.2 fps with real data (the 8-11 fps runs read zeros; learnings "Where
   the GPU time goes in the world"; the IrradianceCache gather takes 116 ms against 0.7-0.9 ms on RADV). The
   first measurement is done: exported memory, every title chunk, reads at 21-27 GB/s (winmem-probe `gpu-bw`),
   hence 6a. After 6a: the standard measurement (AGENTS.md "Performance measurements") in the house scene with
   `VKB_CHECKPOINTS=0`, then what the gpuprof attribution shows next.

### Phase 0: feasibility probes (no game)
- **Goal:** a go/no-go per risk before writing port code.
- **Known:** the title-memory probes are done (`greenfield/tools/winmem-probe`; results in the learnings file):
  exported memory mapped by Windows at the title address, with GPU device address = title address and aliases on
  both sides, works for all three kinds; sparse windows cannot hold CPU-visible memory; one descriptor across
  allocations reads correctly. The wave census is done: all programs translate for a 32-lane host, and 137
  compute programs come out wrong or unusable (see "Console wave64 on 32-lane hosts"). Every feature bit the live
  device uses is on. Phase 0 is complete.

### Build on Windows
- **Goal:** everything a run needs builds natively for `x86_64-pc-windows-msvc`, with PowerShell scripts in
  `scripts/` (`build.ps1`, `build-dxil-probe.ps1`, config in the git-ignored `vktory.local.ps1`).
- **Known (2026-11-30):**
  - Done:
    - `victory.exe`, translate-dir, rect-gs, vk-store and the whole greenfield workspace (umem, vkback,
      frame, vicrec) build on Windows. The unit tests of frame, umem and vkback pass there, and so does vkback's
      policy test (which now compares paths with `/` on every host).
    - The OS seams are `umem/src/os.rs` (handles, views, placeholders, protection, clock) and
      `vkback/src/os.rs` (thread clocks, the title's counter, reads of own memory, RenderDoc, cache and data
      folders, process liveness).
    - Fixed on the way: the pipeline cache and the shader store used `$HOME` (unset on Windows; now
      `%LOCALAPPDATA%`), the pipeline cache's stale-temp cleanup asked `/proc` whether a process lives (on
      Windows it would delete a running process's file), and rect-gs is found with the platform's executable
      suffix.
  - Open:
    - `vkback.dll` (see the bridge).
    - `build-dxil-probe.ps1` has not run yet: it needs CMake on PATH.
    - Five shader-store tests are ignored on Windows: their stand-in tools are `sh` scripts.
    - `scripts/play.ps1` is still the D3D12-era leftover.
- **Start:** `scripts/`, `tools/build.sh`, `greenfield/umem/src/os.rs`, `greenfield/vkback/src/os.rs`.

### PE to renderer bridge
- **Goal:** the same `victory.exe` runs under Wine and on Windows.
- **Known (2026-11-30): done.**
  - `victory_gpu::unixgate::load` is the one loader. Under Wine it loads the unix library as before. On Windows
    it loads `vkback_unix.dll` (beside victory.exe; `VICTORY_UMEM_SO` overrides) with `LoadLibraryW` and calls
    its exported `__wine_unix_call_funcs` through a native dispatcher, with the same entries and the same codes
    (`greenfield/wine/codes.rs`). An op past the table is refused.
  - `unixgate::under_wine` is the one Wine check (xmem.rs uses it).
  - vkback-unix builds as that DLL. The first experiment's amdgpu entries answer ENOSYS there, and the
    installed tools are looked up under `%LOCALAPPDATA%\victory\vkback` with `.exe`.
  - Proven by `unixgate::tests::the_native_bridge_calls_the_library` (OP_HELLO through the DLL).
  - Open: the HLE turns umem on only under Wine (`umem::enabled`). On Windows it stays on the inherited
    native section paths until "Title memory on Windows" is done.
- **Start:** `crates/victory-gpu/src/unixgate.rs`, `greenfield/wine/vkback-unix/src/lib.rs`.

### Title memory on Windows (umem)
- **Goal:** title memory at the title's addresses for the CPU, and at `title address + bias` for the GPU, as on
  Linux.
- **Known (2026-11-30): built and tested on the card, not yet in the game.**
  - umem (`os_windows.rs`): each chunk is Vulkan memory exported as `OPAQUE_WIN32`. Windows maps it as one view
    per 64 KiB title page, a grid of placeholders: no title operation ever cuts a view, so nothing can fault in
    a gap while a range is remapped. Below 64 KiB is a loud error.
  - The GPU side: binds into sparse windows as on Linux, with the CPU-visible memory bound out of spec. Bias
    0x40_0000_0000, windows of 64 GiB; the title window is windows 0 and 1, made first.
  - `selftest.rs` checks at start that the windows are at the bias and back to back, and that CPU-visible
    memory bound into a window reads back on the GPU.
  - HLE (`hostmem.rs`, only on Windows itself; Wine unchanged): umem is on there too, and every reservation is
    committed whole as under Wine.
    - A reservation is a placeholder first; umem maps its grid in. What umem does not take becomes in place,
      with commit and write watch, what was asked.
    - Pool views go straight into their placeholders, and the pool's window is a placeholder at 2^39.
    - A release frees every placeholder of the grid.
    - The title's `VirtualProtect` and `VirtualAlloc(MEM_COMMIT)` over umem's memory go page by grid page (one
      call across two views fails on Windows).
  - Tests on the RTX 4090: umem gpu 12, sparse_mode 14, lib 15; victory-hle 167, including
    `umem_backs_gpu_allocations` run alone against the DLL (`UMEM_TEST_SO`).
  - Open:
    - the game itself;
    - the per-submission cost of many allocations under WDDM, and the bind rate in the stream-in
      (5-15k views a second, 24-34 us a bind here);
    - the title's `VirtualQuery` sees one region per 64 KiB view.
- **Start:** `greenfield/umem/src/os_windows.rs`, `selftest.rs`; `crates/victory-hle/src/modules/hostmem.rs`,
  `xmem.rs`, `umem.rs`.

### Title memory by address in shaders (the title window)
- **Goal:** the translated shaders' by-address reads (`TITLE_ADDRESS_BITS`, vkback `flatviews.rs`) on Windows.
- **Known:** as on Linux, the 64 views cover the title window, now made of two sparse windows. Only the view at
  the seam crosses from one window to the other, which works out of spec (winmem-probe `span`) and is checked at
  start. Unbound pages read zero, as on Linux. The in-spec route remains buffer device addresses in the
  shaders, planned for the direct SPIR-V translator.
- **Start:** `greenfield/vkback/src/flatviews.rs`, `crates/victory-shader/src/emit/shader.rs`
  (`TITLE_ADDRESS_BITS`).

### Presentation and input
- **Goal:** present into the title's window on Windows.
- **Known (2026-11-30): built, not yet run in the game.**
  - The presenter's window-system part is `present::native::Native` (open, surface, follow, resize, close):
    `xcb.rs` on Linux (our child window in Wine's whole window, the code that was there) and `win32.rs` on
    Windows (the title's HWND, `VK_KHR_win32_surface`, its state read each frame: `IsWindow`, `IsIconic`,
    `GetClientRect`). From the swapchain on, nothing changed.
  - The PE side hands over the HWND itself on Windows (`vklive.rs` `send_window`; under Wine the X window from
    `__wine_x11_whole_window`).
  - F9 already comes from the PE side (victory-hle `gameinput.rs`), so nothing was needed there.
- **Start:** `greenfield/vkback/src/present.rs`, `present/win32.rs`, `present/xcb.rs`,
  `crates/victory-gpu/src/vklive.rs`.

### Console wave64 on 32-lane hosts
- **Goal:** compute, mesh and task programs run with console semantics on 32-lane subgroups.
- **Known:** victory-shader lowers wave64 compute programs onto two host waves of 32 that exchange through LDS
  (`host_max_wave() == 32`). The host wave size is part of the shader cache key (`host_settings`).
  - Wave census over the whole dump: every program emits for a 32-lane host. Mesh, pixel and vertex programs need
    no particular wave size, so vkback's forced 64-lane mesh/task stages (`pipejob.rs` `stage_size`) only have
    to go on 32-lane hosts.
  - Of the 1,166 console wave64 compute programs, 20 still require 64 lanes and 10 take an approximate
    per-half-wave form (the "local waves" fallbacks change which lanes share a wave: not console behaviour).
    107 keep lane branches per lane that a 64-lane host takes wave-wide.
  - Milestone 1: on 32-lane hosts, translations use `VICTORY_WAVE_LOCAL=idiom` (no approximate forms), and vkback
    refuses a pipeline whose program still requires 64 lanes: a counted, logged error. Only the refused programs
    the standard scenes use become translator work. Programs that keep lane branches per lane are accepted and
    counted, as on the reference.
  - Built (2026-11-30), not yet run in the game:
    - vkback `host.rs` reads the device at start. Without 64-lane subgroups it sets `VICTORY_HOST_MAX_WAVE`,
      `VICTORY_HOST_RDNA` and `VICTORY_WAVE_LOCAL=idiom` in the process (victory-shader `set_vkback_host` reads
      the first two; translate-dir inherits them; all three are in the translation cache key). A value
      already set that disagrees with the device is a loud error.
    - `pipejob.rs` `stage_size` on such a host: mesh/task ask for no size. A compute stage that declares a size
      the device runs gets it; one that declares none gets the driver's; one that still requires more is
      refused and counted (`WAVE_REFUSED`).
  - Open: the start-up check of the title-window view that crosses the seam of the two 64 GiB windows (it
    needs a compute shader in vkback; winmem-probe `span` proved the read on this driver). It matters only for
    title memory around 64 GiB.
  - First validation: the D3D12 on-card tests (wave64, VALU, waterfall), which run natively on Windows.
- **Start:** `crates/victory-shader/src/emit/mod.rs` (`host_max_wave`), `lower.rs` (`exchange`),
  `greenfield/vkback/src/pipejob.rs`.

---

## Recently done (2026-11-28 to 2026-11-30)

- Continuous integration on Linux: `.github/workflows/ci.yml` (no GPU) runs `tools/build.sh`, clippy with
  `-D warnings` in all five workspaces and the native tests; greenfield and wine carry a copy of the root's clippy
  table, kept equal by xtask's `lint_tables_match`.
- D3D12 host path removed: vkback standalone is the only renderer (victory-gpu 107.6k -> 21.1k lines).
- Flat title address model: the GPU reads all title memory through one window at title address + constant; the old
  page directory and copy numbers are gone (~1,000 lines net removed); reads past the window are counted.
- Distant-shadow walkers fixed: lane writes and reads by number inside per-lane branches now run wave-wide.
- Glass and dithered-discard pixel shaders: killed lanes stay as helpers, as on the console (521 shaders changed).
- Indirect mesh dispatches with a zero dimension no longer dropped (black shore and sea).
- Ray-tracing structures: per-dispatch tables now come from GPU-visible memory, so builder headers are valid; RT
  structure views carry their address.
- The title's write-combined heaps in VRAM; descriptor heap sync batched (prison cell 18-19 -> 22-23 fps).
- Image arena blocks made ahead on their own thread (boat 20.9 -> 23.1 fps, p99 194 -> 164 ms).
- Textures spill to GTT instead of being refused when VRAM is full (1 refusal against 12-18k in a run under
  pressure); partial fills read mapped pages and zeros elsewhere; copies whose source pages are gone are freed.
- Present downscale uses an area filter in linear light instead of one bilinear blit (0.09-0.25 ms).
- Async screenshots (12-37 us on the present thread), frame flight recorder, loud-fail sink with strict mode,
  shader store in one SQLite database per translator key.
