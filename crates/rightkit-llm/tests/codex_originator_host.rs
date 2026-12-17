use std::sync::Arc;

use rightkit_llm::agent_providers::subscription_auth::{
    HttpFormPoster, OpenAICodexOAuth, SubscriptionLogin,
};

const TOKEN_WITH_ACCOUNT: &str = "e30.eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjdC10ZXN0In19.sig";

#[test]
fn a_host_that_names_itself_signs_in_under_its_own_name() {
    assert_eq!(rightkit_llm::agent_providers::codex_originator(), None);
    assert!(rightkit_llm::agent_providers::set_codex_originator(
        "coderight"
    ));
    assert_eq!(
        rightkit_llm::agent_providers::codex_originator(),
        Some("coderight")
    );
    let auth = OpenAICodexOAuth::new(Arc::new(HttpFormPoster::default()))
        .to_auth(TOKEN_WITH_ACCOUNT)
        .expect("credential");
    let headers = auth.headers.expect("headers");
    assert_eq!(
        headers.get("originator").map(String::as_str),
        Some("coderight")
    );
}
