#![forbid(unsafe_code)]
//! The client extensions in the JSON form of WebAuthn Level 3 (`PublicKeyCredentialCreationOptionsJSON`,
//! `...RequestOptionsJSON`, `clientExtensionResults`), for providers that are handed request JSON: Android's Credential
//! Manager and the browser. One reader and one writer, so no provider decides what an extension means.

use base64ct::{Base64UrlUnpadded, Encoding};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use crate::error::PasskeyError;
use crate::extensions::{
    ClientExtensionResults, CreationExtensions, CreationPrf, LargeBlobRequest, PrfEval, PrfRequest,
    RequestExtensions, MAX_LARGE_BLOB_LEN,
};

/// Longest PRF input taken, decoded.
const MAX_SALT_LEN: usize = 4096;
/// Most `evalByCredential` entries taken.
const MAX_BY_CREDENTIAL: usize = 256;

const BAD: PasskeyError = PasskeyError::InvalidRecord("extensions");

fn bytes(value: &Value, limit: usize) -> Result<Vec<u8>, PasskeyError> {
    let text = value.as_str().ok_or(BAD)?.trim_end_matches('=');
    if text.len() > limit.saturating_mul(2) {
        return Err(BAD);
    }
    Base64UrlUnpadded::decode_vec(text)
        .ok()
        .filter(|b| b.len() <= limit)
        .ok_or(BAD)
}

/// The member `name`, when present and not null, which must then be an object.
fn object<'a>(
    of: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a Map<String, Value>>, PasskeyError> {
    match of.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_object().map(Some).ok_or(BAD),
    }
}

fn top(extensions: Option<&Value>) -> Result<Option<&Map<String, Value>>, PasskeyError> {
    match extensions {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_object().map(Some).ok_or(BAD),
    }
}

fn eval(values: &Map<String, Value>) -> Result<PrfEval, PasskeyError> {
    Ok(PrfEval {
        first: bytes(values.get("first").ok_or(BAD)?, MAX_SALT_LEN)?,
        second: values
            .get("second")
            .filter(|v| !v.is_null())
            .map(|v| bytes(v, MAX_SALT_LEN))
            .transpose()?,
    })
}

impl CreationExtensions {
    /// Reads the `extensions` member of creation options. Absent is no extension; one this core does not implement is
    /// ignored; a known one with the wrong shape is refused.
    pub fn from_json(extensions: Option<&Value>) -> Result<Self, PasskeyError> {
        let Some(map) = top(extensions)? else {
            return Ok(Self::default());
        };
        let prf = object(map, "prf")?
            .map(|prf| {
                Ok::<_, PasskeyError>(CreationPrf {
                    eval: object(prf, "eval")?.map(eval).transpose()?,
                })
            })
            .transpose()?;
        Ok(Self {
            cred_props: map.get("credProps").and_then(Value::as_bool) == Some(true),
            prf,
            // "preferred" and "required" both ask for a slot, and this authenticator always has one to give.
            large_blob: object(map, "largeBlob")?.is_some(),
        })
    }
}

impl RequestExtensions {
    /// Reads the `extensions` member of request options. `largeBlob` with both `read` and `write` is refused.
    pub fn from_json(extensions: Option<&Value>) -> Result<Self, PasskeyError> {
        let Some(map) = top(extensions)? else {
            return Ok(Self::default());
        };
        let prf = object(map, "prf")?
            .map(|prf| {
                let mut request = PrfRequest {
                    eval: object(prf, "eval")?.map(eval).transpose()?,
                    eval_by_credential: Vec::new(),
                };
                if let Some(by) = object(prf, "evalByCredential")? {
                    if by.len() > MAX_BY_CREDENTIAL {
                        return Err(BAD);
                    }
                    for (id, values) in by {
                        let id = bytes(&Value::String(id.clone()), 1023)?;
                        let values = values.as_object().ok_or(BAD)?;
                        request.eval_by_credential.push((id, eval(values)?));
                    }
                }
                Ok(request)
            })
            .transpose()?;
        let large_blob = match object(map, "largeBlob")? {
            None => None,
            Some(blob) => {
                let read = blob.get("read").and_then(Value::as_bool) == Some(true);
                match (read, blob.get("write").filter(|v| !v.is_null())) {
                    (true, Some(_)) => return Err(BAD),
                    (true, None) => Some(LargeBlobRequest::Read),
                    (false, Some(write)) => Some(LargeBlobRequest::Write(Zeroizing::new(bytes(
                        write,
                        MAX_LARGE_BLOB_LEN,
                    )?))),
                    (false, None) => None,
                }
            }
        };
        Ok(Self { prf, large_blob })
    }
}

impl ClientExtensionResults {
    /// `clientExtensionResults` for the response JSON. It holds PRF outputs and the blob: it goes to the relying party
    /// and nowhere else.
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        let text = |b: &[u8]| Value::String(Base64UrlUnpadded::encode_string(b));
        if let Some(props) = &self.cred_props {
            out.insert("credProps".to_string(), json!({ "rk": props.rk }));
        }
        if let Some(prf) = &self.prf {
            let mut member = Map::new();
            if let Some(enabled) = prf.enabled {
                member.insert("enabled".to_string(), Value::Bool(enabled));
            }
            if let Some(results) = &prf.results {
                let mut values = Map::new();
                values.insert("first".to_string(), text(results.first.as_slice()));
                if let Some(second) = &results.second {
                    values.insert("second".to_string(), text(second.as_slice()));
                }
                member.insert("results".to_string(), Value::Object(values));
            }
            out.insert("prf".to_string(), Value::Object(member));
        }
        if let Some(blob) = &self.large_blob {
            let mut member = Map::new();
            if let Some(supported) = blob.supported {
                member.insert("supported".to_string(), Value::Bool(supported));
            }
            if let Some(data) = &blob.blob {
                member.insert("blob".to_string(), text(data));
            }
            if let Some(written) = blob.written {
                member.insert("written".to_string(), Value::Bool(written));
            }
            out.insert("largeBlob".to_string(), Value::Object(member));
        }
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ceremony::tests::{client, creation, request, NoSuffixes, NOW};
    use crate::ceremony::{create, get};
    use crate::context::UserProof;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn request_json_drives_prf_and_large_blob_through_a_ceremony() -> TestResult {
        let psl = NoSuffixes;
        let verified = client(&psl, UserProof::Verification, NOW);
        let asked =
            json!({ "credProps": true, "prf": {}, "largeBlob": { "support": "required" }, "x": 1 });
        let made = create(
            &creation(CreationExtensions::from_json(Some(&asked))?),
            &verified,
            &[],
        )?;
        assert_eq!(
            made.attestation.client_extension_results.to_json(),
            json!({ "credProps": { "rk": true }, "prf": { "enabled": true }, "largeBlob": { "supported": true } })
        );
        let mut credential = made.credential;
        let mut run = |extensions: Value| -> Result<Value, PasskeyError> {
            let options = request(RequestExtensions::from_json(Some(&extensions))?);
            Ok(get(&options, &verified, &mut credential)?
                .client_extension_results
                .to_json())
        };
        assert_eq!(
            run(json!({ "largeBlob": { "write": "bWFkZS11cA" } }))?,
            json!({ "largeBlob": { "written": true } })
        );
        let read = run(
            json!({ "prf": { "eval": { "first": "c2FsdA" } }, "largeBlob": { "read": true } }),
        )?;
        assert_eq!(read.pointer("/largeBlob/blob"), Some(&json!("bWFkZS11cA")));
        let value = read
            .pointer("/prf/results/first")
            .and_then(Value::as_str)
            .ok_or("no prf value")?;
        assert_eq!(value.len(), 43);
        Ok(())
    }

    #[test]
    fn a_known_extension_with_the_wrong_shape_is_refused() {
        for bad in [
            json!([]),
            json!({ "prf": true }),
            json!({ "prf": { "eval": {} } }),
            json!({ "prf": { "eval": { "first": "not base64!" } } }),
            json!({ "largeBlob": { "read": true, "write": "AA" } }),
        ] {
            assert!(RequestExtensions::from_json(Some(&bad)).is_err(), "{bad}");
        }
    }
}
