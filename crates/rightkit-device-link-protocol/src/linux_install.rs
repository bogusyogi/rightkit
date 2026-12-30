//! Reading a release's Linux digest manifest and writing the verified install command for a guest.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::join_token::JOIN_PREFIX;

pub const ARCHES: [&str; 2] = ["x86_64", "aarch64"];
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
pub const MAX_BUNDLE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxArtifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub glibc: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinuxOffer {
    pub artifacts: Vec<(String, LinuxArtifact)>,
    pub problems: Vec<String>,
}

fn url_ok(url: &str) -> bool {
    url.len() <= 2048
        && url.starts_with("https://")
        && url.len() > "https://".len()
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~:/%+=@?&".contains(&b))
}

fn glibc_ok(v: &str) -> bool {
    let mut parts = v.split('.');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [a, b]
        .iter()
        .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|c| c.is_ascii_digit()))
}

fn read_artifact(entry: &Value, url: Option<&Value>) -> Result<LinuxArtifact, String> {
    let url = url
        .and_then(Value::as_str)
        .ok_or("no download URL")?
        .to_string();
    if !url_ok(&url) {
        return Err("url is not a plain https address".into());
    }
    let sha256 = entry
        .get("sha256")
        .and_then(Value::as_str)
        .ok_or("no sha256")?
        .to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("sha256 is not 64 hex characters".into());
    }
    let size = entry.get("size").and_then(Value::as_u64).ok_or("no size")?;
    if size == 0 || size > MAX_BUNDLE_BYTES {
        return Err("size is out of range".into());
    }
    let glibc = entry
        .get("glibc")
        .and_then(Value::as_str)
        .ok_or("no glibc floor")?
        .to_string();
    if !glibc_ok(&glibc) {
        return Err("glibc floor is not like 2.31".into());
    }
    Ok(LinuxArtifact {
        url,
        sha256,
        size,
        glibc,
    })
}

/// `app` is the name the manifest must carry.
pub fn parse_manifest(manifest: &str, urls: &str, app: &str) -> Result<LinuxOffer, String> {
    if manifest.len() as u64 > MAX_MANIFEST_BYTES || urls.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("the Linux digest manifest is too large".into());
    }
    let value: Value =
        serde_json::from_str(manifest).map_err(|_| "the Linux digest manifest is not JSON")?;
    if value.get("schema").and_then(Value::as_str) != Some("rightkit.linux-artifacts/1")
        || value.get("app").and_then(Value::as_str) != Some(app)
    {
        return Err(format!(
            "the Linux digest manifest is not rightkit.linux-artifacts/1 for {app}"
        ));
    }
    let listed: &Map<String, Value> = value
        .get("artifacts")
        .and_then(Value::as_object)
        .ok_or("the Linux digest manifest has no artifacts")?;
    let urls: Value = serde_json::from_str(urls).unwrap_or(Value::Null);
    let mut offer = LinuxOffer::default();
    for arch in ARCHES {
        let Some(entry) = listed.get(arch) else {
            continue;
        };
        match read_artifact(entry, urls.get(arch)) {
            Ok(artifact) => offer.artifacts.push((arch.to_string(), artifact)),
            Err(why) => offer.problems.push(format!("{arch}: {why}")),
        }
    }
    if offer.artifacts.is_empty() && offer.problems.is_empty() {
        return Err("the Linux digest manifest lists no x86_64 or aarch64 artifact".into());
    }
    Ok(offer)
}

/// The command an owner pastes on the Linux computer. `bundle_files` is every file the download
/// must hold, `install.sh` among them; `heredoc` is the line that ends the pass on its stdin.
pub fn command(
    arch: &str,
    artifact: &LinuxArtifact,
    pass: &str,
    bundle_files: &[&str],
    heredoc: &str,
) -> Result<String, String> {
    if !ARCHES.contains(&arch) {
        return Err("unknown architecture".into());
    }
    if !pass.starts_with(JOIN_PREFIX)
        || !pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-._~%".contains(&b))
    {
        return Err(format!(
            "the guest pass is not a plain {} token",
            JOIN_PREFIX.split(':').next().unwrap_or_default()
        ));
    }
    if !url_ok(&artifact.url) {
        return Err("url is not a plain https address".into());
    }
    let (url, sha, size, glibc) = (
        &artifact.url,
        &artifact.sha256,
        artifact.size,
        &artifact.glibc,
    );
    let names = bundle_files.join(" ");
    Ok(format!(
        r#"(
set -eu
umask 077
[ "$(uname -m)" = {arch} ] || {{ echo "this command is for {arch}; this computer is $(uname -m)" >&2; exit 1; }}
have=$(ldd --version 2>&1 | head -n 1 | grep -Eo '[0-9]+\.[0-9]+$' || true)
[ -n "$have" ] || {{ echo "refused: cannot read this computer's glibc version (musl or no ldd)" >&2; exit 1; }}
[ "$(printf '%s\n%s\n' {glibc} "$have" | sort -V | head -n 1)" = {glibc} ] || {{ echo "refused: glibc $have is older than the {glibc} this build needs" >&2; exit 1; }}
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --max-time 1800 --max-filesize {size} -o "$d/b.tgz" '{url}'
[ "$(wc -c < "$d/b.tgz" | tr -d ' ')" = {size} ] || {{ echo "refused: the download is not {size} bytes" >&2; exit 1; }}
printf '%s  %s\n' '{sha}' "$d/b.tgz" | sha256sum -c - >/dev/null || {{ echo "refused: the download does not match the digest in this command" >&2; exit 1; }}
tar -tzf "$d/b.tgz" > "$d/list"
[ "$(wc -l < "$d/list" | tr -d ' ')" = {count} ] && [ "$(sort -u "$d/list" | wc -l | tr -d ' ')" = {count} ] || {{ echo "refused: the bundle must hold each of {names} exactly once" >&2; exit 1; }}
while IFS= read -r n; do case "$n" in {cases}) ;; *) echo "refused: unexpected file in the bundle: $n" >&2; exit 1 ;; esac; done < "$d/list"
mkdir "$d/x"
( ulimit -f 1048576; tar -xzf "$d/b.tgz" -C "$d/x" --no-same-owner --no-same-permissions {names} )
[ "$(find "$d/x" -mindepth 1 | wc -l | tr -d ' ')" = {count} ] || {{ echo "refused: the bundle unpacked to more than {names}" >&2; exit 1; }}
for n in {names}; do [ -f "$d/x/$n" ] && [ ! -L "$d/x/$n" ] && [ "$(stat -c %h "$d/x/$n")" = 1 ] || {{ echo "refused: $n in the bundle is not a plain file" >&2; exit 1; }}; done
sh "$d/x/install.sh" --sha256 {sha} --token-stdin "$d/b.tgz" <<'{heredoc}'
{pass}
{heredoc}
)"#,
        cases = bundle_files.join(" | "),
        count = bundle_files.len(),
    ))
}
/// The guest install offer per architecture, from the manifests published beside this build.
pub fn guest_offer(
    dir: &Path,
    pass: &str,
    app: &str,
    bundle_files: &[&str],
    heredoc: &str,
) -> Result<Value, String> {
    let read = |name: &str| -> Result<String, String> {
        let path = dir.join(name);
        let meta = std::fs::metadata(&path).map_err(|_| {
            format!("no Linux build is published with this install ({name} is missing)")
        })?;
        if meta.len() > MAX_MANIFEST_BYTES {
            return Err(format!("{name} is too large"));
        }
        std::fs::read_to_string(&path).map_err(|_| format!("{name} cannot be read"))
    };
    let offer = parse_manifest(
        &read("linux-artifacts.json")?,
        &read("linux-artifact-urls.json")?,
        app,
    )?;
    let mut out = serde_json::Map::new();
    for (arch, artifact) in &offer.artifacts {
        let command = command(arch, artifact, pass, bundle_files, heredoc)?;
        out.insert(
            arch.clone(),
            json!({
                "url": artifact.url,
                "sha256": artifact.sha256,
                "size": artifact.size,
                "glibc": artifact.glibc,
                "command": command,
            }),
        );
    }
    if out.is_empty() {
        return Err(offer.problems.join("; "));
    }
    Ok(Value::Object(out))
}
