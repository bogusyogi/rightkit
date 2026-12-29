//! Idle lanes read from Claude Code `stream-json` lines through the real parser and task board
//! (rightkit#1292): unknown until every source has reported, then a known count of ready work.
#![cfg(feature = "claude")]

use rightkit_agents::claude::StreamParser;
use rightkit_agents::tasks::{Observation, TaskBoard};
use serde_json::{json, Value};

/// A session: the parser and the board a host keeps beside it.
struct Lanes {
    parser: StreamParser,
    board: TaskBoard,
    calls: u32,
}

impl Lanes {
    fn line(&mut self, line: Value) {
        let events = self
            .parser
            .parse_line(&line.to_string())
            .expect("parse stream-json line");
        self.board.apply_all(&events);
    }

    /// One assistant tool call; returns its tool-use id.
    fn call(&mut self, name: &str, input: Value) -> String {
        self.calls += 1;
        let id = format!("toolu_{}", self.calls);
        self.line(
            json!({"type": "assistant", "session_id": "s1", "message": {"content": [
                {"type": "tool_use", "id": id, "name": name, "input": input}
            ]}}),
        );
        id
    }

    fn result(&mut self, id: &str, content: &str) {
        self.line(
            json!({"type": "user", "session_id": "s1", "message": {"content": [
                {"type": "tool_result", "tool_use_id": id, "content": content}
            ]}}),
        );
    }

    fn create(&mut self, number: u32) {
        let id = self.call("TaskCreate", json!({"subject": format!("task {number}")}));
        self.result(&id, &format!("Task #{number} created successfully"));
    }

    fn update(&mut self, input: Value) {
        let id = self.call("TaskUpdate", input);
        self.result(&id, "Updated task");
    }

    fn ready(&self) -> Vec<&str> {
        self.board
            .ready_tasks()
            .iter()
            .map(|task| task.id.as_str())
            .collect()
    }
}

fn known(value: u32) -> Observation {
    Observation::Known { value }
}

#[test]
fn idle_lanes_are_unknown_until_reported_and_follow_blockers_deletes_and_agents() {
    let mut lanes = Lanes {
        parser: StreamParser::new(),
        board: TaskBoard::new(),
        calls: 0,
    };
    assert_eq!(lanes.board.idle_lanes(), Observation::Unknown);
    lanes.line(json!({"type": "system", "subtype": "init", "session_id": "s1"}));
    lanes.board.set_capacity(Some(4));
    assert_eq!(
        lanes.board.idle_lanes(),
        Observation::Unknown,
        "no task list has been reported"
    );

    for number in 1..=4 {
        lanes.create(number);
    }
    assert_eq!(lanes.board.idle_lanes(), known(4));
    lanes.board.set_capacity(None);
    assert_eq!(lanes.board.idle_lanes(), Observation::Unknown);
    lanes.board.set_capacity(Some(4));

    lanes.update(json!({"taskId": "2", "addBlockedBy": ["1"]}));
    assert_eq!(lanes.ready(), ["1", "3", "4"]);
    lanes.update(json!({"taskId": "1", "addBlocks": ["3"]}));
    assert_eq!(lanes.ready(), ["1", "4"]);
    assert_eq!(lanes.board.idle_lanes(), known(2));

    lanes.update(json!({"taskId": "4", "status": "deleted"}));
    assert_eq!(lanes.ready(), ["1"]);
    assert_eq!(lanes.board.tasks().len(), 3);

    let agent = lanes.call("Agent", json!({"description": "work on task 1"}));
    assert!(lanes.board.assign("1", &agent));
    assert_eq!(lanes.board.running_agents(), 1);
    assert_eq!(lanes.board.idle_lanes(), known(0));
    lanes.update(json!({"taskId": "1", "status": "completed"}));
    lanes.result(&agent, "done");
    assert_eq!(lanes.board.running_agents(), 0);
    assert_eq!(lanes.ready(), ["2", "3"]);
    assert_eq!(lanes.board.idle_lanes(), known(2));

    // Deleting a blocker releases what it blocked instead of leaving an unknown id behind.
    lanes.create(5);
    lanes.update(json!({"taskId": "5", "addBlockedBy": ["3"]}));
    assert_eq!(lanes.ready(), ["2", "3"]);
    lanes.update(json!({"taskId": "3", "status": "deleted"}));
    assert_eq!(lanes.ready(), ["2", "5"]);
}
