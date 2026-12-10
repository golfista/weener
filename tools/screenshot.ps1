# Capture all monitors (or one) to a PNG, downscaled so it is readable as an image.
#   powershell -File tools\screenshot.ps1                 -> all monitors
#   powershell -File tools\screenshot.ps1 -Monitor 0      -> primary monitor only
#   powershell -File tools\screenshot.ps1 -Out path.png -Width 2400
param(
    [int]$Monitor = -1,
    [int]$Width = 1800,
    [string]$Out = (Join-Path $PSScriptRoot 'captures\screen.png')
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace W -Name D -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][W.D]::SetProcessDPIAware()

$screens = [System.Windows.Forms.Screen]::AllScreens | Sort-Object { -not $_.Primary }
$b = if ($Monitor -ge 0) { $screens[$Monitor].Bounds } else { [System.Windows.Forms.SystemInformation]::VirtualScreen }

$bmp = New-Object System.Drawing.Bitmap -ArgumentList $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)

$w = [Math]::Min($Width, $b.Width)
$h = [int]($b.Height * $w / $b.Width)
$small = New-Object System.Drawing.Bitmap -ArgumentList $w, $h
$g2 = [System.Drawing.Graphics]::FromImage($small)
$g2.InterpolationMode = 'HighQualityBicubic'
$g2.DrawImage($bmp, 0, 0, $w, $h)

New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
$small.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"$($b.Width)x$($b.Height) @ ($($b.Left),$($b.Top)) -> $Out"
