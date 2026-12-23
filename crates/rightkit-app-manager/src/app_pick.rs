//! Choosing one app and reading its identity: the bundle identifier of a `.app`, or the program or
//! Start-menu id behind a Windows `.exe` or shortcut. The host passes its name and prompt.

use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AppIdentity {
    pub id: String,
    pub name: String,
}

/// The system app chooser. `None` when the person cancels.
pub fn choose_app(prompt: &str, host: &str) -> Result<Option<AppIdentity>, String> {
    match choose_app_path(prompt)? {
        Some(path) => identify_app(&path, host).map(Some),
        None => Ok(None),
    }
}

/// `host` is the app's name, used in the refusals.
pub fn identify_app(path: &str, host: &str) -> Result<AppIdentity, String> {
    identify(path, host)
}

fn picker_output(command: std::process::Command) -> std::io::Result<std::process::Output> {
    let done = rightkit_child_process::run_command_capture(
        rightkit_child_process::OwnedCommand::from_command(command),
        None,
        &rightkit_child_process::CaptureOptions::new(),
    )?;
    Ok(std::process::Output {
        status: done.status,
        stdout: done.stdout.bytes,
        stderr: done.stderr.bytes,
    })
}

fn app_display_name(path: &Path) -> String {
    path.file_stem()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(windows)]
fn choose_app_path(prompt: &str) -> Result<Option<String>, String> {
    let prompt = prompt.replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
        $d = New-Object System.Windows.Forms.OpenFileDialog; \
        $d.Title = '{prompt}'; \
        $d.Filter = 'Apps and shortcuts (*.exe;*.lnk)|*.exe;*.lnk'; \
        $d.DereferenceLinks = $false; \
        if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.FileName) }}"
    );
    let mut command = rightkit_child_process::command_std("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script]);
    let output =
        picker_output(command).map_err(|e| format!("Could not open the app picker: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not open the app picker: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!text.is_empty()).then_some(text))
}

#[cfg(not(windows))]
fn choose_app_path(prompt: &str) -> Result<Option<String>, String> {
    let prompt = prompt.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "POSIX path of (choose file of type {{\"app\"}} with prompt \"{prompt}\" default location (POSIX file \"/Applications\"))"
    );
    let mut command = rightkit_child_process::command_std("/usr/bin/osascript");
    command.args(["-e", &script]);
    let output = picker_output(command).map_err(|e| e.to_string())?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let trimmed = text.trim_end_matches('/');
        return Ok((!trimmed.is_empty()).then(|| trimmed.to_string()));
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if error.contains("-128") {
        Ok(None)
    } else {
        Err(format!("Could not open the app picker: {}", error.trim()))
    }
}

#[cfg(not(windows))]
fn identify(path: &str, host: &str) -> Result<AppIdentity, String> {
    let app = Path::new(path.trim_end_matches('/'));
    let is_app = app
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    if !is_app || !app.is_dir() {
        return Err("That is not an app. Drop a .app from Applications.".to_string());
    }
    let plist = app.join("Contents").join("Info.plist");
    let output = rightkit_child_process::run(
        "/usr/bin/plutil",
        [
            std::ffi::OsStr::new("-extract"),
            std::ffi::OsStr::new("CFBundleIdentifier"),
            std::ffi::OsStr::new("raw"),
            std::ffi::OsStr::new("-o"),
            std::ffi::OsStr::new("-"),
            plist.as_os_str(),
        ],
        &rightkit_child_process::RunOptions::new(Duration::from_secs(10)),
    )
    .map_err(|e| format!("Could not read the app: {e}"))?;
    let id = String::from_utf8_lossy(&output.stdout.bytes)
        .trim()
        .to_string();
    let valid = !id.is_empty()
        && id.contains('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_');
    if !output.status.success() || !valid {
        return Err(format!("That app has no bundle id {host} can read."));
    }
    Ok(AppIdentity {
        id,
        name: app_display_name(app),
    })
}

#[cfg(windows)]
fn identify(path: &str, host: &str) -> Result<AppIdentity, String> {
    let item = Path::new(path);
    let ext = item
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let name = app_display_name(item);
    if ext == "exe" {
        if !item.is_absolute() || !item.is_file() {
            return Err("That program is not there.".to_string());
        }
        return Ok(AppIdentity {
            id: path.to_string(),
            name,
        });
    }
    if ext != "lnk" || !item.is_file() {
        return Err("Drop an .exe or a shortcut (.lnk).".to_string());
    }
    let script = "$p = $env:RIGHTKIT_APP_ITEM; \
        $t = (New-Object -ComObject WScript.Shell).CreateShortcut($p).TargetPath; \
        if ($t -and $t.ToLower().EndsWith('.exe')) { [Console]::Out.Write($t) } \
        else { $n = [IO.Path]::GetFileNameWithoutExtension($p); \
        $a = Get-StartApps | Where-Object { $_.Name -eq $n } | Select-Object -First 1; \
        if ($a) { [Console]::Out.Write($a.AppID) } }";
    let mut command = rightkit_child_process::command_std("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("RIGHTKIT_APP_ITEM", path);
    let options = rightkit_child_process::CaptureOptions::new()
        .timeout(Duration::from_secs(30))
        .stdout_cap(64 * 1024)
        .stderr_cap(0)
        .drain_grace(Duration::from_millis(200));
    let owned = rightkit_child_process::OwnedCommand::from_command(command);
    let output = match rightkit_child_process::run_command_capture(owned, None, &options) {
        Ok(done) if done.timed_out => {
            return Err(format!(
                "{host} could not tell which app that shortcut opens."
            ));
        }
        Ok(done) => done,
        Err(e) => return Err(format!("Could not read the shortcut: {e}")),
    };
    let id = String::from_utf8_lossy(&output.stdout.bytes)
        .trim()
        .to_string();
    if !output.status.success() || id.is_empty() {
        return Err(format!(
            "{host} could not tell which app that shortcut opens."
        ));
    }
    Ok(AppIdentity { id, name })
}
