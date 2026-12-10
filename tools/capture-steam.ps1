# Bring the Steam main window forward, optionally navigate it, and capture just that window.
#   powershell -File tools\capture-steam.ps1 -Nav "steam://nav/downloads" -Out tools\captures\downloads.png
param(
    [string]$Nav = '',
    [string]$Out = (Join-Path $PSScriptRoot 'captures\steam.png'),
    [int]$Wait = 2500,
    [string]$Title = 'Steam'
)
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
public delegate bool EnumProc(IntPtr h, IntPtr l);
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
public struct RECT { public int Left, Top, Right, Bottom; }
'@
[void][W.U]::SetProcessDPIAware()

if ($Nav) { Start-Process $Nav; Start-Sleep -Milliseconds $Wait }

$pids = @(Get-Process steamwebhelper -ErrorAction SilentlyContinue | ForEach-Object Id)
$best = [IntPtr]::Zero; $bestArea = 0
$cb = [W.U+EnumProc]{
    param($h, $l)
    if (-not [W.U]::IsWindowVisible($h)) { return $true }
    $procId = 0; [void][W.U]::GetWindowThreadProcessId($h, [ref]$procId)
    if ($pids -notcontains [int]$procId) { return $true }
    $sb = New-Object System.Text.StringBuilder 256; [void][W.U]::GetWindowText($h, $sb, 256)
    if ($sb.ToString() -ne $Title) { return $true }
    $r = New-Object W.U+RECT; [void][W.U]::GetWindowRect($h, [ref]$r)
    $a = ($r.Right - $r.Left) * ($r.Bottom - $r.Top)
    if ($a -gt $script:bestArea) { $script:bestArea = $a; $script:best = $h }
    return $true
}
[void][W.U]::EnumWindows($cb, [IntPtr]::Zero)
if ($best -eq [IntPtr]::Zero) { throw "No visible '$Title' window owned by steamwebhelper" }

[void][W.U]::ShowWindow($best, 9)   # SW_RESTORE if minimized
[void][W.U]::SetForegroundWindow($best)
Start-Sleep -Milliseconds 600
$r = New-Object W.U+RECT; [void][W.U]::GetWindowRect($best, [ref]$r)
$w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
$bmp = New-Object System.Drawing.Bitmap -ArgumentList $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size)
New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"$w x $h at ($($r.Left),$($r.Top)) -> $Out"
