# Click at physical screen coordinates (multi-monitor virtual-desktop coords).
#   powershell -File tools\click.ps1 -X 1270 -Y 1348 [-Right] [-Double]
param([int]$X, [int]$Y, [switch]$Right, [switch]$Double)
Add-Type -Namespace W -Name M -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
'@
[void][W.M]::SetProcessDPIAware()
[void][W.M]::SetCursorPos($X, $Y)
Start-Sleep -Milliseconds 80
$down = if ($Right) { 0x0008 } else { 0x0002 }
$up   = if ($Right) { 0x0010 } else { 0x0004 }
$n = if ($Double) { 2 } else { 1 }
for ($i = 0; $i -lt $n; $i++) {
    [W.M]::mouse_event($down, 0, 0, 0, [IntPtr]::Zero)
    [W.M]::mouse_event($up, 0, 0, 0, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 60
}
"clicked ($X,$Y)"
