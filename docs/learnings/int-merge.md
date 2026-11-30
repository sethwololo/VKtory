# int-merge: stream-5 into the day's branches, verify runs R1/R2, the dark interior (int-merge agent, 2026-11-28)

Branch `greenfield/int-merge` (worktree `<checkout>`). Runs and binaries under
`<scratch>/int-merge/` (bin, r1, r2, r2b).

## Current state

- **Merge 9d5f4a85**: greenfield/stream-5 e8267548 (VKB_DETILE_ROWS) into int-merge 7cd81078 (cold-cache 0af1f43a +
  exposure-fix 38f7df87 + texback through the tape). Tests: frame 11, vkback 79 + 5 policy, all pass; the GPU probe
  `gpu_detile_matches_the_cpu_detile` (now both passes) passes on the RX 9070 XT.
- **How the two fill switches meet** (fill.rs `gpu_fill_prepare`): the row table first, for textures in one umem piece.
  `row_words()` takes a shape only when every run is on 4 bytes and fits 32 bits; anything else falls through to the
  flat runs, whose runs off 4 bytes go to the byte-run buffer copies (VKB_FILL_BYTE_RUNS). XOR modes have no row form
  (`Layout::row_runs` returns Unsupported: the equation's runs differ per row). The fallback is counted: "texture row
  runs not usable (flat runs)". In the game (R1): 2 such shapes, `GPU fills with byte runs 2 (8 runs)` as before the
  merge. The GPU probe checks that the row table is taken exactly where a shape has no byte runs.
- **tiling.rs**: stream-5's `plan`/`plan_rows` split carries cold-cache's checks (depth slices that would overwrite
  each other; `DETILE` = only the bytes from the mip on) and leaves the XOR walk in `walk`.
- **Binary**: `<scratch>/int-merge/bin` = PE, translate-dir and rect-gs reused from verify/bin-small 583cef4a (no
  source change outside greenfield/, none in greenfield/vkback/translate or greenfield/wine/umem-pe since), .so and
  vk-store built from 9d5f4a85.

## R1: boat, 120 world s (r1; warm ~/.cache, store warm step, VKB_GTT_BUDGET_GB=14.3, default switches)

| item | result | evidence |
|---|---|---|
| flicker | pass | 8 consecutive shots (shot-3..10, +42 s): all hold the scene, mean 13.9-21.2 of 255, std 32-41 (r1/pair.jpg) |
| skin, faces | pass | r1/s1, s11, s12, pair.jpg: normal skin, faces drawn |
| boat | pass | r1/late.jpg: boat on the water at 95 s (title card) and 118 s (gameplay, wake behind it) |
| overlay | pass | the line in 12 presents of the whole run, all in the last 25 world s where 60 pipelines the store did not have were built (pipeline waits 22, 1.6 s in all, longest 0.4 s); no shot shows it; 0 draws dropped |
| streaming | pass (comparable) | first 12 world lines: mean 23.9 fps, min 17.6 (w1: 24.1, min 21.9); later scenes w1 never reached: 14.2-30.2. The lines are 60 presents each with a median frame time, not 5 s: wall-clock 16.2 fps over 111 s including 15 shot dumps (~0.65 s each). The machine was swapping (10 GB swap in use, 6k-94k pages swapped in per line) |
| detile-run CPU | measured | `tex: detile runs` 409 ms over the run (w1, 37 lines, before the merge: 2,217 ms) |
| texback through the tape | exercised | "texback: texture written back" 8 first uses, default VKB_REC_THREADS |
| device | pass | no DEVICE LOST, EXIT 143 (autorun's end) |

Fill refusals against the pre-merge run of the same recipe (expfix/f2), at line 34: "partly outside umem" 98,619 vs
81,610 (w1: 39,014 at 34), "texture without contents (title memory...)" 87 vs 87. No change from the merge.

## R2: prison, 60 world s (r2; default VKB_REC_THREADS, 27,129 command buffers taped)

- Picture: the cell, window and yard in every shot, 8 consecutive shots mean 36.4-37.3 (r2/pair.jpg, single.jpg). Not black.
- EXIT 143 (autorun's end at 62 s), no EXIT 1, no device loss.
- Settled: last five lines 16.2-18.0 fps (r2b: 15.8-17.1); wall-clock 12.9 fps with 11 shot dumps (r2b 14.3). Pre-merge
  exposure-fix f1 ended at 16.7; main m1 17.9-18.6.

## The dark interior (maintainer, 2026-11-28 00:38: "super dark now"): facts, no investigation

Run r2b (prison, same binary, `bisect/tools/dumploop.sh` every second, `explist.py`):

- Exposure pair (both copies always equal): (2^-8, -8, -8, 0) from world entry to +12 s, then (0.0221, -5.5, -5.5, 0)
  from +13 s to the end (+62 s), without another step.
- Metering 1x1: (112-159, 3091-3156, 5206-5460, 0) in the first cutscene shot, (126-130, 359-381, 1495-2685) after
  it, falling through (62, 93, 462) and (10, 52, 179) to about (0.10-0.12, 3-13 in a ~7 s cycle, 190-214, 0) from
  +24 s on.
- The same values as the pre-merge exposure-fix run expfix/f1 (-8, then -5.5; metering 0.14, 2.8, 172): **not from
  the stream-5 merge**.
- **The window is exposed as on main, the interior is not lit.** At the same gameplay moment (the "Move around"
  prompt), mean grey of 255: sky in the window 197 (main 2d4f44a9, regress/f1/shot-1: 233), yard 117 (115), interior
  wall right of the window 1.8 (84). Crops at the same relative places of two shots with slightly different cameras:
  approximate, but 1.8 against 84 is not a camera difference.
- So the exposure is about right and what is missing is the interior's light. *Guess, not measured:* a lighting
  contribution (ambient, indirect, local lights) lost between main 2d4f44a9 and verify 583cef4a; verify/flick/e1
  (583cef4a) was dark as well, on top of its stuck exposure (mean 10). First split to try: one prison run with
  `VKB_VB_CACHE=0 VKB_DYN_CACHE=0 VKB_CACHE_BIND=0` (the exposure bug's class), then `VKB_MEMFLAT=0` after its own
  warm-up.
- Boat close-up (maintainer shot coord/user-shot-boat-closeup-0035.png against coord/ps5-ref-boat-closeup.png): ours has
  half the face in black, blown multicoloured lights and bright reflections on the eyes (r1/eyes.jpg, 55 and 75 s);
  the PS5 picture shows the whole face softly lit and the room behind it. Same direction: local light missing.
- The 8 "consecutive" shots are 0.65 s apart on the wall clock (each dump holds its present), so a set spans ~5 s and
  can cross camera cuts.

## Light review (code read for the merge; fixed ones on greenfield/int-merge-review 52696f8d, tests only)

Fixed (52696f8d): a refused shape took fill-ring staging before giving up (fill.rs); the run-cache key lacked the
sample count; record_detile's command buffer rule written down with a debug assertion; misplaced doc comments.

Open, by severity:

- medium, lib.rs:1788 and 1845 (`refresh_dirty`, `refresh_textures`): `gpu_fill_prepare(..).unwrap_or(false)` drops an
  error (a failed buffer allocation) without a count, and a dirty texture whose refresh is refused is not marked
  dirty again: it keeps its old contents until the title writes it again (rule 5).
- medium, lib.rs:1803-1804 and 1857-1859: `tex_keys` gets the new hash before `upload_info(..).is_ok()`; a failed
  upload is neither counted nor retried (the polled refresh then sees an unchanged hash).
- medium (performance), fill.rs "texture title memory partly outside umem (no GPU fill)": 241,857 refused attempts in
  R1's 120 world s (about 2,000 a second), each a walk over the texture's pieces; examples are textures whose larger
  levels are not committed (0x2b000 of 0xab000). Known direction: docs/TASKS.md "live.rs provide ignores hold_from".
- low, fill.rs fill ring: a failed 256 MB ring allocation is silent and tried again at every fill; a 5 s
  `wait_semaphores` timeout in the ring-full loop breaks out without a count.
- low, fill.rs pieces loop: a piece whose device address is not on 4 bytes is reported as "partly outside umem".
- low, tests/policy.rs `list_commands_go_through_the_tape`: sees `self.d.dev.cmd_` and `let x = &self.d.dev`, not a
  helper that takes `d: &Dev` (fill.rs `record_detile`, lib.rs:1652 `record_setup(|d, cb| d.dev.cmd_clear_color_image`).
  Both record into the setup job's command buffer, which is always a Vulkan one (lib.rs:1133), so nothing is wrong today.
- low, RunCaches (fill.rs): never evicted (vram.md already names it); the row table makes the entries small for
  most shapes (21 KB instead of 4.19 MB), the flat entries of fall-through shapes stay.
- Rule 27 (caches against the reference), read only pipestate.rs: `DynSet` resets per command buffer, forgets
  topology/restart at mesh draws, and since 38f7df87 forgets the vertex slots after a pipeline without dynamic
  strides (vkd3d-proton command.c:7683-7688). Every graphics pipeline carries the same `pipejob::DYNAMIC` set, so
  those states are not made undefined between pipelines. Nothing found there; the bind cache (`VKB_CACHE_BIND`)
  and the index-buffer path were not read.

## Hand-off

Done: merge, binary, R1, R2, R2b (exposure facts). Recommended main move: 9d5f4a85. Open: the dark interior (agent
queue row 9; first split above); review branch 52696f8d wants one screenshot run before it is merged.
