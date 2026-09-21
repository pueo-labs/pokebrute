param([switch]$Headless)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $projectRoot
try {
    $cmakeArguments = @('-S', 'native', '-B', 'build/native', '-G', 'Visual Studio 17 2022', '-A', 'x64')
    $cachedSource = Join-Path $projectRoot '.local/upstream/mgba'
    if (Test-Path -LiteralPath $cachedSource) { $cmakeArguments += "-DMGBA_SOURCE_DIR=$cachedSource" }
    & cmake @cmakeArguments
    if ($LASTEXITCODE -ne 0) { throw 'Native configuration failed' }
    & cmake --build build/native --config Release --parallel
    if ($LASTEXITCODE -ne 0) { throw 'Native build failed' }
    $cargoArguments = @('build', '--locked', '--release')
    if (-not $Headless) { $cargoArguments += @('--features', 'desktop') }
    & cargo @cargoArguments
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
    Write-Output 'Built target/release/pokebrute.exe and build/native/Release/pokebrute_runtime.dll'
} finally { Pop-Location }
