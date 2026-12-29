use super::*;


/// What every tool returns after doing its thing: where the page is now, and whether it
/// logged anything alarming. Without this the model has to call `browser_read` after
/// every single action just to find out whether it worked.
pub(crate) async fn state_summary(session: &BrowserSession, action: &str) -> String {
    let problems: Vec<_> = session
        .console_lines()
        .await
        .into_iter()
        .filter(|l| l.level == "error" || l.level == "exception")
        .collect();
    // The URL and title come from the page, so they are wrapped as untrusted text (R9); the
    // session id is ours and stays outside the wrapper where the model can read it.
    let mut out = format!(
        "{action}\nsession: {}\n{}",
        session.id,
        wrap_untrusted_web_text(
            "browser_open",
            &format!(
                "url: {}\ntitle: {}",
                session.url().await,
                session.title().await
            )
        )
    );
    if !problems.is_empty() {
        out.push_str(&format!(
            "\nconsole errors: {} (call browser_console to read them)",
            problems.len()
        ));
    }
    out
}

pub struct BrowserOpenTool;

#[async_trait::async_trait]
impl Tool for BrowserOpenTool {
    fn name(&self) -> &str {
        "browser_open"
    }

    fn description(&self) -> &str {
        "Open a real Chrome browser at a URL and return a session id. Use this to look at a running app — including a local dev server (http://localhost:5173) — then drive it with browser_read, browser_act, browser_screenshot, and browser_console. Close it with browser_close when done. To reuse the user's signed-in session, pass `consent` with the id of a consent the user already granted (you cannot grant one); the page then runs on a private copy of their profile, limited to the domains they consented to. Fail: no Chrome or Edge installed, the URL does not load, or the consent is unknown, revoked, expired or does not cover the URL."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": { "type": "string", "description": "URL to open, e.g. http://localhost:5173" },
                "consent": { "type": "string", "description": "Id of a browser consent the user granted. Reuses their signed-in session for the consented domains only." },
                "mode": { "type": "string", "enum": ["import", "attach"], "description": "With `consent`: `import` (default) is headless on a private copy of their sign-ins; `attach` is a visible window on the same private copy. Never the live browser." }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(url) = args["url"].as_str() else {
            return ToolResult::error("Missing required argument: url");
        };
        if ctx.browser_sessions.as_ref().is_some_and(store_paused) {
            return ToolResult::error(
                "browser actions are paused by the operator; resume the workspace or take control to continue",
            );
        }
        if let Some(reason) =
            browser_navigation_reject_reason("open", url, &BrowserNavigationTrustV1::default())
                .await
        {
            return ToolResult::error(reason);
        }
        let Some(store) = ctx.browser_sessions.clone() else {
            return ToolResult::error("Browser sessions are not available in this context.");
        };

        let session = match args["consent"].as_str() {
            None => match BrowserSession::open_owned(url, &ctx.session_id).await {
                Ok(s) => Arc::new(s),
                Err(e) => return ToolResult::error(e),
            },
            Some(consent_id) => {
                let mode = match args["mode"].as_str() {
                    None => crate::browser_consent::ConsentedMode::Import,
                    Some(raw) => match crate::browser_consent::ConsentedMode::parse(raw) {
                        Some(mode) => mode,
                        None => {
                            return ToolResult::error(format!(
                                "Unknown mode '{raw}': use import or attach"
                            ))
                        }
                    },
                };
                let launch = match crate::browser_consent::ConsentStore::product()
                    .and_then(|store| store.launch_for(consent_id, mode))
                {
                    Ok(launch) => launch,
                    Err(e) => return ToolResult::error(e),
                };
                if !launch.receipt.permits_url(url) {
                    return ToolResult::error(format!(
                        "Refusing to open '{url}': it is outside the domains the user consented to."
                    ));
                }
                match BrowserSession::open_consented(
                    url,
                    &ctx.session_id,
                    BrowserNavigationTrustV1::default(),
                    Vec::new(),
                    launch,
                )
                .await
                {
                    Ok(s) => s,
                    Err(e) => return ToolResult::error(e),
                }
            }
        };
        let summary = state_summary(&session, "Opened.").await;
        let mut open = store.lock().await;
        open.insert(session.id.clone(), session.clone());
        // Paused while this one launched: asked under the store's lock, so either the pause
        // found it in the store or it is seen here.
        if store_paused(&store) {
            session.set_operator_paused(true);
        }
        drop(open);
        ToolResult::ok(summary)
    }
}

pub struct BrowserReadTool;

#[async_trait::async_trait]
impl Tool for BrowserReadTool {
    fn name(&self) -> &str {
        "browser_read"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "Read what an open browser session is currently showing: the rendered page text, and every interactive element with the CSS selector needed to act on it. Pass those selectors to browser_act. Fail: unknown session id."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["session"],
            "properties": {
                "session": { "type": "string", "description": "Session id from browser_open" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(id) = args["session"].as_str() else {
            return ToolResult::error("Missing required argument: session");
        };
        let session = match session_of(ctx, id).await {
            Ok(s) => s,
            Err(e) => return e,
        };

        let (text, observation) = match session.read_observation().await {
            Ok(result) => result,
            Err(e) => return ToolResult::error(e),
        };
        let observation_json =
            serde_json::to_string_pretty(&observation).unwrap_or_else(|_| "{}".to_string());

        // Page content is attacker-controlled — the classic prompt-injection vector.
        let body = if crate::tool_options::browser_compact_observations() {
            // The observation already carries `dom_fallback`, so print it once, there.
            format!(
                "url: {}\ntitle: {}\n\n--- text ---\n{text}\n\n--- observation (interactive elements are in `domFallback`) ---\n{observation_json}",
                observation.url,
                observation.title
            )
        } else {
            let elements = serde_json::to_string_pretty(&observation.dom_fallback)
                .unwrap_or_else(|_| "[]".to_string());
            format!(
                "url: {}\ntitle: {}\n\n--- text ---\n{text}\n\n--- interactive elements ---\n{elements}\n\n--- observation ---\n{observation_json}",
                observation.url,
                observation.title
            )
        };
        ToolResult::ok(wrap_untrusted_web_text("browser_read", &body))
    }
}

/// After an action, keep only the added/changed elements when the page changed
/// a little; the full snapshot stays when there is no baseline or the page
/// changed wholesale. Returns a one-line note for the reply (empty if unchanged).
pub(crate) fn shrink_observation_to_diff(observation: &mut BrowserObservationV1) -> String {
    let diff = &observation.diff;
    let changes = diff.added.len() + diff.removed.len() + diff.changed.len();
    let total = observation.dom_fallback.len() + observation.ax_nodes.len();
    let no_baseline = diff.removed.is_empty()
        && diff.changed.is_empty()
        && !diff.added.is_empty()
        && diff.added.len() >= total;
    if no_baseline || changes * 2 > total {
        return String::new();
    }
    let keep: std::collections::HashSet<String> = diff
        .added
        .iter()
        .chain(diff.changed.iter())
        .cloned()
        .collect();
    observation
        .dom_fallback
        .retain(|node| keep.contains(&snapshot_dom_key(&node.frame_id, &node.selector)));
    observation.ax_nodes.clear();
    "page changed a little: showing only added/changed elements (see `diff`); unchanged elements keep their selectors, call browser_read for the full list.\n"
        .to_string()
}

pub struct BrowserActTool;

#[async_trait::async_trait]
impl Tool for BrowserActTool {
    fn name(&self) -> &str {
        "browser_act"
    }

    fn description(&self) -> &str {
        "Act on an open browser session: click, type, press a key, navigate, scroll, wait for an element to appear, choose a dropdown option, hover, or go back/forward/reload. Get selectors from browser_read first. Returns the page state after the action, flagging any console errors it triggered. Fail: unknown session, or no element matches the selector."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["session", "action"],
            "properties": {
                "session": { "type": "string", "description": "Session id from browser_open" },
                "action": {
                    "type": "string",
                    "enum": ["click", "type", "press", "navigate", "scroll", "wait_for", "select", "hover", "upload", "back", "forward", "reload"],
                    "description": "click: click `selector`. type: type `text` into `selector`. press: send `key` to the focused element. navigate: go to `url`. scroll: scroll the page — or `selector` if given — by `dx`/`dy` pixels. wait_for: block until `selector` exists or `timeout_ms` elapses. select: choose `text` (option value or visible label) in the <select> at `selector`. hover: pointer-over `selector`, for menus that only appear on hover. back / forward / reload: history and refresh."
                },
                "ref": { "type": "string", "description": "Same-epoch scoped ref from browser_read. Preferred over selector." },
                "selector": { "type": "string", "description": "Unique CSS selector: click, type, scroll (optional), wait_for, select, hover, upload" },
                "text": { "type": "string", "description": "Text to type (action=type), or the option to choose (action=select)" },
                "key": { "type": "string", "description": "Key name, e.g. Enter or Escape, for action=press" },
                "url": { "type": "string", "description": "URL, for action=navigate" },
                "dx": { "type": "number", "description": "Horizontal scroll in px (default 0)" },
                "dy": { "type": "number", "description": "Vertical scroll in px (default 600, about one screen)" },
                "timeout_ms": { "type": "number", "description": "How long wait_for waits before failing (default 5000)" },
                "path": { "type": "string", "description": "Regular file in the workspace for action=upload: relative to the workspace, or absolute" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(id) = args["session"].as_str() else {
            return ToolResult::error("Missing required argument: session");
        };
        let session = match session_of(ctx, id).await {
            Ok(s) => s,
            Err(e) => return e,
        };

        let action = args["action"].as_str().unwrap_or_default();
        let ticket = session.control.action_ticket();
        let _lane = session.action_lane.lock().await;
        if let Err(error) = session.control.ensure_agent_control(ticket) {
            return ToolResult::error(error);
        }
        let watchdog_notice = match session.control.record_action(action_signature(&args)) {
            Ok(notice) => notice,
            Err(error) => return ToolResult::error(error),
        };
        let type_text = if action == "type" {
            args["text"].as_str().map(str::to_string)
        } else {
            None
        };
        let selector = match args["ref"].as_str() {
            Some(node_ref) => match session.resolve_ref(node_ref) {
                Ok(selector) => Some(selector),
                Err(error) => return ToolResult::error(error),
            },
            None => args["selector"].as_str().map(str::to_string),
        };
        if let Some(selector) = selector.as_deref() {
            if !matches!(action, "scroll" | "wait_for") {
                if let Err(error) = session.unique_selector(selector).await {
                    return ToolResult::error(error);
                }
            }
        }
        let outcome = match action {
            "click" => match selector.as_deref() {
                Some(sel) => session
                    .click(sel)
                    .await
                    .map(|_| format!("Clicked '{sel}'.")),
                None => Err("action=click needs a selector".to_string()),
            },
            "type" => match (selector.as_deref(), type_text.as_deref()) {
                (Some(sel), Some(text)) => session
                    .type_into(sel, text)
                    .await
                    .map(|_| format!("Typed into '{sel}'.")),
                _ => Err("action=type needs a selector and text".to_string()),
            },
            "press" => match args["key"].as_str() {
                Some(key) => session
                    .press(key)
                    .await
                    .map(|_| format!("Pressed '{key}'.")),
                None => Err("action=press needs a key".to_string()),
            },
            "navigate" => match args["url"].as_str() {
                Some(url) => match browser_navigation_reject_reason_with_allowlist(
                    "navigate to",
                    url,
                    &session.navigation_trust(),
                    session.host_allowlisted(url),
                )
                .await
                {
                    Some(reason) => Err(reason),
                    None => session
                        .navigate_locked(url)
                        .await
                        .map(|_| format!("Navigated to '{url}'.")),
                },
                None => Err("action=navigate needs a url".to_string()),
            },
            "scroll" => {
                let dx = args["dx"].as_f64().unwrap_or(0.0);
                // One screen down is the overwhelmingly common intent.
                let dy = args["dy"].as_f64().unwrap_or(600.0);
                let sel = selector.as_deref();
                session.scroll(sel, dx, dy).await.map(|_| match sel {
                    Some(s) => format!("Scrolled '{s}' by ({dx}, {dy})."),
                    None => format!("Scrolled page by ({dx}, {dy})."),
                })
            }
            "wait_for" => match selector.as_deref() {
                Some(sel) => {
                    let timeout = args["timeout_ms"].as_u64().unwrap_or(5_000).min(60_000);
                    session
                        .wait_for(sel, timeout)
                        .await
                        .map(|_| format!("'{sel}' appeared."))
                }
                None => Err("action=wait_for needs a selector".to_string()),
            },
            "select" => match (selector.as_deref(), args["text"].as_str()) {
                (Some(sel), Some(value)) => session
                    .select_option(sel, value)
                    .await
                    .map(|_| format!("Selected '{value}' in '{sel}'.")),
                _ => Err("action=select needs a selector and text".to_string()),
            },
            "hover" => match selector.as_deref() {
                Some(sel) => session
                    .hover(sel)
                    .await
                    .map(|_| format!("Hovered '{sel}'.")),
                None => Err("action=hover needs a selector".to_string()),
            },
            "back" => session
                .navigate_history_locked("back")
                .await
                .map(|_| "Went back.".to_string()),
            "forward" => session
                .navigate_history_locked("forward")
                .await
                .map(|_| "Went forward.".to_string()),
            "reload" => session
                .reload_locked()
                .await
                .map(|_| "Reloaded.".to_string()),
            "upload" => match (selector.as_deref(), args["path"].as_str()) {
                (Some(sel), Some(path)) => session
                    .upload_file(sel, path, ctx)
                    .await
                    .map(|_| format!("Uploaded a workspace file into '{sel}'.")),
                _ => Err("action=upload needs a ref/selector and path".to_string()),
            },
            other => Err(format!(
                "Unknown action '{other}'. Supported: click, type, press, navigate, scroll, \
                 wait_for, select, hover, upload, back, forward, reload."
            )),
        };

        match outcome {
            Ok(done) => {
                // Navigation/history helpers already rotate generation + epoch
                // after CDP settles; DOM actions need rotation here.
                if !matches!(action, "navigate" | "back" | "forward" | "reload") {
                    session.control.invalidate_actions();
                }
                match session.observe_locked().await {
                    Ok(mut observation) => {
                        let note = if crate::tool_options::browser_compact_observations() {
                            shrink_observation_to_diff(&mut observation)
                        } else {
                            String::new()
                        };
                        ToolResult::ok(format!(
                            "{done}\n{note}{}{}",
                            // Compact: an action result rides in every later
                            // request, so whitespace is pure token cost. Page-derived text goes
                            // through the injection scan and the untrusted wrapper like
                            // browser_read does (contract R9).
                            wrap_untrusted_web_text(
                                "browser_act",
                                &serde_json::to_string(&observation).unwrap_or_default()
                            ),
                            watchdog_notice
                                .as_deref()
                                .map(|notice| format!("\nwatchdog: {notice}"))
                                .unwrap_or_default(),
                        ))
                    }
                    Err(error) => ToolResult::error(format!(
                        "action committed but post-action observation failed: {error}"
                    )),
                }
            }
            Err(e) => ToolResult::error(e),
        }
    }
}

pub struct BrowserScreenshotTool;

#[async_trait::async_trait]
impl Tool for BrowserScreenshotTool {
    fn name(&self) -> &str {
        "browser_screenshot"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "Capture what an open browser session looks like right now, as a PNG you can see. Use it to check layout, styling, and visual regressions — things page text cannot tell you. Fail: unknown session id."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["session"],
            "properties": {
                "session": { "type": "string", "description": "Session id from browser_open" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(id) = args["session"].as_str() else {
            return ToolResult::error("Missing required argument: session");
        };
        let session = match session_of(ctx, id).await {
            Ok(s) => s,
            Err(e) => return e,
        };
        let bytes = match session.screenshot().await {
            Ok(b) => b,
            Err(e) => return ToolResult::error(e),
        };

        // `[image-block]` is the marker the Tauri transcript renders inline — the same
        // contract `view_image` uses. Without it this is just a base64 blob.
        let encoded = rightkit_crypto::base64_encode(&bytes);
        let data_url = format!("data:image/png;base64,{encoded}");
        ToolResult::ok(format!(
            "[image-block]\npath: {} ({})\nsize: {} bytes\nmime: image/png\ndata_url: {data_url}",
            session.url().await,
            session.id,
            bytes.len(),
        ))
        .with_image(data_url)
    }
}

pub struct BrowserConsoleTool;

#[async_trait::async_trait]
impl Tool for BrowserConsoleTool {
    fn name(&self) -> &str {
        "browser_console"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "Read everything an open browser session has logged since it opened — console output and uncaught exceptions. This is where a broken frontend actually tells you what is wrong. Fail: unknown session id."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["session"],
            "properties": {
                "session": { "type": "string", "description": "Session id from browser_open" },
                "errors_only": { "type": "boolean", "description": "Return only errors and exceptions (default: false)" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(id) = args["session"].as_str() else {
            return ToolResult::error("Missing required argument: session");
        };
        let session = match session_of(ctx, id).await {
            Ok(s) => s,
            Err(e) => return e,
        };

        let errors_only = args["errors_only"].as_bool().unwrap_or(false);
        let lines: Vec<_> = session
            .console_lines()
            .await
            .into_iter()
            .filter(|l| !errors_only || l.level == "error" || l.level == "exception")
            .collect();

        if lines.is_empty() {
            return ToolResult::ok(if errors_only {
                "No console errors or exceptions."
            } else {
                "The page has logged nothing."
            });
        }

        // The page wrote these, so they are untrusted like any other page content.
        let body = lines
            .iter()
            .map(|l| format!("[{}] {}", l.level, l.text))
            .collect::<Vec<_>>()
            .join("\n");
        let body = crate::output_compaction::mask_secrets(&body);
        ToolResult::ok(wrap_untrusted_web_text("browser_console", &body))
    }
}

pub struct BrowserCloseTool;

#[async_trait::async_trait]
impl Tool for BrowserCloseTool {
    fn name(&self) -> &str {
        "browser_close"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "Close a browser session and shut down its Chrome process. Call this when done — an open session holds a real browser."
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::Browser)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["session"],
            "properties": {
                "session": { "type": "string", "description": "Session id from browser_open" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if let Some(denied) = gate(ctx).await {
            return denied;
        }
        let Some(id) = args["session"].as_str() else {
            return ToolResult::error("Missing required argument: session");
        };
        let Some(store) = ctx.browser_sessions.clone() else {
            return ToolResult::error("Browser sessions are not available in this context.");
        };
        let removed = store
            .lock()
            .await
            .remove(id)
            .and_then(|session| session.downcast::<BrowserSession>().ok());
        match removed {
            Some(session) => {
                session.shutdown().await;
                ToolResult::ok(format!("Closed browser session '{id}'."))
            }
            None => ToolResult::error(format!("No open browser session '{id}'.")),
        }
    }
}
