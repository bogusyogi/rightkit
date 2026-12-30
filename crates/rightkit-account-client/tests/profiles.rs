use rightkit_account_client::{AppProfile, ACCOUNT_BASE, PRANA, WARD};

/// Taken from 0.1.0 before profiles existed. A change here locks Ward's users out.
#[test]
fn ward_gives_the_released_bytes() {
    let verifier = "ad8a1057eba9305b34111cd93a07fc22451a663544306ceda0dc2379e8e66911";
    let ward = WARD.account_pw_verifier("ward-dev@example.com", "made up password");
    assert_eq!(ward.as_deref(), Some(verifier));
    assert_eq!(
        rightkit_account_client::account_pw_verifier("ward-dev@example.com", "made up password"),
        ward
    );
    assert_eq!(ACCOUNT_BASE, "https://ward.orthiclabs.com/api/account/v1");
    let request =
        rightkit_account_client::sign_in_request("ward-dev@example.com", "made up password", None);
    assert!(request.is_ok_and(|r| r.url
        == "https://ward.orthiclabs.com/api/account/v1/login/email"
        && r.body.contains(verifier)));
}

#[test]
fn prana_has_its_own_address_and_verifier() {
    let ward = WARD.account_pw_verifier("dev@example.com", "made up password");
    let prana = PRANA.account_pw_verifier("dev@example.com", "made up password");
    assert!(ward.is_some() && prana.is_some());
    assert_ne!(ward, prana);
    // Prana's own salt from its first release: a later change would lock its accounts out.
    assert_eq!(
        PRANA.account_password_salt,
        b"prana.orthiclabs.com/l1-account-password/v1\0"
    );
    let pinned = PRANA.account_pw_verifier("ward-dev@example.com", "made up password");
    assert_eq!(
        pinned.as_deref(),
        Some("e514342faeebec537020fe9b69b95248dd075703f35653b8735f2c35b0cd8ed3")
    );
    let request = PRANA.sign_in_request("dev@example.com", "made up password", None);
    assert!(
        request.is_ok_and(|r| r.url == "https://prana.orthiclabs.com/api/account/v1/login/email")
    );
    assert_eq!(AppProfile::by_id("prana"), Some(&PRANA));
    assert_eq!(AppProfile::by_id("ward"), Some(&WARD));
    assert_eq!(AppProfile::by_id("other"), None);
}

#[test]
fn no_text_is_shared_between_the_apps() {
    let texts = |a: &AppProfile| {
        [
            a.id,
            a.account_origin,
            a.app_origin,
            a.cloudflare_return,
            a.passkey_rp_id,
            a.account_base,
            a.sign_in_address,
            a.password_check_domain,
            a.access_ticket_domain,
            a.recovery_ticket_domain,
            a.recovery_session_domain,
            a.level1_session_domain,
            a.proof_domain,
            a.sign_in_redirect_aad,
            a.cloudflare_redirect_aad,
            a.cloudflare_recovery_aad,
            a.recovery_sheet_purpose,
            a.sync_address_purpose,
            a.passkey_user_domain,
            a.passkey_prf_salt_domain,
            a.worker_name,
            a.owner_tag,
            a.database_name,
            a.bucket_name,
        ]
    };
    for ward in texts(&WARD) {
        assert!(!texts(&PRANA).contains(&ward), "{ward}");
    }
    assert_ne!(WARD.account_password_salt, PRANA.account_password_salt);
}

#[test]
fn prana_keeps_the_account_service_and_the_app_on_two_hosts() {
    assert_eq!(
        PRANA.account_base,
        "https://prana.orthiclabs.com/api/account/v1"
    );
    assert_eq!(PRANA.account_origin, "https://prana.orthiclabs.com");
    assert_eq!(PRANA.app_origin, "https://prana-app.orthiclabs.com");
    assert_eq!(PRANA.sign_in_address, "https://prana-app.orthiclabs.com");
    assert_eq!(
        PRANA.cloudflare_return,
        "https://prana-app.orthiclabs.com/start"
    );
    assert_eq!(PRANA.passkey_rp_id, "prana-app.orthiclabs.com");
    assert_eq!(WARD.account_origin, "https://ward.orthiclabs.com");
    assert_eq!(WARD.app_origin, "https://ward.orthiclabs.com");
}
