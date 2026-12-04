# Layout check for the gpui window: starts it with --preview (nothing is
# sent to the service, no driver, no probes), saves a picture of one
# screen and closes the window.
#
#   powershell -ExecutionPolicy Bypass -File scripts\gpui_shot.ps1 -Page collector -Out C:\Temp\collector.png
#
# -Height above the screen height is cut by Windows to the screen height;
# -Wheel N scrolls the page down by N wheel notches before the picture.
param(
    [string]$Exe = 'C:\Temp\zapret2-gpui-target\debug\zapret2-gpui.exe',
    [string]$Page = 'home',
    [Parameter(Mandatory = $true)][string]$Out,
    [int]$Width = 1160,
    [int]$Height = 780,
    [int]$Wheel = 0,
    [int]$Wait = 6,
    # Inner tab of the screen (--tab); -1 = the default one.
    [int]$Tab = -1
)

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Shot {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][Shot]::SetProcessDPIAware()

$launchArgs = @('--preview', '--page', $Page)
if ($Tab -ge 0) { $launchArgs += @('--tab', "$Tab") }
$proc = Start-Process -FilePath $Exe -ArgumentList $launchArgs -PassThru
try {
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 60 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 500
        $proc.Refresh()
        $hwnd = $proc.MainWindowHandle
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'window not found' }
    # SWP_NOZORDER | SWP_NOACTIVATE
    [void][Shot]::SetWindowPos($hwnd, [IntPtr]::Zero, 40, 20, $Width, $Height, 0x0014)
    Start-Sleep -Seconds $Wait
    if ($Wheel -ne 0) {
        $rect = New-Object Shot+RECT
        [void][Shot]::GetWindowRect($hwnd, [ref]$rect)
        $x = $rect.Left + 700
        $y = $rect.Top + 400
        $lparam = [IntPtr](($y -shl 16) -bor ($x -band 0xffff))
        for ($n = 0; $n -lt [Math]::Abs($Wheel); $n++) {
            $delta = if ($Wheel -gt 0) { -120 } else { 120 }
            $wparam = [IntPtr]([int64]($delta * 65536))
            [void][Shot]::PostMessage($hwnd, 0x020A, $wparam, $lparam)
            Start-Sleep -Milliseconds 60
        }
        Start-Sleep -Seconds 1
    }
    $rect = New-Object Shot+RECT
    [void][Shot]::GetWindowRect($hwnd, [ref]$rect)
    $w = $rect.Right - $rect.Left
    $h = $rect.Bottom - $rect.Top
    $bitmap = New-Object System.Drawing.Bitmap $w, $h
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $hdc = $graphics.GetHdc()
    # PW_RENDERFULLCONTENT
    [void][Shot]::PrintWindow($hwnd, $hdc, 2)
    $graphics.ReleaseHdc($hdc)
    $graphics.Dispose()
    $bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    Write-Output "saved $Out ${w}x${h}"
}
finally {
    if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
}
