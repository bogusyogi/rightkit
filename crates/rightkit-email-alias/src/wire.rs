//! Each provider's calls: the request it takes and the reply it gives back. Nothing here sends.

use rightkit_http::{percent_encode_component, Method};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::alias::{check_address, is_plain_id_byte, Alias, AliasId, Provider};
use crate::error::AliasError;
use crate::token::Token;
use crate::transport::{RawReply, Request};

const ADDY_DOMAIN: &str = "anonaddy.me";
const JMAP_CORE: &str = "urn:ietf:params:jmap:core";
const JMAP_MASKED_EMAIL: &str = "https://www.fastmail.com/dev/maskedemail";
const CALL_ID: &str = "c1";

fn rejected(reason: &'static str) -> AliasError {
    AliasError::ResponseRejected(reason)
}

/// A create was accepted, so the alias may exist even though its reply cannot be read. Any error
/// from reading the created alias is reported as that, so the owner knows to check the account.
fn unconfirmed(_refused: AliasError) -> AliasError {
    AliasError::CreatedUnconfirmed
}

/// The error for a status the operation does not accept. Auth and rate statuses get their own
/// error; a redirect is refused; anything else is reported by number only.
pub(crate) fn refuse_status(status: u16) -> AliasError {
    match status {
        401 | 403 => AliasError::TokenRejected,
        429 => AliasError::RateLimited,
        300..=399 => AliasError::RedirectRefused,
        _ => AliasError::Upstream { status },
    }
}

fn expect_status(reply: &RawReply, want: u16) -> Result<(), AliasError> {
    if reply.status == want {
        Ok(())
    } else {
        Err(refuse_status(reply.status))
    }
}

fn json_body(reply: &RawReply) -> Result<Value, AliasError> {
    serde_json::from_slice::<Value>(&reply.body).map_err(|_| rejected("the reply is not JSON"))
}

/// The path starts with `/`, has no `..`, and holds only letters, digits and `/-_.`; the query
/// holds only letters, digits and `=&-_.~%`.
fn target_ok(path: &str, query: &str) -> bool {
    path.starts_with('/')
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
        && query
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"=&-_.~%".contains(&b))
}

fn build(
    provider: Provider,
    method: Method,
    path: String,
    query: String,
    body: Option<Value>,
    token: &Token,
) -> Result<Request, AliasError> {
    if !target_ok(&path, &query) {
        return Err(AliasError::ForgedTarget);
    }
    let body = body
        .map(|value| serde_json::to_vec(&value))
        .transpose()
        .map_err(|_| AliasError::Encoding)?;
    let (credential_header, credential_prefix) = match provider {
        Provider::SimpleLogin => ("Authentication", ""),
        Provider::AddyIo | Provider::Fastmail => ("Authorization", "Bearer "),
    };
    let headers = match provider {
        Provider::AddyIo => vec![
            ("Accept", "application/json"),
            ("X-Requested-With", "XMLHttpRequest"),
        ],
        Provider::SimpleLogin | Provider::Fastmail => vec![("Accept", "application/json")],
    };
    Ok(Request {
        provider,
        method,
        path,
        query,
        headers,
        body,
        credential_header,
        credential_prefix,
        token: Zeroizing::new(token.expose().to_string()),
    })
}

// SimpleLogin: https://app.simplelogin.io

pub(crate) fn simplelogin_create(
    token: &Token,
    domain: &str,
    note: &str,
) -> Result<Request, AliasError> {
    build(
        Provider::SimpleLogin,
        Method::Post,
        "/api/alias/random/new".to_string(),
        format!("hostname={}", percent_encode_component(domain)),
        Some(json!({"note": note})),
        token,
    )
}

pub(crate) fn simplelogin_parse_create(reply: &RawReply) -> Result<Alias, AliasError> {
    expect_status(reply, 201)?;
    let value = json_body(reply).map_err(unconfirmed)?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let id = AliasId::parse(Provider::SimpleLogin, &id.to_string()).map_err(unconfirmed)?;
    let address = value
        .get("email")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let address = check_address(address).map_err(unconfirmed)?;
    let enabled = value
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    Ok(Alias {
        provider: Provider::SimpleLogin,
        id,
        address,
        enabled,
    })
}

pub(crate) fn simplelogin_remove(token: &Token, id: &AliasId) -> Result<Request, AliasError> {
    build(
        Provider::SimpleLogin,
        Method::Delete,
        format!("/api/aliases/{}", id.as_str()),
        String::new(),
        None,
        token,
    )
}

pub(crate) fn simplelogin_parse_remove(reply: &RawReply) -> Result<(), AliasError> {
    expect_status(reply, 200)
}

// Addy.io: https://app.addy.io

pub(crate) fn addy_create(token: &Token, note: &str) -> Result<Request, AliasError> {
    build(
        Provider::AddyIo,
        Method::Post,
        "/api/v1/aliases".to_string(),
        String::new(),
        Some(json!({
            "domain": ADDY_DOMAIN,
            "description": note,
            "format": "random_characters"
        })),
        token,
    )
}

pub(crate) fn addy_parse_create(reply: &RawReply) -> Result<Alias, AliasError> {
    expect_status(reply, 201)?;
    let value = json_body(reply).map_err(unconfirmed)?;
    let data = value.get("data").ok_or(AliasError::CreatedUnconfirmed)?;
    let id = data
        .get("id")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let id = AliasId::parse(Provider::AddyIo, id).map_err(unconfirmed)?;
    let address = data
        .get("email")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let address = check_address(address).map_err(unconfirmed)?;
    let enabled = data
        .get("active")
        .and_then(Value::as_bool)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    Ok(Alias {
        provider: Provider::AddyIo,
        id,
        address,
        enabled,
    })
}

pub(crate) fn addy_remove(token: &Token, id: &AliasId) -> Result<Request, AliasError> {
    build(
        Provider::AddyIo,
        Method::Delete,
        format!("/api/v1/aliases/{}", id.as_str()),
        String::new(),
        None,
        token,
    )
}

pub(crate) fn addy_parse_remove(reply: &RawReply) -> Result<(), AliasError> {
    expect_status(reply, 204)
}

// Fastmail: https://api.fastmail.com, JMAP masked email. Only the fixed paths are called; a URL
// in the session reply is never followed.

pub(crate) fn fastmail_session(token: &Token) -> Result<Request, AliasError> {
    build(
        Provider::Fastmail,
        Method::Get,
        "/jmap/session".to_string(),
        String::new(),
        None,
        token,
    )
}

/// The masked email account id from the session reply.
pub(crate) fn fastmail_parse_session(reply: &RawReply) -> Result<String, AliasError> {
    expect_status(reply, 200)?;
    let value = json_body(reply)?;
    let account = value
        .get("primaryAccounts")
        .and_then(|accounts| accounts.get(JMAP_MASKED_EMAIL))
        .and_then(Value::as_str)
        .ok_or_else(|| rejected("the session carried no masked email account"))?;
    if account.is_empty() || account.len() > 255 || !account.bytes().all(is_plain_id_byte) {
        return Err(rejected(
            "the session carried an account id that is not valid",
        ));
    }
    Ok(account.to_string())
}

fn jmap_call(method: &str, args: Value) -> Value {
    json!({
        "using": [JMAP_CORE, JMAP_MASKED_EMAIL],
        "methodCalls": [[method, args, CALL_ID]]
    })
}

pub(crate) fn fastmail_create(
    token: &Token,
    account: &str,
    domain: &str,
    note: &str,
) -> Result<Request, AliasError> {
    let args = json!({
        "accountId": account,
        "create": {
            "alias": {"state": "enabled", "forDomain": domain, "description": note}
        }
    });
    build(
        Provider::Fastmail,
        Method::Post,
        "/jmap/api/".to_string(),
        String::new(),
        Some(jmap_call("MaskedEmail/set", args)),
        token,
    )
}

pub(crate) fn fastmail_remove(
    token: &Token,
    account: &str,
    id: &AliasId,
) -> Result<Request, AliasError> {
    let mut update = serde_json::Map::new();
    let _previous = update.insert(id.as_str().to_string(), json!({"state": "deleted"}));
    let args = json!({"accountId": account, "update": Value::Object(update)});
    build(
        Provider::Fastmail,
        Method::Post,
        "/jmap/api/".to_string(),
        String::new(),
        Some(jmap_call("MaskedEmail/set", args)),
        token,
    )
}

/// The arguments of the one method response in a JMAP reply, after its name and call id are
/// checked against what was sent.
fn method_args(reply: &RawReply, name: &str) -> Result<Value, AliasError> {
    expect_status(reply, 200)?;
    let value = json_body(reply)?;
    let responses = value
        .get("methodResponses")
        .and_then(Value::as_array)
        .ok_or_else(|| rejected("the reply carried no method responses"))?;
    if responses.len() != 1 {
        return Err(rejected(
            "the reply carried an unexpected number of responses",
        ));
    }
    let response = responses
        .first()
        .and_then(Value::as_array)
        .ok_or_else(|| rejected("the reply carried a response that is not valid"))?;
    let method = response
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| rejected("the reply carried a response that is not valid"))?;
    if method != name {
        return Err(rejected("the provider refused the call"));
    }
    if response.get(2).and_then(Value::as_str) != Some(CALL_ID) {
        return Err(rejected("the reply answered a different call"));
    }
    response
        .get(1)
        .cloned()
        .ok_or_else(|| rejected("the reply carried no arguments"))
}

pub(crate) fn fastmail_parse_create(reply: &RawReply) -> Result<Alias, AliasError> {
    let args = method_args(reply, "MaskedEmail/set")?;
    let created = args
        .get("created")
        .and_then(|created| created.get("alias"))
        .ok_or_else(|| rejected("the provider did not create the alias"))?;
    let id = created
        .get("id")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let id = AliasId::parse(Provider::Fastmail, id).map_err(unconfirmed)?;
    let address = created
        .get("email")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    let address = check_address(address).map_err(unconfirmed)?;
    let state = created
        .get("state")
        .and_then(Value::as_str)
        .ok_or(AliasError::CreatedUnconfirmed)?;
    Ok(Alias {
        provider: Provider::Fastmail,
        id,
        address,
        enabled: state == "enabled",
    })
}

pub(crate) fn fastmail_parse_remove(reply: &RawReply, id: &AliasId) -> Result<(), AliasError> {
    let args = method_args(reply, "MaskedEmail/set")?;
    let deleted = args
        .get("updated")
        .and_then(Value::as_object)
        .is_some_and(|updated| updated.contains_key(id.as_str()));
    if deleted {
        Ok(())
    } else {
        Err(rejected("the provider did not delete the alias"))
    }
}
