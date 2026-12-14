# Screenshot a physical-pixel region: shot.ps1 x y w h out.png
param([int]$x,[int]$y,[int]$w,[int]$h,[string]$out)
Add-Type @'
using System; using System.Runtime.InteropServices;
public class Dpi { [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v); }
'@
[Dpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
if ($w -eq 0) { [System.Windows.Forms.Screen]::AllScreens | ForEach-Object { "{0} {1}" -f $_.DeviceName, $_.Bounds }; exit }
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($x, $y, 0, 0, $bmp.Size)
$bmp.Save($out); $g.Dispose(); $bmp.Dispose()
