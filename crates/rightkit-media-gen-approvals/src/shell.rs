//! The app shell's half of an approval: the one place a token is minted.
//!
//! The host builds one [`Minter`] per launch, with the label of its own window and the kinds that
//! window may approve. The minter holds the launch secret; the host gives it to the engine sidecar
//! it spawned (over its private stdin, and nowhere else) and calls it from its own UI command:
//!
//! 1. [`Minter::admit`] refuses, before the engine is asked anything, a caller that is not that
//!    window, a kind the host did not list and a malformed request;
//! 2. [`Admitted::run`] (blocking; run it off the UI thread) fetches the draft's single-use
//!    challenge, refuses a draft that is not the one the user was shown, mints the token and calls
//!    the kind's approve command with it.
//!
//! Pass the invoking WEBVIEW's label to `admit`, taken from the native invocation context and never
//! from the request: a child webview carries its parent window's label as a window but not as a
//! webview. A host whose webview can navigate or render opened content also checks the page before
//! calling (in Tauri: `rightkit_tauri_shell::caller_gate::require_app_caller`).
//!
//! A host with its own token domain sets it
//! (`rightkit_media_gen::host::approval::set_token_domain`) before the first token is minted, in
//! this process as in the engine: the domain is fixed at first use, and a token minted under another
//! one is refused.
//!
//! LIMITS: whatever runs in the trusted window can approve; a label cannot prove a human click. A
//! host that runs a control server able to click or evaluate script in that window lets an agent
//! that reaches the server approve, and nothing here can tell it from the user. The guarantee is
//! only against callers that reach the engine through its commands without the secret, and against
//! the host's other windows and webviews.

use rightkit_daemon::PrivateSecret;
use rightkit_media_gen::host::approval as proto;
use serde::Deserialize;
use serde_json::{json, Value};

/// The engine command that issues a challenge.
pub const CHALLENGE_COMMAND: &str = "studio.approvals.challenge";

/// How a kind's approve command takes its input. Every shape also carries `approval_token` and
/// `approval_nonce`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApproveInput {
    /// `{draft_id}`. The request carries no `params`.
    Draft,
    /// `{draft_id}` and the hash the user was shown under this key. The request carries no `params`.
    DraftWithHash(&'static str),
    /// The request's `params` object, which is required and names what to run.
    Request,
    /// The request's `params` object, which is required, with `draft_id` set from the request.
    RequestWithDraftId,
}

impl ApproveInput {
    fn takes_params(self) -> bool {
        matches!(self, Self::Request | Self::RequestWithDraftId)
    }
}

/// One kind the host's window may approve. A kind that is not listed cannot be approved.
#[derive(Clone, Copy, Debug)]
pub struct ShellKind {
    /// The kind as the engine's challenge knows it (see [`crate::register_kind`]).
    pub kind: &'static str,
    /// The engine command that approves it.
    pub command: &'static str,
    pub input: ApproveInput,
}

impl ShellKind {
    /// The built-in Blender product spec finish confirmation; `params` is `{path}`.
    pub const BLENDER_FINISH: Self = Self {
        kind: proto::BLENDER_KIND,
        command: "studio.blender.spec.approve",
        input: ApproveInput::RequestWithDraftId,
    };
    /// The built-in human-eyes release of an asset; `params` names the asset.
    pub const EYES: Self = Self {
        kind: crate::eyes::KIND,
        command: "studio.eyes.approve",
        input: ApproveInput::RequestWithDraftId,
    };
}

/// What the host's UI sends.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveRequest {
    pub kind: String,
    /// The draft the challenge and the approve command name.
    pub draft_id: String,
    /// The audit hash of the draft as the user saw it.
    pub displayed_hash: String,
    /// The request itself, for the kinds that need it ([`ApproveInput::Request`] and
    /// [`ApproveInput::RequestWithDraftId`]) and for no other.
    #[serde(default)]
    pub params: Option<Value>,
}

/// A refusal made by the shell, before or instead of the engine's approve command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub message: String,
}

impl Refused {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Refused {}

/// The launch secret, the one window that may spend it and what it may approve. Keep it in the
/// shell process: it is never serialized and must not reach a webview, disk or the environment.
pub struct Minter {
    secret: PrivateSecret,
    window: String,
    kinds: Vec<ShellKind>,
}

impl Minter {
    /// A fresh per-launch secret from the OS random source. Fails when that source is unavailable,
    /// so no weak secret is ever substituted. `window` is matched exactly.
    pub fn new(window: &str, kinds: &[ShellKind]) -> Result<Self, String> {
        let secret = PrivateSecret::generate()
            .map_err(|error| format!("cannot create the approval secret: {error}"))?;
        Ok(Self {
            secret,
            window: window.to_string(),
            kinds: kinds.to_vec(),
        })
    }

    /// For the one `InitPayload` sent to the sidecar this launch spawned.
    pub fn secret_for_sidecar(&self) -> String {
        self.secret.expose().to_string()
    }

    /// Every check that needs no engine call. `caller` is the invoking webview's label.
    pub fn admit(&self, caller: &str, request: ApproveRequest) -> Result<Admitted, Refused> {
        // First: another window learns nothing about the kinds or the request.
        if caller != self.window {
            return Err(Refused::new(
                "approval_requires_app",
                "Only the app's own window can approve.",
            ));
        }
        let kind = self
            .kinds
            .iter()
            .find(|k| k.kind == request.kind)
            .copied()
            .ok_or_else(|| {
                Refused::new(
                    "invalid_input",
                    format!("unknown approval kind \"{}\"", request.kind),
                )
            })?;
        if request.draft_id.trim().is_empty() || request.displayed_hash.trim().is_empty() {
            return Err(Refused::new(
                "invalid_input",
                "an approval needs the draft id and the hash the user was shown",
            ));
        }
        let params_fit = if kind.input.takes_params() {
            request.params.as_ref().is_some_and(Value::is_object)
        } else {
            request.params.is_none()
        };
        if !params_fit {
            let with: Vec<&str> = self
                .kinds
                .iter()
                .filter(|k| k.input.takes_params())
                .map(|k| k.kind)
                .collect();
            return Err(Refused::new(
                "invalid_input",
                format!(
                    "an approval takes params for these kinds and no other: {}",
                    with.join(", ")
                ),
            ));
        }
        Ok(Admitted {
            secret: self.secret.clone(),
            kind,
            request,
        })
    }
}

/// A request that passed [`Minter::admit`]. It runs once.
pub struct Admitted {
    secret: PrivateSecret,
    kind: ShellKind,
    request: ApproveRequest,
}

impl Admitted {
    /// Approve as the user. `call` runs one engine command; its errors pass through unchanged.
    /// Returns the approve command's answer.
    pub fn run<E: From<Refused>>(
        self,
        mut call: impl FnMut(&str, Value) -> Result<Value, E>,
    ) -> Result<Value, E> {
        let Self {
            secret,
            kind,
            request,
        } = self;
        let challenge = call(
            CHALLENGE_COMMAND,
            json!({"kind": request.kind, "draft_id": request.draft_id, "params": request.params}),
        )?;
        let text = |key: &str| challenge[key].as_str().unwrap_or_default();
        if text("legacy_hash") != request.displayed_hash {
            return Err(Refused::new(
                "draft_changed",
                "The draft is not the one that was shown; preflight again.",
            )
            .into());
        }
        let (input_hash, nonce) = (text("input_hash"), text("nonce"));
        if input_hash.is_empty() || nonce.is_empty() {
            return Err(Refused::new(
                "approval_challenge_invalid",
                "The engine returned no approval challenge.",
            )
            .into());
        }
        let token = proto::mint_token(
            secret.expose(),
            &request.kind,
            &request.draft_id,
            input_hash,
            nonce,
        );
        let mut input = match request.params {
            Some(Value::Object(params)) if kind.input.takes_params() => Value::Object(params),
            _ => json!({"draft_id": request.draft_id}),
        };
        match kind.input {
            ApproveInput::RequestWithDraftId => input["draft_id"] = json!(request.draft_id),
            ApproveInput::DraftWithHash(key) => input[key] = json!(request.displayed_hash),
            ApproveInput::Draft | ApproveInput::Request => {}
        }
        input["approval_token"] = json!(token);
        input["approval_nonce"] = json!(nonce);
        call(kind.command, input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{consume, handle, register_kind, Gate, Origin, CHANNEL_TEST};
    use rightkit_media_gen::{Context, GenResult};

    const DRAFT: ShellKind = ShellKind {
        kind: "shell_demo_draft",
        command: "demo.drafts.approve",
        input: ApproveInput::DraftWithHash("request_hash"),
    };
    const RUN: ShellKind = ShellKind {
        kind: "shell_demo_run",
        command: "demo.runs.start",
        input: ApproveInput::Request,
    };
    const ASSET: ShellKind = ShellKind {
        kind: "shell_demo_asset",
        command: "demo.assets.release",
        input: ApproveInput::RequestWithDraftId,
    };

    #[derive(Debug)]
    struct Failed(String);

    impl From<Refused> for Failed {
        fn from(refused: Refused) -> Self {
            Self(refused.code.to_string())
        }
    }

    fn inputs(_: &Context, id: &str, params: &Value) -> GenResult<(Value, String)> {
        Ok((
            json!({"id": id, "params": params}),
            "shown-hash".to_string(),
        ))
    }

    fn minter() -> Minter {
        for kind in [DRAFT, RUN, ASSET] {
            register_kind(kind.kind, inputs);
        }
        Minter::new("main", &[DRAFT, RUN, ASSET]).unwrap()
    }

    fn request(kind: &str, params: Option<Value>) -> ApproveRequest {
        ApproveRequest {
            kind: kind.to_string(),
            draft_id: "d1".to_string(),
            displayed_hash: "shown-hash".to_string(),
            params,
        }
    }

    fn refusal(minter: &Minter, caller: &str, request: ApproveRequest) -> &'static str {
        minter
            .admit(caller, request)
            .err()
            .expect("refused before the engine is asked")
            .code
    }

    fn ctx(label: &str) -> (Context, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-media-gen-approvals-shell-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Context::new(dir.clone()), dir)
    }

    /// The real challenge command, and the engine's own verification of what the shell sends back.
    /// The `Gate` is built here because only an engine armed by its parent can build one.
    fn engine<'a>(
        ctx: &'a Context,
        minter: &Minter,
        sent: &'a mut Vec<(String, Value)>,
    ) -> impl FnMut(&str, Value) -> Result<Value, Failed> + 'a {
        let secret = minter.secret_for_sidecar();
        let mut asked = Value::Null;
        move |name, input| {
            if name == CHALLENGE_COMMAND {
                asked = input.clone();
                return handle(ctx, name, &input).map_err(|e| Failed(e.code));
            }
            sent.push((name.to_string(), input.clone()));
            let text = |key: &str| input[key].as_str().unwrap_or_default().to_string();
            let kind = asked["kind"].as_str().unwrap().to_string();
            let id = asked["draft_id"].as_str().unwrap().to_string();
            let (view, legacy) = inputs(ctx, &id, &asked["params"]).unwrap();
            let gate = Gate {
                secret: secret.clone(),
                channel: CHANNEL_TEST,
                origin: Origin::default(),
                token: text("approval_token"),
                nonce: text("approval_nonce"),
            };
            consume(ctx, &gate, &kind, &id, &view, &legacy).map_err(|e| Failed(e.code))
        }
    }

    #[test]
    fn another_window_or_webview_cannot_approve() {
        let minter = minter();
        for caller in ["second", "main-preview", "Main", "main ", ""] {
            assert_eq!(
                refusal(&minter, caller, request(DRAFT.kind, None)),
                "approval_requires_app",
                "{caller:?}"
            );
        }
        assert!(minter.admit("main", request(DRAFT.kind, None)).is_ok());
    }

    #[test]
    fn a_malformed_request_or_an_unlisted_kind_never_reaches_the_engine() {
        let minter = minter();
        let object = || Some(json!({}));
        let blank_id = ApproveRequest {
            draft_id: " ".to_string(),
            ..request(DRAFT.kind, None)
        };
        let blank_hash = ApproveRequest {
            displayed_hash: String::new(),
            ..request(DRAFT.kind, None)
        };
        for bad in [
            request("blender_finish", object()),
            request("eyes", object()),
            blank_id,
            blank_hash,
            request(DRAFT.kind, object()),
            request(DRAFT.kind, Some(json!("text"))),
            request(DRAFT.kind, Some(json!([]))),
            request(RUN.kind, None),
            request(RUN.kind, Some(json!("text"))),
            request(ASSET.kind, None),
        ] {
            assert_eq!(refusal(&minter, "main", bad), "invalid_input");
        }
    }

    #[test]
    fn the_engine_accepts_the_minted_token_once_for_each_input_shape() {
        let minter = minter();
        let (ctx, dir) = ctx("shapes");
        let params = json!({"steps": 3, "draft_id": "other", "approval_token": "forged"});
        for (kind, given) in [
            (DRAFT, None),
            (RUN, Some(params.clone())),
            (ASSET, Some(params.clone())),
        ] {
            let mut sent = Vec::new();
            let admitted = minter.admit("main", request(kind.kind, given)).unwrap();
            let record = admitted.run(engine(&ctx, &minter, &mut sent)).unwrap();
            assert_eq!(record["kind"], kind.kind);
            let (command, input) = &sent[0];
            assert_eq!(command, kind.command);
            assert_ne!(input["approval_token"], "forged");
            match kind.input {
                ApproveInput::DraftWithHash(_) => {
                    assert_eq!(input["draft_id"], "d1");
                    assert_eq!(input["request_hash"], "shown-hash");
                }
                ApproveInput::Request => assert_eq!(input["draft_id"], "other"),
                ApproveInput::RequestWithDraftId => assert_eq!(input["draft_id"], "d1"),
                ApproveInput::Draft => unreachable!(),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_draft_other_than_the_one_shown_is_not_approved() {
        let minter = minter();
        let (ctx, dir) = ctx("changed");
        let mut sent = Vec::new();
        let stale = ApproveRequest {
            displayed_hash: "older-hash".to_string(),
            ..request(DRAFT.kind, None)
        };
        let failed = minter
            .admit("main", stale)
            .unwrap()
            .run(engine(&ctx, &minter, &mut sent))
            .unwrap_err();
        assert_eq!(failed.0, "draft_changed");
        assert!(sent.is_empty(), "the approve command was never called");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
