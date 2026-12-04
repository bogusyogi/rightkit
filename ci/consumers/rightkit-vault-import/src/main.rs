// rightkit-vault-import 0.1.0 consumed by exact registry pin, outside the workspace.
//
// Proves the public API offline on synthetic exports (fixtures/, invented data only): NordPass CSV, 1Password CSV and 1PUX
// (the zip is built here from fixtures/onepassword.export.data.json), Bitwarden JSON and CSV, KeePass 2.x XML and FIDO
// Credential Exchange JSON. For each: the counts per type (and that they reconcile), the item mapping into the vault's item
// shape, that every source field with no place appears under `unmapped`, the flags, duplicates, rejections and passkeys to
// register again. Then: the report JSON of every format holds no fixture secret (and no secret token from any fixture, history
// values and rejected rows included); the bounds (size, items, field length, zip entry size and count) and the errors that name
// a line, with no source content in the message; the refusals (KDBX, encrypted Bitwarden, inner-protected KeePass XML, a DOCTYPE);
// a save of every imported draft into a real vault in a temporary directory; the sealed export (round trip, wrong passphrase,
// altered header and ciphertext, no plaintext in the file) and the explicit plaintext CSV.
// Does not prove: the formats against the real applications' exports, KDBX, attachments, or the export format against a review.
// State: one vault file under the OS temporary directory, removed at the end. No network, no process, no user data.
use std::collections::BTreeMap;
use std::io::Write;

use rightkit_password_vault::{KdfParams, Vault};
use rightkit_vault_import::{
    collect_from_vault, export_encrypted, import, import_encrypted_export,
    plaintext_csv_for_migration, read_input_file, Error, ImportBatch, ImportReport, ImportedItem,
    ItemKind, Limits, PlaintextAck, SourceFormat,
};

const NORDPASS: &[u8] = include_bytes!("../fixtures/nordpass.csv");
const ONEPASSWORD_CSV: &[u8] = include_bytes!("../fixtures/onepassword.csv");
const ONEPASSWORD_DATA: &[u8] = include_bytes!("../fixtures/onepassword.export.data.json");
const BITWARDEN_JSON: &[u8] = include_bytes!("../fixtures/bitwarden.json");
const BITWARDEN_CSV: &[u8] = include_bytes!("../fixtures/bitwarden.csv");
const KEEPASS_XML: &[u8] = include_bytes!("../fixtures/keepass.xml");
const CXF_JSON: &[u8] = include_bytes!("../fixtures/cxf.json");

const ALL_FIXTURES: [&[u8]; 7] = [
    NORDPASS,
    ONEPASSWORD_CSV,
    ONEPASSWORD_DATA,
    BITWARDEN_JSON,
    BITWARDEN_CSV,
    KEEPASS_XML,
    CXF_JSON,
];

/// Every synthetic secret in the fixtures starts with one of these (the other card numbers are checked per item, below).
/// None of them may appear in any report.
const SECRET_PREFIXES: [&str; 38] = [
    "NPpw-",
    "NPcvc-",
    "NPpin-",
    "NPnote-",
    "OPpw-",
    "OPnote-",
    "OPTOTPSEED-",
    "PXpw-",
    "PXnote-",
    "PXrecovery-",
    "PXcvv-",
    "PXold-",
    "PXTOTPSEED-",
    "BWpw-",
    "BWnote-",
    "BWhidden-",
    "BWkey-",
    "BWssh-",
    "BWssn-",
    "BWcvv-",
    "BWTOTP-",
    "BWCpw-",
    "BWCnote-",
    "BWChidden-",
    "BWCTOTP-",
    "KPpw-",
    "KPnote-",
    "KPrecovery-",
    "KPold-",
    "KPTOTPSEED-",
    "CXFpw-",
    "CXFnote-",
    "CXFpin-",
    "CXFkey-",
    "CXFcvv-",
    "CXFTOTP-",
    "CXFwifi-",
    "4111111",
];

fn must<T>(r: Result<T, Error>, what: &str) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{what}: {e}"),
    }
}

fn err_of<T>(r: Result<T, Error>, what: &str) -> Error {
    match r {
        Ok(_) => panic!("{what}: expected an error"),
        Err(e) => e,
    }
}

fn item<'a>(batch: &'a ImportBatch, title: &str) -> &'a ImportedItem {
    match batch.items.iter().find(|i| i.title == title) {
        Some(i) => i,
        None => panic!("no imported item titled {title}"),
    }
}

fn secret(item: &ImportedItem, name: &str) -> String {
    match item.secrets.get(name) {
        Some(s) => s.expose().to_string(),
        None => panic!("{}: no secret `{name}`", item.title),
    }
}

fn field<'a>(item: &'a ImportedItem, name: &str) -> &'a str {
    match item.fields.get(name) {
        Some(s) => s.as_str(),
        None => panic!("{}: no field `{name}`", item.title),
    }
}

fn counts(report: &ImportReport, ty: &str) -> (usize, usize, usize, usize, usize) {
    match report.counts.get(ty) {
        Some(c) => (
            c.rows,
            c.imported,
            c.rejected,
            c.merged_duplicates,
            c.register_again,
        ),
        None => panic!("no counts for {ty}"),
    }
}

fn unmapped_of(report: &ImportReport, title: &str) -> Vec<String> {
    report
        .unmapped
        .iter()
        .filter(|u| u.item.title == title)
        .flat_map(|u| u.fields.clone())
        .collect()
}

fn flags_of(report: &ImportReport, title: &str) -> Vec<String> {
    report
        .flagged
        .iter()
        .filter(|f| f.item.title == title)
        .flat_map(|f| f.flags.clone())
        .collect()
}

fn pw_flag(report: &ImportReport, title: &str) -> Option<(bool, bool)> {
    report
        .password_flags
        .iter()
        .find(|p| p.item.title == title)
        .map(|p| (p.weak, p.reused))
}

fn folders(report: &ImportReport) -> BTreeMap<String, usize> {
    report.folders.clone()
}

/// Secret tokens of the fixtures: runs of letters, digits, `-` and `_` that start with a known prefix.
fn secret_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .filter(|t| SECRET_PREFIXES.iter().any(|p| t.starts_with(p)))
        .map(str::to_string)
        .collect()
}

fn assert_report_clean(report: &ImportReport, label: &str) {
    assert!(report.totals_reconcile, "{label}: totals must reconcile");
    let json = must(report.to_json(), "report json");
    for fixture in ALL_FIXTURES {
        let text = String::from_utf8_lossy(fixture);
        for token in secret_tokens(&text) {
            assert!(
                !json.contains(&token),
                "{label}: the report holds a fixture secret ({} chars)",
                token.len()
            );
        }
    }
}

fn assert_batch_secrets_absent(batch: &ImportBatch, label: &str) {
    let json = must(batch.report.to_json(), "report json");
    let mut seen = 0usize;
    for i in &batch.items {
        for (name, value) in &i.secrets {
            if value.len() >= 8 {
                seen += 1;
                assert!(
                    !json.contains(value.expose()),
                    "{label}: report holds the secret `{name}` of an item"
                );
            }
        }
        let debug = format!("{i:?}");
        for value in i.secrets.values() {
            if value.len() >= 8 {
                assert!(
                    !debug.contains(value.expose()),
                    "{label}: Debug of an item shows a secret"
                );
            }
        }
    }
    assert!(seen > 0, "{label}: the check saw no secrets");
}

fn make_pux(data: &[u8], extra_entries: bool) -> Vec<u8> {
    let opts = || {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
    };
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    if extra_entries {
        must_zip(w.start_file("export.attributes", opts()));
        must_io(w.write_all(b"{\"version\":3}"));
    }
    must_zip(w.start_file("export.data", opts()));
    must_io(w.write_all(data));
    if extra_entries {
        must_zip(w.start_file("files/doc_1", opts()));
        must_io(w.write_all(b"attachment bytes"));
    }
    match w.finish() {
        Ok(cursor) => cursor.into_inner(),
        Err(e) => panic!("zip finish: {e}"),
    }
}

fn must_zip<T>(r: zip::result::ZipResult<T>) {
    if let Err(e) = r {
        panic!("zip: {e}");
    }
}

fn must_io(r: std::io::Result<()>) {
    if let Err(e) = r {
        panic!("io: {e}");
    }
}

fn nordpass() -> ImportBatch {
    let batch = must(
        import(SourceFormat::NordPassCsv, NORDPASS, &Limits::default()),
        "nordpass",
    );
    let r = &batch.report;
    assert_eq!(r.format, "nordpass_csv");
    assert_eq!(
        counts(r, "login"),
        (9, 8, 0, 1, 0),
        "login rows, imported, rejected, merged, register again"
    );
    assert_eq!(counts(r, "card"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "identity"), (1, 1, 0, 0, 0));
    assert_eq!(
        counts(r, "unknown"),
        (3, 0, 3, 0, 0),
        "folder marker, unknown type and a short row are rejected"
    );
    assert_eq!(batch.items.len(), 11);

    let mail = item(&batch, "Example Mail");
    assert_eq!(mail.kind, ItemKind::Login);
    assert_eq!(mail.username.as_deref(), Some("alice@example.test"));
    assert_eq!(mail.origins, vec!["https://mail.example.test".to_string()]);
    assert_eq!(secret(mail, "password"), "NPpw-Alpha-7Kq91xZ");
    assert_eq!(
        field(mail, "source_url"),
        "https://mail.example.test/login",
        "the path is kept as text"
    );
    assert_eq!(mail.folder.as_deref(), Some("Personal"));

    let shop = item(&batch, "Shop HTTP");
    assert!(
        shop.origins.is_empty(),
        "an http URL is never made an origin"
    );
    assert_eq!(field(shop, "source_url"), "http://shop.example.test");
    assert_eq!(flags_of(r, "Shop HTTP"), vec!["url_not_https".to_string()]);

    let multi = item(&batch, "Multi Site");
    assert!(
        multi.origins.is_empty(),
        "several URLs are never auto-matched"
    );
    assert_eq!(field(multi, "source_url_1"), "https://a.example.test");
    assert_eq!(field(multi, "source_url_2"), "https://b.example.test");
    assert_eq!(flags_of(r, "Multi Site"), vec!["multiple_urls".to_string()]);
    assert_eq!(flags_of(r, "No URL"), vec!["no_url".to_string()]);
    assert_eq!(r.flagged.len(), 3);

    let card = item(&batch, "Visa Test");
    assert_eq!(card.kind, ItemKind::Card);
    assert_eq!(secret(card, "number"), "4111111111111111");
    assert_eq!(secret(card, "cvc"), "NPcvc-913745");
    assert_eq!(secret(card, "pin"), "NPpin-582144");
    assert_eq!(field(card, "cardholder"), "Test Holder");
    assert_eq!(field(card, "expiry"), "12/2030");
    assert_eq!(field(card, "zipcode"), "90210");
    assert_eq!(card.folder.as_deref(), Some("Cards"));

    let note = item(&batch, "Wifi Note");
    assert_eq!(note.kind, ItemKind::Note);
    assert_eq!(secret(note, "note"), "Router admin: NPnote-secret-Delta-44");

    let identity = item(&batch, "Identity Test");
    assert_eq!(identity.kind, ItemKind::Identity);
    assert_eq!(field(identity, "full_name"), "Test Person");
    assert_eq!(field(identity, "email"), "test.person@example.test");
    assert_eq!(field(identity, "city"), "Testville");

    assert_eq!(r.rejected.len(), 3);
    let reasons: Vec<&str> = r.rejected.iter().map(|x| x.reason.as_str()).collect();
    assert!(reasons.iter().any(|x| x.contains("folder marker")));
    assert!(reasons
        .iter()
        .any(|x| x.contains("unsupported item type `license`")));
    assert!(reasons
        .iter()
        .any(|x| x.contains("expected 24 columns, found 3")));
    assert!(
        r.rejected
            .iter()
            .all(|x| x.item.record.starts_with("line ")),
        "a rejection names its line"
    );

    let mystery = unmapped_of(r, "Has Mystery");
    assert!(
        mystery.contains(&"column `custom_fields`".to_string()),
        "{mystery:?}"
    );
    assert!(
        mystery.contains(&"column `mystery`".to_string()),
        "{mystery:?}"
    );
    assert_eq!(
        r.unmapped.len(),
        1,
        "only the row with data in unknown columns lists unmapped fields"
    );

    assert_eq!(r.duplicates.len(), 2);
    let exact = r.duplicates.iter().find(|d| d.kind == "exact_merged");
    assert!(
        exact.is_some_and(|d| d.items.len() == 2),
        "the identical row folded into the first"
    );
    let near = r
        .duplicates
        .iter()
        .find(|d| d.kind == "same_origin_and_username");
    assert!(
        near.is_some_and(
            |d| d.items.len() == 2 && d.origin.as_deref() == Some("https://mail.example.test")
        ),
        "same site and user with another password stays side by side"
    );
    assert_eq!(
        batch
            .items
            .iter()
            .filter(|i| i.title.starts_with("Example Mail"))
            .count(),
        2
    );

    assert_eq!(r.passwords_checked, 8);
    assert_eq!(pw_flag(r, "Multi Site"), Some((true, false)));
    assert_eq!(pw_flag(r, "Reuse A"), Some((false, true)));
    assert_eq!(pw_flag(r, "Reuse B"), Some((false, true)));
    assert_eq!(r.password_flags.len(), 3);

    let mut want = BTreeMap::new();
    want.insert("Cards".to_string(), 1usize);
    want.insert("Personal".to_string(), 3);
    want.insert("Work".to_string(), 1);
    assert_eq!(folders(r), want);
    assert!(r.must_register_again.is_empty());
    assert!(
        r.notes.iter().any(|n| n.contains("passkey")),
        "the report says NordPass passkeys must be registered again"
    );
    assert_report_clean(r, "nordpass");
    assert_batch_secrets_absent(&batch, "nordpass");
    batch
}

fn onepassword_csv() {
    let batch = must(
        import(
            SourceFormat::OnePasswordCsv,
            ONEPASSWORD_CSV,
            &Limits::default(),
        ),
        "1password csv",
    );
    let r = &batch.report;
    assert_eq!(counts(r, "login"), (4, 3, 1, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(batch.items.len(), 4);
    let site = item(&batch, "OP Site");
    assert_eq!(site.origins, vec!["https://op.example.test".to_string()]);
    assert_eq!(
        secret(site, "totp_seed"),
        "otpauth://totp/OP:grace?secret=OPTOTPSEED-Lima-fixture"
    );
    assert_eq!(field(site, "favorite"), "true");
    assert_eq!(field(site, "tags"), "work,tools");
    let archived = item(&batch, "OP Archived");
    assert_eq!(field(archived, "archived"), "true");
    assert_eq!(
        flags_of(r, "OP Archived"),
        vec!["archived_in_source".to_string()]
    );
    assert_eq!(item(&batch, "OP Secure Note").kind, ItemKind::Note);
    assert_eq!(
        secret(item(&batch, "OP Secure Note"), "note"),
        "OPnote-secret-India-77x"
    );
    assert_eq!(
        unmapped_of(r, "OP Extra"),
        vec!["column `Extra`".to_string()]
    );
    assert_eq!(r.rejected.len(), 1);
    assert!(r
        .rejected
        .first()
        .is_some_and(|x| x.reason.contains("no title") && x.item.record.starts_with("line ")));
    assert_report_clean(r, "1password csv");
    assert_batch_secrets_absent(&batch, "1password csv");
}

fn onepux() {
    let archive = make_pux(ONEPASSWORD_DATA, true);
    let batch = must(
        import(SourceFormat::OnePasswordPux, &archive, &Limits::default()),
        "1pux",
    );
    let r = &batch.report;
    assert_eq!(r.format, "1password_1pux");
    assert_eq!(counts(r, "login"), (2, 2, 0, 0, 0));
    assert_eq!(counts(r, "card"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(
        counts(r, "passkey"),
        (1, 0, 0, 0, 1),
        "the passkey is counted as a row to register again, not imported"
    );
    assert_eq!(
        counts(r, "unknown"),
        (1, 0, 1, 0, 0),
        "an unsupported category is rejected by name"
    );
    assert_eq!(batch.items.len(), 4);
    assert!(r
        .rejected
        .first()
        .is_some_and(|x| x.reason.contains("category `100`")));

    let login = item(&batch, "PX Login");
    assert_eq!(login.origins, vec!["https://px.example.test".to_string()]);
    assert_eq!(login.username.as_deref(), Some("kate@example.test"));
    assert_eq!(secret(login, "password"), "PXpw-Lima-3Ag58hJ");
    assert_eq!(secret(login, "note"), "PXnote-secret-Kilo-19");
    assert_eq!(
        secret(login, "totp_seed"),
        "otpauth://totp/PX?secret=PXTOTPSEED-fixture"
    );
    assert_eq!(
        secret(login, "custom.Extras.Recovery code"),
        "PXrecovery-Mike-72ZZ"
    );
    assert_eq!(field(login, "custom.Extras.Account number"), "AC-1001");
    assert_eq!(field(login, "tags"), "fam, tools");
    assert_eq!(field(login, "favorite"), "true");
    assert_eq!(field(login, "source_id"), "i1");
    assert_eq!(field(login, "source_url"), "https://px.example.test/signin");
    assert_eq!(login.folder.as_deref(), Some("Personal"));
    let unmapped = unmapped_of(r, "PX Login");
    assert!(
        unmapped.contains(&"details.passwordHistory".to_string()),
        "{unmapped:?}"
    );
    assert!(
        unmapped.iter().any(|u| u.contains("file attachment")),
        "{unmapped:?}"
    );

    let card = item(&batch, "PX Card");
    assert_eq!(card.kind, ItemKind::Card);
    assert_eq!(secret(card, "number"), "4222222222222222");
    assert_eq!(secret(card, "cvc"), "PXcvv-Nov-88421");
    assert_eq!(field(card, "cardholder"), "Test Holder");
    assert_eq!(field(card, "expiry"), "2030-12");
    assert_eq!(field(card, "card_type"), "visa");
    assert_eq!(item(&batch, "PX Note").kind, ItemKind::Note);

    assert_eq!(r.must_register_again.len(), 1);
    let again = &r.must_register_again[0..1];
    assert!(again.iter().all(
        |a| a.item.title == "PX Passkey Site" && a.rp_id.as_deref() == Some("pk.example.test")
    ));
    assert!(unmapped_of(r, "PX Passkey Site").contains(&"overview.extra_future_key".to_string()));
    assert_eq!(r.passwords_checked, 2);
    assert!(r.password_flags.is_empty());
    assert_eq!(folders(r).get("Personal"), Some(&4));
    assert!(r
        .notes
        .iter()
        .any(|n| n.contains("attachment files were not read")));
    assert_report_clean(r, "1pux");
    assert_batch_secrets_absent(&batch, "1pux");

    // Bounds on the archive: an entry that inflates past the limit (a small archive of spaces), too many entries, not a zip, no export.data.
    let bomb = make_pux(&vec![b' '; 200_000], false);
    assert!(bomb.len() < 50_000, "the bomb archive is small");
    let small = Limits {
        max_bytes: 50_000,
        ..Limits::default()
    };
    assert!(matches!(
        err_of(import(SourceFormat::OnePasswordPux, &bomb, &small), "bomb"),
        Error::TooLarge { .. }
    ));
    let few = Limits {
        max_archive_entries: 2,
        ..Limits::default()
    };
    assert!(matches!(
        err_of(
            import(SourceFormat::OnePasswordPux, &archive, &few),
            "entries"
        ),
        Error::TooManyItems { .. }
    ));
    let not_zip = err_of(
        import(
            SourceFormat::OnePasswordPux,
            b"this is not a zip",
            &Limits::default(),
        ),
        "not a zip",
    );
    assert!(matches!(not_zip, Error::Format { .. }));
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    must_zip(w.start_file("other.txt", zip::write::SimpleFileOptions::default()));
    must_io(w.write_all(b"x"));
    let no_data = match w.finish() {
        Ok(c) => c.into_inner(),
        Err(e) => panic!("zip finish: {e}"),
    };
    assert!(matches!(
        err_of(
            import(SourceFormat::OnePasswordPux, &no_data, &Limits::default()),
            "no export.data"
        ),
        Error::Format { .. }
    ));
}

fn bitwarden_json() {
    let batch = must(
        import(
            SourceFormat::BitwardenJson,
            BITWARDEN_JSON,
            &Limits::default(),
        ),
        "bitwarden json",
    );
    let r = &batch.report;
    assert_eq!(counts(r, "login"), (3, 3, 0, 0, 0));
    assert_eq!(counts(r, "passkey"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "card"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "identity"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "ssh_key"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "unknown"), (1, 0, 1, 0, 0));
    assert_eq!(batch.items.len(), 8);

    let login = item(&batch, "BW Login");
    assert_eq!(login.origins, vec!["https://bw.example.test".to_string()]);
    assert_eq!(login.username.as_deref(), Some("mia@example.test"));
    assert_eq!(secret(login, "password"), "BWpw-Sierra-2Ft74xL");
    assert_eq!(secret(login, "totp_seed"), "BWTOTP-Tango-fixture");
    assert_eq!(secret(login, "note"), "BWnote-secret-Quebec-31");
    assert_eq!(
        secret(login, "custom.pin"),
        "BWhidden-Romeo-9024",
        "a hidden custom field is a secret"
    );
    assert_eq!(field(login, "custom.region"), "eu");
    assert_eq!(field(login, "favorite"), "true");
    assert_eq!(field(login, "source_created"), "2023-01-02T00:00:00.000Z");
    assert_eq!(login.folder.as_deref(), Some("Personal"));
    assert_eq!(
        unmapped_of(r, "BW Login"),
        vec!["fields[3] (linked field `100`)".to_string()]
    );

    let pk_login = item(&batch, "BW Passkey Login");
    assert!(unmapped_of(r, "BW Passkey Login").contains(&"login.uris[1].match".to_string()));
    assert_eq!(
        flags_of(r, "BW Passkey Login"),
        vec!["match_rule_dropped".to_string()]
    );
    let passkey = item(&batch, "PK2");
    assert_eq!(passkey.kind, ItemKind::Passkey);
    assert_eq!(
        passkey.origins,
        vec!["https://pk2.example.test".to_string()]
    );
    assert_eq!(passkey.username.as_deref(), Some("nina@example.test"));
    assert_eq!(field(passkey, "credential_id"), "cred-fixture-001");
    assert_eq!(field(passkey, "rp_id"), "pk2.example.test");
    assert_eq!(field(passkey, "user_handle"), "uh-001");
    assert_eq!(field(passkey, "cose_algorithm"), "-7");
    assert_eq!(
        secret(passkey, "private_key"),
        "BWkey-Victor-PRIVATEKEYFIXTURE"
    );
    assert_eq!(passkey.folder, pk_login.folder);
    assert!(
        r.must_register_again.is_empty(),
        "Bitwarden exports passkeys, so none must be registered again"
    );

    let card = item(&batch, "BW Card");
    assert_eq!(secret(card, "number"), "4333333333333333");
    assert_eq!(secret(card, "cvc"), "BWcvv-Xray-70311");
    assert_eq!(field(card, "expiry"), "11/2031");
    assert_eq!(field(card, "card_type"), "Visa");
    let identity = item(&batch, "BW Identity");
    assert_eq!(secret(identity, "ssn"), "BWssn-Yankee-000-00-0000");
    assert_eq!(field(identity, "identity.email"), "t.person@example.test");
    assert_eq!(field(identity, "identity.firstName"), "Test");
    let ssh = item(&batch, "BW Ssh");
    assert_eq!(ssh.kind, ItemKind::SshKey);
    assert_eq!(secret(ssh, "private_key"), "BWssh-Zulu-PRIVATEKEYFIXTURE");
    assert_eq!(field(ssh, "public_key"), "ssh-ed25519 AAAAFIXTURE");
    assert_eq!(
        unmapped_of(r, "BW Odd"),
        vec!["login.mystery".to_string(), "somethingNew".to_string()],
        "unknown keys at two depths are named"
    );
    assert_eq!(r.rejected.len(), 1);
    assert!(r
        .rejected
        .first()
        .is_some_and(|x| x.reason.contains("item type `9`")));
    assert_eq!(r.flagged.len(), 1);
    assert_eq!(r.passwords_checked, 3);
    assert!(r.password_flags.is_empty());
    let mut want = BTreeMap::new();
    want.insert("Personal".to_string(), 1usize);
    want.insert("Work".to_string(), 2);
    assert_eq!(folders(r), want);
    assert_report_clean(r, "bitwarden json");
    assert_batch_secrets_absent(&batch, "bitwarden json");

    let encrypted = br#"{"encrypted":true,"encKeyValidation_DO_NOT_EDIT":"x","data":"y"}"#;
    assert!(matches!(
        err_of(
            import(SourceFormat::BitwardenJson, encrypted, &Limits::default()),
            "encrypted"
        ),
        Error::Unsupported(_)
    ));
    let protected = br#"{"passwordProtected":true,"encKeyValidation_DO_NOT_EDIT":"x","data":"y"}"#;
    assert!(matches!(
        err_of(
            import(SourceFormat::BitwardenJson, protected, &Limits::default()),
            "protected"
        ),
        Error::Unsupported(_)
    ));
    // A syntax error names the line and column and carries none of the content.
    let broken = br#"{"items":[{"login":{"password":"BWpw-LEAKCHECK-0000""#;
    let e = err_of(
        import(SourceFormat::BitwardenJson, broken, &Limits::default()),
        "broken json",
    );
    let message = e.to_string();
    assert!(message.contains("line 1 column"), "{message}");
    assert!(
        !message.contains("LEAKCHECK"),
        "an error never carries source content"
    );
}

fn bitwarden_csv() {
    let batch = must(
        import(
            SourceFormat::BitwardenCsv,
            BITWARDEN_CSV,
            &Limits::default(),
        ),
        "bitwarden csv",
    );
    let r = &batch.report;
    assert_eq!(counts(r, "login"), (2, 2, 0, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "unknown"), (1, 0, 1, 0, 0));
    assert_eq!(batch.items.len(), 3);
    let login = item(&batch, "BWC Login");
    assert!(login.origins.is_empty());
    assert_eq!(field(login, "source_url_1"), "https://bwc.example.test");
    assert_eq!(field(login, "source_url_2"), "https://bwc2.example.test");
    assert_eq!(flags_of(r, "BWC Login"), vec!["multiple_urls".to_string()]);
    assert_eq!(secret(login, "custom.region"), "eu");
    assert_eq!(secret(login, "custom.hidden"), "BWChidden-Alpha-3321");
    assert_eq!(field(login, "favorite"), "true");
    assert_eq!(login.folder.as_deref(), Some("Personal"));
    assert_eq!(
        secret(item(&batch, "BWC Note"), "note"),
        "BWCnote-secret-Charlie-90"
    );
    let two = item(&batch, "BWC Two");
    assert_eq!(two.origins, vec!["https://bwc3.example.test".to_string()]);
    assert_eq!(secret(two, "totp_seed"), "BWCTOTP-Echo-fixture");
    assert_eq!(
        unmapped_of(r, "BWC Two"),
        vec!["column `collections`".to_string()]
    );
    assert!(r
        .rejected
        .first()
        .is_some_and(|x| x.reason.contains("not in a Bitwarden CSV")));
    assert_report_clean(r, "bitwarden csv");
    assert_batch_secrets_absent(&batch, "bitwarden csv");
}

fn keepass() {
    let batch = must(
        import(SourceFormat::KeePassXml, KEEPASS_XML, &Limits::default()),
        "keepass xml",
    );
    let r = &batch.report;
    assert_eq!(counts(r, "login"), (3, 3, 0, 0, 0));
    assert_eq!(counts(r, "note"), (1, 1, 0, 0, 0));
    assert_eq!(batch.items.len(), 4);
    let login = item(&batch, "KP Login");
    assert_eq!(login.origins, vec!["https://kp.example.test".to_string()]);
    assert_eq!(login.username.as_deref(), Some("ruth@example.test"));
    assert_eq!(
        secret(login, "password"),
        "KPpw-Foxtrot-4Dn60kT & more",
        "entities are decoded"
    );
    assert_eq!(secret(login, "note"), "KPnote-secret-Golf-12");
    assert_eq!(
        secret(login, "totp_seed"),
        "otpauth://totp/KP?secret=KPTOTPSEED-fixture"
    );
    assert_eq!(secret(login, "custom.Recovery"), "KPrecovery-Hotel-5521");
    assert_eq!(field(login, "custom.Department"), "Ops");
    assert_eq!(field(login, "source_created"), "2024-01-01T00:00:00Z");
    assert!(login.folder.is_none());
    let unmapped = unmapped_of(r, "KP Login");
    for want in [
        "attachment `scan.pdf`",
        "AutoType",
        "History (previous versions)",
        "Times (access, usage and expiry data)",
    ] {
        assert!(
            unmapped.contains(&want.to_string()),
            "{want} in {unmapped:?}"
        );
    }
    let server = item(&batch, "KP Server");
    assert!(server.origins.is_empty());
    assert_eq!(field(server, "source_url"), "http://10.0.0.5:8080/");
    assert_eq!(server.folder.as_deref(), Some("Servers"));
    assert_eq!(flags_of(r, "KP Server"), vec!["url_not_https".to_string()]);
    let memo = item(&batch, "KP Memo");
    assert_eq!(memo.kind, ItemKind::Note);
    assert_eq!(secret(memo, "note"), "KPnote-secret-Juliet-48");
    let deleted = item(&batch, "KP Deleted");
    assert_eq!(deleted.folder.as_deref(), Some("Recycle Bin"));
    assert_eq!(
        flags_of(r, "KP Deleted"),
        vec!["deleted_in_source".to_string()]
    );
    assert_eq!(field(deleted, "deleted_in_source"), "true");
    assert_eq!(r.flagged.len(), 2);
    assert_eq!(r.unmapped.len(), 1);
    assert_eq!(r.passwords_checked, 3);
    assert_report_clean(r, "keepass xml");
    assert_batch_secrets_absent(&batch, "keepass xml");

    // Refusals and errors that name a line and nothing else.
    let kdbx = [0x03u8, 0xD9, 0xA2, 0x9A, 0x67, 0xFB, 0x4B, 0xB5, 0, 0, 0, 0];
    assert!(matches!(
        err_of(
            import(SourceFormat::KeePassXml, &kdbx, &Limits::default()),
            "kdbx"
        ),
        Error::Unsupported(_)
    ));
    let inner = br#"<KeePassFile><Root><Group><Entry><String><Key>Password</Key><Value Protected="True">c2VjcmV0LUxFQUtDSEVDSw==</Value></String></Entry></Group></Root></KeePassFile>"#;
    let e = err_of(
        import(SourceFormat::KeePassXml, inner, &Limits::default()),
        "inner protected",
    );
    assert!(
        e.to_string().contains("line 1") && !e.to_string().contains("c2VjcmV0"),
        "{e}"
    );
    let doctype = b"<!DOCTYPE x [<!ENTITY a \"b\">]><KeePassFile></KeePassFile>";
    assert!(matches!(
        err_of(
            import(SourceFormat::KeePassXml, doctype, &Limits::default()),
            "doctype"
        ),
        Error::Format { .. }
    ));
    let open = b"<KeePassFile><Root>";
    assert!(matches!(
        err_of(
            import(SourceFormat::KeePassXml, open, &Limits::default()),
            "unclosed"
        ),
        Error::Format { .. }
    ));
    let other = b"<other/>";
    assert!(matches!(
        err_of(
            import(SourceFormat::KeePassXml, other, &Limits::default()),
            "not keepass"
        ),
        Error::Format { .. }
    ));
}

fn cxf() {
    let batch = must(
        import(
            SourceFormat::CredentialExchangeJson,
            CXF_JSON,
            &Limits::default(),
        ),
        "cxf",
    );
    let r = &batch.report;
    assert_eq!(counts(r, "login"), (2, 2, 0, 0, 0));
    assert_eq!(counts(r, "passkey"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "card"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "unknown"), (2, 0, 2, 0, 0));
    assert_eq!(batch.items.len(), 4);
    let login = item(&batch, "CXF Login");
    assert_eq!(login.username.as_deref(), Some("uma@example.test"));
    assert_eq!(login.origins, vec!["https://cxf.example.test".to_string()]);
    assert_eq!(field(login, "source_url"), "https://cxf.example.test/login");
    assert_eq!(secret(login, "password"), "CXFpw-Mike-2Gb90wH");
    assert_eq!(secret(login, "totp_seed"), "CXFTOTP-November-fixture");
    assert_eq!(secret(login, "note"), "CXFnote-secret-Oscar-77");
    assert_eq!(secret(login, "custom.Pin"), "CXFpin-Papa-4417");
    assert_eq!(field(login, "custom.Branch"), "Main");
    assert_eq!(field(login, "totp_period"), "30");
    assert_eq!(field(login, "tags"), "bank");
    assert_eq!(
        unmapped_of(r, "CXF Login"),
        vec!["extensions".to_string(), "scope.androidApps".to_string()]
    );
    let passkey = item(&batch, "CXF Passkey");
    assert_eq!(passkey.kind, ItemKind::Passkey);
    assert_eq!(
        passkey.origins,
        vec!["https://pk3.example.test".to_string()]
    );
    assert_eq!(passkey.username.as_deref(), Some("vic@example.test"));
    assert_eq!(field(passkey, "credential_id"), "cxfcred-001");
    assert_eq!(
        secret(passkey, "private_key"),
        "CXFkey-Quebec-PRIVATEKEYFIXTURE"
    );
    let card = item(&batch, "CXF Card");
    assert_eq!(secret(card, "number"), "4444444444444444");
    assert_eq!(secret(card, "cvc"), "CXFcvv-Romeo-31902");
    assert_eq!(field(card, "cardholder"), "Test Holder");
    assert_eq!(field(card, "expiry"), "2031-10");
    let embedded = item(&batch, "CXF Embedded");
    assert_eq!(embedded.folder.as_deref(), Some("Family"));
    assert_eq!(
        embedded.origins,
        vec!["https://emb.example.test".to_string()]
    );
    assert_eq!(r.rejected.len(), 2);
    assert!(r
        .rejected
        .iter()
        .all(|x| x.reason.contains("no credential type this importer reads")));
    assert_eq!(r.passwords_checked, 2);
    assert_report_clean(r, "cxf");
    assert_batch_secrets_absent(&batch, "cxf");

    let v2 = br#"{"version":{"major":2,"minor":0},"accounts":[]}"#;
    assert!(matches!(
        err_of(
            import(SourceFormat::CredentialExchangeJson, v2, &Limits::default()),
            "v2"
        ),
        Error::Unsupported(_)
    ));
    let none = br#"{"accounts":[]}"#;
    assert!(matches!(
        err_of(
            import(
                SourceFormat::CredentialExchangeJson,
                none,
                &Limits::default()
            ),
            "no version"
        ),
        Error::Format { .. }
    ));
}

fn bounds_and_errors() {
    let tiny = Limits {
        max_bytes: 100,
        ..Limits::default()
    };
    assert!(matches!(
        err_of(import(SourceFormat::NordPassCsv, NORDPASS, &tiny), "size"),
        Error::TooLarge { .. }
    ));
    let few = Limits {
        max_items: 3,
        ..Limits::default()
    };
    assert!(matches!(
        err_of(import(SourceFormat::NordPassCsv, NORDPASS, &few), "items"),
        Error::TooManyItems { .. }
    ));
    assert!(matches!(
        err_of(
            import(SourceFormat::BitwardenJson, BITWARDEN_JSON, &few),
            "json items"
        ),
        Error::TooManyItems { .. }
    ));
    let short = Limits {
        max_field_len: 10,
        ..Limits::default()
    };
    let e = err_of(
        import(SourceFormat::NordPassCsv, NORDPASS, &short),
        "field length",
    );
    assert!(
        matches!(e, Error::Format { .. }) && e.to_string().contains("line "),
        "{e}"
    );

    let open_quote = b"name,url\n\"unterminated,field\n";
    let e = err_of(
        import(SourceFormat::NordPassCsv, open_quote, &Limits::default()),
        "open quote",
    );
    assert!(e.to_string().starts_with("line 2"), "{e}");
    let not_utf8 = b"name\n\xff\xfe\n";
    let e = err_of(
        import(SourceFormat::NordPassCsv, not_utf8, &Limits::default()),
        "utf-8",
    );
    assert!(e.to_string().starts_with("line 2"), "{e}");
    let no_name = b"url,password\nx,y\n";
    let e = err_of(
        import(SourceFormat::NordPassCsv, no_name, &Limits::default()),
        "no name column",
    );
    assert!(e.to_string().starts_with("line 1"), "{e}");
    let header_only = must(
        import(SourceFormat::NordPassCsv, b"name\n", &Limits::default()),
        "header only",
    );
    assert!(header_only.items.is_empty() && header_only.report.counts.is_empty());
    assert!(matches!(
        err_of(
            import(SourceFormat::RightPassExport, b"{}", &Limits::default()),
            "export needs a passphrase"
        ),
        Error::Invalid { .. }
    ));

    // read_input_file is bounded and returns the bytes.
    let path =
        std::env::temp_dir().join(format!("rk-vault-import-input-{}.csv", std::process::id()));
    must_io(std::fs::write(&path, NORDPASS));
    let read = must(read_input_file(&path, &Limits::default()), "read input");
    assert_eq!(&read[..], NORDPASS);
    assert!(matches!(
        err_of(read_input_file(&path, &tiny), "read too large"),
        Error::TooLarge { .. }
    ));
    let _ = std::fs::remove_file(&path);
}

fn vault_and_export(nord: ImportBatch) {
    let dir = std::env::temp_dir().join(format!("rk-vault-import-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("vault.json");
    let (mut vault, _kit) = must_vault(Vault::create(
        &path,
        "consumer password 1",
        "Staging",
        KdfParams::minimum(),
    ));
    let collection = match vault.collections() {
        Ok(mut c) if !c.is_empty() => c.remove(0).id,
        _ => panic!("the new vault has a collection"),
    };
    let expected = nord.items.len();
    let (drafts, _report) = nord.into_drafts(&collection);
    for draft in drafts {
        if let Err(e) = vault.save(draft, 1_700_000_000) {
            panic!("vault.save of an imported draft: {e}");
        }
    }
    let listed = match vault.list() {
        Ok(l) => l,
        Err(e) => panic!("list: {e}"),
    };
    assert_eq!(listed.len(), expected, "every imported item saved");
    let at_mail = match vault.matches_for("https://mail.example.test/anything") {
        Ok(m) => m,
        Err(e) => panic!("matches_for: {e}"),
    };
    assert_eq!(
        at_mail.len(),
        2,
        "the imported origin matches exactly (two logins share it)"
    );
    let none = match vault.matches_for("https://shop.example.test") {
        Ok(m) => m,
        Err(e) => panic!("matches_for: {e}"),
    };
    assert!(
        none.is_empty(),
        "the http entry was not turned into an origin"
    );

    // Sealed export.
    let items = must(collect_from_vault(&vault), "collect");
    assert_eq!(items.len(), expected);
    let passphrase = "export passphrase 2026";
    let sealed = must(
        export_encrypted(&items, passphrase, KdfParams::minimum()),
        "export",
    );
    let sealed_text = String::from_utf8_lossy(&sealed).to_string();
    for needle in [
        "NPpw-",
        "NPcvc-",
        "NPnote-",
        "4111111",
        "alice@example.test",
        "Example Mail",
        "mail.example.test",
    ] {
        assert!(
            !sealed_text.contains(needle),
            "the sealed export holds no plaintext ({needle})"
        );
    }
    assert!(sealed_text.contains("rightkit-vault-export/1"));
    let back = must(
        import_encrypted_export(&sealed, passphrase, &Limits::default()),
        "import export",
    );
    assert_eq!(back.items.len(), expected);
    assert_eq!(back.report.format, "rightpass_export");
    assert!(back.report.totals_reconcile && back.report.rejected.is_empty());
    let mail = item(&back, "Example Mail");
    assert_eq!(secret(mail, "password"), "NPpw-Alpha-7Kq91xZ");
    assert_eq!(mail.origins, vec!["https://mail.example.test".to_string()]);
    assert_eq!(mail.folder.as_deref(), Some("Staging"));
    assert_eq!(item(&back, "Visa Test").kind, ItemKind::Card);
    assert_eq!(secret(item(&back, "Visa Test"), "cvc"), "NPcvc-913745");

    assert!(matches!(
        err_of(
            import_encrypted_export(&sealed, "another passphrase 99", &Limits::default()),
            "wrong passphrase"
        ),
        Error::Open
    ));
    assert!(matches!(
        err_of(
            export_encrypted(&items, "short", KdfParams::minimum()),
            "short passphrase"
        ),
        Error::Invalid { .. }
    ));
    let mut header: serde_json::Value = match serde_json::from_slice(&sealed) {
        Ok(v) => v,
        Err(e) => panic!("header json: {e}"),
    };
    let mut flipped = header.clone();
    if let Some(c) = flipped.get_mut("ciphertext") {
        let text = c.as_str().unwrap_or("").to_string();
        let mut chars: Vec<char> = text.chars().collect();
        if let Some(first) = chars.first_mut() {
            *first = if *first == '0' { '1' } else { '0' };
        }
        *c = serde_json::Value::String(chars.into_iter().collect());
    }
    let flipped_bytes = serde_json::to_vec(&flipped).unwrap_or_default();
    assert!(matches!(
        err_of(
            import_encrypted_export(&flipped_bytes, passphrase, &Limits::default()),
            "altered ciphertext"
        ),
        Error::Open
    ));
    if let Some(iterations) = header.get_mut("kdf").and_then(|k| k.get_mut("iterations")) {
        let n = iterations.as_u64().unwrap_or(1);
        *iterations = serde_json::Value::from(n + 1);
    }
    let altered_bytes = serde_json::to_vec(&header).unwrap_or_default();
    assert!(
        matches!(
            err_of(
                import_encrypted_export(&altered_bytes, passphrase, &Limits::default()),
                "altered header"
            ),
            Error::Open
        ),
        "the header is authenticated"
    );
    assert!(matches!(
        err_of(
            import_encrypted_export(
                b"{\"format\":\"rightkit-vault-export/9\"}",
                passphrase,
                &Limits::default()
            ),
            "bad header"
        ),
        Error::Format { .. } | Error::Unsupported(_)
    ));

    // The only plaintext path.
    let csv = must(
        plaintext_csv_for_migration(
            &items,
            PlaintextAck::i_understand_this_writes_every_secret_unencrypted(),
        ),
        "plaintext csv",
    );
    let text = String::from_utf8_lossy(&csv).to_string();
    assert!(text.starts_with("title,type,collection,url,username,password,totp_seed,note,other_secrets_json,fields_json\n"));
    assert!(
        text.contains("NPpw-Alpha-7Kq91xZ"),
        "the plaintext path holds the passwords"
    );
    assert!(
        text.contains("4111111111111111"),
        "other secrets are in other_secrets_json, not dropped"
    );
    assert_eq!(text.lines().count(), expected + 1);

    drop(vault);
    let _ = std::fs::remove_dir_all(&dir);
}

fn must_vault<T>(r: rightkit_password_vault::Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("vault: {e}"),
    }
}

fn main() {
    let nord = nordpass();
    onepassword_csv();
    onepux();
    bitwarden_json();
    bitwarden_csv();
    keepass();
    cxf();
    bounds_and_errors();
    vault_and_export(nord);
    println!("rightkit-vault-import 0.1.0: registry consumer ok");
}
