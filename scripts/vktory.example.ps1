# VKtory run configuration on Windows (read by the scripts in scripts\). Copy to `vktory.local.ps1` in the
# repository root (git-ignored) or point VKTORY_CONFIG at your copy, then set every path to YOUR files.
# Nothing from the title ships with VKtory. Every value can also be set in the environment; the environment
# wins. (tools\vktory.example.conf is the Linux counterpart.)

# Your own, legally obtained dump of the title (read-only is fine).
$VKTORY_GAME_DIR = 'C:\path\to\your\title-dump'

# The title's executable, relative to VKTORY_GAME_DIR.
$VKTORY_TITLE_EXE = '<title>.exe'

# Where VKtory keeps its own data: builds, the shader store, dxil-probe.
$VKTORY_DATA = Join-Path $env:LOCALAPPDATA 'victory'

# One folder per run (log.txt, vk.log, screenshots) goes under this one.
$VKTORY_RUNS = Join-Path $VKTORY_DATA 'runs'

# Build folder (scripts\build.ps1 writes victory.exe, translate-dir.exe, rect-gs.exe, vk-store.exe here).
$VKTORY_BIN = Join-Path $VKTORY_DATA 'bin\current'

# Parallel jobs for builds and whole-store shader translation. Leave cores free while you measure.
$VKTORY_JOBS = 6

# Optional: the BCPack format's tables file (docs/asset-policy.md). Without it BCPack textures are noise.
# $VKTORY_BCPACK_TABLES = Join-Path $VKTORY_DATA 'bcpack-tables.bin'
