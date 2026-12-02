use rightkit_fs::private::verify_owner_only;
use serde_json::Value;
use std::path::Path;

pub const ENV_AUTH_FILE: &str = "RIGHTKIT_QA_CONTROL_TOKEN_FILE";
pub const PARAM: &str = "rkAuth";
pub const REFUSED_CODE: &str = "unauthorized";
const HEX_LEN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Missing,
    Mismatch,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Refusal::Missing => {
                "this control server requires the per-run control token; the order carries none"
            }
            Refusal::Mismatch => "the order's control token is not this run's token",
        }
    }
}

fn well_formed(t: &str) -> bool {
    t.len() == HEX_LEN
        && t.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn eq_constant_time(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn read_file(path: &Path) -> Result<String, String> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(format!(
            "the control token file must be an absolute path without . or .. components: {}",
            path.display()
        ));
    }
    verify_owner_only(path).map_err(|e| {
        format!(
            "the control token file {} is not usable: {e}",
            path.display()
        )
    })?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the control token file {}: {e}", path.display()))?;
    let t = text.trim();
    if !well_formed(t) {
        return Err(format!(
            "the control token file {} does not hold a {HEX_LEN}-character lowercase hex token",
            path.display()
        ));
    }
    Ok(t.to_string())
}

pub fn load(env_value: Option<&str>) -> Result<Option<String>, String> {
    match env_value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(p) => read_file(Path::new(p)).map(Some),
    }
}

pub fn authorize(expected: &str, params: &Value) -> Result<(), Refusal> {
    match params.get(PARAM).and_then(Value::as_str) {
        None => Err(Refusal::Missing),
        Some(got) if eq_constant_time(got.as_bytes(), expected.as_bytes()) => Ok(()),
        Some(_) => Err(Refusal::Mismatch),
    }
}

pub fn without_token(params: &Value) -> Value {
    let mut stripped = params.clone();
    if let Some(map) = stripped.as_object_mut() {
        map.remove(PARAM);
    }
    stripped
}
