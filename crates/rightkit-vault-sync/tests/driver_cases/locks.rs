//! The driver with the window locked and an extension open.

use super::driver_support::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_password_vault::engine::Sink;
use rightkit_vault_sync::driver::SYNC_METHODS;
use serde_json::json;

#[test]
fn a_locked_window_is_refused_every_command_while_the_extension_is_open() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    first.open_extension()?;
    first.run("vault.lock", json!({}))?;
    // These answer without the vault, as they do when it is locked.
    let without_the_vault = [
        "vault.sync.status",
        "vault.backup.status",
        "vault.travel.status",
    ];
    for method in SYNC_METHODS {
        // Made for a locked window (`forgot.rs`, `aside.rs`).
        if ["vault.sync.take_header", "vault.sync.set_aside"].contains(method) {
            continue;
        }
        let answer = first.try_run(method, json!({}));
        if without_the_vault.contains(method) {
            let answer = answer.map_err(|e| format!("{method}: {}", e.code))?;
            if *method == "vault.sync.status" {
                assert_eq!(answer["code"], "locked", "{answer}");
            }
        } else {
            let code = answer.err().map(|e| e.code);
            let told = method.starts_with("vault.recovery.")
                || method.starts_with("vault.sync.join_")
                || method.starts_with("vault.sync.sign_in");
            let expected = if told { "extension_open" } else { "locked" };
            assert_eq!(code.as_deref(), Some(expected), "{method}");
        }
    }
    let status = first.run("vault.status", json!({}))?;
    assert_eq!(status["extension_open"], true, "{status}");
    Ok(())
}

/// Locks the window after a new server is saved and before sync serves the change: sync is held up in an earlier
/// change while the later one waits its turn.
fn lock_between_saving_and_serving(with_extension: bool) -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    if with_extension {
        first.open_extension()?;
    }
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let on_connect = held(&server.0).on_connect.clone();
    *held(&on_connect) = Some(Box::new(move || {
        let _told = entered_tx.send(());
        let _waited = released.recv_timeout(std::time::Duration::from_secs(30));
    }));
    let configure = |host: &str| {
        let commands = Arc::clone(&first.commands);
        let params = json!({ "host": host });
        std::thread::spawn(move || {
            let sink: Sink = Arc::new(|_| {});
            commands.call("vault.sync.configure", &params, false, &sink)
        })
    };
    let earlier = configure("busy.example.com");
    entered
        .recv_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| e.to_string())?;
    let later = configure("other.example.com");
    let settings = first.folder.join("data").join("sync").join("settings.json");
    let saved = (0..300).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::read_to_string(&settings).is_ok_and(|text| text.contains("other.example.com"))
    });
    assert!(saved, "the later server was not saved");
    first.run("vault.lock", json!({}))?;
    release.send(()).map_err(|e| e.to_string())?;
    let _ended = earlier.join().map_err(|_| "the earlier change panicked")?;
    let answer = later
        .join()
        .map_err(|_| "the later change panicked")?
        .map_err(|e| format!("configure: {} {}", e.code, e.message))?;
    assert_eq!(answer["host"], "other.example.com", "{answer}");
    assert_eq!(first.run("vault.status", json!({}))?["unlocked"], false);
    Ok(())
}

#[test]
fn a_saved_server_is_answered_truthfully_after_a_window_lock_with_an_extension_open() -> R {
    lock_between_saving_and_serving(true)
}

#[test]
fn a_saved_server_is_answered_truthfully_after_a_window_lock_with_nothing_else_open() -> R {
    lock_between_saving_and_serving(false)
}

/// Waits for the other device to see `title`, which only a running sync on the first can bring. A sync asked for by a
/// write comes within seconds; the limit stays under the minute after which one would pass on its own.
fn arrives(second: &Device, title: &str) -> R {
    let limit = Instant::now() + Duration::from_secs(30);
    while Instant::now() < limit {
        second.sync()?;
        if second.titles()?.iter().any(|t| t == title) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("{title} did not arrive"))
}

#[test]
fn sync_starts_from_an_extension_alone_and_goes_on_after_a_window_lock() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    let login = |title: &str| {
        json!({ "collection": collection, "kind": "login", "title": title,
            "origins": [], "fields": {}, "secrets": { "password": "made-up" } })
    };
    // Everything locked, then only the extension opened.
    first.run("vault.lock", json!({}))?;
    let session = first.open_extension()?;
    first.popup(Some(&session), "vault.save", login("extension alone"))?;
    arrives(&second, "extension alone")?;
    // Both open, then the window locks.
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    first.run("vault.lock", json!({}))?;
    first.popup(
        Some(&session),
        "vault.save",
        login("after the window locked"),
    )?;
    arrives(&second, "after the window locked")
}
