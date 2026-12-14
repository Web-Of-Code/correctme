# Topmost box over part of the test field (physical px): cover.ps1 x y w h seconds
param([int]$x,[int]$y,[int]$w,[int]$h,[int]$s)
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Dpi2 { [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v); }
"@
[Dpi2]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form
$f.FormBorderStyle = 'None'; $f.StartPosition = 'Manual'; $f.TopMost = $true; $f.ShowInTaskbar = $false
$f.BackColor = [Drawing.Color]::LightSteelBlue
$f.Bounds = New-Object Drawing.Rectangle $x, $y, $w, $h
$t = New-Object Windows.Forms.Timer; $t.Interval = $s * 1000; $t.Add_Tick({ $f.Close() }); $t.Start()
[Windows.Forms.Application]::Run($f)
