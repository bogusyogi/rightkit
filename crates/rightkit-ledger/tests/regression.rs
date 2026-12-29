use std::collections::BTreeMap;

use rightkit_crypto::hmac_sha256;
use rightkit_ledger::{
    authorise, budget_variance, cash_flow, read_only_scopes, select, stage_csv, AccountHandle,
    ActorId, AmountColumns, AuthContext, Book, Budget, Caller, ConnectAction, ConnectError,
    Credential, CsvLayout, Currency, DateFormat, DecimalMark, Denial, Destination, EvidenceId,
    FlowError, Held, HmacSha256Scheme, HostedDeclaration, ImportParams, Interval, IsoDate,
    LedgerError, Link, LinkRequest, Meta, Money, Namespace, Ownership, PersonId, Provenance,
    ProviderId, ProviderRevoke, Purpose, Reply, Retention, RetentionClass, RevokeAccess,
    RevokeFailed, Scope, Secret, SecretKind, SourceDisposition, SourceId, Status, Switches, Text,
    Transaction, Vault, VaultRef, VaultUnavailable, Verb, Verification, Visibility,
    WebhookDelivery, MAX_WEBHOOK_BYTES, MAX_WEBHOOK_SKEW_MS,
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
        health: false,
        money: true,
    }
}

fn make_ctx(
    caller: Caller,
    destination: Destination,
    operation: Verb,
    books: Vec<Book>,
) -> AuthContext {
    AuthContext {
        actor: ActorId::new("actor_01").expect("actor"),
        agent: None,
        caller,
        namespace: Namespace::new("ns_finance").expect("ns"),
        subject: PersonId::new("person_01").expect("person"),
        scopes: vec![Scope::Transactions, Scope::Accounts, Scope::Budgets],
        books,
        denied: Vec::new(),
        purpose: Purpose::new("review").expect("purpose"),
        operation,
        destination,
        consent_active: true,
        consent_revision: 1,
        grant_revision: 1,
        expires_at_ms: 2_000_000_000_000,
    }
}

fn make_tx(
    person: &str,
    book: Book,
    posted_on: &str,
    minor: i64,
    currency: &str,
    status: Status,
) -> Transaction {
    Transaction {
        meta: Meta {
            namespace: Namespace::new("ns_finance").expect("ns"),
            person: PersonId::new(person).expect("person"),
            scope: Scope::Transactions,
            book,
            source: SourceId::new("bank_csv_1").expect("src"),
            source_revision: 1,
            evidence: EvidenceId::new("ev_01").expect("ev"),
            effective: Interval {
                from: Some(IsoDate::new(posted_on).expect("from")),
                to: None,
            },
            status,
            provenance: Provenance::InstitutionDocument,
            verification: Verification::SourceVerified,
            retention: Retention {
                class: RetentionClass::UntilErased,
                until: None,
                review_on: None,
            },
        },
        account: AccountHandle::new("acct-main-01").expect("handle"),
        amount: Money::new(minor, Currency::new(currency).expect("cur")),
        posted_on: IsoDate::new(posted_on).expect("posted"),
        merchant: Some(Text::new("Grocery Co").expect("merchant")),
        category: Some(Text::new("groceries").expect("cat")),
        as_of: IsoDate::new(posted_on).expect("as_of"),
    }
}

#[test]
fn currency_money_handle_and_interval_invariants() {
    assert_eq!(Currency::new("usd"), Err(LedgerError::BadCurrency));
    assert_eq!(Currency::new("US"), Err(LedgerError::BadCurrency));
    let usd = Currency::new("USD").expect("USD");
    let eur = Currency::new("EUR").expect("EUR");

    let a = Money::new(1050, usd);
    let b = Money::new(-250, usd);
    assert_eq!(a.checked_add(b), Some(Money::new(800, usd)));
    assert_eq!(a.checked_sub(b), Some(Money::new(1300, usd)));
    assert_eq!(a.checked_add(Money::new(100, eur)), None);
    assert_eq!(
        Money::new(i64::MAX, usd).checked_add(Money::new(1, usd)),
        None
    );
    assert_eq!(a.to_minor_string(), "1050 USD");
    assert_eq!(format!("{a:?}"), "Money(..)");

    // AccountHandle rejects bare numeric account numbers and short strings.
    assert_eq!(
        AccountHandle::new("1234567890"),
        Err(LedgerError::BadHandle)
    );
    assert_eq!(AccountHandle::new("short1a"), Err(LedgerError::BadHandle));
    assert!(AccountHandle::new("acct-001234").is_ok());

    let bad_interval = Interval {
        from: Some(IsoDate::new("2026-10-10").expect("from")),
        to: Some(IsoDate::new("2026-10-09").expect("to")),
    };
    assert_eq!(bad_interval.validate(), Err(LedgerError::BadInterval));
}

#[test]
fn book_isolation_cash_flow_and_budget_variance_invariants() {
    let now = 1_700_000_000_000i64;
    let personal_ctx = make_ctx(
        Caller::Human,
        Destination::OnDevice,
        Verb::ReadTransactions,
        vec![Book::Personal],
    );
    assert_eq!(
        authorise(&personal_ctx, Scope::Transactions, Switches::default(), now),
        Err(Denial::SwitchOff)
    );

    let txs = vec![
        make_tx(
            "person_01",
            Book::Personal,
            "2026-03-01",
            50_000,
            "USD",
            Status::Active,
        ),
        make_tx(
            "person_01",
            Book::Personal,
            "2026-03-05",
            -12_550,
            "USD",
            Status::Active,
        ),
        make_tx(
            "person_01",
            Book::Personal,
            "2026-03-10",
            -5_000,
            "EUR",
            Status::Active,
        ),
        make_tx(
            "person_01",
            Book::Business,
            "2026-03-05",
            99_999,
            "USD",
            Status::Active,
        ),
        make_tx(
            "person_01",
            Book::Personal,
            "2026-03-06",
            -80_000,
            "USD",
            Status::EnteredInError,
        ),
        make_tx(
            "person_02",
            Book::Personal,
            "2026-03-05",
            40_000,
            "USD",
            Status::Active,
        ),
    ];

    let from = IsoDate::new("2026-03-01").expect("from");
    let to = IsoDate::new("2026-03-31").expect("to");
    assert_eq!(
        cash_flow(&personal_ctx, switches_on(), now, &txs, &to, &from),
        Err(FlowError::BadWindow)
    );

    let flow = cash_flow(&personal_ctx, switches_on(), now, &txs, &from, &to).expect("cash flow");
    assert_eq!(flow.coverage.records, 3);
    let usd = Currency::new("USD").expect("USD");
    let eur = Currency::new("EUR").expect("EUR");
    assert_eq!(
        flow.inflow
            .iter()
            .find(|t| t.currency == usd)
            .map(|t| t.minor),
        Some(50_000)
    );
    assert_eq!(
        flow.outflow
            .iter()
            .find(|t| t.currency == usd)
            .map(|t| t.minor),
        Some(-12_550)
    );
    assert_eq!(
        flow.net.iter().find(|t| t.currency == usd).map(|t| t.minor),
        Some(37_450)
    );
    assert_eq!(
        flow.net.iter().find(|t| t.currency == eur).map(|t| t.minor),
        Some(-5_000)
    );

    let model_ctx = make_ctx(
        Caller::Model,
        Destination::ModelRoute,
        Verb::ReadTransactions,
        vec![Book::Personal],
    );
    let reply = select(&model_ctx, switches_on(), now, txs).expect("model select");
    match reply {
        Reply::Minimised(facts) => assert_eq!(facts.len(), 3),
        Reply::Full(_) => panic!("model caller must receive minimised facts only"),
    }

    let budget_ctx = make_ctx(
        Caller::Human,
        Destination::OnDevice,
        Verb::ReadBudgets,
        vec![Book::Personal],
    );
    let budgets = vec![Budget {
        meta: Meta {
            namespace: Namespace::new("ns_finance").expect("ns"),
            person: PersonId::new("person_01").expect("person"),
            scope: Scope::Budgets,
            book: Book::Personal,
            source: SourceId::new("manual_1").expect("src"),
            source_revision: 1,
            evidence: EvidenceId::new("ev_02").expect("ev"),
            effective: Interval {
                from: None,
                to: None,
            },
            status: Status::Active,
            provenance: Provenance::PersonReported,
            verification: Verification::PersonConfirmed,
            retention: Retention {
                class: RetentionClass::UntilErased,
                until: None,
                review_on: None,
            },
        },
        label: Text::new("Groceries").expect("label"),
        limit: Money::new(50_000, usd),
        spent: Some(Money::new(62_000, usd)),
        as_of: IsoDate::new("2026-03-15").expect("as_of"),
    }];
    let report =
        budget_variance(&budget_ctx, switches_on(), now, &budgets).expect("budget variance");
    assert_eq!(report.lines.len(), 1);
    assert_eq!(report.lines[0].remaining, Some(Money::new(-12_000, usd)));
}

#[test]
fn csv_staging_and_publish_replaces_pending_and_skips_duplicates() {
    let now = 1_700_000_000_000i64;
    let ctx = make_ctx(
        Caller::Human,
        Destination::OnDevice,
        Verb::ReadTransactions,
        vec![Book::Personal],
    );
    let layout = CsvLayout {
        delimiter: ',',
        has_header: true,
        date: 0,
        description: 1,
        amount: AmountColumns::Signed(2),
        status: Some(3),
        external_id: None,
        date_format: DateFormat::Iso,
        decimal: DecimalMark::Dot,
    };
    let params = ImportParams {
        book: Book::Personal,
        currency: Currency::new("USD").expect("USD"),
        minor_digits: 2,
        account: Some(AccountHandle::new("acct-checking-1").expect("handle")),
        source: SourceId::new("stmt_csv_1").expect("src"),
        source_revision: 1,
        evidence: EvidenceId::new("ev_stmt_1").expect("ev"),
        imported_on: IsoDate::new("2026-04-10").expect("imported_on"),
        retention: Retention {
            class: RetentionClass::UntilErased,
            until: None,
            review_on: None,
        },
        ownership: Ownership::Sole,
        source_file: SourceDisposition::DeleteAfterPublish,
    };

    let csv_pending = "date,desc,amount,status\n2026-04-01,Coffee Shop,-4.50,pending\n";
    let staged_1 = stage_csv(&ctx, switches_on(), now, csv_pending, &layout, &params)
        .expect("stage pending csv");
    assert_eq!(staged_1.len(), 1);
    let pub_1 = staged_1.publish(&Held::default()).expect("publish pending");
    assert!(pub_1.insert.is_empty(), "pending entries must not post");
    assert_eq!(pub_1.pending.len(), 1);

    // Three days later the charge posts: replaces the pending entry.
    let held_after_1 = Held {
        posted: Vec::new(),
        pending: pub_1.pending,
    };
    let csv_posted = "date,desc,amount,status\n2026-04-04,Coffee Shop,-4.50,posted\n";
    let staged_2 = stage_csv(&ctx, switches_on(), now, csv_posted, &layout, &params)
        .expect("stage posted csv");
    let pub_2 = staged_2.publish(&held_after_1).expect("publish posted");
    assert_eq!(pub_2.insert.len(), 1);
    assert_eq!(pub_2.insert[0].transaction.amount.minor, -450);
    assert_eq!(pub_2.replaced_pending.len(), 1);

    // Re-importing the exact same posted CSV produces zero duplicates.
    let held_after_2 = Held {
        posted: pub_2.insert.iter().map(|p| p.key.clone()).collect(),
        pending: Vec::new(),
    };
    let staged_3 = stage_csv(&ctx, switches_on(), now, csv_posted, &layout, &params)
        .expect("stage duplicate csv");
    let pub_3 = staged_3.publish(&held_after_2).expect("publish duplicate");
    assert!(pub_3.insert.is_empty());
    assert_eq!(pub_3.duplicates_skipped, 1);

    // Over-precise fractional amount (3 decimals for USD 2 minor digits) is refused without rounding.
    let bad_precision = "date,desc,amount,status\n2026-04-05,Coffee,-4.505,posted\n";
    assert_eq!(
        stage_csv(&ctx, switches_on(), now, bad_precision, &layout, &params),
        Err(FlowError::BadRow(2))
    );
}

#[test]
fn ledger_webhook_verification_via_shared_health_source_file_enforces_all_checks() {
    // Regression for accc3b6c64: ledger compiles webhook verification from rightkit-health/src/webhook.rs
    // against ledger's own types while keeping zero shared types between health and ledger.
    assert!(ConnectAction::model_tools().is_empty());
    assert_eq!(
        read_only_scopes(&["payment_initiation".into()]),
        Err(ConnectError::ProductRefused)
    );
    assert_eq!(
        read_only_scopes(&["transfer".into()]),
        Err(ConnectError::ProductRefused)
    );
    let scopes = read_only_scopes(&["Accounts".into(), "Transactions".into()])
        .expect("read-only bank scopes");
    assert_eq!(scopes, vec![Scope::Accounts, Scope::Transactions]);

    let now = 1_700_000_000_000i64;
    let ctx = make_ctx(
        Caller::Human,
        Destination::OnDevice,
        Verb::ReadTransactions,
        vec![Book::Personal],
    );
    let secret_ref = VaultRef::new("vault_ledger_wh").expect("vault ref");
    let link = Link::connect(
        &ctx,
        switches_on(),
        now,
        LinkRequest {
            source: SourceId::new("bank_feed_1").expect("src"),
            provider: ProviderId::new("plaid_like").expect("prov"),
            requested: vec!["accounts".into(), "transactions".into()],
            book: Book::Personal,
            accounts: vec![AccountHandle::new("acct-checking-1").expect("acct")],
            credentials: vec![Credential {
                reference: secret_ref.clone(),
                kind: SecretKind::WebhookSigningSecret,
            }],
            hosted: HostedDeclaration::NoneHeld,
        },
    )
    .expect("connect ledger link");

    let secret_bytes = b"ledger-webhook-signing-key".to_vec();
    let mut entries = BTreeMap::new();
    entries.insert(secret_ref, secret_bytes.clone());
    let vault = MapVault {
        entries,
        unavailable: false,
    };

    let body = br#"{"webhook_type":"TRANSACTIONS","webhook_code":"SYNC_UPDATES_AVAILABLE"}"#;
    let sig_hex = sign_webhook(&secret_bytes, now, body);
    let sig_prefixed = format!("sha256={sig_hex}");

    let ok_1 = link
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
        .expect("plain hex signature verifies");
    let ok_2 = link
        .verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body,
                signature: &sig_prefixed,
            },
            now,
        )
        .expect("sha256= signature verifies");
    assert_eq!(ok_1.delivery_key, ok_2.delivery_key);
    assert_eq!(ok_1.delivery_key.len(), 64);

    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body: b"altered",
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );

    let future_ts = now + MAX_WEBHOOK_SKEW_MS + 1;
    let future_sig = sign_webhook(&secret_bytes, future_ts, body);
    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: future_ts,
                body,
                signature: &future_sig,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );

    let oversize = vec![b'x'; MAX_WEBHOOK_BYTES + 1];
    assert_eq!(
        link.verify_webhook(
            &vault,
            &HmacSha256Scheme,
            &WebhookDelivery {
                timestamp_ms: now,
                body: &oversize,
                signature: &sig_hex,
            },
            now,
        ),
        Err(ConnectError::BadSignature)
    );

    let down = MapVault {
        entries: BTreeMap::new(),
        unavailable: true,
    };
    assert_eq!(
        link.verify_webhook(
            &down,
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
        .expect("disconnect ledger link");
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
