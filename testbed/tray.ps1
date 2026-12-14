# Drive the running CorrectME tray without the mouse.
#   tray.ps1 menu X Y      open the tray menu at screen pixel X,Y
#   tray.ps1 close         close an open menu (Escape)
#   tray.ps1 cmd ID        run a menu command (101 pause, 102 toggle app,
#                          103 edit dictionary, 104 autostart, 105 quit,
#                          200+i turn app i back on)
#   tray.ps1 icon          list notification-area buttons named CorrectME
param([string]$op, [int]$a = 0, [int]$b = 0)
Add-Type @'
using System; using System.Runtime.InteropServices;
public class Tray {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
}
'@
[Tray]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$WM_APP_TRAY = 0x8002; $WM_CONTEXTMENU = 0x007B; $WM_COMMAND = 0x0111; $WM_KEYDOWN = 0x0100
switch ($op) {
  'menu' {
    $h = [Tray]::FindWindowW('CorrectME.Tray', [NullString]::Value)
    if ($h -eq [IntPtr]::Zero) { 'no tray window'; exit 1 }
    $wp = [IntPtr](($b -shl 16) -bor ($a -band 0xffff))
    [Tray]::PostMessageW($h, $WM_APP_TRAY, $wp, [IntPtr]$WM_CONTEXTMENU) | Out-Null
  }
  'close' {
    $m = [Tray]::FindWindowW('#32768', [NullString]::Value)
    if ($m -ne [IntPtr]::Zero) { [Tray]::PostMessageW($m, $WM_KEYDOWN, [IntPtr]0x1B, [IntPtr]0) | Out-Null }
  }
  'cmd' {
    $h = [Tray]::FindWindowW('CorrectME.Tray', [NullString]::Value)
    if ($h -eq [IntPtr]::Zero) { 'no tray window'; exit 1 }
    [Tray]::PostMessageW($h, $WM_COMMAND, [IntPtr]$a, [IntPtr]0) | Out-Null
  }
  'icon' {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $root = [Windows.Automation.AutomationElement]::RootElement
    $cond = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), 'CorrectME'
    $found = $root.FindAll([Windows.Automation.TreeScope]::Descendants, $cond)
    foreach ($e in $found) { '{0} | {1} | {2}' -f $e.Current.ControlType.ProgrammaticName, $e.Current.ClassName, $e.Current.BoundingRectangle }
    $cond2 = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), 'CorrectME (paused)'
    foreach ($e in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $cond2)) { '{0} | {1} | paused' -f $e.Current.ControlType.ProgrammaticName, $e.Current.ClassName }
  }
}
