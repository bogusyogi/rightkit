// rightkit-vault-health 0.1.0 consumed outside the workspace. See README.md for what is and is not proved.
//
// Synthetic items and passwords only. State: none. No socket, no process, no network, no file.
use std::sync::Mutex;

use health::{
    analyze, analyze_with, apply_breach_check, BreachChecker, BreachError, BreachScanner,
    DisabledBreachChecker, HealthInput, Options, RangeEntry, WeakReason,
};
use rightkit_vault_health as health;
use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

const DAY: u64 = 24 * 60 * 60;

fn check(cond: bool, what: &str) {
    if !cond {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
}

fn sha1_hex(pw: &str) -> String {
    Sha1::digest(pw.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn item(id: &str, origin: &str, user: &str, pw: &str) -> HealthInput {
    let mut h = HealthInput::new(id, Zeroizing::new(pw.to_string()));
    h.origins = vec![origin.to_string()];
    h.username = Some(user.to_string());
    h
}

const REUSED: &str = "Hq5@Lv9#Nc3$Jx7e";

struct Fake {
    seen: Mutex<Vec<String>>,
    breached_hashes: Vec<String>,
    padding_hash: String,
    fail_prefix: String,
}

impl BreachChecker for Fake {
    fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push(prefix.to_string());
        }
        if prefix == self.fail_prefix {
            return Err(BreachError::Network);
        }
        let mut out = Vec::new();
        for h in &self.breached_hashes {
            if h.starts_with(prefix) {
                out.push(RangeEntry {
                    suffix: h[5..].to_string(),
                    count: 42,
                });
            }
        }
        // A padding entry for a hash that is NOT breached: count 0, must never match.
        if self.padding_hash.starts_with(prefix) {
            out.push(RangeEntry {
                suffix: self.padding_hash[5..].to_string(),
                count: 0,
            });
        }
        Ok(out)
    }
}

fn main() {
    let mut items = vec![
        {
            let mut h = item("gh", "https://github.com", "alice", "Zq7!mV3$kR9#xT2w");
            h.age_secs = Some(10 * DAY);
            h
        },
        item("reuse-a", "https://example.org", "bob", REUSED),
        item("reuse-b", "https://example.net", "carol", REUSED),
        item("dup-a", "https://shop.test", "dave", "Ty2&Bn6*Gm8!Pk4z"),
        item(
            "dup-b",
            "https://www.shop.test/login",
            "Dave",
            "Fs3#Wc7@Qr1$Vh5x",
        ),
        item("common", "https://a.test", "erin", "password"),
        item("kbd", "https://b.test", "ivan", "qwerty12345"),
        item("short", "https://c.test", "judy", "Sh0rt!"),
        item("rep", "https://d.test", "kate", "aaaaaaaaaaaa"),
        item("name", "https://e.test", "frank", "frank-Zx8!Qm2#Lp"),
        item(
            "phrase",
            "https://f.test",
            "gina",
            "correct horse battery staple 9",
        ),
        {
            let mut h = item("old", "https://notlisted.test", "liam", "Mu6^Ke2&Ds9!Rb4y");
            h.age_secs = Some(400 * DAY);
            h
        },
        {
            let mut h = item("edge-new", "https://g.test", "mona", "Nw3&Ct8*Ua5!Ye1k");
            h.age_secs = Some(365 * DAY - 1);
            h
        },
        {
            let mut h = item("edge-old", "https://h.test", "nina", "Vb9#Ox4@Zi6$Pd2m");
            h.age_secs = Some(365 * DAY);
            h
        },
        {
            let mut h = item(
                "gh-totp",
                "https://github.com",
                "alice-work",
                "Lk1$Ju5&Ig7!Hy3t",
            );
            h.has_totp = true;
            h
        },
    ];
    let mut empty = item("empty", "https://i.test", "omar", "");
    empty.age_secs = None;
    items.push(empty);

    let report = analyze(&items);
    let by = |id: &str| report.items.iter().find(|h| h.item_id == id).cloned();
    let get = |id: &str| match by(id) {
        Some(h) => h,
        None => {
            eprintln!("FAIL: no report row for {id}");
            std::process::exit(1);
        }
    };
    check(
        report.items.len() == items.len(),
        "one row per item, in order",
    );

    // Reuse and duplicates.
    let (ra, rb) = (get("reuse-a"), get("reuse-b"));
    check(
        ra.reused_group.is_some() && ra.reused_group == rb.reused_group,
        "same password, same reuse group",
    );
    check(
        report
            .items
            .iter()
            .filter(|h| h.reused_group.is_some())
            .count()
            == 2,
        "only the two reusing items are in a reuse group",
    );
    check(
        report.summary.reused_groups == 1 && report.summary.reused_items == 2,
        "reuse summary",
    );
    let (da, db) = (get("dup-a"), get("dup-b"));
    check(
        da.duplicate_group.is_some() && da.duplicate_group == db.duplicate_group,
        "same site and user, same dup group",
    );
    check(
        report
            .items
            .iter()
            .filter(|h| h.duplicate_group.is_some())
            .count()
            == 2,
        "only the two duplicates are in a duplicate group",
    );
    check(
        get("gh").duplicate_group.is_none() && get("gh-totp").duplicate_group.is_none(),
        "different user is not a duplicate",
    );

    // Weak scores and reasons.
    check(
        get("gh").weak_score == 4 && !get("gh").weak,
        "random 16-character password scores 4",
    );
    check(
        get("phrase").weak_score >= 3,
        "long passphrase scores 3 or more",
    );
    let common = get("common");
    check(
        common.weak_score == 0 && common.weak_reasons.contains(&WeakReason::CommonPassword),
        "common password",
    );
    let kbd = get("kbd");
    check(kbd.weak_score <= 1, "keyboard run plus sequence is weak");
    check(
        kbd.weak_reasons.contains(&WeakReason::KeyboardPattern)
            && kbd.weak_reasons.contains(&WeakReason::Sequence),
        "keyboard and sequence reasons",
    );
    let short = get("short");
    check(
        short.weak_score <= 1 && short.weak_reasons.contains(&WeakReason::TooShort),
        "short password",
    );
    let rep = get("rep");
    check(
        rep.weak_score == 0 && rep.weak_reasons.contains(&WeakReason::Repetition),
        "repetition",
    );
    let name = get("name");
    check(
        name.weak_score <= 2 && name.weak_reasons.contains(&WeakReason::ContainsAccountName),
        "password containing the username is capped",
    );
    check(
        get("empty").weak_score == 0 && get("empty").reused_group.is_none(),
        "empty password: score 0, never reused",
    );

    // Old.
    check(
        get("old").old && get("edge-old").old,
        "400 days and exactly 365 days are old",
    );
    check(
        !get("edge-new").old && !get("gh").old,
        "one second short, and 10 days, are not old",
    );
    check(report.summary.old == 2, "old summary");
    let tight = analyze_with(
        &items,
        &Options {
            old_after_secs: 5 * DAY,
        },
    );
    check(
        tight.items.iter().any(|h| h.item_id == "gh" && h.old),
        "a lower threshold marks the 10-day item old",
    );

    // 2FA hint.
    check(
        get("gh").missing_2fa_hint,
        "listed site without TOTP gets the hint",
    );
    check(!get("gh-totp").missing_2fa_hint, "TOTP clears the hint");
    check(
        !get("old").missing_2fa_hint,
        "an unlisted site gets no hint",
    );

    // The report holds none of the fixture passwords, their SHA-1 hashes or their 5-character prefixes.
    let json = match serde_json::to_string(&report) {
        Ok(j) => j,
        Err(_) => {
            eprintln!("FAIL: report does not serialize");
            std::process::exit(1);
        }
    };
    let passwords: Vec<String> = items.iter().map(|i| i.password.to_string()).collect();
    for pw in passwords.iter().filter(|p| p.len() >= 6) {
        let hex = sha1_hex(pw);
        check(
            !json.contains(pw.as_str()),
            "report JSON contains a fixture password",
        );
        check(
            !json.contains(&hex) && !json.contains(&hex.to_lowercase()),
            "report JSON contains a SHA-1 hash",
        );
        check(
            !json.contains(&hex[..5]) && !json.contains(&hex[..5].to_lowercase()),
            "report JSON contains a hash prefix",
        );
    }
    let debug = format!("{:?}", items.first());
    check(
        !debug.contains("Zq7!mV3"),
        "HealthInput Debug hides the password",
    );

    // Breach check through a fake checker.
    let fake = Fake {
        seen: Mutex::new(Vec::new()),
        breached_hashes: vec![sha1_hex(REUSED), sha1_hex("password")],
        padding_hash: sha1_hex("Sh0rt!"),
        fail_prefix: sha1_hex("aaaaaaaaaaaa")[..5].to_string(),
    };
    let mut distinct: Vec<String> = passwords
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| sha1_hex(p)[..5].to_string())
        .collect();
    distinct.sort();
    distinct.dedup();

    let scanner = BreachScanner::new(&fake);
    let mut with_breach = report.clone();
    check(
        with_breach.items.iter().all(|h| h.breached.is_none()),
        "no breach data before the opt-in scan",
    );
    apply_breach_check(&mut with_breach, &items, &scanner);
    let row = |id: &str| {
        with_breach
            .items
            .iter()
            .find(|h| h.item_id == id)
            .map(|h| h.breached)
    };
    check(
        row("reuse-a") == Some(Some(true)) && row("reuse-b") == Some(Some(true)),
        "breached reused password",
    );
    check(
        row("common") == Some(Some(true)),
        "breached common password",
    );
    check(
        row("short") == Some(Some(false)),
        "a padding entry (count 0) is not a match",
    );
    check(row("gh") == Some(Some(false)), "clean password is false");
    check(
        row("rep") == Some(None),
        "a failed lookup is null, not false",
    );
    check(
        row("empty") == Some(None),
        "empty password is not looked up",
    );
    check(
        with_breach.summary.breached == Some(3),
        "breached summary counts reused x2 and common",
    );

    let seen: Vec<String> = fake.seen.lock().map(|s| s.clone()).unwrap_or_default();
    check(
        seen.iter().all(|p| {
            p.len() == 5
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        }),
        "checker only ever sees 5-character uppercase hex prefixes",
    );
    check(
        seen.len() == distinct.len(),
        "one query per distinct prefix: two items with one password cost one query",
    );
    let before = seen.len();
    apply_breach_check(&mut with_breach, &items, &scanner);
    let after = fake.seen.lock().map(|s| s.len()).unwrap_or(0);
    check(
        after == before + 1,
        "second scan hits the cache except the failed prefix",
    );

    // Disabled: nothing asked, everything null.
    let disabled = DisabledBreachChecker;
    let off = BreachScanner::new(&disabled);
    let mut report_off = report.clone();
    apply_breach_check(&mut report_off, &items, &off);
    check(
        report_off.items.iter().all(|h| h.breached.is_none()),
        "disabled checker leaves every item null",
    );
    check(
        report_off.summary.breached.is_none(),
        "disabled checker leaves the summary null",
    );

    println!("rightkit-vault-health consumer: all assertions passed");
}
