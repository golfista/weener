# Rebuild epicd and hot-swap it into a running Steam (no Steam restart).
# The loader's watchdog restarts epicd on the same private pipe when the old one exits.
#   powershell -File tools\dev-epicd.ps1
$ErrorActionPreference = 'Stop'
$repo  = Split-Path $PSScriptRoot -Parent
$steam = ((Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath) -replace '/', '\'
$wdir  = Join-Path $steam 'weener'

$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'weener-build\target'
Push-Location $repo
try { cargo build --release -p epicd; if ($LASTEXITCODE) { throw 'epicd build failed' } } finally { Pop-Location }

$exe = Join-Path $wdir 'epicd.exe'
$old = Join-Path $wdir 'epicd.old.exe'
Remove-Item $old -Force -ErrorAction SilentlyContinue
# Older copies a game launcher still runs from (`epicd launch`) can't be removed: leftovers from
# earlier swaps go when they're free, and a busy epicd.old.exe makes this swap use a unique name.
Get-ChildItem $wdir -Filter 'epicd.old-*.exe' -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue }
$oldName = if (Test-Path $old) { "epicd.old-$([DateTime]::Now.Ticks).exe" } else { 'epicd.old.exe' }
if (Test-Path $exe) { Rename-Item $exe $oldName }      # a running exe can be renamed
Copy-Item (Join-Path $env:CARGO_TARGET_DIR 'release\epicd.exe') $exe -Force
# Ask the running daemon to exit: it watches weener\dev-restart. That works even when Steam, and so
# epicd, runs as administrator, where this script can't stop it (and can't read its command line).
# Game launchers (`epicd launch`) keep running. Older builds don't watch the file: they are stopped
# the old way (only the daemon has --cdp-read) after ten seconds.
$flag = Join-Path $wdir 'dev-restart'
Set-Content -Path $flag -Value ''

$exited = $false
for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 500
    if (-not (Test-Path $flag)) { $exited = $true; break }   # the daemon took the request
}
if (-not $exited) {
    Remove-Item $flag -ErrorAction SilentlyContinue
    Get-CimInstance Win32_Process -Filter "Name='epicd.exe' OR Name='epicd.old.exe'" | Where-Object { $_.CommandLine -match '--cdp-read' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
}
Write-Host 'epicd swapped; the loader restarts it in a moment.'
