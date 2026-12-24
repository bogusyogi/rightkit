//! The background work behind an Apps page on Windows: the saved inventory and the icons.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::leftovers::{self, Part, ScanRegistry};
use super::{AppEntry, Installed, icons, now_secs};
use crate::apps::jobs::{CachedApps, ICON_BATCH, IconEvent};

/// The app whose path is `path`, compared without case.
pub fn find_installed<'a>(installed: &'a [Installed], path: &str) -> Option<&'a Installed> {
    installed
        .iter()
        .find(|app| app.entry.path.eq_ignore_ascii_case(path))
}

/// The leftovers of the app at `path`, part by part: its own registration or install folder, then
/// what [`leftovers::scan`] finds. `gone` is the refusal when no installed app has that path.
pub fn leftover_parts(
    installed: &[Installed],
    path: &str,
    registry: &ScanRegistry<'_>,
    gone: &str,
    emit: &(dyn Fn(Part) + Sync),
) -> Result<(), String> {
    let Some(app) = find_installed(installed, path) else {
        return Err(gone.to_string());
    };
    emit(leftovers::bundle_part(app));
    leftovers::scan(app, installed, registry, &|part| emit(part));
    Ok(())
}

/// [`find_installed`], taking the app out of the list.
pub fn take_installed(installed: Vec<Installed>, path: &str) -> Option<Installed> {
    installed
        .into_iter()
        .find(|app| app.entry.path.eq_ignore_ascii_case(path))
}

/// Lists the installed apps: each row, then the save, then the whole list.
pub fn refresh_inventory(
    installed: fn() -> Vec<Installed>,
    on_row: impl Fn(&AppEntry),
    save: impl FnOnce(&CachedApps<AppEntry>),
    on_done: impl FnOnce(&Vec<AppEntry>),
) {
    let apps: Vec<AppEntry> = installed()
        .into_iter()
        .map(|installed| installed.entry)
        .collect();
    for row in &apps {
        on_row(row);
    }
    save(&CachedApps::of(Some((now_secs(), apps.clone()))));
    on_done(&apps);
}

/// The icons already cached in `dir`, by app path. Apps with no icon source are sent as such at
/// once; the rest are extracted in the background and sent one by one.
pub fn icons_now_and_later(
    paths: Vec<String>,
    dir: PathBuf,
    installed: fn() -> Vec<Installed>,
    emit: impl Fn(IconEvent) + Send + 'static,
) -> HashMap<String, String> {
    let paths: Vec<String> = paths.into_iter().take(ICON_BATCH).collect();
    let sources: Vec<(String, String)> = installed()
        .into_iter()
        .filter(|installed| paths.contains(&installed.entry.path))
        .filter_map(|installed| {
            installed
                .icon_source
                .map(|source| (installed.entry.path, source))
        })
        .collect();
    let cached = icons::load(&sources, &dir, false);
    let known: HashMap<String, String> = cached
        .iter()
        .map(|(path, png)| (path.clone(), rightkit_app_icon::png_data_url(png)))
        .collect();
    let missing: Vec<(String, String)> = sources
        .iter()
        .filter(|(path, _)| !cached.contains_key(path))
        .cloned()
        .collect();
    let with_source: HashSet<&String> = sources.iter().map(|(path, _)| path).collect();
    for path in paths.iter().filter(|p| !with_source.contains(p)) {
        emit(IconEvent {
            path: path.clone(),
            data_url: None,
        });
    }
    if !missing.is_empty() {
        std::thread::spawn(move || {
            let extracted = icons::load(&missing, &dir, true);
            for (path, _) in missing {
                let data_url = extracted
                    .get(&path)
                    .map(|png| rightkit_app_icon::png_data_url(png));
                emit(IconEvent { path, data_url });
            }
        });
    }
    known
}
