use rightkit_fs::private::verify_owner_only;
use serde_json::Value;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub token: String,
    pub hidden: bool,
    pub mute: bool,
    pub window_label: Option<String>,
    /// The only program that may send orders to a dev entry session.
    pub tester: Option<PathBuf>,
}

fn switch(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!(
            "the control token file sets {key}={value}; only 0 and 1 are accepted"
        )),
    }
}

pub fn parse(text: &str) -> Result<Launch, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let token = lines.next().unwrap_or("");
    if !well_formed(token) {
        return Err(format!(
            "the control token file's first line is not a {HEX_LEN}-character lowercase hex token"
        ));
    }
    let mut launch = Launch {
        token: token.to_string(),
        hidden: false,
        mute: false,
        window_label: None,
        tester: None,
    };
    for line in lines {
        let (key, value) = line.split_once('=').ok_or_else(|| {
            format!("the control token file has a line that is not key=value: {line:?}")
        })?;
        match key {
            "hidden" => launch.hidden = switch(key, value)?,
            "mute" => launch.mute = switch(key, value)?,
            "label" if value.is_empty() => {
                return Err("the control token file sets an empty window label".to_string())
            }
            "label" => launch.window_label = Some(value.to_string()),
            "tester" => launch.tester = Some(PathBuf::from(value)),
            _ => {
                return Err(format!(
                    "the control token file sets an unknown launch option {key:?}"
                ))
            }
        }
    }
    Ok(launch)
}

fn read_file(path: &Path) -> Result<Launch, String> {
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
    parse(&text).map_err(|e| format!("{e} ({})", path.display()))
}

pub fn load(env_value: Option<&str>) -> Result<Option<Launch>, String> {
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
