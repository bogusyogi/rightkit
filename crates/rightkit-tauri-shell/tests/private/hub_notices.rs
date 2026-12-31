use super::*;

const NOTICES: HubNotices = HubNotices {
    prefix: "dev.example",
    sections: &["one", "two"],
    window: "main",
    section_event: "section",
    state_event: "state",
    show: |_, _| {},
    restart: || {},
    carry_on: CarryOn(|_, _| {}),
    post: |_| {},
    spawn: |_, _| {},
};

fn names(list: Vec<(String, Notice)>) -> Vec<String> {
    list.into_iter().map(|(name, _)| name).collect()
}

#[test]
fn every_name_the_companion_posts_is_watched_under_the_prefix() {
    assert_eq!(
        names(NOTICES.darwin_names()),
        [
            "dev.example.hub.show.one",
            "dev.example.hub.show.two",
            "dev.example.notch.state",
            "dev.example.hub.membrane.restart",
            "dev.example.hub.select.one",
            "dev.example.hub.select.two",
        ]
    );
    assert_eq!(
        NOTICES.section_names()[..2],
        [
            ("dev.example.hub.show.one".to_string(), Notice::Show("one")),
            (
                "dev.example.hub.select.one".to_string(),
                Notice::Select("one")
            ),
        ]
    );
}
