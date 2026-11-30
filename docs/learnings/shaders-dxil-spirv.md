# Shaders: victory-shader, DXIL and SPIR-V

## Current state (2026-11-27)

- Route: console container -> victory-shader (DXIL) -> dxil-spirv b540c8a2 (vkback's
  `dxil-probe`) -> RADV. All 11,776 cached DXIL shaders translate and compile.
- greenfield/main has `TRANSLATOR_VERSION` 4 (merge 6e1b3b97: 1170216f/1320dfd7, a9181638).
  6b1efa2c and c074601b are ancestors of greenfield/main; 4d7d9a64 (and port-fx-1127's
  9dba46a5) are not (checked 2026-11-27; whether 4d7d9a64's change landed under another hash
  was not checked).
- Known traps: prewarmed caches must use the game's loop limit (4096; prewarm.py now reads it
  from the folder name); a changed translator makes the first run cold even with a prewarmed
  shader cache (driver pipelines). Proton's dxil-spirv 114e664e overflows its stack on 40
  compute shaders (D3D12 path only; fixed upstream in 694cc674).
- Faces (greenfield/faces, 2026-11-27): d16 typed accesses of integer views now read the view kind
  for table views too; TRANSLATOR_VERSION 5. See "Faces: d16 integer views in tables" below.
- **rect-gs must sit beside translate-dir.** vkback finds the rectangle geometry-stage tool as
  `translate_dir.with_file_name("rect-gs")`. A translate-dir copied elsewhere alone brings back the
  half-cell triangle grid (faces/f1: 257 "rectangle geometry stage not made ... rect-gs: No such
  file"). Copy both.
- Open (docs/TASKS.md): derive the translator cache key and the loop limit from one source instead
  of a hand-kept version number and an env var in every script.

The route: console shader container, then victory-shader (GFX10 to DXIL, the same
translator the D3D12 path uses), then dxil-spirv (MIT), then RADV. Rendering
fixes in VIctory's translator therefore carry over to the Vulkan path for free.

## Coverage (2026-11-26, solid)

- dxil-spirv (pinned at b540c8a2, built in `<shaders-data>/`) translated all
  **11,776** distinct cached DXIL shaders (CS 5011, PS 4297, MS 1656, VS 812).
  spirv-val passes 100%, and RADV accepts 100%.
- Frame set from the capture: 19,100 of 19,105 shaders translate natively and
  compile. victory-shader itself refuses the 5 others.
- Proton's vkd3d-proton 3.2 bundles dxil-spirv 114e664e. **Not the same as
  b540c8a2:** 114e664e overflows the stack on 40 of 2,734 compute shaders (see
  "Stack overflows in Proton's dxil-spirv" below). The earlier "same results" claim
  was wrong.
- The live DXIL is byte-identical to what our translate tool produces.

## Interface (vkd3d heap-lowering style)

- Maintainer data goes in push constants: PS at word 32, VS/MS/CS at word 0. The push
  block is up to 192 B. Per-stage push blocks mattered: before vulkan ab3fcf22, the
  PS read the wrong words.
- Root descriptors are passed as BDA in the push words. SM6.6 heaps become
  bindless arrays.
- Fixed slots: t255 stride table, t254 memory directory (2^21 entries of 2
  dwords), u253 fault buffer (4096 dwords).
- Raw twins of buffer views sit at slot + 2^21. **This sizes the descriptor
  arrays**; see vkback-descriptors-and-hangs.md.
- Shaders reach title memory through t253-t255, not raw VAs.

## Coherence (2026-11-26, solid)

- globallycoherent on RADV GFX12 costs nothing measurable. Make* becomes
  `scope:SCOPE_DEV`: it skips L0 and is served from L2, with no PCIe trip, even in
  GTT (shaders 6d9ec0b3). That retires XCL #1640's risk for this machine.
- The cached corpus has zero globallycoherent UAVs. The 34 ray-tracing structure
  builder compute shaders in the frame set use globallycoherent raw buffers.

## Pipeline strategy (2026-11-26)

- VK_EXT_shader_object with all-dynamic state; state-dynamic GPL as the fallback.
  Compile on first use in a thread pool, with our own binary cache.
- A cold window takes about 20 s on 8 threads; all 19,100 shaders about 2 min.
- AnyPS5 uses GPL fast-link plus an LTO relink in the background against stutter.
  Worth copying (see prior-art.md).

## Stack overflows in Proton's dxil-spirv (2026-11-26, solid)

- The six `thread 'victory-pipelines-N' has overflowed its stack` of every
  greenfield/main world run (g4-g7) are **not in victory-shader**. Each PE log shows
  "shader translated" for the shader first. The overflow comes after that, inside
  vkd3d-proton's `CreateComputePipelineState` (`pipeline/host.rs`, the compute
  branch of `HostPipeline::new`). Rust's Windows handler names every overflowing
  thread, C++ ones included.
- **Cause:** dxil-spirv 114e664e (`CFGNode::find_common_dominator` ->
  `recompute_immediate_dominator` -> `find_common_dominator`, 87,000 frames
  deep). It is reached from `CFGStructurizer::flatten_subgroup_shuffles`
  -> `recompute_cfg`, which 114e664e runs in `convert_entry_point` *before*
  structurisation, on the raw CFG. It only runs on shaders that use subgroup
  shuffles.
- **The upstream fix:** dxil-spirv 694cc674 ("Only run fixup passes after
  structurizer has run", 2026-11-24). It is in the pinned b540c8a2 that vkback's
  `dxil-probe` links. A backport of just that move onto 114e664e
  (`<scratch>/recursion/dxs-fix`) translates all 40.
- **Reproduction:** `<scratch>/recursion/`. `in/` holds the six containers
  (from `views-f/vk/containers`), `out/CS/*.dxil` is translate-dir's output, and
  `crash40.txt` lists all 40. Run
  `<shaders-data>/dxil-spirv-proton/build/dxil-spirv X.dxil` (CLI built
  there): it segfaults. The pinned build and dxil-probe give `status ok` on all six.
- **PE hash vs. shader hash:** the 16-hex "shaders" value the PE logs is the
  container hash prefix (vkback's container and cache files start with it). The
  32-hex "key" is `library::name`, a BLAKE3 of the root signature plus the DXIL.
- **Consequences on the PE side:** an overflow kills the worker without
  unwinding. `catch_unwind` in `make.rs` cannot see it, the `Making` entry stays,
  and the pipeline counts as "being made" forever. In g4, 6 of the 12 pipeline
  workers were dead. They are noted as hung, so later runs put them on the hung
  lane (1 at a time), which the first dead one then blocks.
- **The Vulkan path is not affected:** vkback gets the container through the
  `CreatePipeline` record and compiles it with its own dxil-spirv.

## Translator ports 6b1efa2c, c074601b, 4d7d9a64 and the prewarm loop limit (2026-11-27, port agent)

- **Prewarmed caches had the wrong loop limit** (*solid*). `<scratch>/int/prewarm.py` ran
  translate-dir without `VICTORY_SHADER_LOOP_LIMIT`, so the translations got the built-in
  default 1<<20 (victory-shader `lower.rs` `LOOP_LIMIT`). They were filed under `loop-4096-<fp>`,
  while live vkback translates with 4096 (the game env). Of the 2,589 world shaders, 435
  (405 PS, 23 MS, 7 VS) translate differently with the two limits. Affected: int/i1, i3,
  perf/p1-p3, port2/vk34-36. Proof: one container (VS ec6e4c36) gives DXIL ac5d0432 with
  4096 and 3149dc59 without; the prewarmed caches' SPIR-V (a3ffcedb) is not what live
  translation with 4096 gives (68427c44). Fixed in prewarm.py by the maintainer: the limit
  comes from the folder name. i1's device loss ran on such a cache. Not proven to be the
  cause: i3 and p1 ran on the same cache and stayed clean.
- **What each port changes in the world shader set** (2,589 containers from int/i3,
  translate-dir per step on greenfield/main's victory-shader, limit 4096, byte compare):
  6b1efa2c (LDS-flag regions as two host waves): 0 DXIL changed. c074601b (narrowed raw
  loads): 1 DXIL (CS 6d7fe774) changed, but only in the container hash, and its SPIR-V is
  byte-identical. 4d7d9a64 (ds_bpermute per half, NaN compares on the bits): 758 DXIL
  (448 CS, 260 PS, 42 MS, 8 VS). So the two fxceless ports are almost a no-op for this title's
  world, and i1's hang can't come from them.
- Diff tooling: `<scratch>/port/bin/spvcmp.py` (dxil-probe like prewarm.py, then compare
  against a cache), per-step translate-dirs in `<scratch>/port/tgt-{A,B,C}`.
- **A changed translator makes the first run cold even with a prewarmed shader cache:** the
  driver pipelines for the changed SPIR-V still have to be built. r1 (4d7d9a64 included): 1.7 fps,
  2,318 pipelines queued and 1,594 built, about 300k draws dropped "being made". r2 on the same
  cache ran at 17.3 fps. When a run measures speed, run once before it to warm the pipelines.
- **World runs with all three ports** (greenfield/port-fx-1127 9dba46a5 = main c51a0cb4 + 6b1efa2c +
  c074601b + 4d7d9a64, TRANSLATOR_VERSION 3, cache prewarmed with limit 4096,
  `<scratch>/port/r1-r3`, 60 world s each): r1 cold, 1.8 fps, no device loss; r2 17.3 fps, no
  device loss; r3 17.7 fps with one shot, no device loss. For comparison, main c51a0cb4 perf/p3
  ran at 16-17 fps. r3's shot looks like i3's and capture-tools/r8's (main), with no new artefacts.
  The scenes differ from run to run, so this is not a pixel comparison.

## Translator ports 1170216f+1320dfd7 and a9181638 (2026-11-27, port agent)

Branch greenfield/port-fx-0345 (b9632c0d, f4090c80; TRANSLATOR_VERSION 4). World set as above
(2,589 containers from int/i3, limit 4096, `<scratch>/port/d345/out-{0,1,2}`, SPIR-V via spvcmp.py
in `spv-{0,1,2}`):
- **1170216f+1320dfd7** (an LDS read at a uniform address is lane-uniform; the first-lane read
  within the DispatchX count): 0 DXIL, 0 SPIR-V changed. The builder's three stages (39321a95,
  77360df2, 9fc111d3) do not change either: translate-dir sets host waves of 64, and the path
  only runs on two exchanging host waves of 32. It matters for 32-lane hosts only.
- **a9181638** (LDS accumulators' start values stored by every thread at the start, then a group
  barrier; the water tiles 5dc3b259/6f225b64): 22 DXIL and the same 22 SPIR-V changed, all CS.
  No world mesh program (460) has the pattern, so the compute-only restriction loses nothing.

## Faces: d16 integer views in tables (2026-11-27, faces agent)

- **Symptom:** faces kept their rest pose on vkback (the maintainer's play test). VIctory 4243a96a
  (origin/main only; not in greenfield/main) fixed it on the D3D12 path: the face network's 65
  compute_graph_ops programs keep halves in R16G16B16A16_UINT / R16_UINT views, and d16 typed loads
  and stores must pass those 16-bit integers as bits, not convert them as halves. trustno1 77e13a97
  is the NVIDIA port of the same thing (fxceless PR 927, with an extra unsigned-view trick for tables).
- greenfield's translator already had the port (9a6c829d, avatarmanz/belobug/trustno1 lineage),
  but `Lower::slot_word` read the host's kind word only for `ResourceHeap` views. *Solid:* a
  translate-dir diagnostic over int/p2's 2,734 compute containers found 1,156 d16 typed accesses in
  65 programs, **all** through descriptor tables (`<scratch>/faces/diag`). So every load was
  legacyF32ToF16 of a denormal (0) and every store a float's bits: the network output stayed zero.
- Fix (greenfield/faces a4694687): `slot_word(src, tables)`; `integer_view` accepts Table and
  ResourceHeap views (a table's slot is a heap slot), `slot_stride` stays heap-only. Exactly those
  65 programs' DXIL changed, no other compute container. vkback's stride table also set VIEW_SIGNED
  for SINT views now (it set only bit 31 before; `fmt::view_kind`).
- *Solid (run faces/f1):* the maintainer watched f1 and saw faces moving. The float-typed handle over a
  UINT VkBufferView passes the integer bits on RADV/dxil-spirv as 4243a96a assumed for D3D12.
- Views chosen per lane or by a condition still convert as halves; none in the world set.
- f1's screen-wide half-square grid was a run setup error, not the fix: the run's translate-dir copy
  had no rect-gs beside it (see Current state). Rerun f2 (rect-gs in place, main 2d4f44a9 merged) was
  queued, then cancelled for a maintainer GPU hold; it is still owed. Baseline m1 (main f2631181 with its
  translate-dir) lost the device 34 s into the boat cutscene before its first shot (fault
  0x8006dad59000, TCP, vkback-submit, 19:02:14): no faces comparison from it.
