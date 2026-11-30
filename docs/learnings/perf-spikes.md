# Current state (2026-11-27, after rec-par)

- Settled prison cell: **~15.5-16.5 fps** (p50 ~58-61 ms). With the command tapes (hand-off 11, greenfield/rec-par
  6af0dab3, VKB_REC_THREADS=3) the renderer is **~47.5 ms a present** (units.py "all"; 53.0 without), on CPU ~44 ms
  (51 without), run_list ~19 ms (25 without). **fps did not follow** (16.0 vs 15.5 mean, within noise): the renderer
  now waits ~11-14 ms a present for title events (7-8 without), so it is no longer the only limiter. sysfs GPU busy
  ~75 % in the settled window on both arms (the timestamp-union "GPU ms" of settled.py is not comparable across the
  arms, see hand-off 11).
- Ranked renderer units with tapes (ms a present): Execute ~35, of which run_list ~19 (recording ~8.5), index slots
  ~11 (helper ~11 beside it), slot reads ~16 in all.
- Next lever is upstream of the renderer: what the title waits on between Executes (its fences on our submissions,
  "submissions held behind waits"), measured with the lat trace (hand-off 11 section 4), before more renderer work.
- Device losses: none in rec-par's 5 runs, none in perf-10's 4; 2 of 8 in perf-9's (devlost/README.md).

# Hand-off 11: lists recorded into Vulkan on worker threads from command tapes (2026-11-27, greenfield/rec-par)

Written by the rec-par agent. Branch `greenfield/rec-par` (worktree `<checkout>`) on
greenfield/perf-10 fa298c1c + cherry-pick of greenfield/small 5b24889b (runtime switches; same change, merges
cleanly). Commit **6af0dab3**. Runs and tools in `<scratch>/recpar/` (`ab.sh <name:threads>...`, `idle.py`,
`subdelay.py`, binary `bin-rp1` = this .so + perf-10's bin-rec2 victory.exe).

## 1. What was built, and why not hand-off 10's plan type

Hand-off 10 proposed a plan type (resolve on the renderer, emit on workers) with draw_call/dispatch_call split. The
profile says the emit side worth moving is the driver: in perf-9 p1, samples under `run_list` that are in RADV are
15 % of run_list (227 of 1514); the rest of draw_call_inner (push_block, attach_view, span lookups, the many
`built[&id]` lookups) reads backend state and is decision work. So the split is made at the narrowest place that
moves all of the driver work and none of the decisions: the vkCmd* call itself.

- `tape.rs`: every vkCmd* of the backend goes through `Tape` (same names and arguments as ash). A real command buffer
  gets the call straight away (the old path); a *virtual* one (a tagged handle, `0xF1A7` in the top 16 bits, naming a
  tape) gets the command with its arguments copied (push constants and buffer updates into a per-tape byte store,
  structs with their `p_next` asserted null). One macro decides both, so the two paths cannot differ in what reaches
  the driver: the serial recording stays the one source of truth for every sync, barrier and descriptor decision.
- A list's command buffers (begin_list, flush_epoch, close_epoch's prologue, clamp_prologue's prologue and body) are
  virtual when `VKB_REC_THREADS` > 1 in live batch mode with the submission thread (not in per-op mode or VKB_STATS
  query mode, which submit or read results mid-list).
- At the Execute's submit (after `bump_serial`) the tapes go to N worker threads (`vkback-recK`, each its own
  command pool, TRANSIENT | RESET_COMMAND_BUFFER): take the next tape, allocate or reuse a buffer, replay, end. The
  submission thread waits for the batch (`Batch::wait`) and puts the real handles in place (`tape::resolve`), in the
  serial order, before vkQueueSubmit. **The renderer never waits for the replay.**
- Lifetimes: objects a tape names live until the timeline passes its submission's serial, which comes after the
  replay (the rule that already holds for buffers waiting on the submission thread). Workers reuse their buffers
  once the timeline passes; the renderer's retire frees only real ones (`tape::real`).
- `VKB_REC_THREADS` is a runtime switch (default 3, 1 = no tapes), read at each list start.
- Counted (rule 5): commands for a tape that is gone, failed replays (that list is left out of the submission).
  Both in the `sync so far` line: `taped N command buffers, M commands, on K recording threads (...)`. All 5 runs: 0.

Reference (rule 9): vkd3d-proton records each list on its caller's thread into its allocator's own pool
(command.c:3139/3191); victory-gpu records on the title's threads (host.rs:280). vkback replays the title's calls at
Execute, so decisions stay serial and only emission is threaded. Fork search (`git log --all --grep` parallel /
record.*thread / worker): no prior parallel list recording on any fork.

## 2. ABBA (prison, settled, STABLE_STOP=1, same binary, GTT budget 15.64 GB on all four, no device loss)

ms per present (units.py, settled.py, idle.py, subdelay.py):

| Run | VKB_REC_THREADS | fps (settled 30 s) | p50 | p90 | renderer all | Execute | run_list | recording | on CPU | renderer idle between batches | execd->submit p50 | sysfs GPU busy |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| t3a | 3 | 15.27 | 61.4 | 93.9 | 47.9 | 35.7 | 18.8 | 8.2 | 44.4 | 14.0 | 4.4 | 74 % |
| t1a | 1 | 14.97 | 60.9 | 95.3 | 53.0 | 42.0 | 25.0 | 11.6 | 50.9 | 8.2 | 2.6 | 78 % |
| t1b | 1 | 16.03 | 57.8 | 84.9 | 52.9 | 42.2 | 24.3 | 11.2 | 50.8 | 6.8 | 2.6 | 73 % |
| t3b | 3 | 16.77 | 58.1 | 81.4 | 47.2 | 35.4 | 19.1 | 8.7 | 44.0 | 10.7 | 4.0 | 76 % |

- **Solid: renderer -5.4 ms a present** (47.6 vs 53.0), on CPU -6.6 ms, run_list -5.7 ms; two of two arms each side,
  no overlap. The three recording threads take ~5 % of a core each, ~15 % together (threads.txt); the renderer
  85.5 % -> 70.6/77 % of a core.
- **fps: 16.0 vs 15.5 mean, not separated.** The renderer's idle time between event batches grew by about as much as
  it saved (+4.9 ms a present): it waits for the title's next events now. Submission latency per Execute grew by
  ~1.5 ms (execd -> vkQueueSubmit p50 4.2 vs 2.6 ms: the replay runs after the Execute's last call); whether the
  title waits on those submissions (fences, "submissions held behind waits" ~4k per window) is the open question.
- settled.py's GPU ms per present (timestamp union of the lat command buffers) reads 18 ms on the taped arms and
  31-34 ms on the others while sysfs busy is the same (~75 %): not a GPU saving; the union of the lat intervals
  changes with how the submission thread merges jobs (more jobs queue up behind the replay wait). Don't compare that
  column across these arms; use sysfs busy or RGP.
- Smoke s1 (3 threads, shot at 40 s): picture as main (cell, yard through the window, prompts), 15.8 fps settled.

## 3. Ruled out / not done

- Determinism: not a separate replay diff, because the same `direct_or_tape` call produces both streams; the unit
  tests check order, values (bytes copied when recorded) and that 3 workers on one batch keep the submission order.
  A capture-level diff (greenfield/replay on rec5) would need tapes in non-live mode; not built.
- Plan type / resolve-emit split of draw_call: not needed for the driver part; what is left in run_list (~19 ms) is
  decision work that reads backend state (slot state, spans, attachments).

## 4. Next

1. Find what the renderer waits for between batches now (lat `bend` -> next `bstart`, ~11-14 ms a present): split
   by what the title was doing (its fence waits on our serials vs its own CPU). If it is our submission latency,
   hand an Execute's tapes over per list at its ListClose instead of at submit (replay overlaps the rest of the
   Execute's recording; same code, `take` per list).
2. If the title is its own limit, the renderer's remaining 47 ms is no longer the critical path; the 30 fps target
   then needs the title-side wait explained first (rule 10).
3. Merge note: every new vkCmd* in vkback goes through `self.vk` (policy test `list_commands_go_through_the_tape`);
   branches that add `self.d.dev.cmd_*` calls fail it on merge: rename the receiver to `self.vk`.

# Hand-off 10: perf-9's gain confirmed, design for threaded list recording, step 1 (2026-11-27, greenfield/perf-10)

Written by the perf-10 agent. Branch `greenfield/perf-10` (worktree `<checkout>`), on
greenfield/main 2d4f44a9 (fast-forward). Commit **ec57c012** (ListRec). Runs and tools in `<scratch>/perf10/`
(`ab.sh`, `run.sh`, `prof.sh`, `inner.sh` (now with `START`, it had none: perf-9's inner.sh ran whatever save the
prefix held), `tools/units.py`, `settled.py`).

## 1. ABBA 3: perf-9's b82d7877 (read_hooks bit, folded slot jobs) against base cf6c589a

Settled cell, START=prison, STABLE_STOP=1, GTT budget 15.65-15.67 GB on all four, no device loss, ms per present:

| Run | Build | fps | p50 | p90 | renderer all | Execute | slot_reads | index slots | helper | run_list | recording | on CPU | GPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| n3f | b82d7877 | 16.23 | 59.8 | 80.0 | 52.1 | 41.0 | 14.3 | 9.9 | 10.9 | 26.0 | 12.7 | 49.6 | 29.7 |
| b5 | base | 14.77 | 60.9 | 93.7 | 54.7 | 43.9 | 17.7 | 11.8 | 12.0 | 27.0 | 11.9 | 52.5 | 31.2 |
| n3g | b82d7877 | 15.53 | 58.7 | 89.6 | 50.4 | 39.9 | 14.1 | 9.8 | 10.8 | 24.9 | 12.0 | 48.3 | 31.4 |
| b6 | base | 16.10 | 58.2 | 82.6 | 55.0 | 44.6 | 17.6 | 11.4 | 11.9 | 28.0 | 12.6 | 52.5 | 34.9 |

With n3c (hand-off 9) three of three new arms are below all three base arms on the renderer total. **Solid: renderer
-3.6 ms a present** (51.2 vs 54.9 over these four; slot_reads -3.5, index slots -1.8, helper -1.1, on CPU -3.6). fps
does not separate (16.23/15.53 vs 14.77/16.10): present-to-present time is not the renderer total alone (GPU and
the title's own threads), and one 30 s window is noisy at this size.

## 2. Where list recording could run in parallel (n3c lat trace, last 20 s, 340 presents)

`exec`/`execd` pairs by seq (`VKB_LAT`), time per Execute including index slots, refresh, run_list and submit:

| lists in the Execute | per present | ms each (mean) | ms a present |
| --- | --- | --- | --- |
| 1 | 8.0 | 1.35 | 10.8 |
| 3 / 12 | 1 / 1 | 0.11 / 1.41 | 1.5 |
| 7 | 1.0 | 4.35 | 4.4 |
| 25-29 | ~3 | 0.6-4.6 | 7.0 |
| 31-32 | 3.0 | 5.1-6.9 | 16.9 |

Of ~41 ms of Execute time a present, ~29 ms are in Executes with 7 or more lists (the title records those lists on
its own threads, as the console allows); ~11 ms are single-list Executes, which list-level parallelism cannot split.
Upper bound with 4 recording threads, if the serial part (index slots ~10 ms, slot state, submit) stayed serial:
roughly 10-12 ms a present off the renderer. Not measured: the split of run_list into serial and parallel parts per
list (step 2 below gives it).

## 3. Reference (rule 9)

- victory-gpu records each title list on the title's own thread straight into a host list (host.rs:280 `HostList`):
  "Lists are recorded on many threads and run in submission order, so the transitions from a texture's real state are
  made at submission, in `prelude`" (host.rs:288-294, `states`, `prelude`). Per-list mutable parts are behind
  per-list mutexes (`deferred`, `scratch`, `states`); host descriptor heap sync runs aside (`sync_aside`).
- vkd3d-proton: each ID3D12GraphicsCommandList records on the calling thread into its allocator's own VkCommandPool
  (vkd3d-proton-fork libs/vkd3d/command.c:3139 `d3d12_command_allocator_init`, pool at 3191);
  nothing global is touched while recording except internally synchronised caches (pipelines, views).
- vkback differs: it replays the title's calls at Execute, on one thread (`Live::run_list`, live.rs). The lists are
  closed by then, so their recording can be fanned out per Execute without the title's threads.

## 4. What one list's recording shares today (inventory, read-only, file:line on ff2e46d6)

- **Per list, reset at begin_list** (now `ListRec`, ec57c012): pipeline, heaps, roots, targets, viewports, scissors,
  topology, list_state, vertex/index views, counted_threads; plus the cb, `bound`, `pass_open`, and in direct mode the
  epoch state `inline_epoch` clears (sync.rs:150: epoch_reads, att_written, need_barrier, body_ops, clamp_pro).
- **GPU-side state is thin:** every image stays GENERAL, every barrier is a global MemoryBarrier2, no layout tracking.
- **Cross-list dependencies (the work):**
  1. Barrier scope `since` (sync.rs:24-36, 150-160): list N+1's first `barrier_since` uses list N's stages. Cut: each
     list starts with an empty scope and a full barrier at its start (or a joiner cb at submit).
  2. Depth twins (twin.rs:143-260): `depth_newer`/`twin_newer` persist across lists; `depth_at`/`used` use the global
     op clock. Cut: each list records the side it needs first and the side it ends on; a submit prelude makes the
     copies against the running state (victory-gpu's `prelude` for texture states).
  3. Exact homes (exact.rs:113-160): `copied`/`due` keyed by the global epoch count; `stale_all` already makes them
     per list in effect. Cut: per-list epoch ids.
  4. **Slot state (the crux):** in-list `slot_reads` write slot state that the same and later lists' recording reads:
     `view_addr` goes into push words 0x101/0x102 (lib.rs push_one), `twin_slots`/`slot_img`/`read_hooks` decide twin
     copies, `exact.slots` home copies; Live's `slot_cache` decides whether a read writes at all. A serial pass over all
     lists' slots first is wrong (list N would see list N+1's writes). The descriptor bytes themselves are
     last-writer-wins at submit already.
  5. Image creation / residency / placed ids in lists (`obj()`, the placed path, `ensure_image`): order-dependent ids,
     refusals and supersedes.
  6. `sync_memory` at each list's first draw (`dir_due`): hoist to once per Execute.
  7. Shared memos (pipelines `built`, `attach_cache`, `views`, `nulls`, samplers): concurrent maps; the pipeline wait
     budget (`pipe_waited`) makes the dropped-draw set order-dependent (not incorrect).
  8. Rings and counters (`rect_next`, `scratch_next`, `stage_head`, query indices, stats, `prof` RefCell): atomics or
     per-list ranges, stats merged.
- **Vulkan:** one command pool `d.pool` for every cb (dev.rs:13; begin_list, sync.rs epochs and prologues,
  record_setup, the lat cbs, one_shot, the presenter; frees in `retire`): one pool per recording thread, `retire`
  frees into the owner's pool. BAR descriptor writes at disjoint offsets are memory-safe.
- **Locks on the in-list path:** umem locate/locate_span are lock-free; the umem state lock only via `stores_used`
  (open_stores) and `sync_memory` (copies()) on change; the texture provider's `meta`/`INFOS` locks; pipeline build
  queues. No PE-side calls in-list.

## 5. Design (proposed, not built beyond step 1)

Two phases per Execute with 2+ lists, the single-list path unchanged:
- **Phase A, serial on the renderer, in list order:** decode the calls, `obj()`, slot reads (state part and jobs),
  image creation/residency, pipeline lookup/build requests, and everything order-dependent. Its output per call is a
  *plan*: the call with what recording needs already resolved (pipeline/layout handles, push words incl. view_addr,
  twin/exact actions, attachment views, spans of vertex/index/indirect buffers).
- **Phase B, parallel, one ListRec + own command pool per worker:** turn each list's plans into vkCmd* (render passes,
  dynamic state, push constants, binds, draws, barriers inside the list). Ring offsets come from atomics.
- **Submit, serial:** lists in order, each behind a full barrier (cut 1), twin prelude copies (cut 2), then as today.
- What Phase A costs vs Phase B is the open number: perf-9 p1 has draw_call_inner self 2.9 %, push_block 2.1,
  attach_view 0.8, radv ~2 %, pre_op 0.6 of the renderer; slot_reads in lists 9.4 %, decode_call 2.6 % (serial).
  So roughly half of run_list moves; with 3 workers ~8-9 ms a present. Measure with step 2 before building step 3.

## Verifying runs needed (not run: GPU held by the maintainer)

Binaries ready: `<scratch>/perf10/bin-rec1` (ec57c012, PE + .so built from main 2d4f44a9 + ListRec), `bin-rec2`
(fa298c1c, same PE). Base = bin-rec1 for the barrier change (ListRec changes no behaviour).
- One smoke run of bin-rec1 (START=prison, STABLE_STOP=1, `SHOT_AT=40` for a shot): the pure move must look and run
  like main.
- ABBA bin-rec2 vs bin-rec1 (`ab.sh r2a:bin-rec2 r1a:bin-rec1 r2b:bin-rec2 r1b:bin-rec1`): GPU ms per present
  (settled.py) and fps; the last sync line's barrier count; a shot of one arm each. Keep fa298c1c only if GPU time
  does not grow beyond noise (~1-2 ms).

## Steps

1. Done (ec57c012): `ListRec`, the per-list state in one struct. No behaviour change (pure move; unit test
   `listrec::tests::reset_is_a_fresh_list`; vkback lib tests and policy pass). Needs one smoke run.
2. Cut the cross-list dependencies one by one on the serial path, each measurable alone: (a) *built, run pending*
   (fa298c1c): a full barrier at every list start instead of one narrowed to the previous list's `since` (direct
   precise mode); (b) `sync_memory` once per Execute, (c) per-list exact epochs, (d) twin
   sides recorded per list and the copies in a submit prelude. Then a profile label for Phase A vs Phase B work.
3. Then the plan type and the split of draw_call/dispatch_call/execute_indirect into resolve (A) and emit (B), with a
   recording pool of 3 threads (VKB_REC_THREADS, ab toggle until measured).

# Hand-off 9: run_list's +2.5 ms explained, slot memo measured and removed, cheap cuts (2026-11-27, greenfield/perf-9)

Written by the perf-9 agent. Branch `greenfield/perf-9` (worktree `<checkout>`), on int-next
cf6c589a, main 547acaf6 and f2631181 merged. Commits: **e41ade14** (slot memo, null skip, stride entries in the buffer
job, owed zero entries, `run_job` without Arc clones, full reset for a write of no view, img_slots compaction, file
splits), **3e064659** (uncommitted buffer views made aside: address and CPU-memory/no-memory kind), **b82d7877** (memo
and null skip removed again; `read_hooks` bit for slot reads; per-list issue copies only for vk-replay), merges cd36162a,
ff2e46d6. Runs and tools in `<scratch>/perf9/` (`ab.sh`, `run.sh` (+ `SHOT_AT`), `prof.sh <run> <bindir> [env]` =
fp profile + `perf stat` of the renderer, helper and submission threads, `tools/split.py`, `tools/cmp.py` (per-function
ms a present, A vs B, from two `perf script --no-inline -F ip,sym` files)).

## 1. run_list's +2.5 ms (hand-off 8): contention with the helper, not new work

Same fp build (int-next cf6c589a), f1 VKB_DESC_ASIDE=1, f2 =0, `perf record` 18 s on the renderer + `perf stat`:
- run_list by function (`tools/cmp.py`, ms a present): 17.9 (aside off) -> 20.7 (on). The growth is spread over
  everything in it: execute_indirect +17 %, draw_call +19 %, slot cache `holds` +29 %, decode_call +36 %, radv draw
  calls +30-40 %. No new function, no growth in job pushes, channel sends or allocation (malloc in run_list -0.1 ms).
- Renderer clock: 62.7 G cycles in 14.86 s on CPU = **4.22 GHz** with the helper, 79.0 G in 17.69 s = **4.47 GHz**
  without (-5.6 %); IPC is lower too. The 5800X boosts lower with one more busy core, and the helper (~12 ms a
  present of BAR writes and job reads) shares L3 and, in 2 of 18 one-second samples, the renderer's SMT sibling
  (`tasks.txt`: threads migrate freely). So the cost is the price of running the helper beside the renderer; the
  overlap still nets -6 ms a present (hand-off 8 ABBA).
- Side finding, fixed in e41ade14: with VKB_DESC_ASIDE=0 the index slots took **48 ms**, twice the code before the
  helper. 28 ms of it were `lock inc/dec` in `run_job` (Arc clones of the job context and umem per job): a locked
  instruction right after descriptor bytes went into the BAR mapping waits for the write-combined stores to drain.
  `run_job`'s immediate path borrows both now. Lesson: no atomics on a path that writes BAR memory per item.

## 2. Slot memo (lever 2 of hand-off 8): built, measured, removed

- What it was (e41ade14, slotmemo.rs): what `write_slot` made, keyed by the three words (constant view, buffer view
  arguments, image descriptor blob + image + `hold_lower` level), emptied on any image's views going (`take_views`),
  buffers made/gone, resource creation, `targets_at`, every view-table event. Live looked the words up before the
  resolve; a hit did only the per-slot part. Port reference: victory-gpu `HostHeap::make_listed` / `ListViews`
  (descriptor/host.rs:2739, 5865), per recording, constants and samplers left out; index slots (`make_at`) have none.
- Null skip: a slot written null again skipped (bit per slot). **35 hits per 60 presents.** The ~21k not-a-view index
  slots a present are views *going* (victory-gpu `SentSlots::send` sends a non-view only on the transition,
  descriptor/sent.rs), not nulls repeated. The events line now splits "misses not a view ... of them N index slots"
  (all 1.28-1.29M of them are index slots).
- ABBA 1 (settled cell, STABLE_STOP=1, GTT budget 15.90-15.92 GB on all arms, ms per present, `tools/units.py`):

| Run | Build | fps | p50 | p90 | renderer all | slot_reads | index slots | helper | run_list | recording | on CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| a1 | base cf6c589a | 15.50 | 59.0 | 92.2 | 54.4 | 17.2 | 11.6 | 11.8 | 25.6 | 11.3 | 52.4 |
| m1 | e41ade14 (memo) | 15.27 | 59.7 | 88.3 | 54.4 | 16.8 | 10.8 | 10.9 | 27.3 | 12.1 | 51.6 |
| m2 | e41ade14 (memo) | 14.70 | 61.6 | 97.8 | 55.4 | 17.0 | 10.9 | 11.0 | 27.7 | 12.2 | 53.2 |
| b3 | base cf6c589a | 14.97 | 61.3 | 93.3 | 53.9 | 17.4 | 11.7 | 12.0 | 26.5 | 11.8 | 51.8 |

  a2 (base) lost the device and is left out (devlost/README.md). The memo wrote **43k of ~88k index slots a present**
  from its entries (emptied ~5.5 times a present), yet index slots fell only ~0.8 ms and the renderer total did not
  move. Profile p1 against f1: write_view -3.1 ms, but write_memo +2.3, the memo lookup +0.8 (a cache miss, like the
  resolve it replaced) and slot_reset +1.0. **The per-slot cost is the per-slot state (slot_img, shown, the exact and
  twin maps, the stride table, the job), not the resolve and decode.** Same lesson as hand-off 7; the memo is
  removed (b82d7877, rule 17), VKB_SLOT_MEMO with it. Do not try a words memo again for the index slots.
- Kept, correct on their own: the stride entry and view address ride in the buffer job (1 job instead of 3), zeros
  for a slot that held a buffer view are owed until its write ends (a buffer over a buffer writes none): job pushes
  -2.9 ms in the profile (queue_write+run_job 4.4 -> 1.5), helper -0.9 ms; the full reset for a write of no view
  (before, a nulled slot that had shown a depth twin kept marking the twin written at every read), `img_slots`
  compaction (it grew by a push per slot write without end).

## 3. Cheap cuts in b82d7877 (measurement pending: n3 arms)

- `read_hooks`: one bit per slot says whether a read may act on a twin or an unaligned copy; `slot_read_at` (every
  read, ~150k cache hits a present in lists) skips the twin map, slot image and copies map lookups otherwise.
  Profile share of slot_read_at in f1/p1: ~2.2 ms a present.
- `begin_list`/`end_list` copied every issue name into a map per list (~200 a present) for `status`, which only
  vk-replay reads: live skips it (maintainer / parity-4 finding).
- ABBA 2 (same table columns; n3 = b82d7877 .so, same PE as base):

| Run | Build | fps | p50 | p90 | renderer all | slot_reads | index slots | helper | run_list | recording | on CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| b3 | base cf6c589a | 14.97 | 61.3 | 93.3 | 53.9 | 17.4 | 11.7 | 12.0 | 26.5 | 11.8 | 51.8 |
| n3c | b82d7877 | 15.53 | 58.8 | 89.8 | 51.1 | 14.1 | 9.5 | 11.0 | 25.9 | 12.5 | 48.9 |
| b4 | base cf6c589a | 14.80 | 62.1 | 87.5 | 59.0 | 18.6 | 12.1 | 12.5 | 30.4 | 13.5 | 56.5 |

  GTT budget 15.91-15.92 GB on all three. n3a did not start (title int3 at 0x19f4f58 right after a2's GPU reset, the
  known after-reset start failure), n3b lost the device (present 1815); n3d was cancelled for the hand-off.
  **One clean n3 arm only: a guess, not solid.** slot_reads -3.3/-4.5 ms against the two bases (index slots -2.2/-2.6:
  the folded jobs and the read bit), renderer -2.8/-7.9, but b4 is 5 ms above b3 on the same build, so the noise is
  of the size of the gain. Next agent: two or three more n3 arms against base (`ab.sh n3x:bin-n3 bx:bin-base`).

## Open / next steps (ranked by measured size)

1. **run_list ~27 ms** is the unit. Its recording (~12 ms) and in-list slot reads (~5) are thin per call (draw ~1.2 us,
   read ~32 ns); per-call micro-cuts have repeatedly not shown up in ABBAs (hand-offs 7, 9). The structural lever is
   recording lists on more than one thread, as victory-gpu's recording jobs do: needs the per-list state (sync epochs,
   twins, exact homes, slot state) split from the command recording. Design first.
2. **Index slots ~11 ms**: per-slot state on the renderer. A memo does not help (above). Options: shrink the state
   touched per slot (slot_img/shown/naming are 3 random accesses per slot; one packed per-slot record would be one),
   or move the whole state part off the renderer behind a per-Execute dependency (the recording reads only twins,
   exact homes and slot images).
3. `refresh_dirty` 2-4 ms: radv's CmdCopyBufferToImage CPU cost on the renderer (fill path, parity-4's area).
4. Event decode/allocation ~3 ms (`event_inner` self 2.6, malloc/free ~3 in batch/event/call): pooled `Call` vectors.
5. Device losses: 2 of 8 perf-9 world runs (a2 base, n3b new), both TCP permission faults in RADV's normal VA range
   (0x8006...), see devlost/README.md.

# Hand-off 8: index-slot descriptor bytes on a helper thread (2026-11-27, greenfield/perf-8)

Written by the perf-8 agent. Branch `greenfield/perf-8` (worktree `<checkout>`), on
greenfield/main 4fd2fc72 (parity-3 + perf-7). Commit **d7056876** (signed). Runs, binaries and tools are in
`<scratch>/perf8/` (`ab.sh`, `run.sh`, `settled.py`, `tools/units.py`, which now also prints index slots, the
join wait and the helper's time).

## The port (rule 9: victory-gpu descriptor/sync.rs `sync_aside`)

victory-gpu makes a submission's changed heap slots (`sync_heaps` -> `HostHeap::make_at`) on its
`victory-heap-sync` thread, beside the preparing, and waits for the round before the lists go to the queue
(`SyncedHeaps::drop`). vkback now does the same with `write_view`, split in two (descjob.rs):
- **State part, on the renderer, in slot order:** slot_set, show_image, twins, exact homes, buffer_slots,
  view_addr, placed images made, superseded or refused, uncache.
- **Bytes part, as a job:** raw bytes, a null slot (9 descriptors), or a buffer view located through umem's
  lock-free `locate_span`, cut by `view_range` and made with vkGetDescriptorEXT (+ raw twin + texel form).
  Image descriptors are made on the renderer and handed over as bytes, so a job never holds a view handle the
  renderer could destroy.
- The jobs collected from an Execute's index slots on go to the helper at `index_slots_end`. Later writes go
  as the next batch at `flush_held`, so the order is kept. The **submission thread** waits for the latest round
  before vkQueueSubmit.
- **First try, not kept:** a join on the renderer at `flush_held`. Run n1: the renderer waited 9 ms a present,
  because an Execute records only ~0.6 ms after its index slots while a batch takes the helper ~2.3 ms. About 5
  Executes a present carry index slots, with ~1.5 ms of run_list on average each. The overlap has to reach
  across Executes, so the wait belongs where victory-gpu has it, right before the queue.
- `VKB_DESC_ASIDE=0`: every job runs at once on the renderer (registered in toggles.txt as `ab`).

## ABBA (settled cell, STABLE_STOP=1, GTT budget 15.90-15.92 GB on all arms, ms per present)

| Run | Build | fps | p50 | p90 | renderer all | slot_reads | index slots | helper | run_list | on CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| x1 | new (a2) | 16.03 | 59.2 | 75.7 | 58.5 | 17.8 | 11.7 | 12.0 | 27.2 | 54.6 |
| b1 | base | 14.47 | 66.0 | 73.8 | 64.8 | 27.6 | 22.1 | - | 24.5 | 61.0 |
| b2 | base | 13.23 | 67.3 | 93.0 | 65.5 | 27.8 | 22.3 | - | 24.6 | 61.5 |
| x3 | new (a3) | 14.53 | 61.4 | 96.8 | 60.1 | 18.0 | 12.0 | 12.2 | 27.4 | 56.1 |
| x4 | new (a3) | 15.43 | 59.7 | 79.1 | 58.8 | 17.7 | 11.7 | 12.1 | 26.5 | 54.9 |

- x2 (new) and b3 (base) lost the device, both with the known signature (UTCL2 TCP, PERMISSION_FAULTS 0x3, from
  vkback-submit; x2's fault was at 0x800664e48000, with ~440 unbinds in the 200 ms before). Both builds hit it, so
  this change did not cause it. Those two runs are left out of the table.
- a2 -> a3 only fixes a boot-time case: collected jobs could stay pending until the helper started. It has no
  effect in the settled phase.
- **Solid:** renderer -6 ms a present, index slots -10 ms, fps +1.5 (mean 15.3 against 13.9), p50 -7 ms.
- Why the gain is smaller than the 12 ms moved: run_list grows from ~24.5 to ~27 ms. The cause is not measured.
  Candidates are contention between the helper's writes into BAR and the renderer, and cache effects; profile it
  before naming one.

## Open / next steps

1. *Superseded 2026-11-27: built and measured in hand-off 9, no gain, removed.* **Memoise the state part** (the remaining ~12 ms of index slots, ~88k slots a present, 89 % of the words
   repeat; hand-off 7, open 1). The bytes part is now off the renderer, so a memo pays only if it skips
   resolve and the state work: the resolve, the `Placed` key lookup with its supersede/make, `buffers.get`, and
   view_for. Invalidation is the hard part. Placed ids change when images are made, superseded, let go or
   refused (`placed_ids`, `lazy`). The umem mapping no longer matters for the memo, since the helper locates
   every buffer view again. view-table generations are in the words. A per-slot "null written null again" skip
   is the cheapest first cut: 1.31M not-a-view misses per 60 presents.
2. Profile x-build (frame pointers, perf7 notes) to see where run_list's +2.5 ms comes from, and the share of
   write_view still on the renderer.
3. The helper takes ~12 ms a present on one thread. If the renderer gets faster, two helpers (split by batch)
   would keep the submission thread from waiting. That wait shows as "aside: the submission thread's wait".

# Hand-off 7: where the renderer's slot time goes, index slots, profiling with call graphs (2026-11-27, greenfield/perf-7)

Written by the perf-7 agent. Branch `greenfield/perf-7` (worktree `<checkout>`), on int-next
a62748af. Runs and tools in `<scratch>/perf7/` (`run.sh`, `ab.sh <run:bindir>...`, `perf.sh`, `tools/under.py`).
Commit: bae92e2e (diagnostics: slot cache hit/miss counters, slot read time split into index slots and list reads).
No measured win this round: the micro-cuts below were measured as no gain and are not committed.

## Measuring (what changed against hand-off 6)

- **perf.sh truncated every dwarf profile** (p0, p1: "data size field is 0"): `timeout $((S+5))` killed perf while it
  was still writing (map synthesis of the Wine process takes seconds). perf7/perf.sh gives it S+180.
- **libvkback_unix.so has no unwind tables:** dwarf stacks stop at the first vkback frame (only self time is usable).
  For call graphs build a profiling copy: `CARGO_TARGET_DIR=<scratch>/perf7/target-prof RUSTFLAGS="-C
  force-frame-pointers=yes -C force-unwind-tables=yes" cargo build --release -p vkback-unix` and record with
  `PERF_CG=fp` (p3: full renderer stacks, 15.6k samples). `perf script -F ip,sym > stacks.txt; tools/under.py
  stacks.txt <frame>...` lists the children of a frame with inclusive shares.
- `PERF` must end before STABLE_STOP: the cell settles at 53-63 world s, so `PERF="20 18"`.
- New counters in the frame line (this branch): `slot cache hits`, `misses not a view`; profile labels
  `live: slot_reads at Execute (index slots)` and `live: slot_reads in lists (...)` (the two sum to the old label).

## Where the slot time goes (settled cell, int-next 2ed76efe + counters, p1/p2/p3)

- **The slots an Execute brings (victory-gpu heap sync, `resync_title_writes`, picked by index) are 21.6 of the 27 ms of
  slot_reads a present** (p2: 1,295 of 1,618 ms per 60 presents). In-list reads: ~152k a present, almost all cache hits,
  ~35 ns each (5.4 ms). Index slots: ~88k a present (PE line: 66.8k holding a view, 21k nulled), ~245 ns each, nearly
  all misses: they are slots whose bytes changed (`SentSlots::send` sends only changed records).
- Corrections to hand-off 6: hits are ~157k a present and the hit rate is 65 %, not 204k / 85 % (p1: 9.41M hits of
  14.44M reads per 60 presents). Misses ~84k a present, 21k of them not a view.
- **Miss kinds** (p3, per 60 presents): placed 1.73M, not a view 1.31M, constant 0.98M, shader 0.65M, unordered 0.47M,
  sampler 0. **89 % of the missed words (4.6M of 5.15M) were written to some slot earlier in the same 60 presents:** the
  title rewrites the same views into other slots (a ring), so the address-keyed slot cache misses while the words
  repeat. This is the lever for the 21.6 ms (open item 1).
- Profile p3 (frame pointers, inclusive share of the renderer thread): slot_reads 40 % (without the diagnostic's own
  6 %), of it write_view 22 % (write_buffer_view 6.8, write_null_slot 2.4, write_buffer 2.1 + the umem lookup inside it
  2.6, pf_count of write_view 1.2, show_image 0.7, view_for 0.5), Paged::holds 4.0, slot_read_at 2.7, resolve 2.3.
  run_list 31 % (execute_indirect -> draw_call 12.7, in-list slot_reads 7.0, decode_call 2.4). umem `get_or_gap`
  4.7 % in all: 2.6 under write_buffer (locate_span, committed_from), 0.8 under push_block. On CPU 91 % of the wall
  time (p2: 3.68 s on CPU per 60 presents of 4.05 s); "present: wait for the submission thread" 2.3-2.5 ms a present.

## Tried, not kept: per-unit cuts on the slot path (diff: <scratch>/perf7/candidate-c1.diff)

No behaviour change: the slot cache keeps 64 pages at hand (a table by page
number) instead of the last one (in-list reads jump between heaps; the map lookup behind it was the 4 % of holds);
write_view's count is a plain counter, not a `pf_count` label (1.2 %); `View::resources` returns an array (an
allocation per miss); the second cache check after a miss only runs in a traced run (it could not hit otherwise).
ABBA, int-next a62748af, settled cell, GTT budget 15.89-15.91 GB on all four (`tools/units.py`: ms per present, last
4 profile lines):

| Run | Build | fps | p50 | p90 | renderer all | slot_reads | run_list | on CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| a1 | base | 14.57 | 66.1 | 74.0 | 64.8 | 27.1 | 25.6 | 61.0 |
| c1 | cuts | 13.53 | 66.9 | 83.4 | 65.2 | 26.2 | 26.2 | 61.2 |
| c2 | cuts | 14.10 | 66.8 | 77.5 | 66.2 | 26.4 | 26.1 | 62.1 |
| a2 | base | 14.97 | 65.2 | 73.4 | 64.9 | 26.6 | 25.3 | 61.2 |

slot_reads maybe -0.5 ms, inside the noise; renderer total not lower. **Lesson:** the profile shares of `holds`
(4 %) and the `pf_count` scan (1.2 %) did not turn into time saved; the slot path's cost is not in its lookups but in
the per-slot work of ~88k writes a present. Cut the work (open item 1), not the lookups.

## Streaming A/B (maintainer's request)

q1 main 23a212bd 13.47 fps (p50 67.5, p90 79.9, GPU 35.5 ms) against q2 int-next 2ed76efe (streaming merge) 14.13 fps
(p50 64.4, p90 82.7, GPU 36.7), back to back, GTT budget 15.90 / 15.91 GB on both (VKB_GTT_BUDGET_GB not set: main
does not read it). Present's wait for the submission thread 145 vs 138 ms per 60 presents. The streaming merge does not
cost settled fps.

## Open / next steps

1. **Memoise slot writes by their words** (the 21.6 ms): 89 % of the index-slot misses repeat words written before.
   What a words triple makes (the descriptor blobs per binding, the stride entry and view address, the image or
   buffer it shows) is a function of the words and of state that changes rarely: view-table entries carry their
   generation in the words; placed views depend on `placed_ids`/images (made, superseded, let go, refused); buffer
   views on umem's mapping of the address (`locate_span`, `committed_from`; directory generation changes ~90 times
   a present in the cell, so key buffer entries on the record's own seq, or check the location again, which is cheap
   next to the rest). The per-slot side effects (`slot_set`, `show_image`, `twin_slots`, `exact` attach/detach,
   `buffer_slots`, `view_addr`, refused slots) stay per slot. Mirror check (rule 9): victory-gpu does the same work
   once per changed slot too (`sync_heaps` -> `HostHeap::make_at`), but on its own thread (`sync_aside`,
   descriptor/sync.rs), beside the preparing; it does not memoise either. Not-a-view misses (1.31M) are already cheap
   per slot (write_null_slot 2.4 % in all); a null slot written null again could be skipped with a per-slot "is null"
   bit.
2. **Overlap index slots with other work** (victory-gpu's `victory-heap-sync` thread): the bytes part (resolve,
   locate, vkGetDescriptorEXT, the BAR copy) is thread-safe; the state part is what this Execute's recording reads
   (twins, exact homes, slot images). Splitting write_view into prepare/commit is a larger change than (1).
3. run_list: execute_indirect -> draw_call is 12.7 % (recording), decode_call 2.4 %.

# Hand-off 6: GPU time per present 62 -> 34 ms (ExecuteIndirect clamps out of line), renderer CPU next (2026-11-27, greenfield/gpu-perf)

Written by the gpu-perf agent (round 6). Branch `greenfield/gpu-perf` (worktree `<checkout>`), on
greenfield/main 9fa32428. Commits: 507d892c (clamp prologue, the gain), ce22cf27 (`<shot>.gpuprof` diagnostic),
5b65e494 (renderer CPU; 46124f3d + 5f53a43d reverted by ed687265), ecc59773 (umem bind log, device losses). Runs and scripts
in `<scratch>/gpu/`. 507d892c and ce22cf27 are in greenfield/main 1bcce5f0, ecc59773 in int-next (87b5fa6c).

## How to run / measure

- `gpu/run.sh <run>` (from stream/run.sh; `SO=`/`EXE=`, `RGP="<world s>..."` takes RADV SQTT captures into
  `<run>/rgp/`, `PROF=<world s>` touches `<run>/shot.gpuprof` (needs `EXTRA_ENV="VKB_LIVE_SHOT=<run>/shot"`)).
  `gpu/run2.sh` is the same plus the 19 GB MemAvailable wait before the game starts (p1 died at boot under memguard
  with 12 GB free at start: the previous run's memory was still being released). Use run2.sh.
- `gpu/ab.sh <name:bindir>...`: one STABLE_STOP run per argument, in order.
- `gpu/settled.py <run>...`: settled phase = last 30 s before STABLE_STOP ended the run: fps, present-to-present
  p50/p90/p99, GPU ms per present (VKB_LAT `gpu`/`gpuend` union), the last sync line.
- RGP headless: `capture-tools/bin/rgp.sh open <file.rgp>; pane summary|barriers|expensive|pipelines|events; shot <png>`
  works as documented (r1). Close it before a game run (RAM).

## Step 1: where the 62 ms went (RGP r1, settled cell, main 9fa32428, frame 2915)

- RGP "Barriers": 0.06 % of the frame in barriers, 0.73 barriers per draw/dispatch. **Barrier drain time is not the
  cost; the serialisation it causes is.** GPU idle 0.1 %, yet the wavefront occupancy is near 0 for long stretches
  (27-47 ms of the traced frame): a long chain of small `vkCmdDrawMeshTasksIndirectEXT` (about 20 us, 48 waves each)
  running one at a time.
- Pipelines pane: the clamp shader (bucket 9) had 5,230 `vkCmdDispatch(1,1,1)` a frame, 21.8 % of all events.
  Each ExecuteIndirect in direct mode recorded clamp dispatch -> CS-to-indirect barrier -> end of render pass ->
  (next draw) attachment barrier (a full graphics drain) -> new render pass. vk.log, 60 presents: ~9.9k barriers a
  present for ~14.8k ops (title 714, attachment 4,114, the rest clamp barriers).
- Title compute: about 8 pipelines with tiny grids (1-192 groups), 120-144 VGPRs, occupancy 10-14, run 1.3-3.6 ms
  per dispatch (5.4, 5.2, 5.2, 4.2, 4.2, 3.7 ms of event time per frame): pipeline buckets 130, 125, 127, 132, 131,
  129 (RADV PSO hashes 0x00B20D7FB2ED8A2B, 0x56926DE4F1621A35, 0x1E622E7AAA1B2874, 0xE86F4C5F0DD0A20A,
  0xA79408EE8EB91345, 0x8F002A67517AF65C). Serial loops in few waves, as in handoff-vkback-batching.md. Which title
  shaders they are: the `<shot>.gpuprof` run p2 (clamp build, settled cell, one frame serialised by the marks):
  44.0 ms in marked spans: dispatch 22.7 ms (4,766), draw 11.8 ms (4,970), barriers/descriptor spans 7.6 ms,
  indirect clamps 0.9 ms (5,153). **No single shader dominates:** the costliest are single dispatches of compute
  5cf00dc3... 1.74 ms, f22a76fc... 1.15 ms, 919bafe0... 1.06 ms, 2dc364df... 0.68 ms, 940c2635... 0.60 ms; draws
  1df91ec8/2d0cace6 0.84 ms in 35, mesh ef540905/94d28115 0.74 ms in 191 (list in p2/vk.log). The 3-5 ms durations
  in RGP were inflated by SQTT; the title compute is a long tail, not a few bad shaders.
- Not measured as a cost: wave32/64 (CS from the translator run as RADV picks; mesh is wave64), robustness
  (umem enables robustBufferAccess2/robustImageAccess2 as supported, robustBufferAccess off; vkd3d-proton enables
  robustBufferAccess2 too), sparse binding (no binds in the settled phase), per-op submits (none: ~4 submits a
  present, one per Execute through the submission thread).

## Step 2: the fix (507d892c)

Direct mode now puts every clamp of an epoch into one prologue command buffer, as the staged mode's epoch prologue
(`close_epoch`) already did: the first clamp of an epoch ends the current command buffer there and opens the prologue
plus a new body; later clamps join the prologue; the next barrier point (`inline_epoch`, `close_epoch`, `end_list`)
ends it with one compute-to-indirect barrier. D3D12 makes the arguments final at the epoch's barrier (a writer needs a
transition to INDIRECT_ARGUMENT), so all clamps may run right after it. An indirect op no longer ends the render pass
(`pre_op`, `INDIRECT_CLASS`). Fallback in line (counted, "ExecuteIndirect clamp in line") only when the epoch holds
staged descriptor copies (direct mode stages only for buffers without a mapping; 0 in the runs). The epoch code moved
from lib.rs to `vkback/src/sync.rs`.

| Run | Build | fps (last 30 s) | p50 | p90 | p99 | GPU ms / present | GPU busy | attachment barriers (run) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| a1 | main 9fa32428 | 13.3 | 74.5 | 89.3 | 124.9 | 61.9 | 82 % | 2,066,883 |
| (stream/b1) | main fb1568ed | 13.5 | 73.5 | 86.1 | 117.1 | 62.4 | 84 % | 2,070,511 |
| a2 | main 9fa32428 | 13.1 | 73.7 | 91.0 | 148.8 | 60.6 | 79 % | 2,009,098 |
| c1 | + 507d892c | 15.4 | 62.7 | 73.4 | 95.0 | 34.4 | 53 % | 9,342 |
| c2 | + 507d892c | 14.3 | 63.8 | 78.7 | 181.7 | 35.6 | 51 % | 7,579 |
| t1 | + 507d892c + attachment change (dropped) | 14.8 | 65.7 | 75.6 | 92.6 | 34.6 | 51 % | 2,733 |

- *Solid*: GPU ms per present -27 ms on two runs a side. Frame times gain less: the frame is now **renderer-CPU-bound**
  (c1: "all events" 3,688 ms per 60 presents = 61 ms a present; Execute 48 ms of it: run_list 26, slot_reads 25,
  recording 12).
- Tried and dropped: no attachment barrier between two draws on the same attachments in different render pass
  instances (vkd3d-proton emits none there: command.c `vk_render_pass_barrier_from_view`, "The common case for color
  attachments is that this is a no-op"; a clear stays fenced, it is a transfer command). After 507d892c almost all
  attachment barriers were gone anyway (they came from the indirect pass breaks): t1 = c1 within noise, so not kept.

## Renderer CPU (started at the end of the round, not measured yet)

- Profile stream/b1 settled (2,295 samples, fb1568ed): flat. slot_reads ~40 %, run_list ~36 %; hottest functions
  slot_reads 6.6 %, memmove 5.1 %, event_inner 5.1 %, draw_call 5.0 %, write_view 4.1 %, Paged::holds 3.8 %,
  ViewTable::resolve 3.1 %, slot_read_at 3.0 %, write_null_slot 2.4 %, malloc/free ~6 %.
- Per present: ~240k slot reads (85 % cache hits), ~44k write_views, ~21k "slot is not a view" (each resolved,
  noted and nulled again: the slot cache skipped unresolved slots), ~22k `note()` calls (each allocated its key).
- Tried and reverted (ed687265 reverts 46124f3d and 5f53a43d): caching NotAView slots in live's slot cache. n2 (with
  it, no device loss: 15.2 fps, p50 65.0, GPU 35.3 ms) logged "slot is not a view" at the same 1.27M per 60 presents
  as c1, and renderer "all events" was 3.8-3.9 s per 60 presents against 3.7 s. write_view has one caller (live.rs
  slot_reads, after a cache miss), so these are misses on words that changed since the slot's last read (a slot
  that alternates between a view and a non-view record), not repeats a one-entry cache can skip. **Lesson:** check
  whether an issue count is repeats or changes before caching it away.
- 5b65e494 (note() allocates its key only for a new kind) stays: correct, but its gain is not separable (unmeasured).

## Device losses (2026-11-27 11:02-11:09, three agents' runs; lead, not solved)

- stream/s4, correct/c5, gpu/n1: GCVM_L2 PERMISSION_FAULTS 0x3, client TCP, RW 0, then a gfx ring timeout
  (<scratch>/devlost, maintainer's notes). n1 (bin-cpu1) faulted at 0x8006_65e0_1000/_d000 before the world while the
  title unviewed pool pages at 0x6bc020000/0x6fd100000; n1 and c5 faulted from vkback-live (the setup submission:
  fills and refreshes reading title memory), s4 from vkback-submit (lists). Builds that ran clean before lost the
  device once, so the cause is shared, not the newest commit of each.
- *Guess:* umem binds/unbinds on its own sparse queue and waits on the CPU (`flush_binds`), unordered against work in
  flight on the graphics queue; a pool unview or decommit changes page tables under a GPU read still running (a
  late vkback fill of a texture whose memory the title unviewed). vkd3d-proton orders sparse binds on the queue.
  The D3D12 path's counterpart: crates/victory-gpu/src/tiles.rs puts `UpdateTileMappings` on the queue in a
  submission-time step of the list that writes the level, "so the mapping is ahead of the copy on the queue".
  A port: umem's unbinds wait (sparse-queue semaphore wait) for vkback's timeline to pass what was submitted before
  them, and vkback's next submission waits for the bind's signal.
- Tool: `UMEM_BINDLOG=<file>` (ecc59773, in int-next as 87b5fa6c; umem/src/bindlog.rs): binds/unbinds and flushes with CLOCK_MONOTONIC ns;
  match against `journalctl -k -o short-monotonic`. `gpu/dl.sh <name>...` runs repros with it and saves the kernel
  lines. d1 (bin-dl, settled cell, 14.1 fps, GPU 35.7 ms) ran clean: no repro. Its log shows the churn the race
  needs: 380k binds, 222k unbinds, 600k CPU-waited sparse submissions (`flushed`) in the run, and in the settled
  last 30 s still ~920 unbinds, ~460 binds and ~1,380 flushes a second, all while the graphics queue runs.
  (Each flush is a vkQueueBindSparse plus a fence wait on a title thread: a CPU cost of its own, not measured.)
  d2 (same, 14.9 fps, GPU 35.6 ms) ran clean too, as did n2/n3 (no bind log): 0 repros in 4 runs. The race is
  not proven; keep UMEM_BINDLOG on in every run (brief-common.md) until a repro carries the log.
- n1's build carried 46124f3d (since reverted); n2 with the same build ran clean, as did int-next n5 with 507d892c.

## Open / next steps

1. Renderer CPU is the frame limit now (~61 ms a present: Execute 48 ms = run_list 26 + slot_reads 25 + recording
   12). The profile is flat (no function over 7 %). "slot is not a view" misses are changed slot words (content),
   not repeats. Next levers: the slot-read hit path (~204k hits a present: page lookup + twin/exact hooks in
   `slot_read_at`), and overlapping slot resolution with recording on another thread.
1b. Device losses: when a repro carries a bind log, look for the fault page (kernel address minus the window bias;
   0x8000_0000_0000 if the guess holds, so 0x8006_65e0_1000 = title 0x6_65e0_1000) among the unbinds in the
   flushes just before the fault; if found, port the queue ordering (tiles.rs counterpart above).
2. GPU: the title compute dispatches above (~25-30 ms of event time, overlapping); identify their shaders with the
   gpuprof run and compare the translated code with the DXIL (waterfall loops, address translation).
3. Clamps: still ~5k dispatches (1,1,1) a frame, now overlapped in one prologue per epoch; one dispatch per prologue
   reading its records from a buffer would cut the recording too (clamp.comp change; the .spv files are untracked,
   so coordinate the rebuild).
4. Context rolls: RGP marks "hardware context rolled" on the mesh indirect draws; not measured.

# Hand-off 5: main's regression bisected, committed_from lock-free, copies by chunk generation (2026-11-27, greenfield/perf-5)

Written by the perf-5 agent. Branch `greenfield/perf-5` (worktree `<checkout>`), on
greenfield/main 154bdd75. Commits: 24c2e07f (umem `committed_from` lock-free, merged into main), eb6e4183
(copies listed only when a chunk changes; NOT merged yet), merges 9204b19a, 25fcd45c. Runs in `<scratch>/perf5/`.
The pipeline-build task this round started with is parked (below): the regression outranked it.

## How to run now (changes against hand-off 4)

- `perf5/run-gf.sh <run> [prev]` takes `EXE=` and `SO=` (any build, e.g. an older run's binaries as a control);
  `perf5/build-at.sh <commit>` builds both sides at a commit in the bisect worktree `VIctory-gf-bisect`
  into `perf5/bin-<commit>/`.
- **Take a control in the same session.** Main's state moves under you (texture rounds, heap sync), and so does the
  scene: since 09:18 `autorun.sh` holds Enter 10 s at the first world frames (cutscene skip, `SKIP_HOLD=0` off),
  so the +3..+20 s window is the cell, not the cutscene. Runs before that time (everything up to perf5/a1) measured
  the cutscene. Keep SKIP_HOLD the same on both sides.
- `perf5/incl.py <perf script -F ip,sym --inline>`: inclusive and self share per symbol (each counted once per sample).

## The regression on main (measured, one 25 s run per point, cache pre3, control c1 = p29's binaries)

| Run | Build | p50 | renderer busy / frame | write_view µs x per present | recording µs/op | VRAM | arena images |
| --- | --- | --- | --- | --- | --- | --- | --- |
| c1 | p29 binaries (perf-2 d87bb4aa) | 52.8 | 55.2 | 0.370 x 44.0k | 1.98 | 7.6 GB | 1,490 |
| b-85a6021f | geometry, before sparse-always (no perf-4) | 77.3 | 99.7 | 0.888 x 45.7k | 1.78 | 15.5 GB | 12,620 |
| b-b74e6033 | geometry merge | 79.2 | 82.9 | 0.502 x 41.0k | 4.59 | 15.1 GB | 11,495 |
| b-73a2727a | + heap-sync | 94.5 | 91.8 | 0.432 x 53.8k | 4.39 | 14.6 GB | 9,324 |
| d2 | main 3f883566 | 87.9 | 107.3 | 0.646 x 60.7k | 2.80 | 14.5 GB | ~10,000 |

Three separate effects:

1. **Images for every texture any slot names (texture area, handed to the texture agent).** From 55b679bf/85a6021f
   (view heaps read whole) and kept by heap-sync 9d3dfbff (every slot the title writes is sent): 10x the textures
   (linear 21.9k vs 244, swizzled 89k vs 731, "placed textures superseded" 80k vs 0, refreshes 104k / 9.8 GB vs 7k),
   VRAM at vkback's own room line (~87 % of budget) with refusals and let-go sweeps. Content plus churn, a correct
   picture's cost. **Numbers that belong to (1), not to recording:** `be: create_object`, `img: upload`,
   `tex: let go idle`, refusals/retries and texture refreshes; in the fp profile f1 (+10..+25 s) none of these show
   up, so the per-unit numbers below are not texture churn in that window. Textures round 2 (70736756) cut
   refusals and supersedes (t11).
2. **Recording per op 1.8 -> 4.6 µs with sparse-window mode always (f1d6d57b / da9931d6),** 2.8 after 6281f395,
   3.1-3.8 on 920daca7 (a1-a4). Of it in f1: `sync_memory` 2.3 -> 3.2 % (umem `copies` per directory change, fixed in
   eb6e4183); the rest not located yet (see open items).
3. **write_view per write +0.28 µs:** umem `committed_from` (6281f395), a BTree walk of 64 KiB mappings under the
   state lock for every buffer view longer than its chunk's run, 5.4 % of the renderer (f1). Fixed in 24c2e07f.
   Plus write_views per present +40 % with heap-sync (content: 42-66k view slots and 14-20k nulls a frame;
   `write_null_slot` 2.4 % in f1).

Lists per present in the world are ~200 on every build (c1 and d2 alike): no work lost.

## Changes

1. **24c2e07f, umem `committed_from` lock-free:** hops run by run through the lookup (a record's run reaches its
   chunk run's end; the next record must start exactly there, else a hole). Same result as the tree walk. GPU test
   `sparse_span_crosses_runs_up_to_a_hole`.
2. **eb6e4183, copies by chunk generation:** `Memory::copies_generation` (bumped when a chunk is made or freed);
   live's `sync_memory` lists the copies only when it changed. sync_memory moved to `vkback/src/directory.rs`.

## Measurements (window +3..+20 s, cache pre3, TD tr4)

| Run | Build | p50 | p90 | p99 | renderer busy / frame | write_view µs | recording µs/op |
| --- | --- | --- | --- | --- | --- | --- | --- |
| a1* / a3 | main 920daca7 | 107.0 / 100.1 | 246.4 / 196.4 | 559 / 529 | 119.2 / 107.7 | 0.745 / 0.671 | 3.11 / 3.20 |
| a2 / a4 | + committed_from | 81.5 / 69.1 | 179.6 / 124.8 | 553 / 238 | 88.4 / 75.2 | 0.409 / 0.451 | 3.47 / 3.83 |

On main 154bdd75 (cell scene after the skip hold: frame p50 ~33 ms with a long tail, whole-world fps 8.7-9.0 on
n1-n3 from the skip transition; frame times do not separate the sides, read the per-unit columns). VRAM 10.5-11.0 of
15.1 GB, GTT 12.4 of 14.6 GB (the line now, textures round 2):

| Run | Build | p50 | p90 | p99 | renderer busy / frame | write_view µs x per present | recording µs/op (ops/present) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| n1 / n3 | main 154bdd75 (incl. 24c2e07f) | 33.7 / 33.4 | 138.0 / 145.1 | 726 / 553 | 41.5 / 43.8 | 0.436 x 65.9k / 0.439 x 62.2k | 2.70 (8.1k) / 2.90 (7.7k) |
| n2 / n4 | + copies by chunk generation | 33.4 / 33.3 | 148.9 / 35.9 | 454 / 153 | 44.7 / 12.4 | 0.464 x 57.0k / 0.603 x 43.3k | 1.45 (6.9k) / 1.69 (5.4k) |

Recording per op -1.2 µs on both pairs, more than the 3.2 % sync_memory had in f1: `copies` takes umem's state
lock, which title threads hold while they map, so part of it was lock waits (a guess from the size; not profiled).
n4 is a lighter stretch (5.4k ops, 43k write_views, renderer 12 ms a frame): its frame times are not the build.
Only 3-5 profile lines fall in the window: *inconclusive* for frame times, *solid* for the direction per op.

\* a1 ran before the cutscene-skip hold (cutscene scene), a2-a4 after (cell).

### Streaming vs steady phase (`perf/tools/phases.py <run>... [--cut MS]`)

The maintainer saw the runs end while asset streaming still pulls the fps down; with the skip hold the window starts in
the cell during the first streaming burst. `phases.py` classes each 60-present profile line by its texture work
(`be: create_object` + `img: upload` ms) and gives per-unit costs per phase. With `--cut 50` (under 50 ms of texture
work per 60 presents = settled):

| Run | Build | streaming: write_view µs / rec µs/op (presents) | settled: write_view µs / rec µs/op (presents) |
| --- | --- | --- | --- |
| a3 | main 920daca7 | 0.692 / 2.50 (195) | 0.646 / 4.21 (143) |
| a2 / a4 | + committed_from | 0.550 / 3.21 (95), 0.468 / 3.66 (212) | 0.365 / 3.58 (255), 0.428 / 4.08 (163) |
| n1 / n3 | main 154bdd75 | 0.537 / 3.32 (105), 0.500 / 3.14 (183) | 0.333 / 2.06 (116), 0.315 / 2.36 (55) |
| n2 / n4 | + copies by chunk generation | 0.578 / 1.60 (116), 0.603 / 1.69 (151) | 0.349 / 1.28 (112), never settled |

- committed_from holds in the settled phase (0.646 -> 0.365/0.428 µs). The copies change holds in both phases
  (recording 3.1-3.3 -> 1.6-1.7 streaming, 2.1-2.4 -> 1.3 settled), but only one of its runs settled.
- **Which phase each run measured:** every perf5 run (c1, d1, d2, b-*, f1, a1-a4, n1-n4) is 25 s of world, mostly
  streaming. n1/n2 settle in their last ~2 lines, n3 in its last, n4 never. a1 measured the cutscene, not the cell.
  Earlier hand-offs' runs (p*, before the skip hold) measured the cutscene.
- Next A/Bs: run long enough to get 3+ settled lines (about 40 world seconds after the hold), or have autorun.sh
  start the measuring window once texture work drops under the cut, and log the cut point.

## Parked: synchronous pipeline builds in the world (this round's first task)

- Diagnostic (not committed, `<scratch>/perf5/pipewait-diag.patch`, lib.rs is at its oversize count): one
  `vkback pipewait:` line in log.txt per draw that waited > 2 ms for its pipeline, with what was missing (shaders
  untranslated / queued / container unwritten, on a worker, nothing), whether the warm list knew it, rect or not,
  and how long ago the title created it.
- **The ~500 ms stalls of p21/p23 are "wait: shaders translating", not vkCreate:** first-seen shaders translated at
  the first draw. Every perf run copies `pre3` (2,500 shaders) while the warm list (`~/.cache/victory/vkback/warm-*`)
  is global and grows, so each run re-translates 35-80 shaders (p29: 29 at boot, 46 while loading, 8 in the world;
  spv mtimes). A maintainer's cache keeps them; the measurement setup does not. Draws past the 500 ms budget are dropped
  (p21/p23: 8), as on the D3D12 path (pipeline/make.rs `BUDGET`), a reference gap (the console never drops).
- In d1/d2 (main) the only in-world waits were warm-listed pipelines with nothing missing, 16-52 ms (layout +
  vkCreate, likely VkPipelineCache misses: the cache is saved every 30 s only, runs end by kill, so pipelines made in
  a run's last 30 s are never saved). Why warm_step had not started them is not known yet.
- p18's 4.1 s "translate lookup (cache read)" was a cold run; the call is `translated_interface` (create_dir_all,
  two stats, the meta read): file I/O on the renderer thread under heavy cache writes. Not reproduced; a guess.
- The title creates ~50k pipelines (~19k shader containers) at boot. Next steps proposed: (a) translate every
  created pipeline's shaders at creation on a low-priority lane (niced threads, promoted when a draw or the warm-up
  wants one), keeping the translated interface in memory so the renderer does no file I/O (`cached`,
  `translated_interface`, `rect_gs_path().exists()`); one-time cost per translator build ~19k translations
  (~0.25 s each) and ~5 GB of cache; (b) for measurement runs, refresh the base cache (pre3 -> a cache holding all
  world shaders) so A/Bs aren't paying first-seen translations; (c) save the VkPipelineCache sooner than every 30 s.

## Open / next steps

1. Recording per op still ~1.2-1.8 µs above c1 after (2); profile the per-op path on current main against p23
   (draw_call_inner shares are similar; look at execute_indirect, the umem lookups per op and `twin_read`).
2. Texture churn (1): texture agent.
3. The pipeline items above.

# Hand-off 4: write_view located once, lock-free span_of, list buffers recycled (2026-11-27, greenfield/perf-2)

Written by the perf-2 agent (round 4). Branch `greenfield/perf-2` (worktree `<checkout>`),
on greenfield/main 6e1b3b97 (translator v4) plus 08fd9ba6, 9b9104d9, d87bb4aa (signed, not pushed; merged into
main a6c845c9 by the maintainer). Runs `<scratch>/perf/p15`-`p29`. Next agent: start on the new main; the
pipeline-build stalls (below) are the next lever.

## How to run now (changes against hand-off 3)

- Translator v4: `TD=<scratch>/perf/tr4/translate-dir` (copy of port's build a5575688, rect-gs beside it); warm
  cache `<scratch>/perf/pre3` **with its `vk/` level** (run-gf.sh copies `$P/vk`; without it the run is cold
  and silently so: p17-p19 built pipelines into the world, p19 p50 567 ms).
- `tools/units.py <run>...`: per-unit costs from the profile lines of world stretches (slot_reads µs per
  write_view, recording µs per op). Steadier than frame times across world-load differences.
- `tools/allocs.py <perf script>`: allocator/memmove leaves by first real caller.
- Waiters: wait on the run's `EXIT [0-9]` line, not on fps.txt (p22 ended before the world and never wrote one).

## The cause (measured, perf p16, fp stacks, 5,993 samples, main 00c1f204)

Main's whole-buffer views (db1ab3cb) raised slot_reads from 0.37 (p12/p14) to 0.55-0.60 µs per write_view.
`TitleMemory::locate_span` was 13.4 % of the renderer thread, of which `umem span_of -> memory_of` 8.5 %
(state mutex, BTreeMap walk `find_key_index` 2.5 %, SipHash chunk map, walk over the following mappings), called
up to three times per buffer view (write_buffer, write_twin, write_texel). write_view 28.5 %, write_buffer_view 17.9 %.

## Changes

1. **08fd9ba6, write_view:** `write_buffer` returns the location and the storage-buffer descriptor; twin and
   texel take them. A UAV's four storage-buffer descriptors are one `vkGetDescriptorEXT` (vkd3d-proton makes one
   per emitted type: resource.c `d3d12_desc_create_uav`, ~7894-7980). Null descriptors made once (`null_blobs`).
2. **9b9104d9, umem (shared):** each mapping keeps its `run` (its bytes plus the run of the mapping that follows at
   the next CPU address and chunk offset), copied into its lookup record (`RecordData::run`). `insert_mapping`
   takes it from the successor; `set_runs_before` walks back while runs change; `carve` calls it at `s`.
   `Lookup::set_run` is one atomic store outside the seqlock (a live record must never read odd = unmapped).
   `span_of` is lock-free in plain mode; new `Memory::locate_span` is one trie lookup for both. Stats
   `maps_entered`/`run_updates` in vkback's "umem so far" line. Test `span_of_follows_view_changes` checks both
   against `memory_of`. Upkeep (p21): 383k mappings, 2.64 M run rewrites per run (1.7 M at boot), on title
   threads under the state lock; quadratic in views per chunk for a pool filled in rising order.
3. **d87bb4aa, allocations:** at ListReset the closed recording is recycled (Vec capacity kept, slot buffers into
   `slot_pool`, cap 65,536). Small: allocator leaves 12.6 -> 11.9 %.

## Measurements (window +3..+20 s, warm v4 cache unless noted)

| Run | Build | p50 | p90 | p99 | renderer busy / frame | µs per write_view |
| --- | --- | --- | --- | --- | --- | --- |
| p15 | 00c1f204, v3 cache | 55.2 | 79.5 | 143.4 | 55.7 of 58.6 | 0.551 |
| p26 | 6e1b3b97 | 61.2 | 86.8 | 151.7 | 57.1 of 62.6 | 0.545 |
| p28 | 6e1b3b97 (2) | 50.8 | 96.5 | 182.0 | 60.3 of 61.5 | 0.587 |
| p20 / p27 | + write_view | 48.6 / 54.8 | 77.3 / 76.7 | 141.8 / 150.8 | 53.1 of 55.9 / 55.9 of 57.7 | 0.447 / 0.478 |
| p21 | + span_of | 45.2 | 74.4 | 349 | 52.3 of 57.0 | 0.350 |
| p24 / p29 | + list recycling | 46.3 / 56.9 | 71.5 / 79.2 | 126.1 / 133.8 | 48.7 of 51.9 / 54.0 of 59.8 | 0.354 / 0.378 |

p17-p19 were cold (per-unit only: 0.535/0.553 baseline, 0.448 write_view). p22 and p25 ended before the world.
perf p23 (all three) against p16: write_view 28.5 -> 19.9 %, write_buffer_view 17.9 -> 9.1 %, locate_span
13.4 -> 3.0 %. **Solid:** slot_reads per write_view 0.55-0.59 -> 0.35-0.38 µs (about 8 ms a frame at ~42,000
write_views); renderer busy per frame 57.1 / 60.3 (baseline) -> 48.7 / 54.0 ms (all three). **Frame times are
inside the world-load spread** (baseline p50 61.2 / 50.8, all three 46.3 / 56.9): two runs a side do not
separate them; use the per-unit costs and renderer busy.

## Open / next steps

1. **Pipeline builds on the renderer thread in the world, warm cache:** "build: pipeline (translate lookup +
   vkCreate)" ~500 ms for 3 pipelines (p21, p23 slowbatch lines), the p99 driver now; p18 had a 4.1 s "translate
   lookup (cache read)".
2. Arc clone of `Vec<shader::Translated>` in dispatch_call_inner/draw_call_inner: 1.2 % (atomic increment cache
   miss per op).
3. Allocations left (p23): Rec.targets and Args::Heap freed on recycle (~1 %), the slot copy in `call()` and
   memmove under `event` (1.4 %), `cut_parts` clones every Rec.
4. Not done: a last-hit hint for the locate trie; locate_span is 3.0 % in all now, so at most 1-2 %.
5. `dsz` uses `storage_buffer_descriptor_size` (lib.rs ~584), vkd3d-proton the robust size; same on RADV.

# Renderer frame time and spikes (perf hand-offs, greenfield/main-cpu and greenfield/perf-2)

## Current state (2026-11-27)

- Latest: hand-off 7 at the top (perf-7 agent). The renderer is ~91 % on CPU in the settled cell; of its slot time,
  21.6 ms a present are the ~88k slots an Execute brings (heap sync, by index), ~245 ns each, and 89 % of their words
  repeat words written before: a words-keyed memo is the next lever. Profiles need a frame-pointer build of the .so.
- Latest: hand-off 6 at the top (gpu-perf agent). 507d892c moved direct mode's ExecuteIndirect clamps into one
  prologue per epoch: GPU time per present in the settled cell 62 -> 34-36 ms (two runs a side). The frame is now
  renderer-CPU-bound (~61 ms of renderer work a present); the slow title compute (few groups, ms each) is the next
  GPU item. Hand-off 5 below it (perf-5 agent).
- Earlier: hand-off 5 (perf-5 agent). Main had regressed after perf round 4: whole-heap / heap-sync
  slots make an image per texture any slot names (texture agent's), sparse-window mode raised recording per op,
  and umem `committed_from` raised write_view cost. 24c2e07f (committed_from lock-free, in main) and eb6e4183
  (copies listed by chunk generation, on greenfield/perf-5) take the last two back most of the way.
- Measure against a control taken in the same session (`perf5/run-gf.sh` with `EXE=`/`SO=`), with the same
  SKIP_HOLD on both sides; the cutscene-skip hold (autorun.sh since 09:18) moved the world window to the cell.
- Per-unit costs (`perf/tools/units.py`: µs per write_view, µs per op) separate builds; frame times mostly don't.
- Texture churn (creation, uploads, refusals, refreshes, let-go) belongs to the texture work, not to recording.
- The parked pipeline-build findings are in hand-off 5.
- Hand-offs 3 and 4 below; 1 and 2 under "History".

## Hand-off 3: slot-read regression found and fixed, profile timers, recording (2026-11-27, greenfield/perf-2)

Written by the perf-2 agent. Branch `greenfield/perf-2` (worktree `<checkout>`),
head 051aa0b7 (greenfield/main f8076bd4 merged, built both sides, 29 vkback tests pass, **not yet run
in the game**: f8076bd4's whole-buffer views change the descriptor writes, so take a fresh
baseline first). Commits: 5bfde4ca, 160b3a4b, 47ec3199 (signed, not pushed). Runs in
`<scratch>/perf/` (p3-p14); run scripts grep `EXIT [0-9]` now.

### Caveat on earlier runs

**p1-p3 (and int/i1, i3) ran with a wrongly prewarmed shader cache** (the prewarm loop-limit
bug: shaders-dxil-spirv.md, "Prewarmed caches had the wrong loop limit"). That changes GPU cost
mostly; their renderer CPU numbers stand. GPU busy went from 38 % (p1) to 66-77 % (p4-p6) with
the fixed cache. Re-prewarmed caches: `perf/pre/vk` (translator 227bd238..., p4-p7, p5b) and
`perf/pre2/vk` (translator v3 e9e25c64..., p8 on).

### How to run / profile now

- `perf/run-gf.sh` now sets `VKB_LAT=<run>/lat.txt` itself (p3 had none) and calls
  `perf/perf.sh`, which takes `PERF_CG` (default `dwarf,8192`) and `PERF_HZ`.
- **dwarf unwinding of vkback-live gives 1-2 frames only** (p3): useless for inclusive costs.
  Build the .so with frame pointers into its own target dir and record with `PERF_CG=fp`:
  `CARGO_TARGET_DIR=<scratch>/perf/target-fp RUSTFLAGS="-C force-frame-pointers=yes"
  CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release -p vkback-unix` (p7: full
  stacks, Arch's libc and RADV have frame pointers).
- RADV and libc symbols: their debuginfo from the distribution's debuginfod server by build id, linked into
  `~/.debug/.build-id/<xx>/<rest>/debug` (files in `<scratch>/perf/dbg/`).
- `perf/tools/children.py <perf script -F ip,sym output> <frame substring>`: share of all
  samples by the callee just below a frame (perf report's callee graph was unreadable here).
- A new translator: `fp` for the folder name (probe is
  `<upstream checkout>/.claude/worktrees/gf-vulkan/greenfield/vkback/tools/dxil-probe`, the
  live default), then the fixed `int/prewarm.py`, run under `flock build.lock` so it can't overlap a
  measurement run; pass `TD=<translate-dir>` to run-gf.sh (rect-gs must sit beside it).

### Change 1: buffer_slots bitset (5bfde4ca) *solid*

- **Cause (measured, p3 perf, 3,333 µs samples of vkback-live):** 13.2 % in
  `HashSet<u32>::remove_entry`, 2.8 % SipHash `hash_one<&u32>`, 1.2 % its insert. The only
  `HashSet<u32>` in vkback was `buffer_slots` (3355d3dc), removed from in every `write_view`
  (~53,000 a frame) over up to 2^21 indices: a cache miss per lookup. 3355d3dc's t255 *writes*
  (queue_write into the pending list) do not show up. The hand-off-2 guess named the right commit,
  the wrong part of it.
- Fix: `slotcache::SlotBits`, one bit per slot (256 KiB).
- Same cache, same build otherwise (translator 227bd238, build lock held, no shots):

| Run | Build | p50 | p90 | p99 | slot_reads per write_view |
| --- | --- | --- | --- | --- | --- |
| p4 | c51a0cb4 | 59.8 | 85.0 | 114.5 | 0.56 µs |
| p6 | c51a0cb4 (again) | 61.4 | 81.9 | 125.0 | 0.56 µs |
| p5 | + bitset | 42.8 (12 world s, title crash) | 55.2 | 109.3 | 0.40 µs |
| p5b | + bitset | 52.8 | 71.5 | 114.0 | 0.40 µs |

  Renderer busy in normal frames: 58.5 (p4, p6) -> 51.4 ms (p5b) of 51.7.
- Rule 21 (same class): the cause was code bypassing lib.rs's Fx `HashSet` alias with
  `std::collections::HashSet`. Other std-hash maps on per-op paths: `exact::Homes` (`slots.get` on
  every cached slot read via `slot_read_at`: 3.2 % in p7, `detach` 1.0 %), `skip_pipes`,
  `rect_refused`, texwatch.rs: moved to the Fx alias with change 2. Left on std (not per-op):
  present.rs `x_errors`, the one-off local maps at lib.rs ~3612, vk-replay.

### Change 2: profile timers on the TSC, Fx maps (160b3a4b) *partly solid: CPU share measured, frame-time gain not separable*

- **Measured (p7, fp stacks, bitset build):** `clock_gettime` 6.3 % of vkback-live. ~35,000 timed
  sections a frame (2.1 M per 60 presents); "live: call other" alone timed 1.13 M calls holding
  29 ms of work. Callers: `pf` in dispatch_call/draw_call 2.8 %, the per-call timer in event_inner
  2.3 %.
- Fix: `tick::Tick` (one `rdtsc`, calibrated once against `Instant` over 5 ms at backend creation)
  with the same `elapsed()`; `pf` takes any `tick::Stamp`. Every `let t = Instant::now()` in
  lib.rs/live.rs is a Tick now; stored timestamps (room_at, unnamed, frame_started ...) stay Instant.
  Assumes an invariant, synchronised TSC (comment in tick.rs).
- World A/B on main e72d11b4 + 5bfde4ca, translator v3 cache (`pre2`), build lock held. **Compare
  runs over the same window** (`perf/tools/window.py <run> 3 20`: world entry +3..+20 s): the
  last-N-seconds window of spikes.py covers different stretches when the title crashes early.

| Run | Build | p50 | p90 | p99 | renderer busy / frame | write_views per 60 presents |
| --- | --- | --- | --- | --- | --- | --- |
| p4 / p6 | c51a0cb4 (window +3..+20) | 54.0 / 59.4 | 90.8 / 91.4 | 160.8 / 161.2 | 61.1 / 58.6 of 62.6 / 63.8 | 3.06 / 3.33 M |
| p5 / p5b | + bitset | 44.5 / 46.8 | 73.9 / 76.9 | 144.0 / 165.7 | 51.0 / 53.0 of 53.5 / 55.8 | 2.39 / 3.38 M |
| p8 | e72d11b4 + bitset | title crash at world entry | | | | |
| p10 | e72d11b4 + bitset | 47.4 | 74.6 | 165.2 | 52.7 of 56.1 | 2.87 M |
| p9 / p11 | + Tick, Fx maps | 44.8 / 33.9 | 69.7 / 43.1 | 133.8 / 56.6 | 49.2 / 32.3 of 52.1 / 36.4 | 3.36 / 2.42 M |

- **The world's load differs from run to run** (1,700-4,500 draws a frame in the host lines,
  2.4-3.4 M write_views per 60 presents): p11 is a lighter stretch, not the build. Changes of a
  few ms need 2-3 runs a side or per-unit costs (slot_reads per write_view, recording per draw).
  The ~3 ms a frame change 2 should save is inside that spread; no regression.

- **Checked by perf (p12, HEAD 160b3a4b, fp stacks, 5,801 samples):** clock_gettime 6.3 -> 0.0 %,
  Homes::read 3.2 -> 0.7 %. *But the TSC read is not free:* `tick.rs:39` 2.7 % + `rdtsc` 1.45 %
  (the read's latency lands on the next line): timers 6.3 -> 4.2 %. The lever is fewer timed
  sections, not a cheaper clock.

### Change 3: "live: call other" counted, not timed (47ec3199) *small*

- 1.13 M of the 2.1 M timed sections per 60 presents, holding 10-29 ms of work per 60 presents
  (<0.5 ms a frame); now `pf_count` ("live: call other (queue, device; count only)"), its time
  stays inside "live: all events". Execute/Signal/Wait/FenceSignal/Present stay timed.
- p14 (fp stacks) against p12: samples on the TSC timer lines 4.16 -> 3.73 % (sampling error
  ~0.25 points); frames p50 47.2 / p99 127.4 against 46.3 / 125.4 (same window). Most of what perf
  puts on `tick.rs:39` is likely skid from the preceding work; don't chase timers further
  without a counter-based measurement (e.g. `perf stat` of a microbenchmark).

### Ruled out (measured)

- **Skipping write_views that bring a slot the view it already held:** probe p13 (local patch
  `perf/probe-same-view.patch`, last resolved View per slot address, compared on every write):
  0 same of 1.8-4.0 M writes per 60 presents. Every slot write that misses the words cache
  carries a new view (new addresses, per-frame rings), so content-level dedupe gains nothing.

### Where the renderer thread goes now (p7, bitset build, 5,026 samples at 500 Hz)

- slot_reads 37.9 %: write_view 20.2 % (write_buffer_view 9.0, of it write_buffer 4.9 and
  TitleMemory::locate 0.7-1.2; radv_GetDescriptorEXT 1.5; Homes::detach 1.0), Paged::holds 3.3,
  Homes::read 3.2 (fixed in change 2), slot_read_at 2.9, ViewTable::resolve 2.2.
  ~53,000-56,000 write_views a frame are real misses of the slot cache (the title rewrites its
  per-draw descriptors each frame), ~8 per draw/dispatch, ~0.4 µs each.
- Recording (execute_indirect 15.5 % incl. draw_call 7.4 / dispatch_call 3.4; plus direct
  draw_call 3.3 / dispatch_call 4.0): radv_cmd_buffer_begin_rendering 1.6, radv_CmdBindPipeline
  1.1+0.3, push_block 2.5 (FxMap lookups per root), sync_memory 2.4 (umem `copies` 1.9),
  radv_CmdDrawMeshTasksIndirectEXT 2.0, attach_view 0.8, timers 2.8 (change 2).
- malloc/free/realloc/memmove leaves 13.9 % (p7), spread: event_inner 1.8 (per-event Vecs, e.g.
  the `u32s_n` collect), batch 1.05, write_view 0.8, write_buffer 0.6, execute_indirect 0.6,
  call_inner 0.5, slot_reads 0.5, write_buffer_view 0.5, run_list 0.4, draw_call 0.3.

### Open / next steps

1. write_view at ~0.4 µs x ~55,000 a frame (~22 ms, 21.4 % in p12): the biggest single cost left,
   and every write is new content (probe p13). In p12: write_buffer_view 10.1 (write_buffer 5.8),
   `TitleMemory::locate` 3.7 % self overall (umem's 4-level lock-free trie, dependent loads; 2.4 %
   from write_buffer), radv_GetDescriptorEXT 2.0 %. A buffer view write calls locate up to 3 times
   (write_buffer, write_twin, write_texel: at most 0.6 % to gain) and GetDescriptorEXT up to 5
   times where a UAV's four storage-buffer blobs (bindings 4/5, slot and raw twin) are the same
   bytes; the null blob of a twin is a constant. A last-hit cache in umem's lookup (seqlock
   checked) would attack the 3.7 %; umem is shared, ask its owner.
2. Recording: begin_rendering per pass (1.6 %), umem `copies` per op (1.9 %), push_block lookups.
3. The allocations (13.9 %, no single site above 2 %): reuse buffers in event_inner/batch first.
4. Title crash at +0x4e9b54a (read 0xd0000000c / 0x10438d134) ended p5, p8 early, and one at
   +0x4e9b578 (read 0x0) ended p10/p11 (another agent owns it).
5. Before the next baseline on f8076bd4: the translator is still v3 (cache `perf/pre2`, pass
   `TD=<scratch>/perf/target-tr/release/translate-dir`); rerun 2-3 runs per side and compare with
   `tools/window.py`.

## History

### Hand-off 2: integration check and perf-2 baseline (2026-11-27 night, before the 01:52 reboot)

Branch `greenfield/perf-2` (worktree `<checkout>`) from greenfield/main
dce7f359, plus `greenfield/vkback/tools/slowsplit.py` (`slowsplit.py <run> 45` groups the last
45 s of slowbatch lines by cause). Runs: `<scratch>/int/` (integration) and `<scratch>/perf/`.

- `<scratch>/perf/run-gf.sh <run-dir> [prev-run-dir]` (from cpu/run-gf.sh) holds the **build
  lock** inside the GPU lock (`flock build-lock/build.lock`, label in build.holder, `notes.txt`
  says so; maintainer decision 2026-11-27).
- **A new translate-dir means a cold shader cache and a cold warm list** (both keyed by the
  translator build). Prewarm instead of paying it in the run:
  `<scratch>/int/fp/target/release/fp <translate-dir> <dxil-probe> 073deef06a8888cba7a7684c09f2c2a4`
  prints the cache folder (`loop-4096-<fp>`) and the warm-list name;
  `python3 <scratch>/int/prewarm.py <old vk> <new vk> <translate-dir> <dxil-probe> <new folder> <old folder>`
  translates the old cache's shaders (2,589 from cpu/g37, all ok); then copy the old
  `~/.cache/victory/vkback/warm-<old>.txt` to the new name (keys are container hashes + state,
  not translator-dependent). perf-2's translator was 227bd23825d44bcb, cache in perf/p1/vk.
- **Window shots stall the renderer 1.5-2.7 s each** (i3: three `present: window show` batches
  of 2,720/1,519/1,511 ms, spaced like the three shot requests). The rule is in
  running-the-game.md.

| Run | Build | Notes | fps | p50 | p90 | p99 | max |
| --- | --- | --- | --- | --- | --- | --- | --- |
| g33/g34 | main-cpu (predecessor) | quiet | 18.1/16.1 | 51.6/52.3 | 70.5/74.7 | 135/178 | 556 |
| int/i1 | port-fx-1127, new translator | DEDUPE=check | device lost at present 1087, before the world (gfx ring timeout) | | | | |
| int/i2 | port-fx-1127, old translator | DEDUPE=check, bloated pipeline cache, builds running | 8.6 | 83.5 | 164 | 1,755 | 2,619 |
| int/i3 | port-fx-1127, new translator | shots, bloated cache, rustc in 65 % of samples | 8.0 | 81.8 | 132 | 1,597 | 2,799 |
| perf/p1 | main dce7f359 | build lock held, fresh pipeline cache (first run) | 16.9 | 63.0 | 86.1 | 126 | 164 |
| perf/p2 | main dce7f359 | build lock held; title crash at victory-image+0x4e9b54a (read 0xd0000000c) 6 s into the world | - | - | - | - | - |

- Dedupe check (hand-off 1's g38): i2 80,717,742 left-out reads, 0 would have changed the slot,
  0 would have touched a depth twin. *Solid*.
- Translator ports (6b1efa2c LDS flags, c074601b narrowed raw loads): 1 hang in 2 runs, old
  translator 0 in 1. The maintainer kept them out of main; not bisected. (Their effect on the
  world shader set: shaders-dxil-spirv.md.)
- **p1 is renderer-bound:** busy 61.7 of 62.4 ms in normal frames, GPU busy 38 % (gpubusy.txt).
  Per frame: run_list 48.4 ms, of which slot_reads 26.4 ms (5,329 reads) and recording 15.2 ms
  (7,111 draws/dispatches); present 4.3, Signal 2.5, directory rewrite 1.8.
- Slot reads cost more per read than in g33/g34: 4.95 µs (p1) vs 2.96 / 3.14 µs, with the same
  count (~5,300-5,600 a frame), about +10 ms a frame; p2's 6 world seconds agree (4.80 µs).
  Recording per draw unchanged (2.13 vs 1.94 / 2.93 µs). Not build contention (build lock held).
  The guess then was 3355d3dc's t255 writes in `write_view`. *Superseded 2026-11-27:* the cause
  was 3355d3dc's `buffer_slots` HashSet, not its t255 writes (hand-off 3, change 1; fixed in
  5bfde4ca).
- No texture-creation bursts in p1's world window: the 28 slow batches of the last 45 s (972 ms)
  are slot_reads (23, max 42 ms) and recording (5, max 47 ms); `be: create_object` shows up only
  twice as a detail (max 43 ms).
- Its next steps were taken up by hand-off 3 (baseline p4/p6, the regression, recording); the
  RGP viewer how-to is in running-the-game.md ("RGP headless"; it peaks at 4.5 GB RSS, so not
  during game runs).

### Hand-off 1: vkback live frame time and spikes (2026-11-27, greenfield/main-cpu)

Live-CPU agent, branch `greenfield/main-cpu` (worktree `<checkout>`), head
2cda1c1e. Background and the full history of that line: vkback-live-cpu.md.

- `<scratch>/cpu/run-gf.sh <run-dir> <prev-run-dir>`: one world run through the GPU lock (copies
  victory.exe and the .so from the worktree, moves the shader cache `vk/` from the previous run).
  Env: `WORLD_SECS`, `VKB_LAT=<run-dir>/lat.txt` (latency trace), `PERF="after secs"` (perf of
  vkback-live). Inside: `presents.sh`, `gpubusy.sh`, `memsample.sh` (GTT, VRAM, title RSS,
  MemAvailable every second), `threads.sh` (per-thread CPU), memguard.
- Read a run: `spikes.py <run> 35` (frame p50/p90/p99/max, slow frames split), `waits.py <run>`
  (pipeline waits and warm-up counts in the first world minute), `stats.sh`, `fps.sh`, and the
  `slowbatch` lines of lat.txt (every renderer batch over 30 ms with its profile labels):
  `awk '$2=="slowbatch"' <run>/lat.txt`. Copies of spikes.py, waits.py, latchart.py are in
  `greenfield/vkback/tools/`.
- Lib tests of victory-gpu: `<scratch>/cpu/vgtest.sh` (Windows build, run under Proton's wine
  in a private prefix copy). Baseline: 360 passed, 3 failed (`watch::*`, from the port
  e4d0e5f9, not this branch), 34 ignored. Native `cargo test -p victory-gpu` does not build on
  Linux (windows-only modules used in descriptor.rs `sync_heaps`).

Measured state (one run each unless noted, world, 35-45 s):

| Runs | State | fps | p50 | p90 | p99 |
| --- | --- | --- | --- | --- | --- |
| g16 | before the standalone binding | 15.0 | 57.6 | 91.7 | 194 |
| g22 | standalone binding (9780f6c3) | 13.5 | 51.8 | 69.2 | 615 |
| g23/g24 | + profile labels | 14.2 / 11.2 | 50.2 / 45.5 | 65.5 / 73.6 | 275 / 3,706 |
| g29/g30 | + trace and log written off the renderer, window skips instead of waiting | 20.0 / 20.0 | 50.5 / 49.2 | 69.8 / 62.8 | 146 / 121 |
| g31/g32 | + merge of greenfield/main (1dc37cd7: new shader cache key) | 17.0 / - | 50.0 / 51.6 | 73.3 / 71.5 | 147 / 383 |
| g33/g34 | + containers off the renderer, warm-up 4 ms a present | 18.1 / 16.1 | 51.6 / 52.3 | 70.5 / 74.7 | 135 / 178 |
| g35/g36 | c6e3fb11: host pipeline wait budget back (reverted in 71257ebb) | 8.9 / 10.6 | 90.4 / 55.5 | 137.5 / 93.8 | 446 / 378 |

- GPU busy 45-63 %, renderer (vkback-live) 60-75 %, busiest title thread ~70 %: no single
  thread saturated. VRAM and MemAvailable since 9780f6c3: vkback-live-cpu.md.
- Ruled out: the standalone binding (9780f6c3) as the p99 cause (it was file writes and the
  window's blit wait; vkback-live-cpu.md, "The p99 spikes after the standalone binding");
  ea899bff (zero host-pipeline wait in standalone) as obsolete: putting the budget back
  (c6e3fb11) halved fps (g33/g34 vs g35/g36), reverted in 71257ebb, reason at
  `standalone_no_wait` in pipeline/make.rs; the umem pool as oversized (vkback-live-cpu.md).
- Open then: remaining slow frames (g33/g34: p99 135-178 ms, max up to 556 ms) from texture
  creation bursts with CPU detile at loading and the world switch (`be: create_object` /
  `tex: detile runs`, 150-800 ms), single first-use pipelines that keep the 500 ms budget in
  several frames in a row (`build: pipeline` = 500 ms/1), creation bursts (`live: ev create`
  ~150 ms, cheaper after c64f78d2, not re-measured after the merge). The pipeline part is
  docs/TASKS.md's "Synchronous pipeline builds" item now.
- Review findings on 9780f6c3:
  - #6 (heap_buffers / each_view reads not compared): wrong for heap_buffers: it returns None in
    standalone before any mirror (draw.rs `heap_buffers`), so the old path never sent those
    reads either. The `each_view` pass at draw.rs ~859 is `heap_buffer_pass`, reached only
    through heap_buffers. The early_textures pass is excluded from the check on purpose (upload
    reads; the slots reach vkback by the Execute resend). Correct that pool-thread reads are
    outside the thread-local capture.
  - #7: (a) the repeated-table skip was outside the dedupe check: fixed in 2cda1c1e (counted, and
    sent marked in `VICTORY_VKBACK_DEDUPE=check`); checked in hand-off 2 (i2, 0 changed).
    (b) cur_reads/epoch_reads conflict detection: off in live (direct descriptors), so not
    affected. (c) tables past `host.count()` made fresh: a host-heap limit (NVIDIA, 1,000,000
    views), not console semantics (rule 9); not seen in the 700,000-draw check; not mirrored.
- The title crash still happened with 20cd3bda (g22, g25). Anonymous memory spikes at the world
  switch (+1.5-2 GB, a few seconds): parked (plan).
- *Superseded:* its RGP notes (capture set up; viewer blank under Xvfb with
  `amdgpu_query_info(ACCEL_WORKING) failed (-13)`) and next steps (dedupe
  check, re-measure, RGP readable and written up) were done: RGP capture and viewer in
  running-the-game.md, "RGP (Radeon GPU Profiler) headless"; dedupe check and baseline in
  hand-off 2.
