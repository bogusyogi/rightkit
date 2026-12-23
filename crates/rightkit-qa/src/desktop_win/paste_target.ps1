param([string]$Out, [string]$Title)
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class QaForeground {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint from, uint to, bool attach);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  public static bool Take(IntPtr h) {
    for (int i = 0; i < 20 && GetForegroundWindow() != h; i++) {
      uint mine = GetCurrentThreadId();
      uint theirs = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
      // Windows lets a background process take the foreground only right after input; one Alt tap is that input.
      keybd_event(0x12, 0, 0, UIntPtr.Zero); keybd_event(0x12, 0, 2, UIntPtr.Zero);
      if (theirs != 0 && theirs != mine) AttachThreadInput(mine, theirs, true);
      BringWindowToTop(h); SetForegroundWindow(h);
      if (theirs != 0 && theirs != mine) AttachThreadInput(mine, theirs, false);
      System.Threading.Thread.Sleep(150);
    }
    // The Alt tap can leave the window in menu mode, which would swallow the next key; Escape ends it.
    keybd_event(0x1B, 0, 0, UIntPtr.Zero); keybd_event(0x1B, 0, 2, UIntPtr.Zero);
    System.Threading.Thread.Sleep(150);
    return GetForegroundWindow() == h;
  }
}
"@
$form = New-Object Windows.Forms.Form
$form.Text = $Title
$form.TopMost = $true
$form.Width = 640
$form.Height = 220
$box = New-Object Windows.Forms.TextBox
$box.Multiline = $true
$box.Dock = 'Fill'
$form.Controls.Add($box)
$box.Add_TextChanged({ [IO.File]::WriteAllText($Out, $box.Text) })
$form.Add_Shown({
  $taken = [QaForeground]::Take($form.Handle)
  $form.Activate()
  $box.Focus() | Out-Null
  [IO.File]::WriteAllText("$Out.ready", $taken.ToString())
})
[Windows.Forms.Application]::Run($form)
