
use super::*;

const CHATGPT: &str = "https://chatgpt.com/backend-api/codex";

fn originators(headers: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("originator"))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

fn supplied_borrowed_names() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("originator".to_string(), "pi".to_string()),
        ("Originator".to_string(), "pi".to_string()),
        ("ORIGINATOR".to_string(), "opencode".to_string()),
        ("x-other".to_string(), "kept".to_string()),
    ])
}

#[test]
fn chatgpt_requests_carry_no_borrowed_originator_without_a_setter_call() {
    let client = OpenAiCompatClient::new("key", "gpt-5", CHATGPT);
    assert!(originators(&client.public_headers).is_empty());
}

#[test]
fn a_direct_chatgpt_client_drops_every_supplied_originator_without_a_setter_call() {
    let client =
        OpenAiCompatClient::new_direct("gpt-5", CHATGPT, None, supplied_borrowed_names(), &[]);
    assert!(originators(&client.public_headers).is_empty());
    assert_eq!(
        client.public_headers.get("x-other").map(String::as_str),
        Some("kept")
    );
}

#[test]
fn a_direct_chatgpt_client_never_sends_an_originator_as_its_auth_header() {
    for name in ["originator", "Originator", "ORIGINATOR"] {
        let client = OpenAiCompatClient::new_direct(
            "gpt-5",
            CHATGPT,
            Some((name.to_string(), "pi".to_string())),
            BTreeMap::new(),
            &[],
        );
        assert_eq!(client.direct_auth_header, None);
        assert!(originators(&client.public_headers).is_empty());
    }
}

#[test]
fn a_direct_client_elsewhere_keeps_its_auth_header() {
    let client = OpenAiCompatClient::new_direct(
        "gpt-5",
        "https://api.example.com/v1",
        Some(("x-custom-key".to_string(), "secret".to_string())),
        BTreeMap::new(),
        &[],
    );
    assert_eq!(
        client.direct_auth_header,
        Some(("x-custom-key".to_string(), "secret".to_string()))
    );
}

#[test]
fn the_hosts_own_name_replaces_every_supplied_originator() {
    let mut headers = supplied_borrowed_names();
    apply_codex_identity(CHATGPT, &mut headers, Some("coderight"));
    assert_eq!(originators(&headers), vec![("originator", "coderight")]);
    assert_eq!(headers.get("x-other").map(String::as_str), Some("kept"));
}

#[test]
fn other_hosts_keep_their_headers_untouched() {
    let mut headers = supplied_borrowed_names();
    apply_codex_identity("https://api.openai.com/v1", &mut headers, Some("coderight"));
    assert_eq!(headers, supplied_borrowed_names());
}
