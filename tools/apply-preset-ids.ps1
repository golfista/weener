# Applies weener's preset shortcut ids (CLAUDE.md §10) to this PC. Ask the user first.
#   powershell -File tools\apply-preset-ids.ps1 [-AccountId <steam account id>] [-StartSteam]
# 1. dry run, 2. close Steam (waits for it to exit), 3. move ids + art + collections + screenshots
# (every changed file is copied to weener\data\backup-presetids-<time> first), 4. optionally start Steam.
param([string]$AccountId, [switch]$StartSteam)
$ErrorActionPreference = 'Stop'
$steam = (Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath -replace '/', '\'
$epicd = Join-Path $steam 'weener\epicd.exe'
$data = Join-Path $steam 'weener\data'
& $epicd preset-ids $steam
if (-not $AccountId) {
  $AccountId = (Get-ChildItem (Join-Path $steam 'userdata') -Directory | Sort-Object { (Get-Item (Join-Path $_.FullName 'config\shortcuts.vdf') -ErrorAction SilentlyContinue).Length } -Descending | Select-Object -First 1).Name
}
$acct = Join-Path $steam "userdata\$AccountId"
Write-Host "Closing Steam to apply preset ids for account $AccountId..."
Start-Process (Join-Path $steam 'steam.exe') '-shutdown'
$deadline = (Get-Date).AddSeconds(90)
while ((Get-Process steam -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
if (Get-Process steam -ErrorAction SilentlyContinue) { throw 'Steam did not close; nothing was changed.' }
$backup = Join-Path $data ("backup-presetids-" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
# a copy of epicd outside the Steam folder runs the move (Steam's copy is fine too: Steam is closed)
& $epicd preset-ids-apply $acct $data $backup
Write-Host "Backup: $backup"
if ($StartSteam) { Start-Process (Join-Path $steam 'steam.exe') }
