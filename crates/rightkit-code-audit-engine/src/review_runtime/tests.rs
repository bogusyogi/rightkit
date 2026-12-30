use super::*;
use crate::snapshot::tests::writable;
struct JsonInputFixture(PathBuf);
impl JsonInputFixture {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        crate::snapshot::tests::isolate_state_root();
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "legion-runtime-json-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for JsonInputFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn plan_accounting_over_runtime_limit_has_its_own_finite_admission() {
    let fixture = JsonInputFixture::new();
    let path = fixture.0.join("plan.json");
    let entry = "src/subsystems/repository-accounting/review-context/frozen-source-module.rs";
    let count = 17 * 1024 * 1024 / (entry.len() + 3) + 1;
    let plan = json!({"schemaVersion":1,"nativePlan":{"plan":{"providers":[]}},
        "metadata":{"denominatorPaths":vec![entry; count]}});
    fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 17 * 1024 * 1024);
    assert!(read_json(&path).is_err());
    let admitted = read_plan_json(&path).unwrap();
    assert_eq!(
        admitted["metadata"]["denominatorPaths"]
            .as_array()
            .unwrap()
            .len(),
        count
    );
    assert_eq!(admitted["metadata"]["denominatorPaths"][0], entry);
    fs::write(&path, b"{").unwrap();
    assert!(read_plan_json(&path).is_err());
    fs::File::create(&path)
        .unwrap()
        .set_len(MAX_PLAN_JSON_BYTES + 1)
        .unwrap();
    assert!(read_plan_json(&path).is_err());
    assert!(read_plan_json(&fixture.0).is_err());
}

#[test]
fn runtime_json_rejects_changed_and_replaced_files() {
    let fixture = JsonInputFixture::new();
    let path = fixture.0.join("plan.json");
    fs::write(&path, b"{}").unwrap();
    // Permissive test handle simulates an external mutation even on Windows,
    // where production reads refuse writers through read-only sharing.
    let file =
        rightkit_fs::handle::open_read_nofollow(&path, &rightkit_fs::handle::ReadOptions::new())
            .unwrap();
    let metadata = file.metadata().unwrap();
    let identity = rightkit_fs::FileKey::of_file(&file, &path).unwrap();
    fs::write(&path, b"{\"changed\":true}").unwrap();
    assert!(
        validate_runtime_read(&path, &file, &metadata, identity, 2, MAX_PLAN_JSON_BYTES).is_err()
    );
    fs::write(&path, b"{}").unwrap();
    let metadata = file.metadata().unwrap();
    fs::rename(&path, fixture.0.join("old.json")).unwrap();
    fs::write(&path, b"{}").unwrap();
    assert!(
        validate_runtime_read(&path, &file, &metadata, identity, 2, MAX_PLAN_JSON_BYTES).is_err()
    );
}

#[cfg(unix)]
#[test]
fn plan_and_runtime_json_reject_symlinks() {
    let fixture = JsonInputFixture::new();
    fs::write(fixture.0.join("regular.json"), b"{}").unwrap();
    let link = fixture.0.join("plan.json");
    std::os::unix::fs::symlink("regular.json", &link).unwrap();
    assert!(read_plan_json(&link).is_err());
    assert!(read_json(&link).is_err());
}

pub(crate) fn estimate_work(provider: &str, request_id: &str, content: &str) -> PendingLensWork {
    PendingLensWork {
        provider_id: provider.into(),
        lens_ids: vec![],
        status: "pending-host".into(),
        request: ReasoningInvocation {
            schema_version: 1,
            kind: "legion-reasoning-invocation".into(),
            request_id: request_id.into(),
            provider_id: provider.into(),
            contract: "estimate-fixture".into(),
            plan_digest: "plan".into(),
            plan_signature: "signature".into(),
            repository_id: "repo".into(),
            inventory_generation: "generation".into(),
            inventory_digest: "inventory".into(),
            denominator_digest: "denominator".into(),
            denominator_count: 1,
            denominator_paths: vec!["a.rs".into()],
            packet: json!({"reviewContext":{"snapshotKey":"sha256:fixture"},"excerpts":[{"path":"a.rs","content":content}]}),
        },
        promotion: None,
    }
}
pub(crate) fn initial_seat_request_bytes(works: &[PendingLensWork]) -> Result<u64, AuditError> {
    InitialRequestSizer::default().request_bytes(works)
}

pub(crate) fn shared_seat_supported(works: &[PendingLensWork]) -> Result<bool, AuditError> {
    Ok(InitialRequestSizer::default()
        .shared_request_sizes(works)?
        .is_some())
}

#[test]
fn offline_planning_bounds_actual_claude_without_live_identity() {
    let work = estimate_work("reasoning.correctness", "offline", "quoted \"source\"\n");
    let prompt = review_prompt(&work.request, "sha256:fixture", None).unwrap();
    let bound = planning_author_sizes(&prompt, std::slice::from_ref(&work)).unwrap();
    let actual = model::author_for_host(
        ["reasoning.correctness"],
        &RuntimeOptions::default(),
        "claude-code",
    )
    .unwrap();
    let actual = request_sizes(&prompt, author_system(&actual), &action_schema(), &actual).unwrap();
    assert!(bound.host_envelope_bytes >= actual.host_envelope_bytes);
    assert!(bound.model_visible_input_bytes >= actual.model_visible_input_bytes);
    assert!(initial_seat_request_bytes(&[work]).is_ok());
}

#[test]
fn planning_bounds_maximize_components_independently() {
    let mut envelope = model::verifier_for_host("claude-code").unwrap();
    envelope.model = "metadata".repeat(1024);
    let input = model::verifier_for_host("codex").unwrap();
    let system = |candidate: &model::ExecutionSelection| {
        if candidate.host == "codex" {
            "longer model-visible system"
        } else {
            ""
        }
    };
    let prompt = json!({"source":"bounded"});
    let schema = action_schema();
    let left = request_sizes(&prompt, system(&envelope), &schema, &envelope).unwrap();
    let right = request_sizes(&prompt, system(&input), &schema, &input).unwrap();
    assert!(left.host_envelope_bytes > right.host_envelope_bytes);
    assert!(right.model_visible_input_bytes > left.model_visible_input_bytes);
    let bound = planning_sizes(&prompt, &schema, vec![envelope, input], system).unwrap();
    assert_eq!(bound.host_envelope_bytes, left.host_envelope_bytes);
    assert_eq!(
        bound.model_visible_input_bytes,
        right.model_visible_input_bytes
    );
}

#[test]
fn initial_estimate_counts_host_frame_escaping_schema_and_tools() {
    let work = estimate_work("reasoning.naming", "naming", "quote:\" slash:\\ newline:\n");
    let prompt = review_prompt(&work.request, "sha256:fixture", None).unwrap();
    assert_eq!(prompt["contextTools"], tools::specs());
    assert!(prompt["findingSchema"].is_object());
    let (frame, envelope) = rendered_request(
        &prompt,
        SYSTEM,
        &action_schema(),
        &model::test_largest_planning_execution(std::slice::from_ref(&work)).unwrap(),
    )
    .unwrap();
    let exact = serde_json::to_vec(&envelope).unwrap().len() as u64;
    assert!(exact > frame.len() as u64);
    assert!(frame.len() > serde_json::to_vec(&work.request.packet).unwrap().len());
    assert_eq!(initial_seat_request_bytes(&[work]).unwrap(), exact);
}
#[test]
fn model_input_counts_canonical_text_once_despite_wire_escaping() {
    let prompt =
        json!({"source":"quote:\" slash:\\ newline:\n".repeat(200),"contextTools":tools::specs()});
    let schema = action_schema();
    let work = estimate_work("reasoning.correctness", "correctness", "source");
    let execution = model::test_largest_planning_execution(&[work]).unwrap();
    let (frame, mut envelope) = rendered_request(&prompt, SYSTEM, &schema, &execution).unwrap();
    let canonical = rightkit_evidence_contracts::canonical_json_bytes(&prompt).unwrap();
    let turn: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(
        turn["message"]["content"].as_str().unwrap().as_bytes(),
        canonical
    );
    let model_bytes = model_visible_input_bytes(&prompt, SYSTEM, &schema).unwrap();
    assert_eq!(
        model_bytes,
        (canonical.len() + SYSTEM.len() + schema.to_string().len()) as u64
    );
    let wire_bytes = request_bytes(&envelope).unwrap();
    assert!(wire_bytes > model_bytes);
    envelope["controls"] = json!(["long telemetry-only control".repeat(300)]);
    envelope["execution"] =
        json!({"model":"telemetry-only-model","effort":"telemetry-only-effort"});
    assert_ne!(request_bytes(&envelope).unwrap(), wire_bytes);
    assert_eq!(
        model_visible_input_bytes(&prompt, SYSTEM, &schema).unwrap(),
        model_bytes
    );
    assert!(
        model_visible_input_bytes(&prompt, &(SYSTEM.to_owned() + "x"), &schema).unwrap()
            > model_bytes
    );
    assert!(
        model_visible_input_bytes(&prompt, SYSTEM, &json!({"schema":schema})).unwrap()
            > model_bytes
    );
    let mut more_source = prompt;
    more_source["source"] = json!(more_source["source"].as_str().unwrap().to_owned() + "extra");
    assert!(model_visible_input_bytes(&more_source, SYSTEM, &schema).unwrap() > model_bytes);
}
#[test]
fn warm_sizer_still_rejects_packet_snapshot_key_mismatch() {
    let fixture = crate::snapshot::tests::Fixture::new();
    let snapshot = fixture.capture(crate::scope::ScopeSpec::Local);
    let mut work = estimate_work("reasoning.naming", "naming", "source");
    work.request.packet["reviewContext"] = json!({
        "snapshotManifest": snapshot.manifest_path,
        "snapshotKey": snapshot.manifest.key,
    });
    let mut sizer = InitialRequestSizer::default();
    sizer.request_bytes(std::slice::from_ref(&work)).unwrap();
    work.request.packet["reviewContext"]["snapshotKey"] = json!("sha256:wrong");
    assert!(sizer
        .request_bytes(&[work])
        .unwrap_err()
        .to_string()
        .contains("initial context snapshot differs from frozen packet"));
}
#[test]
fn warm_sizer_readmits_manifest_before_reusing_context_tools() {
    let fixture = crate::snapshot::tests::Fixture::new();
    let snapshot = fixture.capture(crate::scope::ScopeSpec::Local);
    let mut work = estimate_work("reasoning.naming", "naming", "source");
    work.request.packet["reviewContext"] = json!({
        "snapshotManifest": snapshot.manifest_path,
        "snapshotKey": snapshot.manifest.key,
    });
    let mut sizer = InitialRequestSizer::default();
    sizer.request_bytes(std::slice::from_ref(&work)).unwrap();
    writable(&snapshot.manifest_path);
    let mut bytes = fs::read(&snapshot.manifest_path).unwrap();
    bytes.push(b'\n');
    fs::write(&snapshot.manifest_path, bytes).unwrap();
    assert!(matches!(
        sizer.request_bytes(&[work]),
        Err(AuditError::SourceDrift(_))
    ));
}

fn snapshot_work(snapshot: &FrozenSnapshot, provider: &str) -> PendingLensWork {
    let mut work = estimate_work(provider, provider, "source");
    work.request.denominator_paths = vec!["file.rs".into()];
    work.request.packet["reviewContext"] = json!({
        "snapshotManifest": snapshot.manifest_path,
        "snapshotKey": snapshot.manifest.key,
    });
    work.request.packet["excerpts"] = json!([
        {"path":"file.rs", "mode":"skeleton", "sourceSide":"selected", "content":"source"}
    ]);
    work
}

#[test]
fn warmed_sizing_operation_rejects_drift_at_boundary() {
    for mutation in ["manifest", "path-set", "root"] {
        if mutation == "root" && !cfg!(unix) {
            continue;
        }
        let fixture = crate::snapshot::tests::Fixture::new();
        let snapshot = fixture.capture(crate::scope::ScopeSpec::Local);
        let work = snapshot_work(&snapshot, "reasoning.naming");
        let mut sizer = InitialRequestSizer::default();
        sizer.request_bytes(std::slice::from_ref(&work)).unwrap();
        let result = sizer.with_operation(|sizer| {
            sizer.request_bytes(std::slice::from_ref(&work))?;
            let root = &snapshot.manifest.execution_root;
            match mutation {
                "manifest" => {
                    writable(&snapshot.manifest_path);
                    let mut bytes = fs::read(&snapshot.manifest_path).unwrap();
                    bytes.push(b'\n');
                    fs::write(&snapshot.manifest_path, bytes).unwrap();
                }
                "path-set" => {
                    writable(root);
                    fs::write(root.join("added.rs"), b"added\n").unwrap();
                }
                "root" => {
                    writable(root.parent().unwrap());
                    writable(root);
                    fs::rename(root, root.with_file_name("selected-old")).unwrap();
                    fs::create_dir(root).unwrap();
                }
                _ => unreachable!(),
            }
            // No later source read is needed for a boundary change to fail.
            Ok(())
        });
        assert!(
            matches!(result, Err(AuditError::SourceDrift(_))),
            "{mutation}"
        );
    }
}

#[test]
fn checked_dispatch_rejects_source_digest_failure_and_legacy_wrapper_is_incomplete() {
    let fixture = crate::snapshot::tests::Fixture::new();
    let snapshot = fixture.capture(crate::scope::ScopeSpec::Local);
    let works = [snapshot_work(&snapshot, "reasoning.naming")];
    let limits = ingest::DispatchLimits::default();
    ingest::lens_dispatch_plan_checked(&works, &limits).unwrap();
    let path = snapshot.manifest.execution_root.join("file.rs");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    writable(&path);
    fs::write(&path, b"fake\n").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert!(matches!(
        ingest::lens_dispatch_plan_checked(&works, &limits),
        Err(AuditError::SourceDrift(_))
    ));
    let report = ingest::lens_dispatch_plan(&works, &limits);
    assert_eq!(report["status"], "incomplete");
    assert_eq!(report["withinLimits"], false);
    assert!(report["error"].is_string());
    assert!(report["estimatedTokens"].is_null());
    assert!(report["seats"].as_array().unwrap().is_empty());
}
#[test]
fn signed_packet_finding_schema_is_sent_once_without_packet_mutation() {
    let mut work = estimate_work("reasoning.naming", "naming", "source");
    let schema = lens_schemas::lens_report_schema("naming").unwrap();
    work.request.packet["reportSchemaBody"] = schema.clone();
    let original = work.request.packet.clone();
    let prompt = review_prompt(&work.request, "sha256:fixture", None).unwrap();
    assert!(prompt.get("findingSchema").is_none());
    assert_eq!(
        prompt["findingSchemaRef"],
        "request.packet.reportSchemaBody"
    );
    assert_eq!(prompt["request"]["packet"], original);
    assert_eq!(prompt["request"]["packet"]["reportSchemaBody"], schema);
    // Stage packets omit reportSchemaBody, so still need their schema.
    let stage = review_prompt(&work.request, "sha256:fixture", Some(&json!({}))).unwrap();
    assert!(stage["findingSchema"].is_object());
}
#[test]
fn physical_reference_resolves_exact_logical_run_artifact() {
    for part in [Value::Null, json!({"number": 2, "total": 3})] {
        let mut work = estimate_work("reasoning.correctness", "correctness", "raw source");
        work.request.packet["part"] = part;
        work.request.denominator_paths.push("unselected.rs".into());
        work.request.denominator_count = 2;
        let original = work.request.clone();
        let prompt = review_prompt(&work.request, "sha256:fixture", None).unwrap();
        let envelope = &prompt["request"];
        let reference = &envelope["logicalReference"];
        let artifacts = std::collections::BTreeMap::from([(
            format!("{}/{}", ingest::LENS_PACKET_DIR, work.packet_file_name()),
            serde_json::to_value(&work).unwrap(),
        )]);
        let invocation = artifacts[reference["artifact"].as_str().unwrap()]
            .pointer(reference["pointer"].as_str().unwrap())
            .unwrap();
        assert_eq!(invocation, &serde_json::to_value(&original).unwrap());
        assert_eq!(reference["invocationDigest"], digest(invocation).unwrap());
        assert_eq!(reference["packetDigest"], digest(&original.packet).unwrap());
        assert_eq!(envelope["packet"], projection::packet(&original).unwrap().0);
        assert_eq!(work.request, original);
        assert!(envelope.get("denominatorPaths").is_none());
        assert!(!prompt.to_string().contains("unselected.rs"));
        assert!(prompt["task"]
            .as_str()
            .unwrap()
            .contains("not model-delivered, reviewed source or evidence of exhaustive coverage"));
    }
}
#[test]
fn physical_accounting_metadata_growth_is_bounded_without_dropping_source() {
    let mut work = estimate_work("reasoning.ai-slop", "ai-slop", "pub fn useful_raw() {}");
    work.request.packet["lensPlan"] = lens_plan::lens_plan_packet_value(&work.provider_id).unwrap();
    let small = review_prompt(&work.request, "sha256:fixture", None).unwrap();
    work.request
        .denominator_paths
        .extend((0..1070).map(|index| format!("src/unselected/file_{index:04}.rs")));
    work.request.denominator_count = work.request.denominator_paths.len() as u64;
    let large = review_prompt(&work.request, "sha256:fixture", None).unwrap();
    assert_eq!(large.to_string().len(), small.to_string().len());
    assert_eq!(
        large["request"]["packet"]["excerpts"],
        work.request.packet["excerpts"]
    );
    assert_ne!(
        small["request"]["logicalReference"]["invocationDigest"],
        large["request"]["logicalReference"]["invocationDigest"]
    );
    let stage = review_prompt(&work.request, "sha256:fixture", Some(&json!({}))).unwrap();
    assert_eq!(
        stage["request"]["logicalReference"],
        large["request"]["logicalReference"]
    );
}
#[test]
fn full_run_bindings_are_referenced_without_changing_invocation() {
    let mut work = estimate_work("reasoning.correctness", "correctness", "useful raw source");
    work.request.repository_id = "long-host-repository-path/".repeat(40);
    work.request.packet["binding"] = json!({"repositoryId":work.request.repository_id,
        "inventoryGeneration":work.request.inventory_generation,"inventoryDigest":work.request.inventory_digest,
        "planDigest":work.request.plan_digest,"planSignature":work.request.plan_signature,
        "denominatorDigest":work.request.denominator_digest,"denominatorCount":work.request.denominator_count});
    let original = work.request.clone();
    let projected = physical_invocation(&work.request).unwrap();
    assert!(projected.get("repositoryId").is_none());
    assert!(projected["packet"].get("binding").is_none());
    assert_eq!(
        projected["logicalReference"]["invocationDigest"],
        rightkit_evidence_contracts::canonical_digest(&original).unwrap()
    );
    assert_eq!(work.request, original);
    let mut proof = projection::evidence(&original).unwrap();
    projection::validate(&original, &proof).unwrap();
    proof["manifest"]["omittedPointers"] = json!(["/excerpts"]);
    assert!(projection::validate(&original, &proof).is_err());
}
#[test]
fn projection_preserves_normative_cards_source_candidates_and_rejects_tampering() {
    let mut work = estimate_work("reasoning.correctness", "correctness", "useful RAW");
    work.request.packet["lensPlan"] = lens_plan::lens_plan_packet_value(&work.provider_id).unwrap();
    work.request.packet["sourceSides"] = json!({"a.rs":"base","unselected.rs":"selected"});
    work.request.packet["candidateContext"] =
        json!([{"candidateId":"one","path":"a.rs","evidence":"selected evidence"}]);
    work.request.packet["excerptCoverage"] = json!({"selectedPaths":["a.rs"],"omittedPaths":[{"path":"a.rs","reason":"unavailable"}],"aliasedPaths":[{"path":"unselected.rs","of":"a.rs"}]});
    work.request.packet["triggerEvidence"] = json!({"applicability":"unavailable","evidencePaths":["a.rs","unselected.rs"],"unavailablePaths":["unselected.rs"]});
    let original = work.request.clone();
    let projected = projection::packet(&original).unwrap().0;
    assert_eq!(projected["excerpts"], original.packet["excerpts"]);
    assert_eq!(
        projected["candidateContext"],
        original.packet["candidateContext"]
    );
    assert_eq!(projected["sourceSides"], json!({"a.rs":"base"}));
    assert_eq!(
        projected["triggerEvidence"]["evidencePaths"],
        json!(["a.rs"])
    );
    assert_eq!(projected["triggerEvidence"]["applicability"], "unavailable");
    assert_eq!(
        projected["triggerEvidence"]["unavailableOutsidePacket"],
        true
    );
    assert_eq!(
        projected["excerptCoverage"]["omittedPaths"],
        original.packet["excerptCoverage"]["omittedPaths"]
    );
    let projection_proof = projection::evidence(&original).unwrap();
    projection::validate(&original, &projection_proof).unwrap();
    let omitted_pointers = projection_proof["manifest"]["omittedPointers"]
        .as_array()
        .unwrap();
    for (index, (card, original_card)) in projected["lensPlan"]["patternCards"]
        .as_array()
        .unwrap()
        .iter()
        .zip(
            original.packet["lensPlan"]["patternCards"]
                .as_array()
                .unwrap(),
        )
        .enumerate()
    {
        for field in [
            "id",
            "applicability",
            "triggerEvidence",
            "requiredSourceTrace",
            "falsifier",
            "noEvidence",
        ] {
            assert_eq!(card[field], original_card[field]);
        }
        assert!(
            crate::native_providers::reasoning::pattern_cards::PATTERN_CARDS
                .iter()
                .any(|canonical| {
                    original_card["id"].as_str() == Some(canonical.id)
                        && original_card["version"].as_str() == Some(canonical.version)
                })
        );
        assert_eq!(
            original_card["ownerLens"],
            original.packet["lensPlan"]["lens"]
        );
        for field in ["version", "ownerLens"] {
            let pointer = format!("/lensPlan/patternCards/{index}/{field}");
            assert!(card.get(field).is_none(), "{pointer}");
            assert!(omitted_pointers.contains(&json!(pointer)), "{pointer}");
        }
        assert!(card.get("pairedCases").is_none());
    }
    let proof = json!({"schemaVersion":1,"kind":"legion-evidence-delivery","source":"host-transport",
        "receiptId":"delivery:one","requestId":original.request_id,"packetDigest":digest(&original.packet).unwrap(),
        "transportEncoding":projection::ENCODING,"projection":projection_proof,
        "physicalRequestBytes":12000,"physicalRequestDigest":format!("sha256:{}","a".repeat(64)),
        "host":{"physicalRequestBytes":12000,"physicalRequestDigest":format!("sha256:{}","a".repeat(64))},
        "complete":true,"truncated":false,"chunks":reasoning::delivery_chunk_manifest(&original).unwrap()});
    reasoning::validate_delivery_evidence(&original, &proof).unwrap();
    let mut other = work.clone();
    other.provider_id = "reasoning.architecture".into();
    other.request.provider_id = other.provider_id.clone();
    other.request.request_id = "architecture".into();
    other.request.packet["lensPlan"] =
        lens_plan::lens_plan_packet_value(&other.provider_id).unwrap();
    let works = [work.clone(), other];
    let batch = batch::initial_prompt(&works).unwrap().unwrap();
    for (row, item) in batch["lenses"].as_array().unwrap().iter().zip(&works) {
        assert_eq!(
            row["logicalReference"]["invocationDigest"],
            rightkit_evidence_contracts::canonical_digest(&item.request).unwrap()
        );
        let mut projected_request = item.request.clone();
        projected_request.packet = projection::packet(&item.request).unwrap().0;
        assert_ne!(
            row["logicalReference"]["invocationDigest"],
            rightkit_evidence_contracts::canonical_digest(&projected_request).unwrap()
        );
    }
    let mut shared_proof = proof.clone();
    shared_proof["transportEncoding"] = json!("shared-audit-packet-reference-v1");
    shared_proof["reconstructedPacketBytes"] = json!(
        rightkit_evidence_contracts::canonical_json_bytes(&projected)
            .unwrap()
            .len()
    );
    shared_proof["sharedContextDigest"] = batch["sharedContextDigest"].clone();
    shared_proof["reconstruction"] = json!({"sharedContext":batch["sharedContext"],"compactPacket":batch["lenses"][0]["packet"]});
    reasoning::validate_delivery_evidence(&original, &shared_proof).unwrap();
    shared_proof["reconstruction"]["sharedContext"]["excerpts"] = json!([]);
    assert!(reasoning::validate_delivery_evidence(&original, &shared_proof).is_err());
    for pointer in [
        "/projection/manifest/reference/invocationDigest",
        "/projection/manifest/reference/packetDigest",
        "/projection/manifest/omittedPointers",
        "/projection/packet/excerpts",
        "/projection/projectedPacketBytes",
        "/projection/logicalReconstructedPacketBytes",
        "/physicalRequestBytes",
        "/chunks",
    ] {
        let mut forged = proof.clone();
        *forged.pointer_mut(pointer).unwrap() = Value::Null;
        assert!(
            reasoning::validate_delivery_evidence(&original, &forged).is_err(),
            "{pointer}"
        );
    }
    assert_eq!(work.request, original);
}
#[test]
fn shared_estimate_and_runtime_builder_transport_common_source_once() {
    let marker = "UNIQUE_COMMON_SOURCE_LINE".repeat(1024);
    let works = vec![
        estimate_work("reasoning.naming", "naming", &marker),
        estimate_work("reasoning.correctness", "correctness", &marker),
    ];
    let prompt = batch::initial_prompt(&works).unwrap().unwrap();
    let shared = ingest::shared_seat_payload(&works).unwrap().unwrap();
    for (index, row) in prompt["lenses"].as_array().unwrap().iter().enumerate() {
        let mut transported = row.clone();
        let reference = transported
            .as_object_mut()
            .unwrap()
            .remove("logicalReference")
            .unwrap();
        assert_eq!(
            reference["invocationDigest"],
            rightkit_evidence_contracts::canonical_digest(&works[index].request).unwrap()
        );
        assert_eq!(
            reference,
            physical_invocation(&works[index].request).unwrap()["logicalReference"]
        );
        assert_eq!(transported, shared["lenses"][index]);
    }
    assert_eq!(prompt["sharedContext"], shared["sharedContext"]);
    assert_eq!(prompt.to_string().matches(marker.as_str()).count(), 1);
    assert!(shared_seat_supported(&works).unwrap());
    let physical = initial_seat_request_bytes(&works).unwrap();
    let split = works
        .iter()
        .map(|work| initial_seat_request_bytes(std::slice::from_ref(work)).unwrap())
        .sum::<u64>();
    assert!(physical < split);
    let sizes = InitialRequestSizer::default()
        .request_sizes(&works)
        .unwrap();
    assert_eq!(sizes.host_envelope_bytes, physical);
    assert_eq!(
        sizes.model_visible_input_bytes,
        model_visible_input_bytes(&prompt, SYSTEM, &action_schema()).unwrap()
    );
    for work in &works {
        let single = std::slice::from_ref(work);
        let prompt = review_prompt(&work.request, "sha256:fixture", None).unwrap();
        let sizes = InitialRequestSizer::default()
            .request_sizes(single)
            .unwrap();
        assert_eq!(
            sizes.model_visible_input_bytes,
            model_visible_input_bytes(&prompt, SYSTEM, &action_schema()).unwrap()
        );
        assert!(sizes.host_envelope_bytes > sizes.model_visible_input_bytes);
    }

    assert_eq!(
        physical,
        request_bytes(
            &rendered_request(
                &prompt,
                SYSTEM,
                &action_schema(),
                &model::test_largest_planning_execution(&works).unwrap()
            )
            .unwrap()
            .1
        )
        .unwrap()
    );
}
#[test]
fn shared_schema_once_preserves_packets_and_exact_transport_estimate() {
    let mut works = vec![
        estimate_work("reasoning.naming", "naming", "shared source"),
        estimate_work("reasoning.correctness", "correctness", "shared source"),
    ];
    for work in &mut works {
        let lens = lens_plan::lens_id_for_provider(&work.provider_id).unwrap();
        work.request.packet["reportSchemaBody"] = lens_schemas::lens_report_schema(lens).unwrap();
    }
    let originals: Vec<_> = works
        .iter()
        .map(|work| work.request.packet.clone())
        .collect();
    let prompt = batch::initial_prompt(&works).unwrap().unwrap();
    let shared = ingest::shared_seat_payload(&works).unwrap().unwrap();
    for (index, row) in prompt["lenses"].as_array().unwrap().iter().enumerate() {
        let mut transported = row.clone();
        let reference = transported
            .as_object_mut()
            .unwrap()
            .remove("logicalReference")
            .unwrap();
        assert_eq!(
            reference["invocationDigest"],
            rightkit_evidence_contracts::canonical_digest(&works[index].request).unwrap()
        );
        assert_eq!(
            reference,
            physical_invocation(&works[index].request).unwrap()["logicalReference"]
        );
        assert_eq!(transported, shared["lenses"][index]);
    }
    for (index, row) in prompt["lenses"].as_array().unwrap().iter().enumerate() {
        assert!(row.get("findingSchema").is_none());
        assert_eq!(row["findingSchemaRef"], "packet.reportSchemaBody");
        let mut reconstructed = row["packet"].clone();
        reconstructed["excerpts"] = prompt["sharedContext"]["excerpts"].clone();
        assert_eq!(reconstructed, originals[index]);
        assert_eq!(row["packetDigest"], digest(&originals[index]).unwrap());
        assert_eq!(works[index].request.packet, originals[index]);
        let schema = originals[index]["reportSchemaBody"].to_string();
        assert_eq!(prompt.to_string().matches(schema.as_str()).count(), 1);
    }
    assert_eq!(
        initial_seat_request_bytes(&works).unwrap(),
        request_bytes(
            &rendered_request(
                &prompt,
                SYSTEM,
                &action_schema(),
                &model::test_largest_planning_execution(&works).unwrap()
            )
            .unwrap()
            .1
        )
        .unwrap()
    );
    for work in &mut works {
        work.request
            .packet
            .as_object_mut()
            .unwrap()
            .remove("reportSchemaBody");
    }
    let legacy = ingest::shared_seat_payload(&works).unwrap().unwrap();
    for row in legacy["lenses"].as_array().unwrap() {
        assert!(row["findingSchema"].is_object());
        assert!(row.get("findingSchemaRef").is_none());
    }
}
#[test]
fn incompatible_or_oversized_shared_seats_charge_all_single_envelopes() {
    for content in [
        "different".to_owned(),
        "large".repeat(MAX_REQUEST_BYTES / 8),
    ] {
        let works = vec![
            estimate_work("reasoning.naming", "naming", &content),
            estimate_work(
                "reasoning.correctness",
                "correctness",
                if content == "different" {
                    "other"
                } else {
                    &content
                },
            ),
        ];
        assert!(!shared_seat_supported(&works).unwrap());
        assert!(batch::initial_prompt(&works).unwrap().is_none());
        let split = works
            .iter()
            .map(|work| initial_seat_request_bytes(std::slice::from_ref(work)).unwrap())
            .sum::<u64>();
        assert_eq!(initial_seat_request_bytes(&works).unwrap(), split);
    }
}
#[test]
fn model_cannot_combine_tool_and_final() {
    assert!(action(
        json!({"toolRequest":{"tool":"audit.read_file","arguments":{}},"finalResult":{}})
    )
    .is_err());
}
#[test]
fn compatible_native_schema_keeps_host_exactly_one_action_rule() {
    let schema = action_schema();
    for unsupported in ["oneOf", "allOf", "anyOf"] {
        assert!(schema.get(unsupported).is_none());
    }
    assert!(action(json!({})).is_err());
    assert!(action(json!({"toolRequest":null,"finalResult":null})).is_err());
    assert!(action(json!({"finalResult":{"ok":true}})).is_ok());
    assert!(action(json!({"toolRequest":{"tool":"audit.list_files","arguments":{}}})).is_ok());
}
#[test]
fn unknown_protocol_authority_rejected() {
    assert!(action(json!({"finalResult":{},"shell":"rm x"})).is_err());
}
#[test]
fn exact_render_accounts_schema_tools_and_replies() {
    let prompt = json!({"packet":{"source":"x"},"contextTools":[{"name":"audit.read_file"}],"conversation":[{"hostToolReply":{"rows":["y"]}}]});
    let frame = native::rendered_input(&prompt).unwrap();
    assert!(frame.contains("hostToolReply"));
    assert!(frame.contains("audit.read_file"));
}
#[test]
fn multi_round_context_clamps_to_remaining_physical_envelope() {
    // limit = ((20000 - 1500) - 1000) * 2 = 35000 model-visible bytes.
    let seat =
        json!({"seatId":"seat-envelope","perCallTokenAllowance":20000,"outputTokenLimit":1000});
    let limit = physical_input_limit(&seat).unwrap();
    assert_eq!(limit, 35_000);
    let schema = action_schema();
    let mut prompt =
        json!({"task":"initial packet","initialPacket":"p".repeat(2000),"conversation":[]});
    // Deterministic mock transport: the model asks for another source page
    // every round and the mock host answers with 20 x 300-byte rows.
    let request = json!({"toolRequest":{"tool":"audit.read_file","arguments":{"path":"a.rs"}}});
    let mut round = 0u64;
    let mut clamped = Vec::new();
    let error = loop {
        let before = prompt.clone();
        let result = extend_conversation(&mut prompt, SYSTEM, &schema, &seat, &request, |max| {
            let rows: Vec<Value> = (0..20)
                .map(|line| {
                    let line = round * 20 + line + 1;
                    json!({"path":"a.rs","side":"selected","source":{"startLine":line,"endLine":line,"text":"x".repeat(300)}})
                })
                .collect();
            tools::bounded_reply_within(
                json!({"snapshotKey":"s","tool":"audit.read_file","rows":rows,"truncated":false,"nextOffset":null,"gaps":[],"semanticCallGraph":false}),
                max,
            )
        });
        match result {
            Ok(()) => {
                assert!(model_visible_input_bytes(&prompt, SYSTEM, &schema).unwrap() <= limit);
                let reply = prompt["conversation"].as_array().unwrap().last().unwrap()
                    ["hostToolReply"]
                    .clone();
                if reply["envelopeTruncated"] == true {
                    clamped.push(reply);
                }
                round += 1;
                assert!(round < 20, "conversation must stop growing");
            }
            Err(error) => {
                assert_eq!(
                    prompt, before,
                    "a refused round leaves the conversation intact"
                );
                break error;
            }
        }
    };
    assert!(
        round >= 3,
        "several full rounds fit before the boundary: {round}"
    );
    assert!(
        !clamped.is_empty(),
        "the boundary round is clamped, not dropped"
    );
    for reply in &clamped {
        assert_eq!(
            reply["truncated"], true,
            "clamped coverage stays a visible gap"
        );
        assert!(reply["resumeStartLine"].as_u64().unwrap() > 1);
        assert!(reply["replyDigest"].is_string());
    }
    let message = error.to_string();
    assert!(message.contains("incomplete:context-call-limit"));
    assert!(message.contains("physical-envelope-exhausted"));
    assert!(!message.contains("budget-exhausted"));
    assert!(message.ends_with(":seat-envelope"));
}

#[test]
fn exhausted_envelope_refuses_before_any_tool_work() {
    let seat = json!({"seatId":"seat-full","perCallTokenAllowance":4000,"outputTokenLimit":1000});
    let schema = action_schema();
    // 4000-600=3400 planning tokens; minus 1000 output = 2400 tokens = 4800 bytes.
    assert_eq!(physical_input_limit(&seat), Some(4800));
    let mut prompt = json!({"initial":"i".repeat(4500),"conversation":[]});
    let request = json!({"toolRequest":{"tool":"audit.read_file","arguments":{"path":"a.rs"}}});
    let mut called = false;
    let error = extend_conversation(&mut prompt, SYSTEM, &schema, &seat, &request, |_| {
        called = true;
        json!({})
    })
    .unwrap_err();
    assert!(!called);
    assert!(error.to_string().contains("physical-envelope-exhausted"));
    assert_eq!(prompt["conversation"], json!([]));
}

#[test]
fn seat_without_frozen_allowance_is_not_clamped_here() {
    let seat = json!({"seatId":"seat-open"});
    assert_eq!(physical_input_limit(&seat), None);
    let mut prompt = json!({"conversation":[]});
    let mut asked = 0;
    extend_conversation(
        &mut prompt,
        SYSTEM,
        &action_schema(),
        &seat,
        &json!({}),
        |max| {
            asked = max;
            json!({"rows":[]})
        },
    )
    .unwrap();
    assert_eq!(asked, usize::MAX);
    assert_eq!(prompt["conversation"].as_array().unwrap().len(), 1);
}

#[test]
fn resumed_child_attempt_keeps_retry_when_parent_issues_new_reservation() {
    let child_seat = json!({"attempt":2,"reservationId":"child-ledger-reservation"});
    let call = BudgetCall {
        // Child reservations cannot authorize parent ledger spend.
        reservation_id: None,
        call_id: "parent-physical-call".into(),
        tier: "judgment".into(),
        rendered_request_bytes: 10,
        model_input_bytes: 10,
        output_token_limit: 10,
        retry: transport_is_retry(&child_seat),
    };
    assert!(call.retry);
    assert!(call.reservation_id.is_none());
    assert!(!transport_is_retry(&json!({"attempt":1})));
}

#[test]
fn schema_repair_uses_fresh_budget_without_changing_frozen_seat() {
    let seat = json!({"seatId":"frozen-seat","attempt":1,"outputTokenLimit":1024});
    let mut call = BudgetCall {
        reservation_id: Some("initial".into()),
        call_id: "fresh-repair".into(),
        tier: "judgment".into(),
        rendered_request_bytes: 128,
        model_input_bytes: 64,
        output_token_limit: 1024,
        retry: transport_is_retry(&seat),
    };
    apply_schema_repair_budget(&mut call, Some("failed-call"));
    assert!(call.reservation_id.is_none());
    assert!(call.retry);
    assert_eq!(call.output_token_limit, 1024);
    assert_eq!(seat["attempt"], 1);
    assert!(SeatCallHistory {
        calls: 1,
        repaired: false
    }
    .admit(2, true)
    .is_ok());
    assert!(SeatCallHistory {
        calls: 2,
        repaired: false
    }
    .admit(2, true)
    .is_err());
    assert!(SeatCallHistory {
        calls: 1,
        repaired: true
    }
    .admit(3, true)
    .is_err());
    let original = json!({"request":{"trusted":"original"},"conversation":[]});
    let repaired = repair_prompt(
        original.clone(),
        &native::SchemaRejection {
            keyword: "additionalProperties".into(),
            path: "".into(),
        },
    );
    assert_eq!(repaired["request"], original["request"]);
    assert_eq!(repaired["conversation"], original["conversation"]);
    assert_eq!(
        repaired["schemaRepair"]["validation"]["keyword"],
        "additionalProperties"
    );
    let execution = model::verifier_for_host("claude-code").unwrap();
    let (_, rendered) = rendered_request(&repaired, SYSTEM, &action_schema(), &execution).unwrap();
    assert!(rendered["controls"]
        .as_array()
        .unwrap()
        .contains(&json!("max-turns:1")));
}

#[test]
fn authenticated_call_history_preserves_cumulative_repair_cap_across_reload() {
    let fixture = JsonInputFixture::new();
    let run = &fixture.0;
    let epoch = ingest::create_epoch(run).unwrap();
    let snapshot = format!("sha256:{}", "1".repeat(64));
    let request = format!("sha256:{}", "2".repeat(64));
    persist(
        run,
        "plan.json",
        &json!({"epoch":{"digest":epoch},"reviewContext":{"snapshotKey":snapshot}}),
    )
    .unwrap();
    let receipt = |id: &str| json!({"schemaVersion":1,"kind":"legion-runtime-call","callId":id,"seatId":"seat","requestDigest":request,"snapshotKey":snapshot,"requestBytes":128,"authorization":{"authorized":true,"callId":id},"observation":{"physicalRequestDigest":request,"physicalRequestBytes":128,"schemaRejection":{"keyword":"additionalProperties","path":""}},"modelAction":{"kind":"unavailable"},"budget":{"status":"reconciled"}});
    let failed = receipt("failed");
    let failed = ingest::mint_runtime_call(run, &failed).unwrap();
    persist(&run.join("runtime-calls"), "failed.json", &failed).unwrap();
    let before = seat_call_history(run, "seat").unwrap();
    assert_eq!(before.calls, 1);
    assert!(!before.repaired);
    let mut repaired = receipt("repair");
    repaired["repairOfCallId"] = json!("failed");
    repaired["observation"]["schemaRejection"] = Value::Null;
    let repaired = ingest::mint_runtime_call(run, &repaired).unwrap();
    persist(&run.join("runtime-calls"), "repair.json", &repaired).unwrap();
    let after_restart = seat_call_history(run, "seat").unwrap();
    assert_eq!(after_restart.calls, 2);
    assert!(after_restart.repaired);
    assert!(after_restart.admit(3, true).is_err());
    assert!(after_restart.admit(2, false).is_err());
    // Usage may already be reconciled when interruption prevents the
    // authenticated repair receipt from reaching disk. The budget's
    // authorized call must not disappear from restarted seat accounting.
    fs::remove_file(run.join("runtime-calls/repair.json")).unwrap();
    persist(run, next::STATE_FILE, &json!({"reservations":{
        "initial":{"callId":"failed","transportAuthorized":true,"usage":{"inputTokens":9,"outputTokens":3}},
        "repair":{"callId":"seat:nonce:2","transportAuthorized":true,"usage":{"inputTokens":9,"outputTokens":3}}
    }})).unwrap();
    assert!(enforce_seat_call_receipts(run, run, "seat").is_err());
    let mut completed = receipt("seat:nonce:2");
    completed["repairOfCallId"] = json!("failed");
    completed["observation"]["schemaRejection"] = Value::Null;
    let completed = ingest::mint_runtime_call(run, &completed).unwrap();
    persist(&run.join("runtime-calls"), "completed.json", &completed).unwrap();
    assert!(enforce_seat_call_receipts(run, run, "seat").is_ok());
    let mut forged = completed;
    forged["repairOfCallId"] = json!("forged-link");
    persist(&run.join("runtime-calls"), "completed.json", &forged).unwrap();
    assert!(enforce_seat_call_receipts(run, run, "seat").is_err());
    let mut tampered = repaired;
    tampered["repairOfCallId"] = json!("other");
    persist(&run.join("runtime-calls"), "repair.json", &tampered).unwrap();
    assert!(seat_call_history(run, "seat").is_err());
}

#[test]
fn strict_mode_authenticates_sticky_policy_and_separates_fresh_verifier_on_resume() {
    let fixture = JsonInputFixture::new();
    let run = &fixture.0;
    let epoch = ingest::create_epoch(run).unwrap();
    let snapshot = format!("sha256:{}", "1".repeat(64));
    let request = format!("sha256:{}", "2".repeat(64));
    persist(
        run,
        "plan.json",
        &json!({"epoch":{"digest":epoch},"reviewContext":{"snapshotKey":snapshot}}),
    )
    .unwrap();
    let receipt = |id: &str, execution: model::ExecutionSelection| {
        json!({"schemaVersion":1,"kind":"legion-runtime-call","callId":id,
            "seatId":"seat","execution":execution,"strictNoRetry":true,
            "requestDigest":request,"snapshotKey":snapshot,"requestBytes":128,
            "authorization":{"authorized":true,"callId":id},
            "observation":{"physicalRequestDigest":request,"physicalRequestBytes":128,
                "sent":false,"processCreated":false,"error":"generation admitted; observation pending",
                "usage":null,"reportedApiEquivalentCostUsd":null,"invoiceChargeUsd":null},
            "modelAction":{"kind":"unavailable"},"budget":{"status":"reconciled"}})
    };
    let options = RuntimeOptions {
        strict_no_retry: true,
        max_calls_per_packet: 1,
        ..Default::default()
    };
    let seat = json!({"seatId":"seat","attempt":1});
    let author = receipt(
        "seat:author:1",
        model::author_for_host(["reasoning.security"], &options, "claude-code").unwrap(),
    );
    let author = ingest::mint_runtime_call(run, &author).unwrap();
    persist(&run.join("runtime-calls"), "author.json", &author).unwrap();
    let admitted = ingest::verify_runtime_call(run, &author).unwrap();
    assert!(admitted["observation"]["usage"].is_null());
    assert_eq!(admitted["observation"]["processCreated"], false);
    assert_eq!(admitted["observation"]["sent"], false);
    assert!(enforce_strict_policy(run, false).is_err());
    assert!(enforce_strict_policy(run, true).is_ok());
    let prior_author = strict_stage_history(run, "seat", "source-review").unwrap();
    assert!(admit_strict_call(&prior_author, &seat, "source-review", 1, false).is_err());
    let fresh_verifier = strict_stage_history(run, "seat", "finding-verification").unwrap();
    assert!(admit_strict_call(&fresh_verifier, &seat, "finding-verification", 1, false).is_ok());
    // Generic cumulative cap remains unchanged outside strict mode.
    assert!(seat_call_history(run, "seat")
        .unwrap()
        .admit(1, false)
        .is_err());

    let verifier = receipt(
        "seat:verifier:1",
        model::verifier_for_host("claude-code").unwrap(),
    );
    let verifier = ingest::mint_runtime_call(run, &verifier).unwrap();
    persist(&run.join("runtime-calls"), "verifier.json", &verifier).unwrap();
    let after_restart =
        strict_stage_history(run, "different-seat", "finding-verification").unwrap();
    assert!(admit_strict_call(&after_restart, &seat, "finding-verification", 1, false).is_err());
    let mut tampered = author.clone();
    tampered["message"]["evidence"]["strictNoRetry"] = json!(false);
    assert!(ingest::verify_runtime_call(run, &tampered).is_err());
    let mut tampered_stage = author;
    tampered_stage["message"]["evidence"]["execution"]["stage"] = json!("finding-verification");
    assert!(ingest::verify_runtime_call(run, &tampered_stage).is_err());
    let mut invalid_policy = verifier["message"]["evidence"].clone();
    invalid_policy["strictNoRetry"] = json!("true");
    assert!(ingest::mint_runtime_call(run, &invalid_policy).is_err());
    invalid_policy["strictNoRetry"] = json!(true);
    invalid_policy.as_object_mut().unwrap().remove("execution");
    assert!(ingest::mint_runtime_call(run, &invalid_policy).is_err());
}

#[test]
fn strict_mode_denies_repairs_context_gathering_and_reissued_leases() {
    let history = SeatCallHistory::default();
    let seat = json!({"seatId":"seat","attempt":1});
    assert!(admit_strict_call(&history, &seat, "source-review", 12, true).is_err());
    assert!(admit_strict_call(&history, &seat, "evidence-gathering", 12, false).is_err());
    let reissued = json!({"seatId":"seat","attempt":2});
    assert!(admit_strict_call(&history, &reissued, "source-review", 12, false).is_err());
    assert!(require_context_continuation(&RuntimeOptions {
        strict_no_retry: true,
        ..Default::default()
    })
    .is_err());
    assert!(require_context_continuation(&RuntimeOptions::default()).is_ok());
}
