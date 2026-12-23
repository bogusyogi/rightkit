use super::*;
use rightkit_agent_orchestration::coding::supervision::{
    exit_worktree, unsaved_work, GitOutput, GitWorktreeExecutor, WorktreeExit,
};

include!("api_state_types.rs");
include!("api_state_subagents.rs");
include!("api_state_impl_01.rs");
include!("api_state_impl_02.rs");
include!("api_state_impl_03.rs");
include!("api_state_impl_04.rs");
include!("api_state_impl_05.rs");

#[cfg(test)]
mod route_match_tests {
    use super::*;

    #[test]
    fn a_route_matched_by_model_keeps_its_configured_id() {
        let mut config = rightkit_agent_config::HostConfig::default();
        config.provider_routes.insert(
            "anthropic".to_string(),
            rightkit_agent_config::ProviderRouteConfig {
                model: "claude-haiku-5-5".to_string(),
                ..Default::default()
            },
        );
        let (id, _) = matched_provider_route(&config, "claude-haiku-5-5", "Claude-Haiku-5-5")
            .expect("matched by model");
        assert_eq!(id, "anthropic");
        assert!(matched_provider_route(&config, "openai", "gpt-x").is_none());
    }
}

/// The three ways an `ask_user` question of the daemon ends.
#[cfg(test)]
mod question_end_tests {
    use super::*;
    use rightkit_agent_coding_tools::UserQuestioner;
    use rightkit_agent_engine_core::conduit::ConduitReceive;

    type Pending = Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<serde_json::Value>>>>;

    fn questioner() -> (DaemonQuestioner, Pending) {
        let store = Pending::default();
        let questioner = DaemonQuestioner {
            session_id: "question-end".into(),
            conduit: Arc::new(Conduit::new(16)),
            store: store.clone(),
            sandbox_grant_prompts: Arc::default(),
        };
        (questioner, store)
    }

    fn one_question() -> serde_json::Value {
        serde_json::json!([{
            "question": "Which database?",
            "header": "Database",
            "options": [{ "label": "Postgres" }, { "label": "SQLite" }]
        }])
    }

    #[tokio::test]
    async fn an_answer_ends_the_question_and_is_announced() {
        let (questioner, store) = questioner();
        let mut events = questioner.conduit.subscribe();
        let asked = tokio::spawn(questioner.ask(one_question()));

        let ConduitReceive::Event(ProtocolEvent::UserQuestionAsked { question_id, .. }) =
            events.recv().await
        else {
            panic!("the question is published first");
        };
        let answer = serde_json::json!({ "0": "SQLite" });
        lock_recover(&store, "test.questions")
            .remove(&question_id)
            .expect("an open question can be answered")
            .send(answer.clone())
            .unwrap();

        assert_eq!(asked.await.unwrap(), Ok(answer));
        let ConduitReceive::Event(ProtocolEvent::UserQuestionAnswered {
            question_id: answered,
            ..
        }) = events.recv().await
        else {
            panic!("the answer is published");
        };
        assert_eq!(answered, question_id);
    }

    /// Cancelling a turn and closing a session both drop the open questions.
    #[tokio::test]
    async fn a_dropped_question_ends_as_cancelled() {
        let (questioner, store) = questioner();
        let mut events = questioner.conduit.subscribe();
        let asked = tokio::spawn(questioner.ask(one_question()));
        assert!(matches!(
            events.recv().await,
            ConduitReceive::Event(ProtocolEvent::UserQuestionAsked { .. })
        ));

        lock_recover(&store, "test.questions").clear();

        assert_eq!(
            asked.await.unwrap(),
            Err("question was cancelled".to_string())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_question_ends_after_thirty_minutes_and_is_no_longer_open() {
        let (questioner, store) = questioner();
        let started = tokio::time::Instant::now();

        let ended = questioner.ask(one_question()).await;

        assert_eq!(
            ended,
            Err("question timed out awaiting operator response".to_string())
        );
        assert_eq!(started.elapsed().as_secs() / 60, 30);
        assert!(lock_recover(&store, "test.questions").is_empty());
    }
}
