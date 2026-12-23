use super::link::Link;
use super::params::{budget, req_str, str_list, u64_of, Params};
use super::{paths, proc, Product};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_S: u64 = 20;
const PS_UTF8: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; ";
const PS_CLIPBOARD: &str = "$f = @(Get-Clipboard -Format FileDropList -ErrorAction \
    SilentlyContinue); $i = Get-Clipboard -Format Image -ErrorAction SilentlyContinue; \
    $t = Get-Clipboard -Raw -ErrorAction SilentlyContinue; $format = if ($f.Count -gt 0) \
    { 'files' } elseif ($i) { 'image' } elseif ($t) { 'text' } else { '' }; \
    [pscustomobject]@{ format = $format; text = [string]$t; files = @($f | ForEach-Object \
    { $_.FullName }) } | ConvertTo-Json -Compress";

const PS_WORK_AREA: &str = concat!(
    "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; ",
    "public static class WorkArea { ",
    "[StructLayout(LayoutKind.Sequential)] ",
    "public struct Rc { public int L; public int T; public int R; public int B; } ",
    "[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware(); ",
    "[DllImport(\"user32.dll\")] ",
    "public static extern bool SystemParametersInfo(uint a, uint b, ref Rc c, uint d); }'; ",
    "[void][WorkArea]::SetProcessDPIAware(); $r = New-Object WorkArea+Rc; ",
    "[void][WorkArea]::SystemParametersInfo(48, 0, [ref]$r, 0); ",
    "[pscustomobject]@{ x = $r.L; y = $r.T; width = $r.R - $r.L; height = $r.B - $r.T } | ",
    "ConvertTo-Json -Compress"
);

fn wait(p: &Params) -> Duration {
    budget(p, DEFAULT_S)
}

fn only_windows(what: &str) -> Result<(), String> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err(format!(
            "`{what}` reads Windows state and runs only on Windows"
        ))
    }
}

fn only_macos(what: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err(format!("`{what}` reads macOS state and runs only on macOS"))
    }
}

/// Windows PowerShell with UTF-8 output; the trimmed stdout of a script that exits 0.
pub fn powershell(link: &mut Link, script: &str, p: &Params) -> Result<String, String> {
    let program = paths::system32("WindowsPowerShell")?
        .join("v1.0")
        .join("powershell.exe");
    let full = format!("{PS_UTF8}{script}");
    let ran = proc::run_ok(
        link,
        &program,
        &["-NoProfile", "-NonInteractive", "-Command", &full],
        wait(p),
        "powershell",
    )?;
    Ok(ran.stdout.trim().to_string())
}

fn line_value(text: &str, prefix: &str) -> String {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(prefix))
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn signature(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    let path = product.resolve(p)?;
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    if cfg!(windows) {
        let quoted = path.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$s = Get-AuthenticodeSignature -LiteralPath '{quoted}'; [pscustomobject]@{{ \
             valid = ($s.Status -eq 'Valid'); status = [string]$s.Status; publisher = if \
             ($s.SignerCertificate) {{ $s.SignerCertificate.Subject }} else {{ '' }} }} | \
             ConvertTo-Json -Compress"
        );
        let text = powershell(link, &script, p)?;
        return serde_json::from_str(&text)
            .map_err(|e| format!("the signature answer is not JSON: {e}: {text}"));
    }
    let target = path.to_string_lossy().into_owned();
    let codesign = PathBuf::from("/usr/bin/codesign");
    let verify = proc::run(
        link,
        &codesign,
        &[
            "--verify".into(),
            "--deep".into(),
            "--strict".into(),
            target.clone(),
        ],
        None,
        wait(p),
        "codesign-verify",
    )?;
    let detail = proc::run(
        link,
        &codesign,
        &["-dvv".into(), target.clone()],
        None,
        wait(p),
        "codesign-detail",
    )?;
    let assess = proc::run(
        link,
        &PathBuf::from("/usr/sbin/spctl"),
        &[
            "-a".into(),
            "-vv".into(),
            "-t".into(),
            "exec".into(),
            target.clone(),
        ],
        None,
        wait(p),
        "spctl",
    )?;
    let staple = proc::run(
        link,
        &PathBuf::from("/usr/bin/xcrun"),
        &["stapler".into(), "validate".into(), target],
        None,
        wait(p),
        "stapler",
    )?;
    Ok(json!({
        "valid": verify.exit == 0,
        "team_id": line_value(&detail.stderr, "TeamIdentifier="),
        "publisher": line_value(&detail.stderr, "Authority="),
        "notarised": assess.stderr.contains("Notarized Developer ID"),
        "stapled": staple.exit == 0,
    }))
}

pub fn nvidia_smi(link: &mut Link, p: &Params) -> Result<Value, String> {
    only_windows("nvidia_smi")?;
    let candidates = [
        paths::system32("nvidia-smi.exe")?,
        PathBuf::from("C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvidia-smi.exe"),
    ];
    let program = candidates
        .into_iter()
        .find(|c| c.is_file())
        .ok_or_else(|| "nvidia-smi.exe is not installed".to_string())?;
    let ran = proc::run_ok(
        link,
        &program,
        &[
            "--query-gpu=temperature.gpu,name",
            "--format=csv,noheader,nounits",
        ],
        wait(p),
        "nvidia-smi",
    )?;
    let first = ran.stdout.lines().next().unwrap_or("");
    let (temp, name) = first.split_once(',').unwrap_or((first, ""));
    let temperature_c = temp
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("nvidia-smi gave no temperature: {first}"))?;
    Ok(json!({"temperature_c": temperature_c, "name": name.trim()}))
}

pub fn work_area(link: &mut Link, p: &Params) -> Result<Value, String> {
    only_windows("work_area")?;
    let text = powershell(link, PS_WORK_AREA, p)?;
    serde_json::from_str(&text)
        .map_err(|e| format!("the work area answer is not JSON: {e}: {text}"))
}

pub fn token_elevated(link: &mut Link, p: &Params) -> Result<Value, String> {
    if cfg!(windows) {
        let text = powershell(
            link,
            "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]\
             ::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)",
            p,
        )?;
        return Ok(json!({"elevated": text.eq_ignore_ascii_case("true")}));
    }
    let ran = proc::run_ok(link, &PathBuf::from("/usr/bin/id"), &["-u"], wait(p), "id")?;
    Ok(json!({"elevated": ran.stdout.trim() == "0"}))
}

fn reg_value(link: &mut Link, key: &str, name: &str, p: &Params) -> Result<Option<String>, String> {
    let ran = proc::run(
        link,
        &paths::system32("reg.exe")?,
        &["query".into(), key.into(), "/v".into(), name.into()],
        None,
        wait(p),
        "reg",
    )?;
    Ok((ran.exit == 0).then_some(ran.stdout))
}

pub fn startup_entry(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    if cfg!(windows) {
        let run = reg_value(
            link,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            product.name,
            p,
        )?;
        let approved = reg_value(
            link,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run",
            product.name,
            p,
        )?;
        let disabled = approved.as_deref().is_some_and(|text| {
            let data = text
                .split_whitespace()
                .skip_while(|w| *w != "REG_BINARY")
                .nth(1)
                .unwrap_or("");
            data.get(0..2)
                .and_then(|b| u8::from_str_radix(b, 16).ok())
                .is_some_and(|first| first & 1 == 1)
        });
        let present = run.is_some();
        return Ok(json!({"enabled": present && !disabled, "present": present}));
    }
    only_macos("startup_entry")?;
    let ran = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/osascript"),
        &[
            "-e",
            "tell application \"System Events\" to get the name of every login item",
        ],
        wait(p),
        "osascript",
    )?;
    let present = ran
        .stdout
        .split(',')
        .any(|name| name.trim() == product.name);
    Ok(json!({"enabled": present, "present": present}))
}

pub fn clipboard_read(link: &mut Link, p: &Params) -> Result<Value, String> {
    if cfg!(windows) {
        let text = powershell(link, PS_CLIPBOARD, p)?;
        return serde_json::from_str(&text)
            .map_err(|e| format!("the clipboard answer is not JSON: {e}: {text}"));
    }
    only_macos("clipboard_read")?;
    let info = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/osascript"),
        &["-e", "clipboard info"],
        wait(p),
        "osascript",
    )?
    .stdout;
    let format = if info.contains("furl") {
        "files"
    } else if info.contains("PNGf") || info.contains("TIFF") {
        "image"
    } else if info.contains("utf8") || info.contains("ut16") || info.contains("TEXT") {
        "text"
    } else {
        ""
    };
    let text = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/pbpaste"),
        &[],
        wait(p),
        "pbpaste",
    )?
    .stdout;
    Ok(json!({"format": format, "text": text}))
}

/// Put the text of the app's own `files`, under `root`, on the clipboard. `held` keeps what was
/// there for [`restore_clipboard`]; `kind` is the step kind's name.
pub fn clipboard_text(
    link: &mut Link,
    p: &Params,
    held: &mut Option<String>,
    kind: &str,
    root: &Path,
) -> Result<Value, String> {
    only_windows(kind)?;
    let mut chars = 0u64;
    let mut quoted = Vec::new();
    for file in str_list(p, "files")? {
        let path = paths::under(root, &file)?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        chars += text.chars().count() as u64;
        quoted.push(format!("'{}'", path.to_string_lossy().replace('\'', "''")));
    }
    let min = u64_of(p, "min_chars")?.unwrap_or(1);
    if chars < min {
        return Err(format!("the files hold {chars} characters, under {min}"));
    }
    if held.is_none() {
        *held = Some(powershell(link, "[string](Get-Clipboard -Raw)", p)?);
    }
    let script = format!(
        "Set-Clipboard -Value ((@({}) | ForEach-Object {{ Get-Content -Raw -Encoding UTF8 \
         -LiteralPath $_ }}) -join '')",
        quoted.join(",")
    );
    powershell(link, &script, p)?;
    Ok(json!({"chars": chars}))
}

pub fn restore_clipboard(link: &mut Link, held: &mut Option<String>) -> Result<(), String> {
    let Some(text) = held.take() else {
        return Ok(());
    };
    let script = format!("Set-Clipboard -Value '{}'", text.replace('\'', "''"));
    powershell(link, &script, &Params::new())?;
    Ok(())
}

pub fn github_latest_release(
    product: &Product,
    link: &mut Link,
    p: &Params,
) -> Result<Value, String> {
    let repo = req_str(p, "repo")?;
    let well_formed = repo.split('/').count() == 2
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    if !well_formed {
        return Err(format!("`repo` must be owner/name, got `{repo}`"));
    }
    let curl = if cfg!(windows) {
        paths::system32("curl.exe")?
    } else {
        PathBuf::from("/usr/bin/curl")
    };
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let agent = format!("User-Agent: {}", product.plugin);
    let ran = proc::run_ok(
        link,
        &curl,
        &[
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "20",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &agent,
            &url,
        ],
        wait(p),
        "curl",
    )?;
    let release: Value = serde_json::from_str(&ran.stdout)
        .map_err(|e| format!("GitHub's answer is not JSON: {e}"))?;
    Ok(json!({
        "tag": release["tag_name"],
        "name": release["name"],
        "published_at": release["published_at"],
        "url": release["html_url"],
    }))
}

pub fn macos_shortcuts_list(link: &mut Link, p: &Params) -> Result<Value, String> {
    only_macos("macos_shortcuts_list")?;
    let ran = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/shortcuts"),
        &["list"],
        wait(p),
        "shortcuts",
    )?;
    let names: Vec<&str> = ran
        .stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    Ok(json!({"shortcuts": names}))
}

pub fn dictionary_lookup(link: &mut Link, p: &Params) -> Result<Value, String> {
    only_macos("dictionary_lookup")?;
    let word = req_str(p, "word")?;
    if !word.chars().all(|c| c.is_alphabetic() || c == '-') {
        return Err(format!("`word` must be letters only, got `{word}`"));
    }
    let script = format!(
        "ObjC.import('CoreServices'); var w = '{word}'; var d = $.DCSCopyTextDefinition(null, \
         $(w), $.CFRangeMake(0, w.length)); d.isNil() ? '' : ObjC.unwrap(d)"
    );
    let ran = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/osascript"),
        &["-l", "JavaScript", "-e", &script],
        wait(p),
        "osascript",
    )?;
    Ok(json!({"word": word, "text": ran.stdout.trim()}))
}

fn tcc_db() -> Result<String, String> {
    let path = paths::user_home()?
        .join("Library")
        .join("Application Support")
        .join("com.apple.TCC")
        .join("TCC.db");
    Ok(path.to_string_lossy().into_owned())
}

fn tcc_query(link: &mut Link, sql: &str, p: &Params) -> Result<Vec<Vec<String>>, String> {
    let db = tcc_db()?;
    let ran = proc::run_ok(
        link,
        &PathBuf::from("/usr/bin/sqlite3"),
        &["-readonly", "-separator", "|", &db, sql],
        wait(p),
        "sqlite3",
    )?;
    Ok(ran
        .stdout
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.split('|').map(str::to_string).collect())
        .collect())
}

pub fn tcc_state(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    only_macos("tcc_state")?;
    let service = req_str(p, "service")?;
    let kind = match service {
        "accessibility" => "kTCCServiceAccessibility",
        "screen_recording" => "kTCCServiceScreenCapture",
        "automation" => "kTCCServiceAppleEvents",
        "full_disk_access" => "kTCCServiceSystemPolicyAllFiles",
        other => {
            return Err(format!(
                "`service` is not one {} uses: `{other}`",
                product.name
            ))
        }
    };
    let sql = format!(
        "select client, auth_value from access where service = '{kind}' and client like \
         '{}%'",
        product.bundle_prefix
    );
    let rows = tcc_query(link, &sql, p)?;
    let values: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.get(1).map(String::as_str))
        .collect();
    let state = if values.contains(&"2") {
        "granted"
    } else if values.contains(&"3") {
        "limited"
    } else if values.is_empty() {
        "not_determined"
    } else {
        "denied"
    };
    Ok(json!({"service": service, "state": state, "rows": rows.len()}))
}

fn bundle_id_shape(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

pub fn tcc_entries_for_removed_apps(link: &mut Link, p: &Params) -> Result<Value, String> {
    only_macos("tcc_entries_for_removed_apps")?;
    let rows = tcc_query(
        link,
        "select distinct client from access where client not like '/%' and client not like \
         'com.apple.%' limit 300",
        p,
    )?;
    let mdfind = PathBuf::from("/usr/bin/mdfind");
    let mut entries: Vec<String> = Vec::new();
    for client in rows.iter().filter_map(|r| r.first()) {
        if !bundle_id_shape(client) {
            continue;
        }
        let query = format!("kMDItemCFBundleIdentifier == \"{client}\"");
        let found = proc::run_ok(link, &mdfind, &[&query], wait(p), "mdfind")?;
        if found.stdout.trim().is_empty() {
            entries.push(client.clone());
        }
    }
    Ok(json!({"entries": entries}))
}

pub fn helper_registration(
    product: &Product,
    link: &mut Link,
    p: &Params,
) -> Result<Value, String> {
    only_macos("helper_registration")?;
    let ran = proc::run(
        link,
        &PathBuf::from("/bin/launchctl"),
        &["print".into(), format!("system/{}", product.helper_label)],
        None,
        wait(p),
        "launchctl",
    )?;
    let status = if ran.exit == 0 {
        "registered"
    } else {
        "not_registered"
    };
    Ok(json!({"status": status, "label": product.helper_label, "exit": ran.exit}))
}
