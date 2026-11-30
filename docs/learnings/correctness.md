# Correctness agent (greenfield/correctness): state and hand-off

## Current state (2026-11-27, 13:10, sentinel agent)

- Branch `greenfield/sentinel` (worktree `<checkout>`), off correctness f3cb46fc,
  int-next and main a62748af merged. Runs in `<scratch>/sentinel/s1..s3`, run script
  `<scratch>/sentinel/run.sh <abs dir>` (env `EVENTS="<world s>:<shot|gpuprof|convert0|convert1> ..."`,
  `BINDLOG=1` default, `VKB_CLEAR_CONVERT`); it ends by closing the game window.
- **Task 9 (clears) done**: the per-format clear value (`clear::color_value`, vkd3d command.c:15856) is on
  (b7694f1e), with clear rects (890c532b); `[clearwatch]` removed (bb674af3). `VKB_CLEAR_CONVERT=0` or a
  `<shot>.convert` file reading 0/1 switches it within a run.
- **The "conversion loses the device" result was a build confound.** c5/c5b (on, lost) were built before
  the int-next merge 06f2ab08 (no clamp prologue per epoch; ~6x the barriers; GPU 85-270 ms/frame,
  spikes of 456/812 ms before the loss), c7/c8 (off, clean) after it. On merged builds:
  - s1 (old merge b2aa3f6a + switch): on from the start, off at world+60 s. Serialised gpuprof 44.2/43.6 ms
    on against 43.7 ms off, 15 fps both ways, the same indirect argument sizes per pipeline, no loss;
  - s2, s3 (main 5e97bb91 merged, on throughout, BINDLOG): 90 world s each, 12-16 fps, ~51 ms GPU,
    clean exit, normal picture.
  The old-build losses went to `<scratch>/devlost/README.md` as umem-binds evidence (pre-prologue barrier
  storm or the bind race).
- The title expects 0xFFFFFFFF: 690e2883, d2b169b8 and 03e3e267 compare loaded values with -1. 690e2883
  sorts tiles into 32 classes and appends them to lists, counting each class's indirect dispatch
  (u53/u54, set to (0,1,1) by 6a00f3f2), bounded by the tile count. a3d1a26a's loop walks a 3D cluster
  bitmask, not the sentinel. Disassembler: `<scratch>/correct/stores` bin `dis` (offsets, used resources).
- Seen, not caused by the conversion: blocky square patches on the player's head/back and the poster in
  the prison cell (c7 off has them too; s2/s3 shots). Lead for whoever takes picture parity.
- gpuprof now ranks indirect ops by pipeline and lists their clamped arguments (`gpuprof indirect ...`).
- Done earlier: task 3 (0ad9ca67, main defadd82), task 2 (40058bd8, int-next c8448e5a), task 4 (not a bug).
- Not started: task 5 (null view culls the world), parity item 8 (heap-umem.patch).

## The clear conversion and the device losses (closed 13:10: build confound, see Current state)

Measured:
- The conversion changes exactly two clears in the world (c7 notes): R8_UINT `[0,0,0,1]` (no effect,
  only R exists) and **R32_UINT `[inf; 4]`**: 0xFFFFFFFF converted (vkd3d, D3D12 semantics) against
  0x7F800000 as float bits (vkback before 890c532b and now). ~150-550 per 5 s summary.
- The D3D12 path converts too (victory-gpu list.rs `clear_rtv` hands the floats to vkd3d), so
  0xFFFFFFFF is what the title expects; the losses are a vkback fault that value exposes.
- With it on (c5, c5b): ~30 s at 1-10 fps with 300-470 ms of GPU per frame, then a TCP read
  permission fault (GPUVM 0x800700932000 / 0x8006f306a000, title + sparse bias) and a ring timeout,
  the signature of <scratch>/devlost/README.md. Without it (c7): 13-15 fps, clean.
- c8 (`[clearwatch]`, f3cb46fc): the cleared image (0x6f8573d0 that run) is in no slot `img_slots`
  knows and is not a render target in the next 16 ops. Every clear is followed by the same 16 compute
  programs: 4e65e428 6a00f3f2 022eb453 f4ec8e2b **a3d1a26a** 34d88edf 690e2883 a1bf269d 3932709b
  a14c1da4 f9ed5334 570f1473 d2b169b8 c7d7a628 03e3e267 9d1d228b. a3d1a26a ends in four
  `image_atomic_umin` into a 2D image: clear to UINT max, then atomic min, so untouched pixels keep
  the sentinel. All 8 checked readers use descriptor tables only (no root descriptors).
- Table views are bounded: range = NumElements x element size clipped to the run (bufview.rs:19,
  `view_range`), robustBufferAccess2 on. So a 0xFFFFFFFF index through them should read 0.

Not known (next steps, cheapest first):
1. Which program consumes the umin image: one of the 16 above (image_load candidates: a3d1a26a,
   34d88edf, 690e2883, d2b169b8, 03e3e267) or a later pass. Tool: `<scratch>/correct/stores`
   (`ops <substr> files`, `used files`).
2. What it does with 0xFFFFFFFF: a loop bound, an indirect dispatch/draw count, or an address. The
   slow phase (GPU 300-470 ms) before the loss points to work that grows with the value, not one bad
   read: check indirect args the chain writes (vkback's >65,535-group dispatch spread is clamped or
   run empty, docs/TASKS.md) and loops on loaded values.
3. Compare with how the console bounds it (num_records of a built V#, image size for image_load) and
   the translation.
4. Then turn the conversion back on (drop the held-back block in clear.rs and the `[clearwatch]`
   diagnostics, rule 17) and verify with one run with `BINDLOG=1`; 2 of 2 lost before, so one clean run counts.

## Other findings of this round

- The structure builder is the only program family that stores by address (52 spilled programs, 11
  with stores, of 19,106 containers); every standard run sets VKB_NO_RTBUILD=1.
- A builder-on crash at +0x32629be (c1) did not repeat (c2 main, c4 mine): title-crash.md.
- A store dropped on a closed directory page is silent on the GPU (translator `memory`); the counter
  waits for ray tracing (maintainer, docs/TASKS.md).
- Task 5 lead: the culling programs 0452fc2d/fc5e66f8 gather (`image_gather4_l`) and never ask a
  size, so "a null view reports size 0" is not why a null view culls; zeros mean "nothing occluded"
  with reversed Z, so the t7/t8 culling likely comes from another reader. Needs a run with address-0
  null views back in and a per-slot look.
