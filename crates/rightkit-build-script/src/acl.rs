//! The app's Tauri ACL commands, without a hand copy of the shared packages' names.
//!
//! A package with a `links` key publishes its command groups from its build script
//! (`DEP_<LINKS>_COMMANDS`, `group:command,command;…`). This declares them all beside the app's own
//! and writes one permission set per group, so a capability grants `rk-update` rather than each
//! command. A command that no capability grants stays denied.

use std::io;
use std::path::Path;

/// What `tauri_build::AppManifest` takes: `.commands(acl.commands)` and
/// `.permissions_path_pattern(acl.permissions)`.
#[derive(Debug)]
pub struct AppAcl {
    pub commands: &'static [&'static str],
    pub permissions: &'static str,
}

/// `packages` are the `links` names of direct dependencies (`rightkit_tauri_shell`, …); `own` are the
/// app's commands. Fails when a named package published nothing, so a list never silently shrinks.
pub fn app_acl(packages: &[&str], own: &[&str]) -> io::Result<AppAcl> {
    let mut published = Vec::new();
    for package in packages {
        let variable = format!("DEP_{}_COMMANDS", package.to_ascii_uppercase());
        let value = std::env::var(&variable).map_err(|_| {
            io::Error::other(format!(
                "{variable} is not set: {package} must be a direct dependency with its commands enabled"
            ))
        })?;
        published.extend(parse_groups(&value));
    }
    let out = std::env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("OUT_DIR is not set"))?;
    let path = Path::new(&out).join("rightkit-permission-sets.toml");
    let sets = permission_sets(&published);
    // Cargo reruns a build script when a file it read changed, so an unchanged one is not rewritten.
    if std::fs::read_to_string(&path).ok().as_deref() != Some(sets.as_str()) {
        std::fs::write(&path, sets)?;
    }
    let commands: Vec<&'static str> = published
        .into_iter()
        .flat_map(|(_, commands)| commands)
        .chain(own.iter().map(|command| (*command).to_owned()))
        .map(|command| &*command.leak())
        .collect();
    Ok(AppAcl {
        commands: commands.leak(),
        permissions: path
            .to_str()
            .ok_or_else(|| io::Error::other("OUT_DIR is not UTF-8"))?
            .to_owned()
            .leak(),
    })
}

fn parse_groups(value: &str) -> Vec<(String, Vec<String>)> {
    value
        .split(';')
        .filter_map(|group| group.split_once(':'))
        .map(|(name, commands)| {
            let commands = commands.split(',').map(str::to_owned).collect();
            (name.to_owned(), commands)
        })
        .collect()
}

fn permission_sets(groups: &[(String, Vec<String>)]) -> String {
    groups
        .iter()
        .map(|(name, commands)| {
            let allows: String = commands
                .iter()
                .map(|command| format!("  \"allow-{}\",\n", command.replace('_', "-")))
                .collect();
            format!(
                "[[set]]\nidentifier = \"{name}\"\ndescription = \"Every command of {name}.\"\npermissions = [\n{allows}]\n\n"
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_group_becomes_a_set_of_allows() {
        let groups = parse_groups("rk-update:rightkit_update_check,rightkit_update_set_busy");
        assert_eq!(
            permission_sets(&groups),
            "[[set]]\nidentifier = \"rk-update\"\ndescription = \"Every command of rk-update.\"\npermissions = [\n  \"allow-rightkit-update-check\",\n  \"allow-rightkit-update-set-busy\",\n]\n\n"
        );
    }
}
