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
# Epic games weener put in Windows (epicd winapps.rs): Installed apps entries, its Start menu
# shortcuts, and the Epic Games Launcher's entries it hid shown again.
$u = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
Get-ChildItem $u -ErrorAction SilentlyContinue | ForEach-Object { $p = Get-ItemProperty $_.PSPath; if ($p.WeenerAppName) { Remove-Item $_.PSPath -Recurse -Force } elseif ($p.WeenerHid -eq 1) { Remove-ItemProperty $_.PSPath -Name SystemComponent, WeenerHid -ErrorAction SilentlyContinue } }
Get-ChildItem -LiteralPath (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Steam') -Filter *.url -ErrorAction SilentlyContinue | Where-Object { (Get-Content -LiteralPath $_.FullName -ErrorAction SilentlyContinue) -contains '[weener]' } | Remove-Item -Force
Remove-Item (Join-Path $wdir 'data\winapps.json') -ErrorAction SilentlyContinue
# An install for everyone (weener's installer): its service, its folder and the entries for every user
# (administrator rights needed; without them it says what's left).
if ((Get-Service weenerapps -ErrorAction SilentlyContinue) -or (Test-Path HKLM:\SOFTWARE\weener)) {
    sc.exe stop weenerapps | Out-Null; sc.exe delete weenerapps | Out-Null
    Remove-Item (Join-Path $env:ProgramW6432 'weener') -Recurse -Force -ErrorAction SilentlyContinue
    Get-ChildItem 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue | Where-Object { (Get-ItemProperty $_.PSPath).WeenerAppName } | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\weener', 'HKLM:\SOFTWARE\weener' -Recurse -Force -ErrorAction SilentlyContinue
    if ((Get-Service weenerapps -ErrorAction SilentlyContinue) -or (Test-Path HKLM:\SOFTWARE\weener)) { Write-Warning "weener's service for everyone is still installed: run this as administrator to remove it" }
}
$left = @($dll, $wdir) | Where-Object { Test-Path $_ }
if ($left) { throw "Still present: $($left -join ', ')" }
Write-Host 'weener is fully removed.'
if ($StartSteam) { Start-Process (Join-Path $steam 'steam.exe') }
