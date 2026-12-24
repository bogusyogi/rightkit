//! An exe icon without a manifest, compiled with the Windows SDK's own `rc.exe`: no resource
//! crate, and a missing SDK or icon fails the build.

use std::env::var_os;
use std::fs;
use std::path::{Path, PathBuf};

/// Compiles the icon at `icon` (relative to the package) into the binary `bin` and passes it
/// `link_args`. `OUT_DIR/<stem>.rc` and `.res` are written. Does nothing when the target is not
/// Windows.
pub fn embed_icon(bin: &str, stem: &str, icon: &str, link_args: &[&str]) -> Result<(), String> {
    println!("cargo:rerun-if-changed={icon}");
    for var in ["WindowsSdkVerBinPath", "WindowsSdkDir", "ProgramFiles(x86)"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    if var_os("CARGO_CFG_TARGET_OS").is_none_or(|os| os != "windows") {
        return Ok(());
    }

    let out_dir = PathBuf::from(var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let manifest_dir =
        PathBuf::from(var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR is not set")?);
    let found = fs::canonicalize(manifest_dir.join(icon))
        .map_err(|e| format!("icon {icon} not found: {e}"))?;
    let found = found.to_string_lossy().into_owned();
    let found = found
        .strip_prefix(r"\\?\")
        .unwrap_or(&found)
        .replace('\\', "\\\\");

    let script = out_dir.join(format!("{stem}.rc"));
    let res = out_dir.join(format!("{stem}.res"));
    fs::write(&script, format!("1 ICON \"{found}\"\n"))
        .map_err(|e| format!("write {}: {e}", script.display()))?;

    let rc = find_rc().ok_or(
        "rc.exe not found: install the Windows 10/11 SDK (or run from a Developer prompt so WindowsSdkVerBinPath is set)",
    )?;
    let status = rightkit_child_process::command_std(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(&script)
        .status()
        .map_err(|e| format!("run {}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} failed with {status}", rc.display()));
    }
    println!("cargo:rustc-link-arg-bin={bin}={}", res.display());
    for arg in link_args {
        println!("cargo:rustc-link-arg-bin={bin}={arg}");
    }
    Ok(())
}

fn find_rc() -> Option<PathBuf> {
    if let Some(dir) = var_os("WindowsSdkVerBinPath") {
        let rc = Path::new(&dir).join("x64").join("rc.exe");
        if rc.is_file() {
            return Some(rc);
        }
    }
    let roots = [
        var_os("WindowsSdkDir").map(PathBuf::from),
        kits_root_from_registry(),
        var_os("ProgramFiles(x86)").map(|p| Path::new(&p).join("Windows Kits").join("10")),
        Some(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10")),
    ];
    roots
        .into_iter()
        .flatten()
        .find_map(|root| highest_rc(&root.join("bin")))
}

fn kits_root_from_registry() -> Option<PathBuf> {
    let system_root = var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let reg = Path::new(&system_root).join("System32").join("reg.exe");
    let out = rightkit_child_process::command_std(reg)
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots",
            "/v",
            "KitsRoot10",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| {
            let (_, value) = line.split_once("REG_SZ")?;
            Some(PathBuf::from(value.trim()))
        })
}

fn highest_rc(bin: &Path) -> Option<PathBuf> {
    let mut versions: Vec<(Vec<u32>, PathBuf)> = fs::read_dir(bin)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let parts: Option<Vec<u32>> = name.split('.').map(|p| p.parse().ok()).collect();
            Some((parts?, entry.path()))
        })
        .collect();
    versions.sort();
    versions
        .into_iter()
        .rev()
        .map(|(_, dir)| dir.join("x64").join("rc.exe"))
        .find(|rc| rc.is_file())
}
