//! Offline leak and bypass tests. Every call goes through `Gateway::call` or `load_custom`, against
//! a `Transport` double that records the URL it was asked to send and answers with one canned
//! status and body. Nothing touches the network. Every secret here is synthetic.

use std::sync::{Arc, Mutex};

use rightkit_password_vault::policy::{
    ApprovalMode, Decision, Grant, Operation, Principal, PrincipalStatus, PrincipalType,
};
use rightkit_password_vault::SecretString;
use rightkit_vault_connectors::{
    github, load_custom, scrub, CallOutcome, CallRequest, ConnectorError, Gateway, HttpMethod,
    PolicyContext, PreparedRequest, RawResponse, ReceiptStatus, SecretProvider, Transport,
};

/// The secret most leak tests use: `ab"cd\ef-12`. A quote and a backslash, which JSON escapes.
const SECRET: &str = "ab\"cd\\ef-12";
/// A secret whose base64 contains `/` and `+` (standard) and `_` and `-` (URL-safe).
const SECRET_SYMBOLS: &str = "???>>>abc";
const GITLAB_TOKEN: &str = "glpat-SYNTHETIC-0001";
const CLOUDFLARE_TOKEN: &str = "cf-SYNTHETIC-token-01";
const NOW: u64 = 1_000;
const RESOURCE: &str = "res-1";

/// Records each URL it is asked to send and answers with one canned status and body. A non-2xx
/// answer carries no body, as the real transport does.
struct Double {
    status: u16,
    body: Vec<u8>,
    sent: Mutex<Vec<String>>,
}

impl Double {
    fn answering(status: u16, body: &str) -> Arc<Double> {
        Arc::new(Double {
            status,
            body: body.as_bytes().to_vec(),
            sent: Mutex::new(Vec::new()),
        })
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Transport for Double {
    fn send(&self, request: &PreparedRequest) -> Result<RawResponse, ConnectorError> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(request.url());
        }
        let body = if (200..300).contains(&self.status) {
            self.body.clone()
        } else {
            Vec::new()
        };
        Ok(RawResponse {
            status: self.status,
            body,
        })
    }
}

/// Hands out one synthetic secret and counts how often it was asked for.
struct Vault {
    secret: String,
    asked: Mutex<u32>,
}

impl Vault {
    fn holding(secret: &str) -> Vault {
        Vault {
            secret: secret.to_string(),
            asked: Mutex::new(0),
        }
    }

    fn times_asked(&self) -> u32 {
        self.asked.lock().map(|n| *n).unwrap_or(0)
    }
}

impl SecretProvider for Vault {
    fn secret(&self, _resource_id: &str) -> Result<SecretString, ConnectorError> {
        if let Ok(mut n) = self.asked.lock() {
            *n += 1;
        }
        Ok(SecretString::new(self.secret.clone()))
    }
}

fn principal(id: &str) -> Principal {
    Principal {
        id: id.to_string(),
        kind: PrincipalType::LocalAgent,
        device_key: Vec::new(),
        harness: None,
        tenant: None,
        status: PrincipalStatus::Active,
    }
}

fn grant(audience: &str, methods: &[&str], templates: &[&str], max_bytes: u64) -> Grant {
    Grant {
        id: "grant-1".to_string(),
        principal_id: "agent-1".to_string(),
        resource_id: RESOURCE.to_string(),
        operation: Operation::ConnectorCall,
        audience: audience.to_string(),
        allowed_methods: methods.iter().map(|m| m.to_string()).collect(),
        path_templates: templates.iter().map(|t| t.to_string()).collect(),
        expires_at: 10_000,
        use_budget: 10,
        approval_mode: ApprovalMode::Standing,
        policy_version: 1,
        max_response_bytes: max_bytes,
        network_profile: "default".to_string(),
    }
}

fn github_grants() -> Vec<Grant> {
    vec![grant(
        "api.github.com",
        &["GET"],
        &[
            "/repos/{owner}/{repo}/pulls",
            "/repos/{owner}/{repo}/pulls/{number}",
        ],
        262_144,
    )]
}

fn call(connector: &str, action: &str, params: &[(&str, &str)]) -> CallRequest {
    CallRequest {
        request_id: "req-1".to_string(),
        task_id: "task-1".to_string(),
        principal_id: "agent-1".to_string(),
        resource_alias: "alias-1".to_string(),
        connector: connector.to_string(),
        action: action.to_string(),
        params: params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        reason: "synthetic test".to_string(),
        nonce: [7; 16],
        deadline: 5_000,
    }
}

fn run(gateway: &Gateway, request: &CallRequest, grants: &[Grant], vault: &Vault) -> CallOutcome {
    let owner = principal("agent-1");
    let ctx = PolicyContext {
        now: NOW,
        resource_id: RESOURCE,
        principal: &owner,
        grants,
        confirmed: None,
    };
    gateway.call(request, &ctx, vault)
}

fn standard(double: &Arc<Double>) -> Result<Gateway, ConnectorError> {
    let transport: Arc<dyn Transport> = double.clone();
    Gateway::standard(transport)
}

fn null_transport() -> Arc<dyn Transport> {
    Double::answering(200, "{}")
}

fn assert_refused_before_network(outcome: &CallOutcome, double: &Double, vault: &Vault) {
    assert!(outcome.result.is_err());
    assert_eq!(outcome.receipt.status, ReceiptStatus::InvalidRequest);
    assert!(double.sent().is_empty());
    assert_eq!(vault.times_asked(), 0);
}

/// A definition with one custom action on one fixed host. `confirm` sets the owner's flag when
/// given; `None` leaves the key out.
fn custom_json(method: &str, confirm: Option<bool>) -> String {
    let mut action = serde_json::json!({
        "name": "order.write",
        "host": "api.acme.example",
        "method": method,
        "path": "/v1/orders/{order_id}",
        "params": [{"name": "order_id", "place": "path", "kind": {"type": "token"}}],
        "auth": {"header": "X-Api-Key", "prefix": ""},
        "response": {"fields": ["id", "status"]}
    });
    if let Some(flag) = confirm {
        action["owner_confirms_each_use"] = serde_json::json!(flag);
    }
    serde_json::json!({"connector": "custom.acme", "actions": [action]}).to_string()
}

/// A definition whose host, path, auth header and response field are the given ones.
fn custom_with(host: &str, path: &str, header: &str, field: &str) -> String {
    serde_json::json!({
        "connector": "custom.acme",
        "actions": [{
            "name": "order.read",
            "host": host,
            "method": "GET",
            "path": path,
            "params": [{"name": "order_id", "place": "path", "kind": {"type": "token"}}],
            "auth": {"header": header, "prefix": ""},
            "response": {"fields": [field]}
        }]
    })
    .to_string()
}

fn refused_at_load(json: &str) -> bool {
    matches!(
        load_custom(json, null_transport()),
        Err(ConnectorError::InvalidDefinition(_))
    )
}

// Smuggling through parameters and paths.

#[test]
fn smuggled_path_parameters_are_refused_before_the_network(
) -> Result<(), Box<dyn std::error::Error>> {
    let cases: &[&[(&str, &str)]] = &[
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("host", "evil.example"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("url", "https://e.example"),
        ],
        &[("owner", "octo/evil"), ("repo", "hello"), ("number", "1")],
        &[("owner", "octo%2fevil"), ("repo", "hello"), ("number", "1")],
        &[("owner", ".."), ("repo", "hello"), ("number", "1")],
        &[("owner", "."), ("repo", "hello"), ("number", "1")],
        &[
            ("owner", "octo"),
            ("repo", "a\r\nHost: evil.example"),
            ("number", "1"),
        ],
        &[("owner", "octo"), ("repo", "a?x=1"), ("number", "1")],
        &[("owner", "octo"), ("repo", "a#frag"), ("number", "1")],
        &[
            ("owner", "octo%0d%0aHost:%20evil"),
            ("repo", "hello"),
            ("number", "1"),
        ],
        &[("owner", "octo"), ("repo", "%2e%2e"), ("number", "1")],
        &[
            ("owner", "octo"),
            ("repo", "hello%2f..%2fuser"),
            ("number", "1"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1/../../user"),
        ],
        &[("owner", "octo"), ("repo", "hello"), ("number", "007")],
        &[("owner", "octo"), ("repo", "hello"), ("number", "1%2e%2e")],
        &[("owner", "octo"), ("repo", "hello")],
    ];
    for params in cases {
        let double = Double::answering(200, "{}");
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let request = call("github", "pr.read", params);
        let outcome = run(&gateway, &request, &github_grants(), &vault);
        assert_refused_before_network(&outcome, &double, &vault);
    }
    Ok(())
}

#[test]
fn smuggled_query_values_are_refused_before_the_network() -> Result<(), Box<dyn std::error::Error>>
{
    let cases: &[&[(&str, &str)]] = &[
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("state", "open&repo=evil"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("state", "open\r\nX-Injected: y"),
        ],
        &[("owner", "octo"), ("repo", "hello"), ("state", "bogus")],
        &[("owner", "octo"), ("repo", "hello"), ("per_page", "51")],
        &[("owner", "octo"), ("repo", "hello"), ("per_page", "0")],
        &[("owner", "octo"), ("repo", "hello"), ("page", "0")],
        &[("owner", "octo"), ("repo", "hello"), ("page", "1&x=y")],
    ];
    for params in cases {
        let double = Double::answering(200, "[]");
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let request = call("github", "pr.list", params);
        let outcome = run(&gateway, &request, &github_grants(), &vault);
        assert_refused_before_network(&outcome, &double, &vault);
    }
    Ok(())
}

#[test]
fn a_header_named_as_a_parameter_is_refused_before_the_network(
) -> Result<(), Box<dyn std::error::Error>> {
    let cases: &[&[(&str, &str)]] = &[
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("Authorization", "Bearer x"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("X-Forwarded-For", "10.0.0.1"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("Host", "evil.example"),
        ],
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("number", "1"),
            ("PRIVATE-TOKEN", "x"),
        ],
    ];
    for params in cases {
        let double = Double::answering(200, "{}");
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let request = call("github", "pr.read", params);
        let outcome = run(&gateway, &request, &github_grants(), &vault);
        assert_refused_before_network(&outcome, &double, &vault);
    }
    Ok(())
}

#[test]
fn unknown_connector_and_action_send_nothing() -> Result<(), Box<dyn std::error::Error>> {
    let double = Double::answering(200, "{}");
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let outcome = run(
        &gateway,
        &call("nope", "pr.read", &[]),
        &github_grants(),
        &vault,
    );
    assert_refused_before_network(&outcome, &double, &vault);
    let outcome = run(
        &gateway,
        &call("github", "pr.delete", &[]),
        &github_grants(),
        &vault,
    );
    assert_refused_before_network(&outcome, &double, &vault);
    Ok(())
}

#[test]
fn the_url_is_the_fixed_host_and_path() -> Result<(), Box<dyn std::error::Error>> {
    let double = Double::answering(200, "[]");
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let request = call(
        "github",
        "pr.list",
        &[
            ("owner", "octo"),
            ("repo", "hello-world"),
            ("state", "closed"),
        ],
    );
    let outcome = run(&gateway, &request, &github_grants(), &vault);
    assert!(outcome.result.is_ok());
    assert_eq!(outcome.receipt.status, ReceiptStatus::Ok);
    assert_eq!(
        double.sent(),
        vec![
            "https://api.github.com/repos/octo/hello-world/pulls?state=closed&per_page=30"
                .to_string()
        ]
    );
    Ok(())
}

#[test]
fn only_allow_listed_scalars_reach_the_agent() -> Result<(), Box<dyn std::error::Error>> {
    let body = serde_json::json!([{
        "number": 1,
        "title": "t",
        "state": "open",
        "body": "private description text",
        "user": {"login": "octo", "avatar_url": "https://example.invalid/a.png"}
    }])
    .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let outcome = run(
        &gateway,
        &call("github", "pr.list", &[("owner", "octo"), ("repo", "hello")]),
        &github_grants(),
        &vault,
    );
    let result = outcome.result?;
    let item = &result.value()["items"][0];
    assert_eq!(item["title"], "t");
    assert_eq!(item["user"]["login"], "octo");
    assert!(item.get("body").is_none());
    assert!(item["user"].get("avatar_url").is_none());
    Ok(())
}

#[test]
fn the_policy_sends_nothing_and_asks_for_no_secret_unless_it_allows(
) -> Result<(), Box<dyn std::error::Error>> {
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let mut budget = github_grants();
    for g in &mut budget {
        g.use_budget = 0;
    }
    let mut fresh = github_grants();
    for g in &mut fresh {
        g.approval_mode = ApprovalMode::FreshEveryUse;
    }
    let cases: Vec<(Vec<Grant>, ReceiptStatus)> = vec![
        (Vec::new(), ReceiptStatus::ApprovalRequired),
        (
            vec![grant(
                "api.github.com",
                &["POST"],
                &["/repos/{owner}/{repo}/pulls/{number}"],
                262_144,
            )],
            ReceiptStatus::ApprovalRequired,
        ),
        (
            vec![grant(
                "api.github.com",
                &["GET"],
                &["/repos/{owner}/{repo}/issues/{number}"],
                262_144,
            )],
            ReceiptStatus::ApprovalRequired,
        ),
        (
            vec![grant(
                "api.gitlab.com",
                &["GET"],
                &["/repos/{owner}/{repo}/pulls/{number}"],
                262_144,
            )],
            ReceiptStatus::ApprovalRequired,
        ),
        (budget, ReceiptStatus::ApprovalRequired),
        (fresh, ReceiptStatus::ApprovalRequired),
    ];
    for (grants, expected) in cases {
        let double = Double::answering(200, "{}");
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let outcome = run(&gateway, &call("github", "pr.read", &read), &grants, &vault);
        assert_eq!(outcome.receipt.status, expected);
        assert!(outcome.result.is_err());
        assert!(double.sent().is_empty());
        assert_eq!(vault.times_asked(), 0);
    }

    let double = Double::answering(200, "{}");
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let mut late = call("github", "pr.read", &read);
    late.deadline = 500;
    let outcome = run(&gateway, &late, &github_grants(), &vault);
    assert_eq!(outcome.receipt.status, ReceiptStatus::Expired);
    let mut other = call("github", "pr.read", &read);
    other.principal_id = "agent-2".to_string();
    let outcome = run(&gateway, &other, &github_grants(), &vault);
    assert_eq!(outcome.receipt.status, ReceiptStatus::Denied);
    assert!(double.sent().is_empty());
    assert_eq!(vault.times_asked(), 0);
    Ok(())
}

// Definitions and dot segments, refused at load.

#[test]
fn forged_custom_definitions_are_refused_at_load() -> Result<(), Box<dyn std::error::Error>> {
    let good = custom_with(
        "api.acme.example",
        "/v1/orders/{order_id}",
        "X-Api-Key",
        "id",
    );
    assert!(load_custom(&good, null_transport()).is_ok());

    let hosts = [
        "api.acme.example:443",
        "user@api.acme.example",
        "*.acme.example",
        "127.0.0.1",
        "localhost",
        "api.acme.example.",
        "API.acme.example",
        "169.254.169.254",
        "svc.internal",
    ];
    for host in hosts {
        let json = custom_with(host, "/v1/orders/{order_id}", "X-Api-Key", "id");
        assert!(refused_at_load(&json), "host accepted");
    }

    let paths = [
        "/v1/../orders/{order_id}",
        "/v1/%2e%2e/{order_id}",
        "/v1/orders/{order_id}?x=1",
        "/v1//orders/{order_id}",
    ];
    for path in paths {
        let json = custom_with("api.acme.example", path, "X-Api-Key", "id");
        assert!(refused_at_load(&json), "path accepted");
    }

    for header in ["Host", "Cookie", "Content-Length"] {
        let json = custom_with("api.acme.example", "/v1/orders/{order_id}", header, "id");
        assert!(refused_at_load(&json), "header accepted");
    }

    for field in ["access_token", "api_key", "session_id", "Signature"] {
        let json = custom_with(
            "api.acme.example",
            "/v1/orders/{order_id}",
            "X-Api-Key",
            field,
        );
        assert!(refused_at_load(&json), "response field accepted");
    }
    Ok(())
}

#[test]
fn a_custom_connector_cannot_take_a_built_in_id() -> Result<(), Box<dyn std::error::Error>> {
    let json = custom_json("GET", None).replace("custom.acme", "github");
    assert!(refused_at_load(&json));
    Ok(())
}

// Redirects, oversize bodies and unknown shapes fail closed.

#[test]
fn redirects_are_refused() -> Result<(), Box<dyn std::error::Error>> {
    for status in [301u16, 302, 307] {
        let double = Double::answering(status, "");
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
        let outcome = run(
            &gateway,
            &call("github", "pr.read", &read),
            &github_grants(),
            &vault,
        );
        assert_eq!(outcome.result, Err(ConnectorError::RedirectRefused));
        assert_eq!(outcome.receipt.status, ReceiptStatus::TransportFailure);
        assert_eq!(outcome.receipt.http_status, None);
    }
    Ok(())
}

#[test]
fn an_oversize_body_is_refused() -> Result<(), Box<dyn std::error::Error>> {
    let big = format!("{{\"number\":1,\"title\":\"{}\"}}", "x".repeat(200));
    let double = Double::answering(200, &big);
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let grants = vec![grant(
        "api.github.com",
        &["GET"],
        &["/repos/{owner}/{repo}/pulls/{number}"],
        64,
    )];
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let outcome = run(&gateway, &call("github", "pr.read", &read), &grants, &vault);
    assert_eq!(outcome.result, Err(ConnectorError::ResponseTooLarge));
    assert_eq!(outcome.receipt.status, ReceiptStatus::TransportFailure);
    Ok(())
}

#[test]
fn an_unknown_response_shape_fails_closed() -> Result<(), Box<dyn std::error::Error>> {
    let read = vec![("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let list = vec![("owner", "octo"), ("repo", "hello")];
    let unexpected = ConnectorError::ResponseRejected("unexpected shape");
    let stripe = vec![grant(
        "api.stripe.com",
        &["GET"],
        &["/v1/invoices"],
        524_288,
    )];
    type Scenario<'a> = (
        &'a str,
        &'a str,
        u16,
        &'a str,
        Vec<Grant>,
        Vec<(&'a str, &'a str)>,
        ConnectorError,
    );
    let scenarios: Vec<Scenario> = vec![
        (
            "github",
            "pr.read",
            200,
            "[1,2]",
            github_grants(),
            read.clone(),
            unexpected.clone(),
        ),
        (
            "github",
            "pr.read",
            200,
            "not json",
            github_grants(),
            read.clone(),
            ConnectorError::ResponseRejected("not JSON"),
        ),
        (
            "github",
            "pr.list",
            200,
            "{\"number\":1}",
            github_grants(),
            list.clone(),
            unexpected.clone(),
        ),
        (
            "github",
            "pr.list",
            200,
            "[1]",
            github_grants(),
            list.clone(),
            unexpected.clone(),
        ),
        (
            "github",
            "pr.read",
            200,
            "{\"unrelated\":1}",
            github_grants(),
            read.clone(),
            unexpected.clone(),
        ),
        (
            "github",
            "pr.list",
            200,
            "[{\"unrelated\":1}]",
            github_grants(),
            list.clone(),
            unexpected.clone(),
        ),
        (
            "stripe",
            "invoice.list",
            200,
            "[]",
            stripe,
            Vec::new(),
            unexpected,
        ),
        (
            "github",
            "pr.read",
            500,
            "{\"message\":\"x\"}",
            github_grants(),
            read.clone(),
            ConnectorError::Upstream { status: 500 },
        ),
    ];
    for (connector, action, status, body, grants, params, expected) in scenarios {
        let double = Double::answering(status, body);
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let outcome = run(&gateway, &call(connector, action, &params), &grants, &vault);
        assert_eq!(outcome.result, Err(expected));
    }
    Ok(())
}

// The secret: every encoding removed, short secrets refused, nothing in an error or a receipt.

#[test]
fn the_secret_is_removed_in_every_encoding() -> Result<(), Box<dyn std::error::Error>> {
    let hex_lower: String = SECRET.bytes().map(|b| format!("{b:02x}")).collect();
    let hex_upper: String = SECRET.bytes().map(|b| format!("{b:02X}")).collect();
    let escaped_every: String = SECRET.bytes().map(|b| format!("%{b:02x}")).collect();
    let json_escaped = r#"ab\"cd\\ef-12"#;
    let needles: Vec<String> = vec![
        SECRET.to_string(),
        json_escaped.to_string(),
        "ab%22cd%5Cef-12".to_string(),
        "ab%22cd%5cef-12".to_string(),
        escaped_every.clone(),
        hex_lower.clone(),
        hex_upper.clone(),
        "YWIiY2RcZWYtMTI=".to_string(),
        "YWIiY2RcZWYtMTI".to_string(),
    ];
    let body = serde_json::json!({
        "number": 1,
        "title": format!("x {SECRET} y"),
        "state": "open",
        "html_url": "YWIiY2RcZWYtMTI=",
        "mergeable": "YWIiY2RcZWYtMTI",
        "created_at": hex_lower,
        "updated_at": hex_upper,
        "head": {"ref": json_escaped},
        "base": {"ref": "ab%22cd%5Cef-12"},
        "user": {"login": escaped_every}
    })
    .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let outcome = run(
        &gateway,
        &call("github", "pr.read", &read),
        &github_grants(),
        &vault,
    );
    let result = outcome.result?;
    let text = result.to_json().to_ascii_lowercase();
    for needle in &needles {
        assert!(!text.contains(needle.to_ascii_lowercase().as_str()));
    }
    assert_eq!(result.value()["title"], "x [redacted] y");
    assert_eq!(result.value()["head"]["ref"], "[redacted]");
    assert_eq!(result.value()["state"], "open");
    Ok(())
}

#[test]
fn base64_and_url_safe_forms_are_removed() -> Result<(), Box<dyn std::error::Error>> {
    let body = serde_json::json!({
        "number": 1,
        "title": "Pz8/Pj4+YWJj",
        "state": "open",
        "head": {"ref": "Pz8_Pj4-YWJj"},
        "base": {"ref": "???>>>abc"},
        "user": {"login": "Pz8/Pj4+YWJj"}
    })
    .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET_SYMBOLS);
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let outcome = run(
        &gateway,
        &call("github", "pr.read", &read),
        &github_grants(),
        &vault,
    );
    let result = outcome.result?;
    assert_eq!(result.value()["title"], "[redacted]");
    assert_eq!(result.value()["head"]["ref"], "[redacted]");
    assert_eq!(result.value()["base"]["ref"], "[redacted]");
    assert_eq!(result.value()["user"]["login"], "[redacted]");
    Ok(())
}

#[test]
fn a_short_secret_keeps_the_raw_rule_and_is_refused_before_the_network(
) -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        scrub("id abc1234 end", "abc1234"),
        "id [redacted] end".to_string()
    );
    for secret in ["abc1234", "abc def-gh"] {
        let double = Double::answering(200, "{}");
        let gateway = standard(&double)?;
        let vault = Vault::holding(secret);
        let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
        let outcome = run(
            &gateway,
            &call("github", "pr.read", &read),
            &github_grants(),
            &vault,
        );
        assert_eq!(outcome.result, Err(ConnectorError::SecretUnusable));
        assert_eq!(outcome.receipt.status, ReceiptStatus::Unavailable);
        assert!(double.sent().is_empty());
    }
    Ok(())
}

#[test]
fn the_secret_never_reaches_an_error_or_a_receipt() -> Result<(), Box<dyn std::error::Error>> {
    let json_escaped = r#"ab\"cd\\ef-12"#;
    // The first three answers reach the scrub and come back as a result; the rest are refused.
    let bodies: Vec<(u16, String)> = vec![
        (
            200,
            serde_json::json!({"number": 1, "title": SECRET}).to_string(),
        ),
        (
            200,
            serde_json::json!({"number": 1, "title": format!("pre {json_escaped} post")})
                .to_string(),
        ),
        (
            200,
            serde_json::json!({"number": 1, "title": format!("x {SECRET}"), "state": SECRET})
                .to_string(),
        ),
        (200, serde_json::json!([SECRET]).to_string()),
        (200, format!("not json {SECRET}")),
        (500, serde_json::json!({"echo": SECRET}).to_string()),
    ];
    for (status, body) in bodies {
        let double = Double::answering(status, &body);
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
        let outcome = run(
            &gateway,
            &call("github", "pr.read", &read),
            &github_grants(),
            &vault,
        );
        let mut seen = format!("{:?} {}", outcome.result, outcome.receipt.to_json());
        if let Err(e) = &outcome.result {
            seen.push_str(&e.to_string());
        }
        assert!(!seen.contains(SECRET));
        assert!(!seen.contains(json_escaped));
    }
    Ok(())
}

// Custom write methods: the owner's flag, and the approval it forces.

#[test]
fn write_methods_need_the_owner_flag_at_load() -> Result<(), Box<dyn std::error::Error>> {
    for method in ["PUT", "PATCH", "DELETE"] {
        assert!(refused_at_load(&custom_json(method, None)));
        assert!(refused_at_load(&custom_json(method, Some(false))));
        assert!(load_custom(&custom_json(method, Some(true)), null_transport()).is_ok());
    }
    for method in ["GET", "POST"] {
        assert!(load_custom(&custom_json(method, None), null_transport()).is_ok());
    }
    assert!(load_custom(&custom_json("GET", Some(true)), null_transport()).is_ok());
    Ok(())
}

#[test]
fn an_owner_confirmed_write_needs_approval_on_every_call() -> Result<(), Box<dyn std::error::Error>>
{
    for method in ["PUT", "PATCH", "DELETE"] {
        let double = Double::answering(200, r#"{"id":"o1","status":"paid"}"#);
        let transport: Arc<dyn Transport> = double.clone();
        let connector = load_custom(&custom_json(method, Some(true)), transport)?;
        let mut gateway = Gateway::new();
        gateway.register(Box::new(connector))?;
        let grants = vec![grant(
            "api.acme.example",
            &[method],
            &["/v1/orders/{order_id}"],
            262_144,
        )];
        let vault = Vault::holding(SECRET);
        let request = call("custom.acme", "order.write", &[("order_id", "o1")]);
        for _ in 0..2 {
            let outcome = run(&gateway, &request, &grants, &vault);
            assert_eq!(outcome.receipt.status, ReceiptStatus::ApprovalRequired);
            assert_eq!(outcome.receipt.decision, Some(Decision::ApprovalRequired));
            assert!(outcome.result.is_err());
        }
        assert!(double.sent().is_empty());
        assert_eq!(vault.times_asked(), 0);
    }
    Ok(())
}

#[test]
fn a_get_without_the_flag_keeps_today_behaviour() -> Result<(), Box<dyn std::error::Error>> {
    let double = Double::answering(200, r#"{"id":"o1","status":"paid","total":12}"#);
    let transport: Arc<dyn Transport> = double.clone();
    let connector = load_custom(&custom_json("GET", None), transport)?;
    let mut gateway = Gateway::new();
    gateway.register(Box::new(connector))?;
    let grants = vec![grant(
        "api.acme.example",
        &["GET"],
        &["/v1/orders/{order_id}"],
        262_144,
    )];
    let vault = Vault::holding(SECRET);
    let request = call("custom.acme", "order.write", &[("order_id", "o1")]);
    let outcome = run(&gateway, &request, &grants, &vault);
    assert_eq!(outcome.receipt.status, ReceiptStatus::Ok);
    let result = outcome.result?;
    assert_eq!(result.value()["id"], "o1");
    assert!(result.value().get("total").is_none());
    assert_eq!(
        double.sent(),
        vec!["https://api.acme.example/v1/orders/o1".to_string()]
    );
    assert_eq!(vault.times_asked(), 1);
    Ok(())
}

#[test]
fn post_is_a_write_and_get_is_not() -> Result<(), Box<dyn std::error::Error>> {
    assert!(HttpMethod::Post.is_write());
    assert!(HttpMethod::Put.is_write());
    assert!(HttpMethod::Patch.is_write());
    assert!(HttpMethod::Delete.is_write());
    assert!(!HttpMethod::Get.is_write());

    let gateway = standard(&Double::answering(200, "{}"))?;
    let create = call(
        "github",
        "pr.create",
        &[
            ("owner", "octo"),
            ("repo", "hello"),
            ("title", "Add x"),
            ("head", "feature/x"),
            ("base", "main"),
        ],
    );
    let (plan, _) = gateway.plan(&create)?;
    assert!(plan.is_write());
    assert!(!plan.owner_confirms_each_use());
    let read = call(
        "github",
        "pr.read",
        &[("owner", "octo"), ("repo", "hello"), ("number", "1")],
    );
    let (plan, _) = gateway.plan(&read)?;
    assert!(!plan.is_write());

    // The receipt carries the write marker: a refused create is still a write in the audit line.
    let vault = Vault::holding(SECRET);
    let refused_create = run(&gateway, &create, &[], &vault);
    assert!(refused_create.receipt.write);
    let refused_read = run(&gateway, &read, &[], &vault);
    assert!(!refused_read.receipt.write);
    Ok(())
}

#[test]
fn a_second_connector_with_the_same_id_is_refused() -> Result<(), Box<dyn std::error::Error>> {
    let double = Double::answering(200, "{}");
    let mut gateway = standard(&double)?;
    let transport: Arc<dyn Transport> = double.clone();
    let refused = gateway.register(Box::new(github::connector(transport)?));
    assert!(matches!(refused, Err(ConnectorError::InvalidDefinition(_))));
    for id in ["github", "stripe", "gitlab", "cloudflare"] {
        assert!(gateway.connector(id).is_some());
    }
    Ok(())
}

// GitLab: merge requests, fixed URL, token only in the header.

#[test]
fn gitlab_merge_requests_are_a_fixed_url_with_the_token_in_its_header(
) -> Result<(), Box<dyn std::error::Error>> {
    let gateway = standard(&Double::answering(200, "[]"))?;
    let merged = call("gitlab", "mr.list", &[("id", "42"), ("state", "merged")]);
    let (plan, _) = gateway.plan(&merged)?;
    assert_eq!(
        plan.url(),
        "https://gitlab.com/api/v4/projects/42/merge_requests?state=merged"
    );
    let default_state = call("gitlab", "mr.list", &[("id", "42")]);
    let (plan, _) = gateway.plan(&default_state)?;
    assert_eq!(
        plan.url(),
        "https://gitlab.com/api/v4/projects/42/merge_requests?state=opened"
    );
    let prepared = plan.bind(&SecretString::new(GITLAB_TOKEN.to_string()))?;
    let headers = prepared.redacted_headers();
    assert!(headers.contains(&("PRIVATE-TOKEN".to_string(), "[redacted]".to_string())));
    assert!(!prepared.url().contains(GITLAB_TOKEN));

    for params in [
        vec![("id", "0")],
        vec![("id", "4/../5")],
        vec![("id", "42abc")],
        vec![("id", "-1")],
        vec![("id", "42"), ("state", "open")],
        vec![("id", "42"), ("state", "all&x=1")],
        vec![],
    ] {
        assert!(gateway.plan(&call("gitlab", "mr.list", &params)).is_err());
    }
    Ok(())
}

#[test]
fn gitlab_keeps_only_the_summary_fields() -> Result<(), Box<dyn std::error::Error>> {
    let body = serde_json::json!([{
        "iid": 3,
        "title": "Fix",
        "state": "opened",
        "web_url": "https://gitlab.com/g/p/-/merge_requests/3",
        "description": "private notes",
        "author": {"username": "x"}
    }])
    .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(GITLAB_TOKEN);
    let grants = vec![grant(
        "gitlab.com",
        &["GET"],
        &["/api/v4/projects/{id}/merge_requests"],
        262_144,
    )];
    let outcome = run(
        &gateway,
        &call("gitlab", "mr.list", &[("id", "42")]),
        &grants,
        &vault,
    );
    let result = outcome.result?;
    let item = &result.value()["items"][0];
    assert_eq!(item["iid"], 3);
    assert_eq!(item.as_object().map(|o| o.len()), Some(4));
    assert!(!result.to_json().contains(GITLAB_TOKEN));
    assert_eq!(
        double.sent(),
        vec!["https://gitlab.com/api/v4/projects/42/merge_requests?state=opened".to_string()]
    );
    Ok(())
}

// Cloudflare: zones, bounded paging, bearer token, a fixed set of fields.

#[test]
fn cloudflare_zones_are_bounded_and_read_only() -> Result<(), Box<dyn std::error::Error>> {
    let gateway = standard(&Double::answering(200, "{}"))?;
    let defaults = call("cloudflare", "zone.list", &[]);
    let (plan, _) = gateway.plan(&defaults)?;
    assert_eq!(
        plan.url(),
        "https://api.cloudflare.com/client/v4/zones?page=1&per_page=20"
    );
    let explicit = call(
        "cloudflare",
        "zone.list",
        &[("page", "2"), ("per_page", "50")],
    );
    let (plan, _) = gateway.plan(&explicit)?;
    assert_eq!(
        plan.url(),
        "https://api.cloudflare.com/client/v4/zones?page=2&per_page=50"
    );
    for (page, per_page) in [("101", "20"), ("0", "20"), ("1", "51"), ("1", "0")] {
        let request = call(
            "cloudflare",
            "zone.list",
            &[("page", page), ("per_page", per_page)],
        );
        assert!(gateway.plan(&request).is_err());
    }
    let (plan, _) = gateway.plan(&defaults)?;
    let prepared = plan.bind(&SecretString::new(CLOUDFLARE_TOKEN.to_string()))?;
    let headers = prepared.redacted_headers();
    assert!(headers.contains(&("Authorization".to_string(), "[redacted]".to_string())));
    Ok(())
}

#[test]
fn cloudflare_keeps_only_id_name_status_and_the_total() -> Result<(), Box<dyn std::error::Error>> {
    let body = serde_json::json!({
        "success": true,
        "errors": [],
        "messages": [],
        "result": [{
            "id": "z1",
            "name": "example.com",
            "status": "active",
            "account": {"id": "acc-1"},
            "name_servers": ["a.ns.example"]
        }],
        "result_info": {"page": 1, "per_page": 20, "total_count": 1}
    })
    .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(CLOUDFLARE_TOKEN);
    let grants = vec![grant(
        "api.cloudflare.com",
        &["GET"],
        &["/client/v4/zones"],
        262_144,
    )];
    let outcome = run(
        &gateway,
        &call("cloudflare", "zone.list", &[]),
        &grants,
        &vault,
    );
    let result = outcome.result?;
    let item = &result.value()["items"][0];
    assert_eq!(item["name"], "example.com");
    assert_eq!(item.as_object().map(|o| o.len()), Some(3));
    assert_eq!(result.value()["result_info"]["total_count"], 1);
    assert!(result.value().get("success").is_none());
    assert!(!result.to_json().contains(CLOUDFLARE_TOKEN));
    assert_eq!(
        double.sent(),
        vec!["https://api.cloudflare.com/client/v4/zones?page=1&per_page=20".to_string()]
    );
    Ok(())
}

#[test]
fn cloudflare_without_a_result_list_fails_closed() -> Result<(), Box<dyn std::error::Error>> {
    let double = Double::answering(200, r#"{"success":true}"#);
    let gateway = standard(&double)?;
    let vault = Vault::holding(CLOUDFLARE_TOKEN);
    let grants = vec![grant(
        "api.cloudflare.com",
        &["GET"],
        &["/client/v4/zones"],
        262_144,
    )];
    let outcome = run(
        &gateway,
        &call("cloudflare", "zone.list", &[]),
        &grants,
        &vault,
    );
    assert_eq!(
        outcome.result,
        Err(ConnectorError::ResponseRejected("unexpected shape"))
    );
    Ok(())
}

// The secret hidden in a larger encoding, partly escaped, or as a number.

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, written here so the test does not depend on a crate.
fn b64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (at(0) << 16) | (at(1) << 8) | at(2);
        for i in 0..4u32 {
            if (i as usize) <= chunk.len() {
                out.push(char::from(B64[((n >> (18 - 6 * i)) & 0x3f) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn a_secret_inside_a_larger_base64_blob_is_removed() -> Result<(), Box<dyn std::error::Error>> {
    // A Basic-auth style echo, and blobs that start at each alignment inside a longer run.
    let blobs = [
        format!("Basic {}", b64(format!("user:{SECRET}").as_bytes())),
        format!("Zz{}", b64(format!("x{SECRET}").as_bytes())),
        format!("Q{}", b64(format!("ua{SECRET}").as_bytes())),
    ];
    let needle = b64(SECRET.as_bytes());
    for blob in blobs {
        let body = serde_json::json!({"number": 1, "title": blob}).to_string();
        let double = Double::answering(200, &body);
        let gateway = standard(&double)?;
        let vault = Vault::holding(SECRET);
        let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
        let outcome = run(
            &gateway,
            &call("github", "pr.read", &read),
            &github_grants(),
            &vault,
        );
        let result = outcome.result?;
        assert_eq!(result.value()["title"], "[redacted]");
        assert!(!result.to_json().contains(needle.as_str()));
    }
    Ok(())
}

#[test]
fn a_partly_percent_encoded_secret_is_removed() -> Result<(), Box<dyn std::error::Error>> {
    // The quote is escaped, the backslash and the rest are raw.
    let partly = "ab%22cd\\ef-12";
    let body = serde_json::json!({"number": 1, "title": partly, "state": format!("s {partly} e")})
        .to_string();
    let double = Double::answering(200, &body);
    let gateway = standard(&double)?;
    let vault = Vault::holding(SECRET);
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let outcome = run(
        &gateway,
        &call("github", "pr.read", &read),
        &github_grants(),
        &vault,
    );
    let result = outcome.result?;
    assert_eq!(result.value()["title"], "[redacted]");
    assert_eq!(result.value()["state"], "[redacted]");
    assert!(!result.to_json().contains(partly));
    Ok(())
}

#[test]
fn a_numeric_secret_in_a_number_field_refuses_the_response(
) -> Result<(), Box<dyn std::error::Error>> {
    const DIGITS: &str = "4815162342";
    let double = Double::answering(
        200,
        r#"{"number": 4815162342, "title": "t", "state": "open"}"#,
    );
    let gateway = standard(&double)?;
    let vault = Vault::holding(DIGITS);
    let read = [("owner", "octo"), ("repo", "hello"), ("number", "1")];
    let outcome = run(
        &gateway,
        &call("github", "pr.read", &read),
        &github_grants(),
        &vault,
    );
    assert_eq!(
        outcome.result,
        Err(ConnectorError::ResponseRejected("credential in response"))
    );
    assert_eq!(outcome.receipt.status, ReceiptStatus::ResponseRejected);
    assert!(!outcome.receipt.to_json().contains(DIGITS));
    Ok(())
}
