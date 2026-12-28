//! The remote tools' settings. The owner app owns them (Preferences on the Mac, the pill settings on
//! Windows) and publishes them in `owner app-state.json` under `settings`; `pulse settings set`
//! changes the ones that are not owner-only like any other. This reads the last published values
//! for those. A missing file, an unreadable file or a missing key is the default, and the default
//! is off.
//!
//! The owner-only security settings (`PROTECTED_KEYS`) are different: `owner app-state.json` is a file
//! any process of the user can write, so the engine keeps its own copy of them
//! (`protected_store.rs`, in the OS credential store) and `load` takes them from there, never from
//! the file, which may still show them. A process that is not the engine asks the engine. When the
//! engine's copy cannot be read, every protected gate is off and an unlock is required.

use super::{Refusal, Result};
use serde_json::Value;

pub const KEY_TOOLS: &str = "remoteTools";
/// The ChatGPT gateway's switch, needed in addition to `remoteTools`.
pub const KEY_GATEWAY: &str = "remoteGateway";
pub const KEY_ROOTS: &str = "remoteRoots";
pub const KEY_CHAT_READ: &str = "remoteChatRead";
/// "All chats" mode for the owner's own paired phone (#579 D9): the phone's `chat.read` may read
/// every chat on this computer. On by default (a missing value is on, only a real `false` turns it
/// off); it never applies to a guest, the ChatGPT gateway or an agent tool, which read only the
/// chats `remoteChatRead` selects. Owner-only.
pub const KEY_PHONE_CHAT_READ_ALL: &str = "phoneChatReadAll";
pub const KEY_READ_MAX_BYTES: &str = "remoteReadMaxBytes";
pub const KEY_FIND_MAX_RESULTS: &str = "remoteFindMaxResults";
pub const KEY_CHAT_READ_MAX_TURNS: &str = "remoteChatReadMaxTurns";
pub const KEY_CHAT_READ_MAX_BYTES: &str = "remoteChatReadMaxBytes";
pub const KEY_IMAGE_MAX_BYTES: &str = "remoteImageMaxBytes";
/// The document tools' switch (`docs.read`), needed in addition to `remoteTools`.
pub const KEY_DOCS: &str = "remoteDocs";
pub const KEY_DOCS_MAX_BYTES: &str = "remoteDocsMaxBytes";
/// The file-changing tools' switch (`files.patch`, `files.manage`), needed in addition to
/// `remoteTools`. Off by default.
pub const KEY_FILES_WRITE: &str = "remoteFilesWrite";
/// The terminal and process tools' switch (`term.*`, `procs.*`), needed in addition to
/// `remoteTools`. Off by default.
pub const KEY_TERMINALS: &str = "remoteTerminals";
/// A standing policy for the terminal family: no per-session prompt. Off by default; the 30-minute
/// idle expiry of every session still applies.
pub const KEY_TERM_STANDING: &str = "remoteTermStanding";
/// The user's command policy for `term.exec` (`term.rs` `check_policy`): programs it may start. A
/// list of program names (or leading words such as `git status`); empty (the default) allows every
/// program. A command line whose every program is not listed is refused (`command_not_allowed`).
pub const KEY_TERM_ALLOW: &str = "remoteTermAllow";
/// Programs `term.exec` refuses (`command_denied`); empty by default.
pub const KEY_TERM_DENY: &str = "remoteTermDeny";
/// The clipboard read tool's switch (`clipboard.read`), needed in addition to `remoteTools` and the
/// screen disclosure grant. Off by default.
pub const KEY_CLIPBOARD: &str = "remoteClipboard";
/// The master read-only switch: while on, the ChatGPT gateway refuses every tool that changes this
/// computer, runs a command, sends a message, starts or stops a chat, or acts on the screen
/// (`read_only_tool`). Off by default.
pub const KEY_READ_ONLY: &str = "remoteReadOnly";
/// Membrane's ChatGPT and Codex history index: owner-only, it reads the user's chats.
pub const KEY_LEDGER_TRANSCRIPTS: &str = "ledgerTranscriptSearch";
/// The history-share grant: while on, this computer answers a paired computer's
/// `ledger.history` with redacted snippets of the chats `remoteChatRead` selects. Owner-only; off by
/// default.
pub const KEY_LEDGER_SHARE: &str = "ledgerTranscriptShare";
/// The agent the engine starts may read this account's Gmail and Calendar from the computer that
/// holds the sealed Google grant (`google.mail_list`, `google.mail_read`, `google.calendar_list`;
/// AG-1). Off by default, owner-only.
pub const KEY_ASSISTANT_GOOGLE: &str = "assistantGoogle";
/// The agent the engine starts may ask the owner for a foreground lease when no quieter route can
/// do a step of `screen.act` (AG-12, `foreground.rs`). Off by default, owner-only. The plan's four
/// modes (never, task, ask, when-idle) need an enumerated owner setting; this is the switch that
/// separates "never" from "ask", and the lease is always asked once per app.
pub const KEY_AGENT_FOREGROUND: &str = "agentForeground";
/// How a foreground lease is granted once `agentForeground` is on: `ask` (the owner approves every lease),
/// `when-idle` (no question after `agentForegroundIdleSeconds` with no input from the owner, else `ask`)
/// or `task` (no question for a task the owner started). Owner-only. Looseness, tightest first: ask,
/// when-idle, task.
pub const KEY_AGENT_FOREGROUND_MODE: &str = "agentForegroundMode";
/// How long one foreground lease lasts, in seconds (default 120, at most 600). Owner-only.
pub const KEY_AGENT_FOREGROUND_SECONDS: &str = "agentForegroundSeconds";
/// Seconds with no input from the owner after which `when-idle` grants a lease without a question
/// (default 120, 30 to 3600). Owner-only.
pub const KEY_AGENT_FOREGROUND_IDLE_SECONDS: &str = "agentForegroundIdleSeconds";
/// `agentForegroundSeconds`: default and ceiling.
pub const DEFAULT_AGENT_FOREGROUND_SECONDS: u64 = 120;
pub const HARD_AGENT_FOREGROUND_SECONDS: u64 = 600;
/// `agentForegroundIdleSeconds`: default, floor and ceiling.
pub const DEFAULT_AGENT_FOREGROUND_IDLE_SECONDS: u64 = 120;
pub const MIN_AGENT_FOREGROUND_IDLE_SECONDS: u64 = 30;
pub const HARD_AGENT_FOREGROUND_IDLE_SECONDS: u64 = 3600;

/// The values of `agentForegroundMode`, loosest last.
pub const FOREGROUND_MODES: [&str; 3] = ["ask", "when-idle", "task"];

/// Whole seconds from a published or stored JSON number: an integer, or a float with no fraction.
pub fn whole_seconds(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|f| f.is_finite() && *f >= 0.0 && f.fract() == 0.0)
            .map(|f| f as u64)
    })
}
/// The noticing loop (AG-2): this computer polls the owner's Gmail, sorts each new message in code, reads typed facts
/// from it (a model with no tools only for what code cannot place) and raises findings to the Inbox. Off by default,
/// owner-only. It reads mail through `assistantGoogle`, so it needs that switch and `remoteTools` too.
pub const KEY_ASSISTANT: &str = "assistant";
/// The profile (ME-3, provisional: built on the lead's recommendation, the owner to confirm): lets the host app keep the owner's profile
/// and hand a run its card. Off by default, owner-only. Health and money entries need their own switches below as well.
pub const KEY_PROFILE: &str = "profile";
/// Lets a run's card include the owner's health entries (ME-3). Off by default, owner-only. Needs `profile`.
pub const KEY_PROFILE_HEALTH: &str = "profileHealth";
/// Lets a run's card include the owner's money entries (ME-3). Off by default, owner-only. Needs `profile`.
pub const KEY_PROFILE_MONEY: &str = "profileMoney";
/// Sync of the owner's data across the owner's own computers through the owner's Google Drive app folder (ME-4, provisional:
/// built on the lead's recommendation, the owner to confirm). Off by default, owner-only.
pub const KEY_SYNC: &str = "sync";
/// The deadman wipe of sync (ME-4, provisional): a computer that has not reached the owner's sync for 30 days, or learns it was revoked,
/// erases its synced copy and the sync key. Off by default, owner-only. Needs `sync`.
pub const KEY_SYNC_DEADMAN: &str = "syncDeadman";
/// Keeps sealed copies of new agent transcripts on the owner's sync server. Off by default.
pub const KEY_TRANSCRIPT_ARCHIVE: &str = "transcriptArchive";
/// The agent may create drafts and label, archive and send this account's mail (AG-6). A send still asks for the owner's approval
/// of the exact message. Off by default, owner-only. It needs `assistantGoogle` as well.
pub const KEY_ASSISTANT_GOOGLE_WRITE: &str = "assistantGoogleWrite";
/// This computer tells the always-on computer when you last used it and its presence state (AG-5). Off by default, owner-only.
pub const KEY_ASSISTANT_PRESENCE: &str = "assistantPresence";
/// How long after your last input a computer counts as in use, in seconds (AG-5; default 120).
pub const KEY_ASSISTANT_RECENT_INPUT: &str = "assistantRecentInputSeconds";
/// How long an alert sits untouched on a computer before the phone gets it too, in seconds (AG-5; default 180).
pub const KEY_ASSISTANT_ESCALATE: &str = "assistantEscalateSeconds";
/// Quiet hours for assistant alerts: `HH:MM-HH:MM zone` lines (AG-5). Empty means none.
pub const KEY_ASSISTANT_QUIET_HOURS: &str = "assistantQuietHours";
/// The defaults and ceilings of the two alert times.
pub const DEFAULT_ASSISTANT_RECENT_INPUT: u64 = 120;
pub const DEFAULT_ASSISTANT_ESCALATE: u64 = 180;
pub const HARD_ASSISTANT_SECONDS: u64 = 3600;
/// Your own daily limit on the assistant's model calls, one UTC day (A03, Adrian 7 December 2026). Default 200, owner-only,
/// because raising it lets the assistant spend more. The noticing poll stops asking the model for the rest of the day at it.
pub const KEY_ASSISTANT_MODEL_CALLS_PER_DAY: &str = "assistantModelCallsPerDay";
/// The default and ceiling of `assistantModelCallsPerDay`. A value below 1 or unreadable is the default.
pub const DEFAULT_ASSISTANT_MODEL_CALLS_PER_DAY: u64 = 200;
pub const HARD_ASSISTANT_MODEL_CALLS_PER_DAY: u64 = 10_000;
/// Re-check everything the assistant has noted once a week, and on the first pass after a start. Off by default.
pub const KEY_SAFETY_RECHECK: &str = "safetyRecheck";
/// Re-check recorded waits on each assistant poll. Off: nothing is read or written.
pub const KEY_WORK_LINKS: &str = "workLinks";
/// `screen.observe`'s switch, needed in addition to `remoteTools`. Off by default.
pub const KEY_SCREEN_OBSERVE: &str = "remoteScreenObserve";
/// `screen.act`'s own tier-3 switch, needed in addition to `remoteTools`. Off by default.
pub const KEY_SCREEN_ACT: &str = "remoteScreenAct";
/// The apps no remote tool may launch, observe or act on: a bundle id on macOS, an
/// AppUserModelID, an exe name or the full path of an exe on Windows. Empty by default. It replaces
/// the old `remoteLaunchApps` and `remoteScreenApps` allowlists (the owner, 2026-10-17: a block list,
/// not an allow list); the old keys are no longer read.
pub const KEY_BLOCKED_APPS: &str = "remoteBlockedApps";
/// The user's explicit disclosure grant for the screen tools: what an approved window shows
/// (text, values, a screenshot) goes to the caller. Off by default.
pub const KEY_SCREEN_DISCLOSURE: &str = "remoteScreenDisclosure";
/// `apps.launch`'s switch, needed in addition to `remoteTools`. Off by default.
pub const KEY_LAUNCH: &str = "remoteLaunch";
/// `media.control`'s switch, needed in addition to `remoteTools`. Off by default.
pub const KEY_MEDIA: &str = "remoteMedia";
/// Form fill through `screen.act`, needed in addition to its own switches. Off by default.
pub const KEY_FORM_FILL: &str = "remoteFormFill";
/// Apps (an app id, or `app::title fragment` for a site) where the ChatGPT gateway's non-sensitive
/// form fill needs no question. The local agent and the owner are never asked.
pub const KEY_FORM_FILL_STANDING: &str = "remoteFormFillStanding";
/// The user's own details for form fill, each `field=value` (`name`, `email`, `phone`,
/// `address`). Typed by the user in settings; never read from anywhere else.
pub const KEY_FORM_FILL_PROFILE: &str = "remoteFormFillProfile";
/// `login.fill`: the host app types a saved login into the user's browser after a
/// native confirmation; the agent never sees the secret. Off by default. Owner-only through the
/// `remoteFormFill` prefix.
pub const KEY_FORM_FILL_LOGINS: &str = "remoteFormFillLogins";
/// The password managers the user opted into, one `name=chord` line each (the key chord that
/// starts that manager's own autofill in the browser, for example `nordpass=cmd+shift+l`). Empty by
/// default: no manager is used until the user lists it. Owner-only through the prefix.
pub const KEY_FORM_FILL_LOGIN_MANAGERS: &str = "remoteFormFillLoginManagers";
/// `payment.fill`: the host app types an approved virtual card into a checkout.
/// Off by default. Owner-only through the prefix.
pub const KEY_FORM_FILL_PAYMENTS: &str = "remoteFormFillPayments";
/// The largest purchase `payment.fill` approves without asking, across all cards, in cents (the
/// owner's number, shown in Settings; default `DEFAULT_PAYMENTS_AUTO_CAP_CENTS`). It clamps every
/// card's own `autoCents`: a card item cannot raise it. Under the `remoteFormFill` prefix, so it is
/// owner-only like the other payment keys.
pub const KEY_PAYMENTS_AUTO_CAP: &str = "remoteFormFillPaymentsAutoCapCents";
/// The most agents may spend in a calendar month over all cards, in cents (default
/// `DEFAULT_PAYMENTS_MONTH_CAP_CENTS`). It clamps the month total whatever a card's `monthCents`
/// says. Owner-only through the prefix.
pub const KEY_PAYMENTS_MONTH_CAP: &str = "remoteFormFillPaymentsMonthCapCents";
/// Spot takeover (`screen.act` handover, an upstream issue): lets an agent hand the user one
/// region of the screen. Off by default. Owner-only through the `remoteScreen` prefix.
pub const KEY_SPOT_TAKEOVER: &str = "remoteScreenSpotTakeover";
/// Per-chat unlock (`unlock.rs`): an external chat must be unlocked once before the tools that
/// change this computer run for it. On by default; a missing value is on, only a real `false`
/// turns it off.
pub const KEY_CHAT_UNLOCK: &str = "chatUnlock";
/// How long an unlock lasts, in minutes; 0 (the default) is until the chat ends.
pub const KEY_CHAT_UNLOCK_MINUTES: &str = "chatUnlockMinutes";
/// How the owner confirms owner actions: `both` (the default: Windows Hello or Touch ID, with the
/// PIN as a fallback), `hello` (Windows Hello or Touch ID only, the PIN is refused while an
/// owner-check key is enrolled) or `pin` (the PIN only is offered; a signed owner-check still
/// verifies). Owner-only. See `unlock::pin_allowed`.
pub const KEY_OWNER_CHECK: &str = "ownerCheck";
pub const OWNER_CHECK_MODES: [&str; 3] = ["both", "hello", "pin"];
/// The agent the engine starts may answer `agent.request` and `agent.ask` (a phone's ask). Off by
/// default, owner-only: the engine reads it from its own protected store, never from
/// `owner app-state.json`.
pub const KEY_AGENT_REQUESTS: &str = "agentRequests";
/// The agent the engine starts may act (`agent.act`). Off by default.
pub const KEY_AGENT_ACTIONS: &str = "agentActions";
/// The agent the engine starts may keep and look up notes in Membrane's memory store
/// (`memory.push`, `memory.search`; ME-1). Off by default, owner-only.
pub const KEY_AGENT_MEMORY: &str = "agentMemory";
/// Agent browser logins: an agent may ask for a
/// browser session on the computer that holds the login store; the owner approves each use. Off by
/// default, owner-only.
pub const KEY_AGENT_BROWSER: &str = "agentBrowser";
/// The longest an approved agent browser session lasts, in minutes (default 60, at most 240).
pub const KEY_AGENT_BROWSER_MINUTES: &str = "agentBrowserSessionMinutes";
/// The `claude` executable the resident agent runs for `agent.request`. Empty (the default) means
/// the fixed install locations, then PATH. A path names a program the engine starts, so setting one
/// is a change that makes things less safe and needs the host app PIN.
pub const KEY_AGENT_CLI_PATH: &str = "agentCliPath";
/// Which model route answers the agent's answer-only requests; empty or unset means `claude-code`. Owner-only.
pub const KEY_AGENT_ROUTE: &str = "agentRoute";
/// The route tried when the first one cannot answer; empty means none. Owner-only.
pub const KEY_AGENT_FALLBACK_ROUTE: &str = "agentFallbackRoute";
/// The agent's specialist roles may run. Off by default, owner-only.
pub const KEY_AGENT_SPECIALISTS: &str = "agentSpecialists";
/// The agent's memory is scoped per domain. Owner-only.
pub const KEY_AGENT_MEMORY_SCOPED: &str = "agentMemoryScoped";
/// A rule that acts on another device asks for confirmation on that device. Owner-only.
pub const KEY_RULE_DEVICE_CONFIRM: &str = "ruleDeviceConfirm";
/// The most `chatUnlockMinutes` accepted (one week).
pub const HARD_CHAT_UNLOCK_MINUTES: u64 = 10_080;
/// `agentBrowserSessionMinutes`: default and ceiling.
pub const DEFAULT_AGENT_BROWSER_MINUTES: u64 = 60;
pub const HARD_AGENT_BROWSER_MINUTES: u64 = 240;

/// Settings that gate what a remote chat or agent may do. They are owner-only: the CLI, the
/// owner app's and Windows' `hub-commands` files and any other same-user writer are refused for them
/// (`is_protected`). They change only through the owner-checked engine methods
/// `remote.settings.set` and `remote.settings.take` (`owner_settings.rs`): the hub asks, the engine
/// verifies the caller's executable and, for a change that makes a gate less safe, the host app PIN, and
/// owner app collects the change from the engine and applies it itself. docs/settings.md lists them.
///
/// This list is the source of truth. The Windows app takes it through `rightkit-notch-settings`.
/// The settings generator compares a manifest with the generated copy in `@rightkit/config`
/// (`packages/config/scripts/protected-keys.mjs` writes it). `RightKitSwift` keeps a copy for the Mac
/// owner app (`RightKitApprovals/RemoteGatewayPolicy.swift` `protectedKeys`), as does the hub
/// (`api.ts` `PROTECTED_KEYS`).
pub const PROTECTED_KEYS: &[&str] = &[
    KEY_CHAT_UNLOCK,
    KEY_CHAT_UNLOCK_MINUTES,
    KEY_OWNER_CHECK,
    KEY_AGENT_REQUESTS,
    KEY_BLOCKED_APPS,
    KEY_AGENT_ACTIONS,
    KEY_AGENT_CLI_PATH,
    KEY_AGENT_ROUTE,
    KEY_AGENT_FALLBACK_ROUTE,
    KEY_AGENT_BROWSER,
    KEY_AGENT_BROWSER_MINUTES,
    KEY_AGENT_MEMORY,
    KEY_ROOTS,
    KEY_GATEWAY,
    KEY_CHAT_READ,
    KEY_PHONE_CHAT_READ_ALL,
    KEY_DOCS,
    KEY_READ_MAX_BYTES,
    KEY_FIND_MAX_RESULTS,
    KEY_CHAT_READ_MAX_TURNS,
    KEY_CHAT_READ_MAX_BYTES,
    KEY_IMAGE_MAX_BYTES,
    KEY_DOCS_MAX_BYTES,
    KEY_LAUNCH,
    KEY_MEDIA,
    KEY_FORM_FILL,
    KEY_FORM_FILL_STANDING,
    KEY_FORM_FILL_PROFILE,
    KEY_SCREEN_OBSERVE,
    KEY_SCREEN_ACT,
    KEY_SCREEN_DISCLOSURE,
    KEY_TERMINALS,
    KEY_TERM_STANDING,
    KEY_TERM_ALLOW,
    KEY_TERM_DENY,
    KEY_CLIPBOARD,
    KEY_READ_ONLY,
    KEY_LEDGER_TRANSCRIPTS,
    KEY_LEDGER_SHARE,
    KEY_FILES_WRITE,
    KEY_ASSISTANT_GOOGLE,
    KEY_AGENT_FOREGROUND,
    KEY_AGENT_FOREGROUND_MODE,
    KEY_AGENT_FOREGROUND_SECONDS,
    KEY_AGENT_FOREGROUND_IDLE_SECONDS,
    KEY_ASSISTANT,
    KEY_PROFILE,
    KEY_PROFILE_HEALTH,
    KEY_PROFILE_MONEY,
    KEY_SYNC,
    KEY_SYNC_DEADMAN,
    KEY_TRANSCRIPT_ARCHIVE,
    KEY_ASSISTANT_GOOGLE_WRITE,
    KEY_ASSISTANT_PRESENCE,
    KEY_ASSISTANT_RECENT_INPUT,
    KEY_ASSISTANT_ESCALATE,
    KEY_ASSISTANT_QUIET_HOURS,
    KEY_ASSISTANT_MODEL_CALLS_PER_DAY,
    KEY_SAFETY_RECHECK,
    KEY_WORK_LINKS,
    KEY_TOOLS,
    KEY_AGENT_SPECIALISTS,
    KEY_AGENT_MEMORY_SCOPED,
    KEY_RULE_DEVICE_CONFIRM,
];

/// Whether `key` is one of the owner-only security settings. Also true for any other
/// `remoteFormFill*`, `remoteScreen*` or `agentDomains*` key, so a later addition is protected by default.
pub fn is_protected(key: &str) -> bool {
    PROTECTED_KEYS.contains(&key) || PROTECTED_PREFIXES.iter().any(|p| key.starts_with(p))
}

/// The prefixes that make any key under them owner-only (`is_protected`), so a later addition is
/// protected by default. Mirrored in `RightKitApprovals/RemoteGatewayPolicy.swift` and `api.ts`.
pub const PROTECTED_PREFIXES: &[&str] = &["remoteFormFill", "remoteScreen", "agentDomains"];

/// Defaults, as docs/settings.md states them.
pub const DEFAULT_READ_MAX_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_FIND_MAX_RESULTS: u64 = 200;
pub const DEFAULT_CHAT_READ_MAX_TURNS: u64 = 50;
pub const DEFAULT_CHAT_READ_MAX_BYTES: u64 = 256 * 1024;
pub const DEFAULT_IMAGE_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const DEFAULT_DOCS_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// The payment caps' defaults ($25 per purchase without asking, $100 per month, the owner
/// 2026-10-22 through the lead's placeholders). Both are the owner's to change in Settings.
pub const DEFAULT_PAYMENTS_AUTO_CAP_CENTS: u64 = 2_500;
pub const DEFAULT_PAYMENTS_MONTH_CAP_CENTS: u64 = 10_000;
/// What a payment cap may be raised to ($100,000), whatever it says.
pub const HARD_PAYMENTS_CAP_CENTS: u64 = 10_000_000;

/// What a caps setting may be raised to, whatever it says: a frame that carries a result must stay
/// under the engine contract's 16 MiB. Text grows about 6 times when JSON escapes every control
/// character and base64 a third, so a read is at most 2 MiB (12 MiB escaped).
pub const HARD_READ_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const HARD_FIND_MAX_RESULTS: u64 = 1000;
pub const HARD_CHAT_READ_MAX_TURNS: u64 = 500;
pub const HARD_CHAT_READ_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const HARD_IMAGE_MAX_BYTES: u64 = 25 * 1024 * 1024;
/// A document is read whole into memory, so its size is capped; the reply is capped separately
/// (`docs::HARD_MAX_CHARS`).
pub const HARD_DOCS_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `remoteTools`: the master switch. Off by default.
    pub enabled: bool,
    /// `remoteGateway`: lets `the gateway` answer ChatGPT at all. Off by default.
    pub gateway: bool,
    /// `remoteRoots`: the approved folders, as written. Empty by default.
    pub roots: Vec<String>,
    /// `remoteChatRead`: the chats `chat_read` may read, as `<id>` or `<kind>:<id>`. Empty by
    /// default.
    pub chat_read: Vec<String>,
    /// `phoneChatReadAll`: the owner's paired phone may read every chat. On by default; only an
    /// explicit `false` turns it off.
    pub phone_chat_read_all: bool,
    /// `ledgerTranscriptShare`: a paired computer may pull redacted history snippets of the chats
    /// `chat_read` selects (`chat::history`). Off by default; only a real `true` turns it on.
    pub ledger_share: bool,
    pub read_max_bytes: u64,
    pub find_max_results: u64,
    pub chat_read_max_turns: u64,
    pub chat_read_max_bytes: u64,
    pub image_max_bytes: u64,
    /// `remoteDocs`: lets `docs.read` open documents, needed in addition to `remoteTools`. Off by
    /// default.
    pub docs: bool,
    /// `remoteDocsMaxBytes`: the largest document file `docs.read` opens.
    pub docs_max_bytes: u64,
    /// `remoteFilesWrite`: lets `files.patch` and `files.manage` act, needed in addition to
    /// `remoteTools`. Off by default.
    pub files_write: bool,
    /// `remoteTerminals`: lets `term.*` and `procs.*` act, needed in addition to `remoteTools`.
    /// Off by default.
    pub terminals: bool,
    /// `remoteTermStanding`: the terminal family needs no per-session approval. Off by default.
    pub term_standing: bool,
    /// `remoteTermAllow`: programs `term.exec` may start; empty is no restriction.
    pub term_allow: Vec<String>,
    /// `remoteTermDeny`: programs `term.exec` refuses; empty by default.
    pub term_deny: Vec<String>,
    /// `remoteClipboard`: lets `clipboard.read` act. Off by default.
    pub clipboard: bool,
    /// `remoteReadOnly`: the gateway refuses every tool that changes things. Off by default.
    pub read_only: bool,
    /// `remoteScreenObserve`: lets `screen.observe` read approved windows, needed in addition to
    /// `remoteTools`. Off by default.
    pub screen_observe: bool,
    /// `remoteScreenAct`: lets `screen.act` act in approved windows after a local approval of
    /// each action. Off by default.
    pub screen_act: bool,
    /// `remoteBlockedApps`: the apps no remote tool may launch or drive, as written. Empty by
    /// default.
    pub blocked_apps: Vec<String>,
    /// `remoteScreenDisclosure`: the user's grant that approved windows' content leaves this
    /// computer. Off by default.
    pub screen_disclosure: bool,
    /// `remoteLaunch`: lets `apps.launch` open any app that is not blocked. Off by default.
    pub launch: bool,
    /// `remoteMedia`: lets `media.control` act. Off by default.
    pub media: bool,
    /// `remoteFormFill`: lets `screen.act` type the user's profile details. Off by default.
    pub form_fill: bool,
    /// `remoteFormFillStanding`: scope entries with a standing form-fill grant. Empty by default.
    pub form_fill_standing: Vec<String>,
    /// `remoteFormFillProfile`: `field=value` lines the user typed. Empty by default.
    pub form_fill_profile: Vec<String>,
    /// `remoteFormFillLogins`: lets `login.fill` type a saved login. Off by default.
    pub logins: bool,
    /// `remoteFormFillLoginManagers`: `name=chord` lines for the password managers the user opted
    /// into. Empty by default.
    pub login_managers: Vec<String>,
    /// `remoteFormFillPayments`: lets `payment.fill` type a saved virtual card. Off by default.
    pub payments: bool,
    /// `remoteFormFillPaymentsAutoCapCents`: no-question purchase ceiling over all cards, in cents.
    pub payments_auto_cap_cents: u64,
    /// `remoteFormFillPaymentsMonthCapCents`: month total over all cards, in cents.
    pub payments_month_cap_cents: u64,
    /// `remoteScreenSpotTakeover`: lets an agent hand the user a region of the screen. Off by default.
    pub spot_takeover: bool,
    /// `chatUnlock`: an external chat is unlocked once before effectful tools run. On by default.
    pub chat_unlock: bool,
    /// `chatUnlockMinutes`: how long an unlock lasts; 0 is until the chat ends.
    pub chat_unlock_minutes: u64,
    /// `ownerCheck`: one of `OWNER_CHECK_MODES`; `both` when unreadable.
    pub owner_check: String,
    /// `agentRequests`: the agent the engine starts may answer `agent.request` and `agent.ask`. Off
    /// by default.
    pub agent_requests: bool,
    /// `agentActions`: the agent the engine starts may act. Off by default.
    pub agent_actions: bool,
    /// `agentMemory`: the agent the engine starts may write and search Membrane's memory store.
    /// Off by default.
    pub agent_memory: bool,
    /// `agentBrowser`: agents may ask for an approved browser session on this computer. Off by
    /// default.
    pub agent_browser: bool,
    /// `agentBrowserSessionMinutes`: the longest such a session lasts.
    pub agent_browser_minutes: u64,
    /// `assistantGoogle`: the agent the engine starts may read Gmail and Calendar here. Off by
    /// default.
    pub assistant_google: bool,
    /// `agentForeground`: the agent the engine starts may ask for a foreground lease. Off by
    /// default.
    pub agent_foreground: bool,
    /// `agentForegroundMode`: one of `FOREGROUND_MODES`; `ask` when unreadable.
    pub agent_foreground_mode: String,
    /// `agentForegroundSeconds`: how long one lease lasts.
    pub agent_foreground_seconds: u64,
    /// `agentForegroundIdleSeconds`: the idle time `when-idle` waits for.
    pub agent_foreground_idle_seconds: u64,
    /// `assistant`: the noticing loop polls this account's Gmail on this computer. Off by default.
    pub assistant: bool,
    /// `profile`: the host app keeps the owner's profile and hands a run its card (ME-3). Off by default.
    pub profile: bool,
    /// `profileHealth`: a card may include health entries (ME-3). Off by default.
    pub profile_health: bool,
    /// `profileMoney`: a card may include money entries (ME-3). Off by default.
    pub profile_money: bool,
    /// `sync`: this computer syncs the owner's data through the owner's Drive app folder (ME-4). Off by default.
    pub sync: bool,
    /// `syncDeadman`: erase the synced copy and key after 30 days without reaching the account. Off by default.
    pub sync_deadman: bool,
    pub transcript_archive: bool,
    /// `assistantGoogleWrite`: the agent may draft, label, archive and (with approval) send mail. Off by default.
    pub assistant_google_write: bool,
    /// `assistantPresence`: this computer reports its presence to the always-on computer. Off by default.
    pub assistant_presence: bool,
    /// `assistantRecentInputSeconds` and `assistantEscalateSeconds`: the alert routing times.
    pub assistant_recent_input_secs: u64,
    pub assistant_escalate_secs: u64,
    /// `assistantQuietHours`: `HH:MM-HH:MM zone` lines.
    pub assistant_quiet_hours: Vec<String>,
    /// `assistantModelCallsPerDay`: your own daily limit on the assistant's model calls. Default 200.
    pub assistant_model_calls_per_day: u64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            gateway: false,
            roots: Vec::new(),
            chat_read: Vec::new(),
            phone_chat_read_all: true,
            ledger_share: false,
            read_max_bytes: DEFAULT_READ_MAX_BYTES,
            find_max_results: DEFAULT_FIND_MAX_RESULTS,
            chat_read_max_turns: DEFAULT_CHAT_READ_MAX_TURNS,
            chat_read_max_bytes: DEFAULT_CHAT_READ_MAX_BYTES,
            image_max_bytes: DEFAULT_IMAGE_MAX_BYTES,
            docs: false,
            docs_max_bytes: DEFAULT_DOCS_MAX_BYTES,
            files_write: false,
            assistant_google: false,
            agent_foreground: false,
            agent_foreground_mode: "ask".to_string(),
            agent_foreground_seconds: DEFAULT_AGENT_FOREGROUND_SECONDS,
            agent_foreground_idle_seconds: DEFAULT_AGENT_FOREGROUND_IDLE_SECONDS,
            assistant: false,
            profile: false,
            profile_health: false,
            profile_money: false,
            sync: false,
            sync_deadman: false,
            transcript_archive: false,
            assistant_google_write: false,
            assistant_presence: false,
            assistant_recent_input_secs: DEFAULT_ASSISTANT_RECENT_INPUT,
            assistant_escalate_secs: DEFAULT_ASSISTANT_ESCALATE,
            assistant_quiet_hours: Vec::new(),
            assistant_model_calls_per_day: DEFAULT_ASSISTANT_MODEL_CALLS_PER_DAY,
            terminals: false,
            term_standing: false,
            term_allow: Vec::new(),
            term_deny: Vec::new(),
            clipboard: false,
            read_only: false,
            screen_observe: false,
            screen_act: false,
            blocked_apps: Vec::new(),
            screen_disclosure: false,
            launch: false,
            media: false,
            form_fill: false,
            form_fill_standing: Vec::new(),
            form_fill_profile: Vec::new(),
            logins: false,
            login_managers: Vec::new(),
            payments: false,
            payments_auto_cap_cents: DEFAULT_PAYMENTS_AUTO_CAP_CENTS,
            payments_month_cap_cents: DEFAULT_PAYMENTS_MONTH_CAP_CENTS,
            spot_takeover: false,
            chat_unlock: true,
            chat_unlock_minutes: 0,
            owner_check: "both".to_string(),
            agent_requests: false,
            agent_actions: false,
            agent_memory: false,
            agent_browser: false,
            agent_browser_minutes: DEFAULT_AGENT_BROWSER_MINUTES,
        }
    }
}

impl Settings {
    /// The effective settings: owner app's last published values for everything that is not
    /// owner-only, and the engine's own copy for the owner-only ones (`protected_store`). Nothing
    /// in `owner app-state.json` can change a protected value. The defaults (off) apply when the file
    /// is missing or unreadable; when the engine's copy cannot be read every protected gate is off
    /// and the unlock is required (fail closed), except `phoneChatReadAll`, which reads as on so the
    /// owner's own paired phone keeps reading every chat (#579 D9).
    pub fn load() -> Settings {
        let mut published = read_published();
        super::protected_store::apply(&mut published);
        Settings::from_published(&published)
    }

    /// The settings in a parsed `owner app-state.json`, as published (protected keys included).
    pub fn from_state(state: &Value) -> Settings {
        Settings::from_published(&state["settings"])
    }

    /// The settings in a `settings` object.
    pub fn from_published(published: &Value) -> Settings {
        Settings {
            agent_actions: published[KEY_AGENT_ACTIONS].as_bool() == Some(true),
            agent_memory: published[KEY_AGENT_MEMORY].as_bool() == Some(true),
            agent_browser: published[KEY_AGENT_BROWSER].as_bool() == Some(true),
            agent_browser_minutes: published[KEY_AGENT_BROWSER_MINUTES]
                .as_u64()
                .or_else(|| {
                    published[KEY_AGENT_BROWSER_MINUTES]
                        .as_f64()
                        .filter(|f| f.is_finite() && *f >= 1.0 && f.fract() == 0.0)
                        .map(|f| f as u64)
                })
                .map_or(DEFAULT_AGENT_BROWSER_MINUTES, |n| {
                    n.clamp(1, HARD_AGENT_BROWSER_MINUTES)
                }),
            // Only a real `true` turns it on.
            enabled: published[KEY_TOOLS].as_bool() == Some(true),
            gateway: published[KEY_GATEWAY].as_bool() == Some(true),
            roots: text_list(&published[KEY_ROOTS]),
            chat_read: text_list(&published[KEY_CHAT_READ]),
            // Only an explicit `false` turns it off: an untouched install reads as today.
            phone_chat_read_all: published[KEY_PHONE_CHAT_READ_ALL].as_bool() != Some(false),
            ledger_share: published[KEY_LEDGER_SHARE].as_bool() == Some(true),
            read_max_bytes: cap(
                &published[KEY_READ_MAX_BYTES],
                DEFAULT_READ_MAX_BYTES,
                HARD_READ_MAX_BYTES,
            ),
            find_max_results: cap(
                &published[KEY_FIND_MAX_RESULTS],
                DEFAULT_FIND_MAX_RESULTS,
                HARD_FIND_MAX_RESULTS,
            ),
            chat_read_max_turns: cap(
                &published[KEY_CHAT_READ_MAX_TURNS],
                DEFAULT_CHAT_READ_MAX_TURNS,
                HARD_CHAT_READ_MAX_TURNS,
            ),
            chat_read_max_bytes: cap(
                &published[KEY_CHAT_READ_MAX_BYTES],
                DEFAULT_CHAT_READ_MAX_BYTES,
                HARD_CHAT_READ_MAX_BYTES,
            ),
            image_max_bytes: cap(
                &published[KEY_IMAGE_MAX_BYTES],
                DEFAULT_IMAGE_MAX_BYTES,
                HARD_IMAGE_MAX_BYTES,
            ),
            docs: published[KEY_DOCS].as_bool() == Some(true),
            docs_max_bytes: cap(
                &published[KEY_DOCS_MAX_BYTES],
                DEFAULT_DOCS_MAX_BYTES,
                HARD_DOCS_MAX_BYTES,
            ),
            files_write: published[KEY_FILES_WRITE].as_bool() == Some(true),
            assistant_google: published[KEY_ASSISTANT_GOOGLE].as_bool() == Some(true),
            agent_foreground: published[KEY_AGENT_FOREGROUND].as_bool() == Some(true),
            agent_foreground_mode: published[KEY_AGENT_FOREGROUND_MODE]
                .as_str()
                .filter(|m| FOREGROUND_MODES.contains(m))
                .unwrap_or("ask")
                .to_string(),
            agent_foreground_seconds: whole_seconds(&published[KEY_AGENT_FOREGROUND_SECONDS])
                .map_or(DEFAULT_AGENT_FOREGROUND_SECONDS, |n| {
                    n.clamp(1, HARD_AGENT_FOREGROUND_SECONDS)
                }),
            agent_foreground_idle_seconds: whole_seconds(
                &published[KEY_AGENT_FOREGROUND_IDLE_SECONDS],
            )
            .map_or(DEFAULT_AGENT_FOREGROUND_IDLE_SECONDS, |n| {
                n.clamp(
                    MIN_AGENT_FOREGROUND_IDLE_SECONDS,
                    HARD_AGENT_FOREGROUND_IDLE_SECONDS,
                )
            }),
            assistant: published[KEY_ASSISTANT].as_bool() == Some(true),
            profile: published[KEY_PROFILE].as_bool() == Some(true),
            profile_health: published[KEY_PROFILE_HEALTH].as_bool() == Some(true),
            profile_money: published[KEY_PROFILE_MONEY].as_bool() == Some(true),
            sync: published[KEY_SYNC].as_bool() == Some(true),
            sync_deadman: published[KEY_SYNC_DEADMAN].as_bool() == Some(true),
            transcript_archive: published[KEY_TRANSCRIPT_ARCHIVE].as_bool() == Some(true),
            assistant_google_write: published[KEY_ASSISTANT_GOOGLE_WRITE].as_bool() == Some(true),
            assistant_presence: published[KEY_ASSISTANT_PRESENCE].as_bool() == Some(true),
            assistant_recent_input_secs: cap(
                &published[KEY_ASSISTANT_RECENT_INPUT],
                DEFAULT_ASSISTANT_RECENT_INPUT,
                HARD_ASSISTANT_SECONDS,
            ),
            assistant_escalate_secs: cap(
                &published[KEY_ASSISTANT_ESCALATE],
                DEFAULT_ASSISTANT_ESCALATE,
                HARD_ASSISTANT_SECONDS,
            ),
            assistant_quiet_hours: text_list(&published[KEY_ASSISTANT_QUIET_HOURS]),
            assistant_model_calls_per_day: cap(
                &published[KEY_ASSISTANT_MODEL_CALLS_PER_DAY],
                DEFAULT_ASSISTANT_MODEL_CALLS_PER_DAY,
                HARD_ASSISTANT_MODEL_CALLS_PER_DAY,
            ),
            terminals: published[KEY_TERMINALS].as_bool() == Some(true),
            term_standing: published[KEY_TERM_STANDING].as_bool() == Some(true),
            term_allow: text_list(&published[KEY_TERM_ALLOW]),
            term_deny: text_list(&published[KEY_TERM_DENY]),
            clipboard: published[KEY_CLIPBOARD].as_bool() == Some(true),
            read_only: published[KEY_READ_ONLY].as_bool() == Some(true),
            screen_observe: published[KEY_SCREEN_OBSERVE].as_bool() == Some(true),
            screen_act: published[KEY_SCREEN_ACT].as_bool() == Some(true),
            blocked_apps: text_list(&published[KEY_BLOCKED_APPS]),
            screen_disclosure: published[KEY_SCREEN_DISCLOSURE].as_bool() == Some(true),
            launch: published[KEY_LAUNCH].as_bool() == Some(true),
            media: published[KEY_MEDIA].as_bool() == Some(true),
            form_fill: published[KEY_FORM_FILL].as_bool() == Some(true),
            form_fill_standing: text_list(&published[KEY_FORM_FILL_STANDING]),
            form_fill_profile: text_list(&published[KEY_FORM_FILL_PROFILE]),
            logins: published[KEY_FORM_FILL_LOGINS].as_bool() == Some(true),
            login_managers: text_list(&published[KEY_FORM_FILL_LOGIN_MANAGERS]),
            payments: published[KEY_FORM_FILL_PAYMENTS].as_bool() == Some(true),
            payments_auto_cap_cents: payment_cap(
                &published[KEY_PAYMENTS_AUTO_CAP],
                DEFAULT_PAYMENTS_AUTO_CAP_CENTS,
            ),
            payments_month_cap_cents: payment_cap(
                &published[KEY_PAYMENTS_MONTH_CAP],
                DEFAULT_PAYMENTS_MONTH_CAP_CENTS,
            ),
            spot_takeover: published[KEY_SPOT_TAKEOVER].as_bool() == Some(true),
            agent_requests: published[KEY_AGENT_REQUESTS].as_bool() == Some(true),
            // Fails closed: only an explicit `false` turns the unlock off.
            chat_unlock: published[KEY_CHAT_UNLOCK].as_bool() != Some(false),
            chat_unlock_minutes: published[KEY_CHAT_UNLOCK_MINUTES]
                .as_u64()
                .or_else(|| {
                    published[KEY_CHAT_UNLOCK_MINUTES]
                        .as_f64()
                        .filter(|f| f.is_finite() && *f >= 0.0 && f.fract() == 0.0)
                        .map(|f| f as u64)
                })
                .map_or(0, |n| n.min(HARD_CHAT_UNLOCK_MINUTES)),
            owner_check: published[KEY_OWNER_CHECK]
                .as_str()
                .filter(|m| OWNER_CHECK_MODES.contains(m))
                .unwrap_or("both")
                .to_string(),
        }
    }
}

/// A payment cap in cents: a whole number (0 allowed, which means nothing is approved) up to
/// `HARD_PAYMENTS_CAP_CENTS`. A missing value is the default (the low one); a present but negative,
/// fractional or non-numeric value is 0, which refuses. Never unlimited.
fn payment_cap(value: &Value, default: u64) -> u64 {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0 && f.fract() == 0.0)
                .map(|f| f as u64)
        })
        // Absent: the default. Present but not a whole non-negative number: 0, which refuses.
        .map_or(if value.is_null() { default } else { 0 }, |n| {
            n.min(HARD_PAYMENTS_CAP_CENTS)
        })
}

/// The `settings` object of owner app's published `owner app-state.json`; an empty object when the file
/// is missing, unreadable or not the host app's.
pub fn read_published() -> Value {
    let empty = || Value::Object(serde_json::Map::new());
    let settings = rightkit_app_host::settings();
    if settings.is_object() {
        settings
    } else {
        empty()
    }
}

impl Settings {
    /// What a call from the ChatGPT gateway needs before anything else: `remoteGateway` on, and
    /// `remoteTools` on as well. `gateway_off` and `remote_off` are the stable codes.
    pub fn require_gateway(&self) -> Result<()> {
        if !self.gateway {
            return Err(Refusal::new(
                "gateway_off",
                format!(
                    "the ChatGPT gateway is turned off in {app} Settings (remoteGateway)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What `docs.read` needs before anything else: `remoteTools` on, and `remoteDocs` on as well.
    /// `remote_off` and `docs_off` are the stable codes.
    pub fn require_docs(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.docs {
            return Err(Refusal::new(
                "docs_off",
                format!(
                    "document tools are turned off in {app} Settings (remoteDocs)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What `files.patch` and `files.manage` need before anything else: `remoteTools` on, and
    /// `remoteFilesWrite` on as well. `remote_off` and `files_write_off` are the stable codes.
    pub fn require_files_write(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.files_write {
            return Err(Refusal::new(
                "files_write_off",
                format!(
                    "changing files is turned off in {app} Settings (remoteFilesWrite)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// What `term.*` and `procs.*` need before anything else: `remoteTools` on, and
    /// `remoteTerminals` on as well. `remote_off` and `terminals_off` are the stable codes.
    pub fn require_terminals(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.terminals {
            return Err(Refusal::new(
                "terminals_off",
                format!(
                    "terminals are turned off in {app} Settings (remoteTerminals)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What `apps.launch` needs before anything else: `remoteTools` and `remoteLaunch`. The codes
    /// are `remote_off` and `launch_off`; an app on `remoteBlockedApps` is `app_blocked`.
    pub fn require_launch(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.launch {
            return Err(Refusal::new(
                "launch_off",
                format!(
                    "opening apps is turned off in {app} Settings (remoteLaunch)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// What `memory.push` and `memory.search` need: `remoteTools` and `agentMemory`. The codes
    /// are `remote_off` and `agent_memory_off`.
    pub fn require_agent_memory(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.agent_memory {
            return Err(Refusal::new(
                "agent_memory_off",
                format!(
                    "the agent's memory is turned off in {app} Settings (agentMemory)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// What the `browser.*` tools need: `remoteTools` and `agentBrowser`. The codes are
    /// `remote_off` and `feature_off` (the code the browser module itself answers with).
    pub fn require_agent_browser(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.agent_browser {
            return Err(Refusal::new(
                "feature_off",
                format!(
                    "the agent's browser is turned off in {app} Settings (agentBrowser)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// What `media.control` needs: `remoteTools` and `remoteMedia` (`remote_off`, `media_off`).
    pub fn require_media(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.media {
            return Err(Refusal::new(
                "media_off",
                format!(
                    "media control is turned off in {app} Settings (remoteMedia)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// The profile value for a field (`name`, `email`, `phone`, `address`), from the lines the
    /// user typed as `field=value`; the first line for a field wins.
    pub fn profile_value(&self, field: &str) -> Option<&str> {
        self.form_fill_profile.iter().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            (key.trim().eq_ignore_ascii_case(field) && !value.is_empty()).then_some(value)
        })
    }
}

impl Settings {
    /// What the `google.*` read tools need: `remoteTools` and `assistantGoogle`. The codes are
    /// `remote_off` and `assistant_google_off`.
    pub fn require_assistant_google(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.assistant_google {
            return Err(Refusal::new(
                "assistant_google_off",
                format!(
                    "reading Google mail and calendar is turned off in {app} Settings (assistantGoogle)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What the `google.mail_draft`, `google.mail_label`, `google.mail_archive` and `google.mail_send` tools need: the Google
    /// reads' switches and `assistantGoogleWrite`. The codes are those of `require_assistant_google` and
    /// `assistant_google_write_off`.
    pub fn require_assistant_google_write(&self) -> Result<()> {
        self.require_assistant_google()?;
        if !self.assistant_google_write {
            return Err(Refusal::new(
                "assistant_google_write_off",
                format!(
                    "drafting, labelling, archiving and sending mail is turned off in {app} Settings (assistantGoogleWrite)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What the noticing loop needs (AG-2): `assistant`, and the Google reads it makes (`remoteTools`
    /// and `assistantGoogle`). The codes are `assistant_off`, `remote_off` and `assistant_google_off`.
    pub fn require_assistant(&self) -> Result<()> {
        if !self.assistant {
            return Err(Refusal::new(
                "assistant_off",
                format!(
                    "the noticing loop is turned off in {app} Settings (assistant)",
                    app = crate::config::product()
                ),
            ));
        }
        self.require_assistant_google()
    }
}

impl Settings {
    /// What every profile call needs (ME-3): `profile`. The code is `profile_off`. The two sensitive areas also need their own
    /// switch, which `profile::switches` reads: a card without it simply leaves those entries out.
    pub fn require_profile(&self) -> Result<()> {
        if !self.profile {
            return Err(Refusal::new(
                "profile_off",
                format!(
                    "the profile is turned off in {app} Settings (profile)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// The profile switches as the profile service reads them, with [`Settings::require_profile`]'s
    /// refusal as its denial.
    #[cfg(feature = "profile")]
    pub fn profile_access(&self) -> rightkit_profile::service::Access {
        rightkit_profile::service::Access {
            enabled: self.profile,
            switches: rightkit_profile::Switches {
                health: self.profile_health,
                money: self.profile_money,
            },
            denied: self.require_profile().err().map(|refusal| {
                rightkit_profile::service::Refusal::new(refusal.code, refusal.message)
            }),
        }
    }

    /// What sync needs (ME-4): `sync`. The code is `sync_off`.
    pub fn require_sync(&self) -> Result<()> {
        if !self.sync {
            return Err(Refusal::new(
                "sync_off",
                format!(
                    "sync is turned off in {app} Settings (sync)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What `login.fill` needs: `remoteTools` and `remoteFormFillLogins`. The stable codes are
    /// `remote_off` and `logins_off`.
    pub fn require_logins(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.logins {
            return Err(Refusal::new(
                "logins_off",
                format!(
                    "saved logins are turned off in {app} Settings (remoteFormFillLogins)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// What `payment.fill` needs: `remoteTools` and `remoteFormFillPayments`. The stable codes are
    /// `remote_off` and `payments_off`.
    pub fn require_payments(&self) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.payments {
            return Err(Refusal::new(
                "payments_off",
                format!(
                    "saved cards are turned off in {app} Settings (remoteFormFillPayments)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }
}

impl Settings {
    /// What `screen.observe` needs before anything else: `remoteTools`, `remoteScreenObserve` and
    /// the disclosure grant (`remoteScreenDisclosure`). The stable codes are `remote_off`,
    /// `screen_observe_off` and `screen_disclosure_missing`. No window list is needed: any window
    /// of an app that is not blocked (`remoteBlockedApps`) is in reach.
    pub fn require_screen_observe(&self) -> Result<()> {
        self.require_screen(
            self.screen_observe,
            "screen_observe_off",
            KEY_SCREEN_OBSERVE,
        )
    }

    /// `clipboard.read`: `remoteTools`, `remoteClipboard` and the disclosure grant
    /// (`remote_off`, `clipboard_off`, `screen_disclosure_missing`).
    pub fn require_clipboard(&self) -> Result<()> {
        self.require_screen(self.clipboard, "clipboard_off", KEY_CLIPBOARD)
    }

    /// The same for `screen.act` with its own switch (`remoteScreenAct`, `screen_act_off`).
    pub fn require_screen_act(&self) -> Result<()> {
        self.require_screen(self.screen_act, "screen_act_off", KEY_SCREEN_ACT)
    }

    fn require_screen(&self, on: bool, off_code: &'static str, key: &str) -> Result<()> {
        if !self.enabled {
            return Err(Refusal::new(
                "remote_off",
                format!(
                    "remote tools are turned off in {app} Settings (remoteTools)",
                    app = crate::config::product()
                ),
            ));
        }
        if !on {
            return Err(Refusal::new(
                off_code,
                format!(
                    "this screen tool is turned off in {app} Settings ({key})",
                    app = crate::config::product()
                ),
            ));
        }
        if !self.screen_disclosure {
            return Err(Refusal::new(
                "screen_disclosure_missing",
                format!(
                    "the screen disclosure grant is not given in {app} Settings (remoteScreenDisclosure)",
                    app = crate::config::product()
                ),
            ));
        }
        Ok(())
    }

    /// True when `app_id` (or the app a launch names) is on `remoteBlockedApps`. An entry matches
    /// an id equal to it (case-insensitive) or, when either side is a path, the same file name, so
    /// a blocked `C:\Program Files\App\app.exe` also blocks the window of `app.exe`.
    pub fn app_blocked(&self, app_id: &str) -> bool {
        let id = app_id.trim();
        if id.is_empty() {
            return false;
        }
        let file = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_lowercase();
        self.blocked_apps.iter().any(|entry| {
            entry.eq_ignore_ascii_case(id)
                || ((entry.contains(['/', '\\']) || id.contains(['/', '\\']))
                    && file(entry) == file(id))
        })
    }
}

/// The text items of a published list; anything else is no list.
fn text_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Apps no remote tool ever launches, observes or drives, whatever `remoteBlockedApps` says: the host app
/// itself, System Settings (macOS, and Windows Settings: `ms-settings`, `SystemSettings.exe`), Windows
/// Security (`SecHealthUI.exe`) and the system's security and permission prompts (on a Mac
/// SecurityAgent and the LocalAuthentication UI process, `coreauthd`). Not a setting; the
/// owner's blocklist only adds to it. The crate's own list (`rightkit-automation`) says the same
/// for acting; this also covers launching and listing.
pub fn hard_floor(app_id: &str) -> bool {
    let id = app_id.trim().to_lowercase();
    let file = id.rsplit(['/', '\\']).next().unwrap_or(&id);
    // A process the host has not set up yet protects every app: nothing is launched or controlled
    // until the host has said which apps are its own.
    if !super::config::is_configured() {
        return true;
    }
    let config = super::config::config();
    config
        .protected_app_prefixes
        .iter()
        .any(|prefix| id.starts_with(&prefix.to_lowercase()))
        || config
            .protected_exe_prefix
            .as_ref()
            .is_some_and(|prefix| file.starts_with(&prefix.to_lowercase()) && file.ends_with(".exe"))
        // Windows Settings: the `ms-settings:` scheme and its AppUserModelID.
        || id.starts_with("ms-settings")
        || id.contains("immersivecontrolpanel")
        || matches!(
            id.as_str(),
            "com.apple.systempreferences"
                | "com.apple.systemsettings"
                | "com.apple.keychainaccess"
                | "com.apple.securityagent"
                | "com.apple.coreservices.uiagent"
                | "com.apple.accessibility.universalaccessauthwarn"
                // The system's Touch ID and password prompt (LocalAuthentication's UI process).
                | "com.apple.localauthentication.uiagent"
                | "com.apple.coreauthd"
                | "coreauthd"
                | "securityagent"
        )
        || matches!(
            file,
            "systemsettings.exe"
                | "securityhealthsystray.exe"
                | "consent.exe"
                | "credentialuibroker.exe"
                | "logonui.exe"
                | "sechealthui.exe"
                | "coreauthd"
                | "securityagent"
        )
}

/// A positive whole number up to `hard`; the default for anything else (absent, zero, negative,
/// fractional, not a number).
fn cap(value: &Value, default: u64, hard: u64) -> u64 {
    let number = value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|f| f.is_finite() && *f >= 1.0 && f.fract() == 0.0)
            .map(|f| f as u64)
    });
    match number {
        Some(n) if n >= 1 => n.min(hard),
        _ => default,
    }
}

#[cfg(all(test, feature = "profile"))]
mod profile_access_tests {
    use super::*;

    #[test]
    fn a_profile_that_is_off_is_denied_and_each_switch_is_carried() {
        let off = Settings::default().profile_access();
        assert!(!off.enabled && !off.switches.health && !off.switches.money);
        assert_eq!(
            off.denied.map(|refusal| refusal.code.to_string()),
            Some("profile_off".into())
        );
        let on = Settings {
            profile: true,
            profile_money: true,
            ..Settings::default()
        }
        .profile_access();
        assert!(on.enabled && !on.switches.health && on.switches.money);
        assert!(on.denied.is_none());
    }
}
