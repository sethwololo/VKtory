# small: runtime switches, start checks, slot-rewrite counter, early depth (2026-11-27)

Branch greenfield/small (off greenfield/main 2d4f44a9), worktree <checkout>.
No game runs (the maintainer held the GPU); CPU tests only.

## Current state

- **Runtime switches** (`<VKB_LIVE_SHOT>.toggle`): umem/src/switches.rs (type, how to add one),
  vkback/src/switches.rs (vkback's list, the toggle file, the mark line). Runtime now: UMEM_BIND_MERGE,
  UMEM_BIND_COALESCE, VKB_DYN_CACHE, VKB_CACHE_BIND, VKB_PIPE_BUDGET_MS. toggles.txt marks them with a
  third word `runtime`; tests/policy.rs fails when the mark and the code disagree.
- Tools: <scratch>/coord/toggle-ab.sh (A B A B per switch, PERIOD 30 s, after "in the world" + DELAY 20 s),
  <scratch>/coord/toggle-seg.py (per-segment fps/ms, first 3 s after a switch dropped). Parser tested on
  synthetic toggles over <scratch>/int/n19 (presents.txt for marks, real log.txt and vk.log 5-s lines):
  <scratch>/small/test/.
- rect-gs, translate-dir, dxil-probe missing: the renderer refuses to start, in vk.log and on stderr.
- umem-unix builds again: table counts derived from the last call (codes.rs UMEM_OP_COUNT, LIVE_OP_COUNT).
- `slots rewritten by vkback N (M with a submission in flight: supersede a/b level c/d retry e/f)` at the end
  of the 5-s summary line (port of fxceless 4679615a, measurement only).
- Early depth (trustno1 41b4a056) behind VKB_EARLY_DEPTH=1 (default off, translate-dir; own shader cache).

## Which switches can change mid-run, and why

A switch is runtime-safe when the code that reads it is correct whatever value the previous read had:
no state built under the old value that is wrong under the new one.

| Switch | Branch | Runtime | Why |
|---|---|---|---|
| UMEM_BIND_MERGE | main (streaming-4) | yes | read once per flush; a merged and an unmerged flush bind the same ranges |
| UMEM_BIND_COALESCE | main | yes | per queued bind; either rule leaves a queue the other handles |
| VKB_DYN_CACHE | main (gpu-2) | yes | `DynSet::changed` stores every value either way, so the cache matches the command buffer |
| VKB_CACHE_BIND | main | yes | off resets the bound state at each bind; on then starts from what the command buffer holds |
| VKB_PIPE_BUDGET_MS | main | yes | read at each wait against what the frame waited (overlay branch changes the default to 50 with the compile hold: merge note) |
| VKB_VB_CACHE | gpu-3 | yes, once merged | same pattern as DYN_CACHE (`vertex_changed`/`index_changed` store before the flag check): replace `vb_cache_on`'s OnceLock by `pub static VB_CACHE: Switch` in switches.rs ALL and mark it in toggles.txt |
| VKB_WAVES | gpu-3 | no | subgroup size is baked into pipelines (made once, cached) |
| VKB_MEMFLAT, VKB_EARLY_DEPTH | memflat, small | no | translation-time (translate-dir subprocess) and shader cache key |
| VKB_XOR_DETILE | tex-xor | no | images already filled stay as they were |
| VKB_MERGE_PASS, VKB_NARROW | main | not checked | pass and barrier state that spans draws; would need a switch only at list boundaries |
| perf-10, streaming-4 (rest) | | none | no other env switches on those branches |

## Toggle log format

- `vkback live: toggle t=<unix s> present <n> NAME=VALUE (was OLD)` per applied line (`refused: <why>`
  otherwise), at the present that found the file; then the file is deleted.
- `vkback live: toggle mark t=<unix s> present <n>` once a second from the first toggle on. Segments get
  exact present counts from these; the 5-s summary line has no timestamp of its own.
- The PE side's per-second `victory_gpu::host: X fps, Y ms/frame` lines in log.txt (UTC) give a median
  ms/frame per segment too.

## Notes

- ~/.local/share/victory/vkback/ holds a translate-dir without rect-gs. Runs without VKB_TRANSLATE_DIR fall
  back to it and would have drawn the half-square grid; they now refuse to start. inner-gf.sh always sets
  VKB_TRANSLATE_DIR.
- codes.rs OP_COUNT 27 was hand-kept and counted two vkback-only calls; umem-unix serves 25.
- dxil-spirv supports ForceEarlyDepthStencil: dxil_converter.cpp `emit_execution_modes_pixel` makes it
  ExecutionModeEarlyFragmentTests (gf-shaders-data/dxil-spirv). With the switch off the translation is
  byte-identical, so no TRANSLATOR_VERSION bump.
- In-flight test for the slot-rewrite counter: `completed_serial() < serial` (serial = last batch handed to
  submission, including the submission thread's queue).
