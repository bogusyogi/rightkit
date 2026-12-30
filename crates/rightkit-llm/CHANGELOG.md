# Changelog

## 0.9.4

- More rows in `assets/model-profiles.json`.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.9.3

- Split into `rightkit-agent-llm-providers` and `rightkit-agent-llm-router`; public paths and feature names are unchanged.
- `registry_meta::from_route_and_capability` takes the fields it cannot read from the route or capability as `RegistryMetaFacts`.
- `ProviderError::IncompleteOutput` boxes `partial_reasoning`, `partial_tool_calls` and `continuation_error`, to keep the error under 128 bytes.

## 0.9.2

- Fixed: `CacheBreakpointPlanner::plan_for` now preserves valid existing anchors and fills remaining slots up to `cap` from unselected eligible blocks, so sessions that start with short blocks or a partly full plan still acquire cache breakpoints as eligible blocks grow or are appended.

## 0.9.1 (unpublished)

- **Breaking:** `BrokerRecord` has a new optional field `store_unreadable`, set when the credential store could not be read; `configured` is unchanged. `TransformTarget` has a new private field: build it with `TransformTarget::new`.
- Fixed: reasoning from the same model served by another provider is dropped from the request, not kept. Not compiled.
- Fixed: a failed credential command or a missing resolver no longer marks a signed-out subscription as expired; a working sign-in clears an earlier failure. Not compiled.
- Fixed: `replace_secure_store_key` refuses a provider with no secure store key, instead of saving a key nothing reads. Not compiled.
- Fixed: a key whose write cannot be read back is undone, and the error says whether the previous key is still in place. Not compiled.
- Fixed: GitHub requests percent-encode owner, repo, path and ref; base64 content with a character outside the standard alphabet is an error. Not compiled.
- Fixed: a dotenv value wrapped in quotes is saved so it reads back unchanged. Not compiled.
- Fixed: a route's routing order is stable for equal priorities, and a refusal reason redacts the token after `Bearer`. Not compiled.
- Fixed: a reasoning-block file no longer grows on each re-remembered key. Not compiled.
- Fixed: the replay recorder keeps usage counts (`max_tokens` and similar), refuses scenario names that leave the corpus directory, and redacts credential keys in recorded error bodies; a fixture that fails to load is no longer overwritten. Not compiled.
- Fixed: an `http://[::1]` base URL reaches the egress guard instead of the https refusal. Not compiled.
- Security (not compiled): a plugin endpoint must use https unless it is on this computer, and more spellings of a secret header are refused.
- The seven provider declaration types come from `rightkit-agent-config` 0.2.1 (same paths). Not compiled.
- **Breaking:** ProviderHostOptions::ALL no longer turns on forward_malformed_tool_calls or surface_cut_tool_calls; set them explicitly. Not compiled.
- list_status reports a configured command credential source without running the command, and no longer fails when no command resolver is wired. Not compiled.
- An error body of exactly 64 KiB is no longer shown as truncated. Not compiled.
- The Command Code sign-in asks for its first answer, which can be an API key, through a secret prompt. Not compiled.

## 0.9.0
- Fixed: a chat-completions reply that the provider ended with an error (an `error` object or `finish_reason: "error"`) was accepted as a finished answer. It is now an error; streamed text stays with the caller, and an unstreamed reply returns it in `IncompleteOutput`. Not compiled.
- Fixed: with a thinking-block binding set, the Anthropic client removed the thinking of the same model's earlier replies from every request, because it compared the reply's host with the word "anthropic". It now compares hosts, so only another model's or another host's thinking is removed. New `history_transform::origin_provider`. Not compiled.
- Additive, moved from a host, not compiled: `agent_providers::configured_context_window`, a resolver for `set_context_window_resolver` that reads the `rightkit-agent-config` files. (bogusyogi/coderight#567)
- **Security:** every agent provider request (chat completions, Codex Responses, Anthropic Messages) is masked for secrets where its body is made final, so a caller with its own client or messages cannot send a key. New `agent_providers::secret_mask::mask_request_secrets`. Text a session already masked, signed thinking blocks, inline images and tool definitions are sent unchanged. Not compiled.
- `OpenAiCompatClient::complete_with_tools_metadata` (and the calls built on it) fails with `ProviderError::Sse` on a stream chunk it cannot read, as the streaming call does; it used to skip the chunk and return the turn with that output missing. The only payloads either call skips are `[DONE]` and an empty `data:` line (the streaming call used to fail on the empty line). A failure the provider reports inside the stream as an object with a top-level `error` (OpenRouter, Ollama) now fails the turn in both calls, as above; it used to be read as an empty chunk and dropped. Not compiled.
- **Breaking:** `agent_providers::replay`: the ten files in `fixtures/replay-corpus` say what they are, hand-written scripts, and have no age. Gone: `check_freshness`, `freshness_warning`, `CORPUS_MAX_AGE_DAYS`, `CORPUS_MAX_AGE_SECS`, `CorpusError::Stale` and `CorpusError::UnparseableTimestamp`; `CorpusHeader::recorded_at` is an `Option` that only the recorder sets. The loaders refused the scripts from 8 November on and fell back to the same text in code.
- #2309: added `model_profile` (bundled, sourced model profiles and `resolve`, which layers safe defaults, family, profile, measured and explicit values under provider and app limits). Additive. Not compiled.

- #1128: the ChatGPT sign-in builds its pasted-code and callback exchange with `rightkit-oauth` (`authorization_request_for`, `exchange_form`), still sent through the host's `FormPoster`; its own request body and token parser are removed. Needs the `rightkit-oauth` release that adds `exchange_form`. Not compiled.
- **Breaking:** `ProviderHostOptions` gains `forward_malformed_tool_calls` (exhaustive struct literals must add it): a finished streamed reply delivers a call with bad JSON arguments instead of failing (bogusyogi/coderight#756).
- `ProviderHostOptions::surface_cut_tool_calls` (new field, off by default): an Anthropic stream delivers each closed tool block at once, so a cut stream names the calls it carried (bogusyogi/coderight#556).
- With `truncated_tool_call_recovery`, a Codex Responses reply cut inside a call's arguments drops that call and ends with the limit reason instead of failing (bogusyogi/coderight#548).
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Tests: this crate's own test programs never reach the OS keychain, as `keychain_disabled` always said (#2740).

## 0.8.0

- **Breaking:** `codex_originator()` returns `Option<&str>`, and the `pi` fallback is gone. Without `set_codex_originator` or `with_originator`, ChatGPT sign-in refuses (`login` and `to_auth` return an OAuth error naming the fix), and chatgpt.com requests carry no `originator`. No host is sent under another product's name. Hosts that already set their own label (CodeRight: `coderight`) are unaffected. A blank `with_originator` is not a name. Tests: the refusal, the host's own label on the credential, and no borrowed header without a setter.

## 0.7.4

- A native Anthropic stream that sent its `stop_reason` and then ended without `message_stop` now fails with its own message, `stream ended before completion: stop_reason without message_stop` (the constant `STOP_REASON_WITHOUT_MESSAGE_STOP`), apart from a stream cut before its `stop_reason` (still `stream ended before completion`). The model had finished, so a caller that retries cut streams can leave this one alone. The outcome is unchanged: the turn still fails rather than complete as a partial success.
- The streaming chat-completions path reports a bare `[DONE]` with no content as `stream ended before completion: bare [DONE] with no content`, as the completed path already did, apart from a stream cut before its finish reason.

## 0.7.3

- Prompt-cache options (CCH-2, partly written behind options that are off by default, #2025): `with_split_lifetimes`, `with_prompt_cache_retention`, `prompt_cache_retention_for_route`. Additive.
- Released because `main` carried these changes unpublished under the 0.7.2 version number, and `rightkit-agent-server` 0.3.4 uses them: its package verify against crates.io failed (qualify run 48271050836).

## 0.7.2

- Added the `provider-image` feature (off by default; optional dependency `image` 0.25 with PNG and JPEG only) and `provider_image::scale_image_to_max_edge(bytes, mime, width, height, max_edge)`, re-exported at the crate root: scales a PNG or JPEG whose longest edge is over `max_edge` to fit it and re-encodes it in the same format, or returns `None` (no scaling needed, another format, or undecodable). Taken from CodeRight's file reader, with the limit passed in, so CodeRight no longer depends on `image` itself (bogusyogi/coderight#567, #566). `lib.rs` now names the `image` module as `crate::image` where it re-exports `Frame` and `ImageSource`, so the optional `image` crate is never ambiguous with it. Additive: a build without the feature is unchanged. Not compiled or run in this pass.

## 0.7.1

- Add opt-in thinking-block binding (beta `thinking-binding-controls-2026-08-01`, drop only foreign-model thinking, 400 matcher, `input_transformations` logger) and a host-set Codex originator header.
- Add `subscription_auth::has_subscription_leg(provider)`, so a caller can tell whether a provider has a subscription leg without opening the keychain store or a lock directory.
- Added the `llamacpp` preset (RK-11): the llama.cpp `llama-server` on `http://127.0.0.1:8080/v1`, OpenAI chat protocol, no credential, as `ollama` and `lmstudio` are. Additive: `PRESETS` gains one row and no existing id or URL changes. A local model is run by the server, never by this crate; `base_url` overrides the port. Not compiled or run against a live server in this pass.

## 0.7.0 (2026-11-16)

Breaking for hosts that relied on the implied OS keyring: the features `agent_providers` and `agent_router` no longer enable `agent_providers-os-keyring` / `agent_router-os-keyring`. A host that wants the OS credential store (desktop) names `agent_providers-os-keyring` (and `agent_router-os-keyring` for the router) itself; a host without one (iOS) can use the providers and router with no OS credential store. Without the keyring feature, subscription sign-in reports that the provider has no subscription login, token plans fall back to the API-key route and host credential probes report no credential store, as before for builds without it. `RIGHTKIT_OAUTH_CALLBACK_HOST`, `RIGHTKIT_CONTEXT_INSPECTION_PATH`, `RIGHTKIT_CONTEXT_INSPECTION_KEY` and the replay-record switch now follow `rightkit_agent_config::set_env_prefix` (default names unchanged). Requires `rightkit-agent-config` 0.1.3.

## 0.6.0

CodeRight's `providers` and `router` crates are compared with `agent_providers` and `agent_router` and every difference is taken. Nothing changes for a host that makes no call below: each behaviour sits behind a once-per-process setting whose default is what the crate did before. A scratch program (not committed) linked CodeRight's old crates and this crate with the settings applied and compared 32 271 pure-function lines (1 148 strings through 28 functions, history repair, tool emulation, host credentials, key store) and 533 lines of 73 scripted request, stream and breaker scenarios against a local server (request line, headers and body, events, errors, retry notices, persisted state) byte for byte: no difference. The same corpus with no setting applied gives the output of 0.5.0 (22 046 lines, no difference).

### Host settings (module `agent_providers::host`)

Each setter returns `false` when a value was already installed. Call them once, before the first request or lookup.

- `set_app_label(&str)`: product name in the `User-Agent` (`<label>/0.1`), the OpenRouter `X-Title` and the "this build of ... cannot open it" text. Default `Agent` / `Host`.
- `set_keychain_service(&str)`: OS keychain service of provider keys, API-key account secrets, `<service>.subscription_auth` tokens and the command-code sign-in entry; the GitHub client sends `<service>-providers/0.1`. Default `rightkit-agent`. The pub consts `key_migration::SERVICE`, `client::ACCOUNT_KEY_SERVICE` and `subscription_auth::SUBSCRIPTION_KEYCHAIN_SERVICE` keep their old values; `key_migration::service()`, `client::account_key_service()` and `subscription_auth::subscription_keychain_service()` are the ones in force.
- `set_openrouter_attribution(referer, title)`: the `HTTP-Referer` and `X-Title` headers. Default `https://github.com/adrdsouza/rightkit-agent` and the label.
- `set_context_window_resolver(fn(&str) -> Option<u64>)`: context window of a model with no table row (CodeRight wires its `[model-limits]` configuration); used only with `lenient_model_lookup`.
- `set_host_options(ProviderHostOptions)`: the behaviour rules below. `ProviderHostOptions::DEFAULT` is the old behaviour; `ProviderHostOptions::ALL` is every rule on with CodeRight's connection jitter.
- Environment names this layer reads or protects follow `rightkit_agent_config::set_env_prefix`: `<PREFIX>_DISABLE_OS_KEYCHAIN`, `<PREFIX>_REPLAY_CORPUS_DIR`, `<PREFIX>_DUMP_REQUEST_DIR` (feature `agent_providers-host-env`), route keys `<PREFIX>_<NAME>_API_KEY`, `<PREFIX>_WEB_SEARCH_API_KEY`, the daemon secrets, `<PREFIX>_ACCOUNT_..._API_KEY`, the licence prefixes and the `__<prefix>_token_chunks_v1:` manifest. `host_credentials::web_search_key_name()` and `daemon_secret_names()` return the names in force; the consts keep the `RIGHTKIT_` values. With no prefix set nothing changes.

### `ProviderHostOptions` (all default off)

- `status_retries`: stream establishment re-sends a 429 (not an exhausted quota), 500, 502, 503, 504 or 529 up to three times (1 s, 2 s, 4 s with 10 % jitter, at most 30 s; `Retry-After` for a 429), telling the retry notifier; an Anthropic stream that fails with a transient error event before any content is re-sent (5 s doubling). A re-sent 5xx is reported as `Rejected` to the submission observer.
- `quota_errors`: a 402, or a 400/429 whose body names an exhausted quota, is `ProviderError::QuotaExceeded` on every route and an Anthropic `billing_error` event maps to it; it is not retried and not counted by the circuit breaker. Anthropic stream error events are typed (overloaded, api, rate limit, authentication) when this or `status_retries` is on.
- `extended_overflow_markers`: `transport::is_context_overflow_message` knows 21 more vendor phrasings and ignores throttling bodies; Anthropic `model_context_window_exceeded` becomes a provider error instead of a finished turn.
- `breaker_per_model`: the breaker key is `<base URL>#<model>`.
- `connection_backoff_jitter` (`0.0`): spread of the connection-error backoff; the delay is drawn once and used for both the notice and the sleep.
- `uncapped_stream_lifetime`: no 180 s whole-stream cap on provider streams (the semantic-progress idle limit still applies).
- `idle_timeout_everywhere`: the 120 s idle limit also covers the Codex Responses collector and the Anthropic body collector.
- `large_sse_limit`: Anthropic SSE bodies up to 64 MiB (default 4 MiB, with the matching error text).
- `usage_and_rate_limit_events`: `ProviderStreamEvent::UsageCost` (provider-reported USD) and `ProviderStreamEvent::RateLimit`.
- `partial_tool_argument_events`: `ProviderStreamEvent::ToolArgumentsPartial` previews of a call's top-level string arguments on all three streaming routes.
- `truncated_tool_call_recovery`: a chat call cut by a length finish reason is dropped and reported as incomplete; an Anthropic call that streamed no arguments is sent as `{}`.
- `ordered_codex_tool_calls`: Codex tool calls in arrival order (default: sorted by call id).
- `persist_reasoning` and `replay_codex_reasoning`: signed Anthropic thinking and encrypted Codex reasoning items are kept in `signed-thinking.jsonl` and `codex-reasoning.jsonl` under the state root (owner-only), and Codex items are replayed before their tool calls with the item id dropped. Anthropic thinking replay in memory is unchanged by default.
- `history_repair`: `history_transform::transform_history` runs on chat and Codex requests (foreign reasoning dropped, call ids normalised, unanswered calls closed with an interrupted result, images replaced for a model with `vision = false`) and Anthropic requests normalise call ids; assistant wire messages then carry the internal `origin` marker that the transform removes.
- `anthropic_request_hygiene`: Anthropic requests drop blank text blocks and trailing thinking of an assistant turn, merge top-level `oneOf`/`anyOf`/`allOf` tool schemas into one object schema, keep the first of duplicate tool names, put the rolling breakpoint on the last stable message (not a mid-conversation system reminder) with a second one when the four-marker budget allows, and cap `max_tokens` at the known maximum of Claude 3.x and Opus 4.0/4.1.
- `chat_request_rules`: effort `max` is sent as `xhigh` on chat routes; no reasoning request for a model whose row says `reasoning = 0`.
- `attribution_for_openrouter_only`: the referer and title headers go to `openrouter.ai` hosts only.
- `lenient_model_lookup`: `claude-sonnet-4-5` finds `anthropic/claude-sonnet-4.5`, a bare name finds its one provider-prefixed row, and a model with no row takes the resolver's context window (reserve a tenth) instead of failing.
- `extra_model_rows`: `assets/model-metadata-extra.toml` (Claude fable-5-2, fable-5-1, opus-5-5, sonnet-5-5, haiku-5-5 with long-context tiers) joins the embedded table.
- `host_credential_store`: `client::load_api_key` and the API-key account functions go through `host_credentials` (OS store, or process environment then `<state root>/.env` on a host with none; no environment fallback after a store miss). The first use probes the OS store and removes credential variables from this process's environment.
- `ignore_keychain_disable_env`: `keystore::keychain_disabled()` is always `false`.
- `neutral_capacity_wording`: `model capacity unavailable for route ...` instead of `CRA-10 capacity unavailable ...`.
- `lenient_policy_names` (`agent_router`): `RoutingPolicy::preset_by_name` ignores case and surrounding whitespace.

### Additions without a setting

- New modules: `cache_rules` (prompt-cache semantics per route), `history_transform`, `tool_emulation` (tool calls for a model without them). New builders: `OpenAiCompatClient::with_compat(RouteCompat)` (`CacheKeyMode`, non-null assistant content, tool emulation, no parallel tool calls), `AnthropicCompatClient::with_cache_retention(CacheRetention)`, `with_deferred_tools` (inline tool additions behind `anthropic-beta: inline-tools-2026-09-15`), `with_retry_notifier`. New functions: `client::chat_response_format`, `responses_text_format`, `url_is_openrouter`, `pricing::cache_price_per_1k`, `long_context_tier`, `transport::is_quota_exhausted_body`, `REASONING_ONLY_MESSAGE`, `keystore::keychain_disabled`, `keystore::disable_env_name`, `host_credentials` (`HostCredentials`, `HostKeyStore`, `CredentialStoreState`, `probe_credential_store`, `host`, `initialize`, `store_provider_key`, `remove_provider_key`, `dotenv_name_for_entry`), `CredentialBroker::with_host_credentials`.
- Breaking for dependents: `ProviderError::QuotaExceeded`, `ProviderStreamEvent::{UsageCost, RateLimit, ToolArgumentsPartial}`, `key_migration::KeySource::{Environment, DotEnv}`, `CredentialSourceKind::DotEnvFile` are new variants; `ModelCapability` gains `long_context_threshold_tokens`, `long_prompt_per_m`, `long_completion_per_m`; `ProviderRequestMetadata` gains `response_schema`; `KeyStoreBackend` gains `found_in` (defaults to `KeySource::Keychain`). None of the new variants is produced without the matching setting.

### Behaviour change for every host

- `strip_think_tags` and the replay redaction lower-case with ASCII rules, so an input such as `İ` or the Kelvin sign no longer misaligns byte offsets (it panicked on slicing before). Output for other input is unchanged.
- The circuit breaker admission is a guard: a half-open probe that is dropped without an outcome (cancelled turn, abandoned stream) is released instead of leaving the host refused, and a stream's `Finished` is recorded before it is yielded.
- Pricing rows carry the Anthropic cache read and write multipliers; `estimate_cost` (no cache tokens) is unchanged.

### Not carried

- CodeRight's `#[cfg(test)]` modules (owner rule D7) and its `InMemoryKeyStore` (removed from this crate on purpose in 0.3.4; a test that needs a fake implements `KeyStoreBackend`).
- CodeRight's removal of `AuthMode::TokenPlan`, `token_plan_auth`, `EnvMapAuthContext`, the replay record switch and the callback-host override: kept, as RightKit-only code.

## 0.5.0

- Depends on `rightkit-agent-engine-protocol` 0.4.0 (additive events and fields, see its changelog). Breaking for dependents: the crate exposes protocol types in its public API, so those types are now the 0.4 ones.

## 0.4.0

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.3.6 (unpublished)

- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.3.5

- Publishes the source changes made since 0.3.4 was published under the same version number (src/agent_providers/client/transport.rs, src/agent_providers/http.rs, src/agent_providers/mod.rs, src/agent_providers/subscription_auth/native_oauth.rs, src/agent_providers/subscription_auth/token_store.rs, src/lib.rs).

## 0.3.4 (unpublished)

- `agent_providers::host_credentials`: the credential variable names (providers, GitHub, web search, route `RIGHTKIT_<NAME>_API_KEY`, daemon secrets, licence locators) and `is_credential_env_name`, the R46 rule every child launcher scrubs by. Name checks only; where a key is stored is not part of it.
- Removed (breaking, Adrian, 2026-11-03: "no dummy data, no fucking made up shit. real data."): `agent_providers::keystore::InMemoryKeyStore`, the in-memory key store fake. Nothing in the repository used it; keys live in the OS keychain through `OsKeyStore`.
- Issue #658: `attempt` module. `AnthropicProvider`, `OpenAiCompatProvider` and `ImageGenerationClient` gain `with_attempt_observer`, which reports every physical HTTP attempt as an `AttemptNotice` with a `SubmissionReceipt` (`Submitted`, `Rejected`, `SubmissionUnknown`) and a `retry_notice()` ("retrying in N s (reason)") when another attempt follows. Built on `rightkit-http`'s per-attempt outcome hook.
- Issue #658: `attempt::separate_budget_retry(transport_attempts, status_attempts)`: connection failures and retryable statuses get separate budgets; the connection ladder starts at 5 s and `Retry-After` is honoured.
- Issue #1004: `ImageRequest` gains `quality` and `output_format` (`with_quality`, `with_output_format`), sent only when set. The response cap is configurable with `with_max_response_bytes` (GenRight needs up to 256 MiB). `ImageGenerationClient::probe_key()` checks the credential through `GET {base}/models` without generating. `generate_classified()` returns `ImageFailure` with an `ImageFailureClass` (`Retryable`, `AmbiguousMayBeBilled`, `Billing`, `Auth`, `Other`); `classify_image_error` is public. The field names follow the OpenAI images API, which this crate still marks unverified against CodeRight's client.
- Issue #417 (rightkit-llm part): feature `tokens` adds `tokens::count_o200k(text)`, the o200k_base count through `tiktoken-rs`, with a `TokenError` instead of a guessed count when the encoding fails to load.

## 0.3.3 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.2 (unreleased)

- Features `agent_providers` (provider clients, credential broker, subscription auth, model metadata, replay harness; `-os-keyring`, `-host-env`, `-replay-record`) and `agent_router` (cheap/capable routing policy) moved from CodeRight `coderight-providers` and `coderight-router`.

## 0.3.1 (unpublished staging)

- **Fixed: `LlmError::billing()` reported `Spend::Unknown` for failures that never reached the provider.** A `HttpError::Transport` or `HttpError::Timeout` whose phase is `Phase::Connect` (name lookup, TCP connect, TLS handshake) and a `HttpError::InvalidRequest` are now `Spend::NotSpent`, as the method's own documentation says ("`NotSpent` when nothing was sent"). Headers, body and redirect phases stay `Unknown`. Reported by HeardRight (its provider ladder had to override this in `l3_cleanup/transport.rs`).

## 0.3.0 (2026-10-17)

- **Breaking:** public route-health registry retains at most 256 routes & 32 KiB of route-name bytes. Outcome records & state reads refresh LRU order; new routes evict oldest observations. Evicted routes read as `Healthy` until reporting again; oversized names are ignored. `snapshot` lists currently retained routes. Owned `RouteHealth` state & independent `FailoverChain` breakers are unchanged.

- Request-level response schema (Orthic-Labs/rightkit#584): `SchemaConstraint`, `ChatRequest::with_response_schema`, `ChatRequest::check_schema`, `ChatResponse::schema_output`. OpenAI-compatible routes send `response_format` (`json_schema`); Anthropic sends a synthetic forced tool. Combining a schema with `tools` or `force_tool` is `LlmError::InvalidRequest`.
- Public circuit breaker (Orthic-Labs/rightkit#659): module `breaker` (`CircuitBreaker`, `BreakerConfig`, `Phase`, `Outcome`).
- Public route health (Orthic-Labs/rightkit#660): module `health` (`RouteHealth`, `HealthPolicy`, `HealthState`, process registry `record_success`, `record_failure`, `state`, `snapshot`).
- Tool-call chunk reassembly (Orthic-Labs/rightkit#664): module `reassembler` (`ToolCallChunkReassembler`, `ReassembledToolCall`, `ReassembleError`).
- Image generation client and image-route catalogue (Orthic-Labs/rightkit#663): module `generation`. The images request and response field names are unverified against this repository.
- **Breaking:** `FailoverEvent` gains `breaker_skipped`. Routes skipped because their breaker is cooling now emit an event with `breaker_skipped: true`.

## 0.3.0

- Tool executor (Orthic-Labs/rightkit#297). New module `tools`: `ToolRegistry` (tool spec plus a `ToolHandler`, closures work), `ToolGate` (`AllowAll`, `AllowTools`, closures; no default gate, so allowing everything is explicit), `ToolBudget` (model rounds 8, tool calls 32, 64 KiB per result, 512 KiB total, optional token and wall-clock bounds) and `ToolExecutor`. `ToolExecutor::run(&provider, request)` loops model call, tool calls, one user message of `ToolResult` blocks in call order, next model call, until the model answers without a tool or a bound stops it (`StopCause`: `Completed`, `RoundLimit`, `CallLimit`, `ResultBytesLimit`, `TokenLimit`, `Deadline`, `Cancelled`; `Failed` only on error). Every call gets a result: a denied, unknown, failed, panicking or skipped call is an `is_error` result with the reason, and each is recorded in `ToolCallRecord` (`ToolOutcome`). `ToolExecutor::execute_round` runs one response's calls for hosts with their own loop. Tools are not run when a bound stops the run after a response that asked for them. A provider failure returns `ToolLoopError` with `partial` (rounds, transcript, records, summed usage with `usage_known`) so earlier spend is kept. Limits: bounds are checked between calls (a running handler is not interrupted, so a blocking handler needs its own timeout); tool input is not validated against the JSON schema; a handler panic is caught, a gate panic is not; calls run one at a time. Not included: a scene-detection tool for motion decode (needs a video decoder, which is the host's).
- Image and video-frame input on the model client (Orthic-Labs/rightkit#298). **Breaking:** `ContentBlock` gains `Image { source: ImageSource }`, so exhaustive matches need an arm. New module `image`: `ImageSource` (`Base64 { media_type, data }`, `Url { url }`, with `from_bytes`, `url` and `validate`), `Frame { image, at }` (label `Frame at 1.500 s:`), `SUPPORTED_MEDIA_TYPES` (`image/png`, `image/jpeg`, `image/gif`, `image/webp`) and `base64_encode`. Builders: `ContentBlock::image_bytes`, `image_url`, `Message::user_blocks`, `user_with_images`, `user_with_frames`, and `ChatRequest::has_images`. Anthropic sends `image` blocks with a `base64` or `url` source; OpenAI-compatible endpoints get a content-part array with `image_url` parts (a `data:` URL for base64), and a text-only user message keeps its plain string. Both providers validate images before sending and fail with `LlmError::InvalidRequest` (bad media type, empty or non-base64 data, non-http URL, image outside a user message); provider size and pixel limits are not enforced here. The CLI route rejects images with `CliError::Unsupported`. A tool result still carries text only. Not included: video decoding, frame extraction and scene detection (the host supplies frames).
- Versioned, dated, qualified price catalogue (Orthic-Labs/rightkit#302), in this crate: module `catalogue`, `PriceCatalogue`, `CatalogueRow`, `PriceKind` (`Llm`, `Transcriber`, `Scraper`, `Genright`, `PlatformFee`), `PriceUnit`, `PriceComponent`, `Qualification` (`Estimate < DocAsserted < Verified`), `CatalogueError`. The catalogue carries `schema` (1), `version` and `published`; each row carries its components, `effective_from` and optional `effective_until` (`YYYY-MM-DD`), `qualification`, `source` and `checked_on`. `price_at(kind, id, date, min)` returns the row in effect or a typed `Unpriced`, `NotInEffect`, `BelowQualification` or `BadDate`; there is no prefix match and no fallback to an older row. `llm_cost_at` prices a call and requires a cache component when the usage has cache tokens (no default multiplier). `llm_table_at` derives a `PriceTable` for a date and floor. `from_json` rejects bad dates, negative amounts, empty source or id, a repeated unit and overlapping windows; `merge` adds rows and refuses a same-start different row (`Conflict`) or an overlap. `PriceTable::from_rows` is new.
- What ships in the catalogue: `assets/price-catalogue.json` holds the 23 LLM rows of the bundled price table as `DocAsserted`, with no `checked_on` (a test keeps it equal to the bundled table). It holds no transcriber, scraper, GenRight or platform-fee prices: this crate has no sourced figures for them, so the host supplies those rows (`from_json` then `merge`). Cost scenarios S3 and S5 need those rows from their owners.
- Pricing no longer guesses or overrides silently (Orthic-Labs/rightkit#303). **Breaking:** `PriceTable::lookup`, `cost`, `cost_of`, `cache_savings` and `context_window` now match the normalized slug exactly; the longest-prefix fallback (`claude-sonnet-5-5` priced as `claude-sonnet-5`) is gone from them. It remains as the explicit `PriceTable::lookup_prefix` and `PriceMatch::LongestPrefix`. `PriceTable::merged_with` is removed: `merge` fails with `PriceError::Conflict { slug, existing, incoming }` on a same-slug row with different values (new and identical rows are accepted), and `merge_overriding` replaces on purpose and returns a `Vec<PriceOverride>` of every replaced row. `PriceTable::from_json` now returns `Result<_, PriceError>` (was `String`) and rejects duplicate normalized slugs and negative or non-finite prices.
- **Breaking:** `PriceError::Conflict` now carries `existing` and `incoming` as `Box<ModelPrice>` so `Result<_, PriceError>` stays small (clippy `result_large_err`). Field access auto-dereferences; code that builds `Conflict` by struct literal needs `Box::new`, and a pattern that binds a row by value needs `*`.
- New typed gate for a paid route: `PriceTable::require`, `try_cost` and `try_cost_of(&ChatResponse, PriceMatch)` return `PriceError::Unpriced { model }` for an unknown model; a per-token response is checked even when its usage is unknown, and a subscription-metered response is `Ok(None)`. `PriceTable::rows()` lists the rows. `PriceMatch` is `pricing::Match`.
- Usage and billing on failed attempts (Orthic-Labs/rightkit#304). `AttemptBilling { spend, metering }` with `Spend::{NotSpent, Reported(Usage), Unknown}` (new; `NotSpent` = nothing sent or an HTTP 4xx other than 408, `Unknown` = dispatched with no counts, `Reported` = counts the route sent). `LlmError::billing()` classifies any error; `ChatResponse::billing()` does the same for a response; a command-line route is `Metering::Subscription` (`CliError::spend()`). **Breaking:** `Attempt` gains `billing`, so `AllRoutesFailed` entries (and `CliAttempt::attempt`) say what each failed route may have cost; code that builds `Attempt` by struct literal needs the field.
- `ChatRequest::report_failed_usage()` (field `report_failed_usage`, default off). When set, a failure after the provider reported counts is returned as the new `LlmError::Billed { error, billing }`: a truncated or refused answer, an answer whose tool arguments do not parse, a stream that fails or is cancelled after its usage frame (Anthropic `message_start`, OpenAI final usage chunk). `root()`, `status()`, `raw()`, `is_failover_trigger()` and `Display` look through it, and it composes with `Captured`. Off by default so existing matches on `Truncated`, `Refused` and the others keep working; `LlmError` gains a variant, so exhaustive matches need an arm. The `Anthropic` stream assembler now keeps its usage when `finish` fails.
- The `cli` feature is part of this release as it stands in the tree (Orthic-Labs/rightkit#317): `provider::cli::CliProvider`, `CliSpec::claude_code` and `CliSpec::codex_exec` (stdin prompt, environment allow-list, wall-clock and idle timeouts, byte caps, process-tree kill, `CancelHandle`), unchanged from the 0.2.x `cli` code that Pulse already uses apart from the entries below. Nothing new was needed in code for #317: crates.io's latest is 0.2.1, so the open work is publishing 0.3.0. Pin with `rightkit-llm = { version = "=0.3.0", features = ["cli"] }`.
- CLI provider child now dies with its parent on every OS, SIGKILL of the host included (Orthic-Labs/rightkit#137). Linux: `kill_on_parent_exit(true)` (`PR_SET_PDEATHSIG`). Windows: the existing kill-on-close job object. macOS and other non-Linux Unix: `rightkit-child-process` has no parent-death primitive there, so the tool runs under a `/bin/sh` supervisor with a one-second watcher that kills the tool's process group when the host dies (up to about one second after the death). The tool's argv, stdin, stdout, stderr and exit status pass through unchanged. The graceful-stop wait asked for in #137 is not part of this change. Test `child_dies_when_the_parent_is_sigkilled` SIGKILLs a parent process that is mid-call and asserts the fake CLI and its background child exit.
- `provider::cli::CancelHandle` (new; `Clone`, shared flag): `cancel()` and `is_cancelled()`. `CliProvider::complete_detailed_cancellable(&req, &cancel)` runs one call that can be cancelled mid-run. A cancel kills the whole child process tree through `rightkit-child-process` is detected within one poll tick (about 25 ms); the call returns after the tree is reaped (about 300 ms grace, at most 5 s for a child that ignores TERM) with the new typed `CliError::Cancelled` ("CLI call was cancelled"). A handle cancelled before the call starts returns `Cancelled` without spawning the tool. If the tree cannot be confirmed dead, the error is `CliError::Kill` as for other bounds. `Cancelled` is not a failover trigger, and a cancel that lands after the tool exited but before its pipes drained still returns `Cancelled`. **Breaking:** `CliError` gains a variant and is now `#[non_exhaustive]` (one break, so later variants are additive), hence 0.3.0. The `Provider` trait and `complete_detailed` are unchanged.
- Claude Code answer-only preset (`CliSpec::claude_code`) now also passes `--disallowedTools "*"`. The CLI reference (https://code.claude.com/docs/en/cli-reference) says `--tools ""` disables built-in tools but "doesn't affect MCP tools"; `"*"` removes every tool, MCP included. The preset argv is now `-p --output-format json --no-session-persistence --disable-slash-commands --strict-mcp-config --setting-sources local --disallowedTools * --tools ""` (plus `--model <id>` when a model is named). Prompt still goes on stdin.
- Verified on Claude Code 2.1.300 (`claude --version`), against `claude --help` (read-only) and the CLI reference above: `--tools ""`, `--disallowedTools`, `--strict-mcp-config`, `--setting-sources`, `--disable-slash-commands` and `--no-session-persistence` are documented as stated. This is static verification: no model call was made, so the runtime "no tool runs" effect is not observed live.
- Contract test `claude_code_answer_only_preset_argv_is_exact` asserts the exact argv a stand-in `claude` receives. Cancel tests: a mid-run cancel kills a fake CLI and its background child, and a pre-cancelled handle spawns nothing.
- Comment on `CliSpec::claude_code` corrected to the verified CLI version (2.1.300; it previously cited 2.1.295).

## 0.2.1

- Republished on the renamed dependencies: `rightkit-child-process` (was `rightkit-process`). The 0.2.0 on crates.io was packaged before the renames and still named the old crates.
- Raw response capture for `complete()` (additive, off by default; for an on-device payload ledger). `with_raw_capture(max_body_bytes)` on `OpenAiCompatProvider` and `AnthropicProvider` keeps a `RawExchange` per call that got an HTTP response: `status`, `request_id` (`x-request-id`, else `request-id`), `attempts`, the body bytes up to the cap (`body`, `received_bytes`, `truncated`; a cap of 0 keeps no body), and `credential_removed`. `CallRecord` gains `raw: Option<&RawHandle>`, so the observer receives it for every such call, success or failure. `RawHandle` is `Arc<RawExchange>`; `RawExchange` is `#[non_exhaustive]` and its `Debug` prints sizes, not the body. The request side is unchanged: no credential and no auth header ever reaches the observer, and the exact credential text is replaced with `[redacted]` in the retained bytes. New module `raw` documents what the body can contain; the app owns that data.
- `LlmError::Captured { error, raw }` (new variant; exhaustive matches need an arm). With capture on, `Truncated` and `Malformed` are returned wrapped in it so they carry the same `RawHandle` the observer received; with capture off they are returned bare, as before. `LlmError::root()`, `raw()`, `is_truncated()` and `is_malformed()` look through it; `Display`, `status()` and `is_failover_trigger()` answer for the inner error, and `FailoverOn::matches` (including `FailoverOn::custom`) is applied to the inner error. Code that turns capture on and matches `LlmError::Truncated` or `Malformed` directly must match `err.root()` instead.
- Not covered: `stream()` (it reports `raw: None` and attaches nothing, whatever the setting), and the responses of attempts that `rightkit-http` retried inside one call (a `RawExchange` is the final attempt; `without_retries()` makes each attempt its own observed call).
- `CallRecord::request_body` and the observer contract are unchanged otherwise. `CallRecord` has a new public field, so code that builds one by struct literal needs `raw`.
- `ChatRequest` gains `retry: CallRetry`, `extra_body: ExtraBody` and `reject_truncated: bool`. Defaults keep the previous behaviour. Code that builds `ChatRequest` with a struct literal must switch to `ChatRequest::new` or `simple` (the struct is not `#[non_exhaustive]`).
- `ChatRequest::with_extra`, `with_extra_override`, `with_retry`, `without_retries`, `reject_truncated_output`. Extra top-level body fields are merged for both HTTP providers; a key the crate sets is rejected with `LlmError::InvalidRequest` unless it was added with `with_extra_override`.
- `CallRetry` (`Client` default, `Disabled`, `Policy(RetryPolicy)`) selects the attempt policy per call on both providers. `OpenAiCompatProvider` and `AnthropicProvider` previously had no per-call override.
- `LlmError` gains `Auth { status, message }` (rejected key on `list_models`), `InvalidRequest(String)` and `Truncated { output_tokens }`. Exhaustive matches on `LlmError` need the new arms. `is_failover_trigger` is unchanged for every existing variant.
- `FailoverOn` (`Retryable` default, `AnyError`, `custom`) with `FailoverChain::fail_over_on`. Under every policy a route that already delivered output is not failed over.
- `OpenAiCompatProvider::list_models` (`GET {base}/models`) and `validate_credential`, plus `openai::parse_model_ids`.
- NVIDIA NIM preset `nvidia` (`https://integrate.api.nvidia.com/v1`, from NVIDIA's public API documentation).
- `with_observer` on both HTTP providers: a `CallRecord` with the sent body and the response or error, never the credential or auth header.
- `ChatRequest::keep_empty_messages(bool)` (field `keep_empty_messages`, default `false`). Default keeps today's behaviour: an OpenAI-compatible user message with no text is dropped. With `true` it is sent as `""`. Anthropic has no empty content, so with `true` an empty message fails with `LlmError::InvalidRequest` before anything is sent; with the default the message is sent unchanged, as before. Struct literals of `ChatRequest` need the new field too.
- Behaviour change: an OpenAI-compatible `choices` answer is now two errors, both `LlmError::Malformed`. An absent or null `choices` is `"missing choices field"`; an empty array is `"empty choices array"`. Both were `"missing choices[0]"` before. Matches on the variant still work; text matches on the old message do not.
- Behaviour change: a first choice with no text (`content` null, absent or not a string), no tool call and no refusal is no longer `Ok("")`. It is `LlmError::Malformed("empty completion: ...")`. An explicit `""` is still accepted and returns `""`. A refusal, or a `finish_reason` of `content_filter` with no text and no tool call, is the new `LlmError::Refused { message }`, which is not a failover trigger. The streaming path is unchanged.
- `LlmError::Refused { message }` is a new variant. Exhaustive matches on `LlmError` need an arm for it.
- Behaviour change: `temperature` is written as its shortest decimal that round-trips the `f32`, so `0.3` goes on the wire as `0.3` (was `0.30000001192092896`). Both HTTP providers. The `with_temperature(f32)` signature is unchanged; `temperature` is the only `f32` request field.

## 0.2.0

- New `cli` feature (default off) and `provider::cli`: `CliProvider` runs an already-installed, already-signed-in assistant CLI (Claude Code `claude -p`, Codex `codex exec`) as a bounded child process through `rightkit-process`, so a daemon can draft text with no API key stored by the app. `CliSpec` describes the tool as data (absolute program path, fixed argument template, stdin or `--`-terminated prompt, text or JSON output with JSON-pointer usage extraction, environment allow-list, not-signed-in patterns); `CliSpec::claude_code` and `CliSpec::codex_exec` are presets. Bounded by wall-clock timeout, idle timeout and stdout/stderr byte caps; any bound kills the process tree. Typed `CliError` surfaces as `LlmError::Cli`.
- `provider` is now a directory module (`provider/mod.rs`); the public path `rightkit_llm::provider::Provider` is unchanged.
- `ChatResponse` gains `usage_known: bool` and `metering: Metering` (`PerToken` or `Subscription`). The HTTP providers set `PerToken`; `usage_known` is true when the response carried usage. This is a breaking change for code that builds `ChatResponse` by struct literal.
- `ToolSpec` gains `strict: bool` (default false) with `ToolSpec::new(..)` and `.strict(true)`. When set, the Anthropic builder sends `"strict": true` on the tool and the OpenAI-compatible builder on the function; when unset the request body is byte-identical to before. Breaking for code that builds `ToolSpec` by struct literal.
- Re-exports `rightkit_http` as `rightkit_llm::http`, plus `Client`, `ClientConfig`, `ProxyMode`, `RetryPolicy`, `AddressPolicy` and `HttpError` at the crate root, so hosts configure the transport without a direct `rightkit-http` dependency.
- `PriceTable::cost_of(&ChatResponse)` returns `None` for subscription-metered or unknown-usage responses.

## 0.1.0

- First release. Brand-neutral BYOK LLM clients: Anthropic Messages and OpenAI-compatible chat providers, streaming, tool use and forced-tool structured output, retryable-only route failover with a first-token timeout and circuit breaker, bundled model price table, and prompt-cache breakpoint discipline.
