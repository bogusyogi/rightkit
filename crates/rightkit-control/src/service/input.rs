use super::native;
use rightkit_automation::keys::appkit as keys;
use serde_json::Value;
use std::time::Duration;
use tauri::{Runtime, WebviewWindow};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mouse {
    Down,
    Up,
    Move,
    Drag,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyEv {
    Key {
        down: bool,
        code: u16,
        chars: String,
        flags: u64,
    },
    #[cfg(windows)]
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEv {
    pub kind: Mouse,
    pub button: Button,
    pub x: f64,
    pub y: f64,
    pub clicks: i64,
    pub flags: u64,
}

const TYPE_CHUNK_EVENTS: usize = 128;
const MAX_PACE_MS: u64 = 5000;

pub fn pause(ms: u64) {
    if ms == 0 {
        return;
    }
    std::thread::sleep(Duration::from_millis(ms));
}

pub fn type_events(c: char) -> Vec<KeyEv> {
    let s = c.to_string();
    #[cfg(windows)]
    if !c.is_ascii() {
        return vec![KeyEv::Text(s)];
    }
    let code = keys::chord(&s.to_lowercase())
        .map(|(k, _)| k)
        .unwrap_or(0xFF);
    let flags = if c.is_uppercase() {
        keys::FLAG_SHIFT
    } else {
        0
    };
    vec![
        KeyEv::Key {
            down: true,
            code,
            chars: s.clone(),
            flags,
        },
        KeyEv::Key {
            down: false,
            code,
            chars: s,
            flags,
        },
    ]
}

fn mouse_seq<R: Runtime>(win: &WebviewWindow<R>, evs: &[MouseEv], pace: u64) -> Result<(), String> {
    if pace == 0 {
        return native::mouse_batch(win, evs);
    }
    for (i, e) in evs.iter().enumerate() {
        if i > 0 {
            pause(pace);
        }
        native::mouse(win, e.kind, e.button, e.x, e.y, e.clicks, e.flags)?;
    }
    Ok(())
}

fn key_seq<R: Runtime>(win: &WebviewWindow<R>, evs: &[KeyEv], pace: u64) -> Result<(), String> {
    if pace == 0 {
        return native::keys(win, evs);
    }
    for (i, e) in evs.iter().enumerate() {
        if i > 0 {
            pause(pace);
        }
        native::keys(win, std::slice::from_ref(e))?;
    }
    Ok(())
}

pub fn mouse_settled<R: Runtime>(
    win: &WebviewWindow<R>,
    evs: &[MouseEv],
    pace: u64,
) -> Result<(), String> {
    if evs.is_empty() {
        return Ok(());
    }
    mouse_seq(win, evs, pace)
}

pub fn keys_settled<R: Runtime>(
    win: &WebviewWindow<R>,
    evs: &[KeyEv],
    pace: u64,
) -> Result<(), String> {
    if pace > 0 {
        return key_seq(win, evs, pace);
    }
    for chunk in evs.chunks(TYPE_CHUNK_EVENTS) {
        key_seq(win, chunk, 0)?;
    }
    Ok(())
}

pub fn pace_ms(params: &Value) -> Result<u64, String> {
    match params.get("paceMs") {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= MAX_PACE_MS)
            .ok_or_else(|| format!("'paceMs' must be an integer in 0..={MAX_PACE_MS}")),
    }
}

pub fn pointer_button(params: &Value) -> Result<Button, String> {
    match params.get("button").and_then(Value::as_str) {
        None if params.get("button").is_none() => Ok(Button::Left),
        Some("left") => Ok(Button::Left),
        Some("right") => Ok(Button::Right),
        _ => Err("button must be 'left' or 'right'".into()),
    }
}

pub fn pointer_flags(params: &Value) -> Result<u64, String> {
    let Some(value) = params.get("modifiers") else {
        return Ok(0);
    };
    let modifiers = value.as_array().ok_or("modifiers must be an array")?;
    let mut flags = 0;
    for modifier in modifiers {
        let modifier = modifier.as_str().ok_or("modifier must be a string")?;
        flags |= match modifier.to_ascii_lowercase().as_str() {
            "shift" => keys::FLAG_SHIFT,
            "cmd" | "command" | "meta" => keys::FLAG_CMD,
            "alt" | "option" => keys::FLAG_ALT,
            "ctrl" | "control" => keys::FLAG_CTRL,
            _ => return Err(format!("unknown modifier '{modifier}'")),
        };
    }
    Ok(flags)
}

pub fn pointer_phase(params: &Value) -> Result<Mouse, String> {
    match params.get("phase").and_then(Value::as_str) {
        Some("down") => Ok(Mouse::Down),
        Some("drag") => Ok(Mouse::Drag),
        Some("up") => Ok(Mouse::Up),
        Some("move") => Ok(Mouse::Move),
        _ => Err("phase must be 'down', 'drag', 'up' or 'move'".into()),
    }
}

pub fn key_char(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "return" | "enter" => "\r".into(),
        "tab" => "\t".into(),
        "space" => " ".into(),
        "escape" | "esc" => "\u{1b}".into(),
        "delete" | "backspace" => "\u{7f}".into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_char_names() {
        assert_eq!(key_char("Enter"), "\r");
        assert_eq!(key_char("return"), "\r");
        assert_eq!(key_char("TAB"), "\t");
        assert_eq!(key_char("space"), " ");
        assert_eq!(key_char("esc"), "\u{1b}");
        assert_eq!(key_char("Backspace"), "\u{7f}");
        assert_eq!(key_char("F13"), "");
    }

    #[test]
    fn type_events_are_a_key_down_up_pair() {
        let evs = type_events('a');
        assert_eq!(evs.len(), 2);
        assert!(matches!(&evs[0], KeyEv::Key { down: true, chars, .. } if chars == "a"));
        assert!(matches!(&evs[1], KeyEv::Key { down: false, .. }));
    }

    #[test]
    fn pace_defaults_to_zero_and_is_bounded() {
        assert_eq!(pace_ms(&json!({})).unwrap(), 0);
        assert_eq!(pace_ms(&json!({"paceMs": null})).unwrap(), 0);
        assert_eq!(pace_ms(&json!({"paceMs": 40})).unwrap(), 40);
        for bad in [json!(-1), json!(5001), json!("8"), json!(1.5)] {
            assert!(pace_ms(&json!({"paceMs": bad})).is_err(), "{bad}");
        }
    }

    #[test]
    fn pointer_fields_validate_before_dispatch() {
        for (phase, expected) in [
            ("down", Mouse::Down),
            ("drag", Mouse::Drag),
            ("up", Mouse::Up),
            ("move", Mouse::Move),
        ] {
            assert_eq!(pointer_phase(&json!({"phase": phase})).unwrap(), expected);
        }
        assert!(pointer_phase(&json!({"phase": "click"})).is_err());
        assert_eq!(pointer_button(&json!({})).unwrap(), Button::Left);
        assert_eq!(
            pointer_button(&json!({"button": "right"})).unwrap(),
            Button::Right
        );
        assert!(pointer_button(&json!({"button": "middle"})).is_err());
        assert_eq!(
            pointer_flags(&json!({"modifiers": ["SHIFT", "meta", "option", "control"]})).unwrap(),
            keys::FLAG_SHIFT | keys::FLAG_CMD | keys::FLAG_ALT | keys::FLAG_CTRL
        );
        assert!(pointer_flags(&json!({"modifiers": "shift"})).is_err());
        assert!(pointer_flags(&json!({"modifiers": [false]})).is_err());
        assert!(pointer_flags(&json!({"modifiers": ["unknown"]})).is_err());
    }
}
