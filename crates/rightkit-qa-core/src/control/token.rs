use crate::util::{err, Error, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Launcher-set variable naming the user-only token file: the same variable `pool::world_env`
/// puts in every process environment of a scenario world (`pool::ENV_CONTROL_TOKEN_FILE`), so a
/// launch that passes the world's environment on needs no translation. Its value is a path,
/// never the token, which is why `check_env` lets this one key through its credential-name
/// refusal.
pub const ENV_AUTH_FILE: &str = "RIGHTKIT_QA_CONTROL_TOKEN_FILE";
/// Request parameter that carries the token on every order.
pub const PARAM: &str = "rkAuth";
/// Error code of a refused order.
pub const REFUSED_CODE: &str = "unauthorized";
/// Token length in lowercase hex characters (32 random bytes).
pub const HEX_LEN: usize = 64;

/// Why an order was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The order carries no token.
    Missing,
    /// The order carries a token that is not this run's.
    Mismatch,
    /// The server names no token file, so it can authorize no order (fail closed).
    Unnamed,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Refusal::Missing => {
                "this control server requires the per-run control token; the order carries none"
            }
            Refusal::Mismatch => "the order's control token is not this run's token",
            Refusal::Unnamed => {
                "this control server names no control token file (RIGHTKIT_QA_CONTROL_TOKEN_FILE); it refuses every order"
            }
        }
    }
}

fn well_formed(t: &str) -> bool {
    t.len() == HEX_LEN
        && t.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A fresh token: 32 bytes from the operating system's random source, as lowercase hex.
pub fn mint() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b)
        .map_err(|e| Error(format!("no operating system random source: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Mint a token and write it to `path` as an owner-only file (the temp inode is owner-only from
/// creation, so the token is never visible with a broader mode). Returns the token. The world
/// directory must already exist.
pub fn write_file(path: &Path) -> Result<String> {
    let t = mint()?;
    rightkit_fs::private::write_private_file(path, t.as_bytes()).map_err(|e| {
        Error(format!(
            "cannot write the control token file {}: {e}",
            path.display()
        ))
    })?;
    rightkit_fs::private::verify_owner_only(path).map_err(|e| {
        Error(format!(
            "the control token file {} is not owner-only after writing: {e}",
            path.display()
        ))
    })?;
    Ok(t)
}

/// Write the owner door's launch file at `path`: the token on the first line, then `hidden`,
/// `mute` and, when given, `label` (rightkit-control protocol 2 reads the launch options here,
/// never from the environment). `token` reuses a caller's token; `None` mints one. Owner-only
/// like [`write_file`]. Returns the token.
pub fn write_launch_file(
    path: &Path,
    token: Option<&str>,
    hidden: bool,
    mute: bool,
    label: Option<&str>,
) -> Result<String> {
    let t = match token {
        Some(t) if well_formed(t) => t.to_string(),
        Some(_) => {
            return err(format!(
                "the caller's control token is not a {HEX_LEN}-character lowercase hex token"
            ))
        }
        None => mint()?,
    };
    let mut text = format!(
        "{t}\nhidden={}\nmute={}\n",
        u8::from(hidden),
        u8::from(mute)
    );
    if let Some(label) = label {
        let label = label.trim();
        if label.is_empty() || label.contains(['\n', '\r', '=']) {
            return err(format!(
                "the window label {label:?} cannot be written to the launch file"
            ));
        }
        text.push_str(&format!("label={label}\n"));
    }
    rightkit_fs::private::write_private_file(path, text.as_bytes()).map_err(|e| {
        Error(format!(
            "cannot write the control token file {}: {e}",
            path.display()
        ))
    })?;
    rightkit_fs::private::verify_owner_only(path).map_err(|e| {
        Error(format!(
            "the control token file {} is not owner-only after writing: {e}",
            path.display()
        ))
    })?;
    Ok(t)
}

/// Read the token from `path`: the first non-empty line, so a launch file's option lines
/// after it are allowed. Fails closed: a relative path, a path with `.` or `..`, a file that is
/// not owner-only and owned by this user, or a first line that is not a 64-hex token.
pub fn read_file(path: &Path) -> Result<String> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return err(format!(
            "the control token file must be an absolute path without . or .. components: {}",
            path.display()
        ));
    }
    rightkit_fs::private::verify_owner_only(path).map_err(|e| {
        Error(format!(
            "the control token file {} is not usable: {e}",
            path.display()
        ))
    })?;
    let text = std::fs::read_to_string(path).map_err(|e| {
        Error(format!(
            "cannot read the control token file {}: {e}",
            path.display()
        ))
    })?;
    let t = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if !well_formed(t) {
        return err(format!(
            "the control token file {} does not hold a {HEX_LEN}-character lowercase hex token",
            path.display()
        ));
    }
    Ok(t.to_string())
}

/// Server side: the token this process must require, from the value of [`ENV_AUTH_FILE`].
/// `Ok(None)` when it is unset or blank (no token is required); an error when it is set and the
/// file cannot be used, so the server never starts open by accident.
pub fn load(env_value: Option<&str>) -> Result<Option<String>> {
    match env_value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(p) => read_file(Path::new(p)).map(Some),
    }
}

/// [`load`] for this process's environment.
pub fn from_env() -> Result<Option<String>> {
    load(std::env::var(ENV_AUTH_FILE).ok().as_deref())
}

/// Client side: `params` with the token attached under [`PARAM`]. `None` leaves them alone.
pub fn with_token(mut params: Value, token: Option<&str>) -> Value {
    let Some(t) = token else { return params };
    if params.is_null() {
        params = json!({});
    }
    if let Value::Object(m) = &mut params {
        m.insert(PARAM.into(), Value::String(t.to_string()));
    }
    params
}

fn eq_constant_time(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// The token file a launch names (N2): the workspace's value first (the world's file on the
/// journeys path, where `launch_env` copies the workspace environment), then the caller's
/// `spec_env`. `None` means the launch mints one. Only the path is compared, never read here.
pub fn named_for_launch(
    ws_env: &std::collections::BTreeMap<String, String>,
    spec_env: &[(String, String)],
) -> Result<Option<PathBuf>> {
    // A named value is never blanked here: an empty name reaches `read_file` and fails closed.
    let from_ws = ws_env.get(ENV_AUTH_FILE).map(PathBuf::from);
    let from_spec = spec_env
        .iter()
        .rev()
        .find(|(k, _)| k == ENV_AUTH_FILE)
        .map(|(_, v)| PathBuf::from(v));
    match (from_ws, from_spec) {
        // Two different files cannot both be the launch's token: report it, never pick one.
        (Some(a), Some(b)) if a != b => err(format!(
            "the workspace environment names control token file {} and the launch spec names {}; a launch has one {ENV_AUTH_FILE}",
            a.display(),
            b.display()
        )),
        (Some(a), _) => Ok(Some(a)),
        (None, b) => Ok(b),
    }
}

/// Leave exactly one [`ENV_AUTH_FILE`] entry in `env`, naming `path`.
pub fn set_one(env: &mut Vec<(String, String)>, path: &Path) {
    env.retain(|(k, _)| k != ENV_AUTH_FILE);
    env.push((
        ENV_AUTH_FILE.to_string(),
        path.to_string_lossy().into_owned(),
    ));
}

/// Client side, one launch: the token it holds and the file it names to the app (ADR-0001 D-e and
/// item 7). A launch that names a token file (`named`) reads it, failing closed on an unusable
/// file. A launch that names none (the legacy, non-journeys path) mints a token into `run_root` as
/// `control-<stem>.token` and names that file itself. Either way the launch holds a token.
pub fn for_launch(named: Option<&Path>, run_root: &Path, stem: &str) -> Result<(String, PathBuf)> {
    if let Some(path) = named {
        return Ok((read_file(path)?, path.to_path_buf()));
    }
    if !run_root.is_absolute() {
        return err(format!(
            "the run root must be an absolute path to hold a control token: {}",
            run_root.display()
        ));
    }
    let path = run_root.join(format!("control-{stem}.token"));
    let t = write_file(&path)?;
    Ok((t, path))
}

/// Server side: does this order carry the token the server requires? `expected` `None` means no
/// token file was named, and every order is refused (fail closed, ADR-0001 item 7). The
/// comparison does not stop at the first differing byte.
pub fn authorize(expected: Option<&str>, params: &Value) -> std::result::Result<(), Refusal> {
    let Some(want) = expected else {
        return Err(Refusal::Unnamed);
    };
    match params.get(PARAM).and_then(Value::as_str) {
        None => Err(Refusal::Missing),
        Some(got) if eq_constant_time(got.as_bytes(), want.as_bytes()) => Ok(()),
        Some(_) => Err(Refusal::Mismatch),
    }
}
