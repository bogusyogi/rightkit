//! The app shell's half of an approval: the one place a token is minted.
//!
//! The host builds one [`Minter`] per launch, with the label of its own window and the kinds that
//! window may approve. The minter holds the launch secret; the host gives it to the engine sidecar
//! it spawned (over its private stdin, and nowhere else) and calls it from its own UI command:
//!
//! 1. [`Minter::admit`] refuses, before the engine is asked anything, a caller that is not that
//!    window, a kind or command the host did not list and a malformed request;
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
    /// The request's `input` object. `params`, also required, is only what the challenge is asked
    /// about: for a command that takes its own request, builds the one that needs approval and
    /// checks the token against that (a command that uploads local files on a user's behalf).
    OwnInput,
}

impl ApproveInput {
    fn takes_params(self) -> bool {
        matches!(
            self,
            Self::Request | Self::RequestWithDraftId | Self::OwnInput
        )
    }

    /// Whether `request` brings the objects this shape needs and no other.
    fn fits(self, request: &ApproveRequest) -> bool {
        let fits = |given: &Option<Value>, taken: bool| {
            if taken {
                given.as_ref().is_some_and(Value::is_object)
            } else {
                given.is_none()
            }
        };
        fits(&request.params, self.takes_params()) && fits(&request.input, self == Self::OwnInput)
    }
}

/// One kind the host's window may approve, with one command that spends its approval. A kind that
/// is not listed cannot be approved. A kind that several commands spend has one row for each.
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
    /// The request itself, for the kinds that need it ([`ApproveInput::Request`],
    /// [`ApproveInput::RequestWithDraftId`] and [`ApproveInput::OwnInput`]) and for no other.
    #[serde(default)]
    pub params: Option<Value>,
    /// Which of the kind's listed commands to run. It selects a row and can name no command the
    /// host did not list for this kind. Left out, the kind must have one row, or one row that
    /// takes the objects the request brings.
    #[serde(default)]
    pub command: Option<String>,
    /// The command's own input, for [`ApproveInput::OwnInput`] and for no other.
    #[serde(default)]
    pub input: Option<Value>,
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
        let rows: Vec<ShellKind> = self
            .kinds
            .iter()
            .filter(|k| k.kind == request.kind)
            .copied()
            .collect();
        if rows.is_empty() {
            return Err(Refused::new(
                "invalid_input",
                format!("unknown approval kind \"{}\"", request.kind),
            ));
        }
        let named: Vec<ShellKind> = rows
            .into_iter()
            .filter(|k| request.command.as_deref().is_none_or(|c| c == k.command))
            .collect();
        let kind = match named.as_slice() {
            [] => {
                return Err(Refused::new(
                    "invalid_input",
                    format!("unknown approval command for \"{}\"", request.kind),
                ))
            }
            [only] => *only,
            several => {
                let mut fitting = several.iter().filter(|k| k.input.fits(&request));
                match (fitting.next(), fitting.next()) {
                    (Some(only), None) => *only,
                    _ => {
                        return Err(Refused::new(
                            "invalid_input",
                            format!(
                                "name the command: \"{}\" has several and the request fits not \
                                 exactly one",
                                request.kind
                            ),
                        ))
                    }
                }
            }
        };
        if request.draft_id.trim().is_empty() || request.displayed_hash.trim().is_empty() {
            return Err(Refused::new(
                "invalid_input",
                "an approval needs the draft id and the hash the user was shown",
            ));
        }
        if !kind.input.fits(&request) {
            let mut with: Vec<&str> = Vec::new();
            for k in self.kinds.iter().filter(|k| k.input.takes_params()) {
                if !with.contains(&k.kind) {
                    with.push(k.kind);
                }
            }
            return Err(Refused::new(
                "invalid_input",
                format!(
                    "an approval takes params for these kinds and no other: {}; and input only \
                     for a command that takes its own",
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
        // `admit` checked that the object a shape sends is there.
        let own = match kind.input {
            ApproveInput::Request | ApproveInput::RequestWithDraftId => request.params,
            ApproveInput::OwnInput => request.input,
            ApproveInput::Draft | ApproveInput::DraftWithHash(_) => None,
        };
        let mut input = own.unwrap_or_else(|| json!({"draft_id": request.draft_id}));
        match kind.input {
            ApproveInput::RequestWithDraftId => input["draft_id"] = json!(request.draft_id),
            ApproveInput::DraftWithHash(key) => input[key] = json!(request.displayed_hash),
            ApproveInput::Draft | ApproveInput::Request | ApproveInput::OwnInput => {}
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
    const PLAIN: ShellKind = ShellKind {
        kind: "shell_demo_plain",
        command: "demo.plain.approve",
        input: ApproveInput::Draft,
    };
    /// A second command of RUN's kind.
    const BOOK: ShellKind = ShellKind {
        kind: RUN.kind,
        command: "demo.books.run",
        input: ApproveInput::OwnInput,
    };
    const ALL: [ShellKind; 5] = [DRAFT, PLAIN, RUN, BOOK, ASSET];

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
        for kind in ALL {
            register_kind(kind.kind, inputs);
        }
        Minter::new("main", &ALL).unwrap()
    }

    fn request(kind: &str, params: Option<Value>) -> ApproveRequest {
        ApproveRequest {
            kind: kind.to_string(),
            draft_id: "d1".to_string(),
            displayed_hash: "shown-hash".to_string(),
            params,
            command: None,
            input: None,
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
            let (view, legacy) = if kind == rightkit_media_gen::fal_storage::UPLOAD_KIND {
                rightkit_media_gen::api::upload_approval_inputs(ctx, &asked["params"], &id)
            } else {
                inputs(ctx, &id, &asked["params"])
            }
            .unwrap();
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
            request(PLAIN.kind, object()),
            ApproveRequest {
                input: object(),
                ..request(RUN.kind, None)
            },
            ApproveRequest {
                input: Some(json!("text")),
                ..request(RUN.kind, object())
            },
            ApproveRequest {
                input: object(),
                ..request(ASSET.kind, object())
            },
            ApproveRequest {
                command: Some(BOOK.command.to_string()),
                ..request(RUN.kind, object())
            },
        ] {
            assert_eq!(refusal(&minter, "main", bad), "invalid_input");
        }
    }

    /// Run `admitted` on the real challenge and verification, then present the same token again.
    /// Returns what was sent to the approve command and both outcomes.
    fn run_then_replay(
        ctx: &Context,
        minter: &Minter,
        admitted: Admitted,
    ) -> ((String, Value), Value, String) {
        let mut sent = Vec::new();
        let mut call = engine(ctx, minter, &mut sent);
        let mut approved = None;
        let record = admitted
            .run(|name: &str, input: Value| {
                if name != CHALLENGE_COMMAND {
                    approved = Some((name.to_string(), input.clone()));
                }
                call(name, input)
            })
            .unwrap();
        let (command, input) = approved.expect("the approve command ran");
        let replayed = call(&command, input.clone()).expect_err("a token approves once");
        ((command, input), record, replayed.0)
    }

    #[test]
    fn the_engine_accepts_the_minted_token_once_for_each_input_shape() {
        let minter = minter();
        let (ctx, dir) = ctx("shapes");
        let params = json!({"steps": 3, "draft_id": "other", "approval_token": "forged"});
        let own = json!({"page": 2, "approval_token": "forged"});
        for (kind, given, input_given) in [
            (DRAFT, None, None),
            (PLAIN, None, None),
            (RUN, Some(params.clone()), None),
            (ASSET, Some(params.clone()), None),
            (BOOK, Some(params.clone()), Some(own.clone())),
        ] {
            let asked = ApproveRequest {
                input: input_given,
                ..request(kind.kind, given)
            };
            let admitted = minter.admit("main", asked).unwrap();
            let ((command, input), record, replayed) = run_then_replay(&ctx, &minter, admitted);
            assert_eq!(record["kind"], kind.kind);
            assert_eq!(replayed, "approval_token_used");
            assert_eq!(command, kind.command);
            assert_ne!(input["approval_token"], "forged");
            match kind.input {
                ApproveInput::Draft => {
                    assert_eq!(input["draft_id"], "d1");
                    // The draft id and the two token fields, nothing else.
                    assert_eq!(input.as_object().unwrap().len(), 3);
                }
                ApproveInput::DraftWithHash(_) => {
                    assert_eq!(input["draft_id"], "d1");
                    assert_eq!(input["request_hash"], "shown-hash");
                }
                ApproveInput::Request => assert_eq!(input["draft_id"], "other"),
                ApproveInput::RequestWithDraftId => assert_eq!(input["draft_id"], "d1"),
                ApproveInput::OwnInput => {
                    assert_eq!(input["page"], 2);
                    assert!(input.get("steps").is_none() && input.get("draft_id").is_none());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kind_with_two_commands_runs_only_the_one_named() {
        const AGAIN: ShellKind = ShellKind {
            command: "demo.runs.again",
            ..RUN
        };
        register_kind(RUN.kind, inputs);
        let minter = Minter::new("main", &[RUN, AGAIN, PLAIN]).unwrap();
        let (ctx, dir) = ctx("commands");
        let named = |command: Option<&str>| ApproveRequest {
            command: command.map(str::to_string),
            ..request(RUN.kind, Some(json!({})))
        };
        for row in [RUN, AGAIN] {
            let admitted = minter.admit("main", named(Some(row.command))).unwrap();
            let ((command, _), _, _) = run_then_replay(&ctx, &minter, admitted);
            assert_eq!(command, row.command);
        }
        for command in [None, Some("demo.unlisted"), Some(PLAIN.command)] {
            assert_eq!(
                refusal(&minter, "main", named(command)),
                "invalid_input",
                "{command:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_local_image_can_be_approved_for_either_command() {
        const GENERATE: ShellKind = ShellKind {
            kind: rightkit_media_gen::fal_storage::UPLOAD_KIND,
            command: "generate",
            input: ApproveInput::Request,
        };
        const WRAPPED: ShellKind = ShellKind {
            command: "demo.books.run",
            input: ApproveInput::OwnInput,
            ..GENERATE
        };
        let minter = Minter::new("main", &[GENERATE, WRAPPED]).unwrap();
        let (ctx, dir) = ctx("upload");
        let image = dir.join("a.png");
        std::fs::write(&image, b"one").unwrap();
        let refused = rightkit_media_gen::api::generate(
            &ctx,
            &json!({
                "kind": "image", "provider": "nanobanana", "model": "nano-banana-2",
                "prompt": "a cup", "params": {"image_urls": [image.to_string_lossy()]},
            }),
            false,
        )
        .unwrap_err();
        let details = refused.details.unwrap();
        let id = details["approval"]["id"].as_str().unwrap().to_string();
        for (row, own) in [
            (GENERATE, None),
            (WRAPPED, Some(json!({"source_path": "page"}))),
        ] {
            // No command named: what the request brings picks the row.
            let asked = ApproveRequest {
                draft_id: id.clone(),
                displayed_hash: id.clone(),
                input: own,
                ..request(row.kind, Some(details["request"].clone()))
            };
            let admitted = minter.admit("main", asked).unwrap();
            let ((command, input), record, replayed) = run_then_replay(&ctx, &minter, admitted);
            assert_eq!(command, row.command);
            assert_eq!(record["kind"], row.kind);
            assert_eq!(replayed, "approval_token_used");
            assert!(input.get("draft_id").is_none(), "generate refuses the key");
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
