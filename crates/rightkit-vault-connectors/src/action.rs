//! An action: one fixed host, one method, one path template, typed parameters, one auth header
//! and a response allow-list. Built-in connectors and owner-defined custom actions are the same
//! type and pass the same `validate`, so there is one path to a request, not two.

use std::collections::{BTreeMap, BTreeSet};

use rightkit_http::{percent_encode_component, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{safe_name, ConnectorError};
use crate::params::{ParamKind, ParamSpec, Params, Place};
use crate::plan::RequestPlan;

/// Largest request body a plan may carry.
pub const MAX_BODY_BYTES: usize = 256 * 1024;
/// Largest response bound an action may declare.
pub const MAX_RESPONSE_BYTES_CEILING: usize = 1024 * 1024;
/// Longest timeout an action may declare, in seconds.
pub const MAX_TIMEOUT_SECS: u64 = 30;

/// Response field names that may carry a credential, a link that works as one, or session state.
/// An allow-list entry containing any of these words (ASCII case-insensitive) is refused at load.
pub const SENSITIVE_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "key",
    "auth",
    "cookie",
    "credential",
    "session",
    "signature",
    "bearer",
    "cert",
    "private",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
        }
    }

    pub fn to_client(self) -> Method {
        match self {
            HttpMethod::Get => Method::Get,
            HttpMethod::Post => Method::Post,
            HttpMethod::Put => Method::Put,
            HttpMethod::Patch => Method::Patch,
            HttpMethod::Delete => Method::Delete,
        }
    }

    /// Does the method carry a JSON body?
    pub fn has_body(self) -> bool {
        matches!(self, HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch)
    }

    /// Does the method change state at the service? POST, PUT, PATCH and DELETE do, so GitHub's
    /// create is a write; GET does not.
    pub fn is_write(self) -> bool {
        !matches!(self, HttpMethod::Get)
    }
}

/// The one header the vault secret goes into: `<header>: <prefix><secret>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthHeader {
    pub header: String,
    #[serde(default)]
    pub prefix: String,
}

impl AuthHeader {
    /// `Authorization: Bearer <secret>`.
    pub fn bearer() -> Self {
        AuthHeader {
            header: "Authorization".to_string(),
            prefix: "Bearer ".to_string(),
        }
    }
}

fn default_max_items() -> usize {
    50
}

/// What of a response survives. Only scalar values at the listed paths are copied; everything else
/// is dropped, so an unknown field, a nested object or a new field a service adds later never
/// reaches the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseShape {
    /// The response is a list. With `items_path` the list sits at that dotted path of an object;
    /// without it the response itself is the array.
    #[serde(default)]
    pub list: bool,
    #[serde(default)]
    pub items_path: Option<String>,
    /// Dotted paths of allowed scalar fields, per item (a list) or of the object.
    pub fields: Vec<String>,
    /// Allowed scalar fields of the enclosing object of a list (`has_more`).
    #[serde(default)]
    pub top_fields: Vec<String>,
    #[serde(default = "default_max_items")]
    pub max_items: usize,
}

fn default_max_response_bytes() -> usize {
    256 * 1024
}

fn default_timeout_secs() -> u64 {
    15
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionSpec {
    /// `a-z 0-9 _ .`, for example `pr.list`.
    pub name: String,
    /// The exact host: lowercase DNS name, at least two labels, no port, no wildcard, no IP
    /// literal.
    pub host: String,
    pub method: HttpMethod,
    /// For example `/repos/{owner}/{repo}/pulls`. A `{name}` is a whole segment. No query, no
    /// fragment, no `%`, no empty, `.` or `..` segment.
    pub path: String,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    /// Fixed extra request headers (for example an API version). Never a credential.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub auth: AuthHeader,
    pub response: ResponseShape,
    /// The owner confirms each use of this action. The policy then answers approval required on
    /// every call, whatever grant is cached. PUT, PATCH and DELETE must set it to `true`.
    #[serde(default)]
    pub owner_confirms_each_use: bool,
    #[serde(default = "default_max_response_bytes")]
    pub max_response_bytes: usize,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "upgrade",
    "te",
    "trailer",
    "expect",
    "cookie",
    "set-cookie",
    "user-agent",
    "proxy-authorization",
    "proxy-connection",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
];

fn is_param_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_header_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn is_visible_ascii(s: &str, max: usize) -> bool {
    s.len() <= max && s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

fn check_host(host: &str) -> Result<(), &'static str> {
    if host.is_empty() || host.len() > 253 {
        return Err("host length");
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err("host needs at least two labels");
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err("host label");
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("host label");
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err("host charset: lowercase letters, digits and hyphen only");
        }
    }
    // The last label of an IP literal is all digits; a real top-level domain never is.
    if let Some(last) = labels.last() {
        if last.bytes().all(|b| b.is_ascii_digit()) {
            return Err("host is an IP literal");
        }
    }
    if let Some(last) = labels.last() {
        if matches!(*last, "localhost" | "local" | "internal" | "localdomain") {
            return Err("host is a local name");
        }
    }
    Ok(())
}

fn check_path(path: &str) -> Result<(), &'static str> {
    if path.len() > 256 || !path.starts_with('/') {
        return Err("path");
    }
    for seg in path.split('/').skip(1) {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("path segment");
        }
        if let Some(inner) = seg.strip_prefix('{') {
            let name = inner.strip_suffix('}').ok_or("placeholder")?;
            if !is_param_name(name) {
                return Err("placeholder name");
            }
        } else if !seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '-'))
        {
            return Err("path literal");
        }
    }
    Ok(())
}

fn placeholders(path: &str) -> Vec<&str> {
    path.split('/')
        .skip(1)
        .filter_map(|s| s.strip_prefix('{').and_then(|r| r.strip_suffix('}')))
        .collect()
}

fn check_field_path(p: &str) -> Result<(), &'static str> {
    if p.is_empty() || p.len() > 80 {
        return Err("response path");
    }
    let depth = p.split('.').count();
    if depth > 4 {
        return Err("response path depth");
    }
    for seg in p.split('.') {
        if seg.is_empty() || !seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("response path");
        }
    }
    Ok(())
}

fn check_allowed_field(p: &str) -> Result<(), &'static str> {
    check_field_path(p)?;
    let lower = p.to_ascii_lowercase();
    if SENSITIVE_WORDS.iter().any(|w| lower.contains(w)) {
        return Err("response field may carry a secret");
    }
    Ok(())
}

impl ActionSpec {
    /// Check the definition. Run when a connector is built or an owner's file is loaded.
    pub fn validate(&self) -> Result<(), ConnectorError> {
        self.check().map_err(ConnectorError::InvalidDefinition)
    }

    fn check(&self) -> Result<(), &'static str> {
        if matches!(
            self.method,
            HttpMethod::Put | HttpMethod::Patch | HttpMethod::Delete
        ) && !self.owner_confirms_each_use
        {
            return Err("write method needs owner confirmation on each use");
        }
        if self.name.is_empty()
            || self.name.len() > 64
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.'))
        {
            return Err("action name");
        }
        check_host(&self.host)?;
        check_path(&self.path)?;

        // Parameters.
        let mut names = BTreeSet::new();
        for p in &self.params {
            if !is_param_name(&p.name) || !names.insert(p.name.as_str()) {
                return Err("parameter name");
            }
            p.kind.check_definition()?;
            match p.place {
                Place::Path => {
                    if !matches!(
                        p.kind,
                        ParamKind::Slug
                            | ParamKind::Number
                            | ParamKind::Token
                            | ParamKind::Enum { .. }
                    ) {
                        return Err("path parameter kind");
                    }
                    if !p.required || p.default.is_some() {
                        return Err("path parameter must be required");
                    }
                }
                Place::Query => {
                    if matches!(p.kind, ParamKind::Multiline { .. }) {
                        return Err("query parameter kind");
                    }
                }
                Place::Body => {
                    if !self.method.has_body() {
                        return Err("body parameter on a method without a body");
                    }
                }
            }
            if let Some(d) = &p.default {
                p.kind.accepts(d)?;
            }
        }
        let in_path = placeholders(&self.path);
        let in_path_set: BTreeSet<&str> = in_path.iter().copied().collect();
        if in_path_set.len() != in_path.len() {
            return Err("placeholder repeated");
        }
        let declared: BTreeSet<&str> = self
            .params
            .iter()
            .filter(|p| p.place == Place::Path)
            .map(|p| p.name.as_str())
            .collect();
        if in_path_set != declared {
            return Err("path placeholders and path parameters differ");
        }

        // Headers.
        if !is_header_name(&self.auth.header)
            || FORBIDDEN_HEADERS.contains(&self.auth.header.to_ascii_lowercase().as_str())
        {
            return Err("auth header name");
        }
        if !is_visible_ascii(&self.auth.prefix, 32) {
            return Err("auth header prefix");
        }
        if self.headers.len() > 8 {
            return Err("too many fixed headers");
        }
        let mut seen = BTreeSet::new();
        for (k, v) in &self.headers {
            let lower = k.to_ascii_lowercase();
            if !is_header_name(k)
                || FORBIDDEN_HEADERS.contains(&lower.as_str())
                || lower == "authorization"
                || lower == self.auth.header.to_ascii_lowercase()
                || SENSITIVE_WORDS.iter().any(|w| lower.contains(w))
                || !seen.insert(lower)
            {
                return Err("fixed header name");
            }
            if !is_visible_ascii(v, 256) {
                return Err("fixed header value");
            }
        }

        // Response shape: fail closed, allow-list only.
        let r = &self.response;
        if r.fields.is_empty() || r.fields.len() > 32 {
            return Err("response allow-list");
        }
        for f in &r.fields {
            check_allowed_field(f)?;
        }
        if r.max_items == 0 || r.max_items > 100 {
            return Err("response item bound");
        }
        if !r.list && (r.items_path.is_some() || !r.top_fields.is_empty()) {
            return Err("items path on a response that is not a list");
        }
        if let Some(p) = &r.items_path {
            check_field_path(p)?;
        }
        if !r.top_fields.is_empty() && r.items_path.is_none() {
            return Err("top fields need an items path");
        }
        if r.top_fields.len() > 8 {
            return Err("response allow-list");
        }
        for f in &r.top_fields {
            check_allowed_field(f)?;
        }

        if self.max_response_bytes == 0 || self.max_response_bytes > MAX_RESPONSE_BYTES_CEILING {
            return Err("response size bound");
        }
        if self.timeout_secs == 0 || self.timeout_secs > MAX_TIMEOUT_SECS {
            return Err("timeout bound");
        }
        Ok(())
    }

    /// Turn a call's parameters into the one request this action allows. Pure: no secret, no
    /// network. Unknown parameters, missing required ones and values outside their kind are errors.
    /// `connector` is the id of the connector offering the action.
    pub fn plan(&self, connector: &str, params: &Params) -> Result<RequestPlan, ConnectorError> {
        // Checked again here, so an action that reaches a connector without `SpecConnector::new`
        // (a host-side `Connector` impl) still meets the write rule and every other load check.
        self.validate()?;
        for key in params.keys() {
            if !self.params.iter().any(|p| &p.name == key) {
                return Err(ConnectorError::UnknownParam {
                    name: safe_name(key),
                });
            }
        }

        let mut path_values: BTreeMap<&str, &str> = BTreeMap::new();
        let mut query: Vec<String> = Vec::new();
        let mut body = Map::new();
        for p in &self.params {
            let value = params
                .get(&p.name)
                .map(String::as_str)
                .or(p.default.as_deref());
            let value = match value {
                Some(v) => v,
                None if p.required => {
                    return Err(ConnectorError::MissingParam {
                        name: p.name.clone(),
                    })
                }
                None => continue,
            };
            p.kind
                .accepts(value)
                .map_err(|reason| ConnectorError::InvalidParam {
                    name: p.name.clone(),
                    reason,
                })?;
            match p.place {
                Place::Path => {
                    path_values.insert(p.name.as_str(), value);
                }
                Place::Query => query.push(format!(
                    "{}={}",
                    percent_encode_component(&p.name),
                    percent_encode_component(value)
                )),
                Place::Body => {
                    body.insert(p.name.clone(), p.kind.json_value(value));
                }
            }
        }

        let mut path = String::new();
        for seg in self.path.split('/').skip(1) {
            path.push('/');
            match seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                Some(name) => {
                    let v = *path_values
                        .get(name)
                        .ok_or_else(|| ConnectorError::MissingParam {
                            name: name.to_string(),
                        })?;
                    path.push_str(&percent_encode_component(v));
                }
                None => path.push_str(seg),
            }
        }

        let body = if self.method.has_body() && !body.is_empty() {
            let bytes = serde_json::to_vec(&Value::Object(body))
                .map_err(|_| ConnectorError::InvalidDefinition("body"))?;
            if bytes.len() > MAX_BODY_BYTES {
                return Err(ConnectorError::RequestTooLarge);
            }
            Some(bytes)
        } else {
            None
        };

        let plan = RequestPlan {
            connector: connector.to_string(),
            action: self.name.clone(),
            method: self.method,
            host: self.host.clone(),
            path,
            query: query.join("&"),
            body,
            headers: self
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            auth: self.auth.clone(),
            shape: self.response.clone(),
            max_response_bytes: self.max_response_bytes,
            timeout_secs: self.timeout_secs,
            owner_confirms_each_use: self.owner_confirms_each_use,
        };
        plan.self_check()?;
        Ok(plan)
    }
}
