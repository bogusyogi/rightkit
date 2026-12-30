use super::*;

/// Open the route picker a command surface requested, sourcing rows from
/// the host's real catalog and committed route — never a donor registry.
/// Async because `model_catalog` resolves live broker status; it is awaited
/// at the drive loop's picker-request drain points.
pub(super) async fn open_route_picker(
    host: &impl TurnHost,
    session: &mut SessionState,
    transcript: &mut Transcript,
    request: PickerRequest,
    requester: &FrameRequester,
) {
    const MODEL_PICKER_VIEW_ID: u32 = 1;
    const PROVIDERS_PICKER_VIEW_ID: u32 = 3;
    match request {
        PickerRequest::Model => {
            // Provider-first: level 1 lists only configured providers —
            // offering a provider the route authority cannot serve would
            // dead-end one step later.
            let providers: Vec<rightkit_terminal_ui::nav::ProviderChoice> = host
                .provider_catalog()
                .await
                .into_iter()
                .filter(|provider| provider.offered_in_model_picker())
                .collect();
            if providers.is_empty() {
                // A host without provider groups keeps the flat picker —
                // the model-first list is the same catalog, ungrouped.
                let catalog = host.model_catalog().await;
                if catalog.is_empty() {
                    session.notice(
                        transcript,
                        "No model catalog is available from this host; nothing to pick.",
                    );
                    return;
                }
                session.model_picker = Some(ModelPicker::new(MODEL_PICKER_VIEW_ID, catalog));
                return;
            }
            session.model_picker =
                Some(ModelPicker::provider_first(MODEL_PICKER_VIEW_ID, providers));
        }
        PickerRequest::Effort => {
            let catalog = host.model_catalog().await;
            let committed = host.committed_route();
            let efforts = committed
                .model
                .as_ref()
                .and_then(|m| catalog.iter().find(|c| &c.id == m))
                .map(|m| m.efforts.clone())
                .unwrap_or_default();
            if efforts.is_empty() {
                session.notice(
                    transcript,
                    "No effort options are available for the committed model.",
                );
                return;
            }
            let label = committed
                .model
                .unwrap_or_else(|| "current model".to_string());
            session.model_picker = Some(ModelPicker::effort_only(
                MODEL_PICKER_VIEW_ID,
                &label,
                efforts,
            ));
        }
        PickerRequest::Providers => {
            // `/providers` lists every known provider (configured or not)
            // with its full model list — visibility management happens
            // against the same provider-grouped catalog `/model` consumes.
            // The screen is the fixed provider list; custom configured
            // routes belong to `/model` only (no key/sign-in actions).
            let providers: Vec<_> = host
                .provider_catalog()
                .await
                .into_iter()
                .filter(|provider| {
                    crate::main_runtime::provider_setup::screen_provider(&provider.id).is_some()
                })
                .collect();
            if providers.is_empty() {
                session.notice(
                    transcript,
                    "No provider catalog is available from this host.",
                );
                return;
            }
            session.providers_picker = Some(rightkit_terminal_ui::nav::ProvidersPicker::new(
                PROVIDERS_PICKER_VIEW_ID,
                providers,
            ));
        }
        PickerRequest::Sessions
        | PickerRequest::Agents
        | PickerRequest::ResumeSession(_)
        | PickerRequest::FolderGone { .. }
        | PickerRequest::Home
        | PickerRequest::Config
        | PickerRequest::FirstRun => {}
        PickerRequest::Repository => {
            let choices = host.repository_catalog();
            if choices.is_empty() {
                session.notice(transcript, "No enrolled repositories available. Use /repo <path> to select an existing scope.");
                return;
            }
            let items = choices
                .iter()
                .map(|(root, label)| {
                    rightkit_terminal_ui::nav::SelectionItem::new(label.clone())
                        .description(root.clone())
                        .search_value(root.clone())
                })
                .collect();
            session.repository_choices = choices.into_iter().map(|(root, _)| root).collect();
            session.repository_picker = Some(rightkit_terminal_ui::nav::ListPicker::new(
                rightkit_terminal_ui::nav::PickerParams::picker(2, "Select repository", items),
            ));
        }
    }
    requester.schedule_immediate();
}

/// Switch the view and host to another root session and replay its durable
/// history into the (cleared) transcript. Shared by the session picker and
/// `/resume`.
pub(super) async fn switch_to_session(
    host: &impl TurnHost,
    id: SessionId,
    view: TuiView<'_>,
    surface: &mut Surface,
    turn_in_flight: bool,
) {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        viewed_agent,
        paging,
    } = view;
    surface.leave_modal();
    if id.0 == LOCAL_SESSION_ID || host.current_session().as_deref() == Some(id.0.as_str()) {
        session.notice(
            transcript,
            "Already on this session. Your next turn continues this conversation.",
        );
    } else {
        // P1-5: switching to another root session is a detach, never
        // a cancel (invariant AK); the daemon-backed host re-points
        // its active session and leaves the old tree running. The
        // local transcript view is cleared so the old tree's
        // messages never linger under the new session's breadcrumb.
        match host.switch_session(&id).await {
            Ok(()) => {
                // S:I7 — a sideways session switch is a view
                // switch too: stash the draft under the session
                // being left, restore the one filed under the new
                // session (the old tree keeps running).
                let from = view_key(session, viewed_agent.as_ref());
                transcript.clear();
                // Rebinds the approval overlay to the new
                // session so the old session's pending ids can
                // never be answered from this view.
                session.reset_view(&id.0);
                // P1-5: the session switch resets both the view
                // and any live-transcript cursor for the tree we
                // left; a later Descend re-seeds a fresh one.
                *viewed_agent = None;
                // P2-5: the durable ledger this view pages from
                // is now the new session's, not the old one's.
                // Rebind here — inside the accepted-switch arm,
                // before this handler returns to the select loop —
                // so no later maintenance tick can fetch the new
                // session's first page with the old session's
                // cursor or skip paging under a stale exhaustion
                // flag.
                paging.rebind_session();
                if let Some((oldest, exhausted)) = host.take_resume_floor() {
                    paging.cursor = Some(oldest);
                    paging.exhausted = exhausted;
                }
                session.active_session = id.0.clone();
                let _ = host.goal_op("get", None).await;
                let to = view_key(session, viewed_agent.as_ref());
                switch_view(composer, &from, &to);
                // S:I6 — the new session's own attribution is
                // recorded as a route decision on the next sync.
                host.refresh_nav(nav, turn_in_flight).await;
                session.notice(
                    transcript,
                    format!(
                        "Switched to session {id}. Your next turn continues this conversation."
                    ),
                );
            }
            Err(reason) => {
                session.notice(transcript, reason);
            }
        }
    }
}
