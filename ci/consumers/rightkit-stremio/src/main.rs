use std::time::Duration;

use rightkit_stremio::{
    adoptable, classify_stream, configure_page, inspect_addon, parse_transport_url, resolve,
    take_offer, Account, AccountKeeper, Candidate, Candidates, Storage, Web, WebLimits,
};
use serde_json::json;
use url::Url;

fn main() {
    assert!(parse_transport_url("https://a.example/manifest.json").is_ok());
    for refused in [
        "http://a.example/manifest.json",
        "https://u:p@a.example/manifest.json",
        "https://a.example/other.json",
    ] {
        assert!(parse_transport_url(refused).is_err(), "{refused}");
    }
    let collection = [
        "http://127.0.0.1/manifest.json",
        "https://a.example/manifest.json",
    ]
    .map(|raw| Url::parse(raw).expect("url"))
    .to_vec();
    assert_eq!(adoptable(collection, 10, |url| url).len(), 1);

    for url in [
        "http://127.0.0.1/x",
        "http://192.168.1.1/x",
        "https://[::1]/x",
    ] {
        let candidate = classify_stream(&json!({ "url": url }));
        assert!(matches!(candidate, Candidate::Unsupported { .. }), "{url}");
        assert!(resolve(&candidate).is_err(), "{url}");
    }
    let torrent = classify_stream(&json!({
        "infoHash": "abcdef0123456789abcdef0123456789abcdef01",
        "sources": ["tracker:udp://10.0.0.1:80", "tracker:https://tracker.example/announce"],
    }));
    assert!(matches!(
        torrent,
        Candidate::Torrent { trackers, .. } if trackers == ["https://tracker.example/announce"]
    ));

    let addon = Url::parse("https://a.example/manifest.json").expect("url");
    let mut table = Candidates::default();
    let (id, view) = table
        .list(
            "Add-on",
            &addon,
            json!({ "url": "https://cdn.example/secret-token/a.mkv" }),
        )
        .expect("listed");
    assert!(!view.to_string().contains("secret-token"));
    assert!(table.get(&id).is_ok());
    assert!(table.get("missing").is_err());

    let web = Web::new(
        "rightkit-stremio-consumer",
        WebLimits {
            max_body_bytes: 1 << 20,
            max_redirects: 3,
            request_timeout: Duration::from_secs(5),
        },
    );
    let refused = inspect_addon(&web, "http://a.example/manifest.json").expect_err("not https");
    assert_eq!(refused.code, "invalid_addon_url");
    let page = configure_page("https://a.example/manifest.json").expect("page");
    assert_eq!(page.as_str(), "https://a.example/configure");
    let mut host = Some("a.example".to_owned());
    let link = Url::parse("stremio://a.example/x/manifest.json").expect("url");
    assert!(take_offer(&mut host, &link).is_some());
    assert!(take_offer(&mut host, &link).is_none());
    let dir = std::env::temp_dir().join(format!("rk-stremio-consumer-{}", std::process::id()));
    let storage = Storage::open(dir.clone()).expect("storage");
    storage.set("record", Some(&7u32)).expect("write");
    assert_eq!(storage.get::<u32>("record").expect("read"), Some(7));
    storage.set::<u32>("record", None).expect("remove");
    assert_eq!(storage.get::<u32>("record").expect("read"), None);

    let accounts = AccountKeeper::open(storage, "account", None, "session").expect("keeper");
    assert!(accounts.current().is_none());
    // Without a key store a sign-in lasts this run.
    let account = accounts
        .sign_in(|| Ok(Account::new("key", "a@example.org")))
        .expect("signed in");
    assert!(account.session_only());
    accounts.sign_out().expect("signed out");
    std::fs::remove_dir_all(dir).expect("clean up");
}
