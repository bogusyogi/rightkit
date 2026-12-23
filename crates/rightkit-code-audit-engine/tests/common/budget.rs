//! Fixture budget bookkeeping: the reservation and usage receipts a model call leaves in a run.

use rightkit_code_audit_engine::native_providers::reasoning::ReasoningInvocation;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn record_budget_usage(run: &Path, request: &ReasoningInvocation, label: &str, bytes: u64) {
    if !run.join("lens-dispatch.json").is_file() {
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ordinal = NEXT.fetch_add(1, Ordering::Relaxed);
    let call_id = format!("{label}:{}:{ordinal}", request.request_id);
    let dispatch: Value =
        serde_json::from_slice(&std::fs::read(run.join("lens-dispatch.json")).unwrap()).unwrap();
    let output_ceiling = dispatch["reasoningBudget"]["outputTokens"]
        .as_u64()
        .expect("frozen dispatch output-token ceiling");
    // Invocation filename helpers are crate-private; mirror their serialized
    // public part contract, including both u32 fields, for fixture seat lookup.
    let part_number = request.packet.get("part").and_then(|part| {
        let number = u32::try_from(part.get("number")?.as_u64()?).ok()?;
        let _total = u32::try_from(part.get("total")?.as_u64()?).ok()?;
        Some(number)
    });
    let packet_file = match part_number {
        Some(number) => format!("{}.part-{:04}.json", request.provider_id, number),
        None => format!("{}.json", request.provider_id),
    };
    let selected_seat = dispatch["seats"].as_array().and_then(|seats| {
        seats.iter().find(|seat| {
            seat["packets"].as_array().is_some_and(|packets| {
                packets
                    .iter()
                    .any(|packet| packet.as_str() == Some(packet_file.as_str()))
            })
        })
    });
    if label == "fixture-lens" {
        assert!(
            selected_seat.is_some(),
            "fixture author packet {packet_file} needs a frozen physical seat; logical packet bytes are not model-input bytes"
        );
    }
    let (rendered_request_bytes, model_input_bytes, output_token_limit) = selected_seat
        .map_or_else(
            || (bytes.max(1), bytes.max(1), output_ceiling),
            |seat| {
                (
                    seat["plannedRequestBytes"]
                        .as_u64()
                        .expect("frozen selected-seat rendered request size"),
                    seat["plannedModelInputBytes"]
                        .as_u64()
                        .expect("frozen selected-seat projected input size"),
                    seat["outputTokenLimit"]
                        .as_u64()
                        .expect("frozen selected-seat output-token cap"),
                )
            },
        );
    assert!(output_token_limit >= output_ceiling.min(1000));
    let authorized = rightkit_code_audit_engine::next::reserve_call(
        run,
        &rightkit_code_audit_engine::next::BudgetCall {
            reservation_id: None,
            call_id: call_id.clone(),
            tier: "judgment".into(),
            rendered_request_bytes,
            model_input_bytes,
            output_token_limit,
            retry: false,
        },
    )
    .unwrap();
    assert_eq!(
        authorized["authorized"], true,
        "fixture call not budget-authorized: {authorized}"
    );
    let reservation_id = authorized["reservationId"].as_str().unwrap().to_owned();
    rightkit_code_audit_engine::next::reconcile_usage(
        run,
        &rightkit_code_audit_engine::next::UsageReceipt {
            reservation_id,
            receipt_id: format!("fixture-usage:{call_id}"),
            input_tokens: Some(1),
            output_tokens: Some(1),
            cached_input_tokens: Some(0),
            retry_tokens: Some(0),
            thinking_tokens: None,
            failed: false,
        },
    )
    .unwrap();
}
