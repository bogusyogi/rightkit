//! The trash, folders, field templates and password strength of the vault screens. The rules are the vault's; this names
//! them for the page.
#![deny(unsafe_code)]

use rightkit_password_vault::{
    check_master_password, form, Error as VaultError, ItemKind, ItemPatch, TRASH_RETENTION_SECS,
};
use rightkit_vault_health::{assess, WeakReason};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{from_vault, Code, CoreError, Result};
use crate::session::{check_id, seconds, to_json, Core};
use crate::wire::DeltaWire;
use crate::{MAX_PASSWORD_BYTES, MAX_TITLE_CHARS};

const DAY_SECS: u64 = 24 * 60 * 60;
/// An action is one id and one name at most.
const MAX_ACTION_BYTES: usize = 1024;

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    /// To the trash. The item keeps its secrets and can come back.
    Trash {
        id: String,
    },
    Restore {
        id: String,
    },
    /// Deletes everything in the trash for good.
    EmptyTrash {},
    /// Deletes for good what has been in the trash for the retention time, once after each unlock. A vault with a server
    /// waits until it holds what the server holds, so that an item restored on another device is not deleted here.
    PurgeDue {
        server: bool,
    },
    AddFolder {
        name: String,
    },
    /// A device that already holds the folder keeps the name it has.
    /// `server`: the vault syncs. Sync does not carry a folder's name yet, so the other devices would keep the old one.
    RenameFolder {
        id: String,
        name: String,
        #[serde(default)]
        server: bool,
    },
    Move {
        id: String,
        folder: String,
    },
}

#[derive(Serialize, Default)]
struct Managed {
    /// The items the action changed or deleted.
    items: Vec<String>,
    /// The id of the folder an `add_folder` made or a `rename_folder` renamed.
    folder: Option<String>,
    /// Items the trash still holds because two devices changed them at once.
    kept: usize,
    /// What replaces the stored vault; absent when nothing changed.
    delta: Option<DeltaWire>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrashRow {
    id: String,
    kind: ItemKind,
    title: String,
    username: Option<String>,
    origin: Option<String>,
    trashed_at: u64,
    /// Whole days until it is deleted for good, rounded up.
    days_left: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trash {
    retention_days: u64,
    rows: Vec<TrashRow>,
}

/// The form of every item type as JSON, in the order an editor offers them.
pub fn forms() -> Result<String> {
    to_json(&form::forms())
}

#[derive(Serialize)]
struct StrengthWire {
    /// 0 to 4, the score Check-up uses.
    score: u8,
    /// Check-up would report it.
    weak: bool,
    reasons: Vec<WeakReason>,
    /// Whether the vault would take it as a master password.
    master: bool,
}

/// How strong a typed password is, as JSON. `about` is what a guesser would try first: the item's title and user name.
pub fn password_strength(password: Zeroizing<String>, about: &[String]) -> Result<String> {
    if password.len() > MAX_PASSWORD_BYTES
        || about.len() > 8
        || about.iter().any(|a| a.chars().count() > MAX_TITLE_CHARS)
    {
        return Err(CoreError::invalid("The password is too long."));
    }
    let found = assess(&password, about);
    to_json(&StrengthWire {
        score: found.score,
        weak: found.score < 2,
        reasons: found.reasons,
        master: check_master_password(&password).is_ok(),
    })
}

impl Core {
    /// What is in the trash, most recently trashed first, as JSON. No secret.
    pub fn trash(&self, now_seconds: f64) -> Result<String> {
        self.check_open()?;
        let now = seconds(now_seconds)?;
        let rows = self
            .vault()
            .trashed()
            .map_err(from_vault)?
            .into_iter()
            .map(|t| TrashRow {
                days_left: t
                    .trashed_at
                    .saturating_add(TRASH_RETENTION_SECS)
                    .saturating_sub(now)
                    .div_ceil(DAY_SECS),
                id: t.summary.id,
                kind: t.summary.kind,
                title: t.summary.title,
                username: t.summary.username,
                origin: t.summary.origins.into_iter().next(),
                trashed_at: t.trashed_at,
            })
            .collect();
        to_json(&Trash {
            retention_days: TRASH_RETENTION_SECS / DAY_SECS,
            rows,
        })
    }

    /// The form of one stored item as JSON: every value it holds, and how each is entered and shown. No value.
    pub fn item_form(&self, item_id: &str) -> Result<String> {
        self.check_open()?;
        check_id(item_id)?;
        let item = self.vault().get(item_id).map_err(from_vault)?;
        to_json(&form::form_of_item(&item))
    }

    /// One action on the trash or a folder: `{do: "trash"|"restore", id}`, `{do: "empty_trash"}`,
    /// `{do: "purge_due", server}`, `{do: "add_folder", name}`, `{do: "rename_folder", id, name}`
    /// or `{do: "move", id, folder}`. Returns `{items, folder, kept, delta}`.
    pub fn manage(&mut self, action_json: &str, now_seconds: f64) -> Result<String> {
        self.check_open()?;
        let now = seconds(now_seconds)?;
        if action_json.len() > MAX_ACTION_BYTES {
            return Err(CoreError::invalid("The action is too long."));
        }
        let action: Action = serde_json::from_str(action_json)
            .map_err(|_| CoreError::invalid("The action could not be read."))?;
        let mut out = Managed::default();
        match action {
            Action::Trash { id } => {
                check_id(&id)?;
                let done = self.vault_mut().trash(&id, now);
                self.guard(done)?;
                out.items.push(id);
            }
            Action::Restore { id } => {
                check_id(&id)?;
                let done = self.vault_mut().untrash(&id, now);
                self.guard(done)?;
                out.items.push(id);
            }
            Action::EmptyTrash {} => {
                let done = self.vault_mut().empty_trash(now);
                out.items = self.guard(done)?;
                out.kept = self.vault().trashed().map_err(from_vault)?.len();
            }
            Action::PurgeDue { server } if self.purged || (server && !self.in_step) => {}
            Action::PurgeDue { .. } => {
                self.purged = true;
                let done = self.vault_mut().purge_trash(now);
                out.items = self.guard(done)?;
            }
            Action::AddFolder { name } => {
                let folder = match self.vault_mut().add_collection(&name) {
                    Err(VaultError::AlreadyExists) => {
                        return Err(CoreError::invalid("A folder with this name exists."))
                    }
                    made => self.guard(made)?,
                };
                out.folder = Some(folder.id);
            }
            Action::RenameFolder { id, name, server } => {
                check_id(&id)?;
                if server {
                    return Err(CoreError::new(
                        Code::FolderSynced,
                        "A folder of a vault on several devices cannot be renamed yet.",
                    ));
                }
                match self.vault_mut().rename_collection(&id, &name) {
                    Err(VaultError::AlreadyExists) => {
                        return Err(CoreError::invalid("A folder with this name exists."))
                    }
                    renamed => self.guard(renamed)?,
                }
                out.folder = Some(id);
            }
            Action::Move { id, folder } => {
                check_id(&id)?;
                check_id(&folder)?;
                let item = self.vault().get(&id).map_err(from_vault)?;
                if item.collection != folder {
                    let patch = ItemPatch {
                        collection: Some(folder),
                        ..ItemPatch::default()
                    };
                    let done = self.vault_mut().edit(&id, item.revision, patch, now);
                    self.guard(done)?;
                    out.items.push(id);
                }
            }
        }
        if !out.items.is_empty() || out.folder.is_some() {
            out.delta = Some(self.replace_stored()?);
        }
        self.finish(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::KdfParams;
    use serde_json::{json, Value};

    const DAY: f64 = 86_400.0;

    fn kdf_json() -> String {
        let k = KdfParams::minimum();
        format!(
            r#"{{"memoryKib":{},"iterations":{},"lanes":{}}}"#,
            k.memory_kib, k.iterations, k.lanes
        )
    }

    fn core() -> Result<Core> {
        let password = Zeroizing::new("a long test passphrase".to_string());
        Ok(Core::create(password, &kdf_json(), "dev_0011223344556677", 1.0)?.0)
    }

    fn read(text: &str) -> Result<Value> {
        serde_json::from_str(text).map_err(|_| CoreError::internal())
    }

    fn run(core: &mut Core, action: &Value, now: f64) -> Result<Value> {
        read(&core.manage(&action.to_string(), now)?)
    }

    fn text(value: &Value, pointer: &str) -> String {
        let found = value.pointer(pointer).and_then(Value::as_str);
        found.unwrap_or_default().to_string()
    }

    fn rows(value: &Value) -> usize {
        value
            .pointer("/rows")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    }

    /// The first folder's id and a login saved in it.
    fn with_item(core: &mut Core) -> Result<(String, String)> {
        let folder = text(&read(&core.collections()?)?, "/0/id");
        let draft = json!({"collection": folder, "kind": "login", "title": "Example", "username": "ward-dev",
            "origins": ["https://example.com"], "fields": {}, "secrets": {"password": "made-up"}});
        let saved = read(&core.save(Zeroizing::new(draft.to_string()), 1.0)?)?;
        Ok((folder, text(&saved, "/item/id")))
    }

    #[test]
    fn an_item_goes_to_the_trash_comes_back_whole_and_leaves_after_the_retention() -> Result<()> {
        let mut core = core()?;
        let (_, id) = with_item(&mut core)?;
        run(&mut core, &json!({"do": "trash", "id": id}), DAY)?;
        assert_eq!(read(&core.browse("{}")?)?.get("total"), Some(&json!(0)));
        let trash = read(&core.trash(DAY * 2.0)?)?;
        assert_eq!(trash.get("retentionDays"), Some(&json!(30)));
        assert_eq!(trash.pointer("/rows/0/daysLeft"), Some(&json!(29)));

        run(&mut core, &json!({"do": "restore", "id": id}), DAY * 2.0)?;
        assert_eq!(core.reveal(&id, "password")?.as_str(), "made-up");
        assert_eq!(rows(&read(&core.trash(DAY * 2.0)?)?), 0);

        run(&mut core, &json!({"do": "trash", "id": id}), DAY * 3.0)?;
        let purge = |server: bool| json!({"do": "purge_due", "server": server});
        let early = run(&mut core, &purge(false), DAY * 32.0)?;
        assert_eq!(early.get("delta"), Some(&Value::Null));
        let again = run(&mut core, &purge(false), DAY * 33.0)?;
        assert_eq!(again.get("items"), Some(&json!([])), "once an unlock");
        core.purged = false;
        let behind = run(&mut core, &purge(true), DAY * 33.0)?;
        assert_eq!(
            behind.get("items"),
            Some(&json!([])),
            "not in step with the server"
        );
        core.in_step = true;
        let due = run(&mut core, &purge(true), DAY * 33.0)?;
        assert_eq!(due.get("items"), Some(&json!([id])));
        assert_eq!(rows(&read(&core.trash(DAY * 33.0)?)?), 0);
        Ok(())
    }

    #[test]
    fn emptying_the_trash_deletes_only_what_is_in_it() -> Result<()> {
        let mut core = core()?;
        let (_, gone) = with_item(&mut core)?;
        let (_, stays) = with_item(&mut core)?;
        run(&mut core, &json!({"do": "trash", "id": gone}), DAY)?;
        let emptied = run(&mut core, &json!({"do": "empty_trash"}), DAY)?;
        assert_eq!(emptied.get("items"), Some(&json!([gone])));
        assert!(core.get(&stays).is_ok());
        assert!(run(&mut core, &json!({"do": "restore", "id": gone}), DAY).is_err());
        Ok(())
    }

    #[test]
    fn an_item_moves_to_a_new_folder_with_its_secrets() -> Result<()> {
        let mut core = core()?;
        let (first, id) = with_item(&mut core)?;
        let made = run(&mut core, &json!({"do": "add_folder", "name": "Work"}), 2.0)?;
        let folder = text(&made, "/folder");
        assert!(run(
            &mut core,
            &json!({"do": "add_folder", "name": " work "}),
            2.0
        )
        .is_err());
        run(
            &mut core,
            &json!({"do": "move", "id": id, "folder": folder}),
            3.0,
        )?;
        assert_eq!(text(&read(&core.get(&id)?)?, "/collection"), folder);
        assert_eq!(core.reveal(&id, "password")?.as_str(), "made-up");
        let same = run(
            &mut core,
            &json!({"do": "move", "id": id, "folder": folder}),
            3.0,
        )?;
        assert_eq!(same.get("delta"), Some(&Value::Null));
        assert!(run(
            &mut core,
            &json!({"do": "move", "id": id, "folder": "col_none"}),
            3.0
        )
        .is_err());
        assert_ne!(first, folder);
        assert!(core.is_unlocked(), "a refused action leaves the vault open");
        Ok(())
    }

    #[test]
    fn a_form_never_carries_a_value_and_a_trashed_item_has_none() -> Result<()> {
        let mut core = core()?;
        let (_, id) = with_item(&mut core)?;
        let form = core.item_form(&id)?;
        assert!(
            form.contains(r#""name":"password""#) && !form.contains("made-up"),
            "{form}"
        );
        assert!(forms()?.contains("one_time_seed"));
        run(&mut core, &json!({"do": "trash", "id": id}), DAY)?;
        assert!(core.item_form(&id).is_err());
        assert_eq!(read(&core.browse("{}")?)?.get("trashed"), Some(&json!(1)));
        Ok(())
    }

    #[test]
    fn a_save_from_the_form_keeps_what_the_form_does_not_show() -> Result<()> {
        let mut core = core()?;
        let folder = text(&read(&core.collections()?)?, "/0/id");
        let draft = json!({"collection": folder, "kind": "login", "title": "Example",
            "fields": {"recovery_used": "1", "app_bindings": "made up"},
            "secrets": {"password": "made-up", "passkey_record": "made up"}});
        let saved = read(&core.save(Zeroizing::new(draft.to_string()), 1.0)?)?;
        let id = text(&saved, "/item/id");
        let form = core.item_form(&id)?;
        for name in ["recovery_used", "app_bindings", "passkey_record"] {
            assert!(!form.contains(name), "{form}");
        }
        let edited = json!({"id": id, "collection": folder, "kind": "login", "title": "Example 2",
            "fields": {"recovery_used": ""}, "secrets": {"password": "made-up-2"}});
        core.save(Zeroizing::new(edited.to_string()), 2.0)?;
        let item = read(&core.get(&id)?)?;
        assert_eq!(text(&item, "/title"), "Example 2");
        assert_eq!(text(&item, "/fields/recovery_used"), "1");
        assert_eq!(text(&item, "/fields/app_bindings"), "made up");
        assert!(item.to_string().contains("passkey_record"));
        Ok(())
    }

    #[test]
    fn a_password_is_scored_and_the_vaults_own_rule_says_whether_it_opens_one() -> Result<()> {
        let of = |text: &str| read(&password_strength(Zeroizing::new(text.into()), &[])?);
        let weak = of("password1")?;
        assert_eq!(
            (weak.get("weak"), weak.get("master")),
            (Some(&json!(true)), Some(&json!(false)))
        );
        let strong = of("lantern-orbit-velvet-cactus-42")?;
        assert_eq!(
            (strong.get("weak"), strong.get("master")),
            (Some(&json!(false)), Some(&json!(true)))
        );
        Ok(())
    }
}
