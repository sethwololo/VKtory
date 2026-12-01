# play.ps1 [-Bin <dir>] [-RunSecs N] [-NoAutoPress] [-Extra @{NAME='value'}]: runs the title on vkback on Windows
# with the standard switch set (tools\play.sh is the Linux counterpart). Each start gets a fresh run folder under
# VKTORY_RUNS with log.txt (the PE side) and vk.log (vkback).
#   -RunSecs N      end the run after N seconds (default: no limit, quit the title to end)
#   -NoAutoPress    do not press Enter (pad A) at start-up; by default it is pressed every 2 s until the world
#                   shows (>= 1000 draws a frame three samples in a row), then you drive
#   -Extra          more switches (each VKB_*/UMEM_*/VICTORY_* switch is documented where it is read; the list is
#                   greenfield\tools\policy\toggles.txt)
#   -NoWarm         skip the shader store's warm step (as tools/store-warm.sh, STORE_WARM=0): before the title,
#                   vk-store translates every shader earlier runs recorded with this build's translator, into
#                   the database the run reads (seconds once filled; minutes after a translator change). Without
#                   it the run translates what it meets, behind the "Compiling shaders" line.
# F9 in the game window marks a moment: a "vkback mark N" line in vk.log and the frame as <run>\shot-markN.png.
param(
    [string]$Bin,
    [int]$RunSecs = 0,
    [switch]$NoAutoPress,
    [switch]$NoWarm,
    [hashtable]$Extra = @{}
)
. (Join-Path $PSScriptRoot 'lib.ps1')
$B = if ($Bin) { $Bin } else { $VKTORY_BIN }
Assert-Path (Join-Path $B 'victory.exe') 'victory.exe (scripts\build.ps1)'
Assert-Path (Join-Path $B 'vkback_unix.dll') 'vkback_unix.dll (scripts\build.ps1)'
Assert-Path (Join-Path $B 'translate-dir.exe') 'translate-dir.exe (scripts\build.ps1)'
Assert-Path (Join-Path $B 'rect-gs.exe') 'rect-gs.exe (scripts\build.ps1)'
$Exe = Join-Path $VKTORY_GAME_DIR $VKTORY_TITLE_EXE
Assert-Path $Exe 'the title executable (VKTORY_GAME_DIR, VKTORY_TITLE_EXE)'

$D = Join-Path $VKTORY_RUNS (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force $D | Out-Null
Copy-Item (Join-Path $B 'commit.txt') (Join-Path $D 'build.txt') -ErrorAction SilentlyContinue

# Switches left in this window from an earlier run or the D3D12-era script go; where your files are stays.
$keep = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR', 'VICTORY_BCPACK_TABLES'
Get-ChildItem Env:VICTORY_*, Env:VKB_*, Env:UMEM_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $keep } | ForEach-Object { Remove-Item "Env:$($_.Name)" }

# The switches a run needs. Paths must be absolute: the title runs with another working directory.
$probe = if ($env:VKB_DXIL_PROBE) { $env:VKB_DXIL_PROBE } else { Join-Path $VKTORY_DATA 'vkback\dxil-probe.exe' }
Assert-Path $probe 'dxil-probe.exe (scripts\build-dxil-probe.ps1)'
$settings = @{
    VICTORY_UMEM_SO = (Join-Path $B 'vkback_unix.dll')
    VKB_TRANSLATE_DIR = (Join-Path $B 'translate-dir.exe')
    VKB_DXIL_PROBE = $probe
    VICTORY_SHADER_LOOP_LIMIT = '4096'
    VKB_LIVE_DIR = (Join-Path $D 'vk')
    VKB_LIVE_LOG = (Join-Path $D 'vk.log')
    VKB_LIVE_SHOT = (Join-Path $D 'shot')
    VKB_STATS = '1'
    VICTORY_KEYS_FILE = (Join-Path $D 'keys.txt')
    # NVIDIA crash diagnostics: a device loss leaves <run>\devfault.bin (Nsight Graphics) and its last checkpoints in
    # vk.log (vkback host.rs, checkpoint.rs). Costs CPU and GPU time: -Extra @{VKB_CHECKPOINTS='0'} for performance runs.
    VKB_CHECKPOINTS = '1'
}
# BCPack textures need the format's tables (docs/asset-policy.md); without them they decode to noise and dark
# surfaces. The file is yours and never ships: set $VKTORY_BCPACK_TABLES in your config (or the variable itself).
$tables = Get-Variable -Name VKTORY_BCPACK_TABLES -ValueOnly -ErrorAction SilentlyContinue
if (-not $env:VICTORY_BCPACK_TABLES -and $tables) {
    Assert-Path $tables 'the BCPack tables file (VKTORY_BCPACK_TABLES)'
    $settings.VICTORY_BCPACK_TABLES = $tables
}
if (-not $env:VICTORY_BCPACK_TABLES -and -not $settings.VICTORY_BCPACK_TABLES -and -not $Extra.VICTORY_BCPACK_TABLES) {
    Write-Warning 'no BCPack tables (VKTORY_BCPACK_TABLES unset): BCPack textures will be noise'
}
$config = Join-Path $VKTORY_ROOT 'victory.toml'
if (-not $env:VICTORY_CONFIG -and (Test-Path $config)) { $settings.VICTORY_CONFIG = $config }
foreach ($k in $Extra.Keys) { $settings[$k] = $Extra[$k] }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }
New-Item -ItemType File -Force (Join-Path $D 'keys.txt') | Out-Null

# The store's warm step (vk-store warm keys the translations by the device's waves, as the run will).
if (-not $NoWarm) {
    $store = Join-Path $B 'vk-store.exe'
    Assert-Path $store 'vk-store.exe (scripts\build.ps1)'
    $warmLog = Join-Path $D 'store-warm.txt'
    # Low priority (Invoke-Heavy; translate-dir and dxil-probe, its children, inherit it).
    try { Invoke-Heavy 'store warm' $warmLog $store @('warm'); Get-Content $warmLog -Tail 1 | Write-Host }
    catch { Write-Host "store warm failed (see $warmLog); the run translates on its own" }
}

$log = Join-Path $D 'log.txt'
Write-Host "run folder $D (build $(Get-Content (Join-Path $B 'commit.txt') -ErrorAction SilentlyContinue))"
$p = Start-Process -FilePath (Join-Path $B 'victory.exe') -ArgumentList @('run', "`"$Exe`"", '--execute') -WorkingDirectory $VKTORY_ROOT `
    -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError (Join-Path $D 'stderr.txt')
$null = $p.Handle

# Enter (pad A) every 2 s until the world shows (as tools/play.sh's autopress).
$press = $null
if (-not $NoAutoPress) {
    # The PE side's frame line ("N draws/frame") is a tracing line: stderr.txt here, not log.txt.
    $press = Start-Job -ArgumentList (Join-Path $D 'stderr.txt'), (Join-Path $D 'keys.txt'), $p.Id -ScriptBlock {
        param($log, $keys, $id)
        Start-Sleep -Seconds 5
        while (Get-Process -Id $id -ErrorAction SilentlyContinue) {
            Add-Content -Path $keys -Value 'Enter'
            $draws = Select-String -Path $log -Pattern ' (\d+) draws/frame' -AllMatches -ErrorAction SilentlyContinue |
                ForEach-Object { $_.Matches } | ForEach-Object { [int]$_.Groups[1].Value } | Select-Object -Last 3
            if (@($draws | Where-Object { $_ -ge 1000 }).Count -ge 3) { "autopress: in the world at $(Get-Date -Format T)"; return }
            Start-Sleep -Seconds 2
        }
    }
}
if ($RunSecs -gt 0) {
    if (-not $p.WaitForExit($RunSecs * 1000)) { Stop-Process -Id $p.Id -Force; $p.WaitForExit() }
} else {
    $p.WaitForExit()
}
if ($press) { Receive-Job $press -Wait -AutoRemoveJob | Set-Content (Join-Path $D 'autopress.txt') }
# On a line of its own: a killed run leaves the last log line cut.
Add-Content -Path $log -Value "`nEXIT $($p.ExitCode)"
Write-Host "exit $($p.ExitCode): $log, $(Join-Path $D 'vk.log')"
