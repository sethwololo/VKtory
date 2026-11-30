# vkback geometry: buildings and characters (greenfield/geometry)

Continues live-bridge.md's "2026-11-27: greenfield/geometry (port2 vk30-vk33)". Runs in
`<scratch>/port2/` (`run2.sh <abs dir>`, label gf-geometry).

## Current state (2026-11-27, after round 4)

- **Buildings, a character, the room, the street and the "Move around" prompt draw** since vk50
  (2,384 of 3,787 mesh records non-zero), on greenfield/geometry. Two causes, both measured:
  buffer views cut at umem mapping ends, so the culling read a zero instance table (fixed by
  sparse-window mode plus `span_of`: vk41, 0 cut), and bindless slots that standalone
  victory-gpu never sent (slots 17, 32, 9968, 9969; stopgap heap re-reads 55b679bf / 85a6021f,
  the real fix is greenfield/heap-sync: heap-sync.md).
- **Branch head 6281f395** on top of da9931d6 (main fa6d7eac merged; sparse by default f1d6d57b;
  span review fixes ed4aa0b4; heaps re-read at first bind and every 2 s). vk53 (da9931d6) ran
  8.37 fps: the merge made umem's `set_runs_before` quadratic; 6281f395 fixes it, built and
  tested, not run in the game. The maintainer measures it on greenfield/int-next with
  heap-sync replacing the stopgaps ("Final note").
- **Cost:** sparse alone costs nothing measurable (vk51 16.27 fps against vk34's 16.0); sparse
  plus the 2 s re-reads ran at 6.79 fps (vk48), where the time goes is open.
- **Superseded inside this file:** round 4's reading `heap.host == Some(None)` (marked in place;
  the correction is heap-sync.md).
- **Open:** garbled textures on the new geometry (texture agent, greenfield/textures);
  b7a81f5b's clip-space x/y spread (still in vk44, before the slot fix; not re-checked since
  vk50); review items 4, 5, 6, 10, 15 (round 1
  table); `TitleMemory::is_committed` is replay-only, so live watch tools read nothing; closing
  the title panics (docs/TASKS.md).
- Rounds 1 and 2 are condensed under "History" at the end; round 4 below is the latest hand-off.

## Hand-off 2026-11-27 07:00 (culling agent, round 4): bindless slots never reached vkback; buildings draw (vk50)

### Branch state

greenfield/geometry (worktree <checkout>), on greenfield/main 6e1b3b97 (translator v4):
- ed4aa0b4: span review fixes (spans-ref-review-2026-11-27.md). One helper, `view_range`, binds every buffer view
  (storage, uniform, raw twin, texel) with min(len, run, device limit), counts every cut, and makes a view with less
  than one element left null (#1-#4). Offset alignment comes from the device limits (#5). VK_KHR_maintenance5 is
  enabled and index buffers are bound with their size (#6). Vertex cuts are counted (#7). Rect vertices on a short
  run are not expanded, with u64 math (#8). Indirect records are checked against their own size (#9). Footprint
  copies are not run when cut (#11). umem `span_of(cpu, len)` stops its walk at len (#13) and walks the mappings in
  sparse mode too, so a hole ends the run (#14).
- ba196eb5: `VKB_GPUCMP=<slot>:<off>:<len>` compares a watched view's bytes as the GPU reads them (a copy through the
  bound buffer and offset) with the CPU's view.
- 0f88e224: `VKB_PROBE_SLOTS=<i>,...` reads those heap slots from title memory at the trace frame's start, prints
  what they resolve to and whether vkback ever wrote them, then writes them.
- 55b679bf: `Live::scan_heap` reads a view heap whole at its first bind (stopgap, below).
- 85a6021f: ... and again at a bind 2 s or more after its last read; `VKB_GPUCMP` reads shader buffer views too.
- Merges of greenfield/main 00c1f204 (perf-2) and 6e1b3b97 (translator v4).
Built (PE diag, vkback-unix, translate-dir); vkback 29 tests and umem 5 tests pass.

### Finding (measured, *solid*): standalone victory-gpu never sends slots that only a heap index names

- The culling chain (fc5e66f8, 0452fc2d) reads its 182 MB instance and cluster buffer through `_14[u6 | 2^21]`,
  with u6 = 0x11: **bindless slot 17**, not a table slot. Its texture is slot 32 (u5), and two raw buffers are
  9968/9969 (u7/u8). The stride table entry decides between SSBO and UBO; an unwritten slot reads 0.
- vk44: slot 17 was never in vkback's slot writes (`VKB_GPUCMP` said "no view"; `slot_dbg` never had 17, 32, 9968 or
  9969). vk46 `VKB_PROBE_SLOTS`: title memory holds valid view records there (17 = Placed raw 182,452,224 B at
  0xb010000; 32 = a 1x1 R8G8B8A8 texture; 9968/9969 = raw buffers of 13.1M/6.5M dwords), all `cached false`.
- Cause (read, then confirmed by the log line "no host D3D12 device"): `record()` -> descriptor.rs:138 `mirror` and
  `sync_heaps` (descriptor.rs:327-331) send slots through `Heap::host()`. `HostHeap::new` (descriptor/host.rs:1587)
  returns None without `host()` (host.rs:915), so standalone has `heap.host == Some(None)`: creations are dropped
  and `sync_heaps` skips every heap. Its standalone `resend` code never runs. Only slots a table read names reach
  vkback (with the list call).
  *Superseded 2026-11-27 (heap-sync.md, "The bug"):* not `Some(None)`. The host D3D12 device is made standalone
  ("no host D3D12 device" is the `VICTORY_VKBACK=2` mode banner); the HostHeap is never requested because the
  standalone bind returns after `standalone_reads`, so `heap.host` stays unset. The effect described here stands.
- vk47 with `scan_heap`: at the first bind of heap 0xa510000 (1,245,184 slots), 96 view records were there and **96
  had never been sent**; 14 ms. Slots 17 and 32 are now written. 9968/9969 (made later) are still missing.
- vk46 (all four written by the probe at the trace frame's start) and vk47 (17/32 only) still culled: mesh records
  non-zero 168/3,817 and 167/3,801. In vk46 the writes came too late for that frame's chain; in vk47 9968/9969 were
  missing. **0452fc2d reads its cluster bounds (vec3 per cluster, all ones = none) from 9968/9969** (`_14[(u7 or u8)
  | 2^21]`, cull/v4/0452.glsl ~455), the instance matrices and cluster words from 17.
- **vk50 (heaps read again every 2 s): 2,384/3,787 mesh records non-zero; buildings, a character, the room, the
  street and the "Move around" prompt draw** (`port2/vk50/shot-1.png`). Done for the geometry question.
- **New: the textures on that geometry are garbled** (noise blocks and wrong tiles on clothing, walls, posters).
  It looks like a texture class problem (detile, streaming, placed views), not geometry. Reported to the maintainer.
- Cost of the stopgap: every re-read sends the slots whose words changed since, 6.9M in 111 re-reads (~62k each),
  through `slot_reads`. That is CPU per 2 s. The real fix is greenfield/heap-sync (victory-gpu sends every slot
  standalone); then 55b679bf and 85a6021f go (rule 17).

### Also found

- `TitleMemory::is_committed` (tmem.rs:41) only knows replay commits: it says false for all live memory, so
  `VKB_WATCHMEM`, the watch's CBV census and `VKB_GPUCMP`'s CPU side read nothing live. Use `peek_small`.
- `read_self` refuses umem's GTT pool (a PFN mapping): the descriptor heap is there. Use `peek_small` (vk45).
- The 456 B culling view's offsets change per frame (vk36 0xa09fe0, vk46 0x26ffe0), so `VKB_GPUCMP` needs offsets
  from the same frame.
- New note "buffer view shorter than one element after the cut (null)" (vk46: 5,350 per trace frame): views of
  length 0, which were bound 4 bytes long before (review #1).
- `[ms pos]` with sparse on (vk44): one b7a81f5b draw, 522,216 positions, 1,492 inside, NDC x -255..71, y -162..11,
  w 0.46..3.9. Still the x/y spread.

### Runs (port2/, label gf-geometry)

| run | what | result |
|---|---|---|
| vk44 | sparse + ms pos + stats + cull watch + `VKB_GPUCMP`, trace at 200 s, ends on the written trace (run3.sh) | slot 17 never written |
| vk45 | main 6e1b3b97 (v4, r5 cache) + review fixes + probe | probe unreadable (`read_self`); picture as vk41 |
| vk46 | probe through `peek_small` | 17/32/9968/9969 valid views, never written; written at the trace start: no change |
| vk47 | + `scan_heap` | 96/96 not sent before; 17/32 written; 9968/9969 not; same picture |
| vk50 | + heaps read again every 2 s; `VKB_GPUCMP` over 9968/9969 | all four written, data non-zero; **2,384/3,787 records, buildings and characters draw**, textures garbled |

### Decoded views of the culling chain (vk50 watch, for the crash agent)

- Slot 17 (u6 = 0x11): `Placed { unordered: false, resource: [1,0,0,0, 182452224, ...], desc: [39 (R32_TYPELESS raw),
  1, 5768, 0,0,0, 45613056 (elements, x4 = 182,452,224 B), 0, 1, 65535, 184614912 (0xb010000), 0, ...] }` => buffer
  0xb010000+0xae00000. **An SRV, not a UAV:** vkback binds it read-only (binding 4) and its raw twin's writable
  binding 5 null (`write_twin` with uav=false), so no shader write goes through this view on vkback.
- Table UAVs of fc5e66f8/0452fc2d/9146291b in that frame (desc = D3D12 UAV words: format, dimension, FirstElement
  lo/hi, NumElements, StructureByteStride, CounterOffset lo/hi, Flags, ...):
  - `[42 (R32_UINT), 1, 0, 0, 524288, 0, 0, 0, 0, 28671]` => 0xd62340000+0x200000 and 0xd62540000+0x200000 (the 2 MB
    cluster id lists), FirstElement 0, no counter.
  - `[39 (raw), 1, 0, 0, 8192, 0, 0, 0, 1 (RAW), 28671]` => 0xd49801c20+0x8000 and 0xd620d1000+0x8000 (the 32 KB mesh
    record buffers), FirstElement 0, no counter.
  - `[12 (R16G16B16A16_UINT), 1, 0, 0, 3145728, ...]` => 0x101a720000+0x1800000.
  None of these UAVs lies in 0xb010000..0x15e10000. In this run the indirect arguments the chain reads are in the
  upload heap (vk33: 0xb010000+0x5a3fe0..), written by the CPU.

### Sparse mode's cost (measurement runs, build lock held, no shots or traces, 200 world s; port2/measure.sh)

| run | build | sparse | heap re-reads | fps (presents, world minus 10 s) | draws / dispatches per frame | GPU busy | load before |
|---|---|---|---|---|---|---|---|
| vk48 | 85a6021f | on | yes | **6.79 fps, 147 ms** | 4,898 / 4,433 | 63 % | 6.4 |
| vk49 | 85a6021f | off | yes | **14.93 fps, 67 ms** | 4,709 / 3,887 | 61 % | 12.9 |
| vk51 | 55b679bf | on | no (first bind only) | **16.27 fps, 61 ms** | 4,724 / 3,862 | 70 % | 11.0 |
| vk34 (old) | 0a523405 | off | no | 16.0 fps, 62.5 ms | | | |

- **Sparse alone costs nothing measurable:** vk51 16.27 fps against vk34's 16.0 (the comparison the brief asked
  for) and vk49's 14.93. So sparse becomes the default and `VICTORY_UMEM_SPARSE` goes (rule 2, commit below).
  *Correction:* a first reading (learnings 6ad16f64) blamed vk48's 6.8 fps on sparse; vk51 shows it is not
  sparse alone.
- vk48 (sparse + re-reads) is the only run where the culling gets all its inputs (whole views and slots 9968/9969),
  so it does more work (4,433 dispatches per frame against ~3,870; more mesh work, not counted in draws). Its
  renderer profile: `present: wait for the submission thread` 3,167 ms over 15 presents in a 4.2 s window (vk49:
  118 ms over 60), GPU 63 % busy. Where the time goes is open: more world GPU work per submit, the re-reads (~62k
  slot writes per 2 s), or both. *Not measured apart yet*: a run with heap-sync instead of the re-reads, or a
  submission-thread stack dump, settles it.
- vk49 (no sparse) has re-reads but its views are cut (vk39: 1.26M), so the culling still lacks its table.

### Span review verdicts (spans-ref-review-2026-11-27.md, for reviews.md)

Real: #1, #2, #3, #6, #7, #8, #9, #11, #13, #14, #16 (all fixed in ed4aa0b4 / f1d6d57b; #11's ignored sub-box
offset for uploads is still open, not checked against victory-gpu yet). Risk, fixed for portability: #4 (RADV's
limits are 4 GiB, not hit), #5. Nits fixed: #10, #15, #17. Not checked: #12 (exact copies now span the whole view,
up to the 64 MB home limit; cost not measured).

### Open / next (hand-off)

1. Merge candidate **da9931d6** (main fa6d7eac merged; sparse default f1d6d57b; heaps read at first bind and every
   2 s; span review fixes). vk52 (f1d6d57b, no flag) logged `sparse_bias=0xffffa00000000000` and showed the street
   and a character under the "PROLOGUE" title. vk53 measures da9931d6 (port2/vk53). Merge note: perf round 4 made
   `span_of` lock-free through the record `run`; the merge gives sparse mode runs too (contiguous in title address,
   any chunk), so a hole ends a sparse run (#14). Sparse mode now pays `set_runs_before` walks (counted as
   "runs of earlier mappings rewritten" in the umem line of the fps log); check that count in vk53.
2. greenfield/heap-sync (other agent) replaces 55b679bf + 85a6021f; then remove those (rule 17) and measure again
   against vk48 (6.79 fps with everything drawn). Whether the submission-thread wait in vk48 is world work or the
   re-reads is open (stack dump of the submission thread in a vk48-style run).
3. Garbled textures on the new geometry: texture agent (greenfield/textures).
4. `TitleMemory::is_committed` is replay-only (false live): VKB_WATCHMEM and the watch CBV census are dead live.
5. Debug runs with `VKB_WATCH_SHADER` format a 400-character string per slot write (`slot_dbg`): slot_reads took
   3-4 s per 5 s window in vk46/vk47/vk50, so never measure fps with it on.

### Final note (round 4 end, 2026-11-27 ~08:00)

- vk53 (da9931d6, sparse default + re-reads, measurement): 8.37 fps, 120 ms, GPU 79 % busy, load 11.9; umem logged
  154,472,649 run rewrites for 486,529 mappings: the merge's cross-chunk sparse runs made `set_runs_before`
  quadratic over whole title regions. **Fixed in 6281f395:** runs are per chunk in both modes again (as main); a
  sparse view longer than its run takes `committed_from` (mappings that follow in title address, under the lock,
  bounded by the view's length and the window), so #14 stays fixed. Built; umem and vkback tests pass; not run in
  the game by me (the maintainer measures it on greenfield/int-next with heap-sync replacing the stopgaps).

## History

Round 2 (03:25) and round 1 (01:45), newest first. Numbers, runs and commits are kept;
superseded leads are marked in place.

### Hand-off 2026-11-27 03:25 (culling agent): buffer views cut at umem mapping ends

#### Branch state

greenfield/geometry at db1ab3cb (worktree <checkout>), on greenfield/main e72d11b4:
a2bc0534 (locate_span, cut views counted, VKB_WATCH_SHADER dumps whole views <= 1 KiB), eb45335a and d073fabc
(merges of main c0a0b54d, e72d11b4), 01a2aed6 (rule 21: every title range bound as one GPU range is span-checked;
`VICTORY_UMEM_SPARSE=1` A/B), db1ab3cb (umem `span_of`). Built (PE diag, vkback-unix, translate-dir), 27 vkback
tests pass. Signed with the claude-agent key.

#### Cause (measured, *solid*)

- **Occlusion is ruled out**: vk35 (pyramid fetches patched to 0.0) showed no buildings (the maintainer's reading; the
  run was closed by hand at ~42 world s).
- **The camera constants are right.** vk36 dumped 0452fc2d's 456 B view (table entry 1): words 0..2 are byte offsets
  into heap 17 (cluster table 0xa19fe0, instance table 0xa09fe0 at 48 B per instance, per-group 0xa15fe0); words
  3..18 a camera rotation without translation (camera-relative); words 19..34 a reversed-infinite projection
  (x 1.26578, y 2.25027 = aspect 1.778, [2][3] -1, near 0.05). The same as the D3D12 listing's binding (d12a
  frame-3099: u4 table, u5=0x20, u6=0x11 = heap 17, u7/u8 = 0x26f1/0x26f0), with the same placed descs.
- **The instance table read 0.** umem's `locate` gives the bytes left in *one mapping*; pool views are mapped 64
  KiB at a time, so every buffer view over pool memory was bound with at most the rest of one 64 KiB page (robust
  reads past it are 0). vk36: **3,581,800 views cut** in ~110 world s (e.g. 0xce02ff200+0x15990 kept 0xe00).
  Heap 17 (182 MB, 0xb010000+0xae00000 in vkback's layout) is read ~10 MB in, so the cull transformed zero instance
  matrices, which is also b7a81f5b's x/y spread with a right w.
- Joining mappings of one buffer object (locate_span via memory_of) is not enough: vk37 still 2.6M views over 4 MiB
  cut (pool chunks are separate 4 MiB BOs); vk38/vk39 with `VICTORY_UMEM_POOL_CHUNK_MB=256` still 1.26M (the 182 MB
  buffer kept 27 MB: it spans two BOs). Only umem's **sparse-window mode** makes every title range one GPU range.

#### Runs (port2/, label gf-geometry)

| run | what | result |
|---|---|---|
| vk35 | occlusion A/B | no buildings; closed by hand |
| vk36 | view dumps, cut note | 3.58M cut; matrices right; terrain only (shot-1) |
| vk37 | locate_span | 682k small + 2.61M >4 MiB cut; 1,154 draws/frame; shot dark (too early) |
| vk38 | + pool chunks 256 MiB | 2,865-4,393 draws/frame; **title crash rva 0x4e9b578** at ~40 world s (known, title-crash.md) |
| vk39 | same on main c0a0b54d, prewarmed v3 cache | 271k small + 1.26M big cut; shots dark (too early) |
| vk40 | `VICTORY_UMEM_SPARSE=1` | ran to the end, umem errors 0; still cut (locate_span did not know sparse mode); 4,780 draws/frame |
| vk41 | sparse + span_of | **0 cut** of any kind; mesh records non-zero 176/3,723 (vk33 64/3,741); **street lamps, a traffic light, signs and building pieces draw** (vk41/shot-1.png); no crash |
| vk42 | occlusion A/B on vk41 (pyramid fetches 0.0) | **same picture as vk41** (lamps, signs, building pieces, birds; no whole buildings); mesh records 111/2,958 non-zero: occlusion is not what still culls |
| vk43 | vk41 + VKB_MSDEBUG=b7a81f5b,9e3584ab | same picture; no `[ms pos]` line (the trace frame fell where only 477 mesh records ran); the positions question is still open |

fps: not measured cleanly. vk41's 15.7 fps / 63.6 ms median includes a trace frame and a shot (vk34: 16.0 fps,
62.5 ms). Sparse mode costs a synchronous sparse bind per pool view (README: 41 us; vk41 showed 515k views):
measure it before making it the default.

#### Open / next

1. A measurement run of vk41's setup without shots or traces against vk34, then decide `VICTORY_UMEM_SPARSE`
   (flag in victory-hle umem.rs load(), owner/removal noted there): default it or batch the binds. *Done in round 4:*
   vk51, sparse made the default (f1d6d57b).
2. Occlusion is ruled out on top of sparse too (vk42). Next: b7a81f5b's clip positions with sparse on (vk43's
   setup, plus VKB_STATS=1 as vk33 had, trace later, ~200 s after start, when the world is fully in), and the
   culling's next inputs after heap 17: fc5e66f8's own reads (its 2,834-line GLSL in port2/cull), and whether
   the cull's flag bits (cluster word >> 24: bit 2 frustum, bit 1 orientation) pass. The D3D12 listing (d12a
   frame-3099) has the same bindings; a dump of heap 17 at instance offset 0xa09fe0 would show whether the
   instance matrices are sane now.
3. The index buffer is bound without a size (no maintenance5): a cut one is now counted but still reads the
   object's next bytes. *Fixed in round 4:* ed4aa0b4 binds index buffers with their size (span review #6).
4. Shutdown: closing the title ("title suspended; ending the title") ends in "panic in a function that cannot
   unwind" (vk35, vk38).
5. `^EXIT` checks in run scripts miss "wine client error:258: EXIT 0" on one line: fixed in port2/run2.sh; the
   gf-perf scripts have the same pattern (it held the GPU lock ~2 min after vk35 was closed). The perf scripts grep
   `EXIT [0-9]` now (perf-spikes.md, hand-off 3).

### Hand-off 2026-11-27 01:45 (before the reboot)

#### Branch state

greenfield/geometry at 0a523405 (worktree <checkout>), on top of 96c45019:

- acf148c1, 7fd701c0, d996e8f7, 9cd2b6f7, 9271aa57: the predecessor's commits (homes for views
  not on 4 bytes, rect geometry stage on topology type 19).
- b12f5e77: merge of greenfield/main dce7f359 (p99 spike fixes, clzero loader port). Clean.
- 86915cda: a list starts from the default state (review item 14).
- 03e748ba: homes stale at every list start; a tail past title memory zero-filled and counted
  (review items 7, 9).
- 0a523405: rect pipelines retried without the GS when refused, warmed while the GS is made, GS
  cache keyed by the rect-gs build; slot_dedupable doc (review items 1, 2, 3, 13).

Built (PE diag + vkback-unix), `cargo test -p vkback` passes (24). Ran in the game as vk34 (below).

#### vk34 merge check: ran 01:35-01:39 (0a523405)

- World entered at 01:36:08, ran 202 world seconds, ended by autorun. No crash, no device loss,
  no GPU page faults or rect fallbacks in the logs.
- **16.0 fps, 62.5 ms/frame median** (49.4 ms recording and submitting). vk33 ran 5.2 fps, but
  with VKB_MSDEBUG + VKB_STATS on; main-cpu: 16-18 fps, p50 ~52 ms; D3D12 path 62-68 ms.
- Copies of views not on 4 bytes: 22,088 made in about 3.4 world minutes (vk33, per op: 236,428),
  0 written back, 1 held (288 KB).
- Shots (`vk34/shot-3.png`, `shot-4.png`, world ~165 s and ~199 s): sunset sky and lit terrain, no
  half quads, two small floating quads near the horizon. **"Move around" is not in any shot**
  (vk33 showed it at about 187 world seconds): the prompt may have come and gone between shots, or
  the run ended before it. Buildings and characters still missing. *Inconclusive* for the prompt.

(The vk34 plan, done above: `port2/vk34/inner.sh`, vk33's warm cache, `WORLD_SECS=200 SHOTS="120 200 235 250"
./run2.sh $PWD/vk34`. "Move around" showed at about 241 s after start in vk33, world entered at ~54 s. 0a523405 was
the commit to merge; it is in greenfield/main.)

#### Review items (geometry-ref-review-2026-11-27.md), verified against the code

| # | Verdict | Done |
|---|---|---|
| 1 no retry without GS | real (pipe_made put every failure into pipe_failed) | 0a523405 |
| 2 warm-up drops rect pipelines | real (`starts_with("being made (shaders")`) | 0a523405 |
| 3 stale GS cache | real (rectgs/ not keyed by the tool) | 0a523405 |
| 4 rect GS whatever the draw topology | plausible, not hit; untouched | open |
| 5 instance-only vertex inputs fallback | real nit, only without GS; untouched | open |
| 6 GS assumptions | unverified; untouched | open |
| 7 per-epoch refresh misses CPU writes between lists | real (begin_list applies CPU writes without an epoch the homes see) | 03e748ba |
| 8 write-back invariant | OK, as the review says | - |
| 9 copy truncation | real (tail kept an old occupant's bytes, uncounted) | 03e748ba |
| 10 same-view churn | not checked | open |
| 11, 12, 16 | OK (review's own check) | - |
| 13 stale doc | real | 0a523405 |
| 14 begin_list resets only IA | real (roots, heaps, targets, viewports, topology, stencil, blend, pipeline carried across lists) | 86915cda |
| 15 hand-indexed SRV/UAV dims | real rule-7 nit; untouched | open |

Bundles: vkback has no bundle handling (record.rs hooks ExecuteBundle); not looked into.

#### Culling: what is known (from vk33's trace, no new run)

- The chain in front of the world's mesh records (gameplay frame): compute fc5e66f8 (indirect,
  [0x10d,1,1]) -> 0452fc2d (indirect, [0x79a,1,1]) -> 9146291b ([0x10,1,1]). Their arguments sit in
  the upload heap (0xb010000+0x5a3fe0..), i.e. CPU-written counts. Mesh records:
  0xd49801c20 (resource 0x3ddc3210) 2,413 records, 9 non-zero; 0xb010000 1,285, 54 non-zero.
  Record 0 = 0x79a, the same as 0452fc2d's group count.
- 0452fc2d's end (SPIR-V, `port2/cull/0452.spvasm` lines 3130-3165): a cluster that passes
  (group-shared flag bit 1) does `OpAtomicIAdd` on its record's group count in table entry 4 (the
  32 KB raw UAV) and writes its id into table entry 3 (the 2 MB R32_UINT UAV). The last test before
  it is a triangle orientation test on workgroup vec3s (single-triangle clusters).
- The depth pyramid is not empty: 1024x512 R32_SFLOAT max 0.00133, and the 1280x720 linear depth
  is 37.7..9986 m. With reversed infinite Z and near 0.05 (b7a81f5b writes z = 0.05 everywhere),
  0.05/37.7 = 0.00133: consistent. So nothing nearer than 37 m was drawn; the pyramid holds terrain.
- b7a81f5b positions (vk33 `[ms pos]`): 519,566 written, 2,284 inside; NDC x -152..6.7, y -18..6.2,
  w 0.44..81. Its z = near and w = distance look right; x/y spread like a wrong x/y part of the
  view-projection or a wrong CBV. Untested guess.
- 9e3584ab's index view (slot +7, R16 at 0x14f89dd0 in vk33's watch) reads mostly 0xffff. If that
  table is written by the culling chain, the collapsed vertices share the culling's cause. Guess.

- **0452fc2d's frustum test** (decompiled, `0452fc2d....glsl` lines 495-545): each lane
  transforms its bounds with a matrix read through the raw twin of table entry 1 (maintainer word u5 + 32
  bytes: `_14[(u5+32)>>5 | 2^21]`, words 24..34 and before: the 456 B structured view), and a lane
  counts as in view when |x/w| < 1, |y/w| < 1 and z/w > 0 (only when flag bit 2 of the cluster
  word is set). A group keeps its cluster when any lane is in. So a wrong x/y part of that matrix
  rejects nearly everything, which is the same symptom as b7a81f5b's x/y spread (NDC x -152..6.7)
  with a right z/w. **Strongest lead:** compare the 456 B view's matrix (and b7a81f5b's
  camera CBV) with the D3D12 path; check which matrix the console expects there (jitter, a
  previous-frame matrix, the aspect ratio of a 2560x1440 vs 1280x720 target). Not measured yet.
  *Superseded (round 2):* the camera matrices are right (vk36); the instance table read 0 because the view was
  cut at a mapping end.

#### Next steps (all done in round 2: vk34, vk35 occlusion A/B, vk36 view dumps)

1. vk34 merge check (above). Item 14 may change the culling by itself (stale root tables across
   lists fed passes the previous list's inputs); compare the census (`./census.sh vk34` needs a
   trace: add `TRACES="230"`).
2. vk35 is prepared: occlusion A/B, fc5e66f8/0452fc2d pyramid fetches patched to 0.0 in
   `vk35/vk` (spirv-val clean). Buildings appear -> occlusion (pyramid/compare); not -> frustum,
   camera constants or instance data. Run as vk34, with `TRACES="230"`.
3. Then decode the culling's constants: dump the full 288 B raw view (table entry 0) and the
   456 B structured view of fc5e66f8/0452fc2d (watch_dump prints 8 words only) and the per-draw
   256 B CBV of b7a81f5b; compare the matrices with the D3D12 path (d12a frame-3099-ops.txt has
   the addresses; values need a D3D12 run with a dump, or RenderDoc once it works).
4. **Decompile with spirv-cross** (repo package, `/usr/bin/spirv-cross`, installed by the maintainer
   2026-11-27): `spirv-cross --vulkan-semantics <hash>.spv > <hash>.glsl`. Done for the chain:
   `port2/cull/0452fc2d....glsl` (1,177 lines), `fc5e66f8....glsl` (2,834), `9146291b....glsl` (33),
   from vk33's cache. Read those, not the spvasm.
