package stepplugin

import (
	"fmt"
	"os"
	"strings"
	"time"
)

const (
	screenDefaultS = 60
	screenIdleMs   = 30_000
	screenLineMs   = 40_000
	screenLifeS    = 120
)

// ScreenKinds are the kinds ScreenStep answers.
var ScreenKinds = []string{"screen_own_window", "screen_read"}

const screenNative = "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; " +
	"Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; " +
	"public static class Q { " +
	"[StructLayout(LayoutKind.Sequential)] public struct Rc { public int L; public int T; public int R; public int B; } " +
	"[StructLayout(LayoutKind.Sequential)] public struct Pt { public int X; public int Y; } " +
	"[StructLayout(LayoutKind.Sequential)] public struct Li { public uint Size; public uint Tick; } " +
	"[DllImport(\"user32.dll\")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c); " +
	"[DllImport(\"user32.dll\", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t); " +
	"[DllImport(\"user32.dll\")] public static extern bool GetWindowRect(IntPtr h, out Rc r); " +
	"[DllImport(\"user32.dll\")] public static extern bool IsWindowVisible(IntPtr h); " +
	"[DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int c); " +
	"[DllImport(\"user32.dll\")] public static extern bool GetCursorPos(out Pt p); " +
	"[DllImport(\"user32.dll\")] public static extern bool SetCursorPos(int x, int y); " +
	"[DllImport(\"user32.dll\")] public static extern IntPtr WindowFromPoint(Pt p); " +
	"[DllImport(\"user32.dll\")] public static extern IntPtr GetAncestor(IntPtr h, uint f); " +
	"[DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow(); " +
	"[DllImport(\"user32.dll\")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e); " +
	"[DllImport(\"user32.dll\")] public static extern bool GetLastInputInfo(ref Li i); " +
	"[DllImport(\"kernel32.dll\")] public static extern uint GetTickCount(); " +
	"public static uint IdleMs() { Li i = new Li(); i.Size = 8; if (!GetLastInputInfo(ref i)) return 0; " +
	"return unchecked(GetTickCount() - i.Tick); } }'; " +
	"[void][Q]::SetProcessDpiAwarenessContext([IntPtr](-4)); " +
	"Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; " +
	"function Get-Surface { $h = [IntPtr]::Zero; while ($true) { " +
	"$h = [Q]::FindWindowEx([IntPtr]::Zero, $h, $class, [NullString]::Value); " +
	"if ($h -eq [IntPtr]::Zero) { break }; $h } }; " +
	"function Get-Box($h) { $r = New-Object Q+Rc; " +
	"if (-not [Q]::GetWindowRect($h, [ref]$r)) { throw 'the window is gone' }; " +
	"[pscustomobject]@{ x = $r.L; y = $r.T; width = $r.R - $r.L; height = $r.B - $r.T } }; "

const screenReadScript = "$monitors = @([System.Windows.Forms.Screen]::AllScreens | ForEach-Object { " +
	"[pscustomobject]@{ name = $_.DeviceName; primary = $_.Primary; x = $_.Bounds.X; y = $_.Bounds.Y; " +
	"width = $_.Bounds.Width; height = $_.Bounds.Height } }); " +
	"$windows = @(Get-Surface | ForEach-Object { $b = Get-Box $_; " +
	"[pscustomobject]@{ x = $b.x; y = $b.y; width = $b.width; height = $b.height; " +
	"visible = [Q]::IsWindowVisible($_); monitor = [System.Windows.Forms.Screen]::FromHandle($_).DeviceName } }); " +
	"[pscustomobject]@{ monitors = $monitors; monitor_count = $monitors.Count; windows = $windows; " +
	"window_count = $windows.Count } | ConvertTo-Json -Compress -Depth 4"

const screenWindowScript = "if ([Q]::IdleMs() -lt $idle) { throw 'skipped: user active' }; " +
	"$screens = [System.Windows.Forms.Screen]::AllScreens; " +
	"if ($display -ge $screens.Count) { throw ('display ' + $display + ' is not attached, monitors: ' + $screens.Count) }; " +
	"$s = $screens[$display]; $f = New-Object System.Windows.Forms.Form; $f.Text = $title; " +
	"$f.StartPosition = 'Manual'; $f.TopMost = $true; " +
	"$f.Location = New-Object System.Drawing.Point ($s.WorkingArea.X + 80), ($s.WorkingArea.Y + 80); " +
	"$f.Size = New-Object System.Drawing.Size 800, 600; " +
	"$script:failed = ''; " +
	"$f.Add_Shown({ try { [void][Q]::ShowWindow($f.Handle, 5); " +
	"if (-not [Q]::IsWindowVisible($f.Handle)) { throw 'the window did not show' }; " +
	"$f.Refresh(); [System.Windows.Forms.Application]::DoEvents(); " +
	"$p = New-Object Q+Pt; " +
	"$p.X = $f.Bounds.X + [int]($f.Bounds.Width / 2); $p.Y = $f.Bounds.Y + [int]($f.Bounds.Height / 2); " +
	"if ([Q]::GetAncestor([Q]::WindowFromPoint($p), 2) -ne $f.Handle) { throw 'another window covers the point' }; " +
	"$old = New-Object Q+Pt; [void][Q]::GetCursorPos([ref]$old); " +
	"try { [void][Q]::SetCursorPos($p.X, $p.Y); [Q]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); " +
	"[Q]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) } finally { [void][Q]::SetCursorPos($old.X, $old.Y) }; " +
	"[System.Windows.Forms.Application]::DoEvents(); " +
	"if ([Q]::GetForegroundWindow() -ne $f.Handle) { throw 'the window did not take the foreground' }; " +
	"$b = Get-Box $f.Handle; " +
	"[Console]::Out.WriteLine(([pscustomobject]@{ x = $b.x; y = $b.y; width = $b.width; height = $b.height; " +
	"monitor = $s.DeviceName } | ConvertTo-Json -Compress)); [Console]::Out.Flush() } " +
	"catch { $script:failed = [string]$_; $f.Close() } }); " +
	"$timer = New-Object System.Windows.Forms.Timer; $timer.Interval = $life * 1000; " +
	"$timer.Add_Tick({ $f.Close() }); $timer.Start(); [void]$f.ShowDialog(); " +
	"if ($script:failed) { throw $script:failed }"

func screenOnlyWindows(what string) error {
	if onWindows {
		return nil
	}
	return fmt.Errorf("`%s` is implemented only on Windows", what)
}

func screenSurface(product *Product) string {
	return "$class = '" + psQuote(product.WindowClass) + "'; "
}

func screenPowerShell() (string, error) {
	dir, err := System32("WindowsPowerShell")
	if err != nil {
		return "", err
	}
	return join(join(dir, "v1.0"), "powershell.exe"), nil
}

func screenArgs(script string) []string {
	return []string{"-NoProfile", "-NonInteractive", "-Command", script}
}

func screenParsed(text, what string) (any, error) {
	value, err := ParseJSON(strings.TrimSpace(text))
	if err != nil {
		return nil, fmt.Errorf("%s is not JSON: %v: %s", what, err, text)
	}
	return value, nil
}

func screenRead(product *Product, link *Link, p Params) (any, error) {
	if err := screenOnlyWindows("screen_read"); err != nil {
		return nil, err
	}
	program, err := screenPowerShell()
	if err != nil {
		return nil, err
	}
	script := screenSurface(product) + screenNative + screenReadScript
	ran, err := RunOK(link, program, screenArgs(script), Budget(p, screenDefaultS), "powershell")
	if err != nil {
		return nil, err
	}
	return screenParsed(strings.TrimSpace(ran.Stdout), "the screen reading")
}

func screenOpenWindow(product *Product, link *Link, p Params) (any, error) {
	given, err := U64Of(p, "display")
	if err != nil {
		return nil, err
	}
	var display uint64
	if given != nil {
		display = *given
	}
	label := product.QA + "-window"
	title := fmt.Sprintf("%s-%d-%d", label, os.Getpid(), time.Now().UnixMilli())
	script := screenSurface(product) + screenNative +
		fmt.Sprintf("$display = %d; $life = %d; $title = '%s'; $idle = %d; ",
			display, screenLifeS, psQuote(title), screenIdleMs) +
		screenWindowScript
	program, err := screenPowerShell()
	if err != nil {
		return nil, err
	}
	child, err := link.Start(program, screenArgs(script), false, label)
	if err != nil {
		return nil, err
	}
	var shown map[string]any
	answer, err := link.Read(child.ID, "line", screenLineMs)
	if err == nil {
		text, _ := field(answer, "text").(string)
		var value any
		if value, err = screenParsed(text, "the window's first line"); err == nil {
			var ok bool
			if shown, ok = value.(map[string]any); !ok {
				err = fmt.Errorf("the window's first line is not an object: %s", text)
			}
		}
	}
	if err != nil {
		if _, kill := link.Kill(child.ID); kill != nil {
			fmt.Fprintf(os.Stderr, "qa steps: could not close the QA window: %v\n", kill)
		}
		log := ""
		if raw, readErr := os.ReadFile(child.StderrLog); readErr == nil {
			log = strings.TrimSpace(lossy(raw))
		}
		return nil, fmt.Errorf("%v: %s", err, log)
	}
	shown["child"] = child.ID
	return shown, nil
}

func screenOwnWindow(product *Product, link *Link, p Params) (any, error) {
	if err := screenOnlyWindows("screen_own_window"); err != nil {
		return nil, err
	}
	action, err := ReqStr(p, "action")
	if err != nil {
		return nil, err
	}
	switch action {
	case "open":
		return screenOpenWindow(product, link, p)
	case "close":
		child, err := ReqStr(p, "child")
		if err != nil {
			return nil, err
		}
		if _, err := link.Kill(child); err != nil {
			return nil, err
		}
		return map[string]any{"closed": true}, nil
	}
	return nil, fmt.Errorf("`action` must be open or close, got `%s`", action)
}

// ScreenStep answers the `screen_read` and `screen_own_window` kinds.
func ScreenStep(product *Product, link *Link, kind string, p Params) (any, error) {
	switch kind {
	case "screen_own_window":
		return screenOwnWindow(product, link, p)
	case "screen_read":
		return screenRead(product, link, p)
	}
	return nil, fmt.Errorf("%s does not implement `%s`", product.Plugin, kind)
}
