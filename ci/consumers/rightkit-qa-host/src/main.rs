use rightkit_qa_host::{enter, Launch, QaApp};
use std::path::{Path, PathBuf};

struct Sample;

fn folder() -> PathBuf {
    std::env::temp_dir().join(format!("rightkit-qa-host-consumer-{}", std::process::id()))
}

impl QaApp for Sample {
    const NAME: &'static str = "Sample";
    const LIVE_PROGRAM: &'static str = "rightkit-qa-host-sample-live";
    const DEV_PROGRAM: &'static str = "rightkit-qa-host-sample-dev";
    type Instance = ();

    fn use_production_data() {}
    fn data_roots() -> Vec<PathBuf> {
        vec![folder().join("Data")]
    }
    fn recovery_folder() -> PathBuf {
        folder().join("Data.qa-recovery")
    }
    fn data_key() -> Result<String, String> {
        Ok(String::new())
    }
    fn newest_work(_: &Path) -> Option<i64> {
        None
    }
    fn hold_single_instance() -> Result<(), String> {
        Ok(())
    }
}

fn main() {
    verify_pass_contract();
    assert!(matches!(enter::<Sample>(), Launch::Plain));
    assert!(!folder().exists());
    println!("rightkit-qa-host consumer: ok");
}

// rightkit-control 0.5.1 consumed by exact registry pin with its default features, outside the workspace.
//
// Proves, through the public API only, with a record signed once by a throwaway P-256 key whose private half was
// discarded (its public half is KEY below; no machine or account in the record is real):
// - pass::verify_with_keys returns the pass for each app the record names, on the named machine and account, up
//   to and including the second of its expiry, and returns the expiry it read;
// - each refusal by name: an app the record does not name (AppNotListed), another machine (OtherMachine),
//   another account (OtherAccount), one second past the expiry (Expired), one byte changed in the record or in
//   the signature (BadSignature);
// - pass::verify, which uses the compiled-in owner keys, refuses a record signed by any other key
//   (BadSignature), and pass::OWNER_KEYS is not empty;
// - PassRecord::parse refuses another schema, an unknown field and an empty app list (Malformed), and a record
//   with an impossible date is Malformed when its expiry is read;
// - on Windows, pass::machine_facts returns a 32-byte machine id and an account SID that starts with "S-1-", and
//   pass::pass_path ends in RightKit\owner-pass; elsewhere they return Missing and None.
// Does not prove: a pass signed by a real security chip (the private key never leaves the Dell), the control
// service hosting either door inside a running app, or that an app refuses to open the owner door without a
// pass. It checks only that no owner session exists in a process the QA runner did not launch.
// State: none. No file, no network, no process spawn, no real user data.
use rightkit_qa_host::pass::{
    machine_facts, pass_path, verify, verify_with_keys, MachineFacts, PassError, PassRecord,
    OWNER_KEYS, SCHEMA,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const RECORD: &[u8] = br#"{"apps":["alpha","beta"],"machine_id_sha256":"d8247895ea806fd63b47e6c54d7a7b952cb02716568eef892b855c6bf7393659","not_after":"2030-01-01T00:00:00Z","os_account_sid":"S-1-5-21-1-2-3-1001","schema":"rightkit.owner-pass/1"}"#;

const KEY: [u8; 65] = [
    0x04, 0xc3, 0xca, 0x8a, 0x1e, 0x5e, 0xeb, 0xec, 0xb1, 0x13, 0x5e, 0x92, 0xa8, 0x0a, 0x7c, 0xc5,
    0x6f, 0xb7, 0x92, 0x6c, 0x56, 0x8a, 0xb9, 0xad, 0x43, 0xcc, 0x78, 0xc6, 0xb7, 0x97, 0x0b, 0xfe,
    0xca, 0x8e, 0x1b, 0x8d, 0x79, 0x62, 0xbf, 0x71, 0xf0, 0x23, 0x29, 0x82, 0xa1, 0x15, 0x74, 0x57,
    0xcb, 0xe5, 0x95, 0xa3, 0x53, 0x40, 0x98, 0x60, 0xf5, 0x8a, 0x98, 0xac, 0xcf, 0x29, 0x7a, 0xc6,
    0xf7,
];

const SIGNATURE: [u8; 64] = [
    0x55, 0xfe, 0xfe, 0x64, 0x19, 0x2f, 0xd8, 0xee, 0xe5, 0xe9, 0x63, 0xed, 0xdb, 0x0b, 0xbd, 0x66,
    0xb8, 0x82, 0xe1, 0x48, 0xd2, 0x49, 0x3d, 0xa6, 0xe0, 0x7a, 0x64, 0x45, 0x29, 0x36, 0x5a, 0x0d,
    0x1e, 0xe8, 0x5a, 0x68, 0xac, 0x98, 0x87, 0x68, 0xc0, 0x18, 0x64, 0x11, 0x61, 0xbb, 0xb5, 0xd8,
    0xdf, 0x9a, 0x08, 0x9a, 0x25, 0x3c, 0x6a, 0xd3, 0x41, 0xd5, 0x03, 0x66, 0xb7, 0xb0, 0x31, 0x7c,
];

const MACHINE: [u8; 32] = [
    0xd8, 0x24, 0x78, 0x95, 0xea, 0x80, 0x6f, 0xd6, 0x3b, 0x47, 0xe6, 0xc5, 0x4d, 0x7a, 0x7b, 0x95,
    0x2c, 0xb0, 0x27, 0x16, 0x56, 0x8e, 0xef, 0x89, 0x2b, 0x85, 0x5c, 0x6b, 0xf7, 0x39, 0x36, 0x59,
];

const EXPIRY_SECS: u64 = 1_893_456_000;

fn this_machine() -> MachineFacts {
    MachineFacts {
        machine_id_sha256: MACHINE,
        os_account_sid: "S-1-5-21-1-2-3-1001".to_string(),
    }
}

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn check(
    record: &[u8],
    signature: &[u8],
    this: &MachineFacts,
    app: &str,
    now: SystemTime,
) -> Result<Vec<String>, PassError> {
    verify_with_keys(&[KEY], record, signature, this, app, now).map(|pass| pass.apps)
}

fn verify_pass_contract() {
    let apps = vec!["alpha".to_string(), "beta".to_string()];
    assert_eq!(
        check(
            RECORD,
            &SIGNATURE,
            &this_machine(),
            "alpha",
            at(EXPIRY_SECS)
        ),
        Ok(apps.clone())
    );
    assert_eq!(
        check(RECORD, &SIGNATURE, &this_machine(), "beta", at(0)),
        Ok(apps)
    );
    let pass = verify_with_keys(&[KEY], RECORD, &SIGNATURE, &this_machine(), "alpha", at(0))
        .expect("the pass verifies");
    assert_eq!(pass.not_after, at(EXPIRY_SECS));

    assert_eq!(
        check(RECORD, &SIGNATURE, &this_machine(), "gamma", at(0)),
        Err(PassError::AppNotListed)
    );
    let mut elsewhere = this_machine();
    elsewhere.machine_id_sha256[0] ^= 1;
    assert_eq!(
        check(RECORD, &SIGNATURE, &elsewhere, "alpha", at(0)),
        Err(PassError::OtherMachine)
    );
    let mut other = this_machine();
    other.os_account_sid = "S-1-5-21-1-2-3-1002".to_string();
    assert_eq!(
        check(RECORD, &SIGNATURE, &other, "alpha", at(0)),
        Err(PassError::OtherAccount)
    );
    assert_eq!(
        check(
            RECORD,
            &SIGNATURE,
            &this_machine(),
            "alpha",
            at(EXPIRY_SECS + 1)
        ),
        Err(PassError::Expired)
    );
    let mut changed_record = RECORD.to_vec();
    changed_record[10] ^= 1;
    assert_eq!(
        check(&changed_record, &SIGNATURE, &this_machine(), "alpha", at(0)),
        Err(PassError::BadSignature)
    );
    let mut changed_signature = SIGNATURE;
    changed_signature[0] ^= 1;
    assert_eq!(
        check(RECORD, &changed_signature, &this_machine(), "alpha", at(0)),
        Err(PassError::BadSignature)
    );

    assert!(!OWNER_KEYS.is_empty());
    assert_eq!(
        verify(RECORD, &SIGNATURE, &this_machine(), "alpha", at(0)).map(|pass| pass.apps),
        Err(PassError::BadSignature)
    );

    assert_eq!(SCHEMA, "rightkit.owner-pass/1");
    let parsed = PassRecord::parse(RECORD).expect("the record parses");
    assert_eq!(parsed.machine_id(), Ok(MACHINE));
    assert_eq!(parsed.expiry(), Ok(at(EXPIRY_SECS)));
    let malformed = |text: &str| PassRecord::parse(text.as_bytes()).map(|_| ()).unwrap_err();
    assert_eq!(
        malformed(
            r#"{"apps":["alpha"],"machine_id_sha256":"00","not_after":"2030-01-01T00:00:00Z","os_account_sid":"S-1","schema":"rightkit.owner-pass/2"}"#
        ),
        PassError::Malformed
    );
    assert_eq!(
        malformed(
            r#"{"apps":["alpha"],"extra":1,"machine_id_sha256":"00","not_after":"2030-01-01T00:00:00Z","os_account_sid":"S-1","schema":"rightkit.owner-pass/1"}"#
        ),
        PassError::Malformed
    );
    assert_eq!(
        malformed(
            r#"{"apps":[],"machine_id_sha256":"00","not_after":"2030-01-01T00:00:00Z","os_account_sid":"S-1","schema":"rightkit.owner-pass/1"}"#
        ),
        PassError::Malformed
    );
    let impossible = PassRecord::parse(
        br#"{"apps":["alpha"],"machine_id_sha256":"00","not_after":"2030-02-30T00:00:00Z","os_account_sid":"S-1","schema":"rightkit.owner-pass/1"}"#,
    )
    .expect("the shape parses");
    assert_eq!(impossible.expiry(), Err(PassError::Malformed));
    assert_eq!(impossible.machine_id(), Err(PassError::Malformed));

    if cfg!(any(windows, target_os = "macos")) {
        let facts = machine_facts().expect("this computer's facts");
        assert_ne!(facts.machine_id_sha256, [0u8; 32]);
        if cfg!(windows) {
            assert!(
                facts.os_account_sid.starts_with("S-1-"),
                "{}",
                facts.os_account_sid
            );
        } else {
            assert!(
                !facts.os_account_sid.is_empty()
                    && facts.os_account_sid.bytes().all(|b| b.is_ascii_digit()),
                "{}",
                facts.os_account_sid
            );
        }
        let path = pass_path().expect("the pass path");
        assert!(
            path.ends_with("RightKit/owner-pass") || path.ends_with("RightKit\\owner-pass"),
            "{}",
            path.display()
        );
    } else {
        assert_eq!(machine_facts(), Err(PassError::Missing));
        assert_eq!(pass_path(), None);
    }
    assert!(rightkit_qa_host::owner_session().is_none());
    println!("rightkit-qa-host pass contract: ok");
}
