//! The steps a person takes in a vault app's window: create the vault, save a login, lock, and import a file. The app
//! passes every selector, option label and notice in a [`VaultScreen`]; the app makes every change itself.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::app_driver::{wait_until, AppDriver, Step};
use crate::owner::{Locator, WaitSpec, WaitState};

/// The placeholder in a notice for the number of items.
const COUNT: &str = "{count}";

/// One app's vault window: CSS selectors, the options the import takes and the words it reports.
#[derive(Debug, Clone)]
pub struct VaultScreen<'a> {
    pub unlock_password: &'a str,
    pub unlock_confirm: &'a str,
    pub unlock_submit: &'a str,
    /// The recovery key shown once after the vault is created, and the button that leaves that step.
    pub recovery_key: &'a str,
    pub recovery_done: &'a str,
    pub lock: &'a str,
    pub new_item: &'a str,
    pub item_form: &'a str,
    pub item_template: &'a str,
    pub item_title: &'a str,
    pub item_username: &'a str,
    pub item_origins: &'a str,
    pub item_password: &'a str,
    pub item_save: &'a str,
    pub import_nav: &'a str,
    pub import_view: &'a str,
    pub import_format: &'a str,
    pub import_format_label: &'a str,
    pub import_path: &'a str,
    pub import_collection: &'a str,
    pub import_collection_label: &'a str,
    pub import_preview: &'a str,
    pub import_commit: &'a str,
    pub import_plan: &'a str,
    pub import_plan_message: &'a str,
    pub import_done: &'a str,
    pub import_done_message: &'a str,
    /// The preview's and the report's words, each with `{count}` where the number of items stands.
    pub ready_notice: &'a str,
    pub imported_notice: &'a str,
    /// The longest a preview or an import may take on the window.
    pub import_timeout: Duration,
}

/// `notice` with the number in place. A notice without `{count}` would not check the number, so it is refused.
fn expected_notice(notice: &str, count: usize) -> Step<String> {
    if !notice.contains(COUNT) {
        return Err(format!("the notice `{notice}` has no {COUNT} placeholder"));
    }
    Ok(notice.replace(COUNT, &count.to_string()))
}

/// True when `shown` holds `want` and the number is not the tail of a longer one (`10 items` inside `110 items`).
fn reports(shown: &str, want: &str) -> bool {
    shown.match_indices(want).any(|(at, _)| {
        !(want.starts_with(|c: char| c.is_ascii_digit())
            && shown[..at].ends_with(|c: char| c.is_ascii_digit()))
    })
}

impl VaultScreen<'_> {
    /// Creates the vault under `password`, passes the recovery step by its done button and returns the key the window
    /// showed. The caller decides what to do with it; nothing is printed.
    pub fn create_vault(&self, app: &AppDriver, password: &str) -> Step<String> {
        app.wait_present(self.unlock_password)?;
        app.type_into(self.unlock_password, password)?;
        app.type_into(self.unlock_confirm, password)?;
        app.press(self.unlock_submit)?;
        app.wait_ui(WaitSpec::text_non_empty(Locator::css(self.recovery_key)))?;
        let key = app.text_of(self.recovery_key)?;
        app.press(self.recovery_done)?;
        app.wait_present(self.new_item)?;
        Ok(key)
    }

    /// Locks the vault and waits for the unlock form.
    pub fn lock_vault(&self, app: &AppDriver) -> Step<()> {
        app.press(self.lock)?;
        app.wait_present(self.unlock_password)
    }

    /// Saves one login: a title, a user name, one origin and the password. Waits until the save button is enabled, then
    /// until the form closes.
    pub fn save_login(
        &self,
        app: &AppDriver,
        title: &str,
        username: &str,
        origin: &str,
        password: &str,
    ) -> Step<()> {
        app.press(self.new_item)?;
        app.wait_present(self.item_template)?;
        app.type_into(self.item_title, title)?;
        app.type_into(self.item_username, username)?;
        app.type_into(self.item_origins, origin)?;
        app.wait_present(self.item_password)?;
        app.type_into(self.item_password, password)?;
        app.wait_state(self.item_save, WaitState::Enabled)?;
        app.press(self.item_save)?;
        wait_until("the item form to close", app.ui_timeout(), || {
            Ok((app.count(self.item_form)? == 0).then_some(()))
        })
    }

    /// Imports the file at `path`: chooses format and collection, types the path, previews, checks that the preview
    /// counts `expected` items, imports, and checks that the report says so. Returns the milliseconds from the preview
    /// click to the done notice.
    pub fn import_file(&self, app: &AppDriver, path: &Path, expected: usize) -> Step<u128> {
        let ready = expected_notice(self.ready_notice, expected)?;
        let imported = expected_notice(self.imported_notice, expected)?;
        app.go_to(self.import_nav, self.import_view)?;
        app.choose_option(self.import_format, self.import_format_label)?;
        app.choose_option(self.import_collection, self.import_collection_label)?;
        let file = path
            .to_str()
            .ok_or_else(|| "the import path is not valid text".to_owned())?;
        app.type_into(self.import_path, file)?;

        let started = Instant::now();
        app.press(self.import_preview)?;
        wait_until("the import preview", self.import_timeout, || {
            Ok((app.count(self.import_plan)? > 0).then_some(()))
        })?;
        if !reports(&app.text_of(self.import_plan_message)?, &ready) {
            return Err(format!(
                "the preview did not count {expected} items to import"
            ));
        }

        app.press(self.import_commit)?;
        wait_until("the import to finish", self.import_timeout, || {
            Ok((app.count(self.import_done)? > 0).then_some(()))
        })?;
        let elapsed = started.elapsed().as_millis();
        if !reports(&app.text_of(self.import_done_message)?, &imported) {
            return Err(format!(
                "the import did not report {expected} items imported"
            ));
        }
        Ok(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_checks_the_whole_number() {
        let want = expected_notice("{count} items ready", 10).unwrap();
        assert!(reports("10 items ready to import", &want));
        assert!(!reports("110 items ready", &want));
        assert!(!reports("1 items ready", &want));
        assert!(expected_notice("items ready", 10).is_err());
    }
}
