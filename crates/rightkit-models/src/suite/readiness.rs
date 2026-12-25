//! What an app shows about store models: the row of a status answer, the `model.progress`
//! events of an install, and the `models.status` / `models.install` answers over them. Which
//! models the app offers and the words the person reads come from the app.

use serde_json::{json, Value};

use crate::suite::catalog::ModelSpec;
use crate::suite::handle::ModelStore;
use crate::suite::manifest::VerifyMode;
use crate::suite::store::{
    ensure_ready, status_at, EnsureOptions, EntryState, ModelStatus, Progress,
};

/// The app's words for a model that is not ready.
#[derive(Debug, Clone, Copy)]
pub struct NotReadyText<'a> {
    pub missing: &'a str,
    pub partial: &'a str,
    pub installing: &'a str,
}

fn model_row(st: &ModelStatus) -> Value {
    let ready = st.state == EntryState::Ready;
    json!({
        "id": st.id,
        "model": st.id,
        "label": st.label,
        "version": st.version,
        "ready": ready,
        "unavailable": !ready,
        "state": match st.state {
            EntryState::Ready => "ready",
            EntryState::Missing => "missing",
            EntryState::Partial => "partial",
            EntryState::InProgress => "installing",
        },
        "files_ok": st.files_ok,
        "files_total": st.files_total,
        "needed": st.needed,
        "bytes_on_disk": st.bytes_on_disk,
        "size_hint_bytes": st.size_hint_bytes,
        "can_download": st.can_download,
        "in_progress": st.in_progress,
        "dir": st.dir.display().to_string(),
    })
}

fn progress_event(name: &str, progress: &Progress) -> Value {
    let mut event = json!({"event": "model.progress", "model": name});
    event["phase"] = json!(match progress {
        Progress::Verify => "verify",
        Progress::Download {
            file,
            received,
            total,
        } => {
            event["file"] = json!(file);
            event["received"] = json!(received);
            event["total"] = json!(total);
            "download"
        }
        Progress::Install => "install",
        Progress::Done => "done",
    });
    event
}

/// The row for a service another app runs: nothing to download, ready while it runs. `offline` is
/// the row's `error` while it does not.
pub fn service_row(id: &str, label: &str, running: bool, offline: &str) -> Value {
    let mut row = json!({
        "id": id,
        "model": id,
        "label": label,
        "version": "service",
        "ready": running,
        "unavailable": !running,
        "state": if running { "ready" } else { "missing" },
        "files_ok": 0,
        "files_total": 0,
        "needed": 0,
        "bytes_on_disk": 0,
        "can_download": false,
        "in_progress": false,
        "dir": "",
    });
    if !running {
        row["error"] = json!(offline);
    }
    row
}

impl ModelStore {
    /// The `models.status` answer: under the name the app calls it, a row per store model in
    /// `models` ([`Self::readiness_row`]) and per row in `services` ([`service_row`]).
    pub fn status_reply(
        &self,
        models: &[(&str, ModelSpec)],
        services: &[(&str, Value)],
        text: &NotReadyText<'_>,
    ) -> Value {
        let mut reply = json!({
            "models_root": self.models_root().display().to_string(),
            "signed_packs_only": true,
        });
        for (name, row) in services {
            reply[*name] = row.clone();
        }
        for (name, spec) in models {
            reply[*name] = self.readiness_row(spec, text);
        }
        reply
    }

    /// The `models.install {model}` command: install or repair one of `models`, sending
    /// progress to `emit`. `elsewhere` names the models another app owns, each with the refusal
    /// that says how to get it. A dry run downloads nothing.
    pub fn install_command(
        &self,
        params: &Value,
        models: &[(&str, ModelSpec)],
        elsewhere: &[(&str, &str)],
        dry_run: bool,
        emit: &mut dyn FnMut(&Value),
    ) -> Result<Value, String> {
        let model = params
            .get("model")
            .and_then(Value::as_str)
            .ok_or("missing param: model")?;
        if let Some((_, refusal)) = elsewhere.iter().find(|(name, _)| *name == model) {
            return Err((*refusal).to_string());
        }
        let (_, spec) = models
            .iter()
            .find(|(name, _)| *name == model)
            .ok_or_else(|| format!("unknown model {model:?}"))?;
        if dry_run {
            return Ok(json!({
                "dry_run": true,
                "would": {"command": "models.install", "model": model},
            }));
        }
        self.install_reporting(spec, model, emit)
            .map_err(|e| format!("installing {model} model: {e}"))
    }

    /// The row for `spec`, checked by size. A model that is not ready also carries `error`, the
    /// app's words for why.
    pub fn readiness_row(&self, spec: &ModelSpec, text: &NotReadyText<'_>) -> Value {
        let st = status_at(self.models_root(), spec, VerifyMode::Size);
        let mut row = model_row(&st);
        let why = match st.state {
            EntryState::Ready => None,
            EntryState::Missing => Some(text.missing),
            EntryState::Partial => Some(text.partial),
            EntryState::InProgress => Some(text.installing),
        };
        if let Some(why) = why {
            row["error"] = json!(why);
        }
        row
    }

    /// Install or repair `spec`, sending `model.progress` events that call the model `name`, and
    /// answer with its row. A ready model downloads nothing.
    pub fn install_reporting(
        &self,
        spec: &ModelSpec,
        name: &str,
        emit: &mut dyn FnMut(&Value),
    ) -> Result<Value, String> {
        emit(&progress_event(name, &Progress::Verify));
        ensure_ready(
            &self.http.clone().unwrap_or_default(),
            self.models_root(),
            spec,
            &EnsureOptions {
                seed_dir: None,
                authorization: None,
                app_id: self.app_id(),
            },
            |progress| emit(&progress_event(name, &progress)),
        )?;
        Ok(model_row(&status_at(
            self.models_root(),
            spec,
            VerifyMode::Size,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_that_is_not_installed_carries_the_apps_words() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::at_models_root(dir.path(), "testapp");
        let spec = crate::suite::catalog::all_models().remove(0);
        let text = NotReadyText {
            missing: "gone",
            partial: "damaged",
            installing: "busy",
        };
        let row = store.readiness_row(&spec, &text);
        assert_eq!(row["state"], "missing");
        assert_eq!(row["ready"], false);
        assert_eq!(row["unavailable"], true);
        assert_eq!(row["error"], "gone");
    }

    #[test]
    fn a_download_event_names_the_model_and_the_file() {
        let event = progress_event(
            "face",
            &Progress::Download {
                file: "a.onnx".into(),
                received: 1,
                total: 2,
            },
        );
        assert_eq!(
            event,
            json!({"event": "model.progress", "model": "face", "phase": "download",
                   "file": "a.onnx", "received": 1, "total": 2})
        );
    }

    #[test]
    fn install_refuses_another_apps_model_and_a_dry_run_downloads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::at_models_root(dir.path(), "testapp");
        let models = [("face", crate::suite::catalog::all_models().remove(0))];
        let elsewhere = [("speech", "get the other app")];
        let run = |model: &str| {
            store.install_command(
                &json!({ "model": model }),
                &models,
                &elsewhere,
                true,
                &mut |_| {},
            )
        };
        assert_eq!(run("speech").unwrap_err(), "get the other app");
        assert_eq!(run("nose").unwrap_err(), "unknown model \"nose\"");
        assert_eq!(run("face").unwrap()["would"]["model"], "face");
        let status = store.status_reply(
            &models,
            &[("speech", service_row("speech", "S", false, "off"))],
            &NotReadyText {
                missing: "gone",
                partial: "damaged",
                installing: "busy",
            },
        );
        assert_eq!(status["face"]["error"], "gone");
        assert_eq!(status["speech"]["error"], "off");
    }

    #[test]
    fn a_service_row_has_an_error_only_while_the_service_is_off() {
        assert_eq!(service_row("s", "S", false, "off")["error"], "off");
        assert!(service_row("s", "S", true, "off").get("error").is_none());
    }
}
