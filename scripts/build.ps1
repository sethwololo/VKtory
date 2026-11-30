# build.ps1 [bin dir]: builds what a run on Windows needs and copies it into one folder (default
# VKTORY_BIN from vktory.local.ps1). tools\build.sh is the Linux counterpart.
#   victory.exe        the PE side (loader, HLE), profile diag, feature diagnostics
#   vkback_unix.dll    the renderer and title memory (vkback + umem); victory.exe loads it from beside itself
#                      (VICTORY_UMEM_SO overrides) and calls its table directly (victory-gpu unixgate.rs)
#   vk-store.exe       the shader store tool
#   translate-dir.exe  the shader translator CLI (console ISA -> DXIL)
#   rect-gs.exe        the rectangle-list geometry stage helper
# dxil-probe (DXIL -> SPIR-V through dxil-spirv) is built once with scripts\build-dxil-probe.ps1.
#
# Needs: the pinned Rust toolchain (rust-toolchain.toml), the Vulkan SDK (glslc, for vkback's helper shaders).
param([string]$Bin)
. (Join-Path $PSScriptRoot 'lib.ps1')
$O = if ($Bin) { $Bin } else { $VKTORY_BIN }
$J = "$VKTORY_JOBS"
$Log = Join-Path $O 'build-logs'
New-Item -ItemType Directory -Force $O, $Log | Out-Null
if (-not $env:GLSLC) {
    if ($env:VULKAN_SDK -and (Test-Path (Join-Path $env:VULKAN_SDK 'Bin\glslc.exe'))) {
        $env:GLSLC = Join-Path $env:VULKAN_SDK 'Bin\glslc.exe'
    } else {
        Assert-Command 'glslc' "vkback's helper shaders (install the Vulkan SDK)"
    }
}
Assert-Command 'cargo' 'every Rust part'
$R = $VKTORY_ROOT
Invoke-Heavy 'pe' (Join-Path $Log 'pe.log') 'cargo' @('build', '--profile', 'diag', '-p', 'victory', '--features', 'diagnostics', '-j', $J) $R
Invoke-Heavy 'dll' (Join-Path $Log 'dll.log') 'cargo' @('build', '--release', '-p', 'vkback-unix', '-j', $J) (Join-Path $R 'greenfield\wine')
Invoke-Heavy 'vk-store' (Join-Path $Log 'vk-store.log') 'cargo' @('build', '--release', '--bin', 'vk-store', '-j', $J) (Join-Path $R 'greenfield')
Invoke-Heavy 'translate' (Join-Path $Log 'translate.log') 'cargo' @('build', '--release', '--bins', '-j', $J) (Join-Path $R 'greenfield\vkback\translate')

$made = @(
    (Join-Path $R 'target\diag\victory.exe'),
    (Join-Path $R 'greenfield\wine\target\release\vkback_unix.dll'),
    (Join-Path $R 'greenfield\target\release\vk-store.exe'),
    (Join-Path $R 'greenfield\vkback\translate\target\release\translate-dir.exe'),
    (Join-Path $R 'greenfield\vkback\translate\target\release\rect-gs.exe')
)
foreach ($f in $made) { Assert-Path $f 'a build output' }
Copy-Item $made $O -Force
$commit = git -C $R log --oneline -1 2>$null
if (-not $commit) { $commit = 'unknown' }
Set-Content -Encoding utf8 (Join-Path $O 'commit.txt') $commit
Write-Host "built into $O ($commit)"
