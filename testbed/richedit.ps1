# WinForms RichTextBox test window on the tablet display. Writes its final
# text to the file given as $out when it closes after $s seconds.
param([int]$s = 20, [string]$out = "logs\richedit-final.txt")
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Dpi3 { [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
 [DllImport("kernel32.dll")] public static extern IntPtr GetConsoleWindow(); }
"@
[Dpi3]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
# Use up the process's "first ShowWindow" launch flag on the console, so the
# form below is shown normally even when this script is started hidden.
[Dpi3]::ShowWindow([Dpi3]::GetConsoleWindow(), 0) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form
$f.Text = "CorrectME RichEdit test"; $f.StartPosition = 'Manual'; $f.WindowState = 'Normal'
$f.Bounds = New-Object Drawing.Rectangle 2000, 650, 1200, 400
$r = New-Object Windows.Forms.RichTextBox
$r.Dock = 'Fill'; $r.Font = New-Object Drawing.Font('Segoe UI', 14)
$r.Text = "i went to the store yesterday , and i buyed some apples. It was realy fun. Your welcome to join."
$f.Controls.Add($r)
$t = New-Object Windows.Forms.Timer; $t.Interval = $s * 1000
$t.Add_Tick({ Set-Content -Path $out -Value $r.Text; $f.Close() }); $t.Start()
[Windows.Forms.Application]::Run($f)
