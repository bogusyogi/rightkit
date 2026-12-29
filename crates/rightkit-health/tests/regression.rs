use std::collections::BTreeMap;

use rightkit_crypto::hmac_sha256;
use rightkit_health::{
    authorise, choose_route, decide, read_only_scopes, select, trend, urgent_care_guidance,
    vector_index, ActorId, AuthContext, Caller, ConnectAction, ConnectError, Credential, Denial,
    Destination, Direction, EgressSwitch, EgressTerms, EvidenceId, ExternalId, FlowError,
    HealthError, HmacSha256Scheme, HostedDeclaration, IndexQualification, Interval, IsoDate,
    LabResult, Link, LinkRequest, Lock, Meta, Namespace, PatientRef, PersonId, Provenance,
    ProviderId, ProviderRevoke, Purpose, Quantity, Refusal, Reminder, ReminderSpec, Reply,
    Retention, RetentionClass, RevokeAccess, RevokeFailed, RouteKind, RouteUse, Scope, Secret,
    SecretKind, SourceId, Status, Switches, Text, Vault, VaultRef, VaultUnavailable, Verb,
    Verification, Visibility, WebhookDelivery, GENERIC_BODY, GENERIC_TITLE, MAX_WEBHOOK_BYTES,
    MAX_WEBHOOK_SKEW_MS,
};

struct MapVault {
    entries: BTreeMap<VaultRef, Vec<u8>>,
    unavailable: bool,
}

impl Vault for MapVault {
    fn read(&self, reference: &VaultRef) -> Result<Secret, VaultUnavailable> {
        if self.unavailable {
            return Err(VaultUnavailable);
        }
        self.entries
            .get(reference)
            .cloned()
            .map(Secret::new)
            .ok_or(VaultUnavailable)
    }

    fn destroy(&self, _reference: &VaultRef) -> Result<(), VaultUnavailable> {
        if self.unavailable {
            Err(VaultUnavailable)
        } else {
            Ok(())
        }
    }
}

struct OkRevoke;

impl ProviderRevoke for OkRevoke {
    fn revoke_at_provider<V: Vault>(
        &self,
        _access: &RevokeAccess<'_, V>,
    ) -> Result<(), RevokeFailed> {
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn sign_webhook(secret: &[u8], timestamp_ms: i64, body: &[u8]) -> String {
    let mut msg = timestamp_ms.to_string().into_bytes();
    msg.push(b'.');
    msg.extend_from_slice(body);
    hex(&hmac_sha256(secret, &msg))
}

fn switches_on() -> Switches {
    Switches {
        health: true,
        money: false,
    }
}

fn make_ctx(caller: Caller, destination: Destination, operation: Verb) -> AuthContext {
    AuthContext {
        actor: ActorId::new("actor_01").expect("actor"),
        agent: None,
        caller,
        namespace: Namespace::new("ns_personal").expect("ns"),
        subject: PersonId::new("person_01").expect("person"),
        scopes: vec![Scope::LabResults, Scope::Medications, Scope::Observations],
        denied: Vec::new(),
        purpose: Purpose::new("review").expect("purpose"),
        operation,
        destination,
        consent_active: true,
        consent_revision: 3,
        grant_revision: 1,
        expires_at_ms: 2_000_000_000,
    }
}

struct LabSpec<'a> {
    person: &'a str,
    source: &'a str,
    rev: u64,
    date: &'a str,
    mantissa: i64,
    scale: u8,
    unit: &'a str,
    status: Status,
}

fn make_lab(spec: LabSpec<'_>) -> LabResult {
    LabResult {
        meta: Meta {
            namespace: Namespace::new("ns_personal").expect("ns"),
            person: PersonId::new(spec.person).expect("person"),
            scope: Scope::LabResults,
            source: SourceId::new(spec.source).expect("source"),
            source_revision: spec.rev,
            evidence: EvidenceId::new("ev_01").expect("ev"),
            effective: Interval {
                from: Some(IsoDate::new(spec.date).expect("date")),
                to: None,
            },
            status: spec.status,
            provenance: Provenance::DeviceOrLab,
            verification: Verification::SourceVerified,
            retention: Retention {
                class: RetentionClass::UntilErased,
                until: None,
                review_on: None,
            },
        },
        test: Text::new("HbA1c").expect("test"),
        value: Quantity::new(spec.mantissa, spec.scale).expect("qty"),
        unit: Text::new(spec.unit).expect("unit"),
        method: Text::new("HPLC").expect("method"),
        reference_range: Some(Text::new("4.0-5.6").expect("ref")),
        as_of: IsoDate::new(spec.date).expect("as_of"),
    }
}

#[test]
fn value_validation_and_redacted_debug_invariants() {
    assert_eq!(PersonId::new(""), Err(HealthError::BadId));
    assert_eq!(PersonId::new("UPPER"), Err(HealthError::BadId));
    assert_eq!(Text::new(""), Err(HealthError::BadText));
    assert_eq!(Text::new("line\nbreak"), Err(HealthError::BadText));
    assert_eq!(IsoDate::new("2025-02-29"), Err(HealthError::BadDate));
    assert!(IsoDate::new("2024-02-29").is_ok());
    assert_eq!(Quantity::new(10, 10), Err(HealthError::BadQuantity));

    let bad_interval = Interval {
        from: Some(IsoDate::new("2026-05-10").expect("from")),
        to: Some(IsoDate::new("2026-05-01").expect("to")),
    };
    assert_eq!(bad_interval.validate(), Err(HealthError::BadInterval));

    let bad_retention = Retention {
        class: RetentionClass::UntilDate,
        until: None,
        review_on: None,
    };
    assert_eq!(bad_retention.validate(), Err(HealthError::BadRetention));

    let pid = PersonId::new("person_secret_99").expect("pid");
    let txt = Text::new("Metformin 500mg").expect("txt");
    assert_eq!(format!("{pid:?}"), "PersonId(..)");
    assert_eq!(format!("{txt:?}"), "Text(..)");
    assert!(!format!("{pid:?}").contains("secret"));
    assert!(!format!("{txt:?}").contains("Metformin"));
}

#[test]
fn authorise_and_select_enforce_deny_wins_minimisation_and_subject_isolation() {
    let now = 1_000_000_000;
    let mut ctx = make_ctx(Caller::Human, Destination::OnDevice, Verb::ReadLabResults);

    assert_eq!(
        authorise(&ctx, Scope::LabResults, switches_on(), now),
        Ok(Visibility::Full)
    );
    assert_eq!(
        authorise(&ctx, Scope::LabResults, Switches::default(), now),
        Err(Denial::SwitchOff)
    );

    ctx.denied.push(Scope::LabResults);
    assert_eq!(
        authorise(&ctx, Scope::LabResults, switches_on(), now),
        Err(Denial::ScopeDenied)
    );
    assert_eq!(
        select::<LabResult>(&ctx, switches_on(), now, Vec::new()).unwrap_err(),
        HealthError::NotFound
    );

    let model_ctx = make_ctx(Caller::Model, Destination::ModelRoute, Verb::ReadLabResults);
    let own_active = make_lab(LabSpec {
        person: "person_01",
        source: "lab_1",
        rev: 1,
        date: "2026-01-10",
        mantissa: 54,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });
    let own_eie = make_lab(LabSpec {
        person: "person_01",
        source: "lab_1",
        rev: 2,
        date: "2026-01-11",
        mantissa: 99,
        scale: 1,
        unit: "%",
        status: Status::EnteredInError,
    });
    let other_person = make_lab(LabSpec {
        person: "person_02",
        source: "lab_1",
        rev: 1,
        date: "2026-01-10",
        mantissa: 61,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });

    let reply = select(
        &model_ctx,
        switches_on(),
        now,
        vec![own_active, own_eie, other_person],
    )
    .expect("model read succeeds as minimised");
    match reply {
        Reply::Minimised(facts) => {
            assert_eq!(facts.len(), 1);
            assert_eq!(facts[0].label.as_deref(), Some("HbA1c"));
            assert_eq!(facts[0].detail.as_deref(), Some("5.4 %"));
        }
        Reply::Full(_) => panic!("model caller must never receive full records"),
    }
}

#[test]
fn trend_computes_exact_delta_deduplicates_revisions_and_rejects_mixed_units() {
    let now = 1_000_000_000;
    let ctx = make_ctx(Caller::Human, Destination::OnDevice, Verb::ReadLabResults);
    let name = Text::new("hba1c").expect("case-insensitive match");

    let r1 = make_lab(LabSpec {
        person: "person_01",
        source: "lab_a",
        rev: 1,
        date: "2026-01-01",
        mantissa: 60,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });
    let r1_revised = make_lab(LabSpec {
        person: "person_01",
        source: "lab_a",
        rev: 2,
        date: "2026-01-01",
        mantissa: 58,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });
    let r2 = make_lab(LabSpec {
        person: "person_01",
        source: "lab_a",
        rev: 1,
        date: "2026-06-01",
        mantissa: 54,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });
    let r_eie = make_lab(LabSpec {
        person: "person_01",
        source: "lab_a",
        rev: 1,
        date: "2026-07-01",
        mantissa: 95,
        scale: 1,
        unit: "%",
        status: Status::EnteredInError,
    });

    let summary = trend(
        &ctx,
        switches_on(),
        now,
        &[r1, r1_revised, r2, r_eie],
        &name,
    )
    .expect("trend succeeds");
    assert_eq!(summary.count, 2);
    assert_eq!(summary.first.to_decimal_string(), "5.8");
    assert_eq!(summary.last.to_decimal_string(), "5.4");
    assert_eq!(summary.change.to_decimal_string(), "-0.4");
    assert_eq!(summary.direction, Direction::Falling);

    let wrong_unit = make_lab(LabSpec {
        person: "person_01",
        source: "lab_b",
        rev: 1,
        date: "2026-08-01",
        mantissa: 38,
        scale: 0,
        unit: "mmol/mol",
        status: Status::Active,
    });
    let r_keep = make_lab(LabSpec {
        person: "person_01",
        source: "lab_a",
        rev: 1,
        date: "2026-01-01",
        mantissa: 58,
        scale: 1,
        unit: "%",
        status: Status::Active,
    });
    assert_eq!(
        trend(
            &ctx,
            switches_on(),
            now,
            &[r_keep.clone(), wrong_unit],
            &name
        ),
        Err(FlowError::UnitMismatch)
    );
    assert_eq!(
        trend(&ctx, switches_on(), now, &[r_keep], &name),
        Err(FlowError::TooFewPoints)
    );
}

#[test]
fn egress_gate_and_locked_reminder_privacy_invariants() {
    let now = 1_000_000_000;
    let ctx = make_ctx(Caller::Human, Destination::OnDevice, Verb::ReadMedications);

    assert_eq!(
        decide(
            &ctx,
            &EgressSwitch::off(),
            RouteKind::Local,
            RouteUse::Completion
        ),
        Ok(())
    );
    assert_eq!(
        decide(
            &ctx,
            &EgressSwitch::off(),
            RouteKind::Cloud,
            RouteUse::Completion
        ),
        Err(Refusal::SwitchOff)
    );
    assert_eq!(
        decide(
            &ctx,
            &EgressSwitch::off(),
            RouteKind::Local,
            RouteUse::Embedding
        ),
        Err(Refusal::SwitchOff)
    );
    assert_eq!(
        choose_route(&ctx, &EgressSwitch::off(), false, RouteUse::Completion),
        Err(Refusal::NoLocalModel)
    );

    let no_train_missing = EgressSwitch::on(EgressTerms {
        processor: Text::new("cloud_proc").expect("proc"),
        region: Text::new("eu").expect("region"),
        retention_days: 0,
        no_training: false,
        consent_revision: 3,
    });
    assert_eq!(
        decide(
            &ctx,
            &no_train_missing,
            RouteKind::Cloud,
            RouteUse::Completion
        ),
        Err(Refusal::NoTrainingTermMissing)
    );

    let stale_consent = EgressSwitch::on(EgressTerms {
        processor: Text::new("cloud_proc").expect("proc"),
        region: Text::new("eu").expect("region"),
        retention_days: 0,
        no_training: true,
        consent_revision: 2,
    });
    assert_eq!(
        decide(&ctx, &stale_consent, RouteKind::Cloud, RouteUse::Completion),
        Err(Refusal::ConsentChanged)
    );

    assert_eq!(
        vector_index(IndexQualification {
            erasure_qualified: true,
            encryption_qualified: false,
        }),
        Err(Refusal::IndexNotQualified)
    );
    assert_eq!(
        vector_index(IndexQualification {
            erasure_qualified: true,
            encryption_qualified: true,
        }),
        Ok(())
    );

    let reminder = Reminder::create(
        &ctx,
        switches_on(),
        now,
        ReminderSpec {
            responsible: PersonId::new("person_01").expect("resp"),
            about: SourceId::new("src_med_1").expect("about"),
            label: Text::new("Lisinopril 10mg").expect("label"),
            schedule: Text::new("Daily 08:00").expect("schedule"),
            next_due: IsoDate::new("2026-12-01").expect("due"),
        },
    )
    .expect("create reminder");

    let locked = reminder.payload(Lock::Locked);
    assert_eq!(locked.title, GENERIC_TITLE);
    assert_eq!(locked.body, GENERIC_BODY);
    assert!(!locked.body.contains("Lisinopril"));

    let unlocked = reminder.payload(Lock::Unlocked);
    assert!(unlocked.body.contains("Lisinopril 10mg"));
    assert!(!urgent_care_guidance().text.is_empty());
}

#[test]
fn smart_scopes_and_webhook_verification_enforce_read_only_freshness_and_hmac() {
    assert!(ConnectAction::model_tools().is_empty());
    assert_eq!(
        read_only_scopes(&["patient/Observation.write".into()]),
        Err(ConnectError::ProductRefused)
    );
    assert_eq!(
        read_only_scopes(&["patient/Patient.read".into()]),
        Err(ConnectError::ProductRefused)
    );
    assert_eq!(
        read_only_scopes(&["user/Observation.read".into()]),
        Err(ConnectError::ProductRefused)
    );
    let scopes = read_only_scopes(&["launch/patient".into(), "patient/Observation.rs".into()])
        .expect("read-only SMART scopes");
    assert!(scopes.contains(&Scope::Observations));
    assert!(scopes.contains(&Scope::LabResults));

    let now = 1_700_000_000_000i64;
    let ctx = AuthContext {
        expires_at_ms: now + 60_000,
        ..make_ctx(Caller::Human, Destination::OnDevice, Verb::ReadLabResults)
    };
    let secret_ref = VaultRef::new("vault_wh_01").expect("vault ref");
    let link = Link::connect(
        &ctx,
        switches_on(),
        now,
        LinkRequest {
            source: SourceId::new("fhir_clinic_1").expect("src"),
            provider: ProviderId::new("epic_sandbox").expect("prov"),
            requested: vec!["patient/Observation.read".into()],
            patient: PatientRef {
                issuer: ExternalId::new("https://fhir.example").expect("iss"),
                patient: ExternalId::new("pat-42").expect("pat"),
            },
            credentials: vec![Credential {
                reference: secret_ref.clone(),
                kind: SecretKind::WebhookSigningSecret,
            }],
            hosted: HostedDeclaration::NoneHeld,
        },
    )
    .expect("connect link");

    let secret_bytes = b"health-webhook-secret-key".to_vec();
    let mut entries = BTreeMap::new();
    entries.insert(secret_ref, secret_bytes.clone());
    let vault = MapVault {
        entries,
        unavailable: false,
    };

    let body = br#"{"event":"sync_ready"}"#;
    let sig_hex = sign_webhook(&secret_bytes, now, body);
    let prefixed = format!("sha256={sig_hex}");

    let verified_plain = link
        .verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body,
                signature: &sig_hex,
            },
            now,
        )
        .expect("valid plain hex signature");
    let verified_prefixed = link
        .verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body,
                signature: &prefixed,
            },
            now,
        )
        .expect("valid sha256= prefixed signature");
    assert_eq!(verified_plain.delivery_key, verified_prefixed.delivery_key);
    assert_eq!(verified_plain.delivery_key.len(), 64);

    // Bad signature, stale timestamp, oversize body, unavailable vault, and revoked link.
    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body: b"tampered",
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );
    let stale_ts = now - MAX_WEBHOOK_SKEW_MS - 1;
    let stale_sig = sign_webhook(&secret_bytes, stale_ts, body);
    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: stale_ts,
                body,
                signature: &stale_sig,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );
    let huge = vec![b'a'; MAX_WEBHOOK_BYTES + 1];
    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body: &huge,
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );

    let down_vault = MapVault {
        entries: BTreeMap::new(),
        unavailable: true,
    };
    assert_eq!(
        link.verify_webhook(
            &down_vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body,
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::VaultUnavailable)
    );

    let disconnected = link
        .disconnect(&ctx, switches_on(), now, &vault, &OkRevoke)
        .expect("disconnect");
    assert_eq!(
        disconnected.link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body,
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );
}
