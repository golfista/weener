# Install weener into the Steam folder.
#   powershell -File tools\install.ps1 [-Build] [-CloseSteam] [-StartSteam] [-Dev]
# Adds exactly two things to the Steam folder: secur32.dll and the weener\ folder.
# tools\uninstall.ps1 removes exactly those, leaving the folder as it was.
param([switch]$Build, [switch]$CloseSteam, [switch]$StartSteam, [switch]$Dev)
$ErrorActionPreference = 'Stop'

$repo   = Split-Path $PSScriptRoot -Parent
$steam  = ((Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath) -replace '/', '\'
$out    = Join-Path $env:LOCALAPPDATA 'weener-build\target\release'
# A release zip: the binaries sit next to this script (with version.txt); no build, no repository.
$release = (Test-Path (Join-Path $PSScriptRoot 'secur32.dll')) -and (Test-Path (Join-Path $PSScriptRoot 'epicd.exe'))
if ($release) {
    if ($Build -or $Dev) { throw '-Build and -Dev are for a source checkout, not a release.' }
    $out = $PSScriptRoot
}
$dll    = Join-Path $steam 'secur32.dll'
$wdir   = Join-Path $steam 'weener'

function Test-WeenerDll($path) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $text  = [Text.Encoding]::ASCII.GetString($bytes)
    return $text.Contains('weener_loader_version')
}

function Stop-Steam {
    if (-not (Get-Process steam -ErrorAction SilentlyContinue)) { return }
    if (-not $CloseSteam) { throw 'Steam is running. Close it first, or pass -CloseSteam.' }
    Write-Host 'Closing Steam...'
    Start-Process (Join-Path $steam 'steam.exe') -ArgumentList '-shutdown'
    $deadline = (Get-Date).AddSeconds(90)
    # epicd exits about a second after Steam (its pipe closes); copying over it before that fails.
    while ((Get-Process steam, steamwebhelper, epicd -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    if (Get-Process steam, steamwebhelper -ErrorAction SilentlyContinue) { throw 'Steam did not exit within 90 seconds.' }
    if (Get-Process epicd -ErrorAction SilentlyContinue) { throw 'epicd did not exit within 90 seconds.' }
}

if ($Build) {
    $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'weener-build\target'
    Push-Location (Join-Path $repo 'ui')
    try { bun run build; if ($LASTEXITCODE) { throw 'UI build failed' } } finally { Pop-Location }
    Push-Location $repo
    try { cargo build --release --workspace; if ($LASTEXITCODE) { throw 'build failed' } } finally { Pop-Location }
}
foreach ($f in 'secur32.dll', 'epicd.exe') { if (-not (Test-Path (Join-Path $out $f))) { throw "$f not built; run with -Build" } }

if ((Test-Path $dll) -and -not (Test-WeenerDll $dll)) { throw "$dll exists and is not weener's. Refusing to overwrite it." }
if (Test-Path (Join-Path $steam 'wsock32.dll')) { Write-Host 'Millennium loader (wsock32.dll) found: weener shares Steam''s debugging pipe with it (M7, not yet tested with real Millennium; see weener\logs\loader.log).' }

Stop-Steam

New-Item -ItemType Directory -Force (Join-Path $wdir 'logs') | Out-Null
# The first M1 build used psapi.dll, which Windows never loads from the Steam folder; remove it if it is ours.
$legacyDll = Join-Path $steam 'psapi.dll'
if ((Test-Path $legacyDll) -and ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($legacyDll))).Contains('weener_loader_version')) { Remove-Item $legacyDll -Force; Write-Host "Removed legacy $legacyDll" }
Copy-Item (Join-Path $out 'secur32.dll') $dll -Force
Copy-Item (Join-Path $out 'epicd.exe') (Join-Path $wdir 'epicd.exe') -Force
Remove-Item (Join-Path $wdir 'epicd.old.exe') -Force -ErrorAction SilentlyContinue

# legendary (Epic backend), pinned version, verified against the release's published SHA-256.
$legVersion = '0.21.1'
$legSha256  = '6be77857dc0a6dd33ea7442ce8b5291944ec6da53757f81ca95b57ce794baf5b'
$legCache   = Join-Path $env:LOCALAPPDATA "weener-build\deps\legendary-$legVersion\legendary.exe"
if (-not (Test-Path $legCache)) {
    New-Item -ItemType Directory -Force (Split-Path $legCache) | Out-Null
    Invoke-WebRequest -UseBasicParsing "https://github.com/legendary-gl/legendary/releases/download/$legVersion/legendary_windows_x64.exe" -OutFile $legCache
}
if ((Get-FileHash $legCache -Algorithm SHA256).Hash.ToLower() -ne $legSha256) { Remove-Item $legCache -Force; throw 'legendary download failed its hash check' }
New-Item -ItemType Directory -Force (Join-Path $wdir 'legendary') | Out-Null
Copy-Item $legCache (Join-Path $wdir 'legendary\legendary.exe') -Force
if ($Dev) {
    New-Item -ItemType File -Force (Join-Path $wdir 'dev') | Out-Null
    # epicd watches this copy in dev mode; tools\dev-ui.ps1 updates it without restarting Steam.
    New-Item -ItemType Directory -Force (Join-Path $wdir 'ui') | Out-Null
    Copy-Item (Join-Path $repo 'ui\dist\weener.js') (Join-Path $wdir 'ui\weener.js') -Force
} else {
    Remove-Item (Join-Path $wdir 'dev') -ErrorAction SilentlyContinue
    Remove-Item (Join-Path $wdir 'ui') -Recurse -ErrorAction SilentlyContinue
}

$manifest = [ordered]@{
    version     = if ($release) { (Get-Content (Join-Path $PSScriptRoot 'version.txt') -TotalCount 1).Trim() } else { (Get-Content (Join-Path $repo 'Cargo.toml') | Select-String '^version = "(.+)"').Matches[0].Groups[1].Value }
    installedAt = (Get-Date).ToString('o')
    files       = @($dll, (Join-Path $wdir 'epicd.exe'))
    dllSha256   = (Get-FileHash $dll -Algorithm SHA256).Hash
}
$manifest | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $wdir 'install.json')
Write-Host "Installed weener $($manifest.version) into $steam"

# Steam is closed: Fortnite, Unreal Editor for Fortnite, Rocket League and Fall Guys go into Steam's
# shortcuts with their shared ids now, so they never wait for a Steam restart (epicd seed.rs).
# epicd has no console: wait for it explicitly and read its output from a file. Starting Steam
# while it still writes made Steam overwrite one account's shortcuts.vdf (second-PC tester).
$seedOut = Join-Path $env:TEMP 'weener-seed.txt'
Start-Process -FilePath (Join-Path $wdir 'epicd.exe') -ArgumentList @('seed-shortcuts', "`"$steam`"") -Wait -NoNewWindow -RedirectStandardOutput $seedOut
$seed = (Get-Content $seedOut -ErrorAction SilentlyContinue) -join ' '
Remove-Item $seedOut -ErrorAction SilentlyContinue
Write-Host "Starter games: $seed"

if ($StartSteam) { Start-Process (Join-Path $steam 'steam.exe'); Write-Host 'Steam started.' }
