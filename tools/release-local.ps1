# Builds a signed release locally, the same steps as .github/workflows/release.yml, with the build
# PC's folder paths rewritten so no user name ends up inside the programs (Rust: --remap-path-prefix,
# C code such as aws-lc: /d1trimfile). Signs with the key in %USERPROFILE%\weener-release-key\private.pem.
#   powershell -File tools\release-local.ps1 0.10.0-alpha
# Output: %LOCALAPPDATA%\weener-build\release-out (the three release files). Upload them with
#   gh release upload v<version> -R golfista/weener --clobber <the three files>
param([Parameter(Mandatory)] [string] $Version, [switch] $NoAuthenticode)
$ErrorActionPreference = 'Continue'
$ws = (Resolve-Path "$PSScriptRoot\..").Path
$target = Join-Path $env:LOCALAPPDATA 'weener-build\release-target'
$out = Join-Path $env:LOCALAPPDATA 'weener-build\release-out'
Set-Location $ws
$sep = [char]0x1f
$env:CARGO_TARGET_DIR = $target
$env:CFLAGS = "/d1trimfile:$env:USERPROFILE\.cargo\registry\src\"
$env:CXXFLAGS = $env:CFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
  "--remap-path-prefix=$env:USERPROFILE\.cargo=cargo",
  "--remap-path-prefix=$env:USERPROFILE\.rustup=rustup",
  "--remap-path-prefix=$ws=weener",
  "--remap-path-prefix=$target=target"
) -join $sep

Push-Location ui; bun run build; if ($LASTEXITCODE) { throw 'ui build' }; Pop-Location
cargo build --release -p weener-loader -p epicd -p weener-apps
if ($LASTEXITCODE) { throw 'cargo build' }
# Windows code signing (Azure Artifact Signing, tools\authenticode.ps1) before anything hashes the
# files (update.json's SHA-256s) or embeds them (the full installer). -NoAuthenticode skips it. This
# script is only for public releases: dev builds (dev-epicd.ps1, dev-ui.ps1, install.ps1 -Build) are
# never signed (user, 2026-12-14: "unsigned dev builds but signed public releases"; one signing
# identity and SmartScreen reputation is shared with the user's other apps).
if (-not $NoAuthenticode) {
  . "$PSScriptRoot\authenticode.ps1"
  Invoke-Authenticode "$target\release\secur32.dll" "$target\release\epicd.exe" "$target\release\weener-apps.exe"
}

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory $out | Out-Null
$env:WEENER_UPDATE_KEY = [IO.File]::ReadAllText("$env:USERPROFILE\weener-release-key\private.pem")
node tools/sign-update.mjs $Version $out "$target\release\secur32.dll" "$target\release\epicd.exe"
$code = $LASTEXITCODE
Remove-Item Env:\WEENER_UPDATE_KEY
if ($code) { throw 'sign' }

$pkg = "$out\weener-$Version-windows"
New-Item -ItemType Directory -Force $pkg | Out-Null
Copy-Item "$target\release\secur32.dll", "$target\release\epicd.exe", "$out\update.json", "$out\update.json.sig", tools\install.ps1, tools\uninstall.ps1, LICENSE, NOTICE, README.md $pkg
Copy-Item "tools\release\Install weener.cmd", "tools\release\Uninstall weener.cmd" $pkg
Set-Content -Encoding ascii "$pkg\version.txt" $Version
Compress-Archive -Path "$pkg\*" -DestinationPath "$out\weener-$Version-windows.zip"

$env:WEENER_BIN_DIR = "$target\release"
# The full installer (weener's files inside): weener-<version>-setup.exe.
cargo build --release -p weener-setup
if ($LASTEXITCODE) { throw 'setup build' }
Copy-Item "$target\release\weener-setup.exe" "$out\weener-$Version-setup.exe"
# The light web installer (user, 2026-12-12: "the installer should be light"): weener-setup.exe
# downloads the newest release's full installer, checks GitHub's SHA-256 and starts it.
cargo build --release -p weener-setup --features web
if ($LASTEXITCODE) { throw 'web setup build' }
Copy-Item "$target\release\weener-setup.exe" "$out\weener-setup.exe"
if (-not $NoAuthenticode) { Invoke-Authenticode "$out\weener-$Version-setup.exe" "$out\weener-setup.exe" }
Get-ChildItem $out -File | Select-Object Name, Length


