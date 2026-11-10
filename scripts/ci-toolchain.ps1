# Install this job's toolchain under RUNNER_TEMP\ci-tools. Nothing is written
# to the runner profile or to a system directory.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('rust', 'native')]
    [string]$Mode
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Read-Pins([string]$Path) {
    $pins = @{}
    foreach ($line in Get-Content -Path $Path) {
        if ($line -match '^\s*#' -or $line -match '^\s*$') { continue }
        if ($line -match '^([A-Z0-9_]+)=(.*)$') {
            $pins[$Matches[1]] = $Matches[2]
        }
    }
    return $pins
}

function Test-Sha256([string]$Path, [string]$Expected) {
    $actual = (Get-FileHash -Algorithm SHA256 -Path $Path).Hash.ToLowerInvariant()
    return $actual -eq $Expected.ToLowerInvariant()
}

function Get-PinnedFile([string]$Url, [string]$Dest, [string]$Sha) {
    if ((Test-Path -LiteralPath $Dest) -and (Test-Sha256 $Dest $Sha)) {
        return
    }
    $parent = Split-Path -Parent $Dest
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent | Out-Null
    }
    if (Test-Path -LiteralPath $Dest) { Remove-Item -LiteralPath $Dest -Force }
    & curl.exe -fsSL -o $Dest $Url
    if ($LASTEXITCODE -ne 0) { throw "download failed: $Url" }
    if (-not (Test-Sha256 $Dest $Sha)) { throw "checksum mismatch for $Dest" }
}

function Add-JobEnv([string]$Name, [string]$Value) {
    Set-Item -Path "Env:$Name" -Value $Value
    if ($env:GITHUB_ENV) {
        Add-Content -Path $env:GITHUB_ENV -Value "$Name=$Value"
    }
}

function Add-JobPath([string]$Dir) {
    if (-not (Test-Path -LiteralPath $Dir)) { throw "missing toolchain directory $Dir" }
    $env:PATH = "$Dir;$env:PATH"
    if ($env:GITHUB_PATH) {
        Add-Content -Path $env:GITHUB_PATH -Value $Dir
    }
}

if (-not $env:RUNNER_TEMP) { throw 'RUNNER_TEMP is not set' }
$repo = Split-Path -Parent $PSScriptRoot
$pins = Read-Pins (Join-Path $repo 'scripts\ci-pins.env')
$root = Join-Path $env:RUNNER_TEMP 'ci-tools'
New-Item -ItemType Directory -Force -Path $root | Out-Null

$rustupHome = Join-Path $root 'rustup'
$cargoHome = Join-Path $root 'cargo'
New-Item -ItemType Directory -Force -Path $rustupHome, $cargoHome | Out-Null
$env:RUSTUP_HOME = $rustupHome
$env:CARGO_HOME = $cargoHome
$rustup = Join-Path $cargoHome 'bin\rustup.exe'
if (-not (Test-Path -LiteralPath $rustup)) {
    $init = Join-Path $root 'rustup-init.exe'
    Get-PinnedFile "https://static.rust-lang.org/rustup/archive/$($pins.RUSTUP_VERSION)/x86_64-pc-windows-msvc/rustup-init.exe" $init $pins.RUSTUP_WINDOWS_SHA256
    $env:RUSTUP_INIT_SKIP_PATH_CHECK = 'yes'
    & $init -y --no-modify-path --default-toolchain none --profile minimal
    if ($LASTEXITCODE -ne 0) { throw 'rustup-init failed' }
}
Add-JobPath (Join-Path $cargoHome 'bin')
Push-Location $repo
try {
    & $rustup toolchain install --no-self-update
    if ($LASTEXITCODE -ne 0) { throw 'rustup toolchain install failed' }
}
finally {
    Pop-Location
}
Add-JobEnv 'RUSTUP_HOME' $rustupHome
Add-JobEnv 'CARGO_HOME' $cargoHome
Write-Host "rustc: $(& (Join-Path $cargoHome 'bin\rustc.exe') --version)"

if ($Mode -eq 'rust') { return }

$cmakeArchive = Join-Path $root "cmake-$($pins.CMAKE_VERSION)-windows-x86_64.zip"
$cmakeRoot = Join-Path $root 'cmake'
$cmakeExe = Join-Path $cmakeRoot 'bin\cmake.exe'
if (-not (Test-Path -LiteralPath $cmakeExe)) {
    Get-PinnedFile "https://github.com/Kitware/CMake/releases/download/v$($pins.CMAKE_VERSION)/cmake-$($pins.CMAKE_VERSION)-windows-x86_64.zip" $cmakeArchive $pins.CMAKE_WINDOWS_SHA256
    if (Test-Path -LiteralPath $cmakeRoot) { Remove-Item -LiteralPath $cmakeRoot -Recurse -Force }
    New-Item -ItemType Directory -Path $cmakeRoot | Out-Null
    tar.exe -xf $cmakeArchive -C $cmakeRoot --strip-components=1
    if ($LASTEXITCODE -ne 0) { throw 'cmake extract failed' }
}
Add-JobPath (Join-Path $cmakeRoot 'bin')
Write-Host "cmake: $(& $cmakeExe --version | Select-Object -First 1)"

$ninjaDir = Join-Path $root 'ninja'
$ninjaExe = Join-Path $ninjaDir 'ninja.exe'
if (-not (Test-Path -LiteralPath $ninjaExe)) {
    $ninjaZip = Join-Path $root 'ninja-win.zip'
    Get-PinnedFile "https://github.com/ninja-build/ninja/releases/download/v$($pins.NINJA_VERSION)/ninja-win.zip" $ninjaZip $pins.NINJA_WINDOWS_SHA256
    if (Test-Path -LiteralPath $ninjaDir) { Remove-Item -LiteralPath $ninjaDir -Recurse -Force }
    New-Item -ItemType Directory -Path $ninjaDir | Out-Null
    tar.exe -xf $ninjaZip -C $ninjaDir
    if ($LASTEXITCODE -ne 0) { throw 'ninja extract failed' }
}
Add-JobPath $ninjaDir
Write-Host "ninja: $(& $ninjaExe --version)"

$llvmRoot = Join-Path $root 'llvm'
$clangCl = Join-Path $llvmRoot 'bin\clang-cl.exe'
if (-not (Test-Path -LiteralPath $clangCl)) {
    $llvmArchive = Join-Path $root 'clang-llvm.tar.xz'
    $llvmUrl = "https://github.com/llvm/llvm-project/releases/download/llvmorg-$($pins.LLVM_VERSION)/clang%2Bllvm-$($pins.LLVM_VERSION)-x86_64-pc-windows-msvc.tar.xz"
    Get-PinnedFile $llvmUrl $llvmArchive $pins.LLVM_WINDOWS_SHA256
    if (Test-Path -LiteralPath $llvmRoot) { Remove-Item -LiteralPath $llvmRoot -Recurse -Force }
    New-Item -ItemType Directory -Path $llvmRoot | Out-Null
    tar.exe -xf $llvmArchive -C $llvmRoot --strip-components=1
    if ($LASTEXITCODE -ne 0) { throw 'LLVM extract failed' }
}
Add-JobPath (Join-Path $llvmRoot 'bin')

$sdkRoot = Join-Path $root 'winsdk'
# The compiler test can link the debug CRT. xwin omits those import libraries
# unless debug libs are requested, and a partial splat must not be reused.
$debugLib = Get-ChildItem -Path $sdkRoot -Filter 'msvcrtd.lib' -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $debugLib) {
    $xwinArchive = Join-Path $root 'xwin.tar.gz'
    Get-PinnedFile "https://github.com/Jake-Shadle/xwin/releases/download/$($pins.XWIN_VERSION)/xwin-$($pins.XWIN_VERSION)-x86_64-pc-windows-msvc.tar.gz" $xwinArchive $pins.XWIN_WINDOWS_SHA256
    $xwinDir = Join-Path $root 'xwin-bin'
    if (Test-Path -LiteralPath $xwinDir) { Remove-Item -LiteralPath $xwinDir -Recurse -Force }
    New-Item -ItemType Directory -Path $xwinDir | Out-Null
    tar.exe -xf $xwinArchive -C $xwinDir --strip-components=1
    if ($LASTEXITCODE -ne 0) { throw 'xwin extract failed' }
    $xwin = Join-Path $xwinDir 'xwin.exe'
    $cache = Join-Path $root 'xwin-cache'
    if (Test-Path -LiteralPath $sdkRoot) { Remove-Item -LiteralPath $sdkRoot -Recurse -Force }
    & $xwin --accept-license --cache-dir $cache --http-retry 3 splat --disable-symlinks --include-debug-libs --use-winsysroot-style --preserve-ms-arch-notation --output $sdkRoot
    if ($LASTEXITCODE -ne 0) { throw 'xwin splat failed' }
    if (Test-Path -LiteralPath $cache) { Remove-Item -LiteralPath $cache -Recurse -Force }
}

$vcVer = Get-ChildItem -Path (Join-Path $sdkRoot 'VC\Tools\MSVC') -Directory | Select-Object -First 1
# "Windows Kits" contains a space, which splits compiler and linker flags.
# A junction gives the same tree a path with no spaces.
$kitsLink = Join-Path $sdkRoot 'WinKits'
if (-not (Test-Path -LiteralPath $kitsLink)) {
    New-Item -ItemType Junction -Path $kitsLink -Target (Join-Path $sdkRoot 'Windows Kits') | Out-Null
}
$sdkVer = Get-ChildItem -Path (Join-Path $kitsLink '10\Include') -Directory | Select-Object -First 1
if (-not $vcVer -or -not $sdkVer) { throw 'Windows SDK splat is missing the CRT or SDK version directory' }
$sdkInclude = Join-Path $kitsLink "10\Include\$($sdkVer.Name)"
$sdkLib = Join-Path $kitsLink "10\Lib\$($sdkVer.Name)"
$winsysroot = ($sdkRoot -replace '\\', '/')
$include = @(
    (Join-Path $vcVer.FullName 'include'),
    (Join-Path $sdkInclude 'ucrt'),
    (Join-Path $sdkInclude 'shared'),
    (Join-Path $sdkInclude 'um'),
    (Join-Path $sdkInclude 'winrt')
) -join ';'
$lib = @(
    (Join-Path $vcVer.FullName 'lib\x64'),
    (Join-Path $sdkLib 'ucrt\x64'),
    (Join-Path $sdkLib 'um\x64')
) -join ';'
$libDirs = @(
    (Join-Path $vcVer.FullName 'lib\x64'),
    (Join-Path $sdkLib 'ucrt\x64'),
    (Join-Path $sdkLib 'um\x64')
)
# /winsysroot makes clang-cl ignore INCLUDE, and its SDK directory scan misses
# this layout. /imsvc adds each include directory explicitly.
$imsvc = ($include -split ';' | ForEach-Object { "/imsvc:$($_ -replace '\\', '/')" }) -join ' '
# clang-cl errors on C pointer mismatches that the verified MSVC build accepts.
$cflags = "--target=x86_64-pc-windows-msvc $imsvc /clang:-Wno-error=incompatible-pointer-types /clang:-Wno-error=int-conversion"
$nativeLink = ($libDirs | ForEach-Object { "-L native=$($_ -replace '\\', '/')" }) -join ' '
$rustflags = "-C linker-flavor=lld-link -C link-arg=/winsysroot:$winsysroot $nativeLink"
$clangCl = Join-Path $llvmRoot 'bin\clang-cl.exe'
$clangXx = Join-Path $llvmRoot 'bin\clang-cl.exe'
$llvmLib = Join-Path $llvmRoot 'bin\llvm-lib.exe'
$linker = Join-Path $llvmRoot 'bin\lld-link.exe'

Add-JobEnv 'CC' $clangCl
Add-JobEnv 'CXX' $clangXx
Add-JobEnv 'AR' $llvmLib
Add-JobEnv 'CC_x86_64_pc_windows_msvc' $clangCl
Add-JobEnv 'CXX_x86_64_pc_windows_msvc' $clangXx
Add-JobEnv 'AR_x86_64_pc_windows_msvc' $llvmLib
Add-JobEnv 'CFLAGS' $cflags
Add-JobEnv 'CXXFLAGS' $cflags
Add-JobEnv 'CFLAGS_x86_64_pc_windows_msvc' $cflags
Add-JobEnv 'CXXFLAGS_x86_64_pc_windows_msvc' $cflags
Add-JobEnv 'INCLUDE' $include
Add-JobEnv 'LIB' $lib
Add-JobEnv 'RUSTFLAGS' $rustflags
Add-JobEnv 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER' $linker
Add-JobEnv 'CMAKE_GENERATOR' 'Ninja'
Write-Host "cc: $clangCl"
Write-Host "winsysroot: $winsysroot"

# xwin provides headers and import libraries. The VC runtime DLLs are a separate
# package so the test binaries and clang do not need a host redistributable.
$rtDir = Join-Path $root 'vcruntime'
$rtDll = Join-Path $rtDir 'vcruntime140.dll'
if (-not (Test-Path -LiteralPath $rtDll)) {
    $rtArchive = Join-Path $root $pins.VC14_RUNTIME_FILE
    Get-PinnedFile "https://conda.anaconda.org/conda-forge/win-64/$($pins.VC14_RUNTIME_FILE)" $rtArchive $pins.VC14_RUNTIME_SHA256
    $zstdZip = Join-Path $root 'zstd-win64.zip'
    Get-PinnedFile "https://github.com/facebook/zstd/releases/download/v$($pins.ZSTD_VERSION)/zstd-v$($pins.ZSTD_VERSION)-win64.zip" $zstdZip $pins.ZSTD_WINDOWS_SHA256
    $zstdDir = Join-Path $root 'zstd'
    if (Test-Path -LiteralPath $zstdDir) { Remove-Item -LiteralPath $zstdDir -Recurse -Force }
    New-Item -ItemType Directory -Path $zstdDir | Out-Null
    tar.exe -xf $zstdZip -C $zstdDir
    if ($LASTEXITCODE -ne 0) { throw 'zstd extract failed' }
    $zstdExe = Get-ChildItem -Path $zstdDir -Filter 'zstd.exe' -Recurse | Select-Object -First 1
    if (-not $zstdExe) { throw 'zstd.exe was not in the pinned archive' }
    $stage = Join-Path $root 'vcruntime-stage'
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Path $stage | Out-Null
    $pkgZip = Join-Path $stage 'runtime.zip'
    Copy-Item -LiteralPath $rtArchive -Destination $pkgZip
    Expand-Archive -LiteralPath $pkgZip -DestinationPath $stage
    $pkgZst = Get-ChildItem -Path $stage -Filter 'pkg-*.tar.zst' | Select-Object -First 1
    if (-not $pkgZst) { throw 'VC runtime package has no payload archive' }
    $pkgTar = Join-Path $stage 'runtime.tar'
    & $zstdExe.FullName -d $pkgZst.FullName -o $pkgTar -f
    if ($LASTEXITCODE -ne 0) { throw 'VC runtime decompress failed' }
    if (Test-Path -LiteralPath $rtDir) { Remove-Item -LiteralPath $rtDir -Recurse -Force }
    New-Item -ItemType Directory -Path $rtDir | Out-Null
    tar.exe -xf $pkgTar -C $rtDir
    if ($LASTEXITCODE -ne 0) { throw 'VC runtime extract failed' }
    Remove-Item -LiteralPath $stage -Recurse -Force
}
if (-not (Test-Path -LiteralPath $rtDll)) { throw 'VC runtime package is missing vcruntime140.dll' }
Add-JobPath $rtDir
