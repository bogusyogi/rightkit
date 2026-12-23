package stepplugin

// The scripts of objects.go for this system; an empty one belongs to a step that is refused here.
const objectLang = langPS

const clipSaveScript = `
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class QaClip {
  [DllImport("user32.dll")] static extern bool OpenClipboard(IntPtr h);
  [DllImport("user32.dll")] static extern bool CloseClipboard();
  [DllImport("user32.dll")] static extern bool EmptyClipboard();
  [DllImport("user32.dll")] static extern uint EnumClipboardFormats(uint f);
  [DllImport("user32.dll")] static extern IntPtr GetClipboardData(uint f);
  [DllImport("user32.dll")] static extern IntPtr SetClipboardData(uint f, IntPtr h);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint f, UIntPtr n);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr h);
  [DllImport("kernel32.dll")] static extern UIntPtr GlobalSize(IntPtr h);
  static void Open(IntPtr window) {
    for (int i = 0; i < 100; i++) {
      if (OpenClipboard(window)) return;
      System.Threading.Thread.Sleep(20);
    }
    throw new Exception("the clipboard stayed busy");
  }
  public static List<KeyValuePair<uint, byte[]>> Save() {
    var saved = new List<KeyValuePair<uint, byte[]>>();
    var seen = new List<uint>();
    Open(IntPtr.Zero);
    try {
      uint f = 0;
      while ((f = EnumClipboardFormats(f)) != 0) seen.Add(f);
      bool dib = seen.Contains(8) || seen.Contains(17);
      foreach (uint id in seen) {
        if ((id == 2 || id == 9) && dib) continue;
        if (id == 2 || id == 3 || id == 9 || id == 14 || (id >= 0x80 && id <= 0x8E) || (id >= 0x200 && id <= 0x3FF))
          throw new Exception("the clipboard holds a format that cannot be restored: " + id);
        IntPtr h = GetClipboardData(id);
        if (h == IntPtr.Zero) throw new Exception("the clipboard format " + id + " could not be read");
        var bytes = new byte[(int)GlobalSize(h)];
        if (bytes.Length > 0) {
          IntPtr at = GlobalLock(h);
          if (at == IntPtr.Zero) throw new Exception("the clipboard format " + id + " could not be locked");
          Marshal.Copy(at, bytes, 0, bytes.Length);
          GlobalUnlock(h);
        }
        saved.Add(new KeyValuePair<uint, byte[]>(id, bytes));
      }
    } finally { CloseClipboard(); }
    return saved;
  }
  public static void Restore(IntPtr window, List<KeyValuePair<uint, byte[]>> saved) {
    Open(window);
    try {
      EmptyClipboard();
      foreach (var item in saved) {
        IntPtr h = GlobalAlloc(0x42, (UIntPtr)(uint)Math.Max(1, item.Value.Length));
        IntPtr at = GlobalLock(h);
        if (at == IntPtr.Zero) throw new Exception("out of memory restoring the clipboard");
        Marshal.Copy(item.Value, 0, at, item.Value.Length);
        GlobalUnlock(h);
        if (SetClipboardData(item.Key, h) == IntPtr.Zero) throw new Exception("could not restore clipboard format " + item.Key);
      }
    } finally { CloseClipboard(); }
  }
}
'@


$saved = [QaClip]::Save()
$out = New-Object IO.BinaryWriter([IO.File]::Create($a.file))
try {
  $out.Write([int]$saved.Count)
  foreach ($item in $saved) {
    $out.Write([uint32]$item.Key)
    $out.Write([int]$item.Value.Length)
    $out.Write([byte[]]$item.Value)
  }
} finally { $out.Close() }
`

const clipRestoreScript = `
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class QaClip {
  [DllImport("user32.dll")] static extern bool OpenClipboard(IntPtr h);
  [DllImport("user32.dll")] static extern bool CloseClipboard();
  [DllImport("user32.dll")] static extern bool EmptyClipboard();
  [DllImport("user32.dll")] static extern uint EnumClipboardFormats(uint f);
  [DllImport("user32.dll")] static extern IntPtr GetClipboardData(uint f);
  [DllImport("user32.dll")] static extern IntPtr SetClipboardData(uint f, IntPtr h);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint f, UIntPtr n);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr h);
  [DllImport("kernel32.dll")] static extern UIntPtr GlobalSize(IntPtr h);
  static void Open(IntPtr window) {
    for (int i = 0; i < 100; i++) {
      if (OpenClipboard(window)) return;
      System.Threading.Thread.Sleep(20);
    }
    throw new Exception("the clipboard stayed busy");
  }
  public static List<KeyValuePair<uint, byte[]>> Save() {
    var saved = new List<KeyValuePair<uint, byte[]>>();
    var seen = new List<uint>();
    Open(IntPtr.Zero);
    try {
      uint f = 0;
      while ((f = EnumClipboardFormats(f)) != 0) seen.Add(f);
      bool dib = seen.Contains(8) || seen.Contains(17);
      foreach (uint id in seen) {
        if ((id == 2 || id == 9) && dib) continue;
        if (id == 2 || id == 3 || id == 9 || id == 14 || (id >= 0x80 && id <= 0x8E) || (id >= 0x200 && id <= 0x3FF))
          throw new Exception("the clipboard holds a format that cannot be restored: " + id);
        IntPtr h = GetClipboardData(id);
        if (h == IntPtr.Zero) throw new Exception("the clipboard format " + id + " could not be read");
        var bytes = new byte[(int)GlobalSize(h)];
        if (bytes.Length > 0) {
          IntPtr at = GlobalLock(h);
          if (at == IntPtr.Zero) throw new Exception("the clipboard format " + id + " could not be locked");
          Marshal.Copy(at, bytes, 0, bytes.Length);
          GlobalUnlock(h);
        }
        saved.Add(new KeyValuePair<uint, byte[]>(id, bytes));
      }
    } finally { CloseClipboard(); }
    return saved;
  }
  public static void Restore(IntPtr window, List<KeyValuePair<uint, byte[]>> saved) {
    Open(window);
    try {
      EmptyClipboard();
      foreach (var item in saved) {
        IntPtr h = GlobalAlloc(0x42, (UIntPtr)(uint)Math.Max(1, item.Value.Length));
        IntPtr at = GlobalLock(h);
        if (at == IntPtr.Zero) throw new Exception("out of memory restoring the clipboard");
        Marshal.Copy(item.Value, 0, at, item.Value.Length);
        GlobalUnlock(h);
        if (SetClipboardData(item.Key, h) == IntPtr.Zero) throw new Exception("could not restore clipboard format " + item.Key);
      }
    } finally { CloseClipboard(); }
  }
}
'@


$pair = 'System.Collections.Generic.KeyValuePair[uint32,byte[]]'
$saved = New-Object "System.Collections.Generic.List[$pair]"
$from = New-Object IO.BinaryReader([IO.File]::OpenRead($a.file))
try {
  $count = $from.ReadInt32()
  for ($i = 0; $i -lt $count; $i++) {
    $id = $from.ReadUInt32()
    $bytes = $from.ReadBytes($from.ReadInt32())
    $saved.Add((New-Object $pair -ArgumentList $id, $bytes))
  }
} finally { $from.Close() }
$owner = New-Object System.Windows.Forms.Form
[QaClip]::Restore($owner.Handle, $saved)
`

const clipPutScript = `
Add-Type -AssemblyName System.Windows.Forms
$first = $true
foreach ($item in @($a.items)) {
  if (-not $first) { Start-Sleep -Milliseconds 900 }
  $first = $false
  $data = New-Object System.Windows.Forms.DataObject
  if ($item.type -eq 'file') {
    $list = New-Object System.Collections.Specialized.StringCollection
    [void]$list.Add($item.path)
    $data.SetFileDropList($list)
  } else {
    $data.SetText([string]$item.text, 'UnicodeText')
  }
  if ($item.type -eq 'rich') {
    $safe = [Security.SecurityElement]::Escape([string]$item.text)
    $body = "<html><body><!--StartFragment--><b>$safe</b><!--EndFragment--></body></html>"
    $head = "Version:0.9` + "`" + `r` + "`" + `nStartHTML:{0:D10}` + "`" + `r` + "`" + `nEndHTML:{1:D10}` + "`" + `r` + "`" + `nStartFragment:{2:D10}` + "`" + `r` + "`" + `nEndFragment:{3:D10}` + "`" + `r` + "`" + `n"
    $start = ($head -f 0, 0, 0, 0).Length
    $bytes = [Text.Encoding]::UTF8
    $from = $start + $body.IndexOf('<b>')
    $to = $start + $bytes.GetByteCount($body.Substring(0, $body.IndexOf('<!--EndFragment-->')))
    $data.SetData('HTML Format', ($head -f $start, ($start + $bytes.GetByteCount($body)), $from, $to) + $body)
  }
  if ($item.type -eq 'secret') {
    $data.SetData('ExcludeClipboardContentFromMonitorProcessing', (New-Object IO.MemoryStream(, [byte[]](0, 0, 0, 0))))
    $data.SetData('CanIncludeInClipboardHistory', (New-Object IO.MemoryStream(, [byte[]](0, 0, 0, 0))))
  }
  [System.Windows.Forms.Clipboard]::SetDataObject($data, $true, 20, 50)
}
`

const clipReadScript = ""

const windowScript = `
$end = (Get-Date).AddMinutes(15)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Name Win -Namespace Qa -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int c); [DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);'
[void][Qa.Win]::SetProcessDPIAware()
$form = New-Object System.Windows.Forms.Form
$form.Text = $a.token
$form.StartPosition = 'Manual'
$form.Bounds = New-Object System.Drawing.Rectangle($a.x, $a.y, $a.width, $a.height)
$form.TopMost = $true
$box = New-Object System.Windows.Forms.TextBox
$box.Multiline = $true
$box.Dock = 'Fill'
$box.AllowDrop = $true
$form.Controls.Add($box)
$drops = New-Object System.Collections.ArrayList
$box.add_DragEnter({ param($s, $e) $e.Effect = [System.Windows.Forms.DragDropEffects]::Copy })
$box.add_DragDrop({
  param($s, $e)
  if ($e.Data.GetDataPresent([System.Windows.Forms.DataFormats]::FileDrop)) {
    foreach ($f in $e.Data.GetData([System.Windows.Forms.DataFormats]::FileDrop)) { [void]$drops.Add([string]$f) }
  } elseif ($e.Data.GetDataPresent([System.Windows.Forms.DataFormats]::UnicodeText)) {
    $box.AppendText([string]$e.Data.GetData([System.Windows.Forms.DataFormats]::UnicodeText))
  }
})
function Write-Line($text) { [Console]::Out.WriteLine($text); [Console]::Out.Flush() }
$script:last = ''
function Write-State {
  $mid = $box.PointToScreen((New-Object System.Drawing.Point([int]($box.Width / 2), [int]($box.Height / 2))))
  $now = ConvertTo-Json @{ title = $a.token; text = $box.Text; files = @($drops); center = @($mid.X, $mid.Y); box = @($form.Left, $form.Top, $form.Width, $form.Height) } -Compress
  if ($now -cne $script:last) { $script:last = $now; Write-Line $now }
}
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 200
$timer.add_Tick({ Write-State; if ((Get-Date) -gt $end) { $form.Close() } })
$form.add_Shown({
  [void][Qa.Win]::ShowWindow($form.Handle, 5)
  [void][Qa.Win]::SetForegroundWindow($form.Handle)
  [void]$box.Focus()
  Write-Line (ConvertTo-Json @{ hwnd = [int64]$form.Handle; pid = $PID; title = $a.token } -Compress)
  Write-State
  $timer.Start()
})
[System.Windows.Forms.Application]::Run($form)
`

const inputScript = `
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class QaInput {
  [StructLayout(LayoutKind.Sequential)] public struct Pt { public int X; public int Y; }
  [StructLayout(LayoutKind.Sequential)] public struct Last { public uint Size; public uint Time; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out Pt p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Pt p);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint id);
  [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref Last l);
  public static uint IdleMs() {
    var l = new Last();
    l.Size = (uint)Marshal.SizeOf(l);
    GetLastInputInfo(ref l);
    return unchecked((uint)Environment.TickCount - l.Time);
  }
  public static IntPtr At(int x, int y) {
    var p = new Pt();
    p.X = x;
    p.Y = y;
    return GetAncestor(WindowFromPoint(p), 2);
  }
}
'@
[void][QaInput]::SetProcessDPIAware()
if ($a.idle -and [QaInput]::IdleMs() -lt 3000) { throw 'the owner is using the computer; nothing was sent' }
function Assert-Mine($point, $ownToo) {
  $h = [QaInput]::At([int]$point[0], [int]$point[1])
  if (@($a.windows) -contains [int64]$h) { return }
  $id = [uint32]0
  [void][QaInput]::GetWindowThreadProcessId($h, [ref]$id)
  $name = [string](Get-Process -Id $id -ErrorAction SilentlyContinue).ProcessName
  if ($ownToo -and $name -like ($a.process + '*')) { return }
  throw "the window at $($point[0]),$($point[1]) belongs to '$name', not to this journey; nothing was sent"
}
function Send-Mouse($flags) { [QaInput]::mouse_event($flags, 0, 0, 0, [UIntPtr]::Zero) }
function Move-To($x, $y) { [void][QaInput]::SetCursorPos([int]$x, [int]$y); [QaInput]::mouse_event(1, 0, 0, 0, [UIntPtr]::Zero) }
$was = New-Object QaInput+Pt
[void][QaInput]::GetCursorPos([ref]$was)
try {
  Assert-Mine $a.from $true
  if ($a.action -eq 'drag') {
    Assert-Mine $a.to $false
    Move-To $a.from[0] $a.from[1]
    Start-Sleep -Milliseconds 150
    $drop = $false
    Send-Mouse 2
    try {
      for ($i = 1; $i -le 30; $i++) {
        Start-Sleep -Milliseconds 20
        Move-To ($a.from[0] + ($a.to[0] - $a.from[0]) * $i / 30) ($a.from[1] + ($a.to[1] - $a.from[1]) * $i / 30)
      }
      Start-Sleep -Milliseconds 250
      Assert-Mine $a.to $false
      $drop = $true
    } finally {
      if (-not $drop) { [QaInput]::keybd_event(0x1B, 0, 0, [UIntPtr]::Zero); [QaInput]::keybd_event(0x1B, 0, 2, [UIntPtr]::Zero) }
      Send-Mouse 4
    }
    Start-Sleep -Milliseconds 300
  } else {
    Move-To $a.from[0] $a.from[1]
    Start-Sleep -Milliseconds 150
    Send-Mouse 0x20
    Send-Mouse 0x40
    Start-Sleep -Milliseconds 200
  }
} finally { [void][QaInput]::SetCursorPos($was.X, $was.Y) }
`

const finderNumbersScript = ""

const finderOpenScript = ""

const finderNewScript = ""

const finderCloseScript = ""

const finderNavigateScript = ""

const finderReadScript = ""

const browserPage = `<!doctype html><meta charset="utf-8"><title>TOKEN</title><body style="margin:0;height:100vh"><p style="padding:40px"><a href="?second" style="font-size:32px">zz qa link</a></p><script>if(location.search){document.title="TOKEN second"}document.addEventListener("mousedown",function(e){if(e.button===1){document.title="TOKEN middle "+(e.target.closest("a")?"link":"blank")}})</script>`

const browserFindScript = `
$hwnds = @()
for ($i = 0; $i -lt 60 -and $hwnds.Count -eq 0; $i++) {
  Start-Sleep -Milliseconds 200
  $hwnds = @(Get-CimInstance Win32_Process -Filter "Name='$($a.image)'" |
    Where-Object { $_.CommandLine -and $_.CommandLine.Contains($a.prof) } |
    ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } |
    Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle -like ('*' + $a.token + '*') } |
    ForEach-Object { [int64]$_.MainWindowHandle })
}
if ($hwnds.Count -eq 0) { throw 'the throwaway browser window did not appear' }
ConvertTo-Json @{ hwnds = $hwnds } -Compress
`

const browserStopScript = `
for ($i = 0; $i -lt 20; $i++) {
  $mine = @(Get-CimInstance Win32_Process -Filter "Name='$($a.image)'" |
    Where-Object { $_.CommandLine -and $_.CommandLine.Contains($a.prof) })
  if ($mine.Count -eq 0) { return }
  $mine | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Milliseconds 300
}
throw 'the throwaway browser is still running'
`

const browserReadScript = `
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Name Dpi -Namespace Qa -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Qa.Dpi]::SetProcessDPIAware()
$auto = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]::Descendants
function Find-Type($root, $type) {
  $root.FindAll($scope, (New-Object System.Windows.Automation.PropertyCondition($auto::ControlTypeProperty, $type)))
}
function Get-Box($e) { $r = $e.Current.BoundingRectangle; if ($r.IsEmpty) { @() } else { @([int]$r.X, [int]$r.Y, [int]$r.Width, [int]$r.Height) } }
$window = $auto::FromHandle([IntPtr][int64]@($a.hwnds)[0])
$tabs = @(Find-Type $window ([System.Windows.Automation.ControlType]::TabItem) | ForEach-Object { $_.Current.Name })
$link = @(Find-Type $window ([System.Windows.Automation.ControlType]::Hyperlink) | Where-Object { $_.Current.Name -eq 'zz qa link' }) | Select-Object -First 1
$doc = @(Find-Type $window ([System.Windows.Automation.ControlType]::Document)) | Select-Object -First 1
$blank = @()
if ($doc) { $d = Get-Box $doc; if ($d.Count) { $blank = @([int]($d[0] + $d[2] / 2), [int]($d[1] + $d[3] * 3 / 4)) } }
$linkBox = @()
if ($link) { $linkBox = Get-Box $link }
[pscustomobject]@{ title = $window.Current.Name; tabs = $tabs; tab_count = $tabs.Count; link_box = $linkBox; blank = $blank } | ConvertTo-Json -Compress
`

const dialogScript = `
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$auto = [System.Windows.Automation.AutomationElement]
$children = [System.Windows.Automation.TreeScope]::Children
$all = [System.Windows.Automation.TreeScope]::Descendants
function New-Is($property, $value) { New-Object System.Windows.Automation.PropertyCondition($property, $value) }
function Get-Chooser {
  @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" |
    Where-Object { $_.ParentProcessId -eq $a.hub -and $_.CommandLine -like '*FolderBrowserDialog*' } |
    ForEach-Object { [int]$_.ProcessId })
}
function Find-Dialog {
  $ids = Get-Chooser
  foreach ($top in $auto::RootElement.FindAll($children, [System.Windows.Automation.Condition]::TrueCondition)) {
    if ($ids -contains $top.Current.ProcessId -and $top.Current.ClassName -eq '#32770') { return $top }
  }
}
function Wait-Find($root, $scope, $name) {
  for ($i = 0; $i -lt 25; $i++) {
    $found = $root.FindFirst($scope, (New-Is $auto::NameProperty $name))
    if ($found) { return $found }
    Start-Sleep -Milliseconds 200
  }
  throw "the folder chooser does not show '$name'"
}
$done = $false
try {
  $dialog = $null
  for ($i = 0; $i -lt 50 -and -not $dialog; $i++) { $dialog = Find-Dialog; if (-not $dialog) { Start-Sleep -Milliseconds 200 } }
  if (-not $dialog) { throw 'the hub this journey launched has no folder chooser open' }
  $tree = $dialog.FindFirst($all, (New-Is $auto::ControlTypeProperty ([System.Windows.Automation.ControlType]::Tree)))
  if (-not $tree) { throw 'the folder chooser has no folder tree' }
  $profileName = (New-Object -ComObject Shell.Application).NameSpace([string]$a.home).Self.Name
  $node = Wait-Find $tree $all $profileName
  foreach ($step in @($a.steps)) {
    $node.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $node = Wait-Find $node $children $step
  }
  $node.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
  Start-Sleep -Milliseconds 300
  $ok = $dialog.FindFirst($all, (New-Is $auto::AutomationIdProperty '1'))
  if (-not $ok) { throw 'the folder chooser has no OK button' }
  $ok.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
  for ($i = 0; $i -lt 25 -and (Find-Dialog); $i++) { Start-Sleep -Milliseconds 200 }
  if (Find-Dialog) { throw 'the folder chooser stayed open' }
  $done = $true
} finally {
  if (-not $done) { Get-Chooser | ForEach-Object { Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue } }
}
[pscustomobject]@{ chosen = $a.path } | ConvertTo-Json -Compress
`
