//! `vault.alias.*` for the window: email aliases made through the owner's own alias provider (`rightkit-email-alias`).
//!
//! ```text
//! vault.alias.providers  {}  -> {providers: [{id, name, host}]}
//! vault.alias.create     {provider, key_item, field?, origin, confirm: true}
//!                            -> {address, fields: {alias_provider, alias_id}}
//! ```
//!
//! The provider key is the secret `field` (by default `password`) of a vault item the owner picks; it is read for the one
//! call and never returned. `confirm` is the owner's approval, given in the window: nothing else reaches these methods.
use std::sync::Arc;

use rightkit_email_alias::{
    create_for_login, AliasError, HttpTransport, OwnerApproval, Provider, Token, Transport,
};
use rightkit_password_vault::engine::{JobResult, VaultHandle};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use crate::window::WindowModule;
use crate::{invalid, refuse, vault_error, Slot};

pub const METHODS: &[&str] = &["vault.alias.providers", "vault.alias.create"];

/// The alias module of the window's command set.
pub struct AliasHost {
    vault: Slot,
    transport: Box<dyn Transport>,
}

impl AliasHost {
    pub fn new() -> Arc<AliasHost> {
        AliasHost::with_transport(Box::new(HttpTransport::new()))
    }

    pub fn with_transport(transport: Box<dyn Transport>) -> Arc<AliasHost> {
        Arc::new(AliasHost {
            vault: Slot::default(),
            transport,
        })
    }

    fn create(&self, params: &Value) -> JobResult<Value> {
        let text = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| invalid(format!("`{name}` must be text")))
        };
        let provider = Provider::from_id(text("provider")?)
            .ok_or_else(|| invalid("unknown alias provider"))?;
        let (item, origin) = (text("key_item")?, text("origin")?);
        let field = params
            .get("field")
            .and_then(Value::as_str)
            .unwrap_or("password");
        if params.get("confirm").and_then(Value::as_bool) != Some(true) {
            return Err(refuse(
                "confirmation_required",
                "an alias is made only after the owner said yes to it",
            ));
        }
        // The vault is let go of before the provider is called.
        let key = self.vault.get()?.access().with(|vault| {
            vault
                .reveal(item, field)
                .map(|secret| Zeroizing::new(secret.expose().to_string()))
                .map_err(vault_error)
        })?;
        let token = Token::new(key).map_err(alias_refusal)?;
        let created = create_for_login(
            self.transport.as_ref(),
            provider,
            &token,
            origin,
            OwnerApproval::granted_by_owner(),
        )
        .map_err(alias_refusal)?;
        let fields: Map<String, Value> = created
            .fields()
            .into_iter()
            .map(|(name, value)| (name.to_string(), json!(value)))
            .collect();
        Ok(json!({ "address": created.alias.address, "fields": fields }))
    }
}

/// The crate's error texts are fixed: none holds a key, an address or a reply.
fn alias_refusal(error: AliasError) -> rightkit_password_vault::engine::JobError {
    refuse("alias", error.to_string())
}

impl WindowModule for AliasHost {
    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }

    fn call(&self, method: &str, params: &Value) -> JobResult<Value> {
        match method {
            "vault.alias.providers" => Ok(json!({ "providers": Provider::ALL.map(|p| {
                json!({ "id": p.id(), "name": p.name(), "host": p.host() })
            }) })),
            "vault.alias.create" => self.create(params),
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }
}
