# build-dxil-probe.ps1: builds dxil-probe (greenfield\vkback\tools\probe.cpp), the DXIL -> SPIR-V step of the
# shader pipeline, against dxil-spirv at the commit vkback is tested with, and installs it with the
# dxil-spirv DLL beside it into $VKTORY_DATA\vkback\ (override at run time: VKB_DXIL_PROBE).
# tools\build-dxil-probe.sh is the Linux counterpart; the commit must stay the same in both.
#
# Needs: git, CMake on PATH, Visual Studio 2022 with the C++ tools (MSVC), network access for the first clone.
. (Join-Path $PSScriptRoot 'lib.ps1')
Assert-Command 'git' 'the dxil-spirv clone'
Assert-Command 'cmake' 'building dxil-spirv (install CMake, e.g. winget install Kitware.CMake)'
# The dxil-spirv commit vkback's translations are tested with (tools/build-dxil-probe.sh). A different
# commit changes the SPIR-V; shader caches are keyed by the dxil-probe binary's hash.
$Commit = if ($env:DXIL_SPIRV_COMMIT) { $env:DXIL_SPIRV_COMMIT } else { 'b540c8a2484eecc7c2155994c806bbd8a8706f41' }
$Deps = Join-Path $VKTORY_DATA 'deps'
$Src = Join-Path $Deps 'dxil-spirv'
$Out = Join-Path $VKTORY_DATA 'vkback'
$Log = Join-Path $Deps 'logs'
New-Item -ItemType Directory -Force $Deps, $Out, $Log | Out-Null

if (-not (Test-Path (Join-Path $Src '.git'))) {
    git clone https://github.com/HansKristian-Work/dxil-spirv.git $Src
    if ($LASTEXITCODE -ne 0) { throw 'git clone of dxil-spirv failed' }
}
git -C $Src fetch --quiet origin
git -C $Src checkout --quiet $Commit
if ($LASTEXITCODE -ne 0) { throw "dxil-spirv: no commit $Commit" }
git -C $Src submodule update --init --recursive
if ($LASTEXITCODE -ne 0) { throw 'dxil-spirv: submodule update failed' }

$Build = Join-Path $Src 'build-msvc'
Invoke-Heavy 'dxil-spirv configure' (Join-Path $Log 'configure.log') 'cmake' @('-S', $Src, '-B', $Build, '-G', '"Visual Studio 17 2022"', '-A', 'x64')
Invoke-Heavy 'dxil-spirv' (Join-Path $Log 'dxil-spirv.log') 'cmake' @('--build', $Build, '--config', 'Release', '--parallel', "$VKTORY_JOBS", '--target', 'dxil-spirv-c-shared')
$dll = Get-ChildItem $Build -Recurse -Filter 'dxil-spirv-c-shared.dll' | Select-Object -First 1
$lib = Get-ChildItem $Build -Recurse -Filter 'dxil-spirv-c-shared.lib' | Select-Object -First 1
if (-not $dll -or -not $lib) { throw "dxil-spirv: no dxil-spirv-c-shared.dll/.lib under $Build" }

# dxil-probe: one source file against the C API, built by a CMake project of its own.
$ProbeDir = Join-Path $Deps 'dxil-probe'
New-Item -ItemType Directory -Force $ProbeDir | Out-Null
$probe = (Join-Path $VKTORY_ROOT 'greenfield\vkback\tools\probe.cpp') -replace '\\', '/'
@"
cmake_minimum_required(VERSION 3.16)
project(dxil_probe CXX)
set(CMAKE_CXX_STANDARD 17)
add_executable(dxil-probe "$probe")
target_include_directories(dxil-probe PRIVATE "$($Src -replace '\\', '/')")
target_link_libraries(dxil-probe PRIVATE "$($lib.FullName -replace '\\', '/')")
"@ | Set-Content -Encoding utf8 (Join-Path $ProbeDir 'CMakeLists.txt')
Invoke-Heavy 'dxil-probe configure' (Join-Path $Log 'probe-configure.log') 'cmake' @('-S', $ProbeDir, '-B', (Join-Path $ProbeDir 'build'), '-G', '"Visual Studio 17 2022"', '-A', 'x64')
Invoke-Heavy 'dxil-probe' (Join-Path $Log 'probe.log') 'cmake' @('--build', (Join-Path $ProbeDir 'build'), '--config', 'Release')
$exe = Get-ChildItem (Join-Path $ProbeDir 'build') -Recurse -Filter 'dxil-probe.exe' | Select-Object -First 1
if (-not $exe) { throw 'dxil-probe.exe was not built' }
# No rpath on Windows: the DLL goes beside the executable.
Copy-Item $exe.FullName, $dll.FullName $Out -Force
Write-Host "installed $(Join-Path $Out 'dxil-probe.exe') (dxil-spirv $Commit)"
