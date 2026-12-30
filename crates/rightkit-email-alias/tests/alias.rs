//! Offline tests. A transport double records every call and returns scripted replies, so no test
//! reaches the network and every request is checked exactly as it would be sent.

use std::collections::VecDeque;
use std::error::Error;
use std::sync::Mutex;

use rightkit_email_alias::{
    alias_id, create, create_for_login, remove, Alias, AliasError, AliasId, CreateRequest,
    OwnerApproval, Provider, RawReply, Request, Token, Transport, ID_FIELD, PROVIDER_FIELD,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

type TestResult = Result<(), Box<dyn Error>>;

const TOKEN: &str = "tok-synthetic-0123456789";
const UUID: &str = "3f2b8c1e-9a4d-4e7b-8c1a-2d5e6f7a8b9c";
const SL_CREATED: &str = r#"{"id":42,"email":"shop.a1@simplelogin.co","enabled":true}"#;
const ADDY_CREATED: &str = concat!(
    r#"{"data":{"id":"3f2b8c1e-9a4d-4e7b-8c1a-2d5e6f7a8b9c","#,
    r#""email":"k3x9@anonaddy.me","active":true}}"#
);
const SESSION: &str = concat!(
    r#"{"primaryAccounts":{"https://www.fastmail.com/dev/maskedemail":"u1f2e3"},"#,
    r#""apiUrl":"https://evil.example.net/jmap/api/"}"#
);
const FM_CREATED: &str = concat!(
    r#"{"methodResponses":[["MaskedEmail/set",{"accountId":"u1f2e3","#,
    r#""created":{"alias":{"id":"Fk3_x-9","email":"k3x9@fastmail.com","#,
    r#""state":"enabled"}}},"c1"]],"sessionState":"s1"}"#
);
const FM_UPDATED: &str = concat!(
    r#"{"methodResponses":[["MaskedEmail/set",{"accountId":"u1f2e3","#,
    r#""updated":{"Fk3_x-9":null}},"c1"]],"sessionState":"s1"}"#
);

/// One recorded call. The credential is kept only in this test double.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    url: String,
    headers: Vec<String>,
    credential_header: String,
    credential: String,
    body: Option<Value>,
    debug: String,
}

/// Records each request and answers from a script. An empty script answers a transport error.
struct Double {
    replies: Mutex<VecDeque<Result<RawReply, AliasError>>>,
    seen: Mutex<Vec<Seen>>,
}

impl Double {
    fn with(replies: Vec<Result<RawReply, AliasError>>) -> Self {
        Double {
            replies: Mutex::new(replies.into()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Transport for Double {
    fn send(&self, request: &Request) -> Result<RawReply, AliasError> {
        let body = match request.body() {
            Some(bytes) => {
                Some(serde_json::from_slice::<Value>(bytes).map_err(|_| AliasError::Transport)?)
            }
            None => None,
        };
        let seen = Seen {
            method: request.method().as_str().to_string(),
            url: request.url(),
            headers: request
                .headers()
                .iter()
                .map(|(name, value)| format!("{name}: {value}"))
                .collect(),
            credential_header: request.credential_header().to_string(),
            credential: request.credential_value().as_str().to_string(),
            body,
            debug: format!("{request:?}"),
        };
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(seen);
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(Err(AliasError::Transport))
    }
}

fn reply(status: u16, body: &str) -> Result<RawReply, AliasError> {
    Ok(RawReply {
        status,
        body: body.as_bytes().to_vec(),
    })
}

fn empty(status: u16) -> Result<RawReply, AliasError> {
    Ok(RawReply {
        status,
        body: Vec::new(),
    })
}

fn token() -> Result<Token, AliasError> {
    Token::new(Zeroizing::new(TOKEN.to_string()))
}

fn ask(domain: &str, note: &str) -> CreateRequest {
    CreateRequest {
        for_domain: domain.to_string(),
        note: note.to_string(),
    }
}

fn sl_with(replies: Vec<Result<RawReply, AliasError>>) -> Result<Alias, AliasError> {
    let double = Double::with(replies);
    create(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &ask("example.com", "note"),
        OwnerApproval::granted_by_owner(),
    )
}

fn addy_with(replies: Vec<Result<RawReply, AliasError>>) -> Result<Alias, AliasError> {
    let double = Double::with(replies);
    create(
        &double,
        Provider::AddyIo,
        &token()?,
        &ask("example.com", "note"),
        OwnerApproval::granted_by_owner(),
    )
}

fn fm_with(replies: Vec<Result<RawReply, AliasError>>) -> Result<Alias, AliasError> {
    let double = Double::with(replies);
    create(
        &double,
        Provider::Fastmail,
        &token()?,
        &ask("example.com", "note"),
        OwnerApproval::granted_by_owner(),
    )
}

fn fm_remove_with(body: &str) -> Result<(), AliasError> {
    let double = Double::with(vec![reply(200, SESSION), reply(200, body)]);
    let id = AliasId::parse(Provider::Fastmail, "Fk3_x-9")?;
    remove(
        &double,
        Provider::Fastmail,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    )
}

#[test]
fn simplelogin_create_sends_the_documented_call() -> TestResult {
    let double = Double::with(vec![reply(201, SL_CREATED)]);
    let alias = create(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &ask("Shop.Example.com", "shop login"),
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.method, "POST");
    assert_eq!(
        call.url,
        "https://app.simplelogin.io/api/alias/random/new?hostname=shop.example.com"
    );
    assert_eq!(call.credential_header, "Authentication");
    assert_eq!(call.credential, TOKEN);
    assert_eq!(call.body, Some(json!({"note": "shop login"})));
    assert!(call.headers.iter().any(|h| h == "Accept: application/json"));
    assert_eq!(
        alias,
        Alias {
            provider: Provider::SimpleLogin,
            id: AliasId::parse(Provider::SimpleLogin, "42")?,
            address: "shop.a1@simplelogin.co".to_string(),
            enabled: true,
        }
    );
    Ok(())
}

#[test]
fn simplelogin_remove_sends_the_documented_delete() -> TestResult {
    let double = Double::with(vec![empty(200)]);
    let id = AliasId::parse(Provider::SimpleLogin, "42")?;
    remove(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "DELETE");
    assert_eq!(calls[0].url, "https://app.simplelogin.io/api/aliases/42");
    assert_eq!(calls[0].credential, TOKEN);
    assert_eq!(calls[0].body, None);
    Ok(())
}

#[test]
fn addy_create_sends_the_documented_call() -> TestResult {
    let double = Double::with(vec![reply(201, ADDY_CREATED)]);
    let alias = create(
        &double,
        Provider::AddyIo,
        &token()?,
        &ask("shop.example.com", "shop login"),
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.method, "POST");
    assert_eq!(call.url, "https://app.addy.io/api/v1/aliases");
    assert_eq!(call.credential_header, "Authorization");
    assert_eq!(call.credential, format!("Bearer {TOKEN}"));
    assert!(call
        .headers
        .iter()
        .any(|h| h == "X-Requested-With: XMLHttpRequest"));
    assert_eq!(
        call.body,
        Some(json!({
            "domain": "anonaddy.me",
            "description": "shop login",
            "format": "random_characters"
        }))
    );
    assert_eq!(alias.id.as_str(), UUID);
    assert_eq!(alias.address, "k3x9@anonaddy.me");
    assert!(alias.enabled);
    Ok(())
}

#[test]
fn addy_remove_sends_the_documented_delete() -> TestResult {
    let double = Double::with(vec![empty(204)]);
    let id = AliasId::parse(Provider::AddyIo, UUID)?;
    remove(
        &double,
        Provider::AddyIo,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "DELETE");
    assert_eq!(
        calls[0].url,
        format!("https://app.addy.io/api/v1/aliases/{UUID}")
    );
    Ok(())
}

#[test]
fn fastmail_create_reads_the_session_then_calls_the_fixed_api() -> TestResult {
    let double = Double::with(vec![reply(200, SESSION), reply(200, FM_CREATED)]);
    let alias = create(
        &double,
        Provider::Fastmail,
        &token()?,
        &ask("shop.example.com", "shop login"),
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].method, "GET");
    assert_eq!(calls[0].url, "https://api.fastmail.com/jmap/session");
    assert_eq!(calls[0].credential, format!("Bearer {TOKEN}"));
    assert_eq!(calls[0].body, None);
    assert_eq!(calls[1].method, "POST");
    assert_eq!(calls[1].url, "https://api.fastmail.com/jmap/api/");
    assert_eq!(calls[1].credential, format!("Bearer {TOKEN}"));
    assert_eq!(
        calls[1].body,
        Some(json!({
            "using": ["urn:ietf:params:jmap:core", "https://www.fastmail.com/dev/maskedemail"],
            "methodCalls": [[
                "MaskedEmail/set",
                {
                    "accountId": "u1f2e3",
                    "create": {
                        "alias": {
                            "state": "enabled",
                            "forDomain": "shop.example.com",
                            "description": "shop login"
                        }
                    }
                },
                "c1"
            ]]
        }))
    );
    assert!(calls.iter().all(|c| !c.url.contains("evil")));
    assert_eq!(alias.id.as_str(), "Fk3_x-9");
    assert_eq!(alias.address, "k3x9@fastmail.com");
    assert!(alias.enabled);
    Ok(())
}

#[test]
fn fastmail_remove_sets_the_alias_deleted() -> TestResult {
    let double = Double::with(vec![reply(200, SESSION), reply(200, FM_UPDATED)]);
    let id = AliasId::parse(Provider::Fastmail, "Fk3_x-9")?;
    remove(
        &double,
        Provider::Fastmail,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].url, "https://api.fastmail.com/jmap/api/");
    assert_eq!(
        calls[1].body,
        Some(json!({
            "using": ["urn:ietf:params:jmap:core", "https://www.fastmail.com/dev/maskedemail"],
            "methodCalls": [[
                "MaskedEmail/set",
                {
                    "accountId": "u1f2e3",
                    "update": {"Fk3_x-9": {"state": "deleted"}}
                },
                "c1"
            ]]
        }))
    );
    Ok(())
}

#[test]
fn refused_domains_and_notes_make_no_call() -> TestResult {
    let domains = [
        "localhost",
        "a..example.com",
        "example.com.",
        "-bad.example.com",
        "bad-.example.com",
        "192.168.0.1",
        "exa mple.com",
        "example.com/x",
        "ex\u{e4}mple.com",
        "",
        "example.c_m",
        "x.y.example.com:443",
    ];
    for provider in [Provider::SimpleLogin, Provider::AddyIo, Provider::Fastmail] {
        for domain in domains {
            let double = Double::with(vec![]);
            let result = create(
                &double,
                provider,
                &token()?,
                &ask(domain, "note"),
                OwnerApproval::granted_by_owner(),
            );
            assert_eq!(result, Err(AliasError::InvalidDomain), "domain {domain:?}");
            assert!(double.calls().is_empty(), "domain {domain:?} sent a call");
        }
    }
    let notes = [
        "line one\nline two".to_string(),
        "tab\there".to_string(),
        "x".repeat(201),
        "quote \u{201c}smart\u{201d}".to_string(),
    ];
    for note in notes {
        let double = Double::with(vec![]);
        let result = create(
            &double,
            Provider::SimpleLogin,
            &token()?,
            &ask("example.com", &note),
            OwnerApproval::granted_by_owner(),
        );
        assert_eq!(result, Err(AliasError::InvalidNote), "note {note:?}");
        assert!(double.calls().is_empty());
    }
    Ok(())
}

#[test]
fn domains_are_accepted_in_lowercase_form_only_after_normalising() -> TestResult {
    let double = Double::with(vec![reply(201, SL_CREATED)]);
    create(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &ask("A-B.Example.COM", ""),
        OwnerApproval::granted_by_owner(),
    )?;
    let calls = double.calls();
    assert_eq!(
        calls[0].url,
        "https://app.simplelogin.io/api/alias/random/new?hostname=a-b.example.com"
    );
    Ok(())
}

#[test]
fn refused_alias_ids_are_not_parsed() {
    let refused = [
        (Provider::SimpleLogin, "abc"),
        (Provider::SimpleLogin, "0"),
        (Provider::SimpleLogin, ""),
        (Provider::SimpleLogin, "0123"),
        (Provider::SimpleLogin, "1234567890123456789"),
        (Provider::SimpleLogin, "4 2"),
        (Provider::AddyIo, "not-a-uuid"),
        (Provider::AddyIo, "3f2b8c1e9a4d4e7b8c1a2d5e6f7a8b9c"),
        (Provider::Fastmail, ""),
        (Provider::Fastmail, "a/b"),
        (Provider::Fastmail, "a.b"),
    ];
    for (provider, raw) in refused {
        assert!(
            AliasId::parse(provider, raw).is_err(),
            "{provider:?} accepted {raw:?}"
        );
    }
}

#[test]
fn an_id_of_another_provider_makes_no_call() -> TestResult {
    let id = AliasId::parse(Provider::Fastmail, "Fk3_x-9")?;
    let double = Double::with(vec![]);
    let result = remove(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    );
    assert_eq!(result, Err(AliasError::InvalidAliasId));
    assert!(double.calls().is_empty());
    Ok(())
}

#[test]
fn refused_tokens_are_not_accepted() -> TestResult {
    for raw in [
        "short",
        "has space inside",
        "tab\tinside-token",
        "new\nline-token",
        "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
    ] {
        let value = Zeroizing::new(raw.to_string());
        assert_eq!(
            Token::new(value).err(),
            Some(AliasError::TokenUnusable),
            "{raw:?}"
        );
    }
    assert_eq!(
        Token::new(Zeroizing::new("x".repeat(4097))).err(),
        Some(AliasError::TokenUnusable)
    );
    assert!(Token::new(Zeroizing::new("x".repeat(4096))).is_ok());
    assert!(Token::new(Zeroizing::new("12345678".to_string())).is_ok());
    Ok(())
}

#[test]
fn simplelogin_statuses_map_to_fixed_errors() -> TestResult {
    let cases = [
        (401, AliasError::TokenRejected),
        (403, AliasError::TokenRejected),
        (429, AliasError::RateLimited),
        (500, AliasError::Upstream { status: 500 }),
        (302, AliasError::RedirectRefused),
        (200, AliasError::Upstream { status: 200 }),
    ];
    for (status, want) in cases {
        let result = sl_with(vec![empty(status)]);
        assert_eq!(result, Err(want), "status {status}");
    }
    Ok(())
}

#[test]
fn addy_and_fastmail_statuses_map_to_fixed_errors() -> TestResult {
    assert_eq!(addy_with(vec![empty(401)]), Err(AliasError::TokenRejected));
    assert_eq!(addy_with(vec![empty(429)]), Err(AliasError::RateLimited));
    assert_eq!(
        addy_with(vec![reply(200, ADDY_CREATED)]),
        Err(AliasError::Upstream { status: 200 })
    );
    let double = Double::with(vec![empty(401)]);
    let result = create(
        &double,
        Provider::Fastmail,
        &token()?,
        &ask("example.com", "note"),
        OwnerApproval::granted_by_owner(),
    );
    assert_eq!(result, Err(AliasError::TokenRejected));
    assert_eq!(
        double.calls().len(),
        1,
        "a failed session sends no second call"
    );
    assert_eq!(
        fm_with(vec![reply(200, SESSION), empty(429)]),
        Err(AliasError::RateLimited)
    );
    let id = AliasId::parse(Provider::AddyIo, UUID)?;
    let double = Double::with(vec![empty(200)]);
    let result = remove(
        &double,
        Provider::AddyIo,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    );
    assert_eq!(result, Err(AliasError::Upstream { status: 200 }));
    Ok(())
}

#[test]
fn transport_failures_pass_through_as_their_own_error() -> TestResult {
    assert_eq!(
        sl_with(vec![Err(AliasError::Timeout)]),
        Err(AliasError::Timeout)
    );
    assert_eq!(
        fm_with(vec![Err(AliasError::AddressDenied)]),
        Err(AliasError::AddressDenied)
    );
    Ok(())
}

#[test]
fn hostile_simplelogin_replies_are_refused() -> TestResult {
    let bodies = [
        r#"{"id":"42","email":"a@simplelogin.co","enabled":true}"#,
        r#"{"id":0,"email":"a@simplelogin.co","enabled":true}"#,
        r#"{"id":42,"email":"a\r\nBcc:x@simplelogin.co","enabled":true}"#,
        r#"{"id":42,"email":"a@localhost","enabled":true}"#,
        r#"{"id":42,"email":"a@simplelogin.co","enabled":"yes"}"#,
        r#"{"id":42,"email":"a@simplelogin.co"}"#,
        "<html>not json</html>",
        "[]",
    ];
    for body in bodies {
        let result = sl_with(vec![reply(201, body)]);
        assert!(
            matches!(result, Err(AliasError::CreatedUnconfirmed)),
            "{body:?} gave {result:?}"
        );
    }
    Ok(())
}

#[test]
fn hostile_addy_replies_are_refused() -> TestResult {
    let bodies = [
        r#"{"id":"3f2b8c1e-9a4d-4e7b-8c1a-2d5e6f7a8b9c"}"#,
        r#"{"data":{"id":"../../x","email":"a@anonaddy.me","active":true}}"#,
        r#"{"data":{"id":"3f2b8c1e-9a4d-4e7b-8c1a-2d5e6f7a8b9c","email":"a@anonaddy.me"}}"#,
        concat!(
            r#"{"data":{"id":"3f2b8c1e-9a4d-4e7b-8c1a-2d5e6f7a8b9c","#,
            r#""email":"a@anonaddy.me\r\nX: y","active":true}}"#
        ),
    ];
    for body in bodies {
        let result = addy_with(vec![reply(201, body)]);
        assert!(
            matches!(result, Err(AliasError::CreatedUnconfirmed)),
            "{body:?} gave {result:?}"
        );
    }
    Ok(())
}

#[test]
fn hostile_fastmail_sessions_are_refused_before_any_call() -> TestResult {
    let sessions = [
        r#"{"apiUrl":"https://evil.example.net/jmap/api/"}"#,
        r#"{"primaryAccounts":{"https://www.fastmail.com/dev/maskedemail":"u1/../../x"}}"#,
        r#"{"primaryAccounts":{"https://www.fastmail.com/dev/maskedemail":""}}"#,
    ];
    for body in sessions {
        let double = Double::with(vec![reply(200, body), reply(200, FM_CREATED)]);
        let result = create(
            &double,
            Provider::Fastmail,
            &token()?,
            &ask("example.com", "note"),
            OwnerApproval::granted_by_owner(),
        );
        assert!(
            matches!(result, Err(AliasError::ResponseRejected(_))),
            "{body:?} gave {result:?}"
        );
        assert_eq!(double.calls().len(), 1, "{body:?} reached the API");
    }
    Ok(())
}

#[test]
fn hostile_fastmail_create_replies_are_refused() -> TestResult {
    // Each body with the refusal it must get. A created entry that cannot be read is an
    // unconfirmed create, because the provider may have made the alias; any other refusal of the
    // reply envelope is a plain rejection, since nothing was read as created.
    let cases: [(&str, AliasError); 6] = [
        (
            concat!(
                r#"{"methodResponses":[["MaskedEmail/set",{"notCreated":"#,
                r#"{"alias":{"type":"forbidden"}}},"c1"]]}"#
            ),
            AliasError::ResponseRejected("the provider did not create the alias"),
        ),
        (
            r#"{"methodResponses":[["error",{"type":"unknownMethod"},"c1"]]}"#,
            AliasError::ResponseRejected("the provider refused the call"),
        ),
        (
            concat!(
                r#"{"methodResponses":[["MaskedEmail/set",{"created":{"alias":{"id":"Fk3","#,
                r#""email":"a@fastmail.com","state":"enabled"}}},"c1"],"#,
                r#"["MaskedEmail/set",{},"c1"]]}"#
            ),
            AliasError::ResponseRejected("the reply carried an unexpected number of responses"),
        ),
        (
            concat!(
                r#"{"methodResponses":[["MaskedEmail/set",{"created":{"alias":{"id":"Fk3","#,
                r#""email":"a@fastmail.com","state":"enabled"}}},"c2"]]}"#
            ),
            AliasError::ResponseRejected("the reply answered a different call"),
        ),
        (
            concat!(
                r#"{"methodResponses":[["MaskedEmail/set",{"created":{"alias":{"id":"Fk3","#,
                r#""email":"a@fastmail.com"}}},"c1"]]}"#
            ),
            AliasError::CreatedUnconfirmed,
        ),
        (
            concat!(
                r#"{"methodResponses":[["MaskedEmail/set",{"created":{"alias":{"id":"F/../x","#,
                r#""email":"a@fastmail.com","state":"enabled"}}},"c1"]]}"#
            ),
            AliasError::CreatedUnconfirmed,
        ),
    ];
    for (body, want) in cases {
        let result = fm_with(vec![reply(200, SESSION), reply(200, body)]);
        assert_eq!(result, Err(want), "{body:?}");
    }
    Ok(())
}

#[test]
fn hostile_fastmail_remove_replies_are_refused() -> TestResult {
    let bodies = [
        r#"{"methodResponses":[["MaskedEmail/set",{"accountId":"u1f2e3","updated":{}},"c1"]]}"#,
        concat!(
            r#"{"methodResponses":[["MaskedEmail/set",{"accountId":"u1f2e3","#,
            r#""notUpdated":{"Fk3_x-9":{"type":"notFound"}}},"c1"]]}"#
        ),
        r#"{"methodResponses":[["error",{"type":"serverFail"},"c1"]]}"#,
    ];
    for body in bodies {
        let result = fm_remove_with(body);
        assert!(
            matches!(result, Err(AliasError::ResponseRejected(_))),
            "{body:?} gave {result:?}"
        );
    }
    Ok(())
}

#[test]
fn the_token_never_appears_in_an_error_or_a_debug_output() -> TestResult {
    let echoed = format!(r#"{{"id":42,"email":"a@simplelogin.co","enabled":"{TOKEN}"}}"#);
    let mut errors: Vec<AliasError> = Vec::new();
    errors.extend(sl_with(vec![reply(201, &echoed)]).err());
    errors.extend(sl_with(vec![reply(500, &echoed)]).err());
    errors.extend(sl_with(vec![reply(401, &echoed)]).err());
    errors.extend(addy_with(vec![reply(201, &echoed)]).err());
    errors.extend(fm_with(vec![reply(200, &echoed)]).err());
    errors.extend(sl_with(vec![Err(AliasError::Transport)]).err());
    assert!(errors.len() >= 6);
    for error in &errors {
        assert!(!format!("{error}").contains(TOKEN), "{error:?}");
        assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
    }

    assert_eq!(format!("{:?}", token()?), "Token([redacted])");

    let double = Double::with(vec![reply(201, SL_CREATED)]);
    let id = AliasId::parse(Provider::SimpleLogin, "42")?;
    create(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &ask("example.com", "note"),
        OwnerApproval::granted_by_owner(),
    )?;
    remove(
        &double,
        Provider::SimpleLogin,
        &token()?,
        &id,
        OwnerApproval::granted_by_owner(),
    )
    .err();
    for call in double.calls() {
        assert!(!call.debug.contains(TOKEN), "{}", call.debug);
        assert!(call.debug.contains("[redacted]"));
    }
    Ok(())
}

#[test]
fn an_alias_for_a_login_is_made_for_its_site_and_read_back_from_the_stored_fields() -> TestResult {
    let double = Double::with(vec![reply(
        201,
        r#"{"id": 42, "email": "shop.abc@example.net", "enabled": true}"#,
    )]);
    let created = create_for_login(
        &double,
        Provider::SimpleLogin,
        &token()?,
        "https://Shop.Example.com:8443/signup",
        OwnerApproval::granted_by_owner(),
    )?;
    assert_eq!(created.alias.address, "shop.abc@example.net");
    let fields = created.fields();
    assert_eq!(fields, [(PROVIDER_FIELD, "simplelogin"), (ID_FIELD, "42")]);
    assert_eq!(
        alias_id(fields[0].1, fields[1].1),
        Some(created.alias.id.clone())
    );
    assert_eq!(alias_id("addyio", "42"), None);
    let calls = double.calls();
    assert_eq!(calls.len(), 1);
    Ok(())
}

#[test]
fn an_origin_with_no_site_name_makes_no_alias_and_no_call() -> TestResult {
    let double = Double::with(Vec::new());
    for origin in [
        "https://192.168.1.1",
        "http://localhost:3000",
        "https://user@example.com",
        "",
    ] {
        let made = create_for_login(
            &double,
            Provider::AddyIo,
            &token()?,
            origin,
            OwnerApproval::granted_by_owner(),
        );
        assert_eq!(made, Err(AliasError::InvalidDomain), "{origin}");
    }
    assert!(double.calls().is_empty());
    Ok(())
}
