//! Antigravity (Google) chats: where Antigravity keeps them, and how a message reaches one.
//!
//! Desktop & IDE conversations receive messages in their native hooks. Only the CLI can
//! resume a conversation from its own SQLite index. Never try to wake a desktop chat in
//! the CLI or create a different conversation in its place (prana#872).
//!
//! Reaching a CLI chat is `agy --conversation <conversation id> --print <content> --print-timeout 30s
//! --output-format json` (stdin closed), which runs one turn of that conversation with the text and
//! prints `{"conversation_id":…,"status":"SUCCESS","response":…,…}`. The receipt comes from that
//! `status`: `delivered` on `SUCCESS`, and also when agy's wait ran out with `turn still in
//! progress` (the chat has the message and is answering it; the bridge needs the message taken,
//! not the answer: observed 2026-12-02 on the Dell, where a 150 s wait ended that way and the chat
//! had read the message); `refused` on any other status or a non-zero exit (agy's own error text,
//! from stdout or stderr, is carried in the reason), and `unsupported` when agy is not installed. The earlier `agy agentapi send-message` entry only works from inside Antigravity: from
//! outside it fails with `ANTIGRAVITY_LS_ADDRESS is not set` and then `unauthenticated: missing CSRF
//! token` (observed with agy 1.5.20 on the Dell, bogusyogi/pulse#729).

pub use rightkit_chat_bridge_core::chat::antigravity::*;
#[cfg(test)]
use rightkit_db::DbOptions;

#[cfg(test)]
mod surface_tests {
    use super::*;

    #[test]
    fn only_a_queued_hook_can_skip_the_inbox_after_an_unsuccessful_push() {
        assert!(super::super::reached_chat(queued_for_hook().state));
        assert!(!super::super::reached_chat(
            cli_failed("error", "conversation unavailable").state
        ));
    }

    #[test]
    fn ide_conversations_are_visible_and_never_resumed_by_the_cli()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!(
            "agy-index-{}-{}",
            std::process::id(),
            super::super::envelope::now_ms()
        ));
        std::fs::create_dir(&root)?;
        for (folder, id) in [
            ("antigravity-ide", "ide"),
            ("antigravity", "desktop"),
            ("antigravity-cli", "cli"),
        ] {
            let dir = root.join(folder);
            std::fs::create_dir(&dir)?;
            let db = DbOptions::new(dir.join("conversation_summaries.db")).open_writer()?;
            db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, last_modified_time TEXT, workspace_uris TEXT, status TEXT)")?;
            db.execute("INSERT INTO conversation_summaries VALUES (?1, ?1, '2026-12-20 00:00:00+00:00', '[]', 'CASCADE_RUN_STATUS_RUNNING')", [id])?;
        }
        let mut ids: Vec<_> = list_in(&root, 10).into_iter().map(|s| s.id).collect();
        ids.sort();
        assert_eq!(ids, ["cli", "desktop", "ide"]);
        assert_eq!(route(&root, "cli"), Route::Cli);
        for id in ["desktop", "ide", "missing"] {
            assert_eq!(route(&root, id), Route::Hook);
        }
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
