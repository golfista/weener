# Windows code signing (Authenticode) with Azure Artifact Signing (set up 2026-12-14: account "cantv",
# East US, certificate profile "public", Public Trust; the publisher Windows shows is the validated identity).
# Dot-source it, then: Invoke-Authenticode <files...>. Needs, on the build PC:
#   %LOCALAPPDATA%\weener-build\artifact-signing\client\bin\x64\Azure.CodeSigning.Dlib.dll
#     (NuGet Microsoft.ArtifactSigning.Client, unzipped into ...\client)
#   %LOCALAPPDATA%\weener-build\artifact-signing\metadata.json (Endpoint, CodeSigningAccountName,
#     CertificateProfileName; every credential but AzureCliCredential excluded)
#   the Windows SDK's signtool.exe (10.0.2261.755 or newer), .NET 8 runtime, Azure CLI signed in (az login)
# Files are signed in place, SHA-256, timestamped by Microsoft. Sign before anything hashes or embeds them.
$script:AsDir = Join-Path $env:LOCALAPPDATA 'weener-build\artifact-signing'

function Get-SignTool {
    $found = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe" -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
    if (-not $found) { throw 'signtool.exe not found (install the Windows SDK)' }
    $found.FullName
}

function Invoke-Authenticode {
    param([Parameter(Mandatory, ValueFromRemainingArguments)] [string[]] $Files)
    $dlib = Join-Path $script:AsDir 'client\bin\x64\Azure.CodeSigning.Dlib.dll'
    $meta = Join-Path $script:AsDir 'metadata.json'
    foreach ($need in $dlib, $meta) { if (-not (Test-Path $need)) { throw "code signing: missing $need (see tools\authenticode.ps1)" } }
    $az = "$env:ProgramFiles\Microsoft SDKs\Azure\CLI2\wbin"
    if ((Test-Path $az) -and ($env:PATH -notlike "*$az*")) { $env:PATH = "$az;$env:PATH" }
    $signtool = Get-SignTool
    & $signtool sign /fd SHA256 /tr 'http://timestamp.acs.microsoft.com' /td SHA256 /dlib $dlib /dmdf $meta @Files
    if ($LASTEXITCODE) { throw "code signing failed (exit $LASTEXITCODE; signed in? az login)" }
    foreach ($f in $Files) {
        $s = Get-AuthenticodeSignature $f
        if ($s.Status -ne 'Valid') { throw "code signing: $f is $($s.Status) after signing" }
        Write-Host "signed: $(Split-Path $f -Leaf) ($($s.SignerCertificate.GetNameInfo('SimpleName', $false)))"
    }
}
