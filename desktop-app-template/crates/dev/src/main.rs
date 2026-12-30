//! Private tester entry. The shipped binary has no route into this program.
use rightkit_credentials::{Config, Namespace, Store};
use rightkit_fs::app_dirs::{AppDirs, AppId, Options};
use rightkit_qa_host::isolated;
use rightkit_roots::mode;
use serde_json::json;
use std::path::PathBuf;

const BUNDLE: &str = "app.rightsuite.rightapp";
const MARKER: &str = ".rightapp-qa-run";

fn refuse(reason: impl std::fmt::Display) -> ! {
    eprintln!("rightapp-dev: {reason}");
    std::process::exit(3)
}

fn run_name() -> Result<String, String> {
    let name = std::env::var("RIGHTAPP_QA_RUN").map_err(|_| "missing tester run")?;
    let tail = name.strip_prefix("run-").unwrap_or_default();
    if tail.is_empty()
        || name.len() > 64
        || tail.ends_with('-')
        || !tail
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("invalid tester run".into());
    }
    Ok(name)
}

fn roots() -> Result<(PathBuf, Vec<PathBuf>), String> {
    let name = run_name()?;
    let roots = mode::roots(&rightapp_protocol::APP, rightapp_protocol::init())
        .map_err(|e| e.to_string())?;
    let dirs = AppDirs::resolve_with_options(AppId::new(BUNDLE, None), &Options::current())
        .map_err(|e| e.to_string())?;
    let web = if cfg!(target_os = "macos") {
        dirs.home.join("Library/WebKit").join(BUNDLE)
    } else {
        dirs.local
    };
    Ok((
        roots.suite.root().join("rightapp-dev").join(name),
        vec![roots.app_dir, web],
    ))
}

fn service() -> Result<String, String> {
    Ok(format!("{BUNDLE}.qa.{}", run_name()?))
}

fn checked_root() -> Result<PathBuf, String> {
    let (root, _) = roots()?;
    let parent = root.parent().ok_or("missing tester parent")?;
    let parent_meta = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
        return Err("tester parent is not a directory".into());
    }
    let meta = std::fs::symlink_metadata(&root).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("tester folder is not a directory".into());
    }
    let marker = root.join(MARKER);
    let meta = std::fs::symlink_metadata(&marker).map_err(|e| e.to_string())?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || std::fs::read_to_string(marker).map_err(|e| e.to_string())? != run_name()?
    {
        return Err("tester folder has no matching marker".into());
    }
    Ok(root)
}

fn prepare() -> Result<(), String> {
    if rightapp::services::LICENSE.is_some() {
        return Err(
            "tester refuses a licensed configuration until its external effects are qualified"
                .into(),
        );
    }
    let (root, _) = roots()?;
    let parent = root.parent().ok_or("missing tester parent")?;
    rightkit_fs::ensure_private_dir(parent).map_err(|e| e.to_string())?;
    // Never adopt or clear an existing folder.
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    std::fs::write(root.join(MARKER), run_name()?).map_err(|e| e.to_string())?;
    Ok(())
}

fn hold(id: &str) -> Result<rightkit_instance::instance::Arbitration, String> {
    let held = rightkit_instance::instance::arbitrate(
        id,
        env!("CARGO_PKG_VERSION"),
        std::sync::Arc::new(|_| {}),
    );
    if !matches!(&held, rightkit_instance::instance::Arbitration::Primary(_)) {
        return Err("a private tester still holds the data".into());
    }
    Ok(held)
}

fn cleanup() -> Result<(), String> {
    let _app = hold("rightapp-dev-lifetime")?;
    let _engine = hold("rightapp-dev-engine")?;
    let root = checked_root()?;
    let ns = Namespace::new(service()?).map_err(|e| e.to_string())?;
    Store::open(Config::new(ns))
        .non_interactive()
        .delete("device-id")
        .map_err(|e| format!("remove disposable device credential: {e}"))?;
    std::fs::remove_dir_all(root).map_err(|e| e.to_string())
}

fn profile() -> Result<[u8; 16], String> {
    let hex = rightkit_fs::digest::sha256_bytes(service()?.as_bytes());
    let mut bytes = [0; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

fn data() -> Result<PathBuf, String> {
    let path = checked_root()?.join("data");
    rightkit_fs::ensure_private_dir(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

fn main() {
    // Retain a private-entry marker so the external tester can reject production binaries.
    std::hint::black_box("RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(isolated::RESTORE_ARG) if args.len() == 1 => {
            println!("{}", isolated::RESTORE_ANSWER);
        }
        Some("--qa-restart") if args.len() == 1 => {
            println!(r#"{{"restart":true}}"#);
        }
        Some("--qa-info") if args.len() == 1 => {
            let (root, owners) = roots().unwrap_or_else(|e| refuse(e));
            println!("{}", json!({"scratch": root, "owners": owners}));
        }
        Some("--qa-prepare") if args.len() == 1 => prepare().unwrap_or_else(|e| refuse(e)),
        Some("--qa-cleanup") if args.len() == 1 => cleanup().unwrap_or_else(|e| refuse(e)),
        Some("--qa-engine") => {
            let _engine = hold("rightapp-dev-engine").unwrap_or_else(|e| refuse(e));
            let mut command = args.into_iter().skip(1).collect::<Vec<_>>();
            if command.is_empty() {
                command.push("--stdio".into());
            }
            // The engine can only open the marked disposable folder.
            rightapp_engine::run_with_data(command, data);
        }
        Some("--qa-session" | "--qa-session-again") if args.len() == 1 => {
            // Admission must precede all app services. Keep it alive through the event loop.
            let _session = rightkit_qa_host::admit_dev_entry().unwrap_or_else(|e| refuse(e));
            let _app = hold("rightapp-dev-lifetime").unwrap_or_else(|e| refuse(e));
            let runtime = rightapp::Runtime {
                data_root: data().unwrap_or_else(|e| refuse(e)),
                credential_service: service().unwrap_or_else(|e| refuse(e)),
                instance_id: "rightapp-dev".into(),
                browser_profile: Some(profile().unwrap_or_else(|e| refuse(e))),
                engine: Some((
                    std::env::current_exe().unwrap_or_else(|e| refuse(e)),
                    vec!["--qa-engine".into()],
                )),
                host_public_commands: false,
            };
            rightapp::run_with(runtime, |builder| {
                // A hidden session stays behind the person's own app.
                rightkit_qa_host::builder::<tauri::Wry>("rightapp-dev")
                    .product_command("doctor", |app, args| public_call(app, "doctor", args))
                    .product_command("echo", |app, args| public_call(app, "echo", args))
                    .attach(builder)
            });
        }
        _ => refuse("open the private tester through right-ctl qa open"),
    }
}

fn public_call(
    app: &tauri::AppHandle,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, rightkit_qa_host::CommandError> {
    rightapp::public_call(app, name, args).map_err(|message| rightkit_qa_host::CommandError {
        code: "command_failed",
        message,
    })
}
