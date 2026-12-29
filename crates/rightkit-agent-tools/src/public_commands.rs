//! Public product commands over the control service. This module has no QA
//! session, owner pass, native input, or webview access.
use crate::{AppProfile, CLIENT_APP, ERR_INVALID_ARGS, ERR_NOT_ALLOWED};
use rightkit_daemon::{
    host, Allowlist, CallContext, Emit, Handler, HostError, Hosted, PeerPolicy, ServiceConfig,
    ServiceError, Suite,
};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

/// Methods exposed on the public control service.
pub const PUBLIC_METHODS: [&str; 2] = ["health", "command"];

/// Product command results retain their application-defined JSON shape.
pub type PublicCommandResponse = Value;

/// One public caller whose executable must be verified on each command.
#[derive(Clone)]
pub struct PublicCaller {
    pub app: &'static str,
    pub commands: &'static [&'static str],
    pub signer: PeerPolicy,
}

/// The public command wire format. String arguments containing JSON objects or
/// arrays are decoded; ordinary strings and invalid JSON remain strings.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PublicCommandRequest {
    pub name: String,
    pub args: Value,
}
impl PublicCommandRequest {
    pub fn parse(params: &Value) -> Result<Self, ServiceError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name.is_empty() {
            return Err(ServiceError::new(ERR_INVALID_ARGS, "missing 'name'"));
        }
        let args = match params.get("args") {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(s)) => {
                let text = s.trim();
                if text.is_empty() {
                    Value::Null
                } else if text.starts_with('{') || text.starts_with('[') {
                    serde_json::from_str(text).unwrap_or_else(|_| Value::String(s.clone()))
                } else {
                    Value::String(s.clone())
                }
            }
            Some(other) => other.clone(),
        };
        Ok(Self {
            name: name.to_owned(),
            args,
        })
    }
}

/// Health fields shared by public control clients. Additional fields cannot
/// replace the app identity or the success flag.
#[derive(Serialize)]
pub struct PublicHealth {
    pub ok: bool,
    pub app: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// The public service's command registrations and caller policy. The profile's
/// hard exposure rules always apply, including to explicitly registered names.
pub struct PublicCommands {
    pub profile: AppProfile,
    pub version: String,
    pub commands: Vec<&'static str>,
    pub callers: Vec<PublicCaller>,
    pub health_extra: serde_json::Map<String, Value>,
}
impl PublicCommands {
    pub fn new(app: &str, version: &str, commands: Vec<&'static str>) -> Self {
        Self {
            profile: AppProfile::for_app(app),
            version: version.to_owned(),
            commands,
            callers: Vec::new(),
            health_extra: serde_json::Map::new(),
        }
    }

    fn permits(&self, name: &str) -> bool {
        self.profile.command_permitted(name) && self.commands.contains(&name)
    }

    fn health(&self) -> PublicHealth {
        let mut extra = self.health_extra.clone();
        extra.remove("ok");
        extra.remove("app");
        PublicHealth {
            ok: true,
            app: self.profile.app.clone(),
            extra,
        }
    }

    fn refuse(&self, what: &str) -> ServiceError {
        ServiceError::new(
            ERR_NOT_ALLOWED,
            format!("{what} is not exposed for {}", self.profile.app),
        )
    }

    fn authorize(&self, cx: &CallContext, name: &str) -> Result<(), ServiceError> {
        let refusal = || self.refuse(&format!("command `{name}`"));
        if !self.permits(name) {
            return Err(refusal());
        }
        if cx.app() != CLIENT_APP {
            let Some(caller) = self.callers.iter().find(|c| c.app == cx.app()) else {
                return Err(refusal());
            };
            if !caller.commands.contains(&name) || cx.verify_peer_signed(&caller.signer).is_err() {
                return Err(refusal());
            }
        }
        Ok(())
    }
}

struct PublicDoor<F> {
    spec: PublicCommands,
    handler: F,
}
impl<F> Handler for PublicDoor<F>
where
    F: Fn(&CallContext, &str, Value) -> Result<PublicCommandResponse, ServiceError>
        + Send
        + Sync
        + 'static,
{
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        match method {
            "health" => serde_json::to_value(self.spec.health())
                .map_err(|e| ServiceError::new("internal", e.to_string())),
            "command" => {
                let req = PublicCommandRequest::parse(params)?;
                self.spec.authorize(cx, &req.name)?;
                (self.handler)(cx, &req.name, req.args)
            }
            other => Err(self.spec.refuse(&format!("method `{other}`"))),
        }
    }
}

/// Host only health and product commands on the existing control service name.
/// Callers own the returned host's lifetime. Signed callers are checked again
/// against their command list and executable identity on every command.
#[allow(clippy::result_large_err)]
pub fn serve_public_commands<F>(
    suite: &Suite,
    spec: PublicCommands,
    handler: F,
) -> Result<Hosted, HostError>
where
    F: Fn(&CallContext, &str, Value) -> Result<PublicCommandResponse, ServiceError>
        + Send
        + Sync
        + 'static,
{
    let app = &spec.profile.app;
    let mut allow = Allowlist::new().allow(CLIENT_APP, PUBLIC_METHODS);
    for caller in &spec.callers {
        allow = allow.allow(caller.app, PUBLIC_METHODS);
    }
    let cfg = ServiceConfig::new(
        &format!("control-{app}"),
        &format!("control:{app}"),
        0,
        spec.version.as_str(),
        allow,
    );
    host(suite, cfg, Arc::new(PublicDoor { spec, handler }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_preserves_legacy_argument_shapes() {
        for (input, expected) in [
            (json!({"name":"x"}), Value::Null),
            (json!({"name":"x","args":"  "}), Value::Null),
            (json!({"name":"x","args":r#"{"a":1}"#}), json!({"a":1})),
            (json!({"name":"x","args":"[1]"}), json!([1])),
            (json!({"name":"x","args":"{broken"}), json!("{broken")),
            (json!({"name":"x","args":"42"}), json!("42")),
            (json!({"name":"x","args":42}), json!(42)),
        ] {
            assert_eq!(PublicCommandRequest::parse(&input).unwrap().args, expected);
        }
        for input in [json!({}), json!({"name":3}), json!({"name":""})] {
            assert_eq!(
                PublicCommandRequest::parse(&input).unwrap_err().code,
                ERR_INVALID_ARGS
            );
        }
    }

    #[test]
    fn registration_cannot_override_hard_exposure_or_sensitive_profile() {
        let mut spec =
            PublicCommands::new("heardright", "1", vec!["history", "pasteText", "version"]);
        assert!(!spec.permits("history"));
        assert!(!spec.permits("pasteText"));
        assert!(spec.permits("version"));
        assert!(!spec.permits("unregistered"));
        spec.profile = AppProfile::standard("heardright");
        assert!(!spec.permits("history"));
        assert!(!spec.permits("pasteText"));
    }

    #[test]
    fn health_extra_cannot_replace_identity() {
        let mut spec = PublicCommands::new("demo", "1", vec![]);
        spec.health_extra.insert("app".into(), json!("other"));
        spec.health_extra.insert("ok".into(), json!(false));
        spec.health_extra.insert("version".into(), json!("1"));
        assert_eq!(
            serde_json::to_value(spec.health()).unwrap(),
            json!({"app":"demo","ok":true,"version":"1"})
        );
    }
}
