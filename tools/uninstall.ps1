# Remove weener from the Steam folder: deletes secur32.dll (only if it is weener's) and weener\.
#   powershell -File tools\uninstall.ps1 [-CloseSteam] [-StartSteam] [-KeepLogs]
param([switch]$CloseSteam, [switch]$StartSteam, [switch]$KeepLogs)
$ErrorActionPreference = 'Stop'

$steam = ((Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath) -replace '/', '\'
$dll   = Join-Path $steam 'secur32.dll'
$wdir  = Join-Path $steam 'weener'

if (Get-Process steam -ErrorAction SilentlyContinue) {
    if (-not $CloseSteam) { throw 'Steam is running. Close it first, or pass -CloseSteam.' }
    Start-Process (Join-Path $steam 'steam.exe') -ArgumentList '-shutdown'
    $deadline = (Get-Date).AddSeconds(90)
    while ((Get-Process steam, steamwebhelper -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    if (Get-Process steam, steamwebhelper -ErrorAction SilentlyContinue) { throw 'Steam did not exit within 90 seconds.' }
}
Get-Process epicd -ErrorAction SilentlyContinue | Stop-Process -Force
# The first M1 build used psapi.dll, which Windows never loads from the Steam folder; remove it if it is ours.
$legacyDll = Join-Path $steam 'psapi.dll'
if ((Test-Path $legacyDll) -and ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($legacyDll))).Contains('weener_loader_version')) { Remove-Item $legacyDll -Force; Write-Host "Removed legacy $legacyDll" }

if (Test-Path $dll) {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($dll))
    if ($text.Contains('weener_loader_version')) { Remove-Item $dll -Force; Write-Host "Removed $dll" }
    else { Write-Warning "$dll is not weener's; left untouched." }
}
if (Test-Path $wdir) {
    if ($KeepLogs -and (Test-Path (Join-Path $wdir 'logs'))) {
        $keep = Join-Path $env:LOCALAPPDATA ('weener-logs-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
        Copy-Item (Join-Path $wdir 'logs') $keep -Recurse
        Write-Host "Logs kept in $keep"
    }
    Remove-Item $wdir -Recurse -Force
    Write-Host "Removed $wdir"
}
# Epic launcher links (com.epicgames.launcher://) go back to the Epic Games Launcher: weener's
# per-user handler is removed only if it is weener's (epicd uri).
$linkKey = 'HKCU:\Software\Classes\com.epicgames.launcher'
$linkCmd = (Get-ItemProperty "$linkKey\shell\open\command" -ErrorAction SilentlyContinue).'(default)'
if ($linkCmd -and $linkCmd -like '*epicd.exe*uri*') { Remove-Item $linkKey -Recurse -Force; Write-Host 'Epic launcher links handed back to the Epic Games Launcher' }
$left = @($dll, $wdir) | Where-Object { Test-Path $_ }
if ($left) { throw "Still present: $($left -join ', ')" }
Write-Host 'weener is fully removed.'
if ($StartSteam) { Start-Process (Join-Path $steam 'steam.exe') }
