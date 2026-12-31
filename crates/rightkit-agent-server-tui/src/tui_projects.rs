//! Project home, pop-out sidebar, `/config` screen and goal chip helpers for
//! the inline TUI (D14, D15, D5, D6).
//!
//! Everything here is presentation data and pure helpers: the pickers reuse
//! the shared [`ListPicker`] widget, and every action they emit is executed
//! by `tui_host` through the [`crate::tui_host::TurnHost`] authority. Nothing
//! in this module owns a session, a route, or a store.

use std::collections::HashMap;

use rightkit_terminal_ui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rightkit_terminal_ui::nav::{ListPicker, PickerParams, SelectionItem};

/// One persisted chat (root session) as the browser lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEntry {
    pub id: String,
    pub title: String,
    /// Sortable ISO-ish timestamp of the last activity (may be empty).
    pub updated: String,
}

/// One project (workspace root) and its chats, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub root: String,
    pub label: String,
    pub chats: Vec<ChatEntry>,
}

/// A server of one's own as the wizard has it so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerDraft {
    pub name: String,
    pub address: String,
    /// `openai` or `anthropic`.
    pub protocol: String,
    pub key: Option<rightkit_terminal_ui::nav::SecretText>,
    /// The server's models and whether each is ticked.
    pub models: Vec<(String, bool)>,
}

/// What accepting a row does. Executed by the drive loop, never here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickAction {
    /// Enter (or start a chat in) the project at this root.
    EnterProject(String),
    /// Resume this persisted chat.
    OpenChat(String),
    /// Change one `[tui]` setting: key, new value.
    SetConfig(String, String),
    /// Open the provider screen (keys, sign-in, vendor programs).
    OpenProviders,
    /// Start the ChatGPT sign-in: an address and a code, no browser needed.
    SignInChatGpt,
    /// Ask for the address of a server of one's own.
    AddServer,
    /// The address was asked; the model name is next.
    ServerAddress(ServerDraft),
    /// The model was asked for the server at this address: add it.
    ServerModel(ServerDraft),
    /// The wizard's other steps: the protocol is chosen, the key typed, a model ticked, all saved.
    ServerName,
    ServerKeyStep(ServerDraft),
    ServerKey(ServerDraft),
    ServerTick(ServerDraft, usize),
    ServerSave(ServerDraft),
    /// Keep this model as the default: `provider`, `model`.
    DefaultModel(String, String),
    /// Open the list where models are turned on and off.
    OpenModels,
    /// Turn one model off (`true`) or on again: `provider`, `model`.
    ModelSwitch(String, String, bool),
    /// Choose the model kept under this settings key.
    ChooseModel(String),
    /// Write one key of the settings file, or take it out, as `config set` / `unset` do.
    SetSetting(String, Option<String>),
    /// Show a line; nothing changes.
    Show(String),
    /// Show the end of the newest log file.
    ShowLog,
    /// Leave the first screen without setting anything up.
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Home,
    Sidebar,
    Config,
    /// The one screen a start with no provider opens.
    FirstRun,
    /// One typed line (a server address or a model name).
    Prompt,
    /// Pick the default model.
    DefaultModel,
    /// Models on and off, under `/config`.
    Models,
}

/// A [`ListPicker`] plus the action each row carries.
pub struct ActionPicker {
    pub kind: PickKind,
    pub picker: ListPicker,
    pub actions: Vec<PickAction>,
}

/// Resolved `[tui]` preferences the drive loop consumes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiSettings {
    /// `""`/`auto` follow the terminal; `dark`/`light` force it.
    pub theme: String,
    /// `""` auto-detect, else `bel` | `osc9` | `off`.
    pub notify: String,
    pub vim: bool,
    pub fullscreen: bool,
    pub copy_on_select: bool,
    pub always_copy_full_response: bool,
    pub agents_view_default: bool,
    /// Footer items to show; empty means all.
    pub statusline: Vec<String>,
    /// Action name (`sidebar`, `projects`, `config`) -> key spec (`ctrl+b`).
    pub keymap: HashMap<String, String>,
    /// Digit `1`..`9` -> text submitted (or slash command run) by Alt+<digit> on an empty composer.
    pub quick_slots: HashMap<String, String>,
    /// `[tui] statusline-command`: the program behind the footer item `script`; empty means none.
    pub statusline_command: String,
}

impl TuiSettings {
    pub fn from_config(config: &rightkit_agent_config::TuiConfig) -> Self {
        let norm = |s: &str| s.trim().to_ascii_lowercase();
        Self {
            theme: norm(&config.theme),
            notify: norm(&config.notify),
            vim: config.vim.unwrap_or(false),
            fullscreen: config.fullscreen.unwrap_or(false),
            copy_on_select: config.copy_on_select.unwrap_or(true),
            always_copy_full_response: config.always_copy_full_response.unwrap_or(false),
            agents_view_default: config.agents_view_default.unwrap_or(false),
            statusline: config
                .statusline
                .iter()
                .map(|s| norm(s))
                .filter(|s| !s.is_empty())
                .collect(),
            keymap: config
                .keymap
                .iter()
                .map(|(k, v)| (norm(k), norm(v)))
                .filter(|(k, v)| !k.is_empty() && !v.is_empty())
                .collect(),
            statusline_command: config.statusline_command.trim().to_string(),
            quick_slots: config
                .quick_slots
                .iter()
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .filter(|(k, v)| {
                    k.len() == 1 && matches!(k.as_bytes()[0], b'1'..=b'9') && !v.is_empty()
                })
                .collect(),
        }
    }

    /// The text bound to quick slot `digit` (`'1'..='9'`).
    pub fn quick_slot(&self, digit: char) -> Option<&str> {
        self.quick_slots.get(&digit.to_string()).map(String::as_str)
    }

    /// Whether a footer item is shown (`cwd`, `branch`, `model`, `ctx`,
    /// `cache`, `cost`, `goal`). An empty list shows everything.
    pub fn shows(&self, item: &str) -> bool {
        self.statusline.is_empty() || self.statusline.iter().any(|s| s == "all" || s == item)
    }

    /// The key spec bound to an action, with the shipped default.
    pub fn key_for(&self, action: &str) -> String {
        if let Some(spec) = self.keymap.get(action) {
            return spec.clone();
        }
        tui_action(action)
            .map(|spec| spec.default.to_string())
            .unwrap_or_default()
    }

    /// Problems with the loaded `[tui] keymap`, reported once at start rather
    /// than silently shadowed: an unknown action, a spec that is not a key,
    /// two actions on one chord, and a chord that the editor already owns
    /// (see [`EDITOR_CHORDS`]). A shipped default that deliberately shadows an
    /// editor chord ([`TuiActionSpec::shadows_editor`]) is not a problem; a
    /// user binding that does the same is.
    pub fn keymap_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut names: Vec<&String> = self.keymap.keys().collect();
        names.sort();
        for name in names {
            let spec = &self.keymap[name];
            if tui_action(name).is_none() {
                problems.push(format!(
                    "[tui.keymap] `{name}` is not a TUI action (use {})",
                    TUI_ACTIONS
                        .iter()
                        .map(|action| action.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            } else if !valid_key_spec(spec) {
                problems.push(format!(
                    "[tui.keymap] `{name} = {spec}` is not a key or chord such as ctrl+b"
                ));
            }
        }
        let mut bound: Vec<(&'static str, String)> = Vec::new();
        for action in TUI_ACTIONS {
            let spec = normalize_spec(&self.key_for(action.name));
            if spec.is_empty() {
                continue;
            }
            if let Some((other, _)) = bound.iter().find(|(_, taken)| *taken == spec) {
                problems.push(format!(
                    "[tui.keymap] `{}` and `{other}` are both bound to {spec}",
                    action.name
                ));
            }
            let user_bound = self.keymap.contains_key(action.name);
            let shipped_shadow = !user_bound && action.shadows_editor;
            if EDITOR_CHORDS.contains(&spec.as_str()) && !shipped_shadow {
                problems.push(format!(
                    "[tui.keymap] `{}` = {spec} collides with an editor key and would shadow it",
                    action.name
                ));
            }
            bound.push((action.name, spec));
        }
        problems
    }
}

/// One TUI-level action: a chord the session loop handles outside the editor.
/// Every one is remappable through `[tui] keymap` (pi `keybindings`, OpenCode
/// `keybinds`). `Ctrl+C` (interrupt/quit) is deliberately not here: a remap
/// must never remove the way out of a running turn.
pub struct TuiActionSpec {
    pub name: &'static str,
    pub default: &'static str,
    pub summary: &'static str,
    /// The shipped default deliberately wins over an editor chord.
    pub shadows_editor: bool,
}

/// The TUI actions and their shipped defaults.
///
/// Ctrl+P decision: the editor owns Ctrl+P (move up in the draft and history,
/// `docs/user/tui.md`). Alt+P opens the model picker, as Option+P / Alt+P does in
/// Claude Code (bogusyogi/coderight#259). `projects` ships unbound: Ctrl+B
/// (the sidebar) and `/projects` reach it, and no comparable agent CLI binds a
/// projects chord. The plan view is the `/plan` command.
/// `sidebar` keeps Ctrl+B, a deliberate shadow of the editor's move-left (Left
/// does the same), and so do the approval chords while a card is on screen
/// (`approve` Ctrl+Y, `deny` Ctrl+N: the card owns the keyboard).
pub const TUI_ACTIONS: &[TuiActionSpec] = &[
    TuiActionSpec {
        name: "sidebar",
        default: "ctrl+b",
        summary: "Toggle the project and chat sidebar.",
        shadows_editor: true,
    },
    TuiActionSpec {
        name: "model",
        default: "alt+p",
        summary: "Open the model picker.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "projects",
        default: "",
        summary: "Open the projects home (unbound by default; Ctrl+B and /projects reach it).",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "config",
        default: "f2",
        summary: "Open TUI settings.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "clear_screen",
        default: "ctrl+l",
        summary: "Clear and repaint the screen.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "suspend",
        default: "ctrl+z",
        summary: "Suspend the TUI to the shell (Unix).",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "transcript",
        default: "ctrl+t",
        summary: "Open the transcript viewer, or focus the agents strip.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "expand_output",
        default: "ctrl+o",
        summary: "Expand the last collapsed tool output.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "copy_select",
        default: "ctrl+up",
        summary: "Select an assistant message to copy.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "approve",
        default: "ctrl+y",
        summary: "Approve the open approval card.",
        shadows_editor: true,
    },
    TuiActionSpec {
        name: "deny",
        default: "ctrl+n",
        summary: "Deny the open approval card.",
        shadows_editor: true,
    },
    // The pane chords (A021-2). Alt+B and Alt+D shadow the editor's word-left and
    // delete-word-right on purpose, as they did before they were remappable.
    TuiActionSpec {
        name: "observability",
        default: "alt+o",
        summary: "Show the observability pane (tokens, cache, rate limit, tools).",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "ci_band",
        default: "alt+b",
        summary: "Show the PR and CI band.",
        shadows_editor: true,
    },
    TuiActionSpec {
        name: "diff_open",
        default: "alt+d",
        summary: "Load the workspace diff and show the current hunk.",
        shadows_editor: true,
    },
    // Issue #535: letters, so a terminal without the extended key protocol can
    // send them (`ESC j`, `ESC k`). Alt+[ is `ESC [` there, the start of every
    // control sequence. Alt+] and Alt+[ stay as extra chords: `tui_panes.rs`
    // `LEGACY_HUNK_CHORDS`.
    TuiActionSpec {
        name: "hunk_next",
        default: "alt+j",
        summary: "Next hunk of the loaded diff.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "hunk_prev",
        default: "alt+k",
        summary: "Previous hunk of the loaded diff.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "hunk_accept",
        default: "alt+a",
        summary: "Accept the current hunk.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "hunk_revert",
        default: "alt+r",
        summary: "Revert the current hunk (asks first).",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "collapse_turns",
        default: "alt+c",
        summary: "Fold or unfold the tool output of finished turns.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "effort_up",
        default: "alt+.",
        summary: "Raise the reasoning effort one step.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "effort_down",
        default: "alt+,",
        summary: "Lower the reasoning effort one step.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "help",
        default: "?",
        summary: "Open the command list (only on an empty composer).",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "side",
        default: "alt+/",
        summary: "Start a side question (`/side `) in the composer.",
        shadows_editor: false,
    },
    TuiActionSpec {
        name: "raw",
        default: "ctrl+alt+r",
        summary: "Switch between the full layout and append-only raw output.",
        shadows_editor: false,
    },
];

/// The spec of one TUI action by name.
pub fn tui_action(name: &str) -> Option<&'static TuiActionSpec> {
    TUI_ACTIONS.iter().find(|action| action.name == name)
}

/// The chords the editor binds by default (`crates/tui/src/composer/keymap.rs`
/// defaults). A TUI action bound to one of these shadows the editor key.
pub const EDITOR_CHORDS: &[&str] = &[
    "ctrl+a",
    "ctrl+b",
    "ctrl+d",
    "ctrl+e",
    "ctrl+f",
    "ctrl+h",
    "ctrl+j",
    "ctrl+k",
    "ctrl+m",
    "ctrl+n",
    "ctrl+p",
    "ctrl+r",
    "ctrl+s",
    "ctrl+u",
    "ctrl+w",
    "ctrl+y",
    "ctrl+backspace",
    "ctrl+delete",
    "alt+b",
    "alt+f",
    "alt+d",
    "alt+enter",
    "alt+backspace",
    "alt+delete",
];

/// A spec in the canonical lower-case, trimmed, `+`-joined form.
fn normalize_spec(spec: &str) -> String {
    spec.split('+')
        .map(|part| part.trim().to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("+")
}

/// Mutable TUI-side state for these surfaces; one field on `SessionState`.
#[derive(Default)]
pub struct ProjUi {
    pub picker: Option<ActionPicker>,
    pub settings: TuiSettings,
    /// Theme/notify changed; the drive loop re-derives them once.
    pub settings_dirty: bool,
    /// The home screen opened before any chats were known; refill when ready.
    pub home_refresh: bool,
    /// The first screen of a machine with no provider is being answered.
    pub first_run: bool,
}

// ---------------------------------------------------------------------------
// Key specs
// ---------------------------------------------------------------------------

/// Whether `key` is the chord `spec` (`ctrl+b`, `alt+p`, `f2`, `ctrl+shift+x`).
pub fn key_matches(spec: &str, key: &KeyEvent) -> bool {
    let spec = spec.trim().to_ascii_lowercase();
    if spec.is_empty() {
        return false;
    }
    let mut want = KeyModifiers::NONE;
    let mut code: Option<KeyCode> = None;
    for part in spec.split('+') {
        match part.trim() {
            "ctrl" | "control" => want |= KeyModifiers::CONTROL,
            "alt" | "meta" | "opt" | "option" => want |= KeyModifiers::ALT,
            "shift" => want |= KeyModifiers::SHIFT,
            "tab" => code = Some(KeyCode::Tab),
            "enter" | "return" => code = Some(KeyCode::Enter),
            "esc" | "escape" => code = Some(KeyCode::Esc),
            "space" => code = Some(KeyCode::Char(' ')),
            "up" => code = Some(KeyCode::Up),
            "down" => code = Some(KeyCode::Down),
            "left" => code = Some(KeyCode::Left),
            "right" => code = Some(KeyCode::Right),
            "home" => code = Some(KeyCode::Home),
            "end" => code = Some(KeyCode::End),
            "pageup" => code = Some(KeyCode::PageUp),
            "pagedown" => code = Some(KeyCode::PageDown),
            "backspace" => code = Some(KeyCode::Backspace),
            "delete" => code = Some(KeyCode::Delete),
            name if name.starts_with('f')
                && name.len() > 1
                && name[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                code = name[1..].parse::<u8>().ok().map(KeyCode::F);
            }
            name if name.chars().count() == 1 => code = name.chars().next().map(KeyCode::Char),
            _ => return false,
        }
    }
    let Some(code) = code else { return false };
    let have = key.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
    let code_ok = match (key.code, code) {
        (KeyCode::Char(a), KeyCode::Char(b)) => a.to_ascii_lowercase() == b,
        (a, b) => a == b,
    };
    if !code_ok {
        return false;
    }
    // Shift is part of the character itself for printable keys.
    if matches!(code, KeyCode::Char(_)) {
        (have - KeyModifiers::SHIFT) == (want - KeyModifiers::SHIFT)
    } else {
        have == want
    }
}

fn valid_key_spec(spec: &str) -> bool {
    let mut key_count = 0;
    for part in spec.split('+').map(str::trim) {
        match part {
            "ctrl" | "control" | "alt" | "meta" | "opt" | "option" | "shift" => {}
            "tab" | "enter" | "return" | "esc" | "escape" | "space" | "up" | "down" | "left"
            | "right" | "home" | "end" | "pageup" | "pagedown" | "backspace" | "delete" => {
                key_count += 1
            }
            name if name.starts_with('f') && name.len() > 1 => {
                if !name[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) {
                    return false;
                }
                key_count += 1;
            }
            name if name.chars().count() == 1 => key_count += 1,
            _ => return false,
        }
    }
    key_count == 1
}

// ---------------------------------------------------------------------------
// Project / chat browser
// ---------------------------------------------------------------------------

/// Directory display label: the last path component.
pub fn project_label(root: &str) -> String {
    std::path::Path::new(root)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root.to_string())
}

fn norm_path(path: &str) -> String {
    path.trim()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Whether two roots name the same directory (separator/case tolerant).
pub fn same_root(a: &str, b: &str) -> bool {
    norm_path(a) == norm_path(b)
}

/// Whether the typed filter text reads as a folder path rather than a search.
pub fn looks_like_path(query: &str) -> bool {
    let q = query.trim();
    q.starts_with('~')
        || q.contains('/')
        || q.contains('\\')
        || (q.len() >= 2 && q.as_bytes()[1] == b':')
}

/// Expand a leading `~` against the home directory.
pub fn expand_path(path: &str) -> String {
    let p = path.trim();
    if let Some(rest) = p.strip_prefix('~') {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(std::path::PathBuf::from);
        if let Some(home) = home {
            let rest = rest.trim_start_matches(['/', '\\']);
            return home.join(rest).display().to_string();
        }
    }
    p.to_string()
}

fn short_time(updated: &str) -> String {
    updated.replace('T', " ").chars().take(16).collect()
}

/// Order projects: the current one first, then by latest chat activity.
fn ordered(mut projects: Vec<ProjectEntry>, current: Option<&str>) -> Vec<ProjectEntry> {
    for project in &mut projects {
        project.chats.sort_by(|a, b| b.updated.cmp(&a.updated));
    }
    projects.sort_by(|a, b| {
        let a_cur = current.is_some_and(|c| same_root(c, &a.root));
        let b_cur = current.is_some_and(|c| same_root(c, &b.root));
        b_cur
            .cmp(&a_cur)
            .then_with(|| {
                let a_last = a.chats.first().map(|c| c.updated.as_str()).unwrap_or("");
                let b_last = b.chats.first().map(|c| c.updated.as_str()).unwrap_or("");
                b_last.cmp(a_last)
            })
            .then_with(|| a.label.cmp(&b.label))
    });
    projects
}

/// The launch home screen: recent projects, then recent chats across ALL
/// projects. The project containing the launch directory is first and
/// preselected, so Enter goes straight in.
pub fn build_home(
    projects: Vec<ProjectEntry>,
    current_dir: Option<&str>,
    active_session: Option<&str>,
) -> ActionPicker {
    // The launch folder is always offered, enrolled or not.
    let mut projects = projects;
    if let Some(dir) = current_dir {
        if !projects.iter().any(|p| same_root(&p.root, dir)) {
            projects.push(ProjectEntry {
                root: dir.to_string(),
                label: project_label(dir),
                chats: Vec::new(),
            });
        }
    }
    let projects = ordered(projects, current_dir);
    let mut items: Vec<SelectionItem> = Vec::new();
    let mut actions: Vec<PickAction> = Vec::new();
    for project in &projects {
        let is_current = current_dir.is_some_and(|c| same_root(c, &project.root));
        let mut description = project.root.clone();
        if is_current {
            description.push_str("  (this folder)");
        }
        items.push(
            SelectionItem::new(format!("Project  {}", project.label))
                .description(description)
                .search_value(format!("{} {}", project.label, project.root))
                .current(is_current),
        );
        actions.push(PickAction::EnterProject(project.root.clone()));
    }
    let mut chats: Vec<(&ProjectEntry, &ChatEntry)> = projects
        .iter()
        .flat_map(|p| p.chats.iter().map(move |c| (p, c)))
        .filter(|(_, c)| active_session.is_none_or(|id| id != c.id))
        .collect();
    chats.sort_by(|a, b| b.1.updated.cmp(&a.1.updated));
    for (project, chat) in chats.into_iter().take(15) {
        items.push(
            SelectionItem::new(format!("Chat  {}", chat.title))
                .description(format!("{} · {}", project.label, short_time(&chat.updated)))
                .search_value(format!("{} {}", chat.title, project.label)),
        );
        actions.push(PickAction::OpenChat(chat.id.clone()));
    }
    let initial = projects
        .iter()
        .position(|p| current_dir.is_some_and(|c| same_root(c, &p.root)))
        .or(Some(0))
        .filter(|_| !items.is_empty());
    let mut params = PickerParams::picker(
        40,
        format!(
            "{} · choose a project or chat",
            rightkit_agent_config::app_name()
        ),
        items,
    );
    params.subtitle = Some(
        "Enter opens · type to filter · type a folder path + Enter to add one · Esc stays"
            .to_string(),
    );
    params.initial_selected_idx = initial;
    params.footer_hint = Some("↑/↓ select · Enter open · Esc stay in this folder".to_string());
    ActionPicker {
        kind: PickKind::Home,
        picker: ListPicker::new(params),
        actions,
    }
}

/// The Ctrl+B sidebar: every project with its chats underneath.
pub fn build_sidebar(
    projects: Vec<ProjectEntry>,
    current_dir: Option<&str>,
    active_session: Option<&str>,
) -> ActionPicker {
    let projects = ordered(projects, current_dir);
    let mut items: Vec<SelectionItem> = Vec::new();
    let mut actions: Vec<PickAction> = Vec::new();
    let mut initial: Option<usize> = None;
    for project in &projects {
        let is_current = current_dir.is_some_and(|c| same_root(c, &project.root));
        items.push(
            SelectionItem::new(format!("▾ {}", project.label))
                .description(project.root.clone())
                .search_value(format!("{} {}", project.label, project.root))
                .current(is_current),
        );
        actions.push(PickAction::EnterProject(project.root.clone()));
        for chat in project.chats.iter().take(20) {
            if active_session.is_some_and(|id| id == chat.id) {
                initial = Some(items.len());
            }
            items.push(
                SelectionItem::new(format!("   {}", chat.title))
                    .description(format!("   {}", short_time(&chat.updated)))
                    .search_value(format!("{} {}", chat.title, project.label))
                    .current(active_session.is_some_and(|id| id == chat.id)),
            );
            actions.push(PickAction::OpenChat(chat.id.clone()));
        }
    }
    let mut params = PickerParams::picker(41, "Projects", items);
    params.subtitle =
        Some("Enter on a project starts a new chat there; Enter on a chat opens it".to_string());
    params.initial_selected_idx = initial;
    params.footer_hint = Some("↑/↓ select · Enter switch · Esc/Ctrl+B close".to_string());
    ActionPicker {
        kind: PickKind::Sidebar,
        picker: ListPicker::new(params),
        actions,
    }
}

// ---------------------------------------------------------------------------
// First screen of a machine with no provider
// ---------------------------------------------------------------------------

/// Add a key, sign in, use a vendor program, or add a server of one's own.
pub fn build_first_run() -> ActionPicker {
    let rows = [
        (
            "Add an API key          OpenRouter, Anthropic and others",
            PickAction::OpenProviders,
        ),
        (
            "Sign in with ChatGPT    shows an address and a code",
            PickAction::SignInChatGpt,
        ),
        (
            "Use Claude Code or AGY  your own install of their program",
            PickAction::OpenProviders,
        ),
        (
            "Add my own server       an OpenAI-compatible address",
            PickAction::AddServer,
        ),
        ("Skip", PickAction::Skip),
    ];
    let mut params = PickerParams::picker(
        43,
        "No model provider is set up yet",
        rows.iter()
            .map(|(label, _)| SelectionItem::new(*label))
            .collect(),
    );
    params.is_searchable = false;
    params.footer_hint = Some("↑/↓ select · Enter choose · Esc skip".to_string());
    ActionPicker {
        kind: PickKind::FirstRun,
        picker: ListPicker::new(params),
        actions: rows.into_iter().map(|(_, action)| action).collect(),
    }
}

/// One line to type, on the list widget: what is typed is the answer, and the single row stays
/// under any answer because every character matches it.
pub fn build_prompt(title: &str, help: &str, then: PickAction) -> ActionPicker {
    let any: String = (' '..='~').collect();
    let secret = matches!(then, PickAction::ServerKey(_));
    let mut params = PickerParams::picker(
        44,
        title,
        vec![
            SelectionItem::new("Enter to continue").search_value(any.repeat(if secret {
                512
            } else {
                96
            })),
        ],
    );
    params.subtitle = Some(help.to_string());
    params.footer_hint = Some("type, then Enter · Esc cancel".to_string());
    params.secret = secret;
    ActionPicker {
        kind: PickKind::Prompt,
        picker: ListPicker::new(params),
        actions: vec![then],
    }
}

/// The wizard's protocol question.
pub fn build_server_protocol(draft: ServerDraft) -> ActionPicker {
    let rows = [
        ("openai      OpenAI-compatible", "openai"),
        ("anthropic   Anthropic-compatible", "anthropic"),
    ];
    let mut params = PickerParams::picker(
        46,
        "Protocol",
        rows.iter()
            .map(|(label, _)| SelectionItem::new(*label))
            .collect(),
    );
    params.is_searchable = false;
    ActionPicker {
        kind: PickKind::Prompt,
        picker: ListPicker::new(params),
        actions: rows
            .into_iter()
            .map(|(_, protocol)| {
                PickAction::ServerKeyStep(ServerDraft {
                    protocol: protocol.to_string(),
                    ..draft.clone()
                })
            })
            .collect(),
    }
}

/// The server's own models with ticks. The cursor starts on Save, so Enter saves.
pub fn build_server_models(draft: ServerDraft, cursor: Option<usize>) -> ActionPicker {
    let mut items: Vec<SelectionItem> = draft
        .models
        .iter()
        .map(|(model, on)| SelectionItem::new(model.clone()).checked(*on))
        .collect();
    let mut actions: Vec<PickAction> = (0..items.len())
        .map(|row| PickAction::ServerTick(draft.clone(), row))
        .collect();
    let save = items.len();
    items.push(SelectionItem::new("Save"));
    let count = draft.models.len();
    actions.push(PickAction::ServerSave(draft));
    let mut params = PickerParams::picker(47, "Models", items);
    params.subtitle = Some(format!("{count} models on the server"));
    params.footer_hint = Some("Enter on a model ticks it · Save keeps the ticked ones".to_string());
    params.initial_selected_idx = Some(cursor.unwrap_or(save));
    params.is_searchable = false;
    ActionPicker {
        kind: PickKind::Prompt,
        picker: ListPicker::new(params),
        actions,
    }
}

/// The models that are on, to keep one as the default. Type to filter.
pub fn build_default_model(rows: &[(String, String, bool)], notice: Option<&str>) -> ActionPicker {
    let mut items = Vec::new();
    let mut actions = Vec::new();
    for (provider, model, on) in rows.iter().filter(|row| row.2) {
        debug_assert!(*on);
        items.push(SelectionItem::new(format!("{provider}/{model}")));
        actions.push(PickAction::DefaultModel(provider.clone(), model.clone()));
    }
    let mut params = PickerParams::picker(45, "Default model", items);
    params.subtitle = notice.map(str::to_string);
    params.footer_hint = Some("type to filter · Enter keeps it · Esc later".to_string());
    ActionPicker {
        kind: PickKind::DefaultModel,
        picker: ListPicker::new(params),
        actions,
    }
}

// ---------------------------------------------------------------------------
// /config screen
// ---------------------------------------------------------------------------

fn next_in<'a>(values: &[&'a str], current: &str) -> &'a str {
    let at = values
        .iter()
        .position(|v| *v == current)
        .unwrap_or(values.len() - 1);
    values[(at + 1) % values.len()]
}

/// One row of `/config`: section, name, value, and the layer the value comes from.
pub fn setting_row(section: &str, name: &str, value: &str, from: &str) -> String {
    let value: String = if value.chars().count() > 46 {
        value.chars().take(45).chain(['…']).collect()
    } else {
        value.to_string()
    };
    format!("{section:<12} {name:<22} {value:<46} {from}")
        .trim_end()
        .to_string()
}

/// `/config`: the one settings screen. The host's rows (providers, models, defaults, permissions,
/// logging, usage) come first, then how the terminal looks. Typing filters every row.
pub fn build_settings(
    rows: Vec<(String, PickAction)>,
    settings: &TuiSettings,
    notice: Option<&str>,
) -> ActionPicker {
    let (mut items, mut actions): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .map(|(text, action)| (SelectionItem::new(text), action))
        .unzip();
    let (look_items, look_actions) = look_rows(settings);
    items.extend(look_items);
    actions.extend(look_actions);
    let mut params = PickerParams::picker(42, "Settings", items);
    params.subtitle = notice.map(str::to_string);
    params.footer_hint = Some("type to filter · ↑/↓ select · Enter change · Esc close".to_string());
    ActionPicker {
        kind: PickKind::Config,
        picker: ListPicker::new(params),
        actions,
    }
}

/// Models on and off. Enter or Space flips the row.
pub fn build_models(rows: &[(String, String, bool)]) -> ActionPicker {
    let mut items = Vec::new();
    let mut actions = Vec::new();
    for (provider, model, on) in rows {
        items.push(SelectionItem::new(format!("{provider}/{model}")).checked(*on));
        actions.push(PickAction::ModelSwitch(
            provider.clone(),
            model.clone(),
            *on,
        ));
    }
    let mut params = PickerParams::picker(46, "Settings · Models", items);
    params.subtitle = Some(if rows.is_empty() {
        "No provider is ready yet: add a key or sign in first.".to_string()
    } else {
        "A model that is off is not listed and not used.".to_string()
    });
    params.footer_hint = Some("type to filter · Space on/off · Esc back".to_string());
    ActionPicker {
        kind: PickKind::Models,
        picker: ListPicker::new(params),
        actions,
    }
}

/// The helper or the plan model: any model that is on, or none.
pub fn build_choose_model(key: &str, title: &str, rows: &[(String, String, bool)]) -> ActionPicker {
    let mut items = vec![SelectionItem::new("none (leave it to the default)")];
    let mut actions = vec![PickAction::SetSetting(key.to_string(), None)];
    for (provider, model, _) in rows.iter().filter(|row| row.2) {
        items.push(SelectionItem::new(format!("{provider}/{model}")));
        actions.push(PickAction::SetSetting(key.to_string(), Some(model.clone())));
    }
    let mut params = PickerParams::picker(47, title, items);
    params.footer_hint = Some("type to filter · Enter keeps it · Esc back".to_string());
    ActionPicker {
        kind: PickKind::DefaultModel,
        picker: ListPicker::new(params),
        actions,
    }
}

/// The `[tui]` rows: Enter cycles or toggles one and persists it in the user `config.toml`.
fn look_rows(settings: &TuiSettings) -> (Vec<SelectionItem>, Vec<PickAction>) {
    let theme = if settings.theme.is_empty() {
        "auto"
    } else {
        settings.theme.as_str()
    };
    let notify = if settings.notify.is_empty() {
        "auto"
    } else {
        settings.notify.as_str()
    };
    let vim = if settings.vim { "on" } else { "off" };
    let status_now =
        if settings.statusline.is_empty() || settings.statusline.iter().any(|v| v == "all") {
            "all".to_string()
        } else {
            settings.statusline.join(",")
        };
    let mut items = Vec::new();
    let mut actions = Vec::new();
    for (key, label, enabled) in [
        ("fullscreen", "fullscreen chat", settings.fullscreen),
        ("copy-on-select", "copy on select", settings.copy_on_select),
        (
            "always-copy-full-response",
            "always copy full response",
            settings.always_copy_full_response,
        ),
        (
            "agents-view-default",
            "open agents view by default",
            settings.agents_view_default,
        ),
    ] {
        items.push(SelectionItem::new(setting_row(
            "Look",
            label,
            if enabled { "on" } else { "off" },
            "",
        )));
        actions.push(PickAction::SetConfig(
            key.into(),
            if enabled { "off" } else { "on" }.into(),
        ));
    }
    items.push(SelectionItem::new(setting_row("Look", "theme", theme, "")));
    actions.push(PickAction::SetConfig(
        "theme".into(),
        next_in(&["auto", "dark", "light"], theme).to_string(),
    ));
    items.push(SelectionItem::new(setting_row(
        "Look", "notify", notify, "",
    )));
    actions.push(PickAction::SetConfig(
        "notify".into(),
        next_in(&["auto", "bel", "osc9", "off"], notify).to_string(),
    ));
    items.push(SelectionItem::new(setting_row("Look", "vim", vim, "")));
    actions.push(PickAction::SetConfig(
        "vim".into(),
        if settings.vim { "off" } else { "on" }.to_string(),
    ));
    items.push(SelectionItem::new(setting_row(
        "Look",
        "statusline",
        &status_now,
        "",
    )));
    let status_next =
        if settings.statusline.is_empty() || settings.statusline.iter().any(|v| v == "all") {
            "model,ctx,goal".to_string()
        } else {
            "all".to_string()
        };
    actions.push(PickAction::SetConfig("statusline".into(), status_next));
    for (index, spec) in TUI_ACTIONS.iter().enumerate() {
        let action = spec.name;
        let current = settings.key_for(action);
        // Enter flips between the shipped default and a function key no editor
        // chord uses; any other key is set in `[tui.keymap]`.
        let alternate = format!("f{}", 5 + index % 20);
        let next = if current == spec.default {
            alternate
        } else {
            spec.default.to_string()
        };
        items.push(SelectionItem::new(setting_row(
            "Keys", action, &current, "",
        )));
        let _ = spec.summary;
        actions.push(PickAction::SetConfig(format!("keymap.{action}"), next));
    }
    (items, actions)
}

/// Applies one validated TUI setting to `config`; the error names an unknown key or bad value.
pub fn apply_tui_setting(
    config: &mut rightkit_agent_config::HostConfig,
    key: &str,
    value: &str,
) -> Result<(), String> {
    match key {
        "theme"
            if ["", "auto", "dark", "light"]
                .contains(&value.trim().to_ascii_lowercase().as_str()) =>
        {
            config.tui.theme = value.trim().to_ascii_lowercase()
        }
        "notify"
            if ["", "auto", "bel", "osc9", "off"]
                .contains(&value.trim().to_ascii_lowercase().as_str()) =>
        {
            config.tui.notify = value.trim().to_ascii_lowercase()
        }
        "vim" => {
            config.tui.vim = Some(matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "true" | "yes" | "1"
            ))
        }
        "fullscreen" => {
            config.tui.fullscreen = Some(matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "true" | "yes" | "1"
            ))
        }
        "copy-on-select" => {
            config.tui.copy_on_select = Some(matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "true" | "yes" | "1"
            ))
        }
        "always-copy-full-response" => {
            config.tui.always_copy_full_response = Some(matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "true" | "yes" | "1"
            ))
        }
        "agents-view-default" => {
            config.tui.agents_view_default = Some(matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "true" | "yes" | "1"
            ))
        }
        "statusline" => {
            config.tui.statusline = if value.trim().eq_ignore_ascii_case("all") {
                vec!["all".to_string()]
            } else {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_ascii_lowercase)
                    .collect()
            };
        }
        action_key
            if action_key.starts_with("keymap.")
                && tui_action(action_key.strip_prefix("keymap.").unwrap_or_default()).is_some() =>
        {
            let action = key.strip_prefix("keymap.").unwrap_or_default();
            config
                .tui
                .keymap
                .insert(action.to_string(), value.trim().to_ascii_lowercase());
        }
        _ => return Err(format!("invalid TUI setting `{key}` or value `{value}`")),
    }
    Ok(())
}

/// Validate and normalise one `/config` / `/theme` / `/vim` value into the
/// TOML value stored under `[tui]`.
pub fn config_value(key: &str, value: &str) -> Result<toml::Value, String> {
    let v = value.trim().to_ascii_lowercase();
    match key {
        "theme" => match v.as_str() {
            "auto" | "" => Ok(toml::Value::String(String::new())),
            "dark" | "light" => Ok(toml::Value::String(v)),
            _ => Err("theme must be auto, dark or light".into()),
        },
        "notify" => match v.as_str() {
            "auto" | "" => Ok(toml::Value::String(String::new())),
            "bel" | "osc9" | "off" => Ok(toml::Value::String(v)),
            _ => Err("notify must be auto, bel, osc9 or off".into()),
        },
        "vim" => match v.as_str() {
            "on" | "true" | "1" | "yes" => Ok(toml::Value::Boolean(true)),
            "off" | "false" | "0" | "no" => Ok(toml::Value::Boolean(false)),
            _ => Err("vim must be on or off".into()),
        },
        "fullscreen" | "copy-on-select" | "always-copy-full-response" | "agents-view-default" => match v.as_str() {
            "on" | "true" | "1" | "yes" => Ok(toml::Value::Boolean(true)),
            "off" | "false" | "0" | "no" => Ok(toml::Value::Boolean(false)),
            _ => Err(format!("{key} must be on or off")),
        },
        "statusline" => {
            if v == "all" || v.is_empty() {
                return Ok(toml::Value::Array(vec![toml::Value::String(
                    "all".to_string(),
                )]));
            }
            let known = ["cwd", "branch", "model", "ctx", "cost", "cache", "goal"];
            let mut out = Vec::new();
            for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !known.contains(&item) {
                    return Err(format!(
                        "unknown statusline item `{item}` (use {})",
                        known.join(", ")
                    ));
                }
                out.push(toml::Value::String(item.to_string()));
            }
            Ok(toml::Value::Array(out))
        }
        action_key if action_key.starts_with("keymap.")
            && tui_action(action_key.strip_prefix("keymap.").unwrap_or_default()).is_some() =>
        {
            if valid_key_spec(&v) {
                Ok(toml::Value::String(v))
            } else {
                Err("keymap value must be a key or chord such as ctrl+b".into())
            }
        }
        other => Err(format!(
            "`{other}` is not an editable setting (theme, notify, vim, fullscreen, copy-on-select, always-copy-full-response, agents-view-default, statusline)"
        )),
    }
}

/// `<state root>/config.toml` (`rightkit_agent_config::state_root()`).
pub fn user_config_path() -> Option<std::path::PathBuf> {
    Some(rightkit_agent_config::state_root()?.join("config.toml"))
}

// ---------------------------------------------------------------------------
// Goal
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalCmd {
    Show,
    Set(String),
    Edit(String),
    Pause,
    Resume,
    Clear,
}

/// Parse `/goal` arguments: bare shows; `set|edit <text>`; `pause`,
/// `resume`, `clear`; anything else is the goal text itself.
pub fn parse_goal_args(rest: &str) -> Result<GoalCmd, String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Ok(GoalCmd::Show);
    }
    let (head, tail) = match rest.split_once(char::is_whitespace) {
        Some((h, t)) => (h, t.trim()),
        None => (rest, ""),
    };
    match head.to_ascii_lowercase().as_str() {
        "set" | "new" => {
            if tail.is_empty() {
                Err("usage: /goal set <what you want achieved>".into())
            } else {
                Ok(GoalCmd::Set(tail.to_string()))
            }
        }
        "edit" => {
            if tail.is_empty() {
                Err("usage: /goal edit <new goal text>".into())
            } else {
                Ok(GoalCmd::Edit(tail.to_string()))
            }
        }
        "pause" if tail.is_empty() => Ok(GoalCmd::Pause),
        "resume" if tail.is_empty() => Ok(GoalCmd::Resume),
        "clear" | "cancel" | "stop" if tail.is_empty() => Ok(GoalCmd::Clear),
        _ => Ok(GoalCmd::Set(rest.to_string())),
    }
}

fn clip(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        line.to_string()
    } else {
        let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

/// Footer chip from a goal route body (`{"goal": {...}}`) or a bare
/// snapshot: `goal (active): <text> · 40%`. `None` when no goal is open.
pub fn goal_chip(body: &serde_json::Value) -> Option<String> {
    let goal = body.get("goal").unwrap_or(body);
    if goal.is_null() || !goal.is_object() {
        return None;
    }
    let status = goal
        .get("status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("active");
    let objective = goal
        .get("objective")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if objective.is_empty() || goal.get("dismissedAt").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let progress = match goal
        .get("completionPercent")
        .and_then(serde_json::Value::as_i64)
    {
        Some(percent) => format!(" · {percent}%"),
        None => match goal
            .get("continuationCount")
            .and_then(serde_json::Value::as_i64)
        {
            Some(n) if n > 0 => format!(" · step {n}"),
            _ => String::new(),
        },
    };
    Some(format!(
        "goal ({status}): {}{progress}",
        clip(objective, 40)
    ))
}

/// Multi-line status for a bare `/goal`.
pub fn goal_status_text(body: &serde_json::Value) -> String {
    let Some(chip) = goal_chip(body) else {
        return "No goal is set for this chat. Use /goal set <text>.".to_string();
    };
    let goal = body.get("goal").unwrap_or(body);
    let full = goal
        .get("objective")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let mut out = format!("{chip}\nObjective: {full}");
    if let Some(now) = goal
        .get("now")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("\nNow: {now}"));
    }
    if let Some(next) = goal
        .get("next")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("\nNext: {next}"));
    }
    out
}

// ---------------------------------------------------------------------------
// Rect helper
// ---------------------------------------------------------------------------

/// Left overlay width for the sidebar inside `total` columns.
pub fn sidebar_width(total: u16) -> u16 {
    (total / 2).clamp(24, 52).min(total)
}
