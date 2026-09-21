param(
    [string]$Rom,
    [string]$Save,
    [string]$Session
)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$application = Join-Path $projectRoot 'target/release/pokebrute.exe'
$backend = Join-Path $projectRoot 'build/native/Release/pokebrute_runtime.dll'
if (-not (Test-Path -LiteralPath $application) -or -not (Test-Path -LiteralPath $backend)) {
    throw 'Run scripts/build.ps1 first.'
}
if ($Session -and ($Rom -or $Save)) { throw 'Choose an existing session or a ROM/save pair.' }
if (-not $Session) {
    if (-not $Rom -or -not $Save) { throw 'Provide -Rom and -Save, or -Session.' }
    $Session = & $application prepare --rom $Rom --save $Save --sessions (Join-Path $projectRoot '.local/sessions')
    if ($LASTEXITCODE -ne 0) { throw 'Session import failed' }
    Write-Output "Session: $Session"
}
& $application play --session $Session --backend $backend
if ($LASTEXITCODE -ne 0) { throw 'The session stopped with an error.' }
