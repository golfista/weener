# Stand-in test for M7: weener and Millennium sharing Steam's debugging pipe (Windows).
# Uses the real loader (secur32.dll) and the real epicd in a scratch folder; a fake steam.exe
# adds a hook that does what Millennium's does, and a stand-in steamwebhelper.exe answers CDP.
# Never touches the real Steam folder.
#   powershell -File tools\test-coexist.ps1                   (weener's hook inside Millennium's)
#   powershell -File tools\test-coexist.ps1 -MillenniumFirst  (weener's hook runs first)
#   powershell -File tools\test-coexist.ps1 -FilesOnly        (Millennium's files, no hook)
param([switch]$MillenniumFirst, [switch]$FilesOnly)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'weener-build\target'
Push-Location $repo
try { cargo build --release -p weener-loader -p epicd -p weener-coexist-test; if ($LASTEXITCODE) { throw 'build failed' } } finally { Pop-Location }
$bin = Join-Path $env:CARGO_TARGET_DIR 'release'
$t = Join-Path ([IO.Path]::GetTempPath()) ("weener-coexist-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force "$t\weener\logs", "$t\millennium\lib" | Out-Null
Copy-Item "$bin\steam.exe", "$bin\steamwebhelper.exe", "$bin\secur32.dll" $t
Copy-Item "$bin\epicd.exe" "$t\weener\"
Set-Content "$t\millennium\lib\millennium.dll" 'stand-in' -Encoding ascii
if ($MillenniumFirst) { & "$t\steam.exe" --millennium-first } elseif ($FilesOnly) { & "$t\steam.exe" --files-only } else { & "$t\steam.exe" }
$code = $LASTEXITCODE
Write-Host "== loader log"; Get-Content "$t\weener\logs\loader.log" -ErrorAction SilentlyContinue
Write-Host "== epicd log (first lines)"; Get-Content "$t\weener\logs\epicd.log" -TotalCount 6 -ErrorAction SilentlyContinue
Get-Process epicd -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$t*" } | Stop-Process -Force
Start-Sleep -Milliseconds 500
Remove-Item -Recurse -Force $t -ErrorAction SilentlyContinue
exit $code
