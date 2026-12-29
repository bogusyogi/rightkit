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
    /// The suite folder of a private session, apart from the installed apps. `None` is the user's own.
    pub suite: Option<PathBuf>,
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
        suite: None,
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
            "suite" if Path::new(value).is_absolute() => launch.suite = Some(PathBuf::from(value)),
            "suite" => {
                return Err(
                    "the control token file names a suite folder that is not an absolute path"
                        .to_string(),
                )
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `{ PARAM: v }`.
    fn keyed(v: Value) -> Value {
        let mut m = serde_json::Map::new();
        m.insert(PARAM.into(), v);
        Value::Object(m)
    }

    #[test]
    fn a_token_less_order_is_refused_and_a_wrong_one_too() {
        let want = "a".repeat(HEX_LEN);
        for params in [json!({"x": 1}), json!({}), Value::Null] {
            assert_eq!(authorize(&want, &params), Err(Refusal::Missing));
        }
        assert_eq!(
            authorize(&want, &keyed(json!(7))),
            Err(Refusal::Missing),
            "a non-string token is no token"
        );
        assert_eq!(
            authorize(&want, &keyed(json!("b".repeat(HEX_LEN)))),
            Err(Refusal::Mismatch)
        );
        assert_eq!(
            authorize(&want, &keyed(json!("a"))),
            Err(Refusal::Mismatch),
            "a prefix is not the token"
        );
        assert_eq!(authorize(&want, &keyed(json!(want.clone()))), Ok(()));
    }

    #[test]
    fn the_right_token_is_admitted_and_stripped_before_routing() {
        let want = "a".repeat(HEX_LEN);
        let mut order = json!({"x": 3, "y": 4});
        order[PARAM] = json!(want.clone());
        assert_eq!(authorize(&want, &order), Ok(()));
        assert_eq!(
            without_token(&order),
            json!({"x": 3, "y": 4}),
            "routes never see the token"
        );
    }

    #[test]
    fn only_64_lowercase_hex_is_a_well_formed_token() {
        assert!(well_formed(&"0123456789abcdef".repeat(4)));
        assert!(
            !well_formed(&"A".repeat(HEX_LEN)),
            "uppercase is not the minted form"
        );
        assert!(!well_formed(&"a".repeat(HEX_LEN - 1)));
        assert!(!well_formed(&format!("{}g", "a".repeat(HEX_LEN - 1))));
    }

    #[test]
    fn an_unset_or_blank_variable_requires_no_token_but_a_bad_file_is_an_error() {
        assert_eq!(load(None).unwrap(), None);
        assert_eq!(load(Some("")).unwrap(), None);
        assert_eq!(load(Some("   ")).unwrap(), None);
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        // missing file, relative path, `..` path, short content: the server must not start open
        assert!(load(Some(root.join("absent.token").to_str().unwrap())).is_err());
        assert!(load(Some("control.token")).is_err());
        let dotted = root.join("sub").join("..").join("x.token");
        assert!(load(Some(dotted.to_str().unwrap())).is_err());
        let short = root.join("short.token");
        rightkit_fs::private::write_private_text(&short, "abc123").unwrap();
        assert!(load(Some(short.to_str().unwrap())).is_err());
        let upper = root.join("upper.token");
        rightkit_fs::private::write_private_text(&upper, &"A".repeat(HEX_LEN)).unwrap();
        assert!(load(Some(upper.to_str().unwrap())).is_err());
    }

    #[test]
    fn a_named_token_file_is_read_back_exactly() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().canonicalize().unwrap().join("control.token");
        let token = "c".repeat(HEX_LEN);
        rightkit_fs::private::write_private_text(&f, &format!("{token}\nhidden=1\n")).unwrap();
        let launch = load(Some(f.to_str().unwrap())).unwrap().unwrap();
        assert_eq!(launch.token, token);
        assert!(launch.hidden);
    }

    #[cfg(unix)]
    #[test]
    fn a_world_readable_token_file_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().canonicalize().unwrap().join("control.token");
        rightkit_fs::private::write_private_text(&f, &"a".repeat(HEX_LEN)).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(Some(f.to_str().unwrap())).is_err());
    }
}
