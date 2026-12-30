use super::*;
use crate::error::{Error, Result};
use crate::vault::ItemMeta;
use std::collections::BTreeMap;
use std::time::Instant;

fn item(id: &str, title: &str) -> ItemSummary {
    ItemSummary {
        id: id.to_string(),
        collection: "col_home".to_string(),
        kind: ItemKind::Login,
        title: title.to_string(),
        username: None,
        origins: Vec::new(),
        fields: BTreeMap::new(),
        secret_fields: Vec::new(),
        meta: ItemMeta::default(),
        revision: 1,
        updated_at: 100,
    }
}

fn text(words: &str) -> Query {
    Query {
        text: words.to_string(),
        ..Query::default()
    }
}

fn ids(items: &[ItemSummary], hits: &[Hit]) -> Result<Vec<String>> {
    hits.iter()
        .map(|h| {
            items
                .get(h.index)
                .map(|i| i.id.clone())
                .ok_or(Error::Unknown("hit"))
        })
        .collect()
}

fn search_text(items: &[ItemSummary], words: &str) -> Result<Vec<String>> {
    ids(items, &search(items, &text(words)))
}

#[test]
fn fold_spells_the_letters_nfkd_leaves_alone() -> Result<()> {
    assert_eq!(fold("Crème Brûlée"), "creme brulee");
    assert_eq!(fold("Straße ẞ"), "strasse ss");
    assert_eq!(fold("ØRESUND Ærø Łódź ı"), "oresund aero lodz i");
    assert_eq!(fold("İstanbul"), "istanbul");
    assert_eq!(fold("ＡＢＣ ﬁ"), "abc fi");
    Ok(())
}

#[test]
fn accents_match_plain_and_accented_words() -> Result<()> {
    let items = vec![item("a", "Café Crème")];
    assert_eq!(search_text(&items, "cafe")?, vec!["a"]);
    assert_eq!(search_text(&items, "CRÈME")?, vec!["a"]);
    assert_eq!(search_text(&items, "café")?, vec!["a"]);
    assert!(search_text(&items, "cafeteria")?.is_empty());
    Ok(())
}

#[test]
fn title_prefix_outranks_word_start_outranks_substring() -> Result<()> {
    let items = vec![
        item("a", "Digital Wallet"),
        item("b", "My GitHub"),
        item("c", "GitLab"),
    ];
    let hits = search(&items, &text("git"));
    assert_eq!(ids(&items, &hits)?, vec!["c", "b", "a"]);
    assert_eq!(hits.first().map(|h| h.score), Some(TITLE_PREFIX));
    assert_eq!(hits.get(1).map(|h| h.score), Some(TITLE_START));
    assert_eq!(hits.get(2).map(|h| h.score), Some(TITLE_WITHIN));
    Ok(())
}

#[test]
fn every_word_must_be_found() -> Result<()> {
    let mut login = item("a", "GitHub");
    login.username = Some("ada".to_string());
    let items = vec![login];
    assert_eq!(search_text(&items, "github ada")?, vec!["a"]);
    assert!(search_text(&items, "github bob")?.is_empty());
    Ok(())
}

#[test]
fn username_outranks_a_field_value() -> Result<()> {
    let mut note = item("a", "Notes");
    note.fields
        .insert("contact".to_string(), "ada lovelace".to_string());
    let mut account = item("b", "Mail");
    account.username = Some("ada".to_string());
    let items = vec![note, account];
    assert_eq!(search_text(&items, "ada")?, vec!["b", "a"]);
    Ok(())
}

#[test]
fn host_tag_and_folder_words_are_searched() -> Result<()> {
    let mut site = item("a", "Login");
    site.origins = vec!["https://github.com".to_string()];
    let mut tagged = item("b", "Trip");
    tagged.meta.tags = vec!["Travel".to_string()];
    let mut filed = item("c", "Plan");
    filed.meta.folder = Some("Work/Projects".to_string());
    let items = vec![site, tagged, filed];
    let hits = search(&items, &text("github"));
    assert_eq!(hits.first().map(|h| h.score), Some(HOST_START));
    let tag_hits = search(&items, &text("travel"));
    assert_eq!(tag_hits.first().map(|h| h.score), Some(TAG_START));
    assert_eq!(search_text(&items, "travel")?, vec!["b"]);
    assert_eq!(search_text(&items, "projects")?, vec!["c"]);
    Ok(())
}

#[test]
fn one_edit_matches_only_words_of_four_letters_or_more() -> Result<()> {
    let items = vec![item("a", "GitHub"), item("b", "Cats"), item("c", "Cat")];
    assert_eq!(search_text(&items, "githb")?, vec!["a"]);
    assert_eq!(search_text(&items, "cets")?, vec!["b"]);
    assert!(search_text(&items, "bat")?.is_empty());
    assert!(search_text(&items, "gatexyz")?.is_empty());
    let numbered = vec![item("d", "Room 4241")];
    assert!(search_text(&numbered, "4242")?.is_empty());
    Ok(())
}

#[test]
fn a_folder_filter_keeps_the_folder_and_what_is_below_it() -> Result<()> {
    let mut projects = item("a", "Roadmap");
    projects.meta.folder = Some("Work/Projects".to_string());
    let mut working = item("b", "Shifts");
    working.meta.folder = Some("Working".to_string());
    let loose = item("c", "Loose");
    let items = vec![projects, working, loose];
    let in_folder = |folder: &str| -> Result<Vec<String>> {
        let query = Query {
            folder: Some(folder.to_string()),
            ..Query::default()
        };
        ids(&items, &search(&items, &query))
    };
    assert_eq!(in_folder("Work")?, vec!["a"]);
    assert_eq!(in_folder("work/projects/")?, vec!["a"]);
    assert_eq!(in_folder("Working")?, vec!["b"]);
    assert!(in_folder("Wor")?.is_empty());
    Ok(())
}

#[test]
fn every_tag_must_be_on_the_item() -> Result<()> {
    let mut both = item("a", "One");
    both.meta.tags = vec!["Travel".to_string(), "Bank".to_string()];
    let mut one = item("b", "Two");
    one.meta.tags = vec!["travel".to_string()];
    let items = vec![both, one];
    let with_tags = |tags: &[&str]| -> Result<Vec<String>> {
        let query = Query {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Query::default()
        };
        ids(&items, &search(&items, &query))
    };
    assert_eq!(with_tags(&["travel", "bank"])?, vec!["a"]);
    assert_eq!(with_tags(&["TRAVEL"])?, vec!["a", "b"]);
    assert!(with_tags(&["bank", "gym"])?.is_empty());
    Ok(())
}

#[test]
fn kind_collection_favorite_and_template_filters_combine() -> Result<()> {
    let mut a = item("a", "Home login");
    a.meta.favorite = true;
    let mut b = item("b", "Bank");
    b.kind = ItemKind::Card;
    b.collection = "col_work".to_string();
    b.meta.template = Some("bank_account".to_string());
    let mut c = item("c", "Work login");
    c.collection = "col_work".to_string();
    let items = vec![a, b, c];
    let run = |query: Query| -> Result<Vec<String>> { ids(&items, &search(&items, &query)) };
    assert_eq!(
        run(Query {
            kinds: vec![ItemKind::Card],
            ..Query::default()
        })?,
        vec!["b"]
    );
    assert_eq!(
        run(Query {
            collection: Some("col_work".to_string()),
            ..Query::default()
        })?,
        vec!["b", "c"]
    );
    assert_eq!(
        run(Query {
            favorites_only: true,
            ..Query::default()
        })?,
        vec!["a"]
    );
    assert_eq!(
        run(Query {
            templates: vec!["bank_account".to_string()],
            ..Query::default()
        })?,
        vec!["b"]
    );
    assert_eq!(
        run(Query {
            collection: Some("col_work".to_string()),
            kinds: vec![ItemKind::Login],
            ..Query::default()
        })?,
        vec!["c"]
    );
    Ok(())
}

#[test]
fn title_sort_is_folded_natural_then_id() -> Result<()> {
    let items = vec![
        item("z1", "Item 10"),
        item("y2", "item 2"),
        item("x3", "Item 1"),
        item("w4", "Item 2"),
    ];
    let query = Query {
        sort: Sort::Title,
        ..Query::default()
    };
    assert_eq!(
        ids(&items, &search(&items, &query))?,
        vec!["x3", "w4", "y2", "z1"]
    );
    Ok(())
}

#[test]
fn updated_and_revision_sorts_put_the_newest_first() -> Result<()> {
    let mut a = item("a", "A");
    a.updated_at = 5;
    a.revision = 2;
    let mut b = item("b", "B");
    b.updated_at = 9;
    b.revision = 1;
    let mut c = item("c", "C");
    c.updated_at = 9;
    c.revision = 3;
    let items = vec![a, b, c];
    let sorted = |sort: Sort| -> Result<Vec<String>> {
        let query = Query {
            sort,
            ..Query::default()
        };
        ids(&items, &search(&items, &query))
    };
    assert_eq!(sorted(Sort::Updated)?, vec!["b", "c", "a"]);
    assert_eq!(sorted(Sort::Revision)?, vec!["c", "a", "b"]);
    Ok(())
}

#[test]
fn empty_text_lists_everything_in_title_order() -> Result<()> {
    let items = vec![item("a", "bravo"), item("b", "Alpha"), item("c", "charlie")];
    for words in ["", "   ", "--"] {
        let hits = search(&items, &text(words));
        assert_eq!(ids(&items, &hits)?, vec!["b", "a", "c"]);
        assert!(hits.iter().all(|h| h.score == 0));
    }
    Ok(())
}

#[test]
fn the_limit_defaults_to_200_and_zero_returns_nothing() -> Result<()> {
    let items: Vec<ItemSummary> = (0..250)
        .map(|i| item(&format!("i{i:03}"), &format!("Entry {i:03}")))
        .collect();
    assert_eq!(search(&items, &Query::default()).len(), DEFAULT_LIMIT);
    let none = Query {
        limit: 0,
        ..Query::default()
    };
    assert!(search(&items, &none).is_empty());
    Ok(())
}

#[test]
fn the_limit_is_capped_at_ten_thousand() -> Result<()> {
    let items: Vec<ItemSummary> = (0..=MAX_LIMIT)
        .map(|i| item(&format!("i{i}"), "Entry"))
        .collect();
    let query = Query {
        limit: usize::MAX,
        ..Query::default()
    };
    assert_eq!(search(&items, &query).len(), MAX_LIMIT);
    Ok(())
}

#[test]
fn a_query_reads_with_defaults_and_refuses_unknown_fields() -> Result<()> {
    let parsed =
        |json: &str| serde_json::from_str::<Query>(json).map_err(|_| Error::Format("query"));
    assert_eq!(parsed("{}")?, Query::default());
    let query = parsed(r#"{"text":"git","kinds":["login"],"sort":"updated","limit":5}"#)?;
    assert_eq!(query.sort, Sort::Updated);
    assert_eq!(query.kinds, vec![ItemKind::Login]);
    assert_eq!(query.limit, 5);
    assert!(parsed(r#"{"sort":"bogus"}"#).is_err());
    assert!(parsed(r#"{"txt":"git"}"#).is_err());
    Ok(())
}

#[test]
fn ten_thousand_items_search_in_under_two_seconds() -> Result<()> {
    let items: Vec<ItemSummary> = (0..10_000)
        .map(|i| {
            let mut entry = item(&format!("item_{i:05}"), &format!("Service {i} account"));
            entry.username = Some(format!("user{}@example.test", i % 97));
            entry.origins = vec![format!("https://site{}.example.test", i % 500)];
            entry.meta.tags = vec![format!("group {}", i % 40)];
            entry.meta.folder = Some(format!("Folder {}/Sub", i % 25));
            entry
                .fields
                .insert("notes".to_string(), format!("note number {i}"));
            entry
        })
        .collect();
    let started = Instant::now();
    let exact = search(&items, &text("service 4242 account"));
    let all = search(
        &items,
        &Query {
            sort: Sort::Title,
            ..Query::default()
        },
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "two searches over 10,000 items took {elapsed:?}"
    );
    assert_eq!(ids(&items, &exact)?, vec!["item_04242"]);
    assert_eq!(all.len(), DEFAULT_LIMIT);
    assert_eq!(
        ids(&items, &all)?.first().map(String::as_str),
        Some("item_00000")
    );
    Ok(())
}
