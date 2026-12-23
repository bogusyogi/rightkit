// Journeys through the drive loop's own event and submit paths: keys in, host
// calls and transcript out. They run at the lowest
// layer that reaches the behaviour.

use super::*;
use crate::api_sessions::rewind::{RewindMode, RewindPoint, RewindReport};
use rightkit_terminal_ui::ratatui::backend::TestBackend;
use rightkit_terminal_ui::terminal::{Background, ColorDepth, InsertMode};
use rightkit_terminal_ui::transcript::timeline::{ToolStatus, UserQuestionPrompt};

#[derive(Default)]
struct HostState {
    calls: Vec<String>,
    mode: Option<rightkit_agent_policy::PermissionMode>,
    settings: crate::tui_projects::TuiSettings,
    session: Option<String>,
    directory: Option<String>,
}

/// A host that records what the drive loop asks of it.
#[derive(Clone, Default)]
struct RecordingHost(Arc<Mutex<HostState>>);

impl RecordingHost {
    fn note(&self, call: String) {
        self.0.lock().unwrap().calls.push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }

    fn called(&self, prefix: &str) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| call.starts_with(prefix))
            .collect()
    }
}

impl TurnHost for RecordingHost {
    fn spawn_turn(&self, prompt: String) -> JoinHandle<i32> {
        self.note(format!("turn:{prompt}"));
        tokio::spawn(async { 0 })
    }

    async fn cancel_turn(&self) -> Result<(), String> {
        self.note("cancel".into());
        Ok(())
    }

    fn resolve_command(&self, input: &str) -> Option<String> {
        input
            .starts_with('/')
            .then(|| crate::cli::command_registry::CommandRouter.resolve(input))
            .flatten()
    }

    fn check_command(&self, _name: &str, _mid_turn: bool) -> Result<(), String> {
        Ok(())
    }

    async fn execute_command(&self, name: &str, rest: &str) -> bool {
        self.note(format!("command:{name}:{rest}"));
        name == "/quit"
    }

    fn permission_mode(&self) -> rightkit_agent_policy::PermissionMode {
        self.0
            .lock()
            .unwrap()
            .mode
            .unwrap_or(rightkit_agent_policy::PermissionMode::Ask)
    }

    fn set_permission_mode(&self, mode: rightkit_agent_policy::PermissionMode) {
        self.0.lock().unwrap().mode = Some(mode);
    }

    fn current_session(&self) -> Option<String> {
        self.0.lock().unwrap().session.clone()
    }

    async fn switch_session(&self, id: &SessionId) -> Result<(), String> {
        self.note(format!("switch:{}", id.0));
        self.0.lock().unwrap().session = Some(id.0.clone());
        Ok(())
    }

    async fn new_session(&self) -> Result<SessionId, String> {
        self.note("new_session".into());
        Ok(SessionId("fresh".into()))
    }

    async fn session_action(
        &self,
        action: &str,
        session_id: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        self.note(format!(
            "session:{action}:{session_id}:{}",
            value.unwrap_or("")
        ));
        Ok(match action {
            "fork" => "Forked session clone-1".into(),
            "export" => "<p>exported</p>".into(),
            other => format!("{other} ok"),
        })
    }

    fn tui_settings(&self) -> crate::tui_projects::TuiSettings {
        self.0.lock().unwrap().settings.clone()
    }

    async fn set_tui_setting(&self, key: &str, value: &str) -> Result<String, String> {
        self.note(format!("set:{key}={value}"));
        let mut state = self.0.lock().unwrap();
        match key {
            "theme" => state.settings.theme = value.into(),
            "fullscreen" => state.settings.fullscreen = value == "on",
            _ => {}
        }
        Ok(format!("{key} updated"))
    }

    async fn resolve_credential_request(
        &self,
        _session_id: &str,
        request_id: &str,
        action: &str,
        secret: Option<&str>,
    ) -> Result<(), String> {
        self.note(format!(
            "credential:{request_id}:{action}:{}",
            secret.unwrap_or("")
        ));
        Ok(())
    }

    async fn trust_workspace(&self, root: &str) -> Result<(), String> {
        self.note(format!("trust:{root}"));
        Ok(())
    }

    async fn answer_question(
        &self,
        question_id: &str,
        answers: serde_json::Value,
    ) -> Result<(), String> {
        self.note(format!("answer:{question_id}:{answers}"));
        Ok(())
    }

    async fn goal_op(&self, op: &str, text: Option<&str>) -> Result<serde_json::Value, String> {
        self.note(format!("goal:{op}:{}", text.unwrap_or("")));
        Ok(serde_json::json!({}))
    }

    fn active_directory(&self) -> Option<String> {
        self.0.lock().unwrap().directory.clone()
    }

    async fn worktree_action(&self, action: &str, args: &[&str]) -> Result<String, String> {
        self.note(format!("worktree:{action}:{}", args.join(" ")));
        Ok(match action {
            "list" => "worktree /repo\nHEAD 1111111\nbranch refs/heads/main\n\nworktree /trees/wt-feature-x\nHEAD 2222222\nbranch refs/heads/feature-x\n\n".into(),
            other => format!("{other} done"),
        })
    }

    async fn workspace_diff(&self, _turn_only: bool) -> Result<String, String> {
        self.note("diff".into());
        Ok("--- a/notes.txt\n+++ b/notes.txt\n@@ -1 +1 @@\n-inspection baseline\n+inspection changed\n".into())
    }

    async fn hooks_status(&self) -> Result<String, String> {
        Ok("Hooks: 2 configured (commands redacted)".into())
    }

    async fn session_log(&self, session_id: &str) -> Result<String, String> {
        Ok(format!("Session event trace · {session_id}\nusageUpdated"))
    }

    async fn rewind_points(&self) -> Result<Vec<RewindPoint>, String> {
        let point = |text: &str, nth_from_end| RewindPoint {
            text: text.into(),
            nth_from_end,
            created_at: String::new(),
        };
        Ok(vec![
            point("FIRST-REWIND-PROMPT", 0),
            point("SECOND-REWIND-PROMPT", 0),
        ])
    }

    async fn rewind_to(
        &self,
        point: &RewindPoint,
        mode: RewindMode,
    ) -> Result<RewindReport, String> {
        self.note(format!("rewind:{}:{mode:?}", point.text));
        Ok(RewindReport {
            text: point.text.clone(),
            conversation_rewound: true,
            ..Default::default()
        })
    }
}

struct Rig {
    host: RecordingHost,
    composer: Composer,
    nav: NavView,
    session: SessionState,
    transcript: Transcript,
    surface: Surface,
    interjections: InterjectionBuffer,
    pending_echoes: std::collections::VecDeque<String>,
    turn: Option<JoinHandle<i32>>,
    requester: FrameRequester,
    should_exit: bool,
    viewed_agent: Option<AgentId>,
    paging: HistoryPaging,
}

impl Rig {
    fn new() -> Self {
        crate::scratch_state::use_scratch_state();
        let (draw_tx, _) = broadcast::channel(1);
        Self {
            host: RecordingHost::default(),
            composer: Composer::new(),
            nav: NavView::new(),
            session: SessionState::new(LOCAL_SESSION_ID),
            transcript: Transcript::new(),
            surface: Surface::new(80, 24, 17, 7, InsertMode::ScrollRegion),
            interjections: InterjectionBuffer::new(),
            pending_echoes: std::collections::VecDeque::new(),
            turn: None,
            requester: rightkit_terminal_ui::scheduler::spawn(draw_tx),
            should_exit: false,
            viewed_agent: None,
            paging: HistoryPaging::default(),
        }
    }

    async fn event(&mut self, event: TuiEvent) {
        super::handle_event(
            &self.host,
            &event,
            TuiView {
                composer: &mut self.composer,
                nav: &mut self.nav,
                session: &mut self.session,
                transcript: &mut self.transcript,
                viewed_agent: &mut self.viewed_agent,
                paging: &mut self.paging,
            },
            &mut self.surface,
            &self.interjections,
            LoopState {
                slots: TurnSlots {
                    pending_echoes: &mut self.pending_echoes,
                    turn: &mut self.turn,
                },
                should_exit: &mut self.should_exit,
            },
            &self.requester,
        )
        .await;
    }

    async fn chord(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.event(TuiEvent::Key(KeyEvent::new(code, modifiers)))
            .await;
    }

    async fn key(&mut self, code: KeyCode) {
        self.chord(code, KeyModifiers::NONE).await;
    }

    async fn ctrl(&mut self, ch: char) {
        self.chord(KeyCode::Char(ch), KeyModifiers::CONTROL).await;
    }

    /// The submit path for one prompt or command line.
    async fn submit(&mut self, text: &str) {
        let exit = super::handle_submit(
            &self.host,
            text.to_string(),
            TuiView {
                composer: &mut self.composer,
                nav: &mut self.nav,
                session: &mut self.session,
                transcript: &mut self.transcript,
                viewed_agent: &mut self.viewed_agent,
                paging: &mut self.paging,
            },
            &mut self.surface,
            &self.interjections,
            TurnSlots {
                pending_echoes: &mut self.pending_echoes,
                turn: &mut self.turn,
            },
            &self.requester,
        )
        .await;
        self.should_exit |= exit;
    }

    fn record(&mut self, event: DaemonEvent) {
        self.session.record(&mut self.transcript, event);
    }

    fn shown(&self) -> String {
        self.transcript.inspection_lines(200).join("\n")
    }

    /// One finished shell call, as the runtime reports it.
    fn shell_row(&mut self, id: &str, command: &str, output: &str) {
        self.record(DaemonEvent::ToolStarted {
            call_id: id.into(),
            name: "shell".into(),
            args_preview: serde_json::json!({ "command": command }).to_string(),
        });
        self.record(DaemonEvent::ToolUpdated {
            call_id: id.into(),
            status: ToolStatus::Succeeded,
            output_preview: output.into(),
        });
    }

    fn user_turn(&mut self, text: &str) {
        self.record(DaemonEvent::UserMessage { text: text.into() });
    }

    fn running_turn(&mut self) {
        self.turn = Some(tokio::spawn(std::future::pending::<i32>()));
        self.composer.set_streaming(true);
    }
}

/// The text a full-screen inspection view paints.
fn inspection_screen(session: &mut SessionState) -> String {
    let theme = Theme::new(Background::Dark, ColorDepth::Monochrome);
    let mut terminal =
        rightkit_terminal_ui::ratatui::Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            session
                .inspection
                .as_mut()
                .expect("an inspection view is open")
                .render(frame, area, &theme);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..24)
        .map(|y| {
            (0..100)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_slash_command_stays_local_and_a_command_shaped_typo_is_not_sent() {
    let mut rig = Rig::new();
    rig.submit("/definitely-not-a-command").await;
    assert!(rig.turn.is_none());
    assert!(rig.host.called("turn:").is_empty());
    assert!(
        rig.shown()
            .contains("Unknown command: /definitely-not-a-command"),
        "{}",
        rig.shown()
    );

    rig.submit("help").await;
    assert_eq!(rig.host.called("turn:"), vec!["turn:help".to_string()]);
}

#[tokio::test]
async fn a_path_that_starts_with_a_slash_is_still_a_prompt() {
    let mut rig = Rig::new();
    rig.submit("/var/log/out.log shows what").await;
    assert_eq!(
        rig.host.called("turn:"),
        vec!["turn:/var/log/out.log shows what".to_string()]
    );
}

#[tokio::test]
async fn shift_tab_cycles_permission_modes_and_keeps_the_draft() {
    let mut rig = Rig::new();
    rig.composer.set_text("draft stays");
    let mut seen = Vec::new();
    for _ in 0..5 {
        rig.chord(KeyCode::BackTab, KeyModifiers::SHIFT).await;
        seen.push(permission_mode_footer_label(rig.host.permission_mode()));
        assert_eq!(
            rig.composer.cursor_line_text(),
            "draft stays",
            "mode cycling must not touch the draft"
        );
    }
    assert_eq!(
        seen,
        ["⏵⏵ Accept edits", "⏵⏵ Auto", "⚠ Yolo", "⏸ Plan", "Ask"],
        "full cycle returns to Ask"
    );
}

#[tokio::test]
async fn ctrl_c_cancels_the_running_turn_and_keeps_the_draft() {
    let mut rig = Rig::new();
    rig.running_turn();
    rig.composer.set_text("unsent draft");
    rig.ctrl('c').await;
    assert!(rig.turn.is_none());
    assert_eq!(rig.host.called("cancel").len(), 1);
    assert_eq!(rig.composer.cursor_line_text(), "unsent draft");
    assert!(!rig.should_exit);
}

#[tokio::test]
async fn a_second_ctrl_c_on_an_idle_empty_composer_quits() {
    let mut rig = Rig::new();
    rig.ctrl('c').await;
    assert!(!rig.should_exit, "one press never quits");
    rig.ctrl('c').await;
    assert!(rig.should_exit);
}

#[tokio::test]
async fn quit_and_its_aliases_each_leave_the_tui() {
    for alias in ["/quit", "/exit", "/q"] {
        let mut rig = Rig::new();
        rig.submit(alias).await;
        assert!(rig.should_exit, "{alias} did not quit");
        assert!(rig.host.called("turn:").is_empty(), "{alias} is local");
    }
}

#[tokio::test]
async fn new_clear_and_cls_each_start_a_new_session_without_a_turn() {
    let mut rig = Rig::new();
    for (index, alias) in ["/new", "/cls", "/clear"].into_iter().enumerate() {
        rig.composer.set_text(alias);
        rig.key(KeyCode::Enter).await;
        assert_eq!(
            rig.host.called("new_session").len(),
            index + 1,
            "{alias} starts a new session: {}",
            rig.shown()
        );
    }
    assert!(rig.host.called("turn:").is_empty(), "aliases are local");
}

#[tokio::test]
async fn ctrl_l_asks_for_a_screen_clear_and_keeps_the_session() {
    let mut rig = Rig::new();
    rig.user_turn("first ctrl l prompt");
    rig.ctrl('l').await;
    assert!(rig.session.clear_screen_requested);
    assert!(rig.shown().contains("first ctrl l prompt"));
    assert!(rig.host.called("new_session").is_empty());
}

#[tokio::test]
async fn a_long_shell_output_collapses_to_a_count_and_ctrl_o_expands_it() {
    let mut rig = Rig::new();
    let output = (1..=300)
        .map(|line| format!("outline {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    rig.user_turn("print a lot");
    rig.shell_row("lo", "seq 1 300", &output);
    let collapsed = rig.shown();
    assert!(collapsed.contains("300 lines · ctrl+o"), "{collapsed}");
    assert!(!collapsed.contains("outline 300"), "{collapsed}");

    rig.ctrl('o').await;
    let expanded = rig.shown();
    assert!(expanded.contains("outline 300"), "{expanded}");
    assert!(expanded.matches("outline ").count() > 30, "{expanded}");
}

#[tokio::test]
async fn ctrl_o_after_a_text_only_turn_has_nothing_to_expand() {
    let mut rig = Rig::new();
    rig.user_turn("turn one");
    rig.shell_row("c1", "echo first-turn-row-3141", "first-turn-row-3141");
    rig.user_turn("turn two");
    let before = rig.shown().matches("first-turn-row-3141").count();

    rig.ctrl('o').await;
    let shown = rig.shown();
    assert_eq!(
        shown.matches("first-turn-row-3141").count(),
        before,
        "an old turn's tool row must not be re-appended:\n{shown}"
    );
    assert!(shown.contains("Nothing to expand."), "{shown}");
}

#[tokio::test]
async fn ctrl_o_after_a_new_tool_turn_expands_only_the_new_row() {
    let mut rig = Rig::new();
    rig.user_turn("old turn");
    rig.shell_row("o1", "echo old-turn-row-2718", "old-turn-row-2718");
    rig.user_turn("new turn");
    let output = (1..=300)
        .map(|line| format!("newrow {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    rig.shell_row("o2", "print rows", &output);
    let before = rig.shown().matches("old-turn-row-2718").count();

    rig.ctrl('o').await;
    let shown = rig.shown();
    assert!(shown.contains("newrow 300"), "{shown}");
    assert_eq!(
        shown.matches("old-turn-row-2718").count(),
        before,
        "{shown}"
    );
}

#[tokio::test]
async fn the_credential_card_masks_the_secret_and_hands_it_only_to_the_host() {
    const TOKEN: &str = "fake-token-000111222";
    let mut rig = Rig::new();
    rig.record(DaemonEvent::CredentialRequested {
        tool_call_id: "cred-1".into(),
        provider: "cloudflare".into(),
    });
    rig.session.approval_input_safe = true;
    for ch in TOKEN.chars() {
        rig.key(KeyCode::Char(ch)).await;
    }
    let card = rig.session.interaction_text().expect("credential card");
    assert!(card.contains("cloudflare"), "{card}");
    assert!(card.contains(&"•".repeat(TOKEN.len())), "{card}");
    assert!(!card.contains(TOKEN), "credential shown in clear text");
    assert!(rig.composer.is_empty(), "the secret reached the composer");

    rig.key(KeyCode::Enter).await;
    assert_eq!(
        rig.host.called("credential:"),
        vec![format!("credential:cred-1:supply:{TOKEN}")]
    );
    assert!(!rig.shown().contains(TOKEN), "credential in the transcript");
    assert!(rig.host.called("turn:").is_empty());
    assert!(rig.session.pending_credential.is_none());
}

#[tokio::test]
async fn escape_on_the_credential_card_cancels_without_sending_anything_typed() {
    let mut rig = Rig::new();
    rig.record(DaemonEvent::CredentialRequested {
        tool_call_id: "cred-2".into(),
        provider: "cloudflare".into(),
    });
    rig.session.approval_input_safe = true;
    for ch in "half".chars() {
        rig.key(KeyCode::Char(ch)).await;
    }
    rig.key(KeyCode::Esc).await;
    assert_eq!(
        rig.host.called("credential:"),
        vec!["credential:cred-2:cancel:".to_string()]
    );
    assert!(rig.session.pending_credential.is_none());
}

#[tokio::test]
async fn the_trust_card_names_the_folder_and_only_yes_records_trust() {
    for (answer, trusted) in [('y', true), ('n', false)] {
        let mut rig = Rig::new();
        rig.session.pending_trust = Some("/fixture/untrusted-folder".into());
        let card = rig.session.interaction_text().expect("trust card");
        assert!(card.contains("Trust this folder? (yes/no)"), "{card}");
        assert!(card.contains("untrusted-folder"), "{card}");
        assert!(
            rig.host.called("trust:").is_empty(),
            "nothing is trusted before the user answers"
        );

        rig.key(KeyCode::Char(answer)).await;
        assert!(rig.session.pending_trust.is_none());
        assert!(rig.composer.is_empty(), "the answer is not typed");
        if trusted {
            assert_eq!(
                rig.host.called("trust:"),
                vec!["trust:/fixture/untrusted-folder".to_string()]
            );
            assert!(
                rig.shown().contains("Trusted workspace:"),
                "{}",
                rig.shown()
            );
        } else {
            assert!(rig.host.called("trust:").is_empty());
            assert!(
                rig.shown().contains("Workspace left untrusted"),
                "{}",
                rig.shown()
            );
        }
    }
}

fn database_question() -> UserQuestionPrompt {
    UserQuestionPrompt {
        header: "Database".into(),
        question: "Which database should the service use?".into(),
        options: vec!["Postgres".into(), "SQLite".into()],
        descriptions: vec![
            "Relational, battle tested".into(),
            "Embedded, zero setup".into(),
        ],
        multi_select: false,
    }
}

fn asked(rig: &mut Rig) {
    rig.running_turn();
    rig.record(DaemonEvent::UserQuestionAsked {
        question_id: "q1".into(),
        questions: vec![database_question()],
    });
    rig.session.approval_input_safe = true;
}

#[tokio::test]
async fn the_question_card_numbers_options_with_descriptions_and_a_free_text_row() {
    let mut rig = Rig::new();
    asked(&mut rig);
    let card = rig.session.interaction_text().expect("question card");
    for needle in [
        "Which database should the service use?",
        "› 1  Postgres",
        "Relational, battle tested",
        "2  SQLite",
        "Embedded, zero setup",
        "3  Type my own answer",
        "esc decline",
    ] {
        assert!(card.contains(needle), "card missing {needle:?}:\n{card}");
    }
}

#[tokio::test]
async fn a_question_is_answered_by_arrow_digit_or_typed_text() {
    for (keys, expected) in [
        (vec![KeyCode::Down, KeyCode::Enter], "SQLite"),
        (vec![KeyCode::Char('1')], "Postgres"),
        (
            [KeyCode::Down, KeyCode::Down]
                .into_iter()
                .chain("DuckDB please".chars().map(KeyCode::Char))
                .chain([KeyCode::Enter])
                .collect(),
            "DuckDB please",
        ),
    ] {
        let mut rig = Rig::new();
        asked(&mut rig);
        for code in keys {
            rig.key(code).await;
        }
        let answers = rig.host.called("answer:");
        assert_eq!(answers.len(), 1, "{expected}: {answers:?}");
        assert!(
            answers[0].contains(&format!("\"Database\":\"{expected}\"")),
            "{answers:?}"
        );
    }
}

#[tokio::test]
async fn escape_declines_the_question_and_the_turn_continues() {
    let mut rig = Rig::new();
    asked(&mut rig);
    rig.key(KeyCode::Esc).await;
    assert!(rig.turn.is_some(), "Esc must not kill the turn");
    assert!(rig.host.called("cancel").is_empty());
    assert!(rig.session.pending_question.is_none());
    let answers = rig.host.called("answer:");
    assert!(answers[0].contains("__declined"), "{answers:?}");
}

#[tokio::test]
async fn escape_in_a_child_chat_returns_to_the_parent_and_the_draft_stays_with_the_child() {
    let mut rig = Rig::new();
    rig.user_turn("delegate this task");
    let child = AgentId("child-1".into());
    rig.viewed_agent = Some(child.clone());
    rig.session.active_agent = Some(child);
    rig.composer.set_text("child draft must stay with child");

    rig.key(KeyCode::Esc).await;
    assert!(rig.session.active_agent.is_none());
    assert!(rig.viewed_agent.is_none());
    assert!(rig.composer.is_empty());
    assert!(
        rig.shown().contains("Returned to parent chat."),
        "{}",
        rig.shown()
    );
}

#[tokio::test]
async fn escape_twice_rewinds_the_conversation_and_restores_the_prompt() {
    let mut rig = Rig::new();
    rig.key(KeyCode::Esc).await;
    rig.key(KeyCode::Esc).await;
    assert!(rig.session.rewind.is_some(), "{}", rig.shown());
    // The newest prompt is preselected; step up to the first.
    rig.key(KeyCode::Up).await;
    rig.key(KeyCode::Enter).await;
    // Second choice: the conversation only.
    rig.key(KeyCode::Down).await;
    rig.key(KeyCode::Enter).await;

    assert_eq!(
        rig.host.called("rewind:"),
        vec!["rewind:FIRST-REWIND-PROMPT:Conversation".to_string()]
    );
    assert_eq!(rig.composer.cursor_line_text(), "FIRST-REWIND-PROMPT");
    assert!(rig.session.rewind.is_none());
}

async fn switch(rig: &mut Rig, id: &str) {
    super::switch_to_session(
        &rig.host,
        SessionId(id.into()),
        TuiView {
            composer: &mut rig.composer,
            nav: &mut rig.nav,
            session: &mut rig.session,
            transcript: &mut rig.transcript,
            viewed_agent: &mut rig.viewed_agent,
            paging: &mut rig.paging,
        },
        &mut rig.surface,
        false,
    )
    .await;
}

#[tokio::test]
async fn each_chat_keeps_its_own_unsent_draft_across_a_switch() {
    let mut rig = Rig::new();
    rig.session = SessionState::new("a");
    rig.host.0.lock().unwrap().session = Some("a".into());
    rig.composer.set_text("DRAFT-ALPHA-UNSENT");

    switch(&mut rig, "b").await;
    assert!(
        rig.composer.is_empty(),
        "the other chat must not inherit the draft"
    );
    rig.composer.set_text("DRAFT-BETA-UNSENT");
    switch(&mut rig, "a").await;
    assert_eq!(rig.composer.cursor_line_text(), "DRAFT-ALPHA-UNSENT");
}

#[tokio::test]
async fn a_pasted_image_path_goes_with_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("pasted-shot.png");
    std::fs::write(&image, [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).unwrap();

    let mut rig = Rig::new();
    rig.event(TuiEvent::Paste(image.to_string_lossy().into_owned()))
        .await;
    assert!(!rig.composer.is_empty());
    rig.event(TuiEvent::Paste(" what is in this picture".into()))
        .await;
    rig.key(KeyCode::Enter).await;

    let turns = rig.host.called("turn:");
    assert_eq!(turns.len(), 1, "{turns:?}");
    assert!(turns[0].contains("pasted-shot.png"), "{turns:?}");
    assert!(turns[0].contains("what is in this picture"), "{turns:?}");
    assert!(rig.shown().contains("Attaching 1 image"), "{}", rig.shown());
}

#[tokio::test]
async fn goal_commands_reach_the_goal_authority_without_a_turn() {
    let mut rig = Rig::new();
    for command in [
        "/goal set GOAL-ONE",
        "/goal edit GOAL-TWO",
        "/goal pause",
        "/goal resume",
        "/goal clear",
        "/goal",
    ] {
        rig.submit(command).await;
    }
    assert_eq!(
        rig.host.called("goal:"),
        [
            "goal:set:GOAL-ONE",
            "goal:edit:GOAL-TWO",
            "goal:pause:",
            "goal:resume:",
            "goal:clear:",
            "goal:get:",
        ]
    );
    assert!(rig.shown().contains("No goal is set for this chat"));
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn export_html_writes_the_chosen_format_into_the_session_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    rig.host.0.lock().unwrap().directory = Some(dir.path().to_string_lossy().into_owned());
    rig.submit("/export html").await;

    assert_eq!(
        rig.host.called("session:export:"),
        vec![format!("session:export:{LOCAL_SESSION_ID}:html")]
    );
    let written = dir.path().join(export_file_name(LOCAL_SESSION_ID, "html"));
    assert_eq!(std::fs::read_to_string(written).unwrap(), "<p>exported</p>");
    assert!(rig.shown().contains("(html)"), "{}", rig.shown());
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn worktree_add_list_and_remove_go_to_the_host_and_stay_local() {
    let mut rig = Rig::new();
    rig.submit("/worktree add feature-x HEAD /trees/wt-feature-x")
        .await;
    let added = rig.host.called("worktree:add:");
    assert_eq!(added.len(), 1, "{:?}", rig.host.calls());
    assert!(
        added[0].contains("feature-x") && added[0].contains("wt-feature-x"),
        "{added:?}"
    );
    rig.submit("/worktree").await;
    assert!(rig.shown().contains("feature-x"), "{}", rig.shown());
    rig.submit("/worktree remove /trees/wt-feature-x").await;
    assert_eq!(
        rig.host.called("worktree:remove:"),
        vec!["worktree:remove:/trees/wt-feature-x".to_string()]
    );
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn fullscreen_toggles_on_persists_and_escape_returns_to_inline() {
    let mut rig = Rig::new();
    rig.submit("/tui fullscreen").await;
    assert_eq!(rig.surface.modal(), Some(ModalKind::Fullscreen));
    rig.key(KeyCode::Esc).await;
    assert_eq!(rig.surface.modal(), None);
    assert_eq!(
        rig.host.called("set:"),
        ["set:fullscreen=on", "set:fullscreen=off"]
    );
    assert!(!rig.host.tui_settings().fullscreen);
}

#[tokio::test]
async fn the_config_screen_changes_and_persists_the_theme_and_stays_open() {
    let mut rig = Rig::new();
    let screen = crate::tui_projects::build_config(&rig.session.proj.settings);
    let row = screen
        .actions
        .iter()
        .position(|action| {
            matches!(action, crate::tui_projects::PickAction::SetConfig(key, _) if key == "theme")
        })
        .expect("a theme row");
    rig.session.proj.picker = Some(screen);
    rig.session.proj.picker.as_mut().unwrap().picker.select(row);

    rig.key(KeyCode::Enter).await;
    assert_eq!(rig.host.called("set:"), ["set:theme=dark"]);
    assert_eq!(rig.session.proj.settings.theme, "dark");
    let open = rig
        .session
        .proj
        .picker
        .as_ref()
        .expect("settings stay open");
    assert!(
        open.picker
            .items()
            .iter()
            .any(|item| item.name == "theme: dark"),
        "the screen shows the new value"
    );
}

#[tokio::test]
async fn the_sidebar_chord_opens_the_project_sidebar_and_escape_closes_it() {
    let mut rig = Rig::new();
    rig.ctrl('b').await;
    assert!(rig
        .session
        .proj
        .picker
        .as_ref()
        .is_some_and(|picker| { picker.kind == crate::tui_projects::PickKind::Sidebar }));
    rig.key(KeyCode::Esc).await;
    assert!(rig.session.proj.picker.is_none());
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn a_keymap_override_rebinds_the_sidebar_and_frees_the_default_chord() {
    let mut rig = Rig::new();
    rig.session
        .proj
        .settings
        .keymap
        .insert("sidebar".into(), "f3".into());
    rig.ctrl('b').await;
    assert!(rig.session.proj.picker.is_none());
    rig.key(KeyCode::F(3)).await;
    assert!(rig.session.proj.picker.is_some());
}

#[tokio::test]
async fn session_menu_actions_target_the_selected_past_chat() {
    let mut rig = Rig::new();
    let summary = |id: &str| SessionSummary {
        id: SessionId(id.into()),
        name: id.into(),
    };
    rig.session = SessionState::new("current");
    rig.host.0.lock().unwrap().session = Some("current".into());

    // Open the picker on the past chat and its action menu, then move down `row` rows.
    async fn open_menu(rig: &mut Rig, row: usize) {
        rig.surface.enter_modal(ModalKind::SessionPicker);
        rig.nav.open_sessions();
        rig.nav.drain_intents();
        rig.key(KeyCode::Down).await;
        assert_eq!(
            rig.nav.selected_session().map(|s| s.id.0.as_str()),
            Some("past")
        );
        rig.key(KeyCode::Char('m')).await;
        assert!(rig.session.session_action_picker.is_some());
        for _ in 0..row {
            rig.key(KeyCode::Down).await;
        }
        rig.key(KeyCode::Enter).await;
    }
    let sessions = vec![summary("current"), summary("past")];
    rig.nav
        .set_sessions(sessions.clone(), Some(summary("current")));

    open_menu(&mut rig, 0).await;
    rig.submit("Renamed past chat").await;
    assert_eq!(
        rig.host.called("session:rename:"),
        ["session:rename:past:Renamed past chat"]
    );

    rig.nav
        .set_sessions(sessions.clone(), Some(summary("current")));
    open_menu(&mut rig, 4).await;
    assert!(
        rig.host.called("session:delete:").is_empty(),
        "delete asks first"
    );
    rig.key(KeyCode::Enter).await;
    let deletes = rig.host.called("session:delete:");
    assert_eq!(deletes.len(), 1, "{:?}", rig.host.calls());
    assert!(
        deletes[0].starts_with("session:delete:past:"),
        "{deletes:?}"
    );
}

#[tokio::test]
async fn a_session_search_finds_and_switches_to_a_prior_chat() {
    let mut rig = Rig::new();
    let summary = |id: &str, name: &str| SessionSummary {
        id: SessionId(id.into()),
        name: name.into(),
    };
    rig.session = SessionState::new("current");
    rig.host.0.lock().unwrap().session = Some("current".into());
    rig.nav.set_sessions(
        vec![
            summary("current", "new chat"),
            summary("prior", "unique searchable session"),
        ],
        Some(summary("current", "new chat")),
    );
    rig.surface.enter_modal(ModalKind::SessionPicker);
    rig.nav.open_sessions();
    rig.nav.drain_intents();

    rig.key(KeyCode::Char('/')).await;
    for ch in "unique searchable".chars() {
        rig.key(KeyCode::Char(ch)).await;
    }
    rig.key(KeyCode::Enter).await;
    rig.key(KeyCode::Enter).await;
    assert_eq!(rig.host.called("switch:"), ["switch:prior"]);
    assert!(
        rig.shown().contains("Switched to session"),
        "{}",
        rig.shown()
    );
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn the_diff_viewer_searches_the_workspace_diff_without_asking_the_model() {
    let mut rig = Rig::new();
    rig.submit("/diff").await;
    let diff = inspection_screen(&mut rig.session);
    for needle in [
        "Workspace diff",
        "inspection baseline",
        "inspection changed",
        "/ search",
    ] {
        assert!(diff.contains(needle), "missing {needle:?}:\n{diff}");
    }

    rig.key(KeyCode::Char('/')).await;
    for ch in "inspection changed".chars() {
        rig.key(KeyCode::Char(ch)).await;
    }
    rig.key(KeyCode::Enter).await;
    let searched = inspection_screen(&mut rig.session);
    assert!(searched.contains("/inspection changed"), "{searched}");
    assert!(searched.contains("1/1 matches"), "{searched}");

    rig.key(KeyCode::Esc).await;
    assert!(rig.session.inspection.is_none());
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn the_hooks_and_logs_commands_show_runtime_data_without_a_turn() {
    let mut rig = Rig::new();
    rig.submit("/hooks").await;
    assert!(rig.shown().contains("configured"), "{}", rig.shown());

    rig.submit("/logs").await;
    let logs = inspection_screen(&mut rig.session);
    assert!(logs.contains("Session event trace"), "{logs}");
    assert!(logs.contains("usageUpdated"), "{logs}");
    rig.key(KeyCode::Esc).await;
    assert!(rig.session.inspection.is_none());
    assert!(rig.host.called("turn:").is_empty());
}

#[tokio::test]
async fn the_footer_names_a_cost_only_once_the_turn_is_priced() {
    let mut rig = Rig::new();
    rig.session.proj.settings.statusline = vec!["model".into(), "cost".into()];
    let unpriced = footer_right(&rig.host, &rig.session);
    assert!(!unpriced.contains('$'), "{unpriced}");
    rig.session.cost_usd = Some(0.5);
    let priced = footer_right(&rig.host, &rig.session);
    assert!(priced.contains("$0.5000"), "{priced}");
}

#[tokio::test]
async fn the_copy_picker_lists_code_blocks_and_writes_the_chosen_one_to_a_file() {
    let markdown = "Before\n\n```journeyfixture\nfn first() {}\n```\n\n```text\nsecond block\n```";
    assert_eq!(
        Transcript::code_blocks_of(markdown)[1].1,
        "second block\n",
        "a numbered choice copies exactly that block"
    );
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    rig.host.0.lock().unwrap().directory = Some(dir.path().to_string_lossy().into_owned());
    rig.transcript.push(Message::assistant(markdown));
    rig.chord(KeyCode::Up, KeyModifiers::CONTROL).await;
    assert_eq!(rig.session.selected_copy_message, Some(0));
    rig.key(KeyCode::Char('b')).await;
    assert!(rig.session.copy_picker.is_some(), "{}", rig.shown());
    rig.key(KeyCode::Char('w')).await;
    rig.key(KeyCode::Char('1')).await;

    let shown = rig.shown().replace('\n', "");
    let written = std::fs::read_to_string(dir.path().join("code-block-1.journeyfixture"));
    assert_eq!(written.unwrap(), "fn first() {}\n", "{shown}");
}

#[tokio::test]
async fn ctrl_up_selects_older_answers_for_copying() {
    let mut rig = Rig::new();
    rig.transcript
        .push(Message::assistant("older answer markdown"));
    rig.transcript.push(Message::assistant("newer answer"));
    rig.chord(KeyCode::Up, KeyModifiers::CONTROL).await;
    assert_eq!(rig.session.selected_copy_message, Some(1));
    rig.key(KeyCode::Up).await;
    assert_eq!(rig.session.selected_copy_message, Some(0));
    assert_eq!(
        rig.transcript.assistant_markdown_at(0),
        Some("older answer markdown")
    );
    assert!(
        rig.shown().contains("Assistant message 1 selected"),
        "{}",
        rig.shown()
    );
}

#[test]
fn a_drag_selection_yields_exactly_the_selected_text() {
    let mut session = SessionState::new(LOCAL_SESSION_ID);
    session.selection_lines = vec!["select-this word exactly".into()];
    session.selection_anchor = Some((0, 0));
    session.selection_extent = Some((0, "select-this".len()));
    assert_eq!(selection_text(&session).as_deref(), Some("select-this"));
}
