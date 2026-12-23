//! The registry side of the Windows inventory through `winreg`: the [`RegistryRead`] the leftover
//! scan and startup items take, and the Uninstall and UserAssist reads.

use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RegType,
};

use super::{Installed, RawUninstall, UNINSTALL, add_store_apps, assemble, running, usage};
use crate::apps::registry::{Hive, RegistryRead, Value, ValueKind, View};

const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";

pub struct WinRegistry;

impl WinRegistry {
    fn open(hive: Hive, view: View, path: &str) -> Option<RegKey> {
        let root = RegKey::predef(match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        });
        let flags = match view {
            View::Default => KEY_READ,
            View::Wow64 => KEY_READ | KEY_WOW64_64KEY,
            View::Wow32 => KEY_READ | KEY_WOW64_32KEY,
        };
        root.open_subkey_with_flags(path, flags).ok()
    }
}

impl RegistryRead for WinRegistry {
    fn subkey_names(&self, hive: Hive, view: View, path: &str) -> Option<Vec<String>> {
        let key = Self::open(hive, view, path)?;
        Some(key.enum_keys().flatten().collect())
    }

    fn values(&self, hive: Hive, view: View, path: &str) -> Option<Vec<Result<Value, ()>>> {
        let key = Self::open(hive, view, path)?;
        Some(
            key.enum_values()
                .map(|entry| {
                    entry
                        .map(|(name, value)| Value {
                            name,
                            kind: match value.vtype {
                                RegType::REG_SZ => ValueKind::String,
                                RegType::REG_EXPAND_SZ => ValueKind::ExpandString,
                                _ => ValueKind::Other,
                            },
                            bytes: value.bytes.to_vec(),
                        })
                        .map_err(|_| ())
                })
                .collect(),
        )
    }
}

fn read_value(key: &RegKey, name: &str) -> Option<String> {
    key.get_value::<String, _>(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn read_flag(key: &RegKey, name: &str) -> bool {
    key.get_value::<u32, _>(name)
        .map(|v| v != 0)
        .unwrap_or(false)
}

/// Every installed app, read-only, with `winreg`: the same inventory `read_installed` in the parent
/// reads through PowerShell, for a host that links the registry crate.
pub fn read_installed_native() -> Vec<Installed> {
    let views = [
        ("HKLM", RegKey::predef(HKEY_LOCAL_MACHINE), KEY_WOW64_64KEY),
        (
            "HKLM32",
            RegKey::predef(HKEY_LOCAL_MACHINE),
            KEY_WOW64_32KEY,
        ),
        ("HKCU", RegKey::predef(HKEY_CURRENT_USER), KEY_WOW64_64KEY),
    ];
    let mut raws: Vec<RawUninstall> = Vec::new();
    for (label, hive, view) in views {
        let Ok(root) = hive.open_subkey_with_flags(UNINSTALL, KEY_READ | view) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey_with_flags(&name, KEY_READ | view) else {
                continue;
            };
            let Some(display_name) = read_value(&key, "DisplayName") else {
                continue;
            };
            raws.push(RawUninstall {
                label: label.to_string(),
                key_name: name,
                display_name,
                version: read_value(&key, "DisplayVersion"),
                uninstall: read_value(&key, "UninstallString"),
                publisher: read_value(&key, "Publisher"),
                install_location: read_value(&key, "InstallLocation"),
                size_kb: key.get_value::<u32, _>("EstimatedSize").unwrap_or(0),
                system_component: read_flag(&key, "SystemComponent"),
                no_remove: read_flag(&key, "NoRemove"),
                has_parent: read_value(&key, "ParentKeyName").is_some()
                    || read_value(&key, "ParentDisplayName").is_some(),
                release_type: read_value(&key, "ReleaseType"),
                display_icon: read_value(&key, "DisplayIcon"),
            });
        }
    }
    let mut out = assemble(raws);
    add_store_apps(&mut out);
    usage::apply(&mut out, &launches());
    running::apply(&mut out);
    out
}

fn launches() -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = Vec::new();
    let Ok(root) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(USER_ASSIST, KEY_READ)
    else {
        return out;
    };
    for guid in root.enum_keys().flatten() {
        let Ok(count) = root.open_subkey_with_flags(format!(r"{guid}\Count"), KEY_READ) else {
            continue;
        };
        for (name, value) in count.enum_values().flatten() {
            if let Some(launch) = usage::launch(&name, &value.bytes) {
                out.push(launch);
            }
        }
    }
    out
}
