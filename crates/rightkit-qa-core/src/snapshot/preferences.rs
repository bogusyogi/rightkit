//! Process only declared application preference domains and single HKCU startup values.
//! Private snapshot data travels on pipes, never in argv, diagnostics or receipts.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preferences {
    host: String,
    values: BTreeMap<String, String>,
}

fn validate(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 180
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || name.contains("..")
    {
        return err("invalid application preference name");
    }
    Ok(())
}

pub(super) fn capture(cfg: &SnapshotConfig) -> Result<Option<Preferences>> {
    let names = match std::env::consts::OS {
        "macos" => &cfg.user_defaults_domains,
        "windows" => &cfg.windows_startup_values,
        _ => return Ok(None),
    };
    if names.is_empty() {
        return Ok(None);
    }
    let mut values = BTreeMap::new();
    for name in names {
        validate(name)?;
        if cfg!(target_os = "macos") && (!name.contains('.') || name.starts_with("com.apple.")) {
            return err("only application UserDefaults domains may be snapshotted");
        }
        let value = exchange(name, None)?;
        if value != exchange(name, None)? {
            return err("application preferences changed during snapshot");
        }
        values.insert(name.clone(), value);
    }
    Ok(Some(Preferences {
        host: std::env::consts::OS.into(),
        values,
    }))
}

pub(super) fn verify(manifest: &Manifest, restore: bool) -> Result<()> {
    let Some(saved) = &manifest.preferences else {
        return Ok(());
    };
    if saved.host != std::env::consts::OS {
        return err("preference snapshot belongs to another host platform");
    }
    for (name, expected) in &saved.values {
        validate(name)?;
        if exchange(name, None)? == *expected {
            continue;
        }
        if !restore
            || exchange(name, Some(expected))? != *expected
            || exchange(name, None)? != *expected
        {
            return err("application preference verification failed; recovery marker retained");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn command(name: &str) -> Command {
    // NSUserDefaults communicates with cfprefsd. Copying a plist alone leaves stale cached values.
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-l", "JavaScript", "-e", r#"
ObjC.import('Foundation')
function run(args) {
  const domain = args[0]
  const defaults = $.NSUserDefaults.standardUserDefaults
  const input = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile
  if (input.length > 0) {
    const text = ObjC.unwrap($.NSString.alloc.initWithDataEncoding(input, 4))
    if (text === 'absent') {
      defaults.removePersistentDomainForName(domain)
    } else {
      const raw = $.NSData.alloc.initWithBase64EncodedStringOptions(text, 0)
      const dict = $.NSPropertyListSerialization.propertyListWithDataOptionsFormatError(raw, 0, null, null)
      if (!dict.isKindOfClass($.NSDictionary.class)) throw Error('invalid preference snapshot')
      defaults.setPersistentDomainForName(dict, domain)
    }
  }
  if (!defaults.synchronize) throw Error('synchronization failed')
  const current = defaults.persistentDomainForName(domain)
  if (!current || current.isNil() || Number(current.count) === 0) return 'absent'
  const bytes = $.NSPropertyListSerialization.dataWithPropertyListFormatOptionsError(current, 100, 0, null)
  return ObjC.unwrap(bytes.base64EncodedStringWithOptions(0))
}"#, name]);
    cmd
}

#[cfg(windows)]
fn command(name: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    cmd.creation_flags(0x08000000);
    cmd.env("RK_SNAPSHOT_APP_NAME", name);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", r#"
$ErrorActionPreference = 'Stop'
$name = $env:RK_SNAPSHOT_APP_NAME
$saved = [Console]::In.ReadToEnd()
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run', ($saved.Length -gt 0))
if (!$key) { throw 'startup key unavailable' }
try {
  if ($saved -eq 'absent') { $key.DeleteValue($name, $false) }
  elseif ($saved.Length -gt 0) {
    $value = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($saved))
    $key.SetValue($name, $value, [Microsoft.Win32.RegistryValueKind]::String)
  }
  $v = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
  if ($null -eq $v) { 'absent' }
  elseif ($key.GetValueKind($name) -ne [Microsoft.Win32.RegistryValueKind]::String) { throw 'unsupported startup type' }
  else { [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($v)) }
} finally { $key.Dispose() }
"#]);
    cmd
}

#[cfg(any(windows, target_os = "macos"))]
fn exchange(name: &str, saved: Option<&String>) -> Result<String> {
    use std::process::Stdio;
    let failed = || Error("native application preference operation failed".into());
    let mut child = command(name)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let mut input = child.stdin.take().ok_or_else(failed)?;
    let sent = input.write_all(saved.map_or(&[][..], |s| s.as_bytes()));
    drop(input);
    // Bounded: a script that never ends is killed and the step fails, not left blocking the restore.
    let mut stdout_pipe = child.stdout.take().ok_or_else(failed)?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout_pipe, &mut bytes);
        bytes
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| failed())? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let stdout = reader.join().unwrap_or_default();
    let value = String::from_utf8(stdout).map_err(|_| failed())?;
    let value = value.trim();
    if sent.is_err()
        || !status.success()
        || value.is_empty()
        || (value != "absent" && base64_decode(value).is_none())
    {
        return Err(failed());
    }
    Ok(value.into())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn exchange(_: &str, _: Option<&String>) -> Result<String> {
    err("unsupported application preference platform")
}
