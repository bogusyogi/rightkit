//! Which subsystem an engine method, a thread or a gauge belongs to. The names are those a host's
//! subsystem table uses.

const PREFIXES: [(&str, &[&str]); 7] = [
    ("chat", &["chat.", "chat_", "claude_move_"]),
    ("send", &["share_", "open_local_network_settings"]),
    ("devicelink", &["device."]),
    ("membrane", &["membrane.", "memory."]),
    (
        "tasks",
        &["task.", "inbox.", "assist.", "profile.", "sync.", "budget."],
    ),
    (
        "monitor",
        &[
            "metrics",
            "measure.",
            "process",
            "procs.",
            "status",
            "drive_health",
        ],
    ),
    (
        "index",
        &[
            "scan",
            "last_scan",
            "disk_index",
            "cleanup_",
            "duplicates_",
            "growth",
            "children",
            "search",
            "files.",
            "storage_",
        ],
    ),
];

/// The subsystem of an engine method, by prefix; `engine` for any other.
pub fn of_method(method: &str) -> &'static str {
    PREFIXES
        .iter()
        .find(|(_, prefixes)| prefixes.iter().any(|prefix| method.starts_with(prefix)))
        .map_or("engine", |(area, _)| *area)
}

/// The subsystem of an engine thread, by name.
pub fn of_thread(name: &str) -> &'static str {
    if name.starts_with("hub-chat") {
        "chat"
    } else if name.starts_with("hub-share")
        || name.starts_with("share-")
        || name.starts_with("mesh-")
    {
        "send"
    } else if name == "hub-drive-health" || name == "hub-metrics-history" {
        "monitor"
    } else {
        "engine"
    }
}

/// The subsystem of a gauge, by the first part of its name.
pub fn of_gauge(head: &str) -> &'static str {
    match head {
        "index" | "volumeWorkers" => "index",
        "mesh" => "devicelink",
        "chat" => "chat",
        "send" => "send",
        _ => "engine",
    }
}
