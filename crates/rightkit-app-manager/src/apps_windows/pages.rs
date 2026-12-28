//! The background work behind an Apps page on Windows: the saved inventory and the icons.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::leftovers::{self, Part, ScanRegistry};
use super::{AppEntry, Installed, icons, now_secs};
use crate::apps::generation::Inventory;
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
    publish(apps, on_row, save, on_done);
}

fn publish(
    apps: Vec<AppEntry>,
    on_row: impl Fn(&AppEntry),
    save: impl FnOnce(&CachedApps<AppEntry>),
    on_done: impl FnOnce(&Vec<AppEntry>),
) {
    for row in &apps {
        on_row(row);
    }
    save(&CachedApps::of(Some((now_secs(), apps.clone()))));
    on_done(&apps);
}

/// [`refresh_inventory`] that also becomes the read the other views share.
pub fn refresh_shared_inventory(
    inventory: &Inventory<Installed>,
    installed: fn() -> Vec<Installed>,
    on_row: impl Fn(&AppEntry),
    save: impl FnOnce(&CachedApps<AppEntry>),
    on_done: impl FnOnce(&Vec<AppEntry>),
) {
    let read = inventory.refresh(installed);
    let apps = read.apps.iter().map(|app| app.entry.clone()).collect();
    publish(apps, on_row, save, on_done);
}

/// The row of the app at `path` from the shared read, for showing only.
pub fn shared_app(
    inventory: &Inventory<Installed>,
    installed: fn() -> Vec<Installed>,
    path: &str,
    gone: &str,
) -> Result<AppEntry, String> {
    let read = inventory.shared_holding(installed, |apps| find_installed(apps, path).is_some());
    find_installed(&read.apps, path)
        .map(|app| app.entry.clone())
        .ok_or_else(|| gone.to_string())
}

/// [`leftover_parts`] over the shared read. Once a newer read replaces it, no further part is
/// sent and the answer is `superseded`.
pub fn shared_leftover_parts(
    inventory: &Inventory<Installed>,
    installed: fn() -> Vec<Installed>,
    path: &str,
    registry: &ScanRegistry<'_>,
    gone: &str,
    superseded: &str,
    emit: &(dyn Fn(Part) + Sync),
) -> Result<(), String> {
    let read = inventory.shared_holding(installed, |apps| find_installed(apps, path).is_some());
    leftover_parts(&read.apps, path, registry, gone, &|part| {
        if inventory.is_current(read.number) {
            emit(part);
        }
    })?;
    if inventory.is_current(read.number) {
        Ok(())
    } else {
        Err(superseded.to_string())
    }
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
    icons_of(&installed(), paths, dir, emit)
}

/// [`icons_now_and_later`] over the shared read. An icon extracted after a newer read replaced it
/// is not sent; it is cached, so the next call answers with it.
pub fn shared_icons_now_and_later(
    inventory: &'static Inventory<Installed>,
    installed: fn() -> Vec<Installed>,
    paths: Vec<String>,
    dir: PathBuf,
    emit: impl Fn(IconEvent) + Send + 'static,
) -> HashMap<String, String> {
    let paths: Vec<String> = paths.into_iter().take(ICON_BATCH).collect();
    let read = inventory.shared_holding(installed, |apps| {
        paths
            .iter()
            .all(|path| find_installed(apps, path).is_some())
    });
    let number = read.number;
    icons_of(&read.apps, paths, dir, move |event| {
        if inventory.is_current(number) {
            emit(event);
        }
    })
}

fn icons_of(
    installed: &[Installed],
    paths: Vec<String>,
    dir: PathBuf,
    emit: impl Fn(IconEvent) + Send + 'static,
) -> HashMap<String, String> {
    let sources: Vec<(String, String)> = installed
        .iter()
        .filter(|installed| paths.contains(&installed.entry.path))
        .filter_map(|installed| {
            installed
                .icon_source
                .clone()
                .map(|source| (installed.entry.path.clone(), source))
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
