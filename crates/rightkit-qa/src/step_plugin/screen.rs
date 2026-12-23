use super::link::Link;
use super::params::{budget, req_str, u64_of, Params};
use super::{paths, proc, Product};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_S: u64 = 60;
const IDLE_MS: u64 = 30_000;
const LINE_MS: u64 = 40_000;
const LIFE_S: u64 = 120;

/// The kinds [`step`] answers.
pub const KINDS: [&str; 2] = ["screen_own_window", "screen_read"];

const PS_NATIVE: &str = concat!(
    "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; ",
    "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; ",
    "public static class Q { ",
    "[StructLayout(LayoutKind.Sequential)] public struct Rc { public int L; public int T; public int R; public int B; } ",
    "[StructLayout(LayoutKind.Sequential)] public struct Pt { public int X; public int Y; } ",
    "[StructLayout(LayoutKind.Sequential)] public struct Li { public uint Size; public uint Tick; } ",
    "[DllImport(\"user32.dll\")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c); ",
    "[DllImport(\"user32.dll\", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t); ",
    "[DllImport(\"user32.dll\")] public static extern bool GetWindowRect(IntPtr h, out Rc r); ",
    "[DllImport(\"user32.dll\")] public static extern bool IsWindowVisible(IntPtr h); ",
    "[DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int c); ",
    "[DllImport(\"user32.dll\")] public static extern bool GetCursorPos(out Pt p); ",
    "[DllImport(\"user32.dll\")] public static extern bool SetCursorPos(int x, int y); ",
    "[DllImport(\"user32.dll\")] public static extern IntPtr WindowFromPoint(Pt p); ",
    "[DllImport(\"user32.dll\")] public static extern IntPtr GetAncestor(IntPtr h, uint f); ",
    "[DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow(); ",
    "[DllImport(\"user32.dll\")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e); ",
    "[DllImport(\"user32.dll\")] public static extern bool GetLastInputInfo(ref Li i); ",
    "[DllImport(\"kernel32.dll\")] public static extern uint GetTickCount(); ",
    "public static uint IdleMs() { Li i = new Li(); i.Size = 8; if (!GetLastInputInfo(ref i)) return 0; ",
    "return unchecked(GetTickCount() - i.Tick); } }'; ",
    "[void][Q]::SetProcessDpiAwarenessContext([IntPtr](-4)); ",
    "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; ",
    "function Get-Surface { $h = [IntPtr]::Zero; while ($true) { ",
    "$h = [Q]::FindWindowEx([IntPtr]::Zero, $h, $class, [NullString]::Value); ",
    "if ($h -eq [IntPtr]::Zero) { break }; $h } }; ",
    "function Get-Box($h) { $r = New-Object Q+Rc; ",
    "if (-not [Q]::GetWindowRect($h, [ref]$r)) { throw 'the window is gone' }; ",
    "[pscustomobject]@{ x = $r.L; y = $r.T; width = $r.R - $r.L; height = $r.B - $r.T } }; ",
);

const PS_READ: &str = concat!(
    "$monitors = @([System.Windows.Forms.Screen]::AllScreens | ForEach-Object { ",
    "[pscustomobject]@{ name = $_.DeviceName; primary = $_.Primary; x = $_.Bounds.X; y = $_.Bounds.Y; ",
    "width = $_.Bounds.Width; height = $_.Bounds.Height } }); ",
    "$windows = @(Get-Surface | ForEach-Object { $b = Get-Box $_; ",
    "[pscustomobject]@{ x = $b.x; y = $b.y; width = $b.width; height = $b.height; ",
    "visible = [Q]::IsWindowVisible($_); monitor = [System.Windows.Forms.Screen]::FromHandle($_).DeviceName } }); ",
    "[pscustomobject]@{ monitors = $monitors; monitor_count = $monitors.Count; windows = $windows; ",
    "window_count = $windows.Count } | ConvertTo-Json -Compress -Depth 4",
);

const PS_WINDOW: &str = concat!(
    "if ([Q]::IdleMs() -lt $idle) { throw 'skipped: user active' }; ",
    "$screens = [System.Windows.Forms.Screen]::AllScreens; ",
    "if ($display -ge $screens.Count) { throw ('display ' + $display + ' is not attached, monitors: ' + $screens.Count) }; ",
    "$s = $screens[$display]; $f = New-Object System.Windows.Forms.Form; $f.Text = $title; ",
    "$f.StartPosition = 'Manual'; $f.TopMost = $true; ",
    "$f.Location = New-Object System.Drawing.Point ($s.WorkingArea.X + 80), ($s.WorkingArea.Y + 80); ",
    "$f.Size = New-Object System.Drawing.Size 800, 600; ",
    "$script:failed = ''; ",
    "$f.Add_Shown({ try { [void][Q]::ShowWindow($f.Handle, 5); ",
    "if (-not [Q]::IsWindowVisible($f.Handle)) { throw 'the window did not show' }; ",
    "$f.Refresh(); [System.Windows.Forms.Application]::DoEvents(); ",
    "$p = New-Object Q+Pt; ",
    "$p.X = $f.Bounds.X + [int]($f.Bounds.Width / 2); $p.Y = $f.Bounds.Y + [int]($f.Bounds.Height / 2); ",
    "if ([Q]::GetAncestor([Q]::WindowFromPoint($p), 2) -ne $f.Handle) { throw 'another window covers the point' }; ",
    "$old = New-Object Q+Pt; [void][Q]::GetCursorPos([ref]$old); ",
    "try { [void][Q]::SetCursorPos($p.X, $p.Y); [Q]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); ",
    "[Q]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) } finally { [void][Q]::SetCursorPos($old.X, $old.Y) }; ",
    "[System.Windows.Forms.Application]::DoEvents(); ",
    "if ([Q]::GetForegroundWindow() -ne $f.Handle) { throw 'the window did not take the foreground' }; ",
    "$b = Get-Box $f.Handle; ",
    "[Console]::Out.WriteLine(([pscustomobject]@{ x = $b.x; y = $b.y; width = $b.width; height = $b.height; ",
    "monitor = $s.DeviceName } | ConvertTo-Json -Compress)); [Console]::Out.Flush() } ",
    "catch { $script:failed = [string]$_; $f.Close() } }); ",
    "$timer = New-Object System.Windows.Forms.Timer; $timer.Interval = $life * 1000; ",
    "$timer.Add_Tick({ $f.Close() }); $timer.Start(); [void]$f.ShowDialog(); ",
    "if ($script:failed) { throw $script:failed }",
);

fn stamp() -> Result<u128, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .map_err(|e| format!("the clock is before 1970: {e}"))
}

fn only_windows(what: &str) -> Result<(), String> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err(format!("`{what}` is implemented only on Windows"))
    }
}

fn powershell_path() -> Result<PathBuf, String> {
    Ok(paths::system32("WindowsPowerShell")?
        .join("v1.0")
        .join("powershell.exe"))
}

fn powershell(link: &mut Link, script: &str, p: &Params) -> Result<String, String> {
    let ran = proc::run_ok(
        link,
        &powershell_path()?,
        &["-NoProfile", "-NonInteractive", "-Command", script],
        budget(p, DEFAULT_S),
        "powershell",
    )?;
    Ok(ran.stdout.trim().to_string())
}

fn parsed(text: &str, what: &str) -> Result<Value, String> {
    serde_json::from_str(text.trim()).map_err(|e| format!("{what} is not JSON: {e}: {text}"))
}

fn surface(product: &Product) -> String {
    format!("$class = '{}'; ", product.window_class)
}

fn read_screen(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    only_windows("screen_read")?;
    let script = format!("{}{PS_NATIVE}{PS_READ}", surface(product));
    let text = powershell(link, &script, p)?;
    parsed(&text, "the screen reading")
}

fn open_window(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    let display = u64_of(p, "display")?.unwrap_or(0);
    let label = format!("{}-window", product.qa);
    let title = format!("{label}-{}-{}", std::process::id(), stamp()?);
    let script = format!(
        "{}{PS_NATIVE}$display = {display}; $life = {LIFE_S}; $title = '{title}'; \
         $idle = {IDLE_MS}; {PS_WINDOW}",
        surface(product)
    );
    let program = powershell_path()?.to_string_lossy().into_owned();
    let args: Vec<String> = ["-NoProfile", "-NonInteractive", "-Command", &script]
        .map(String::from)
        .into();
    let child = link.start(&program, &args, false, &label)?;
    let line = link.read(&child.id, "line", LINE_MS);
    let shown = line.and_then(|answer| {
        parsed(
            answer["text"].as_str().unwrap_or(""),
            "the window's first line",
        )
    });
    match shown {
        Ok(mut value) => {
            value["child"] = json!(child.id);
            Ok(value)
        }
        Err(why) => {
            if let Err(kill) = link.kill(&child.id) {
                eprintln!("qa steps: could not close the QA window: {kill}");
            }
            let log = std::fs::read_to_string(&child.stderr_log).unwrap_or_default();
            Err(format!("{why}: {}", log.trim()))
        }
    }
}

fn own_window(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    only_windows("screen_own_window")?;
    match req_str(p, "action")? {
        "open" => open_window(product, link, p),
        "close" => {
            link.kill(req_str(p, "child")?)?;
            Ok(json!({"closed": true}))
        }
        other => Err(format!("`action` must be open or close, got `{other}`")),
    }
}

/// The `screen_read` and `screen_own_window` kinds.
pub fn step(product: &Product, link: &mut Link, kind: &str, p: &Params) -> Result<Value, String> {
    match kind {
        "screen_own_window" => own_window(product, link, p),
        "screen_read" => read_screen(product, link, p),
        other => Err(format!("{} does not implement `{other}`", product.plugin)),
    }
}
