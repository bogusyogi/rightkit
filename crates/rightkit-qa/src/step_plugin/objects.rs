use super::link::Link;
use super::params::{budget, req_str, str_list, str_of, u64_of, Params};
use super::{paths, proc, Product};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::objects_mac as mac;
use super::objects_win as win;

const DEFAULT_S: u64 = 40;
const OWN_INPUT: Duration = Duration::from_secs(8);
const MAX_FILE_KB: u64 = 64 * 1024;
const READY_MS: u64 = 20_000;

/// The kinds [`step`] answers.
pub const KINDS: [&str; 7] = [
    "qa_browser",
    "qa_clipboard",
    "qa_dialog",
    "qa_files",
    "qa_folder_window",
    "qa_input",
    "qa_window",
];

#[derive(Clone, Copy)]
enum Lang {
    Ps,
    Jxa,
    Apple,
}

#[derive(Clone, Default)]
struct Held {
    info: Value,
    dir: Option<PathBuf>,
    child: Option<String>,
    leaves: Vec<String>,
    tail: String,
    state: Value,
}

static HELD: Mutex<BTreeMap<String, Held>> = Mutex::new(BTreeMap::new());
static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);
static SERIAL: Mutex<u64> = Mutex::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn held(key: &str) -> Option<Held> {
    lock(&HELD).get(key).cloned()
}

fn need(key: &str) -> Result<Held, String> {
    held(key).ok_or_else(|| format!("`{key}` was not opened by this journey"))
}

fn store(key: &str, value: Held) {
    lock(&HELD).insert(key.to_string(), value);
}

fn forget(key: &str) {
    lock(&HELD).remove(key);
}

fn now_ms() -> Result<u128, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .map_err(|e| format!("the clock is before 1970: {e}"))
}

fn token(product: &Product) -> Result<String, String> {
    let stamp = now_ms()?;
    let mut serial = lock(&SERIAL);
    *serial += 1;
    Ok(format!(
        "zz-{}-{}-{stamp}-{}",
        product.qa,
        std::process::id(),
        *serial
    ))
}

fn temp_folder(product: &Product, purpose: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("{}-{purpose}", token(product)?));
    std::fs::create_dir(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn ps_quote(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn apple_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn flat(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(flat).collect::<Vec<_>>().join("\n"),
        other => other.to_string(),
    }
}

fn compose(lang: Lang, args: &Value, body: &str) -> String {
    let empty = Map::new();
    let pairs = args.as_object().unwrap_or(&empty);
    match lang {
        Lang::Ps => format!(
            "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8;\n\
             $a = ConvertFrom-Json {}\n{body}",
            ps_quote(&args.to_string())
        ),
        Lang::Jxa => format!("const A = {args};\n{body}"),
        Lang::Apple => {
            let set: String = pairs
                .iter()
                .map(|(k, v)| format!("set qa_{k} to {}\n", apple_quote(&flat(v))))
                .collect();
            format!("{set}{body}")
        }
    }
}

fn command(lang: Lang, full: String) -> Result<(PathBuf, Vec<String>), String> {
    let (program, flags): (PathBuf, &[&str]) = match lang {
        Lang::Ps => (
            paths::system32("WindowsPowerShell")?
                .join("v1.0")
                .join("powershell.exe"),
            &["-NoProfile", "-NonInteractive", "-STA", "-Command"],
        ),
        Lang::Jxa => (
            PathBuf::from("/usr/bin/osascript"),
            &["-l", "JavaScript", "-e"],
        ),
        Lang::Apple => (PathBuf::from("/usr/bin/osascript"), &["-e"]),
    };
    let mut args: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
    args.push(full);
    Ok((program, args))
}

fn script(
    link: &mut Link,
    lang: Lang,
    body: &str,
    args: &Value,
    p: &Params,
) -> Result<Value, String> {
    let (program, list) = command(lang, compose(lang, args, body))?;
    let ran = proc::run(
        link,
        &program,
        &list,
        None,
        budget(p, DEFAULT_S),
        "qa-script",
    )
    .map_err(|_| "a QA script did not finish in time".to_string())?;
    if ran.exit != 0 {
        return Err(format!(
            "a QA script exited {}: {}",
            ran.exit,
            ran.stderr.trim()
        ));
    }
    let text = ran.stdout.trim();
    if text.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text).map_err(|e| format!("the script answer is not JSON: {e}: {text}"))
}

fn root_of(name: &str) -> Result<PathBuf, String> {
    need(&format!("files:{name}"))?
        .dir
        .ok_or_else(|| format!("`{name}` has no folder"))
}

fn inside(root: &Path, relative: &str) -> Result<PathBuf, String> {
    Ok(paths::under(root, relative)?.components().collect())
}

fn owned(folder: &str, sub: Option<&str>) -> Result<PathBuf, String> {
    let root = root_of(folder)?;
    match sub {
        Some(relative) => inside(&root, relative),
        None => Ok(root),
    }
}

fn base_dir(name: &str) -> Result<PathBuf, String> {
    match name {
        "home" => paths::user_home(),
        "downloads" => Ok(paths::user_home()?.join("Downloads")),
        "desktop" => Ok(paths::user_home()?.join("Desktop")),
        "documents" => Ok(paths::user_home()?.join("Documents")),
        "temp" => Ok(std::env::temp_dir()),
        other => Err(format!(
            "`base` must be home, downloads, desktop, documents or temp, got `{other}`"
        )),
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let kind = entry
            .file_type()
            .map_err(|e| format!("stat {}: {e}", entry.path().display()))?;
        if kind.is_dir() {
            out.push(format!("{name}/"));
            walk(&entry.path(), &format!("{name}/"), out)?;
        } else {
            out.push(name);
        }
    }
    Ok(())
}

fn sweep(dir: &Path, leaves: &[String]) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    let mut outcome = Ok(());
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("stat {}: {e}", path.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() {
            outcome = outcome.and(sweep(&path, leaves));
        } else if leaves.contains(&name) {
            let removed =
                std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()));
            outcome = outcome.and(removed);
        }
    }
    let removed = std::fs::remove_dir(dir).map_err(|e| {
        format!(
            "{} still holds something the journey did not make: {e}",
            dir.display()
        )
    });
    outcome.and(removed)
}

fn remove_made(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("stat {}: {e}", path.display()))?;
        if kind.is_dir() {
            remove_made(&path)?;
        } else {
            std::fs::remove_file(&path)
                .or_else(|first| std::fs::remove_dir(&path).map_err(|_| first))
                .map_err(|e| format!("remove {}: {e}", path.display()))?;
        }
    }
    std::fs::remove_dir(dir).map_err(|e| format!("remove {}: {e}", dir.display()))
}

fn fill(dirs: &[PathBuf], files: &[PathBuf], line: &str, kb: u64) -> Result<(), String> {
    for dir in dirs {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let size = usize::try_from(kb * 1024).map_err(|e| format!("`size_kb` is too large: {e}"))?;
    let content: Vec<u8> = line.bytes().cycle().take(size).collect();
    for file in files {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        std::fs::write(file, &content).map_err(|e| format!("write {}: {e}", file.display()))?;
    }
    Ok(())
}

fn files(product: &Product, p: &Params) -> Result<Value, String> {
    let name = req_str(p, "name")?;
    let key = format!("files:{name}");
    match req_str(p, "action")? {
        "make" => {
            if held(&key).is_some() {
                return Err(format!("`{key}` is already open in this journey"));
            }
            let token = token(product)?;
            let colour = format!("#{:06x}", now_ms()? % 0x00ff_ffff);
            let root = base_dir(str_of(p, "base").unwrap_or("temp"))?.join(&token);
            let kb = u64_of(p, "size_kb")?.unwrap_or(1).min(MAX_FILE_KB);
            let mut dirs = Vec::new();
            for dir in str_list(p, "dirs")? {
                dirs.push(inside(&root, &dir)?);
            }
            let mut made = Vec::new();
            let mut leaves = vec![
                ".DS_Store".to_string(),
                "desktop.ini".to_string(),
                "Thumbs.db".to_string(),
            ];
            for file in str_list(p, "files")? {
                let path = inside(&root, &file.replace("{token}", &token))?;
                let leaf = path
                    .file_name()
                    .ok_or_else(|| format!("`{file}` names no file"))?;
                leaves.push(leaf.to_string_lossy().into_owned());
                made.push(path);
            }
            std::fs::create_dir(&root).map_err(|e| format!("create {}: {e}", root.display()))?;
            if let Err(why) = fill(&dirs, &made, &format!("{token}\n"), kb) {
                return match sweep(&root, &leaves) {
                    Ok(()) => Err(why),
                    Err(cleanup) => Err(format!("{why}; cleanup: {cleanup}")),
                };
            }
            let listed: Vec<String> = made
                .iter()
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            let answer = json!({
                "path": root.to_string_lossy(),
                "token": token,
                "colour": colour,
                "files": listed,
            });
            store(
                &key,
                Held {
                    dir: Some(root),
                    leaves,
                    ..Held::default()
                },
            );
            Ok(answer)
        }
        "list" => {
            let root = owned(name, str_of(p, "sub"))?;
            let mut entries = Vec::new();
            walk(&root, "", &mut entries)?;
            entries.sort();
            Ok(json!({"path": root.to_string_lossy(), "entries": entries}))
        }
        "remove" => {
            let Some(object) = held(&key) else {
                return Ok(json!({"removed": false}));
            };
            let root = object
                .dir
                .ok_or_else(|| format!("`{name}` has no folder"))?;
            sweep(&root, &object.leaves)?;
            forget(&key);
            Ok(json!({"removed": true}))
        }
        other => Err(format!(
            "`action` must be make, list or remove, got `{other}`"
        )),
    }
}

fn clip_items(p: &Params) -> Result<Vec<Value>, String> {
    let items = p
        .get("items")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| "the step needs a non-empty `items` array".to_string())?;
    items
        .iter()
        .map(|item| {
            let mut out = item
                .as_object()
                .cloned()
                .ok_or_else(|| "each item is a table".to_string())?;
            let kind = req_str(&out, "type")?.to_string();
            match kind.as_str() {
                "text" | "secret" | "rich" => {
                    req_str(&out, "text")?;
                }
                "file" => {
                    let path = owned(req_str(&out, "folder")?, Some(req_str(&out, "file")?))?;
                    out.insert("path".into(), json!(path.to_string_lossy()));
                }
                other => return Err(format!("unknown clipboard item type `{other}`")),
            }
            Ok(Value::Object(out))
        })
        .collect()
}

fn save_clipboard(product: &Product, link: &mut Link, p: &Params) -> Result<(), String> {
    let dir = temp_folder(product, "clipboard")?;
    let args = json!({"file": dir.join("saved").to_string_lossy()});
    let saved = if cfg!(windows) {
        let body = format!("{}\n{}", win::CLIP_NATIVE, win::CLIP_SAVE);
        script(link, Lang::Ps, &body, &args, p)
    } else {
        script(link, Lang::Jxa, mac::CLIP_SAVE, &args, p)
    };
    if let Err(why) = saved {
        return match remove_made(&dir) {
            Ok(()) => Err(why),
            Err(cleanup) => Err(format!("{why}; cleanup: {cleanup}")),
        };
    }
    store(
        "clipboard",
        Held {
            dir: Some(dir),
            ..Held::default()
        },
    );
    Ok(())
}

fn clipboard(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("`qa_clipboard` runs only on Windows and macOS".to_string());
    }
    let key = "clipboard";
    match req_str(p, "action")? {
        "put" => {
            let items = clip_items(p)?;
            if held(key).is_none() {
                save_clipboard(product, link, p)?;
            }
            let count = items.len();
            let args = json!({ "items": items });
            if cfg!(windows) {
                script(link, Lang::Ps, win::CLIP_PUT, &args, p)?;
            } else {
                script(link, Lang::Jxa, mac::CLIP_PUT, &args, p)?;
            }
            Ok(json!({ "put": count }))
        }
        "read" => {
            need(key)?;
            if !cfg!(target_os = "macos") {
                return Err("`read` runs only on macOS".to_string());
            }
            script(link, Lang::Jxa, mac::CLIP_READ, &json!({}), p)
        }
        "restore" => {
            let Some(object) = held(key) else {
                return Ok(json!({"restored": false}));
            };
            let dir = object
                .dir
                .ok_or_else(|| "the saved clipboard has no folder".to_string())?;
            let file = dir.join("saved");
            let args = json!({"file": file.to_string_lossy()});
            let restored = if cfg!(windows) {
                let body = format!("{}\n{}", win::CLIP_NATIVE, win::CLIP_RESTORE);
                script(link, Lang::Ps, &body, &args, p)
            } else {
                script(link, Lang::Jxa, mac::CLIP_RESTORE, &args, p)
            };
            restored
                .map_err(|why| format!("{why}; the owner's clipboard is in {}", file.display()))?;
            remove_made(&dir)?;
            forget(key);
            Ok(json!({"restored": true}))
        }
        other => Err(format!(
            "`action` must be put, read or restore, got `{other}`"
        )),
    }
}

fn last_line(tail: &mut String) -> Option<String> {
    let end = tail.rfind('\n')?;
    let line = tail[..end].lines().next_back().map(str::to_string);
    tail.replace_range(..=end, "");
    line
}

fn open_window(product: &Product, link: &mut Link, key: &str, p: &Params) -> Result<Value, String> {
    if held(key).is_some() {
        return Err(format!("`{key}` is already open in this journey"));
    }
    let args = json!({
        "token": token(product)?,
        "x": u64_of(p, "x")?.unwrap_or(120),
        "y": u64_of(p, "y")?.unwrap_or(120),
        "width": u64_of(p, "width")?.unwrap_or(640),
        "height": u64_of(p, "height")?.unwrap_or(420),
    });
    let (lang, body) = if cfg!(windows) {
        (Lang::Ps, win::WINDOW)
    } else {
        (Lang::Jxa, mac::WINDOW)
    };
    let (program, list) = command(lang, compose(lang, &args, body))?;
    let child = link.start(&program.to_string_lossy(), &list, false, "qa-window")?;
    let ready = link.read(&child.id, "line", READY_MS).and_then(|answer| {
        let text = answer.get("text").and_then(Value::as_str).unwrap_or("");
        serde_json::from_str::<Value>(text.trim())
            .map_err(|e| format!("the scratch window did not become ready: {e}"))
    });
    match ready {
        Ok(info) => {
            store(
                key,
                Held {
                    info: info.clone(),
                    child: Some(child.id),
                    ..Held::default()
                },
            );
            Ok(info)
        }
        Err(why) => match link.kill(&child.id) {
            Ok(_) => Err(why),
            Err(cleanup) => Err(format!("{why}; cleanup: {cleanup}")),
        },
    }
}

fn read_window(link: &mut Link, key: &str) -> Result<Value, String> {
    let mut object = need(key)?;
    let child = object
        .child
        .clone()
        .ok_or_else(|| format!("`{key}` has no process"))?;
    let answer = link.read(&child, "any", 50)?;
    object
        .tail
        .push_str(answer.get("text").and_then(Value::as_str).unwrap_or(""));
    if let Some(line) = last_line(&mut object.tail) {
        object.state = serde_json::from_str(&line)
            .map_err(|e| format!("the window state is not JSON: {e}"))?;
    }
    let state = object.state.clone();
    store(key, object);
    if state.is_null() {
        return Err("the scratch window has not reported yet".to_string());
    }
    Ok(state)
}

fn window(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("`qa_window` runs only on Windows and macOS".to_string());
    }
    let key = format!("window:{}", req_str(p, "name")?);
    match req_str(p, "action")? {
        "open" => open_window(product, link, &key, p),
        "read" => read_window(link, &key),
        "close" => {
            let Some(object) = held(&key) else {
                return Ok(json!({"closed": false}));
            };
            if let Some(child) = object.child {
                link.kill(&child)?;
            }
            forget(&key);
            Ok(json!({"closed": true}))
        }
        other => Err(format!(
            "`action` must be open, read or close, got `{other}`"
        )),
    }
}

fn browser_path(browser: &str) -> Result<(PathBuf, &'static str), String> {
    let (tail, image): (&[&str], &'static str) = match browser {
        "edge" => (
            &["Microsoft", "Edge", "Application", "msedge.exe"],
            "msedge.exe",
        ),
        "chrome" => (
            &["Google", "Chrome", "Application", "chrome.exe"],
            "chrome.exe",
        ),
        other => return Err(format!("`browser` must be edge or chrome, got `{other}`")),
    };
    ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(rightkit_env::var_os)
        .map(|root| {
            tail.iter()
                .fold(PathBuf::from(root), |path, part| path.join(part))
        })
        .find(|path| path.is_file())
        .map(|path| (path, image))
        .ok_or_else(|| format!("{browser} is not installed"))
}

fn start_browser(
    product: &Product,
    link: &mut Link,
    key: &str,
    browser: &str,
    p: &Params,
) -> Result<(), String> {
    let (exe, image) = browser_path(browser)?;
    let token = token(product)?;
    let dir = temp_folder(product, "browser")?;
    let profile = dir.join("profile").to_string_lossy().into_owned();
    let mut object = Held {
        info: json!({"image": image, "prof": profile, "token": token}),
        dir: Some(dir.clone()),
        ..Held::default()
    };
    store(key, object.clone());
    let page = dir.join("page.html");
    std::fs::write(&page, win::PAGE.replace("TOKEN", &token))
        .map_err(|e| format!("write {}: {e}", page.display()))?;
    let url = format!("file:///{}", page.to_string_lossy().replace('\\', "/")).replace(' ', "%20");
    let private = if browser == "edge" {
        "--inprivate"
    } else {
        "--incognito"
    };
    let args = vec![
        format!("--user-data-dir={profile}"),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-sync".to_string(),
        "--new-window".to_string(),
        "--window-position=100,100".to_string(),
        "--window-size=900,700".to_string(),
        private.to_string(),
        url,
    ];
    let child = link.start(&exe.to_string_lossy(), &args, false, "qa-browser")?;
    object.child = Some(child.id);
    store(key, object.clone());
    let found = script(link, Lang::Ps, win::BROWSER_FIND, &object.info, p)?;
    if let Some(info) = object.info.as_object_mut() {
        info.insert("hwnds".into(), found["hwnds"].clone());
    }
    store(key, object);
    Ok(())
}

fn close_browser(link: &mut Link, key: &str, p: &Params) -> Result<bool, String> {
    let Some(mut object) = held(key) else {
        return Ok(false);
    };
    if let Some(child) = object.child.take() {
        link.kill(&child)?;
        store(key, object.clone());
    }
    script(link, Lang::Ps, win::BROWSER_STOP, &object.info, p)?;
    if let Some(dir) = &object.dir {
        remove_made(dir)?;
    }
    forget(key);
    Ok(true)
}

fn browser(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("`qa_browser` runs only on Windows".to_string());
    }
    let key = format!("browser:{}", req_str(p, "name")?);
    match req_str(p, "action")? {
        "open" => {
            if held(&key).is_some() {
                return Err(format!("`{key}` is already open in this journey"));
            }
            let wanted = req_str(p, "browser")?;
            if let Err(why) = start_browser(product, link, &key, wanted, p) {
                return match close_browser(link, &key, p) {
                    Ok(_) => Err(why),
                    Err(cleanup) => Err(format!("{why}; cleanup: {cleanup}")),
                };
            }
            Ok(need(&key)?.info)
        }
        "read" => {
            let info = need(&key)?.info;
            script(link, Lang::Ps, win::BROWSER_READ, &info, p)
        }
        "close" => Ok(json!({"closed": close_browser(link, &key, p)?})),
        other => Err(format!(
            "`action` must be open, read or close, got `{other}`"
        )),
    }
}

fn close_finder(link: &mut Link, info: &Value, p: &Params) -> Result<(), String> {
    script(link, Lang::Apple, mac::FINDER_CLOSE, info, p)?;
    Ok(())
}

fn open_finder(link: &mut Link, key: &str, p: &Params) -> Result<Value, String> {
    if held(key).is_some() {
        return Err(format!("`{key}` is already open in this journey"));
    }
    let folder = req_str(p, "folder")?;
    let path = owned(folder, str_of(p, "sub"))?;
    let mut info = json!({
        "path": path.to_string_lossy(),
        "root": root_of(folder)?.to_string_lossy(),
    });
    let before = script(link, Lang::Jxa, mac::FINDER_NUMBERS, &json!({}), p)?;
    let id = script(link, Lang::Apple, mac::FINDER_OPEN, &info, p)?;
    if let Some(map) = info.as_object_mut() {
        map.insert("id".into(), id);
    }
    let args = json!({ "before": before });
    let number = match script(link, Lang::Jxa, mac::FINDER_NEW, &args, p) {
        Ok(number) => number,
        Err(why) => {
            return match close_finder(link, &info, p) {
                Ok(()) => Err(why),
                Err(cleanup) => Err(format!("{why}; cleanup: {cleanup}")),
            };
        }
    };
    if let Some(map) = info.as_object_mut() {
        map.insert("hwnd".into(), number);
    }
    store(
        key,
        Held {
            info: info.clone(),
            ..Held::default()
        },
    );
    Ok(info)
}

fn folder_window(link: &mut Link, p: &Params) -> Result<Value, String> {
    if !cfg!(target_os = "macos") {
        return Err("`qa_folder_window` drives Finder and runs only on macOS".to_string());
    }
    let key = format!("folder_window:{}", req_str(p, "name")?);
    match req_str(p, "action")? {
        "open" => open_finder(link, &key, p),
        "read" => {
            let info = need(&key)?.info;
            script(link, Lang::Jxa, mac::FINDER_READ, &info, p)
        }
        "navigate" => {
            let mut args = need(&key)?.info;
            let target = owned(req_str(p, "folder")?, str_of(p, "sub"))?;
            if let Some(map) = args.as_object_mut() {
                map.insert("path".into(), json!(target.to_string_lossy()));
            }
            script(link, Lang::Jxa, mac::FINDER_NAVIGATE, &args, p)
        }
        "close" => {
            let Some(object) = held(&key) else {
                return Ok(json!({"closed": false}));
            };
            close_finder(link, &object.info, p)?;
            forget(&key);
            Ok(json!({"closed": true}))
        }
        other => Err(format!(
            "`action` must be open, read, navigate or close, got `{other}`"
        )),
    }
}

fn numbers(value: &Value, count: usize, key: &str) -> Result<Vec<f64>, String> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
        .filter(|n| n.len() == count)
        .ok_or_else(|| format!("`{key}` must be {count} numbers"))
}

fn point(p: &Params, prefix: &str) -> Result<Value, String> {
    if let Some(at) = p.get(prefix) {
        let n = numbers(at, 2, prefix)?;
        return Ok(json!([n[0].round(), n[1].round()]));
    }
    let boxed = format!("{prefix}_box");
    if let Some(value) = p.get(&boxed) {
        let n = numbers(value, 4, &boxed)?;
        return Ok(json!([
            (n[0] + n[2] / 2.0).round(),
            (n[1] + n[3] / 2.0).round()
        ]));
    }
    Err(format!("the step needs `{prefix}` or `{prefix}_box`"))
}

fn input(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    let action = req_str(p, "action")?;
    let mut args = Map::new();
    args.insert("action".into(), json!(action));
    match action {
        "middle_click" if cfg!(windows) => {
            args.insert("from".into(), point(p, "at")?);
        }
        "drag" if cfg!(windows) => {
            args.insert("from".into(), point(p, "from")?);
            args.insert("to".into(), point(p, "to")?);
        }
        "click" if cfg!(target_os = "macos") => {
            args.insert("from".into(), point(p, "at")?);
        }
        "key" if cfg!(target_os = "macos") => {
            args.insert("keys".into(), json!(req_str(p, "keys")?));
        }
        other => {
            return Err(format!(
                "`qa_input` sends middle_click and drag on Windows, click and key on macOS, not `{other}` here"
            ));
        }
    }
    let mut windows: Vec<u64> = Vec::new();
    let mut pids: Vec<u64> = Vec::new();
    for object in lock(&HELD).values() {
        let info = &object.info;
        windows.extend(info["hwnd"].as_u64());
        windows.extend(
            info["hwnds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64),
        );
        pids.extend(info["pid"].as_u64());
    }
    let recent = lock(&LAST_INPUT).is_some_and(|at| at.elapsed() < OWN_INPUT);
    args.insert("windows".into(), json!(windows));
    args.insert("pids".into(), json!(pids));
    args.insert("idle".into(), json!(!recent));
    args.insert("app".into(), json!(product.name));
    args.insert("process".into(), json!(product.process));
    let args = Value::Object(args);
    if cfg!(windows) {
        script(link, Lang::Ps, win::INPUT, &args, p)?;
    } else {
        script(link, Lang::Jxa, mac::INPUT, &args, p)?;
    }
    *lock(&LAST_INPUT) = Some(Instant::now());
    Ok(json!({"sent": action}))
}

fn dialog(link: &mut Link, p: &Params) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("`qa_dialog` answers the Windows folder chooser only".to_string());
    }
    let target = owned(req_str(p, "folder")?, str_of(p, "sub"))?;
    let hub =
        u64_of(p, "hub_pid")?.ok_or_else(|| "the step needs the number `hub_pid`".to_string())?;
    let home = paths::user_home()?;
    let steps: Vec<String> = target
        .strip_prefix(&home)
        .map_err(|_| "the chooser is driven only to a folder under the home folder".to_string())?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let args = json!({
        "hub": hub,
        "home": home.to_string_lossy(),
        "steps": steps,
        "path": target.to_string_lossy(),
    });
    script(link, Lang::Ps, win::DIALOG, &args, p)
}

/// The scratch files, clipboard, windows, browser, input and chooser a journey makes and removes.
pub fn step(product: &Product, link: &mut Link, kind: &str, p: &Params) -> Result<Value, String> {
    match kind {
        "qa_files" => files(product, p),
        "qa_clipboard" => clipboard(product, link, p),
        "qa_window" => window(product, link, p),
        "qa_browser" => browser(product, link, p),
        "qa_folder_window" => folder_window(link, p),
        "qa_input" => input(product, link, p),
        "qa_dialog" => dialog(link, p),
        other => Err(format!("{} does not implement `{other}`", product.plugin)),
    }
}
