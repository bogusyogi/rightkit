//! The `sync.status` and `sync.drive.check` answers read back for a person. The words are the
//! host's; every string from an answer comes without control characters.

use rightkit_app_cli::text::without_controls;
use serde_json::Value;

/// Which computer holds duty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duty {
    Here,
    Elsewhere,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub enabled: bool,
    pub key_held: bool,
    pub duty: Duty,
    /// Each family and how its last pass went.
    pub families: Vec<(String, String)>,
    pub last_problem: Option<String>,
}

pub fn status(answer: &Value) -> Status {
    let word = |value: &Value| without_controls(value.as_str().unwrap_or(""));
    Status {
        enabled: answer["enabled"] == true,
        key_held: answer["keyEnrolled"] == true,
        duty: match answer["lease"]["state"].as_str() {
            Some("holding") => Duty::Here,
            Some("other") => Duty::Elsewhere,
            _ => Duty::Unknown,
        },
        families: answer["families"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|family| (word(&family["family"]), word(&family["outcome"])))
            .collect(),
        last_problem: answer["lastError"].as_str().map(without_controls),
    }
}

/// Whether the saved sign-in reaches the Drive app folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriveCheck {
    Reached,
    /// With the engine's sentence, when it gave one.
    Refused(Option<String>),
}

pub fn drive_check(answer: &Value) -> DriveCheck {
    if answer["ok"] == true {
        DriveCheck::Reached
    } else {
        DriveCheck::Refused(answer["message"].as_str().map(without_controls))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_status_answer_keeps_no_control_characters_and_reads_duty() {
        let answer = json!({"enabled": true, "keyEnrolled": false, "lease": {"state": "other"},
            "families": [{"family": "memory\u{1b}", "outcome": "ok"}], "lastError": null});
        assert_eq!(
            status(&answer),
            Status {
                enabled: true,
                key_held: false,
                duty: Duty::Elsewhere,
                families: vec![("memory".into(), "ok".into())],
                last_problem: None,
            }
        );
        assert_eq!(status(&json!({"lease": null})).duty, Duty::Unknown);
    }

    #[test]
    fn only_ok_is_reached() {
        assert_eq!(drive_check(&json!({"ok": true})), DriveCheck::Reached);
        assert_eq!(
            drive_check(&json!({"ok": false})),
            DriveCheck::Refused(None)
        );
    }
}
