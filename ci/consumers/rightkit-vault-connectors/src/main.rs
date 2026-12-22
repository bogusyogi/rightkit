// rightkit-vault-connectors 0.1.0 consumed by exact registry pin, outside the workspace.
//
// Proves, offline, that requests are built to the exact host, method, path and headers an action allows
// (the secret only in the declared auth header), that request-forgery inputs are refused, that custom
// action definitions are validated at load, that responses are allow-listed and redacted by value, and
// that the gateway calls policy::authorize first, reads the secret only after an allow, sends nothing
// otherwise and writes a receipt without a secret.
// Does not prove: HttpTransport against a real server (no network is used here), or any real GitHub or
// Stripe response beyond the shapes fed in below.
// State: none. No files, no network, no process, no user data.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rightkit_vault_connectors::policy::{
    ApprovalMode, Decision, DenyReason, Grant, Principal, PrincipalStatus, PrincipalType,
};
use rightkit_vault_connectors::{
    github, load_custom, scrub, stripe, CallRequest, Connector, ConnectorError, Gateway,
    HttpTransport, PolicyContext, PreparedRequest, RawResponse, ReceiptStatus, SecretProvider,
    SecretString, Transport, MAX_CUSTOM_BYTES,
};
use serde_json::json;

const SECRET: &str = "ghp_synthetic_canary_0123456789abcdef";
const SECRET_ENCODED_FORM: &str = "tok/en+value=AbC123xyz";

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn secret() -> SecretString {
    SecretString::new(SECRET.to_string())
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// A transport that sends nothing: it records what it was handed and answers a canned response.
struct Canned {
    status: u16,
    body: Vec<u8>,
    calls: AtomicUsize,
    seen: Mutex<Vec<Seen>>,
}

#[derive(Clone)]
struct Seen {
    url: String,
    method: String,
    real_headers: Vec<(String, String)>,
    redacted_headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

impl Canned {
    fn new(status: u16, body: &str) -> Arc<Canned> {
        Arc::new(Canned {
            status,
            body: body.as_bytes().to_vec(),
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last(&self) -> Seen {
        self.seen
            .lock()
            .expect("lock")
            .last()
            .cloned()
            .expect("a request was recorded")
    }
}

impl Transport for Canned {
    fn send(&self, request: &PreparedRequest) -> Result<RawResponse, ConnectorError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let http = request.http_request()?;
        self.seen.lock().expect("lock").push(Seen {
            url: request.url(),
            method: request.method().as_str().to_string(),
            real_headers: http.headers.clone(),
            redacted_headers: request.redacted_headers(),
            body: request.body().map(|b| b.to_vec()),
        });
        Ok(RawResponse {
            status: self.status,
            body: self.body.clone(),
        })
    }
}

/// Counts how often the broker was asked for the secret.
struct Provider {
    calls: AtomicUsize,
    value: Result<String, ConnectorError>,
}

impl Provider {
    fn good() -> Provider {
        Provider {
            calls: AtomicUsize::new(0),
            value: Ok(SECRET.to_string()),
        }
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl SecretProvider for Provider {
    fn secret(&self, resource_id: &str) -> Result<SecretString, ConnectorError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!resource_id.is_empty());
        self.value.clone().map(SecretString::new)
    }
}

fn idle_transport() -> Arc<dyn Transport> {
    Canned::new(200, "{}")
}

fn gh() -> impl Connector {
    github::connector(idle_transport()).expect("github connector")
}

fn refused(conn: &dyn Connector, action: &str, pairs: &[(&str, &str)]) -> ConnectorError {
    conn.plan(action, &params(pairs))
        .err()
        .unwrap_or_else(|| panic!("{action} {pairs:?} must be refused"))
}

fn assert_text_is_clean(e: &ConnectorError) {
    let text = format!("{e} {e:?}");
    assert!(!text.contains(SECRET), "an error never carries the secret");
    assert!(
        !text.contains(['\r', '\n']),
        "an error never carries a line break"
    );
}

// ---------------------------------------------------------------- requests

fn built_requests() {
    let conn = gh();
    assert_eq!(conn.id(), "github");
    let names: Vec<&str> = conn.actions().iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["pr.list", "pr.read", "pr.create"]);

    // pr.list: fixed host, no port, canonical path, query in declaration order, defaults applied.
    let plan = conn
        .plan(
            "pr.list",
            &params(&[("owner", "octo-org"), ("repo", "hello.world")]),
        )
        .expect("plan");
    assert_eq!(plan.host(), "api.github.com");
    assert_eq!(plan.method().as_str(), "GET");
    assert_eq!(plan.path(), "/repos/octo-org/hello.world/pulls");
    assert_eq!(
        plan.url(),
        "https://api.github.com/repos/octo-org/hello.world/pulls?state=open&per_page=30"
    );
    assert!(plan.body().is_none());

    let plan = conn
        .plan(
            "pr.list",
            &params(&[
                ("owner", "octo-org"),
                ("repo", "hello"),
                ("state", "closed"),
                ("page", "2"),
            ]),
        )
        .expect("plan");
    assert_eq!(
        plan.url(),
        "https://api.github.com/repos/octo-org/hello/pulls?state=closed&per_page=30&page=2"
    );

    // The secret is bound only after the plan, into the declared header and nowhere else.
    let prepared = plan.bind(&secret()).expect("bind");
    let http = prepared.http_request().expect("request");
    assert_eq!(http.url, plan.url());
    assert_eq!(format!("{:?}", http.method), "Get");
    assert_eq!(
        header(&http.headers, "Authorization"),
        Some(format!("Bearer {SECRET}").as_str())
    );
    let mut names: Vec<String> = http
        .headers
        .iter()
        .map(|(k, _)| k.to_ascii_lowercase())
        .collect();
    names.sort();
    assert_eq!(names, ["accept", "authorization", "x-github-api-version"]);
    let carrying: Vec<&str> = http
        .headers
        .iter()
        .filter(|(_, v)| v.contains(SECRET))
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(
        carrying,
        ["Authorization"],
        "the secret is in one header only"
    );
    assert!(!http.url.contains(SECRET) && http.body.is_empty());
    assert_eq!(
        header(&prepared.redacted_headers(), "Authorization"),
        Some("[redacted]")
    );
    assert!(
        !format!("{prepared:?}").contains(SECRET),
        "Debug never shows it"
    );
    assert!(
        !format!("{http:?}").contains(SECRET),
        "nor does the client's Debug"
    );

    // pr.read.
    let plan = conn
        .plan(
            "pr.read",
            &params(&[("owner", "octo-org"), ("repo", "hello"), ("number", "42")]),
        )
        .expect("plan");
    assert_eq!(
        plan.url(),
        "https://api.github.com/repos/octo-org/hello/pulls/42"
    );
    assert_eq!(plan.path(), "/repos/octo-org/hello/pulls/42");

    // pr.create: POST, JSON body from typed fields, no query.
    let plan = conn
        .plan(
            "pr.create",
            &params(&[
                ("owner", "octo-org"),
                ("repo", "hello"),
                ("title", "Fix: a/b?c=d&e"),
                ("head", "feature/x"),
                ("base", "main"),
                ("body", "line one\nline two\twith tab"),
                ("draft", "true"),
            ]),
        )
        .expect("plan");
    assert_eq!(plan.method().as_str(), "POST");
    assert_eq!(
        plan.url(),
        "https://api.github.com/repos/octo-org/hello/pulls"
    );
    let body: serde_json::Value =
        serde_json::from_slice(plan.body().expect("body")).expect("json body");
    assert_eq!(
        body,
        json!({
            "title": "Fix: a/b?c=d&e",
            "head": "feature/x",
            "base": "main",
            "body": "line one\nline two\twith tab",
            "draft": true
        })
    );
    let prepared = plan.bind(&secret()).expect("bind");
    let http = prepared.http_request().expect("request");
    assert_eq!(
        header(&http.headers, "Content-Type"),
        Some("application/json")
    );
    assert!(!String::from_utf8_lossy(&http.body).contains(SECRET));

    // Stripe: read-only, one fixed path.
    let s = stripe::connector(idle_transport()).expect("stripe connector");
    let plan = s.plan("invoice.list", &params(&[])).expect("plan");
    assert_eq!(plan.url(), "https://api.stripe.com/v1/invoices?limit=10");
    let plan = s
        .plan(
            "invoice.list",
            &params(&[
                ("status", "paid"),
                ("customer", "cus_123"),
                ("limit", "100"),
            ]),
        )
        .expect("plan");
    assert_eq!(
        plan.url(),
        "https://api.stripe.com/v1/invoices?limit=100&status=paid&customer=cus_123"
    );
    assert_eq!(plan.method().as_str(), "GET");
    let http = plan
        .bind(&secret())
        .expect("bind")
        .http_request()
        .expect("request");
    assert_eq!(
        header(&http.headers, "Authorization"),
        Some(format!("Bearer {SECRET}").as_str())
    );

    // A plan's response bound can be lowered by a grant, never raised.
    assert_eq!(plan.clone().with_response_cap(10).max_response_bytes(), 10);
    assert_eq!(
        plan.clone()
            .with_response_cap(u64::MAX)
            .max_response_bytes(),
        512 * 1024
    );

    // The real sender exists and names itself; it is not used here.
    assert!(format!("{:?}", HttpTransport::new()).contains("rightkit-vault-connectors/0.1.0"));
}

// ---------------------------------------------------------------- forgery

fn forgery_refusals() {
    let conn = gh();
    let base = [("owner", "octo"), ("repo", "hello"), ("number", "7")];
    let with = |key: &str, value: &str| -> Vec<(String, String)> {
        base.iter()
            .map(|(k, v)| {
                if *k == key {
                    (k.to_string(), value.to_string())
                } else {
                    (k.to_string(), v.to_string())
                }
            })
            .collect()
    };
    let long = "a".repeat(101);
    let bad_slugs = [
        "..",
        ".",
        "a/b",
        "a\\b",
        "a%2fb",
        "a%2Fb",
        "a b",
        "",
        "x\r\nHost: evil.example",
        "evil.example@x",
        "a?b",
        "a#b",
        "a:443",
        "\u{fc}ber",
        "o..o",
        "a;b",
        "a\u{0}b",
        "a\tb",
        SECRET_ENCODED_FORM,
        long.as_str(),
    ];
    for field in ["owner", "repo"] {
        for bad in bad_slugs {
            let owned = with(field, bad);
            let pairs: Vec<(&str, &str)> = owned
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let e = refused(&conn, "pr.read", &pairs);
            assert!(
                matches!(e, ConnectorError::InvalidParam { .. }),
                "{field}={bad:?} gave {e:?}"
            );
            assert_text_is_clean(&e);
        }
    }
    for bad in [
        "0",
        "07",
        "-1",
        "+1",
        "1/../2",
        "1e3",
        "1 ",
        " 1",
        "",
        "99999999999999",
        "\u{ff11}\u{ff12}",
        "1\r\n",
        "1?x=2",
        "1#",
        "0x10",
    ] {
        let owned = with("number", bad);
        let pairs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let e = refused(&conn, "pr.read", &pairs);
        assert!(
            matches!(e, ConnectorError::InvalidParam { .. }),
            "number={bad:?} gave {e:?}"
        );
    }
    // A secret-looking value in a path parameter is refused without being echoed.
    let e = refused(
        &conn,
        "pr.read",
        &[("owner", SECRET_WITH_SLASH), ("repo", "r"), ("number", "1")],
    );
    assert_text_is_clean(&e);

    // A parameter that is not declared cannot be smuggled in: no host, scheme, port or URL override.
    for name in [
        "host", "url", "scheme", "port", "base_url", "Owner", "path", "headers", "x\r\ny",
    ] {
        let mut p = params(&[("owner", "octo"), ("repo", "hello"), ("number", "7")]);
        p.insert(name.to_string(), "evil.example".to_string());
        let e = conn
            .plan("pr.read", &p)
            .err()
            .expect("undeclared parameter refused");
        assert!(
            matches!(e, ConnectorError::UnknownParam { .. }),
            "{name} gave {e:?}"
        );
        assert_text_is_clean(&e);
    }
    let e = refused(&conn, "pr.read", &[("owner", "octo"), ("number", "7")]);
    assert!(matches!(e, ConnectorError::MissingParam { .. }));

    // Query injection.
    let list = [("owner", "octo"), ("repo", "hello")];
    for (key, bad) in [
        ("state", "open&per_page=1000"),
        ("state", "all%26x"),
        ("state", "OPEN"),
        ("state", ""),
        ("per_page", "1000"),
        ("per_page", "0"),
        ("per_page", "-1"),
        ("per_page", "+5"),
        ("per_page", "5.0"),
        ("per_page", "\u{ff15}"),
        ("per_page", "5&x=1"),
        ("page", "101"),
    ] {
        let mut p = params(&list);
        p.insert(key.to_string(), bad.to_string());
        let e = conn.plan("pr.list", &p).err().expect("refused");
        assert!(
            matches!(e, ConnectorError::InvalidParam { .. }),
            "{key}={bad:?} gave {e:?}"
        );
    }

    // Body fields.
    let create = [
        ("owner", "octo"),
        ("repo", "hello"),
        ("head", "feature"),
        ("base", "main"),
    ];
    let long_title = "t".repeat(257);
    for (key, bad) in [
        ("title", "a\r\nb"),
        ("title", "a\nb"),
        ("title", "a\u{0}b"),
        ("title", "a\u{202e}b"),
        ("title", ""),
        ("title", long_title.as_str()),
        ("head", "main..evil"),
        ("head", "/main"),
        ("head", "-main"),
        ("head", "a//b"),
        ("head", "a b"),
        ("head", "a\nb"),
        ("base", "../x"),
        ("body", "a\rb"),
        ("body", "a\r\nb"),
        ("draft", "yes"),
    ] {
        let mut p = params(&create);
        p.insert("title".to_string(), "ok".to_string());
        p.insert(key.to_string(), bad.to_string());
        let e = conn.plan("pr.create", &p).err().expect("refused");
        assert!(
            matches!(e, ConnectorError::InvalidParam { .. }),
            "{key}={bad:?} gave {e:?}"
        );
    }

    // Stripe values.
    let s = stripe::connector(idle_transport()).expect("stripe");
    for (key, bad) in [
        ("customer", "cus_1&limit=100"),
        ("customer", "cus 1"),
        ("customer", "cus_1\r\nX: y"),
        ("customer", "../x"),
        ("starting_after", "in_1%26x"),
        ("status", "paid,open"),
        ("limit", "101"),
        ("limit", "0"),
    ] {
        let e = refused(&s, "invoice.list", &[(key, bad)]);
        assert!(
            matches!(e, ConnectorError::InvalidParam { .. }),
            "{key}={bad:?} gave {e:?}"
        );
    }
    // Stripe offers no write action at all.
    assert!(matches!(
        refused(&s, "invoice.create", &[]),
        ConnectorError::UnknownAction
    ));
    assert!(matches!(
        refused(&conn, "pr.merge", &[]),
        ConnectorError::UnknownAction
    ));

    // The secret itself must be usable in a header, and long enough to redact by value.
    let plan = conn.plan("pr.read", &params(&base)).expect("plan");
    let huge = "x".repeat(4097);
    for bad in [
        "abc",
        "abcdefg",
        "abcd efgh",
        "abcdefgh\r\nX-Evil: 1",
        "abcdefgh\n",
        "\u{fc}n\u{ef}c\u{f8}d\u{e9}12",
        huge.as_str(),
    ] {
        let e = plan
            .bind(&SecretString::new(bad.to_string()))
            .err()
            .expect("secret refused");
        assert_eq!(e, ConnectorError::SecretUnusable);
    }
    assert!(plan
        .bind(&SecretString::new("abcdefgh".to_string()))
        .is_ok());
}

const SECRET_WITH_SLASH: &str = "ghp_synthetic_canary_0123456789abcdef/x";

// ---------------------------------------------------------------- custom actions

fn custom_json(
    connector: &str,
    host: &str,
    path: &str,
    params: &str,
    auth: &str,
    response: &str,
    extra: &str,
) -> String {
    format!(
        r#"{{"connector":"{connector}","actions":[{{"name":"order.read","host":"{host}","method":"GET","path":"{path}","params":[{params}],"auth":{auth},"response":{response}{extra}}}]}}"#
    )
}

const OK_PARAM: &str = r#"{"name":"order_id","place":"path","kind":{"type":"token"}}"#;
const OK_AUTH: &str = r#"{"header":"X-Api-Key","prefix":""}"#;
const OK_RESPONSE: &str = r#"{"fields":["id","status","total"]}"#;

fn ok_custom() -> String {
    custom_json(
        "custom.acme",
        "api.acme.example",
        "/v1/orders/{order_id}",
        OK_PARAM,
        OK_AUTH,
        OK_RESPONSE,
        "",
    )
}

fn load_refused(label: &str, json: &str) {
    match load_custom(json, idle_transport()) {
        Err(ConnectorError::InvalidDefinition(reason)) => {
            assert!(!reason.is_empty(), "{label}: a reason is named");
        }
        Err(other) => panic!("{label}: wrong error {other:?}"),
        Ok(_) => panic!("{label}: must be refused at load"),
    }
}

fn custom_actions() {
    let conn = load_custom(&ok_custom(), idle_transport()).expect("a valid definition loads");
    assert_eq!(conn.id(), "custom.acme");
    let plan = conn
        .plan("order.read", &params(&[("order_id", "ord_123")]))
        .expect("plan");
    assert_eq!(plan.url(), "https://api.acme.example/v1/orders/ord_123");
    let http = plan
        .bind(&secret())
        .expect("bind")
        .http_request()
        .expect("request");
    assert_eq!(header(&http.headers, "X-Api-Key"), Some(SECRET));
    assert!(
        header(&http.headers, "Authorization").is_none(),
        "only the declared header"
    );
    for bad in [
        "ord/../1",
        "ord_1?x=1",
        "ord 1",
        "ord_1\r\nX: y",
        "",
        "..",
        "o%2f1",
    ] {
        let e = conn
            .plan("order.read", &params(&[("order_id", bad)]))
            .err()
            .expect("refused");
        assert!(
            matches!(e, ConnectorError::InvalidParam { .. }),
            "{bad:?} gave {e:?}"
        );
    }
    assert!(conn
        .plan(
            "order.read",
            &params(&[("order_id", "o1"), ("host", "evil.example")])
        )
        .is_err());

    // Hosts.
    for host in [
        "https://api.acme.example",
        "http://api.acme.example",
        "*.acme.example",
        "api.*.example",
        "api.acme.example:8443",
        "user@api.acme.example",
        "user:pw@api.acme.example",
        "API.ACME.EXAMPLE",
        "127.0.0.1",
        "10.0.0.1",
        "0x7f.1",
        "localhost",
        "app.localhost",
        "metadata.internal",
        "a..b.example",
        "-a.example",
        "acme",
        "api.acme.example/",
        "api.acme.example\\\\evil.example",
        ".acme.example",
        "api.acme.example.",
        "[::1]",
        "api.acme.example\\r\\nHost: x",
        "api acme.example",
        "",
    ] {
        load_refused(
            &format!("host {host:?}"),
            &custom_json(
                "custom.acme",
                host,
                "/v1/orders/{order_id}",
                OK_PARAM,
                OK_AUTH,
                OK_RESPONSE,
                "",
            ),
        );
    }

    // Path templates.
    for path in [
        "v1/orders/{order_id}",
        "/v1/orders/{order_id}/",
        "/v1//orders/{order_id}",
        "/v1/../orders/{order_id}",
        "/v1/./x/{order_id}",
        "/v1/orders/{order_id}?admin=1",
        "/v1/orders/{order_id}#x",
        "/v1/orders/%2e%2e/{order_id}",
        "/v1/orders/x{order_id}",
        "/v1/orders/{order_id}y",
        "/v1/{order_id}/{order_id}",
        "/v1/orders/{*}",
        "/v1/orders/{Order}",
        "/v1/orders/{}",
        "/v1/orders\\\\x/{order_id}",
        "/v1/orders/{order_id}/{undeclared}",
        "/v1/orders",
        "/",
        "",
    ] {
        load_refused(
            &format!("path {path:?}"),
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                OK_PARAM,
                OK_AUTH,
                OK_RESPONSE,
                "",
            ),
        );
    }

    // Parameter definitions.
    let path = "/v1/orders/{order_id}";
    for (label, p) in [
        (
            "text in path",
            r#"{"name":"order_id","place":"path","kind":{"type":"text","max":10}}"#,
        ),
        (
            "ref in path",
            r#"{"name":"order_id","place":"path","kind":{"type":"ref"}}"#,
        ),
        (
            "optional path",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"},"required":false}"#,
        ),
        (
            "path default",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"},"default":"x"}"#,
        ),
        (
            "capital name",
            r#"{"name":"Order_Id","place":"path","kind":{"type":"token"}}"#,
        ),
        (
            "body on GET",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"note","place":"body","kind":{"type":"text","max":5}}"#,
        ),
        (
            "multiline query",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"q","place":"query","kind":{"type":"multiline","max":5}}"#,
        ),
        (
            "duplicate",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"order_id","place":"query","kind":{"type":"token"}}"#,
        ),
        (
            "bad enum",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"s","place":"query","kind":{"type":"enum","values":["a b"]}}"#,
        ),
        (
            "empty enum",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"s","place":"query","kind":{"type":"enum","values":[]}}"#,
        ),
        (
            "limit zero",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"n","place":"query","kind":{"type":"limit","max":0}}"#,
        ),
        (
            "text too long",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"n","place":"query","kind":{"type":"text","max":100000}}"#,
        ),
        (
            "bad default",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"}},{"name":"n","place":"query","kind":{"type":"token"},"default":"x y"}"#,
        ),
        (
            "unknown field",
            r#"{"name":"order_id","place":"path","kind":{"type":"token"},"extra":1}"#,
        ),
        (
            "unknown kind",
            r#"{"name":"order_id","place":"path","kind":{"type":"anything"}}"#,
        ),
    ] {
        load_refused(
            label,
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                p,
                OK_AUTH,
                OK_RESPONSE,
                "",
            ),
        );
    }

    // Auth header and fixed headers.
    for auth in [
        r#"{"header":"Host","prefix":""}"#,
        r#"{"header":"Content-Length","prefix":""}"#,
        r#"{"header":"Cookie","prefix":""}"#,
        r#"{"header":"X-Api-Key\r\nX-Evil","prefix":""}"#,
        r#"{"header":"","prefix":""}"#,
        r#"{"header":"Authorization","prefix":"Bearer \r\n"}"#,
        r#"{"header":"Authorization","prefix":"ü"}"#,
        r#"{"header":"Authorization","prefix":"Bearer ","extra":1}"#,
    ] {
        load_refused(
            &format!("auth {auth}"),
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                OK_PARAM,
                auth,
                OK_RESPONSE,
                "",
            ),
        );
    }
    for headers in [
        r#"{"Host":"evil.example"}"#,
        r#"{"Authorization":"x"}"#,
        r#"{"X-Api-Key":"x"}"#,
        r#"{"X-Auth-Thing":"x"}"#,
        r#"{"X-Ok":"a\r\nb"}"#,
        r#"{"X Bad":"a"}"#,
        r#"{"Content-Type":"text/plain"}"#,
    ] {
        load_refused(
            &format!("headers {headers}"),
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                OK_PARAM,
                OK_AUTH,
                OK_RESPONSE,
                &format!(r#","headers":{headers}"#),
            ),
        );
    }
    let accepted = custom_json(
        "custom.acme",
        "api.acme.example",
        path,
        OK_PARAM,
        OK_AUTH,
        OK_RESPONSE,
        r#","headers":{"X-Version":"2"},"max_response_bytes":65536,"timeout_secs":5"#,
    );
    load_custom(&accepted, idle_transport()).expect("a fixed version header is allowed");

    // Response allow-list.
    for response in [
        r#"{"fields":[]}"#,
        r#"{"fields":["api_key"]}"#,
        r#"{"fields":["token"]}"#,
        r#"{"fields":["data.session_id"]}"#,
        r#"{"fields":["Authorization"]}"#,
        r#"{"fields":["password_hint"]}"#,
        r#"{"fields":["a..b"]}"#,
        r#"{"fields":["a b"]}"#,
        r#"{"fields":["a.b.c.d.e"]}"#,
        r#"{"fields":["id"],"items_path":"data"}"#,
        r#"{"fields":["id"],"top_fields":["has_more"]}"#,
        r#"{"fields":["id"],"list":true,"top_fields":["has_more"]}"#,
        r#"{"fields":["id"],"list":true,"items_path":"data","top_fields":["has_more_key"]}"#,
        r#"{"fields":["id"],"list":true,"max_items":0}"#,
        r#"{"fields":["id"],"list":true,"max_items":101}"#,
        r#"{"fields":["id"],"unknown":true}"#,
        r#"{}"#,
    ] {
        load_refused(
            &format!("response {response}"),
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                OK_PARAM,
                OK_AUTH,
                response,
                "",
            ),
        );
    }

    // Action limits, file shape and ids.
    for extra in [
        r#","max_response_bytes":0"#,
        r#","max_response_bytes":10000000"#,
        r#","timeout_secs":0"#,
        r#","timeout_secs":31"#,
        r#","url":"https://evil.example/x""#,
        r#","method":"TRACE""#,
    ] {
        load_refused(
            &format!("limits {extra}"),
            &custom_json(
                "custom.acme",
                "api.acme.example",
                path,
                OK_PARAM,
                OK_AUTH,
                OK_RESPONSE,
                extra,
            ),
        );
    }
    for id in [
        "acme",
        "github",
        "custom.",
        "custom.x y",
        "Custom.acme",
        "custom.a/b",
        "",
    ] {
        load_refused(
            &format!("id {id:?}"),
            &custom_json(
                id,
                "api.acme.example",
                path,
                OK_PARAM,
                OK_AUTH,
                OK_RESPONSE,
                "",
            ),
        );
    }
    load_refused("not json", "this is not json");
    load_refused("no actions", r#"{"connector":"custom.acme","actions":[]}"#);
    load_refused(
        "unknown top field",
        r#"{"connector":"custom.acme","actions":[],"proxy":"http://x"}"#,
    );
    let one = ok_custom();
    let doubled = one.replacen(
        "}]}",
        &format!(
            "}},{}]}}",
            &one[one.find(r#"{"name""#).expect("action start")..one.len() - 2]
        ),
        1,
    );
    load_refused("duplicate action names", &doubled);
    load_refused(
        "oversize file",
        &format!("{}{}", ok_custom(), " ".repeat(MAX_CUSTOM_BYTES)),
    );

    // The refusal text carries nothing of the file.
    let e = load_custom(
        &custom_json(
            "custom.acme",
            "evil-host-marker.example:99",
            path,
            OK_PARAM,
            OK_AUTH,
            OK_RESPONSE,
            "",
        ),
        idle_transport(),
    )
    .err()
    .expect("refused");
    assert!(!format!("{e} {e:?}").contains("evil-host-marker"));
}

// ---------------------------------------------------------------- redaction

fn redaction() {
    let conn = gh();
    let plan = conn
        .plan("pr.list", &params(&[("owner", "octo"), ("repo", "hello")]))
        .expect("plan");

    let body = json!([
        {
            "number": 7,
            "title": format!("leak {SECRET} here"),
            "state": "open",
            "draft": false,
            "html_url": "https://github.com/octo/hello/pull/7",
            "user": {"login": "someone", "api_key": "k-123", "token": "t-456"},
            "head": {"ref": "feature", "sha": "abc", "repo": {"clone_url": "https://x"}},
            "base": {"ref": "main"},
            "token": "zzz",
            "labels": [{"name": "bug"}],
            "body": "ignored text",
            "_links": {"self": {"href": "https://api.github.com/x"}}
        }
    ])
    .to_string();
    let out = plan
        .shape_response(&secret(), 200, body.as_bytes())
        .expect("shaped");
    let text = out.to_json();
    assert!(!text.contains(SECRET) && text.contains("leak [redacted] here"));
    assert_eq!(
        out.value(),
        &json!({"items": [{
            "number": 7,
            "title": "leak [redacted] here",
            "state": "open",
            "draft": false,
            "html_url": "https://github.com/octo/hello/pull/7",
            "user": {"login": "someone"},
            "head": {"ref": "feature"},
            "base": {"ref": "main"}
        }]})
    );
    for dropped in [
        "api_key",
        "token",
        "labels",
        "clone_url",
        "sha",
        "_links",
        "ignored text",
        "k-123",
    ] {
        assert!(!text.contains(dropped), "{dropped} is not allow-listed");
    }
    assert_eq!(
        (out.http_status(), out.source_bytes(), out.truncated()),
        (200, body.len(), false)
    );

    // Percent-encoded form of the secret is scrubbed too.
    let second = SecretString::new(SECRET_ENCODED_FORM.to_string());
    let body = json!([{
        "number": 1,
        "title": "has tok/en+value=AbC123xyz inside",
        "html_url": "https://x.example/?t=tok%2Fen%2Bvalue%3DAbC123xyz"
    }])
    .to_string();
    let text = plan
        .shape_response(&second, 200, body.as_bytes())
        .expect("shaped")
        .to_json();
    assert!(!text.contains(SECRET_ENCODED_FORM) && !text.contains("tok%2Fen"));
    assert_eq!(scrub("a SECRET b", "SECRET"), "a [redacted] b");
    assert_eq!(scrub("a b", ""), "a b");

    // Lists are cut, strings are cut.
    let many: Vec<_> = (0..60)
        .map(|i| json!({"number": i, "title": "x".repeat(3000)}))
        .collect();
    let out = plan
        .shape_response(&secret(), 200, json!(many).to_string().as_bytes())
        .expect("shaped");
    assert!(out.truncated());
    let items = out.value()["items"].as_array().expect("items");
    assert_eq!(items.len(), 50);
    assert_eq!(
        items[0]["title"].as_str().expect("title").chars().count(),
        2048
    );

    // Wrong shape or not JSON: refused, nothing quoted.
    for (label, bad) in [
        ("not json", "not json at all"),
        ("object for list", r#"{"number":1}"#),
        ("scalars in list", "[1,2]"),
        ("empty", ""),
    ] {
        let e = plan
            .shape_response(&secret(), 200, bad.as_bytes())
            .err()
            .expect(label);
        assert!(
            matches!(e, ConnectorError::ResponseRejected(_)),
            "{label}: {e:?}"
        );
        assert!(!format!("{e}").contains("not json at all"));
    }
    let read = conn
        .plan(
            "pr.read",
            &params(&[("owner", "o"), ("repo", "r"), ("number", "1")]),
        )
        .expect("plan");
    let e = read
        .shape_response(&secret(), 200, b"[]")
        .err()
        .expect("array for object");
    assert!(matches!(e, ConnectorError::ResponseRejected(_)));

    // Status and size.
    assert_eq!(
        plan.shape_response(&secret(), 404, b"{\"message\":\"Not Found\"}")
            .err(),
        Some(ConnectorError::Upstream { status: 404 })
    );
    assert_eq!(
        plan.shape_response(&secret(), 302, b"").err(),
        Some(ConnectorError::RedirectRefused)
    );
    assert_eq!(
        plan.clone()
            .with_response_cap(10)
            .shape_response(&secret(), 200, body.as_bytes())
            .err(),
        Some(ConnectorError::ResponseTooLarge)
    );

    // Stripe: invoice summaries only; payment links and expanded objects are dropped.
    let s = stripe::connector(idle_transport()).expect("stripe");
    let plan = s.plan("invoice.list", &params(&[])).expect("plan");
    let body = json!({
        "object": "list",
        "url": "/v1/invoices",
        "has_more": true,
        "data": [
            {
                "id": "in_1", "number": "A-1", "status": "paid", "total": 500, "currency": "usd",
                "hosted_invoice_url": "https://pay.example/x", "invoice_pdf": "https://pay.example/x.pdf",
                "customer": {"id": "cus_1", "email": "e@example.org"},
                "lines": {"data": []}
            },
            {"id": "in_2", "customer": "cus_2"}
        ]
    })
    .to_string();
    let out = plan
        .shape_response(&secret(), 200, body.as_bytes())
        .expect("shaped");
    assert_eq!(
        out.value(),
        &json!({
            "items": [
                {"id": "in_1", "number": "A-1", "status": "paid", "total": 500, "currency": "usd"},
                {"id": "in_2", "customer": "cus_2"}
            ],
            "has_more": true
        })
    );
    assert!(
        plan.shape_response(&secret(), 200, br#"{"object":"list"}"#)
            .is_err(),
        "a list without its array fails closed"
    );
}

// ---------------------------------------------------------------- gateway

fn principal(status: PrincipalStatus) -> Principal {
    Principal {
        id: "agent-1".to_string(),
        kind: PrincipalType::LocalAgent,
        device_key: vec![1; 32],
        harness: None,
        tenant: None,
        status,
    }
}

fn grant(id: &str, audience: &str, methods: &[&str], paths: &[&str]) -> Grant {
    Grant {
        id: id.to_string(),
        principal_id: "agent-1".to_string(),
        resource_id: "res-1".to_string(),
        operation: rightkit_vault_connectors::policy::Operation::ConnectorCall,
        audience: audience.to_string(),
        allowed_methods: methods.iter().map(|m| m.to_string()).collect(),
        path_templates: paths.iter().map(|p| p.to_string()).collect(),
        expires_at: 2000,
        use_budget: 5,
        approval_mode: ApprovalMode::Standing,
        policy_version: 1,
        max_response_bytes: 4096,
        network_profile: "public".to_string(),
    }
}

fn list_grant() -> Grant {
    grant(
        "g1",
        "api.github.com",
        &["GET"],
        &["/repos/{owner}/{repo}/pulls"],
    )
}

fn call(connector: &str, action: &str, pairs: &[(&str, &str)]) -> CallRequest {
    CallRequest {
        request_id: "req-1".to_string(),
        task_id: "task-1".to_string(),
        principal_id: "agent-1".to_string(),
        resource_alias: "github-main".to_string(),
        connector: connector.to_string(),
        action: action.to_string(),
        params: params(pairs),
        reason: "check open pull requests".to_string(),
        nonce: [7; 16],
        deadline: 2500,
    }
}

const LIST_BODY: &str =
    r#"[{"number":7,"title":"t","state":"open","user":{"login":"u"},"token":"zzz"}]"#;
const OWNER_REPO: [(&str, &str); 2] = [("owner", "octo"), ("repo", "hello")];

fn rig(status: u16, body: &str) -> (Gateway, Arc<Canned>) {
    let transport = Canned::new(status, body);
    let shared: Arc<dyn Transport> = transport.clone();
    (
        Gateway::standard(shared).expect("standard gateway"),
        transport,
    )
}

fn run(
    gateway: &Gateway,
    request: &CallRequest,
    now: u64,
    who: &Principal,
    grants: &[Grant],
    provider: &Provider,
) -> rightkit_vault_connectors::CallOutcome {
    let ctx = PolicyContext {
        now,
        resource_id: "res-1",
        principal: who,
        grants,
        confirmed: None,
    };
    gateway.call(request, &ctx, provider)
}

fn gateway_flow() {
    let me = principal(PrincipalStatus::Active);
    let grants = [list_grant()];

    // Allowed: one send, one secret read, a redacted result and a clean receipt.
    let (gateway, transport) = rig(200, LIST_BODY);
    let provider = Provider::good();
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        1000,
        &me,
        &grants,
        &provider,
    );
    let result = out.result.expect("allowed call succeeds");
    assert_eq!(result.value()["items"][0]["number"], 7);
    assert!(
        !result.to_json().contains("zzz"),
        "unlisted fields do not pass"
    );
    assert_eq!((transport.calls(), provider.calls()), (1, 1));
    let seen = transport.last();
    assert_eq!(
        seen.url,
        "https://api.github.com/repos/octo/hello/pulls?state=open&per_page=30"
    );
    assert_eq!(seen.method, "GET");
    assert_eq!(
        header(&seen.real_headers, "Authorization"),
        Some(format!("Bearer {SECRET}").as_str())
    );
    assert_eq!(
        seen.real_headers
            .iter()
            .filter(|(_, v)| v.contains(SECRET))
            .count(),
        1
    );
    assert_eq!(
        header(&seen.redacted_headers, "Authorization"),
        Some("[redacted]")
    );
    assert!(seen.body.is_none());
    let r = &out.receipt;
    assert_eq!(
        r.decision,
        Some(Decision::Allow {
            grant_id: "g1".to_string()
        })
    );
    assert_eq!(
        (r.status, r.status.exit_code(), r.http_status, r.at),
        (ReceiptStatus::Ok, 0, Some(200), 1000)
    );
    assert_eq!(
        (
            r.request_id.as_str(),
            r.task_id.as_str(),
            r.principal_id.as_str()
        ),
        ("req-1", "task-1", "agent-1")
    );
    assert_eq!(
        (
            r.connector.as_str(),
            r.action.as_str(),
            r.target.as_str(),
            r.method.as_str(),
            r.path.as_str()
        ),
        (
            "github",
            "pr.list",
            "api.github.com",
            "GET",
            "/repos/octo/hello/pulls"
        )
    );
    let line = r.to_json();
    assert!(
        !line.contains(SECRET)
            && !line.contains("check open pull requests")
            && !line.contains("zzz")
    );

    // Without an allow nothing is sent and the secret is never asked for.
    let mut spent = list_grant();
    spent.use_budget = 0;
    let mut fresh = list_grant();
    fresh.approval_mode = ApprovalMode::FreshEveryUse;
    let mut expired = list_grant();
    expired.expires_at = 900;
    let other_host = grant(
        "g2",
        "api.github.com.evil.example",
        &["GET"],
        &["/repos/{owner}/{repo}/pulls"],
    );
    let wrong_method = grant(
        "g3",
        "api.github.com",
        &["POST"],
        &["/repos/{owner}/{repo}/pulls"],
    );
    let wrong_path = grant(
        "g4",
        "api.github.com",
        &["GET"],
        &["/repos/{owner}/{repo}/issues"],
    );
    let cases: Vec<(&str, CallRequest, Vec<Grant>)> = vec![
        ("no grant", call("github", "pr.list", &OWNER_REPO), vec![]),
        ("spent", call("github", "pr.list", &OWNER_REPO), vec![spent]),
        (
            "fresh every use",
            call("github", "pr.list", &OWNER_REPO),
            vec![fresh],
        ),
        (
            "expired grant",
            call("github", "pr.list", &OWNER_REPO),
            vec![expired],
        ),
        (
            "other host",
            call("github", "pr.list", &OWNER_REPO),
            vec![other_host],
        ),
        (
            "other method",
            call("github", "pr.list", &OWNER_REPO),
            vec![wrong_method],
        ),
        (
            "other path",
            call("github", "pr.list", &OWNER_REPO),
            vec![wrong_path],
        ),
        (
            "action outside the grant",
            call(
                "github",
                "pr.read",
                &[("owner", "octo"), ("repo", "hello"), ("number", "7")],
            ),
            vec![list_grant()],
        ),
        (
            "write action outside the grant",
            call(
                "github",
                "pr.create",
                &[
                    ("owner", "octo"),
                    ("repo", "hello"),
                    ("title", "t"),
                    ("head", "a"),
                    ("base", "b"),
                ],
            ),
            vec![list_grant()],
        ),
    ];
    for (label, request, grants) in cases {
        let (gateway, transport) = rig(200, LIST_BODY);
        let provider = Provider::good();
        let out = run(&gateway, &request, 1000, &me, &grants, &provider);
        assert_eq!(
            out.result.as_ref().err(),
            Some(&ConnectorError::NotAuthorized),
            "{label}"
        );
        assert_eq!(
            out.receipt.decision,
            Some(Decision::ApprovalRequired),
            "{label}"
        );
        assert_eq!(
            out.receipt.status,
            ReceiptStatus::ApprovalRequired,
            "{label}"
        );
        assert_eq!(out.receipt.status.exit_code(), 10, "{label}");
        assert_eq!(
            (transport.calls(), provider.calls()),
            (0, 0),
            "{label}: nothing sent, no secret read"
        );
    }

    // Denials and expiry.
    let revoked = principal(PrincipalStatus::Revoked);
    let (gateway, transport) = rig(200, LIST_BODY);
    let provider = Provider::good();
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        1000,
        &revoked,
        &grants,
        &provider,
    );
    assert_eq!(
        out.receipt.decision,
        Some(Decision::Deny {
            reason: DenyReason::PrincipalRevoked
        })
    );
    assert_eq!(
        (out.receipt.status, out.receipt.status.exit_code()),
        (ReceiptStatus::Denied, 11)
    );
    let mut stranger = call("github", "pr.list", &OWNER_REPO);
    stranger.principal_id = "agent-2".to_string();
    let out = run(&gateway, &stranger, 1000, &me, &grants, &provider);
    assert_eq!(
        out.receipt.decision,
        Some(Decision::Deny {
            reason: DenyReason::PrincipalMismatch
        })
    );
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        2600,
        &me,
        &grants,
        &provider,
    );
    assert_eq!(
        out.receipt.decision,
        Some(Decision::Deny {
            reason: DenyReason::DeadlinePassed
        })
    );
    assert_eq!(
        (out.receipt.status, out.receipt.status.exit_code()),
        (ReceiptStatus::Expired, 13)
    );
    assert_eq!((transport.calls(), provider.calls()), (0, 0));

    // Refused before the policy: invalid parameters, unknown action, unknown connector.
    for (label, request) in [
        (
            "traversal",
            call("github", "pr.list", &[("owner", ".."), ("repo", "hello")]),
        ),
        (
            "crlf",
            call(
                "github",
                "pr.list",
                &[("owner", "a\r\nHost: x"), ("repo", "hello")],
            ),
        ),
        (
            "host override",
            call(
                "github",
                "pr.list",
                &[("owner", "o"), ("repo", "r"), ("host", "evil.example")],
            ),
        ),
        ("unknown action", call("github", "repo.delete", &OWNER_REPO)),
        ("unknown connector", call("curl", "get", &[])),
        (
            "connector with a url",
            call("https://evil.example", "x", &[]),
        ),
    ] {
        let out = run(&gateway, &request, 1000, &me, &grants, &provider);
        assert!(out.result.is_err(), "{label}");
        assert_eq!(out.receipt.decision, None, "{label}");
        assert_eq!(
            (out.receipt.status, out.receipt.status.exit_code()),
            (ReceiptStatus::InvalidRequest, 14),
            "{label}"
        );
        assert!(
            !out.receipt.connector.contains([':', '/']),
            "{label}: names in a receipt are sanitised"
        );
        assert_eq!((transport.calls(), provider.calls()), (0, 0), "{label}");
    }

    // Secret provider failures stop before the network.
    let (gateway, transport) = rig(200, LIST_BODY);
    let failing = Provider {
        calls: AtomicUsize::new(0),
        value: Err(ConnectorError::SecretUnavailable),
    };
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        1000,
        &me,
        &grants,
        &failing,
    );
    assert_eq!(
        (out.receipt.status, out.receipt.status.exit_code()),
        (ReceiptStatus::Unavailable, 12)
    );
    let short = Provider {
        calls: AtomicUsize::new(0),
        value: Ok("short".to_string()),
    };
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        1000,
        &me,
        &grants,
        &short,
    );
    assert_eq!(out.receipt.status, ReceiptStatus::Unavailable);
    assert_eq!(transport.calls(), 0);

    // What the service answers decides the receipt, not the agent's view of success.
    for (status, body, expect, http) in [
        (302u16, "", ReceiptStatus::TransportFailure, None),
        (500, "boom", ReceiptStatus::UpstreamError, Some(500u16)),
        (404, "{}", ReceiptStatus::UpstreamError, Some(404)),
        (
            200,
            "<html>not json</html>",
            ReceiptStatus::ResponseRejected,
            None,
        ),
    ] {
        let (gateway, _) = rig(status, body);
        let out = run(
            &gateway,
            &call("github", "pr.list", &OWNER_REPO),
            1000,
            &me,
            &grants,
            &Provider::good(),
        );
        let e = out.result.as_ref().err().expect("an error");
        assert_text_is_clean(e);
        assert_eq!(
            (out.receipt.status, out.receipt.http_status),
            (expect, http),
            "{status}"
        );
        assert_eq!(out.receipt.status.exit_code(), 15);
    }

    // The grant's response bound is applied.
    let mut tight = list_grant();
    tight.max_response_bytes = 10;
    let (gateway, _) = rig(200, LIST_BODY);
    let out = run(
        &gateway,
        &call("github", "pr.list", &OWNER_REPO),
        1000,
        &me,
        &[tight],
        &Provider::good(),
    );
    assert_eq!(out.result.err(), Some(ConnectorError::ResponseTooLarge));
    assert_eq!(out.receipt.status, ReceiptStatus::TransportFailure);

    // pr.create through a POST grant: one send, body from typed fields, secret in the header only.
    let post = grant(
        "g5",
        "api.github.com",
        &["POST"],
        &["/repos/{owner}/{repo}/pulls"],
    );
    let (gateway, transport) = rig(
        201,
        r#"{"number":9,"title":"t","html_url":"https://github.com/octo/hello/pull/9","state":"open"}"#,
    );
    let out = run(
        &gateway,
        &call(
            "github",
            "pr.create",
            &[
                ("owner", "octo"),
                ("repo", "hello"),
                ("title", "t"),
                ("head", "feature"),
                ("base", "main"),
            ],
        ),
        1000,
        &me,
        &[post],
        &Provider::good(),
    );
    assert_eq!(out.result.expect("created").value()["number"], 9);
    let seen = transport.last();
    assert_eq!(seen.method, "POST");
    assert!(!String::from_utf8_lossy(seen.body.as_deref().unwrap_or_default()).contains(SECRET));

    // Registration rules, and a custom connector through the same gateway.
    let transport = Canned::new(
        200,
        r#"{"id":"ord_123","status":"paid","total":1200,"api_key":"x"}"#,
    );
    let shared: Arc<dyn Transport> = transport.clone();
    let mut gateway = Gateway::standard(shared.clone()).expect("gateway");
    assert!(gateway
        .register(Box::new(github::connector(shared.clone()).expect("github")))
        .is_err());
    gateway
        .register(Box::new(
            load_custom(&ok_custom(), shared.clone()).expect("custom"),
        ))
        .expect("custom connector registers");
    assert!(gateway
        .register(Box::new(load_custom(&ok_custom(), shared).expect("custom")))
        .is_err());
    let acme = grant(
        "g6",
        "api.acme.example",
        &["GET"],
        &["/v1/orders/{order_id}"],
    );
    let provider = Provider::good();
    let out = run(
        &gateway,
        &call("custom.acme", "order.read", &[("order_id", "ord_123")]),
        1000,
        &me,
        &[acme.clone()],
        &provider,
    );
    assert_eq!(
        out.result.expect("custom call").value(),
        &json!({"id": "ord_123", "status": "paid", "total": 1200})
    );
    let seen = transport.last();
    assert_eq!(seen.url, "https://api.acme.example/v1/orders/ord_123");
    assert_eq!(header(&seen.real_headers, "X-Api-Key"), Some(SECRET));
    assert!(header(&seen.real_headers, "Authorization").is_none());
    assert_eq!(out.receipt.target, "api.acme.example");
    // The github grant does not carry over to the custom host.
    let out = run(
        &gateway,
        &call("custom.acme", "order.read", &[("order_id", "ord_123")]),
        1000,
        &me,
        &grants,
        &provider,
    );
    assert_eq!(out.receipt.status, ReceiptStatus::ApprovalRequired);
    assert_eq!(transport.calls(), 1);
}

fn main() {
    built_requests();
    forgery_refusals();
    custom_actions();
    redaction();
    gateway_flow();
    println!("rightkit-vault-connectors registry consumer: ok");
}
