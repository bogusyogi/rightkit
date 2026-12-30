//! One app's sealed records, sheet and requests are of no use to the other. Ward's bytes are the released ones.

use rightkit_password_vault::KdfParams;
use rightkit_vault_wasm::{
    account, provider_begin, provider_returned, recovery_prf_salt_hex, use_app, Core, PinnedOrigin,
    RecoverySheet, PRANA, WARD,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

type Outcome = Result<(), Box<dyn std::error::Error>>;

fn sheet() -> Result<RecoverySheet, Box<dyn std::error::Error>> {
    Ok(RecoverySheet::new(
        "ward-dev@example.com",
        Zeroizing::new("MADE-UP-CODE".to_owned()),
    )?)
}

/// Taken from 0.5.0 before profiles existed. A change here locks Ward's users out.
#[test]
fn ward_is_what_an_app_that_selects_none_gets_and_gives_the_released_bytes() -> Outcome {
    assert_eq!(
        recovery_prf_salt_hex("acct_made_up"),
        "94d1676a76952280e7a9958606c2f733763d0cac17fb390111a2dd8a6b912dd1"
    );
    let text = sheet()?.text();
    assert!(text.starts_with("Ward recovery sheet\n\nAccount: ward-dev@example.com\nSign-in address: https://ward.orthiclabs.com/sign-in\n"));
    let pdf: String = Sha256::digest(sheet()?.pdf().as_slice())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        pdf,
        "b0771bfc8ca2438aa3f1638e86a1568ff5d3587f8e0792efed79f297362fb60f"
    );
    Ok(())
}

#[test]
fn neither_app_opens_what_the_other_sealed() -> Outcome {
    let core = Core::create_for_account(
        "acct_made_up",
        "correct horse battery staple, made up",
        KdfParams {
            memory_kib: 64 * 1024,
            iterations: 3,
            lanes: 1,
        },
        "dev_1",
    )?;
    let address = PinnedOrigin::parse("https://sync.example.workers.dev")?;
    let redirect = "https://app.example.com/start";
    for (mine, other) in [(&WARD, &PRANA), (&PRANA, &WARD)] {
        use_app(mine);
        let stored = core.seal_sync_address(&address)?;
        let begun = provider_begin("google", "made.up.client", redirect)?;
        let state = begun
            .url
            .split("state=")
            .nth(1)
            .and_then(|s| s.split('&').next())
            .ok_or("no state")?;
        let callback = format!("#state={state}&id_token=a.b.c");

        use_app(other);
        assert!(core.open_sync_address(&stored).is_err(), "{}", mine.id);
        assert!(provider_returned(&callback, &begun.tab_key, &begun.sealed).is_err());

        use_app(mine);
        assert!(core.open_sync_address(&stored).is_ok());
        let request = provider_returned(&callback, &begun.tab_key, &begun.sealed)?;
        assert_eq!(request.url, format!("{}/login/oauth", mine.login_base));
    }
    Ok(())
}

#[test]
fn prana_has_its_own_address_sheet_and_salt() -> Outcome {
    let ward_salt = recovery_prf_salt_hex("acct_made_up");
    use_app(&PRANA);
    assert_ne!(recovery_prf_salt_hex("acct_made_up"), ward_salt);
    let text = sheet()?.text();
    assert!(text.starts_with("Prana recovery sheet\n"));
    assert!(text.contains("Sign-in address: https://prana-app.orthiclabs.com\n"));
    assert!(!text.contains("ward.orthiclabs.com"));
    let request = account::cf_prove("code", "verifier", PRANA.cloudflare_return)?;
    assert_eq!(
        request.url,
        "https://prana.orthiclabs.com/api/account/v1/recover/cf-prove"
    );
    Ok(())
}
