//! The tool rows of an assistant's utilities: storage and cleanup, apps and uninstalling, the
//! assistant's records, the attention Inbox and engine tasks. An app takes the lists it serves.

use serde_json::json;

use crate::spec::{Ask, Effect, ToolSpec};

pub fn cleanup_specs() -> Vec<ToolSpec> {
    let none = json!({});
    let path = json!({"path": {"type": "string"}});
    let plan_id = json!({"plan_id": {"type": "string"}});
    vec![
        ToolSpec::object(
            "storage_status",
            "What is using the disk: the storage scan's last result and whether an index is current. Reads only.",
            Effect::Observe,
            Ask::Never,
            none.clone(),
            &[],
        ),
        ToolSpec::object(
            "storage_folder",
            "The indexed sizes inside one folder, largest first. Reads only.",
            Effect::Observe,
            Ask::Never,
            path.clone(),
            &["path"],
        ),
        ToolSpec::object(
            "storage_largest",
            "The largest files or folders on the disk index. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({"kind": {"type": "string", "enum": ["files", "folders"]}}),
            &[],
        ),
        ToolSpec::object(
            "duplicates_scan",
            "Find duplicate files under a folder by reading their contents within fixed limits. Reads only.",
            Effect::Observe,
            Ask::Never,
            path,
            &["path"],
        ),
        ToolSpec::object(
            "volumes_list",
            "The mounted drives and their free space. Reads only.",
            Effect::Observe,
            Ask::Never,
            none.clone(),
            &[],
        ),
        ToolSpec::object(
            "drive_health",
            "The saved drive health readings. Reads only.",
            Effect::Observe,
            Ask::Never,
            none.clone(),
            &[],
        ),
        ToolSpec::object(
            "startup_items_list",
            "What starts when the computer starts. Reads only.",
            Effect::Observe,
            Ask::Never,
            none.clone(),
            &[],
        ),
        ToolSpec::object(
            "cleanup_findings",
            "Cleanup findings the scan found, with their sizes and rules. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({"rule": {"type": "string"}}),
            &[],
        ),
        ToolSpec::object(
            "cleanup_plan",
            "Save the eligible cleanup findings as a plan. Moves nothing.",
            Effect::Observe,
            Ask::Never,
            json!({"rule": {"type": "string"}, "findings": {"type": "array", "items": {"type": "string"}}}),
            &[],
        ),
        ToolSpec::object(
            "cleanup_apply",
            "Move the items of a saved cleanup plan to the Trash after checking each again. Asks the owner once. Nothing is deleted for good.",
            Effect::Act,
            Ask::Once,
            plan_id,
            &["plan_id"],
        ),
        ToolSpec::object(
            "cleanup_restore",
            "Put a past cleanup back from the Trash. Asks the owner once.",
            Effect::Act,
            Ask::Once,
            json!({"activity_id": {"type": "string"}}),
            &["activity_id"],
        ),
        ToolSpec::object(
            "cleanup_history",
            "The cleanups already done. Reads only.",
            Effect::Observe,
            Ask::Never,
            none,
            &[],
        ),
    ]
}

pub fn uninstall_specs() -> Vec<ToolSpec> {
    let app = json!({"app": {"type": "string"}});
    vec![
        ToolSpec::object(
            "apps_list",
            "The installed apps with their size and whether they are running. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({}),
            &[],
        ),
        ToolSpec::object(
            "apps_updates",
            "The apps that have an update waiting. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({}),
            &[],
        ),
        ToolSpec::object(
            "apps_detail",
            "One app and the items that belong to it. Reads only.",
            Effect::Observe,
            Ask::Never,
            app.clone(),
            &["app"],
        ),
        ToolSpec::object(
            "uninstall_plan",
            "Choose what removing an app would move and save it as a plan. Moves nothing.",
            Effect::Observe,
            Ask::Never,
            json!({"app": {"type": "string"}, "include": {"type": "array", "items": {"type": "string"}}}),
            &["app"],
        ),
        ToolSpec::object(
            "uninstall_apply",
            "Remove an app by moving the planned items to the Trash after checking each again. Asks the owner once. Nothing is deleted for good.",
            Effect::Act,
            Ask::Once,
            json!({"plan_id": {"type": "string"}}),
            &["plan_id"],
        ),
    ]
}

pub fn assist_specs() -> Vec<ToolSpec> {
    let read = |name: &str, what: &str| {
        ToolSpec::object(name, what, Effect::Observe, Ask::Never, json!({}), &[])
    };
    let edit = |name: &str, what: &str, ask: Ask| {
        ToolSpec::object(
            name,
            what,
            Effect::Act,
            ask,
            json!({"arguments": {"type": "array", "items": {"type": "string"}}}),
            &["arguments"],
        )
    };
    vec![
        read(
            "assist_status",
            "Whether the noticing loop is on and how its last pass went. Reads only.",
        ),
        read(
            "assist_signals",
            "The mail signals the loop kept. Reads only.",
        ),
        read(
            "assist_facts",
            "The typed facts the loop kept, with their sources. Reads only.",
        ),
        read("assist_senders", "The owner's sender lists. Reads only."),
        read(
            "assist_schedule_list",
            "The assistant's schedules. Reads only.",
        ),
        read("assist_rule_list", "The assistant's rules. Reads only."),
        read(
            "assist_owner_list",
            "The addresses that count as the owner's. Reads only.",
        ),
        edit(
            "assist_senders_edit",
            "Add or remove a sender in a sender list. Asks the owner once.",
            Ask::Once,
        ),
        edit(
            "assist_replay",
            "Fetch one message again and run the noticing loop for it.",
            Ask::Never,
        ),
        edit(
            "assist_schedule_edit",
            "Propose or remove a schedule; a schedule waits for the owner's confirmation in the hub.",
            Ask::Never,
        ),
        edit(
            "assist_rule_edit",
            "Propose, disable or remove a rule; a rule does nothing until the owner approves it in the hub.",
            Ask::Never,
        ),
        edit(
            "assist_brief_set",
            "Set up the daily brief as a schedule and a rule, both waiting for the owner's confirmation.",
            Ask::Never,
        ),
    ]
}

pub fn inbox_specs() -> Vec<ToolSpec> {
    let id = json!({"id": {"type": "string"}});
    vec![
        ToolSpec::object(
            "inbox_list",
            "What the agent found for the owner, with its state. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({"state": {"type": "string"}, "limit": {"type": "integer", "minimum": 1}}),
            &[],
        ),
        ToolSpec::object(
            "inbox_get",
            "One inbox item with its evidence and proposed actions. Reads only.",
            Effect::Observe,
            Ask::Never,
            id.clone(),
            &["id"],
        ),
        ToolSpec::object(
            "inbox_dismiss",
            "Dismiss one inbox item.",
            Effect::Act,
            Ask::Never,
            id.clone(),
            &["id"],
        ),
        ToolSpec::object(
            "inbox_snooze",
            "Hide one inbox item until a later time.",
            Effect::Act,
            Ask::Never,
            json!({"id": {"type": "string"}, "for_seconds": {"type": "integer", "minimum": 1}}),
            &["id"],
        ),
        ToolSpec::object(
            "inbox_act",
            "Run one proposed action of an open inbox item as an acting task. Asks the owner once.",
            Effect::Act,
            Ask::Once,
            json!({"id": {"type": "string"}, "action": {"type": "string"}}),
            &["id"],
        ),
    ]
}

pub fn task_specs() -> Vec<ToolSpec> {
    let id = json!({"task_id": {"type": "string"}});
    let text = json!({"text": {"type": "string"}});
    vec![
        ToolSpec::object(
            "task_submit",
            "Submit one read-only task envelope to the engine.",
            Effect::Launch,
            Ask::Never,
            // It never asks, so only kinds that do nothing: an acting run is `task_act`, which
            // asks the owner.
            json!({
                "kind": {"type": "string", "enum": ["agent.request", "storage.snapshot"]},
                "params": {"type": "object"},
            }),
            &["kind"],
        ),
        ToolSpec::object(
            "task_ask",
            "Ask the agent one question; it answers with no tools.",
            Effect::Launch,
            Ask::Never,
            text.clone(),
            &["text"],
        ),
        ToolSpec::object(
            "task_act",
            "Ask the acting agent to do something; each effect is approved by the owner. Asks the owner once.",
            Effect::Launch,
            Ask::Once,
            text,
            &["text"],
        ),
        ToolSpec::object(
            "task_status",
            "A task's state. Reads only.",
            Effect::Observe,
            Ask::Never,
            id.clone(),
            &["task_id"],
        ),
        ToolSpec::object(
            "task_result",
            "A task's result. Reads only.",
            Effect::Observe,
            Ask::Never,
            id.clone(),
            &["task_id"],
        ),
        ToolSpec::object(
            "task_events",
            "A task's events. Reads only.",
            Effect::Observe,
            Ask::Never,
            id.clone(),
            &["task_id"],
        ),
        ToolSpec::object(
            "task_cancel",
            "Cancel a task.",
            Effect::Act,
            Ask::Never,
            id,
            &["task_id"],
        ),
        ToolSpec::object(
            "task_list",
            "Tasks by last change. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({"after": {"type": "integer", "minimum": 0}, "limit": {"type": "integer", "minimum": 1}}),
            &[],
        ),
        ToolSpec::object(
            "task_journal",
            "The task journal summary. Reads only.",
            Effect::Observe,
            Ask::Never,
            json!({}),
            &[],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{Caller, Surface, ERR_UNKNOWN_TOOL};

    fn rows(specs: Vec<ToolSpec>) -> Vec<(String, Effect, Ask)> {
        specs
            .into_iter()
            .map(|spec| (spec.name, spec.effect, spec.ask))
            .collect()
    }

    fn expected(table: &[(&str, Effect, Ask)]) -> Vec<(String, Effect, Ask)> {
        table
            .iter()
            .map(|(name, effect, ask)| (name.to_string(), *effect, *ask))
            .collect()
    }

    #[test]
    fn the_cleanup_tools_keep_their_effect_and_ask_level() {
        use Ask::{Never, Once};
        use Effect::{Act, Observe};
        assert_eq!(
            rows(cleanup_specs()),
            expected(&[
                ("storage_status", Observe, Never),
                ("storage_folder", Observe, Never),
                ("storage_largest", Observe, Never),
                ("duplicates_scan", Observe, Never),
                ("volumes_list", Observe, Never),
                ("drive_health", Observe, Never),
                ("startup_items_list", Observe, Never),
                ("cleanup_findings", Observe, Never),
                ("cleanup_plan", Observe, Never),
                ("cleanup_apply", Act, Once),
                ("cleanup_restore", Act, Once),
                ("cleanup_history", Observe, Never),
            ])
        );
    }

    #[test]
    fn the_uninstall_tools_keep_their_effect_and_ask_level() {
        use Ask::{Never, Once};
        use Effect::{Act, Observe};
        assert_eq!(
            rows(uninstall_specs()),
            expected(&[
                ("apps_list", Observe, Never),
                ("apps_updates", Observe, Never),
                ("apps_detail", Observe, Never),
                ("uninstall_plan", Observe, Never),
                ("uninstall_apply", Act, Once),
            ])
        );
    }

    #[test]
    fn the_assist_tools_keep_their_effect_and_ask_level() {
        use Ask::{Never, Once};
        use Effect::{Act, Observe};
        assert_eq!(
            rows(assist_specs()),
            expected(&[
                ("assist_status", Observe, Never),
                ("assist_signals", Observe, Never),
                ("assist_facts", Observe, Never),
                ("assist_senders", Observe, Never),
                ("assist_schedule_list", Observe, Never),
                ("assist_rule_list", Observe, Never),
                ("assist_owner_list", Observe, Never),
                ("assist_senders_edit", Act, Once),
                ("assist_replay", Act, Never),
                ("assist_schedule_edit", Act, Never),
                ("assist_rule_edit", Act, Never),
                ("assist_brief_set", Act, Never),
            ])
        );
    }

    #[test]
    fn the_inbox_tools_keep_their_effect_and_ask_level() {
        use Ask::{Never, Once};
        use Effect::{Act, Observe};
        assert_eq!(
            rows(inbox_specs()),
            expected(&[
                ("inbox_list", Observe, Never),
                ("inbox_get", Observe, Never),
                ("inbox_dismiss", Act, Never),
                ("inbox_snooze", Act, Never),
                ("inbox_act", Act, Once),
            ])
        );
    }

    #[test]
    fn a_task_that_acts_cannot_be_submitted_without_asking() {
        let submit = task_specs()
            .into_iter()
            .find(|spec| spec.name == "task_submit")
            .expect("task_submit");
        let allowed = |kind: &str| {
            crate::spec::validate_args(&submit.input_schema, &json!({ "kind": kind })).is_ok()
        };
        assert!(allowed("agent.request"));
        assert!(allowed("storage.snapshot"));
        for kind in ["agent.act", "agent.engine", "agent.relay", "anything.else"] {
            assert!(!allowed(kind), "{kind}");
        }
    }

    #[test]
    fn the_task_tools_keep_their_effect_and_ask_level() {
        use Ask::{Never, Once};
        use Effect::{Act, Launch, Observe};
        assert_eq!(
            rows(task_specs()),
            expected(&[
                ("task_submit", Launch, Never),
                ("task_ask", Launch, Never),
                ("task_act", Launch, Once),
                ("task_status", Observe, Never),
                ("task_result", Observe, Never),
                ("task_events", Observe, Never),
                ("task_cancel", Act, Never),
                ("task_list", Observe, Never),
                ("task_journal", Observe, Never),
            ])
        );
    }

    #[test]
    fn a_listed_tool_is_admitted_on_a_surface_and_an_unlisted_one_is_not() {
        let caller = Caller::new("host").with_surface(Surface::Cli);
        assert!(crate::exposure::admit(&cleanup_specs(), "cleanup_apply", &caller).is_ok());
        let refused = crate::exposure::admit(&cleanup_specs(), "uninstall_apply", &caller)
            .expect_err("not in this list");
        assert_eq!(refused.code, ERR_UNKNOWN_TOOL);
    }
}
