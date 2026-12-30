//! The setup client's own request, so the same orchestration runs over two transports: the blocking native client,
//! and a host that can only make calls asynchronously, such as a Cloudflare Worker (`drive.rs`).

use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;

use crate::drive::{Call, Replay};
use crate::error::SetupError;

#[cfg(not(target_arch = "wasm32"))]
pub use rightkit_http::Secret;

/// A value that is never printed and is overwritten when it drops.
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct Secret(String);

#[cfg(target_arch = "wasm32")]
impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }
    /// The only way to read the value.
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for Secret {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.iter_mut().for_each(|b| *b = 0);
        std::hint::black_box(&bytes);
    }
}

#[cfg(target_arch = "wasm32")]
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

struct Part {
    name: String,
    filename: String,
    content_type: String,
    bytes: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Multipart(Vec<Part>);

impl Multipart {
    pub(crate) fn new() -> Self {
        Multipart::default()
    }

    pub(crate) fn file_bytes(
        mut self,
        name: &str,
        filename: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Self {
        self.0.push(Part {
            name: name.to_owned(),
            filename: filename.to_owned(),
            content_type: content_type.to_owned(),
            bytes,
        });
        self
    }

    /// `(content type, body)` for a host that takes bytes.
    fn encode(&self) -> Result<(String, Vec<u8>), SetupError> {
        let mut random = [0u8; 16];
        // A boundary only has to be absent from the parts; it is not a secret.
        getrandom::fill(&mut random)
            .map_err(|_| SetupError::Io("OS random generator failed".into()))?;
        let boundary = format!("rk-{}", hex::encode(random));
        let clean = |s: &str| s.replace(['"', '\r', '\n'], "_");
        let mut body = Vec::new();
        for part in &self.0 {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                    clean(&part.name),
                    clean(&part.filename),
                    clean(&part.content_type),
                )
                .as_bytes(),
            );
            body.extend_from_slice(&part.bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        Ok((format!("multipart/form-data; boundary={boundary}"), body))
    }
}

enum Body {
    None,
    Json(Value),
    Multipart(Multipart),
}

pub(crate) struct Request {
    method: Method,
    url: String,
    bearer: Option<Secret>,
    headers: Vec<(&'static str, String)>,
    redactions: Vec<Secret>,
    body: Body,
}

impl Request {
    pub(crate) fn new(method: Method, url: String) -> Self {
        Request {
            method,
            url,
            bearer: None,
            headers: Vec::new(),
            redactions: Vec::new(),
            body: Body::None,
        }
    }
    pub(crate) fn get(url: String) -> Self {
        Self::new(Method::Get, url)
    }
    pub(crate) fn post(url: String) -> Self {
        Self::new(Method::Post, url)
    }
    pub(crate) fn put(url: String) -> Self {
        Self::new(Method::Put, url)
    }
    pub(crate) fn bearer(mut self, token: &str) -> Self {
        self.bearer = Some(Secret::new(token));
        self
    }
    pub(crate) fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_owned()));
        self
    }
    pub(crate) fn redact_value(mut self, value: &str) -> Self {
        self.redactions.push(Secret::new(value));
        self
    }
    pub(crate) fn json<T: Serialize>(mut self, value: &T) -> Result<Self, SetupError> {
        let value = serde_json::to_value(value)
            .map_err(|_| SetupError::InvalidConfig("request body does not serialise".into()))?;
        self.body = Body::Json(value);
        Ok(self)
    }
    pub(crate) fn multipart(mut self, form: Multipart) -> Result<Self, SetupError> {
        self.body = Body::Multipart(form);
        Ok(self)
    }

    /// The call a host makes for this request.
    pub(crate) fn to_call(&self) -> Result<Call, SetupError> {
        let mut headers = self.headers.clone();
        if let Some(token) = &self.bearer {
            headers.push(("Authorization", format!("Bearer {}", token.expose())));
        }
        let body = match &self.body {
            Body::None => None,
            Body::Json(value) => {
                headers.push(("Content-Type", "application/json".to_owned()));
                Some(value.to_string().into_bytes())
            }
            Body::Multipart(form) => {
                let (content_type, bytes) = form.encode()?;
                headers.push(("Content-Type", content_type));
                Some(bytes)
            }
        };
        Ok(Call {
            method: self.method.name(),
            url: self.url.clone(),
            headers,
            body,
        })
    }
}

#[derive(Clone)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

#[derive(Clone)]
pub(crate) enum Transport {
    #[cfg(not(target_arch = "wasm32"))]
    Native(Box<rightkit_http::Client>),
    Replay(Arc<Mutex<Replay>>),
}

impl Transport {
    pub(crate) fn send_any(&self, request: &Request) -> Result<Response, SetupError> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Transport::Native(client) => native(client, request),
            Transport::Replay(replay) => replay
                .lock()
                .map_err(|_| SetupError::Transport("replay state was poisoned".into()))?
                .answer(request),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native(client: &rightkit_http::Client, request: &Request) -> Result<Response, SetupError> {
    use rightkit_http as http;
    let method = match request.method {
        Method::Get => http::Method::Get,
        Method::Post => http::Method::Post,
        Method::Put => http::Method::Put,
        Method::Patch => http::Method::Patch,
        Method::Delete => http::Method::Delete,
    };
    let mut out = http::Request::new(method, request.url.clone());
    if let Some(token) = &request.bearer {
        out = out.bearer(token.expose());
    }
    for (name, value) in &request.headers {
        out = out.header(*name, value.as_str());
    }
    for secret in &request.redactions {
        out = out.redact_value(secret.expose());
    }
    out = match &request.body {
        Body::None => out,
        Body::Json(value) => out.json(value)?,
        Body::Multipart(form) => {
            let mut native = http::Multipart::new();
            for part in &form.0 {
                native = native.file_bytes(
                    &part.name,
                    &part.filename,
                    &part.content_type,
                    part.bytes.clone(),
                );
            }
            out.multipart(native)?
        }
    };
    let response = client.send_any(&out)?;
    Ok(Response {
        status: response.status,
        body: response.body,
    })
}
