use super::*;
use std::time::Duration;

#[test]
fn only_routed_links_of_the_scheme_are_queued() {
    let links = OpenedLinks {
        scheme: "demo",
        routes: &[Route {
            kind: "recipes",
            id: deep_link::is_slug,
            id_rule: "is not a valid slug",
        }],
        event: "opened",
        queue: Mutex::new(OpenedUrlQueue::new(4, Duration::from_secs(60))),
    };
    let accepted = links.accept(
        [
            "--flag",
            "other://recipes/tea",
            "demo://unknown/tea",
            "demo://recipes/tea",
        ]
        .map(String::from),
    );
    assert_eq!(accepted, ["demo://recipes/tea"]);
    assert_eq!(links.take(), accepted);
    assert!(links.take().is_empty());
}
