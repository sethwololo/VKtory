# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

VKtory runs an Xbox Series title on Linux under Wine/Proton with a direct Vulkan renderer. It is a port of the
console's platform layer, not an emulator: the title's x64 code runs natively; VKtory supplies the loader, HLE
system libraries, title memory that is GPU memory, and a renderer that records the title's D3D12.X command lists
straight into Vulkan. Upstream's only target is **Linux + AMD RDNA4 (RX 9070 XT) on RADV**.

**Read [docs/AGENTS.md](docs/AGENTS.md) before changing code.** It holds the numbered codebase rules (each with
the incident behind it) and is binding; [PHILOSOPHY.md](PHILOSOPHY.md) decides cases the rules don't cover. The
short version: the console is the reference; unexpected input fails loudly (no clamps/defaults "to be safe";
`VKB_STRICT=1` aborts on such errors); measure before naming a cause; fix the class, not the instance; every
finding goes into `docs/learnings/` in the same change.

## Doubts and big decisions

When a plan has an open doubt or a big decision (architecture, choice of route, scope, anything that is costly
to undo), run the grilling skill (`mattpocock-skills:grilling`, "grill me") on it with the user before
implementing, instead of picking an option or asking a single question. Small, reversible choices with a
conventional default do not need it.

## Hard constraints

- **Nothing from the title is ever committed**: no game files, shaders, captures, dumps, saves, screenshots, data
  tables. `cargo xtask policy` checks the tree; install the pre-commit hook with `cargo xtask install-hooks`.
  Tools refuse to write game-derived output under any directory containing `.victory-root`. Keep game content out
  of issues, PRs and commit messages too (technical identifiers like shader hashes are fine).
- Heavy jobs leave cores free: builds and whole-store translations use `-j 6` / `--jobs 6`.
- Other GPUs/OSes are welcome upstream only without vendor branches in hot paths, lowest-common-denominator
  designs or platform abstraction layers (README "Target system"). Such work happens in a fork first.

## Four Cargo workspaces

| Workspace | Builds | Target |
|---|---|---|
| `/` (root) | `victory.exe` (apps/victory + crates/*), `xtask` | PE: `x86_64-pc-windows-msvc` (via `cargo xwin` on Linux) |
| `greenfield/` | `umem`, `vkback`, `frame`, `vicrec` (+ `vk-store`, `vk-replay`, ...) | native Linux |
| `greenfield/wine/` | `vkback-unix` (`libvkback_unix.so`), `umem-unix`, `umem-pe` | Linux .so (unixlib) + PE test |
| `greenfield/vkback/translate/` | `translate-dir`, `rect-gs` (native CLI around victory-shader) | native Linux |

`rust-toolchain.toml` pins 1.98.1 with the MSVC target. Each workspace has its own `target/` and `Cargo.lock`;
run cargo from the workspace's directory.

## Commands

```sh
cp tools/vktory.example.conf vktory.conf   # set paths (git-ignored); tools/*.sh read it via tools/lib.sh
tools/build-dxil-probe.sh                  # once: dxil-spirv + dxil-probe into the data dir
tools/build.sh                             # everything a run needs -> $VKTORY_BIN
tools/play.sh                              # store warm-up, then the title (RUN_SECS=300, MEASURE=1, ...)

# PE side alone (the build all measurements use: profile diag + feature diagnostics)
cargo xwin build --profile diag -p victory --target x86_64-pc-windows-msvc --features diagnostics

# Native unit tests (no GPU)
cargo test -p victory-shader -p victory-formats -p victory-core -p xtask
(cd greenfield && cargo test -p umem -p frame -p vkback --lib)
(cd greenfield && cargo test -p vkback --test policy)      # rules 2, 4, 10: switches, file size, tape

# One test: cargo test -p <crate> <name_substring>   (e.g. cargo test -p victory-shader wave64)
cargo clippy -p <crate>
cargo xtask policy                                         # asset policy
```

On Windows (this fork): `cp scriptsktory.example.ps1 vktory.local.ps1`, then `scriptsuild.ps1` (native
build, no cargo-xwin; needs the Vulkan SDK for `glslc`) and once `scriptsuild-dxil-probe.ps1` (needs CMake and
MSVC). The greenfield crates build and test natively there (`cargo test -p umem -p frame -p vkback --lib` in
`greenfield/`). OS-specific code goes only into `greenfield/umem/src/os*.rs` and `greenfield/vkback/src/os.rs`.

GPU tests go through `tools/lock.sh gpu <label> <cmd>` (umem's `tests/gpu.rs`, `sparse_*.rs`). victory-shader's
on-card tests (wave64, VALU, waterfall) create a host D3D12 device, so they are Windows-only and run under Proton
(`tools/proton-run.sh`); `cargo test -p victory-shader` on Linux skips them. Translator changes also need the
whole-store DXIL diff between two builds before any game run (docs/tools.md). Definition of done: AGENTS.md
rule 27.

Run output: each start gets a folder under `VKTORY_RUNS` with `log.txt` (PE side) and `vk.log` (vkback). F9 marks
a moment (log line + screenshot). `scripts/play.ps1` is a leftover of upstream VIctory's native-Windows D3D12
workflow and does not drive the current renderer.

## Architecture (the parts that span many files)

**Process model.** `victory.exe` is a PE binary that runs under Proton. It maps the title
(`victory-loader`, `victory-pe`), resolves imports (our `victory-hle::modules` first, then host DLLs allowed by
`HostPolicy`, then title DLLs, then trapping stubs), and runs title code natively. The renderer and title memory
live on the **Linux side of the same process**: `libvkback_unix.so`, loaded as a Wine unixlib through
`NtQueryVirtualMemory(..., 1002 = MemoryWineLoadUnixLibByName, ...)` and called via ntdll's
`__wine_unix_call_dispatcher(handle, op, args)` (`crates/victory-gpu/src/vklive.rs`,
`crates/victory-hle/src/modules/umem.rs`). Op codes are shared from `greenfield/wine/codes.rs`. All calls go
through `crates/victory-gpu/src/unixgate.rs`, which also drains in-flight calls at process exit (Wine's forced
unwind through `extern "C"` entries otherwise aborts). On Windows (this fork) the same crate builds as
`vkback_unix.dll`, and `unixgate::load` calls its table directly; `unixgate::under_wine` tells the two apart.

**GPU commands.** `crates/victory-gpu` implements the title's D3D12.X objects and command lists, but no longer
drives host D3D12: it records the title's command stream and hands it to vkback (`greenfield/vkback`, `live*`).
vkback records into Vulkan; every new `vkCmd*` goes through `self.vk.cmd_*` (`tape.rs`), never the device
directly. The old host-D3D12 path is gone; what remains of it in victory-gpu is reference material that shrinks.
When building a mechanism, read its counterpart in the D3D12 path / vkd3d-proton first (rules 12-17;
`docs/learnings/parity.md` tracks status).

**Title memory = GPU memory (umem, `greenfield/README.md`).** Title allocations are amdgpu BOs exported as dma-buf,
`mmap(MAP_FIXED)` at the title's own CPU address over a range Wine committed, and bound into sparse Vulkan buffers
whose device address is `title address + device_bias()` (opaque capture address at a bias, plus RADV's PRT bit).
Shaders read title memory by raw address through the title window (window 0, addresses < 2^37; vkback
`flatviews.rs`). Kinds (`Vram`, `GttCached`, `GttWriteCombined`) come from the title's allocation attributes. The
title's physical page pool (`XMemAllocatePhysicalPages` / `XMemMapPhysicalPages`) is implemented in
`victory-hle` `xmem.rs` + `umem.rs` with placeholders (`VirtualAlloc2 MEM_REPLACE_PLACEHOLDER`) that umem maps
over. Much of this is RADV-specific by measurement; read the findings there before touching it.

**Shaders.** Translated when the title creates a pipeline, from the bytes it passes: console RDNA ISA ->
`victory-shader` (`ir::build` -> `structure` removes EXEC -> `resource` traces descriptors -> `emit` writes DXIL)
-> `dxil-probe` (dxil-spirv) -> SPIR-V -> Vulkan. vkback runs `translate-dir` and `dxil-probe` as subprocesses
(`greenfield/vkback/src/shader/tools.rs`) and keeps results in the SQLite shader store across runs. Host
properties that change translation (`set_vkback_host`: max wave 64, RDNA float behaviour, raw-view slots) are
part of the cache key (`victory_shader::emit::host_settings`). Compute stages run at the console's wave size
(declared `[WaveSize]`, else 64; `greenfield/vkback/src/pipejob.rs` `console_size`); mesh/task stages are 64.
victory-shader still contains a lowering of wave64 programs onto 32-lane hosts (two host waves exchanging
through LDS, `host_max_wave() == 32`) from the D3D12 era; vkback does not use it.

**Switches.** Environment switches use the `VICTORY_` / `VKB_` / `UMEM_` prefixes, are documented where they are
read (owner, reason, removal condition), and must be listed in `greenfield/tools/policy/toggles.txt`; vkback's
`tests/policy.rs` fails on an unlisted or no-longer-read switch. Files over 800 lines warn, over 1,500 fail
(allowlist with current counts: `greenfield/tools/policy/oversize.txt`).

## Where to look

- **This fork's current goal: native Windows + NVIDIA.** Plan in `docs/ROADMAP.md` ("Windows + NVIDIA (fork)"),
  findings in `docs/learnings/windows-nvidia.md`. Windows execution has priority; keeping the Linux + AMD path
  unchanged is preferred but not a gate. When citing console-platform documentation, cite only the public GDK
  docs (https://learn.microsoft.com/en-us/gaming/gdk/).
- `docs/ROADMAP.md`: open work with "Goal / Known / Start" per item; read before starting anything sizeable.
- `docs/learnings/` (index in its README): findings per topic, each with a "Current state" summary; mark
  contradicted entries `*Superseded YYYY-MM-DD:*`.
- `docs/tools.md`: catalog of debugging/measurement tools (read before writing a new one; rule 21).
- `docs/architecture.md`: crate roles, import resolution, shader pipeline. `greenfield/vkback/README.md` is
  partly historical (replay-era notes).
- Performance claims: standard scene (boat start with cutscenes), warm caches, interleaved A B B A runs, stats
  from `VKB_LAT=<file>` read with `greenfield/tools/frec/frames.py` (AGENTS.md "Performance measurements").
