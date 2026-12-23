//! Focused tests for the pre-effect origin seam integration with `SessionEngine`.
//!
//! C3 task 1 evidence: the dispatch seam refuses to execute a tool call
//! when the origin sink returns `Failed` or `Deferred`. The persistence
//! path is stood in for by `InMemoryOriginSink`.

#![cfg(test)]

use crate::run_origin::{
    decide_after_origin, InMemoryOriginSink, OriginWriteResult, PreEffectDecision, RunOriginSink,
};
use crate::{LlmClient, LlmResponse, ScriptedLlm, SessionEngine};
use rightkit_agent_engine_protocol::ToolCall;
use std::sync::Arc;

fn noop_call(id: &str, name: &str, args: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments_json: args.into(),
    }
}

fn build_engine() -> SessionEngine {
    use crate::conduit::Conduit;
    use crate::engine::SessionEngineConfig;
    use rightkit_agent_coding_tools::ToolRegistry;
    let llm: Arc<dyn LlmClient> = Arc::new(ScriptedLlm::new(Vec::<LlmResponse>::new()));
    let tools = Arc::new(ToolRegistry::new());
    let conduit = Arc::new(Conduit::new(8));
    let cfg = SessionEngineConfig::default();
    let mut engine = crate::engine::tests::test_engine(llm, tools, conduit, cfg);
    engine.origin_sink = None;
    engine
}

#[test]
fn record_run_origin_returns_failed_when_no_sink_installed() {
    let engine = build_engine();
    let call = noop_call("c1", "read_file", "{}");
    match engine.record_run_origin(&call) {
        OriginWriteResult::Failed(reason) => {
            assert!(reason.contains("no origin sink wired"));
        }
        other => panic!("expected Failed with no-sink reason, got {other:?}"),
    }
}

#[test]
fn record_run_origin_skips_noop_probe() {
    let engine = build_engine();
    let probe = noop_call("p", "noop", "{}");
    assert!(matches!(
        engine.record_run_origin(&probe),
        OriginWriteResult::Skipped
    ));
}

#[test]
fn record_run_origin_uses_installed_sink_and_returns_seq() {
    let mut engine = build_engine();
    let sink = Arc::new(InMemoryOriginSink::always_ready());
    engine.set_run_origin_sink(sink.clone());
    let call_a = noop_call("a", "read_file", "{}");
    let call_b = noop_call("b", "write_file", "{}");
    let r_a = engine.record_run_origin(&call_a);
    let r_b = engine.record_run_origin(&call_b);
    assert_eq!(r_a.origin_seq(), Some(1));
    assert_eq!(r_b.origin_seq(), Some(2));
    assert_eq!(
        sink.recorded(),
        vec![
            ("a".into(), "read_file".into()),
            ("b".into(), "write_file".into()),
        ]
    );
}

#[test]
fn sink_is_replaceable_across_lifecycle() {
    // The engine should allow swapping the sink at any time (the bin will
    // re-wire it on session restart or persistent-store re-bind).
    let mut engine = build_engine();
    let first: Arc<dyn RunOriginSink> = Arc::new(InMemoryOriginSink::force_outcome(
        OriginWriteResult::Failed("first".into()),
    ));
    let second: Arc<dyn RunOriginSink> = Arc::new(InMemoryOriginSink::always_ready());
    engine.set_run_origin_sink(first);
    let r1 = engine.record_run_origin(&noop_call("c", "read_file", "{}"));
    engine.set_run_origin_sink(second);
    let r2 = engine.record_run_origin(&noop_call("d", "read_file", "{}"));
    assert!(matches!(r1, OriginWriteResult::Failed(_)));
    assert_eq!(r2.origin_seq(), Some(1));
}

#[test]
fn origin_gate_fail_closed_under_typed_failure() {
    // C3 task 1 invariant: when the sink returns `Failed`, the dispatch
    // seam translates that into `PreEffectDecision::Abort` so the tool
    // side effect NEVER runs. This is the fail-closed property of the
    // origin seam — losing the durable artifact means losing the call.
    let sink = Arc::new(InMemoryOriginSink::force_outcome(
        OriginWriteResult::Failed("fs closed".into()),
    ));
    let mut engine = build_engine();
    engine.set_run_origin_sink(sink);
    let call = noop_call("c", "write_file", r#"{"path":"a.txt"}"#);
    let result = engine.record_run_origin(&call);
    // Sink failed → engine refuses to proceed.
    assert_eq!(decide_after_origin(&result), PreEffectDecision::Abort);
    assert!(!result.is_safe_to_proceed());
    assert_eq!(result.origin_seq(), None);
}

#[test]
fn origin_gate_fail_closed_under_deferred_signal() {
    // C3 task 1 invariant: when the sink returns `Deferred` (e.g. sink not
    // ready, queue retry), the dispatch seam translates that into
    // `PreEffectDecision::DeferUntilReady` so the side effect does NOT
    // fire on the partial state.
    let sink = Arc::new(InMemoryOriginSink::with_not_ready());
    let mut engine = build_engine();
    engine.set_run_origin_sink(sink);
    let call = noop_call("c", "write_file", "{}");
    let result = engine.record_run_origin(&call);
    assert_eq!(
        decide_after_origin(&result),
        PreEffectDecision::DeferUntilReady
    );
    assert!(!result.is_safe_to_proceed());
}
