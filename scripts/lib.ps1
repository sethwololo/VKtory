# Dot-sourced by the scripts in scripts\: loads the configuration and defines small helpers
# (tools\lib.sh is the Linux counterpart).
$ErrorActionPreference = 'Stop'
$VKTORY_ROOT = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$config = if ($env:VKTORY_CONFIG) { $env:VKTORY_CONFIG } else { Join-Path $VKTORY_ROOT 'vktory.local.ps1' }
if (-not (Test-Path $config)) {
    throw "no configuration at ${config}: copy scripts\vktory.example.ps1 there and set your paths"
}
. $config
# The environment wins over the file.
foreach ($name in 'VKTORY_GAME_DIR', 'VKTORY_TITLE_EXE', 'VKTORY_DATA', 'VKTORY_RUNS', 'VKTORY_BIN', 'VKTORY_JOBS') {
    $fromEnv = [Environment]::GetEnvironmentVariable($name)
    if ($fromEnv) { Set-Variable -Name $name -Value $fromEnv -Scope Script }
    [Environment]::SetEnvironmentVariable($name, (Get-Variable -Name $name -ValueOnly))
}

# Invoke-Heavy <label> <exe> <args...>: a CPU-heavy job (build, whole-store translation) at low priority,
# its output into <log>; fails loudly with the log's tail.
function Invoke-Heavy([string]$Label, [string]$Log, [string]$Exe, [string[]]$ArgList, [string]$Dir = $PWD) {
    Write-Host "build: $Label"
    $p = Start-Process -FilePath $Exe -ArgumentList $ArgList -WorkingDirectory $Dir -NoNewWindow -PassThru `
        -RedirectStandardOutput "$Log.out" -RedirectStandardError "$Log.err"
    # (Reading the handle now keeps ExitCode: without it PowerShell reports none once the process is gone.)
    $null = $p.Handle
    try { $p.PriorityClass = 'BelowNormal' } catch { }
    $p.WaitForExit()
    Get-Content "$Log.out", "$Log.err" -ErrorAction SilentlyContinue | Set-Content -Encoding utf8 $Log
    Remove-Item "$Log.out", "$Log.err" -ErrorAction SilentlyContinue
    if ($p.ExitCode -ne 0) {
        Get-Content $Log -Tail 30 | Write-Host
        throw "build: $Label failed (log: $Log)"
    }
}

# Assert-Path <path> <what>: fail loudly when a required file is missing.
function Assert-Path([string]$Path, [string]$What) {
    if (-not (Test-Path $Path)) { throw "missing ${What}: $Path" }
}

# Assert-Command <name> <what for>: fail loudly when a tool is not on PATH.
function Assert-Command([string]$Name, [string]$For) {
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) { throw "missing ${Name} on PATH (needed for $For)" }
}
