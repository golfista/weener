# Send one raw CDP message to Steam through epicd's dev pipe (needs `install.ps1 -Dev`).
#   powershell -File tools\cdp.ps1 -Method Target.getTargets
#   powershell -File tools\cdp.ps1 -Method Runtime.evaluate -Params '{"expression":"1+1"}' -Session <id>
#   powershell -File tools\cdp.ps1 -Eval "document.title"            # evaluates in SharedJSContext
#   powershell -File tools\cdp.ps1 -Eval "navigator.userAgent" -TargetUrl https://www.epicgames.com   # another page
#   powershell -File tools\cdp.ps1 -EvalFile script.js                 # longer scripts (no shell quoting issues)
#   powershell -File tools\cdp.ps1 -TargetTitle "Steam Big Picture Mode" -ScreenshotOut shot.png [-EvalFile prep.js]
#       renders a Steam window's page to a PNG (works when the window is covered or idle)
param([string]$Method, [string]$Params = '{}', [string]$Session, [string]$Eval, [string]$EvalFile, [string]$TargetUrl, [string]$TargetTitle, [string]$ScreenshotOut, [int]$TimeoutMs = 30000)
$ErrorActionPreference = 'Stop'

function Invoke-Cdp([hashtable]$msg) {
    $pipe = New-Object IO.Pipes.NamedPipeClientStream('.', 'weener-dev', [IO.Pipes.PipeDirection]::InOut)
    $pipe.Connect($TimeoutMs)
    $w = New-Object IO.StreamWriter($pipe, (New-Object Text.UTF8Encoding($false))); $w.AutoFlush = $true
    $r = New-Object IO.StreamReader($pipe, [Text.Encoding]::UTF8)
    $w.WriteLine(($msg | ConvertTo-Json -Depth 20 -Compress))
    $line = $r.ReadLine(); $pipe.Dispose()
    return $line
}

if ($EvalFile) { $Eval = [IO.File]::ReadAllText((Resolve-Path $EvalFile).Path, (New-Object Text.UTF8Encoding($false))) }
if ($Eval -or $ScreenshotOut -or ($Method -and ($TargetTitle -or $TargetUrl))) {
    $targets = (Invoke-Cdp @{ method = 'Target.getTargets'; params = @{} }) | ConvertFrom-Json
    $t = if ($TargetUrl) { $targets.result.targetInfos | Where-Object { $_.url -like "$TargetUrl*" } | Select-Object -First 1 }
         elseif ($TargetTitle) { $targets.result.targetInfos | Where-Object title -eq $TargetTitle | Select-Object -First 1 }
         else { $targets.result.targetInfos | Where-Object title -eq 'SharedJSContext' | Select-Object -First 1 }
    if (-not $t) { throw "no target matching $TargetUrl" }
    $att = (Invoke-Cdp @{ method = 'Target.attachToTarget'; params = @{ targetId = $t.targetId; flatten = $true } }) | ConvertFrom-Json
    $sid = $att.result.sessionId
    $res = if ($Eval) { Invoke-Cdp @{ method = 'Runtime.evaluate'; params = @{ expression = $Eval; returnByValue = $true; awaitPromise = $true }; sessionId = $sid } } elseif ($Method) { Invoke-Cdp @{ method = $Method; params = ($Params | ConvertFrom-Json); sessionId = $sid } }
    if ($ScreenshotOut) {
        $shot = (Invoke-Cdp @{ method = 'Page.captureScreenshot'; params = @{ format = 'png' }; sessionId = $sid }) | ConvertFrom-Json
        if ($shot.result.data) { [IO.File]::WriteAllBytes([IO.Path]::GetFullPath($ScreenshotOut), [Convert]::FromBase64String($shot.result.data)); "saved $ScreenshotOut" } else { "screenshot failed" }
    }
    [void](Invoke-Cdp @{ method = 'Target.detachFromTarget'; params = @{ sessionId = $sid } })
    $res
    return
}
$m = @{ method = $Method; params = ($Params | ConvertFrom-Json) }
if ($Session) { $m.sessionId = $Session }
Invoke-Cdp $m
