# Rebuild the UI bundle and hot-swap it into a running Steam (dev installs only).
# epicd notices the new weener\ui\weener.js and reloads Steam's UI; Steam itself keeps running.
#   powershell -File tools\dev-ui.ps1
$ErrorActionPreference = 'Stop'
$repo  = Split-Path $PSScriptRoot -Parent
$steam = ((Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath) -replace '/', '\'
$dest  = Join-Path $steam 'weener\ui\weener.js'
if (-not (Test-Path (Join-Path $steam 'weener\dev'))) { throw 'Not a dev install. Run tools\install.ps1 -Dev first.' }

Push-Location (Join-Path $repo 'ui')
try { bun run build; if ($LASTEXITCODE) { throw 'UI build failed' } } finally { Pop-Location }
Copy-Item (Join-Path $repo 'ui\dist\weener.js') $dest -Force
Write-Host "UI bundle updated; Steam's UI will reload in a moment."
