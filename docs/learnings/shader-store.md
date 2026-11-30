# Shader store, zero drops, the compile line (cold-cache agent, 2026-11-27)

Branch greenfield/cold-cache (off greenfield/verify 583cef4a + tex-diff 5826db94 + rec-par 6af0dab3),
worktree <checkout>. Runs under <scratch>/cold/.

## Current state

*Superseded 2026-11-28 (shader-db.md):* the store's layout, the warm step and the warm-up list below. The store
is two kinds of SQLite file now (`source.sqlite`, `db/tr-<key>.sqlite`), `vk-store warm` links nothing into the
run folder, and warm.rs's list is the store's own record of pipelines. The rest of this file stands.

- **No draw or dispatch is dropped for a missing pipeline** (pipewait.rs). A draw waits until its
  translation, rectangle stage and driver compile are done; the window keeps presenting the last complete
  frame with the line at ~60 Hz meanwhile. Only a wait with nothing finished for 60 s is given up (counted in
  `draws dropped being made`, noted, its frame not shown). VKB_PIPE_BUDGET_MS is gone; the line is always
  shown (VKB_SHADER_OVERLAY removed 2026-11-30, maintainer).
- **The line**: "Compiling shaders N/M", glyph scale ~height/720, soft shadow, thin bar, bottom-left with a
  margin of height/40, blended (premultiplied) over the held frame by one quad (present/blend.rs; pixels read
  by buffer device address, no descriptors). Crop: <scratch>/cold/a1/crop-hold.png.
- **Workers**: all cores minus two threads made; 3 (VKB_PIPE_THREADS) work in play, all while the renderer
  waits or the store warm-up runs (`Workers::set_active`).
- **Shader store** ~/.local/share/victory/shader-store/ (VKB_SHADER_STORE, 0 = off): containers/ (19,108
  containers = every shader the title has; seeded from 379 run dirs, all runs found the same set),
  states/<blake3>.bin (the PE side's graphics-state blob), pipelines.jsonl (shader hashes + state hash per
  pipeline a draw used, appended each run: 2,057 after a1+a2), shaders.txt (3,715 shaders older runs
  translated), cache/<folder>/ (translations per tool build, derived, deletable).
- **Warm step** before a run: <scratch>/int/store-warm.sh <run dir> -> `vk-store warm <run>/vk`. First time
  for a translator build: 45.8 s (3,715 shaders, 13 cores busy); after that 0.2-0.6 s (links). Wired into
  int/inner-gf.sh (so play/play.sh) and verify/run2.sh; STORE_WARM=0 skips it.
- **In the run**: Live enters the store's pipelines at renderer start and the backend starts them on the
  workers at presents (8 ms each), drops them once made and puts their keys on warm.rs's list. a2: 1,693
  made in 48.7 s, 0 failed.

## Measurements (boat, SKIP_HOLD=0, first cutscene)

| run | XDG cache | store | drops | stalls (total, longest) | presents with the line |
|---|---|---|---|---|---|
| a1 | empty | translations only (no pipelines yet) | 0 | 186.7 s, 141.8 s (1,230 pipelines in one wait) | 8,867 |
| a2 | empty | 1,693 pipelines | 0 | 28.6 s, 10.5 s | 968 |
| verify r1 (old) | empty | none | 6,072 | 171.9 s held, one 123 s hold | 1,638 |

Skin: a1/a2 shots show heads, arms and normal skin on a cold Mesa cache (r1 had none): a1/montage.jpg,
a2/m-single.jpg, a2/m-pair2.jpg.

## Learnings

- **Drop-then-hold is not enough** for this title: a held frame's lost draws include once-run work (skinning,
  setup) whose result later frames reuse. Dropping anything breaks state for the session. Waiting in place is
  the only safe rule; the window can be kept alive from inside the wait because vkback owns the present.
- **Inline waits serialise compiles**: a1 (no pipelines in the store yet) waited 141.8 s for 1,230 pipelines
  at world entry, ~115 ms each, one after another. The store removes most of it (a2), but the store's
  warm-up only advances at presents (8 ms each) and ran 48.7 s, still into the first world seconds. Next:
  run the warm-up on its own budget before the world (e.g. while the title loads without presents, or with
  a larger budget while no world frame was shown), and start the title's pipeline objects whose key the
  store knows at creation (they are on warm.rs's list once made, so that part already happens).
- The cache folder is named in one place now (`vkback::shader::cache_folder`); vkback-unix and vk-store both
  call it, so the warm step cannot translate under another key than the run reads (the prewarm.py class).
- Seeding: `vk-store seed <scratch>/ ~/.cache/victory` (27.8 s, 7.3 M container files seen).
  ~/.cache/victory holds no containers (only warm lists and the pipeline cache). Old runs give no pipeline
  descriptions (they never kept the state blobs), so the first run of a build records them.
- Why the pipelines are made in the run and not by an offline tool: Mesa keys its cache by the full create
  info and device features; warm.rs already makes pipelines on the run's own device through the same builder.
  An offline device would be made another way (not Dev::from_umem) and need a second builder (rule 3).

## Flicker (verify f1 question)

a2, 8 consecutive presents twice (`echo 8 > shot.req`): **reproduced in the first set**: shots 5, 7, 9 are a
flat field (mean 30.3, std 2.76 in the picture area, the same value each time), shots 6, 8, 10 show the dark
shop interior (std 8-31). Every second present lacks the 3D scene, in a dark interior cutscene shot. The second
set (lit interrogation scene, shots 12-19) shows the scene in all eight. Not caused by the overlay (no line in
those shots). Open: which present source alternates (listcut / list-start barrier suspects from verify).

## Prison runs: title exits with VKB_REC_THREADS=3, black picture with 1 (NOT answered: hair seam)

- p0 (VKB_EARLY_DEPTH=0) and p1 (=1), START=prison, warm (xdg2 + store), default VKB_REC_THREADS=3: the game
  exits by itself with EXIT 1 about 14-15 s after "in the world" (after the 10 s skip hold), no shots, no device
  loss, no error line in log.txt or vk.log; 0 drops. Boat runs a1/a2 (70 world s, no skip) did not exit.
- p2 (EARLY_DEPTH=1) and p3 (=0) with VKB_REC_THREADS=1: both run the full 125 s (EXIT 143, autorun's end), but
  every shot (30 s and 120 s) is a flat black frame (mean 1.39/1000, std 1.9), while verify/flick/e1 (bin-small,
  583cef4a, same save and timing) shows the cell and the yard glass at 120 s. 20 fps in vk.log, so the title runs.
- *Superseded 2026-11-27 (bisect agent):* the black picture is not a regression of this merge; it follows the pre-run
  translations (store warm step: faster load) and is a never-written exposure pair, see exposure-pair.md. The exit is still open.
- So: the exit points at rec-par's taping (n = 2 vs 2, a guess until repeated); the black prison picture is a
  regression in this merge (tex-diff, rec-par with 1 thread, or cold-cache's changes) not yet bisected. Next:
  the same prison run with bin-small's .so (e1's) and with greenfield/rec-par's .so, shots at 30 s, to split it.
- The hair-seam question (early depth vs e1) stays open: no picture to compare.

## Hand-off (2026-11-27 ~22:55)

Done: zero drops, overlay, workers, store + warm step + seeding + script wiring (commits on greenfield/cold-cache).
Open, in order: (1) prison black picture / exit above (blocks this branch as a play candidate);
(2) flicker in dark interior scenes; (3) store warm-up budget before the world; (4) hair seam pair.
Runs: <scratch>/cold/{a1,a2,p0,p1,p2,p3}; bin: <scratch>/cold/bin.
