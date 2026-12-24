use rightkit_reddit_reader::protocol::RedditThread;
use rightkit_reddit_reader::{Fail, Reader, ReaderConfig, ReaderPort};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::ChannelLookup;
use serde_json::json;

struct Host;

impl ChannelLookup for Host {
    fn channel_known(
        &self,
        venture: &str,
        _channel: &str,
        _account: Option<&str>,
    ) -> Result<bool, Fail> {
        Ok(venture == "known")
    }
}

impl ReaderPort for Host {
    fn base_url(&self, _platform: &str, _given: Option<&str>) -> Result<String, Fail> {
        Err(("no_endpoint", "this host sends nothing".to_string()))
    }

    fn store_threads(&self, _scope: &Scope, threads: &[RedditThread]) -> Result<i64, Fail> {
        Ok(threads.len() as i64)
    }

    fn list_threads(&self, _scope: &Scope) -> Result<Vec<RedditThread>, Fail> {
        Ok(Vec::new())
    }
}

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let host = Host;
    let reader = Reader::new(
        &host,
        ReaderConfig {
            platform: "reddit_reader",
            user_agent: "rightkit-consumer",
        },
    );
    let known = json!({ "venture": "known", "channel": "c", "account": "a" });
    let foreign = json!({ "venture": "other", "channel": "c", "account": "a" });
    let now = "2026-12-24T00:00:00Z";
    check(
        "a fetch without a clock is refused",
        matches!(
            reader.fetch(json!({ "scope": known, "subreddit": "rust" })),
            Err(("bad_input", _))
        ),
    );
    check(
        "a fetch for an unknown channel is refused",
        matches!(
            reader.fetch(json!({ "scope": foreign, "subreddit": "rust", "now": now })),
            Err(("foreign_scope", _))
        ),
    );
    check(
        "the host's endpoint refusal stops the fetch",
        matches!(
            reader.fetch(json!({ "scope": known, "subreddit": "rust", "now": now })),
            Err(("no_endpoint", _))
        ),
    );
    check(
        "an empty store lists no threads",
        matches!(
            reader.list(json!({ "scope": known })),
            Ok(value) if value["threads"] == json!([])
        ),
    );
}
