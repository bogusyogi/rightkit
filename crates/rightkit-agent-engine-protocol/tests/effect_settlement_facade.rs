use rightkit_agent_engine_protocol::ExternalEffectSettlement;

#[test]
fn all_settlement_states_round_trip_without_relaxing_replay_safety() {
    for (state, wire) in [
        (ExternalEffectSettlement::NotStarted, "not_started"),
        (ExternalEffectSettlement::Running, "running"),
        (ExternalEffectSettlement::Succeeded, "succeeded"),
        (ExternalEffectSettlement::Failed, "failed"),
        (
            ExternalEffectSettlement::InterruptedUnknown,
            "interrupted_unknown",
        ),
    ] {
        let encoded = serde_json::to_value(state).unwrap();
        assert_eq!(encoded, serde_json::json!(wire));
        let decoded: ExternalEffectSettlement = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, state);
        assert_eq!(
            decoded.allows_automatic_non_idempotent_replay(),
            state == ExternalEffectSettlement::NotStarted,
        );
    }
}
