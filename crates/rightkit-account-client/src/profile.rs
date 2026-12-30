//! What one app's accounts, tickets, keys and Cloudflare resources are named. Every text that is signed, derived from
//! or checked differs between apps, so nothing made for one app is accepted by another.
//!
//! [`WARD`] holds Ward's bytes exactly as released: changing one locks Ward's users out.

/// One app. Pick [`WARD`] or [`PRANA`] when the app is built, or by id with [`AppProfile::by_id`].
#[derive(Debug, PartialEq, Eq)]
pub struct AppProfile {
    /// Also the app id the vault Worker is claimed and scoped under.
    pub id: &'static str,
    pub name: &'static str,

    /// The account service: tickets, Connect Cloudflare and recovery proof.
    pub account_base: &'static str,
    /// The account service's origin, bound into its own session tokens.
    pub account_origin: &'static str,
    /// The web app's origin. It may be another host than the account service.
    pub app_origin: &'static str,
    /// Where Cloudflare returns the browser after Connect Cloudflare.
    pub cloudflare_return: &'static str,
    /// The passkeys' relying-party id: the host the web app runs on.
    pub passkey_rp_id: &'static str,
    /// Where sign-up and sign-in go.
    pub login_base: &'static str,
    /// The store of this app at the login, where the login keeps one for each app.
    pub login_store: Option<&'static str>,
    pub sign_in_address: &'static str,
    /// Where a phone app takes the browser back after a sign-in there: an address only this app can claim.
    pub app_return: &'static str,

    pub account_password_salt: &'static [u8],
    pub password_check_domain: &'static str,

    pub access_ticket_domain: &'static str,
    pub recovery_ticket_domain: &'static str,
    pub recovery_session_domain: &'static str,
    pub level1_session_domain: &'static str,
    /// The one-use code an app brings back from a sign-in in the browser.
    pub app_sign_in_domain: &'static str,
    /// The master password's proof to the user's own Worker.
    pub proof_domain: &'static str,

    pub sign_in_redirect_aad: &'static str,
    pub cloudflare_redirect_aad: &'static str,
    pub cloudflare_recovery_aad: &'static str,
    pub recovery_sheet_purpose: &'static str,
    pub sync_address_purpose: &'static str,
    pub passkey_user_domain: &'static str,
    pub passkey_prf_salt_domain: &'static str,

    pub passkey_rp_name: &'static str,
    pub passkey_user_name: &'static str,
    pub recovery_sheet_title: &'static str,

    pub service_silent: &'static str,
    pub cannot_set_up: &'static str,
    pub import_unreadable: &'static str,
    /// The Cloudflare account already holds a vault other than the recorded one.
    pub another_vault: &'static str,

    /// The sync Worker, its database, bucket and ownership tag in the user's Cloudflare account.
    pub worker_name: &'static str,
    pub owner_tag: &'static str,
    pub database_name: &'static str,
    pub bucket_name: &'static str,
}

pub const WARD: AppProfile = AppProfile {
    id: "ward",
    name: "Ward",
    account_base: "https://ward.orthiclabs.com/api/account/v1",
    account_origin: "https://ward.orthiclabs.com",
    app_origin: "https://ward.orthiclabs.com",
    cloudflare_return: "https://ward.orthiclabs.com/start",
    passkey_rp_id: "ward.orthiclabs.com",
    login_base: "https://ward.orthiclabs.com/api/account/v1",
    login_store: None,
    sign_in_address: "https://ward.orthiclabs.com/sign-in",
    app_return: "https://ward.orthiclabs.com/signed-in/app",
    account_password_salt: b"ward.orthiclabs.com/l1-account-password/v1\0",
    password_check_domain: "ward-l1-password-check/v1",
    access_ticket_domain: "WARD-ACCESS-TICKET-V1",
    recovery_ticket_domain: "WARD-RECOVERY-TICKET-V1",
    recovery_session_domain: "WARD-RECOVERY-SESSION-V1",
    level1_session_domain: "WARD-LEVEL1-SESSION-V1",
    app_sign_in_domain: "WARD-APP-SIGN-IN-V1",
    proof_domain: "WARD-WORKER-AUTH-V1",
    sign_in_redirect_aad: "ward/sign-in-redirect/1",
    cloudflare_redirect_aad: "ward/cloudflare-redirect/1",
    cloudflare_recovery_aad: "ward/cloudflare-recovery-redirect/1",
    recovery_sheet_purpose: "ward/recovery-sheet/1",
    sync_address_purpose: "ward/sync-address/1",
    passkey_user_domain: "ward/recovery-passkey-user/1\0",
    passkey_prf_salt_domain: "ward/recovery-passkey-prf-salt/v1\0",
    passkey_rp_name: "Ward",
    passkey_user_name: "Ward recovery",
    recovery_sheet_title: "Ward recovery sheet",
    service_silent: "Ward's account service did not answer. Try again.",
    cannot_set_up: "Ward's service cannot set up Cloudflare yet.",
    import_unreadable: "Ward cannot read that kind of export.",
    another_vault: "that Cloudflare account already has another Ward vault",
    worker_name: "ward-vault",
    owner_tag: "ward-vault",
    database_name: "ward-vault-db",
    bucket_name: "ward-vault-blobs",
};

pub const PRANA: AppProfile = AppProfile {
    id: "prana",
    name: "Prana",
    account_base: "https://prana.orthiclabs.com/api/account/v1",
    account_origin: "https://prana.orthiclabs.com",
    app_origin: "https://prana.orthiclabs.com",
    cloudflare_return: "https://prana.orthiclabs.com/start",
    passkey_rp_id: "prana.orthiclabs.com",
    login_base: "https://prana.orthiclabs.com/api/account/v1",
    login_store: None,
    sign_in_address: "https://prana.orthiclabs.com",
    app_return: "https://prana.orthiclabs.com/signed-in/app",
    account_password_salt: b"prana.orthiclabs.com/l1-account-password/v1\0",
    password_check_domain: "prana-l1-password-check/v1",
    access_ticket_domain: "PRANA-ACCESS-TICKET-V1",
    recovery_ticket_domain: "PRANA-RECOVERY-TICKET-V1",
    recovery_session_domain: "PRANA-RECOVERY-SESSION-V1",
    level1_session_domain: "PRANA-LEVEL1-SESSION-V1",
    app_sign_in_domain: "PRANA-APP-SIGN-IN-V1",
    proof_domain: "PRANA-WORKER-AUTH-V1",
    sign_in_redirect_aad: "prana/sign-in-redirect/1",
    cloudflare_redirect_aad: "prana/cloudflare-redirect/1",
    cloudflare_recovery_aad: "prana/cloudflare-recovery-redirect/1",
    recovery_sheet_purpose: "prana/recovery-sheet/1",
    sync_address_purpose: "prana/sync-address/1",
    passkey_user_domain: "prana/recovery-passkey-user/1\0",
    passkey_prf_salt_domain: "prana/recovery-passkey-prf-salt/v1\0",
    passkey_rp_name: "Prana",
    passkey_user_name: "Prana recovery",
    recovery_sheet_title: "Prana recovery sheet",
    service_silent: "Prana's account service did not answer. Try again.",
    cannot_set_up: "Prana's service cannot set up Cloudflare yet.",
    import_unreadable: "Prana cannot read that kind of export.",
    another_vault: "that Cloudflare account already has another Prana vault",
    worker_name: "prana-sync",
    owner_tag: "prana-sync",
    database_name: "prana-sync-db",
    bucket_name: "prana-sync-blobs",
};

impl AppProfile {
    /// `None` for an id no app has.
    pub fn by_id(id: &str) -> Option<&'static AppProfile> {
        [&WARD, &PRANA].into_iter().find(|app| app.id == id)
    }
}
