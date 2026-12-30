//! The one list of the vault screen: type tabs with their counts, a folder, a search, newest first. What matches and
//! how it is counted is decided here; the page draws the answer.
#![deny(unsafe_code)]

use rightkit_password_vault::{ItemKind, ItemSummary};
use serde::{Deserialize, Serialize};

use crate::error::{from_vault, CoreError, Result};
use crate::session::Core;
use crate::{MAX_ID_BYTES, MAX_QUERY_CHARS, MAX_SEARCH_HITS};

/// The tabs, in the order the screen shows them. `All` is the list without a type filter.
pub(crate) const KINDS: [ItemKind; 9] = [
    ItemKind::Login,
    ItemKind::Passkey,
    ItemKind::Card,
    ItemKind::Identity,
    ItemKind::Note,
    ItemKind::ApiCredential,
    ItemKind::SshKey,
    ItemKind::Password,
    ItemKind::Record,
];

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct BrowseQuery {
    text: String,
    kind: Option<ItemKind>,
    collection: Option<String>,
    /// How many matches to pass over.
    offset: usize,
    /// Rows at most; `MAX_SEARCH_HITS` without one, and never more.
    limit: Option<usize>,
}

#[derive(Serialize)]
struct Tab {
    kind: Option<ItemKind>,
    count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    kind: ItemKind,
    title: String,
    username: Option<String>,
    origin: Option<String>,
    collection: String,
    updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<String>,
}

#[derive(Serialize)]
struct Folder {
    id: String,
    name: String,
    count: usize,
}

#[derive(Serialize)]
struct Page {
    /// Every item, whatever the query.
    total: usize,
    /// Items in the trash. They are in none of the other numbers.
    trashed: usize,
    tabs: Vec<Tab>,
    folders: Vec<Folder>,
    rows: Vec<Row>,
    /// Matches after the last row returned.
    more: usize,
}

fn matches_text(item: &ItemSummary, terms: &[&str]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let haystack = [
        item.title.as_str(),
        item.username.as_deref().unwrap_or(""),
        &item.origins.join("\n"),
    ]
    .join("\n")
    .to_lowercase();
    terms.iter().all(|t| haystack.contains(t))
}

impl Core {
    /// `query_json` is `{text?, kind?, collection?, offset?, limit?}`. Returns `{total, tabs, folders, rows, more}` as JSON; no secret.
    /// Tab counts are within the chosen folder and search; a type with no item has no tab.
    pub fn browse(&self, query_json: &str) -> Result<String> {
        self.check_open()?;
        if query_json.len() > MAX_QUERY_CHARS * 4 + MAX_ID_BYTES + 128 {
            return Err(CoreError::invalid("The search is too long."));
        }
        let query: BrowseQuery = serde_json::from_str(query_json)
            .map_err(|_| CoreError::invalid("The search could not be read."))?;
        if query.text.chars().count() > MAX_QUERY_CHARS {
            return Err(CoreError::invalid("The search is too long."));
        }
        let lowered = query.text.to_lowercase();
        let terms: Vec<&str> = lowered.split_whitespace().collect();
        let all = self.summaries()?;
        let total = all.len();
        let trashed = self.vault().trashed().map_err(from_vault)?.len();
        let folders = self
            .folder_names()?
            .into_iter()
            .map(|(id, name)| Folder {
                count: all.iter().filter(|i| i.collection == id).count(),
                id,
                name,
            })
            .collect();
        let found: Vec<ItemSummary> = all
            .into_iter()
            .filter(|i| query.collection.as_ref().is_none_or(|c| *c == i.collection))
            .filter(|i| matches_text(i, &terms))
            .collect();
        let mut tabs = vec![Tab {
            kind: None,
            count: found.len(),
        }];
        tabs.extend(KINDS.into_iter().filter_map(|kind| {
            let count = found.iter().filter(|i| i.kind == kind).count();
            // The tab being looked at stays, even when a search empties it.
            (count > 0 || query.kind == Some(kind)).then_some(Tab {
                kind: Some(kind),
                count,
            })
        }));
        let mut shown: Vec<ItemSummary> = found
            .into_iter()
            .filter(|i| query.kind.is_none_or(|k| k == i.kind))
            .collect();
        shown.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.id.cmp(&b.id))
        });
        let limit = query.limit.unwrap_or(MAX_SEARCH_HITS).min(MAX_SEARCH_HITS);
        let more = shown
            .len()
            .saturating_sub(query.offset)
            .saturating_sub(limit);
        let rows = shown
            .into_iter()
            .skip(query.offset)
            .take(limit)
            .map(|i| Row {
                origin: i.origins.first().cloned(),
                id: i.id,
                kind: i.kind,
                title: i.title,
                username: i.username,
                collection: i.collection,
                updated_at: i.updated_at,
                template: i.meta.template,
            })
            .collect();
        self.json(&Page {
            total,
            trashed,
            tabs,
            folders,
            rows,
            more,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::KdfParams;
    use serde_json::{json, Value};
    use zeroize::Zeroizing;

    /// The value at a JSON pointer; `null` when there is none.
    fn at<'v>(value: &'v serde_json::Value, pointer: &str) -> &'v serde_json::Value {
        static NONE: serde_json::Value = serde_json::Value::Null;
        value.pointer(pointer).unwrap_or(&NONE)
    }

    fn core() -> Result<Core> {
        let k = KdfParams::minimum();
        let kdf = format!(
            r#"{{"memoryKib":{},"iterations":{},"lanes":{}}}"#,
            k.memory_kib, k.iterations, k.lanes
        );
        let master = Zeroizing::new("correct horse battery staple".into());
        Ok(Core::create(master, &kdf, "dev_1", 1.0)?.0)
    }

    fn page(core: &Core, query: Value) -> Result<Value> {
        serde_json::from_str(&core.browse(&query.to_string())?).map_err(|_| CoreError::internal())
    }

    #[test]
    fn tabs_count_what_the_search_finds_and_the_newest_comes_first() -> Result<()> {
        let mut core = core()?;
        let folder = core
            .folder_names()?
            .first()
            .map(|f| f.0.clone())
            .unwrap_or_default();
        for (kind, title, at) in [
            ("login", "Acme", 10.0),
            ("card", "Bank card", 30.0),
            ("login", "Zed", 20.0),
        ] {
            let draft = json!({"collection": folder, "kind": kind, "title": title, "username": "ward-dev",
                "origins": [], "fields": {}, "secrets": {"password": "made-up-pw"}});
            core.save(Zeroizing::new(draft.to_string()), at)?;
        }
        let all = page(&core, json!({}))?;
        assert_eq!(*at(&all, "/total"), 3);
        assert_eq!(
            *at(&all, "/tabs"),
            json!([{"kind": null, "count": 3}, {"kind": "login", "count": 2}, {"kind": "card", "count": 1}])
        );
        let titles: Vec<&str> = at(&all, "/rows")
            .as_array()
            .map(|r| r.iter().filter_map(|x| at(x, "/title").as_str()).collect())
            .unwrap_or_default();
        assert_eq!(titles, ["Bank card", "Zed", "Acme"]);
        assert!(!all.to_string().contains("made-up-pw"));
        for (offset, limit, title, more) in
            [(0, 1, "Bank card", 2), (1, 1, "Zed", 1), (2, 9, "Acme", 0)]
        {
            let one = page(&core, json!({"offset": offset, "limit": limit}))?;
            assert_eq!(*at(&one, "/rows/0/title"), title);
            assert_eq!(*at(&one, "/more"), more);
        }
        let past = page(&core, json!({"offset": 3}))?;
        assert_eq!(
            (at(&past, "/rows"), at(&past, "/more")),
            (&json!([]), &json!(0))
        );

        let cards = page(&core, json!({"text": "acme", "kind": "card"}))?;
        assert_eq!(*at(&cards, "/rows"), json!([]));
        assert_eq!(
            *at(&cards, "/tabs"),
            json!([{"kind": null, "count": 1}, {"kind": "login", "count": 1}, {"kind": "card", "count": 0}])
        );
        assert_eq!(
            *at(&page(&core, json!({"collection": "col_none"}))?, "/rows"),
            json!([])
        );
        assert!(core.browse("{\"other\":1}").is_err());
        core.lock();
        assert!(core.browse("{}").is_err());
        Ok(())
    }
}
