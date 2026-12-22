// rightkit-vault-workload consumed outside the workspace. See README.md for what is and is not proved.
// Made-up values only. State: none. No socket, no process, no file.
use std::collections::BTreeMap;

use rightkit_vault_sync::DeviceKeys;
use rightkit_vault_workload::credential::{AliasSpec, Body, GrantSpec, PrincipalSpec, ShareSpec};
use rightkit_vault_workload::gate::{admit, Admission, Check};
use rightkit_vault_workload::oidc::{verify, KeySet, OidcSpec};
use rightkit_vault_workload::revocation::{Entry, List};
use rightkit_vault_workload::seal;
use rightkit_vault_workload::text::{hex_encode, sha256};

type Outcome = Result<(), Box<dyn std::error::Error>>;

fn check(ok: bool, what: &str) -> Outcome {
    println!("{}: {what}", if ok { "ok" } else { "FAIL" });
    if ok {
        Ok(())
    } else {
        Err(what.into())
    }
}

fn main() -> Outcome {
    let owner = DeviceKeys::generate()?;
    let enc_seed = [7u8; 32];
    let machine = DeviceKeys::from_seeds(&[3u8; 32], &enc_seed)?;
    let id = format!("wl_{}", "ab".repeat(16));

    let aad = seal::share_aad(&id, "sh_one", machine.id().as_str());
    let sealed = seal::seal(&machine.enc_public(), &aad, b"made-up")?;
    check(
        seal::open(&enc_seed, &aad, &sealed).is_ok_and(|p| p.as_slice() == b"made-up"),
        "a share opens for its machine",
    )?;
    let other = seal::share_aad(&id, "sh_two", machine.id().as_str());
    check(
        seal::open(&enc_seed, &other, &sealed).is_err(),
        "a share does not open in another slot",
    )?;

    let policy = OidcSpec {
        issuer: "https://token.example.com".into(),
        keys_url: "https://token.example.com/keys".into(),
        audience: "runner".into(),
        subject: "repo:acme/app:ref:refs/heads/main".into(),
        claims: BTreeMap::new(),
    };
    let mut body = Body {
        id: id.clone(),
        label: "Build machine".into(),
        workload: machine.id().as_str().into(),
        workload_sign_key: hex_encode(&machine.sign_public()),
        workload_enc_key: hex_encode(&machine.enc_public()),
        issuer: owner.id().as_str().into(),
        issued_at: 1_000,
        expires_at: 2_000,
        offline_grace_secs: 60,
        principals: vec![PrincipalSpec {
            name: "Agent".into(),
            harness: String::new(),
            executable: "/usr/local/bin/agent".into(),
            user: Some("501".into()),
            aliases: vec![AliasSpec {
                alias: "github.main".into(),
                connector: "github".into(),
                share: "sh_one".into(),
                secret_field: "token".into(),
            }],
            grants: vec![GrantSpec {
                alias: "github.main".into(),
                operation: "pr.list".into(),
                uses: 10,
            }],
            oidc: Some(policy.clone()),
        }],
        shares: vec![ShareSpec {
            id: "sh_one".into(),
            sealed_sha256: hex_encode(&sha256(&sealed)),
        }],
    };
    let signed = body.to_signed(&owner)?;
    check(
        Body::open(&signed, &owner.sign_public()).is_ok_and(|b| b == body),
        "a credential opens under its owner's key",
    )?;
    check(
        Body::open(&signed, &machine.sign_public()).is_err(),
        "and under no other",
    )?;

    let mut list = List::empty(owner.id().as_str());
    list.seq = 1;
    list.revoked.push(Entry {
        id: id.clone(),
        at: 1_100,
        until: 3_000,
    });
    let list = List::open(
        &list.to_signed(&owner)?,
        &owner.sign_public(),
        owner.id().as_str(),
    )?;
    check(
        list.is_revoked(&id) && !list.is_revoked("wl_other"),
        "the list names what it revokes",
    )?;

    let stale = Check::Cached {
        verified_at: 1_000,
        grace_secs: 60,
    };
    check(
        admit(1_500, 2_000, false, Check::Online) == Admission::Admit
            && admit(1_500, 2_000, true, Check::Online) == Admission::Revoked
            && admit(2_000, 2_000, false, Check::Online) == Admission::Expired
            && admit(1_500, 2_000, false, stale) == Admission::Stale,
        "admission",
    )?;

    let keys = KeySet::parse(r#"{"keys":[{"kty":"EC","crv":"P-256","kid":"k","x":"AA","y":"AA"}]}"#)?;
    check(
        verify("not.a.token", &policy, &keys, 1_500).is_err(),
        "an unreadable token is refused",
    )?;
    for principal in &mut body.principals {
        principal.oidc = Some(OidcSpec {
            subject: "repo:acme/*".into(),
            ..policy.clone()
        });
    }
    check(
        body.to_signed(&owner).is_err(),
        "a job policy with a pattern is not signed",
    )
}
