#![cfg(feature = "agent_providers-os-keyring")]

use super::*;
use crate::agent_providers::subscription_auth::types::EnvMapAuthContext;
use rightkit_http::Secret;
use rightkit_oauth::{MemoryTokenStore, OAuthClient, OAuthConfig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// In-process key store fake: the broker under test is real, only the OS keychain is replaced.
#[derive(Default)]
struct InMemoryKeyStore {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl InMemoryKeyStore {
    fn new() -> Self {
        Self::default()
    }
}

/// A key store whose every access fails, as a locked keychain does.
struct UnreadableKeyStore;

impl KeyStoreBackend for UnreadableKeyStore {
    fn get(&self, _service: &str, _key: &str) -> Result<String, KeyStoreError> {
        Err(KeyStoreError::Keyring("keychain locked".to_string()))
    }
    fn set(&self, _service: &str, _key: &str, _value: &str) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::Keyring("keychain locked".to_string()))
    }
    fn delete(&self, _service: &str, _key: &str) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::Keyring("keychain locked".to_string()))
    }
}

impl KeyStoreBackend for InMemoryKeyStore {
    fn get(&self, service: &str, key: &str) -> Result<String, KeyStoreError> {
        self.entries
            .lock()
            .unwrap()
            .get(&(service.to_string(), key.to_string()))
            .cloned()
            .ok_or_else(|| KeyStoreError::NotFound {
                service: service.to_string(),
                key: key.to_string(),
            })
    }

    fn set(&self, service: &str, key: &str, value: &str) -> Result<(), KeyStoreError> {
        self.entries
            .lock()
            .unwrap()
            .insert((service.to_string(), key.to_string()), value.to_string());
        Ok(())
    }

    fn delete(&self, service: &str, key: &str) -> Result<(), KeyStoreError> {
        self.entries
            .lock()
            .unwrap()
            .remove(&(service.to_string(), key.to_string()));
        Ok(())
    }
}

/// A scripted subscription flow: the `Resolver`, `MemoryTokenStore` and broker under
/// test are the real ones; only the interactive login is faked.
struct TestFlow {
    name: String,
    eligibility: SubscriptionEligibility,
    login_script: Mutex<Vec<Result<TokenSet, AuthError>>>,
    saw_authenticating: Option<Arc<AtomicBool>>,
    broker: Option<Arc<OnceLock<Arc<CredentialBroker>>>>,
}

impl TestFlow {
    fn supported(name: &str) -> Self {
        Self {
            name: name.to_string(),
            eligibility: SubscriptionEligibility::Supported,
            login_script: Mutex::new(Vec::new()),
            saw_authenticating: None,
            broker: None,
        }
    }

    fn with_subscription(mut self, eligibility: SubscriptionEligibility) -> Self {
        self.eligibility = eligibility;
        self
    }

    fn with_login_script(self, script: Vec<Result<TokenSet, AuthError>>) -> Self {
        *self.login_script.lock().unwrap() = script;
        self
    }
}

impl SubscriptionLogin for TestFlow {
    fn name(&self) -> &str {
        &self.name
    }
    fn subscription(&self) -> SubscriptionEligibility {
        self.eligibility
    }
    fn login<'a>(
        &'a self,
        _interaction: &'a dyn AuthInteraction,
    ) -> BoxFuture<'a, Result<TokenSet, AuthError>> {
        Box::pin(async move {
            if let (Some(flag), Some(cell)) = (&self.saw_authenticating, &self.broker) {
                let state = cell.get().and_then(|b| b.auth_state("anthropic"));
                flag.store(
                    matches!(state, Some(AuthState::Authenticating)),
                    Ordering::SeqCst,
                );
            }
            self.login_script
                .lock()
                .unwrap()
                .pop()
                .unwrap_or_else(|| Err(AuthError::oauth("login not scripted")))
        })
    }
    fn to_auth(&self, access_token: &str) -> Result<ModelAuth, AuthError> {
        Ok(ModelAuth::api_key(access_token.to_string()))
    }
}

struct NoopInteraction;
impl AuthInteraction for NoopInteraction {
    fn signal(&self) -> AuthSignal {
        AuthSignal::default()
    }
    fn prompt<'a>(
        &'a self,
        _prompt: crate::agent_providers::subscription_auth::types::AuthPrompt,
    ) -> BoxFuture<'a, Result<String, AuthError>> {
        Box::pin(async move { Err(AuthError::auth("no prompt expected")) })
    }
    fn notify(&self, _event: crate::agent_providers::subscription_auth::types::AuthEvent) {}
}

fn tokens(access: &str, refresh: Option<&str>, expires_in: Duration, age: Duration) -> TokenSet {
    TokenSet {
        access_token: Secret::new(access),
        token_type: "Bearer".into(),
        expires_in: Some(expires_in),
        refresh_token: refresh.map(Secret::new),
        scope: None,
        id_token: None,
        obtained_at: SystemTime::now() - age,
    }
}

/// Valid for another hour.
fn valid_tokens(access: &str) -> TokenSet {
    tokens(
        access,
        Some("refresh-token"),
        Duration::from_secs(3600),
        Duration::ZERO,
    )
}

/// Expired two hours ago.
fn expired_tokens(access: &str, refresh: Option<&str>) -> TokenSet {
    tokens(
        access,
        refresh,
        Duration::from_secs(3600),
        Duration::from_secs(2 * 3600),
    )
}

fn leg(store: Arc<MemoryTokenStore>, flow: TestFlow, account: &str) -> SubscriptionLeg {
    // The token endpoint is unreachable on purpose: a refresh that does run fails as a
    // transient transport error, never as a provider answer.
    let config = OAuthConfig::new(
        "test-client",
        "https://auth.example.test/authorize",
        "http://127.0.0.1:1/token",
    );
    let client = OAuthClient::new(
        config,
        rightkit_http::Client::new(rightkit_http::ClientConfig {
            retry: rightkit_http::RetryPolicy::none(),
            ..rightkit_http::ClientConfig::default()
        }),
    )
    .unwrap();
    let resolver = Resolver::new(client, store.clone(), account)
        .lock_dir(std::env::temp_dir().join("rightkit-agent-broker-test-locks"))
        .refresh_skew(Duration::from_millis(
            DEFAULT_OAUTH_MINIMUM_VALIDITY_MS as u64,
        ));
    SubscriptionLeg::new(resolver, store, Arc::new(flow), account)
}

fn broker(
    key_store: impl KeyStoreBackend + Send + Sync + 'static,
    env: impl IntoIterator<Item = (&'static str, &'static str)>,
) -> CredentialBroker {
    CredentialBroker::new(
        Arc::new(key_store),
        "rightkit-agent-test",
        Arc::new(EnvMapAuthContext::new(env)),
    )
}

fn store_with(account: &str, tokens: TokenSet) -> Arc<MemoryTokenStore> {
    let store = Arc::new(MemoryTokenStore::new());
    store.save(account, &tokens).unwrap();
    store
}

#[tokio::test]
async fn subscription_oauth_wins_over_every_other_configured_source() {
    let store = store_with("anthropic", valid_tokens("oauth-access"));
    let mut credential_broker = broker(InMemoryKeyStore::new(), [("ANTHROPIC_API_KEY", "env-key")]);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic")
            .with_subscription(leg(store, TestFlow::supported("Anthropic"), "anthropic"))
            .with_env_vars(["ANTHROPIC_API_KEY"]),
    );

    let resolution = credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap()
        .expect("subscription oauth must resolve");
    assert_eq!(
        resolution.source,
        CredentialSourceKind::SupportedSubscriptionOAuth
    );
    assert_eq!(resolution.auth.api_key.as_deref(), Some("oauth-access"));
    assert!(!format!("{resolution:?}").contains("oauth-access"));
}

#[tokio::test]
async fn signed_out_subscription_falls_through_to_the_next_source() {
    let store = Arc::new(MemoryTokenStore::new());
    let mut credential_broker = broker(InMemoryKeyStore::new(), [("OPENAI_API_KEY", "env-key")]);
    credential_broker.register(
        ProviderCredentialConfig::new("openai")
            .with_subscription(leg(store, TestFlow::supported("OpenAI"), "openai"))
            .with_env_vars(["OPENAI_API_KEY"]),
    );

    let resolution = credential_broker
        .resolve("openai", AuthSignal::default())
        .await
        .unwrap()
        .expect("environment must resolve when signed out");
    assert_eq!(resolution.source, CredentialSourceKind::Environment);
    assert_eq!(resolution.auth.api_key.as_deref(), Some("env-key"));
}

#[tokio::test]
async fn unsupported_eligibility_skips_subscription_source_entirely() {
    // Binding product boundary: Unsupported/Unknown never resolve
    // subscription OAuth, even when a credential is stored.
    let store = store_with("vendor", valid_tokens("oauth-access"));
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("vendor").with_subscription(leg(
            store,
            TestFlow::supported("vendor").with_subscription(SubscriptionEligibility::Unsupported),
            "vendor",
        )),
    );

    let resolution = credential_broker
        .resolve("vendor", AuthSignal::default())
        .await
        .unwrap();
    assert!(
        resolution.is_none(),
        "unsupported eligibility must not resolve"
    );
}

#[tokio::test]
async fn unknown_eligibility_also_skips_subscription_source() {
    let store = store_with("vendor", valid_tokens("oauth-access"));
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("vendor").with_subscription(leg(
            store,
            TestFlow::supported("vendor").with_subscription(SubscriptionEligibility::Unknown),
            "vendor",
        )),
    );

    assert!(credential_broker
        .resolve("vendor", AuthSignal::default())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn secure_store_resolves_below_api_key_and_environment() {
    let key_store = InMemoryKeyStore::new();
    key_store
        .set("rightkit-agent-test", "openai", "keychain-secret")
        .unwrap();
    let mut credential_broker = broker(key_store, []);
    credential_broker
        .register(ProviderCredentialConfig::new("openai").with_secure_store_key("openai"));

    let resolution = credential_broker
        .resolve("openai", AuthSignal::default())
        .await
        .unwrap()
        .expect("secure store must resolve");
    assert_eq!(resolution.source, CredentialSourceKind::SecureStore);
    assert_eq!(resolution.auth.api_key.as_deref(), Some("keychain-secret"));
}

#[tokio::test]
async fn command_resolves_last_before_extension_and_never_logs_the_command_text() {
    struct EchoCommand;
    impl CommandCredentialResolver for EchoCommand {
        fn resolve<'a>(&'a self, command: &'a str) -> BoxFuture<'a, Result<String, AuthError>> {
            let command = command.to_string();
            Box::pin(async move { Ok(format!("resolved:{command}")) })
        }
    }

    let mut credential_broker =
        broker(InMemoryKeyStore::new(), []).with_command_resolver(Arc::new(EchoCommand));
    credential_broker
        .register(ProviderCredentialConfig::new("custom").with_command("op read secret-ref"));

    let resolution = credential_broker
        .resolve("custom", AuthSignal::default())
        .await
        .unwrap()
        .expect("command must resolve");
    assert_eq!(resolution.source, CredentialSourceKind::Command);
    assert_eq!(
        resolution.auth.api_key.as_deref(),
        Some("resolved:op read secret-ref")
    );
    // Label is redacted, not the resolved secret or the raw command.
    assert_eq!(resolution.label.as_deref(), Some(REDACTED));
    let rendered = format!("{resolution:?}");
    assert!(!rendered.contains("resolved:op read secret-ref"));
}

#[tokio::test]
async fn command_source_without_a_wired_resolver_errors_instead_of_silently_skipping() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(ProviderCredentialConfig::new("custom").with_command("op read x"));

    let error = credential_broker
        .resolve("custom", AuthSignal::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::Provider);
}

#[tokio::test]
async fn extension_resolves_last() {
    struct AlwaysExtension;
    impl ExtensionCredentialResolver for AlwaysExtension {
        fn resolve<'a>(
            &'a self,
            _provider_id: &'a str,
        ) -> BoxFuture<'a, Result<Option<ModelAuth>, AuthError>> {
            Box::pin(async move { Ok(Some(ModelAuth::api_key("extension-secret"))) })
        }
    }

    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("custom").with_extension(Arc::new(AlwaysExtension)),
    );

    let resolution = credential_broker
        .resolve("custom", AuthSignal::default())
        .await
        .unwrap()
        .expect("extension must resolve");
    assert_eq!(resolution.source, CredentialSourceKind::Extension);
}

#[tokio::test]
async fn resolving_an_unregistered_provider_errors() {
    let credential_broker = broker(InMemoryKeyStore::new(), []);
    let error = credential_broker
        .resolve("nope", AuthSignal::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::Provider);
}

#[tokio::test]
async fn unconfigured_provider_resolves_unauthenticated_not_an_error() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(ProviderCredentialConfig::new("bare"));

    assert!(credential_broker
        .resolve("bare", AuthSignal::default())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn status_reports_subscription_auth_state_without_credential_bytes() {
    let store = store_with("anthropic", valid_tokens("oauth-access"));
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            store,
            TestFlow::supported("Anthropic"),
            "anthropic",
        )),
    );

    let record = credential_broker
        .status("anthropic", AuthSignal::default())
        .await
        .unwrap();
    assert!(record.configured);
    assert_eq!(
        record.source,
        Some(CredentialSourceKind::SupportedSubscriptionOAuth)
    );
    assert!(matches!(
        record.subscription_auth_state,
        Some(AuthState::Ready { .. })
    ));
    assert!(record.available_model_ids.is_empty());
    let rendered = serde_json::to_string(&record).unwrap();
    assert!(!rendered.contains("oauth-access"));
    assert!(!rendered.contains("refresh-token"));
}

#[tokio::test]
async fn status_of_an_expired_stored_sign_in_does_not_refresh_it() {
    // Status inspects the store only: no refresh (network) happens.
    let store = store_with(
        "anthropic",
        expired_tokens("old-access", Some("refresh-token")),
    );
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            store,
            TestFlow::supported("Anthropic"),
            "anthropic",
        )),
    );

    let record = credential_broker
        .status("anthropic", AuthSignal::default())
        .await
        .unwrap();
    assert!(record.configured);
    assert_eq!(record.subscription_auth_state, Some(AuthState::Expired));
}

#[tokio::test]
async fn list_status_enumerates_every_registered_provider_sorted_by_id() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), [("OPENAI_API_KEY", "env-key")]);
    credential_broker.register(ProviderCredentialConfig::new("zeta"));
    credential_broker
        .register(ProviderCredentialConfig::new("alpha").with_env_vars(["OPENAI_API_KEY"]));

    let records = credential_broker
        .list_status(AuthSignal::default())
        .await
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].provider_id, "alpha");
    assert!(records[0].configured);
    assert_eq!(records[1].provider_id, "zeta");
    assert!(!records[1].configured);
}

#[tokio::test]
async fn list_status_reports_a_command_source_without_running_it() {
    struct CountingCommand(Arc<std::sync::atomic::AtomicUsize>);

    impl CommandCredentialResolver for CountingCommand {
        fn resolve<'a>(&'a self, command: &'a str) -> BoxFuture<'a, Result<String, AuthError>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let command = command.to_string();
            Box::pin(async move { Ok(format!("resolved:{command}")) })
        }
    }

    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut credential_broker = broker(InMemoryKeyStore::new(), [])
        .with_command_resolver(Arc::new(CountingCommand(runs.clone())));
    credential_broker.register(ProviderCredentialConfig::new("custom").with_command("op read x"));

    let records = credential_broker
        .list_status(AuthSignal::default())
        .await
        .unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert!(records[0].configured);
    assert_eq!(records[0].source, Some(CredentialSourceKind::Command));
}

#[tokio::test]
async fn replace_secure_store_key_then_resolve_picks_up_the_new_value() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker
        .register(ProviderCredentialConfig::new("openai").with_secure_store_key("openai"));

    credential_broker
        .replace_secure_store_key("openai", "new-secret")
        .unwrap();
    let resolution = credential_broker
        .resolve("openai", AuthSignal::default())
        .await
        .unwrap()
        .expect("secure store must resolve after replacement");
    assert_eq!(resolution.auth.api_key.as_deref(), Some("new-secret"));

    // Replacing again overwrites rather than erroring on a duplicate.
    credential_broker
        .replace_secure_store_key("openai", "newer-secret")
        .unwrap();
    let resolution = credential_broker
        .resolve("openai", AuthSignal::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolution.auth.api_key.as_deref(), Some("newer-secret"));
}

#[tokio::test]
async fn replacing_a_key_for_a_provider_without_a_key_name_is_refused() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(ProviderCredentialConfig::new("openai"));

    let error = credential_broker
        .replace_secure_store_key("openai", "new-secret")
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::Provider);
    assert!(credential_broker
        .resolve("openai", AuthSignal::default())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_failed_resolve_on_a_signed_out_subscription_sets_no_auth_state() {
    let empty = Arc::new(MemoryTokenStore::new());
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic")
            .with_subscription(leg(empty, TestFlow::supported("Anthropic"), "anthropic"))
            .with_command("op read x"),
    );

    assert!(credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .is_err());
    assert!(credential_broker.auth_state("anthropic").is_none());
}

#[tokio::test]
async fn logout_deletes_subscription_and_secure_store_entries_idempotently() {
    let store = store_with("anthropic", valid_tokens("oauth-access"));
    let key_store = InMemoryKeyStore::new();
    key_store
        .set("rightkit-agent-test", "anthropic", "keychain-secret")
        .unwrap();
    let mut credential_broker = broker(key_store, []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic")
            .with_subscription(leg(
                store.clone(),
                TestFlow::supported("Anthropic"),
                "anthropic",
            ))
            .with_secure_store_key("anthropic"),
    );

    credential_broker
        .logout("anthropic", AuthSignal::default())
        .await
        .unwrap();
    assert!(credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap()
        .is_none());
    assert!(store.load("anthropic").unwrap().is_none());
    assert!(matches!(
        credential_broker.auth_state("anthropic"),
        Some(AuthState::SignedOut)
    ));

    // Logging out again is idempotent, not an error.
    credential_broker
        .logout("anthropic", AuthSignal::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn logout_of_an_unregistered_provider_errors() {
    let credential_broker = broker(InMemoryKeyStore::new(), []);
    let error = credential_broker
        .logout("nope", AuthSignal::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::Provider);
}

#[tokio::test]
async fn login_transitions_signed_out_through_authenticating_to_ready() {
    // Typed auth-state transition: SignedOut -> Authenticating -> Ready.
    let seen = Arc::new(AtomicBool::new(false));
    let cell: Arc<OnceLock<Arc<CredentialBroker>>> = Arc::new(OnceLock::new());
    let mut flow =
        TestFlow::supported("anthropic").with_login_script(vec![Ok(valid_tokens("fresh-access"))]);
    flow.saw_authenticating = Some(seen.clone());
    flow.broker = Some(cell.clone());

    let store = Arc::new(MemoryTokenStore::new());
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            store.clone(),
            flow,
            "anthropic",
        )),
    );
    let credential_broker = Arc::new(credential_broker);
    assert!(cell.set(credential_broker.clone()).is_ok());
    // No login has run yet: no explicit state was ever set.
    assert_eq!(credential_broker.auth_state("anthropic"), None);

    let outcome = credential_broker
        .login("anthropic", &NoopInteraction)
        .await
        .unwrap();
    assert!(matches!(outcome, AuthState::Ready { .. }));
    assert!(
        seen.load(Ordering::SeqCst),
        "auth state must be Authenticating while the flow's login runs"
    );
    assert!(matches!(
        credential_broker.auth_state("anthropic"),
        Some(AuthState::Ready { .. })
    ));
    // Login ends with `Resolver::save`: the tokens are stored and resolve.
    assert_eq!(
        store.load("anthropic").unwrap().unwrap().access_token(),
        "fresh-access"
    );
    let resolution = credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolution.auth.api_key.as_deref(), Some("fresh-access"));
}

#[tokio::test]
async fn login_failure_transitions_to_refresh_failed() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            Arc::new(MemoryTokenStore::new()),
            TestFlow::supported("anthropic"),
            "anthropic",
        )),
    );

    // The scripted flow's login is unscripted -> errors ("login not scripted").
    let error = credential_broker
        .login("anthropic", &NoopInteraction)
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::OAuth);
    assert!(matches!(
        credential_broker.auth_state("anthropic"),
        Some(AuthState::RefreshFailed { .. })
    ));
}

#[tokio::test]
async fn login_for_an_ineligible_provider_is_refused() {
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("vendor").with_subscription(leg(
            Arc::new(MemoryTokenStore::new()),
            TestFlow::supported("vendor").with_subscription(SubscriptionEligibility::Unknown),
            "vendor",
        )),
    );
    let error = credential_broker
        .login("vendor", &NoopInteraction)
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::Provider);
}

#[tokio::test]
async fn dead_grant_transitions_to_revoked_not_refresh_failed() {
    // A stored sign-in that expired with no refresh token (the shape of a grant the
    // provider rejected: the resolver deletes it) is Revoked, distinct from a transient
    // RefreshFailed that a later retry might recover from.
    let store = store_with("anthropic", expired_tokens("expired-access", None));
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            store.clone(),
            TestFlow::supported("anthropic"),
            "anthropic",
        )),
    );

    let error = credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::OAuth);
    assert!(matches!(
        credential_broker.auth_state("anthropic"),
        Some(AuthState::Revoked)
    ));
    assert!(
        store.load("anthropic").unwrap().is_none(),
        "the resolver deletes a dead sign-in"
    );
    // Next resolve: signed out, no longer an error.
    assert!(credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn refresh_transient_failure_stays_refresh_failed_and_keeps_the_sign_in() {
    let store = store_with(
        "anthropic",
        expired_tokens("expired-access", Some("refresh-token")),
    );
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            store.clone(),
            TestFlow::supported("anthropic"),
            "anthropic",
        )),
    );

    let error = credential_broker
        .resolve("anthropic", AuthSignal::default())
        .await
        .unwrap_err();
    assert_eq!(error.code, AuthErrorCode::OAuth);
    assert!(!is_revocation(&error), "{error}");
    assert!(matches!(
        credential_broker.auth_state("anthropic"),
        Some(AuthState::RefreshFailed { .. })
    ));
    assert!(
        store.load("anthropic").unwrap().is_some(),
        "a transport failure must not sign the user out"
    );
    assert!(!error.message.contains("refresh-token"));
}

#[tokio::test]
async fn login_derives_an_account_fingerprint_that_never_contains_credential_bytes() {
    let flow = TestFlow::supported("anthropic").with_login_script(vec![Ok(tokens(
        "access-secret-bytes",
        Some("refresh-secret-bytes"),
        Duration::from_secs(3600),
        Duration::ZERO,
    ))]);
    let mut credential_broker = broker(InMemoryKeyStore::new(), []);
    credential_broker.register(
        ProviderCredentialConfig::new("anthropic").with_subscription(leg(
            Arc::new(MemoryTokenStore::new()),
            flow,
            "anthropic",
        )),
    );

    credential_broker
        .login("anthropic", &NoopInteraction)
        .await
        .unwrap();

    let record = credential_broker
        .status("anthropic", AuthSignal::default())
        .await
        .unwrap();
    let fingerprint = record
        .account_fingerprint
        .clone()
        .expect("a stored sign-in has a fingerprint");
    assert_eq!(fingerprint.len(), 16);
    assert!(!fingerprint.contains("access-secret-bytes"));
    assert!(!fingerprint.contains("refresh-secret-bytes"));
    let rendered = serde_json::to_string(&record).unwrap();
    assert!(!rendered.contains("access-secret-bytes"));
    assert!(!rendered.contains("refresh-secret-bytes"));
}

#[test]
fn is_revocation_detects_invalid_grant_and_401_403_not_generic_failures() {
    assert!(is_revocation(&AuthError::oauth(
        "OAuth refresh failed for anthropic: invalid_grant"
    )));
    assert!(is_revocation(&AuthError::oauth(
        "HTTP request failed. status=401; url=ignored; body=unauthorized"
    )));
    assert!(is_revocation(&AuthError::oauth(
        "HTTP request failed. status=403; url=ignored; body=forbidden"
    )));
    assert!(is_revocation(&AuthError::oauth(
        "OAuth refresh failed for openai: OAuth provider error invalid_client (HTTP 401)"
    )));
    assert!(!is_revocation(&AuthError::oauth(
        "OAuth refresh failed for anthropic: network timeout"
    )));
    assert!(!is_revocation(&AuthError::oauth(
        "HTTP request failed. status=500; url=ignored; body=server error"
    )));
    assert!(!is_revocation(&AuthError::oauth(
        "OAuth refresh failed for openai: OAuth provider error server_error (HTTP 500)"
    )));
}

#[test]
fn precedence_order_matches_the_canon_row() {
    assert_eq!(
        CredentialSourceKind::PRECEDENCE,
        [
            CredentialSourceKind::SupportedSubscriptionOAuth,
            CredentialSourceKind::ApiKey,
            CredentialSourceKind::Environment,
            CredentialSourceKind::SecureStore,
            CredentialSourceKind::Command,
            CredentialSourceKind::Extension,
        ]
    );
}

#[tokio::test]
async fn an_unreadable_store_is_flagged_not_read_as_signed_out() {
    let mut credential_broker = broker(UnreadableKeyStore, []);
    credential_broker
        .register(ProviderCredentialConfig::new("openai").with_secure_store_key("openai"));

    let record = credential_broker
        .status("openai", AuthSignal::default())
        .await
        .unwrap();
    assert!(!record.configured);
    assert_eq!(record.store_unreadable, Some(true));
}
