// The C ABI of crate rightkit-vault-provider-ffi, linked into a host's static library.
//
// Written by hand to match the crate's src/lib.rs. A change in either file is a change in both, and
// RKVP_ABI_VERSION moves with it; the Swift side checks rkvp_abi_version() before it calls anything else.
//
// Rules:
//  * Every function returns a status code (0 is success). On a non-zero code the output is empty
//    (RkvpBuffer {NULL, 0}, *out_vault == NULL).
//  * Rust allocates every output buffer; return it with rkvp_buffer_free, which zeroes it first.
//  * Text is NUL-terminated UTF-8. Nothing passed in is kept after the call returns.
//  * A vault handle is used by one thread at a time. The handle never writes the vault file. An open handle holds the
//    process's claim on the vault until rkvp_vault_close. On another thread, rkvp_vault_open, rkvp_save_login,
//    rkvp_vault_items and rkvp_passkey_create wait for that close. On the thread that holds the handle they answer
//    RKVP_LOCKED at once.
//  * The root key is copied and zeroed inside each call. The caller zeroes its own copy.
//  * Replies that carry a password or a card number are zeroed by rkvp_buffer_free. Copies the caller makes of them
//    (a Swift String, a log line) are not.

#ifndef RIGHTKIT_VAULT_PROVIDER_FFI_H
#define RIGHTKIT_VAULT_PROVIDER_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Version 3 named the calls rkvp_*. A host's library also carries its vault layout: rkvp_vault_open,
// rkvp_password_fill_at, rkvp_password_candidates_at, rkvp_save_login and rkvp_passkey_create are defined there by the crate's export_layout_abi! macro.
// Version 6 adds sans-IO pairing, recovery, and sync FFI over rightkit-vault-sync.
// Version 7 adds the phone's vault (install, sync, password unlock of a bundle header), one-time codes and passkey signals.
// Version 9 adds rkvp_vault_items.
// Version 10 adds rkvp_login_update_candidate, rkvp_update_login and RKVP_ITEM_CHANGED.
#define RKVP_ABI_VERSION 10

// Status codes. Never renumbered or reused (the provider's Status).
enum {
    RKVP_OK = 0,
    RKVP_INVALID_ARGUMENT = 1,
    RKVP_NOT_FOUND = 2,              // no vault file at the path
    RKVP_UNLOCK_FAILED = 3,          // the root key, password does not open this vault
    RKVP_LOCKED = 4,                 // this thread already holds an open vault handle
    RKVP_VAULT_FORMAT = 5,           // not a vault this build reads, or a record failed authentication
    RKVP_NO_RECORD = 6,              // no such login, card or address, or it holds no password
    RKVP_ORIGIN_MISMATCH = 7,        // the saved origins do not include the requested service exactly
    RKVP_USER_MISMATCH = 8,          // the user name is not the one the identity named
    RKVP_NO_CREDENTIAL = 9,          // no passkey with that credential id for that relying party
    RKVP_DENIED = 10,                // the passkey core or the caller refused (origin, relying party, verification)
    RKVP_COUNTER_NOT_PERSISTABLE = 11, // device-bound passkey: the new counter cannot be stored read-only
    RKVP_NOT_VERIFIED = 12,          // no proof the person was verified for this request
    RKVP_RECOVERY_REQUIRED = 13,     // an interrupted save is still open: only the owner app may finish it
    RKVP_ITEM_CHANGED = 14,          // the login offered for an update is no longer what it was
    RKVP_INTERNAL = 99
};

// An opaque vault handle.
typedef struct RkvpVault RkvpVault;

// Opaque handles for sans-IO pairing, recovery, and sync over rightkit-vault-sync.
typedef struct RkvpPairingSession RkvpPairingSession;
typedef struct RkvpRecoverySession RkvpRecoverySession;
typedef struct RkvpSyncSession RkvpSyncSession;

// A buffer Rust allocated. Return it with rkvp_buffer_free.
typedef struct RkvpBuffer {
    uint8_t *data;
    size_t len;
} RkvpBuffer;

// What a passkey assertion is asked for.
typedef struct RkvpAssertRequest {
    const char *rp_id;                  // NUL-terminated UTF-8
    const uint8_t *client_data_hash;    // 32 bytes
    size_t client_data_hash_len;
    const uint8_t *credential_id;       // the passkey the system chose
    size_t credential_id_len;
    uint8_t user_verified;              // must be 1: the person was verified for this very request
} RkvpAssertRequest;

// Owner-paired native record snapshot and encrypted index. Both independently provisioned
// keys are exactly 32 bytes and borrowed only for the request.
typedef struct RkvpChooserRequest {
    const char *vault_path;
    const char *index_path;
    const uint8_t *root_key;
    size_t root_key_len;
    const uint8_t *index_key;
    size_t index_key_len;
    const char *service_url;
} RkvpChooserRequest;

// Only for the trusted native host after OS verification; output is origin-scoped identities
// without credential secrets. Missing/stale index fails closed. Never opens a full vault handle.
int32_t rkvp_password_candidates_at(const RkvpChooserRequest *request, RkvpBuffer *out);

// The ABI version. Compare it with RKVP_ABI_VERSION before any other call.
int32_t rkvp_abi_version(void);

// Opens the sealed vault file at `path` and unlocks it with the 32-byte Account Root Key the host unwrapped.
// RKVP_LOCKED when this thread already holds an open handle (another thread waits for its close).
int32_t rkvp_vault_open(const char *path, const uint8_t *root_key, size_t root_key_len, RkvpVault **out_vault);

// Closes a handle and drops its keys. NULL is ignored.
void rkvp_vault_close(RkvpVault *vault);

// The AutoFill identities as JSON {version, passwords:[...], passkeys:[...]}. Never a password or a private key.
int32_t rkvp_vault_identities(const RkvpVault *vault, RkvpBuffer *out);

// One password as JSON {"user","password"}, only when the item is a login saved for exactly `service_url` and, if
// `expected_user` is not NULL, for that user. The buffer holds the password.
int32_t rkvp_password_fill(const RkvpVault *vault, const char *record_id, const char *service_url,
                          const char *expected_user, RkvpBuffer *out);

// One-shot selected password fill with the same origin/user checks, without a full vault handle.
// This takes the root key released by OS verification; the caller must zero that key and free out.
int32_t rkvp_password_fill_at(const char *path, const uint8_t *root_key, size_t root_key_len,
                             const char *record_id, const char *service_url,
                             const char *expected_user, RkvpBuffer *out);

// One passkey assertion as JSON {"credential_id","authenticator_data","signature","user_handle"} (base64url, no padding).
int32_t rkvp_passkey_assert(const RkvpVault *vault, const RkvpAssertRequest *request, RkvpBuffer *out);

// Enrols this device: opens the vault file at `path` with the master password and writes the
// 32-byte Account Root Key to out_root_key, once. Seal it under the platform key, then rkvp_buffer_free it. Writes nothing.
int32_t rkvp_vault_enrol(const char *path, const char *password, RkvpBuffer *out_root_key);

// The cards and addresses a chooser may offer, as JSON {cards:[{record_id,title,cardholder,last_four}],
// addresses:[{record_id,title,address_id,lines}]}. No card number and no security code.
int32_t rkvp_vault_fill_items(const RkvpVault *vault, RkvpBuffer *out);

// One card's fill values as JSON {cardholder, number, expiry, cvc}; cvc is null when the card has none. The person
// must have been verified. The buffer holds the card number.
int32_t rkvp_card_fill(const RkvpVault *vault, const char *record_id, RkvpBuffer *out);

// One address of an item as JSON {lines, line1, line2, city, region, postal_code, country}.
int32_t rkvp_address_fill(const RkvpVault *vault, const char *record_id, const char *address_id, RkvpBuffer *out);

// Saves a new login for the target at `path` (never an overwrite) and writes {"id"} to out. target_json is the
// platform's facts about the caller. The person must have been shown what is saved and verified.
int32_t rkvp_save_login(const char *path, const uint8_t *root_key, size_t root_key_len, const char *target_json,
                       const char *title, const char *username, const char *password, RkvpBuffer *out);

// Defined by export_layout_abi!. Writes {"match":{"id","title","revision"}} when exactly one login of the target has this
// user name, else {"match":null}. Writes nothing to the vault.
int32_t rkvp_login_update_candidate(const char *path, const uint8_t *root_key, size_t root_key_len,
                                    const char *target_json, const char *username, RkvpBuffer *out);

// Defined by export_layout_abi!. Replaces the password of that login and writes {"id"}; the old one stays in its history.
// RKVP_ITEM_CHANGED, with nothing written, when it is no longer what was offered. The person must have chosen this.
int32_t rkvp_update_login(const char *path, const uint8_t *root_key, size_t root_key_len, const char *target_json,
                          const char *record_id, uint64_t revision, const char *username, const char *password,
                          RkvpBuffer *out);

// Defined by export_layout_abi!. One request over every item of the vault at `path`; request_json.op is "browse", "item",
// "reveal", "forms", "form", "save", "trash", "restore", "delete", "empty_trash", "purge_due", "trash_list", "import_preview",
// "import", "strength" or "check_up". The answer is JSON; only "reveal" answers a secret.
int32_t rkvp_vault_items(const char *path, const uint8_t *root_key, size_t root_key_len, const char *request_json,
                         RkvpBuffer *out);

// Creates and stores a passkey in the vault at `path` and writes {"response_json"}: the registration response.
// user_verified must be 1; any other value creates nothing. RKVP_LOCKED when this thread holds an open handle.
int32_t rkvp_passkey_create(const char *path, const uint8_t *root_key, size_t root_key_len, const char *caller_json,
                           const char *request_json, uint8_t user_verified, RkvpBuffer *out);

// A generated password as JSON {"password"} from options JSON (length, lower, upper, digits, symbols, exclude,
// allowed_symbols, avoid_ambiguous, min_lower, min_upper, min_digits, min_symbols; every member optional).
int32_t rkvp_generate_password(const char *options_json, RkvpBuffer *out);

// Zeroes and frees a buffer Rust returned, and sets it back to empty. NULL is ignored.
void rkvp_buffer_free(RkvpBuffer *buffer);

// ---- Sans-IO Pairing (New Device Join) over rightkit-vault-sync ------------------------------------

// Begins pairing as a new device: generates Ed25519 + X25519 device keys inside Rust and returns the
// /v2/pair/{slot}/messages request JSON ({account, signKey, encKey, commit}) plus an opaque handle.
int32_t rkvp_pair_join_begin(const char *request_json, RkvpPairingSession **out_session, RkvpBuffer *out);

// Closes and zeroizes a pairing session handle. NULL is ignored.
void rkvp_pair_join_close(RkvpPairingSession *session);

// Consumes the approver's offer JSON and returns the rk-pair/1 SAS pairing_code + reveal JSON ({nonceNew}).
int32_t rkvp_pair_join_receive_offer(RkvpPairingSession *session, const char *offer_json, RkvpBuffer *out);

// Verifies the user-entered 6-digit SAS code in constant time (RKVP_NOT_VERIFIED on mismatch; RKVP_DENIED when burned).
int32_t rkvp_pair_join_confirm_code(RkvpPairingSession *session, const char *code, RkvpBuffer *out);

// Verifies and countersigns the approver's draft enrollment RosterEntry JSON.
int32_t rkvp_pair_join_countersign(RkvpPairingSession *session, const char *draft_json, RkvpBuffer *out);

// Verifies the signed roster from the SAS-confirmed root device, opens the sealed EnrollTranscript bundle
// with the new device's X25519 key, and returns root key, device seeds, header, and initial sync snapshot.
int32_t rkvp_pair_join_finish(RkvpPairingSession *session, const char *bundle_json, RkvpBuffer *out);

// ---- Sans-IO Access Recovery over rightkit-vault-sync ----------------------------------------------

// Begins recovery: canonicalizes the RPR1 code, derives lookup + verifier, generates new device keys,
// and returns the /v2/recovery/challenge request JSON plus an opaque recovery session handle.
int32_t rkvp_recovery_begin(const char *request_json, RkvpRecoverySession **out_session, RkvpBuffer *out);

// Closes and zeroizes a recovery session handle. NULL is ignored.
void rkvp_recovery_close(RkvpRecoverySession *session);

// Signs the /v2/recovery/challenge response and returns the /v2/recovery/session request JSON.
int32_t rkvp_recovery_sign_proof(const RkvpRecoverySession *session, const char *challenge_json, RkvpBuffer *out);

// Verifies the /v2/recovery/bundle roster and generation, builds the real /v2/recovery/enroll wire object
// (entry and statement as real JSON objects + newVerifier), and returns new device seeds + initial snapshot.
int32_t rkvp_recovery_prepare_enroll(const RkvpRecoverySession *session, const uint8_t *root_key,
                                     size_t root_key_len, const char *bundle_json, RkvpBuffer *out);

// ---- Sans-IO Sync & Verified Revocation over rightkit-vault-sync -----------------------------------

// Opens a sync session over rightkit_vault_sync::SyncClient from 32-byte device seeds and optional snapshot JSON.
int32_t rkvp_sync_session_open(const char *account, const char *root_device,
                               const uint8_t *sign_seed, size_t sign_seed_len,
                               const uint8_t *enc_seed, size_t enc_seed_len,
                               const char *snapshot_json, RkvpSyncSession **out_session);

// Closes and zeroizes a sync session handle. NULL is ignored.
void rkvp_sync_session_close(RkvpSyncSession *session);

// Exports the committed sync state snapshot as JSON (never uncommitted staged pull state).
int32_t rkvp_sync_session_snapshot(const RkvpSyncSession *session, RkvpBuffer *out);

// Signs a /v2/device/challenge response via rightkit_vault_sync::sign_session and returns /v2/device/session JSON.
int32_t rkvp_sync_sign_session_challenge(const RkvpSyncSession *session, const char *challenge_json, RkvpBuffer *out);

// Builds the next /v2/sync/roster, /v2/sync/log, and /v2/sync/checkpoints pull paths from the committed cursor.
int32_t rkvp_sync_pull_request(const RkvpSyncSession *session, size_t limit, RkvpBuffer *out);

// Verifies pulled roster + log page + checkpoints on a staged clone without advancing cursor or emitting a checkpoint.
// Reports verified_revoked=true ONLY when the Rust-verified signed roster proves revocation from the pinned root.
int32_t rkvp_sync_stage_pull(RkvpSyncSession *session, const char *response_json, RkvpBuffer *out);

// Commits (applied_ok=1) or discards (applied_ok=0) the staged pull; emits a signed Checkpoint ONLY when applied_ok=1.
int32_t rkvp_sync_confirm_apply(RkvpSyncSession *session, uint8_t applied_ok, RkvpBuffer *out);

// Signs local writes/tombstones into v2_log SignedOps and returns chunked /v2/sync/log/push request batches.
int32_t rkvp_sync_prepare_push(RkvpSyncSession *session, const char *request_json, RkvpBuffer *out);

// Verifies /v2/sync/log/push outcomes against expected chain links and checks revocation claims against signed roster.
int32_t rkvp_sync_apply_push_response(RkvpSyncSession *session, const char *response_json, RkvpBuffer *out);

// ---- Phone vault, one-time codes and passkey signals (ABI 7) -------------------------------------

// request_json: {account, header_json, password}. out_root_key is the 32-byte Account Root Key.
int32_t rkvp_unlock_header(const char *request_json, RkvpBuffer *out_root_key);

// request_json: {vault_path, state_path, account, header_json, snapshot_json, sign_seed_b64, enc_seed_b64}.
// Refuses to replace a vault file that exists.
int32_t rkvp_phone_install(const char *request_json, const uint8_t *root_key, size_t root_key_len);

// request_json: {vault_path, state_path, account, origin, manual, sign_seed_b64, enc_seed_b64,
// recovery?: {old_code, new_code}}. Blocks for the requests: never on the main thread, never with an open handle here.
int32_t rkvp_phone_sync(const char *request_json, const uint8_t *root_key, size_t root_key_len, RkvpBuffer *out);
// `autofill: true` in it is the AutoFill extension's pass.
// Before the person is verified: signs in and downloads what is new for the next rkvp_phone_sync. request_json, for this
// call and rkvp_phone_live_begin: {state_path, account, origin, sign_seed_b64}; the device's other seed is refused. NULL
// drops what it holds and ends the waits below.
int32_t rkvp_phone_prepare(const char *request_json);
// Another device's change. begin signs in (mark: NULL first, then the last answer's); zero the request after it. wait
// takes up to half a minute, frees the handle and answers {mark} or {unserved: true}. Never on the main thread.
typedef struct RkvpLive RkvpLive;
int32_t rkvp_phone_live_begin(const char *request_json, const char *mark, RkvpLive **out_live);
int32_t rkvp_phone_live_wait(RkvpLive *live, RkvpBuffer *out);

// out: {code, valid_for_seconds}, only for a site the login is saved for. The caller verified the person.
int32_t rkvp_one_time_code(const RkvpVault *vault, const char *record_id, const char *service_url, RkvpBuffer *out);

// request_json: {services?: [url], codes_only?: bool}. out: {entries: [{record_id, title, user, origin, has_password,
// has_one_time_code}]}. Names only.
int32_t rkvp_login_entries(const RkvpVault *vault, const char *request_json, RkvpBuffer *out);

// signal_json: {"kind":"unknown",rp_id,credential_id} or {"kind":"all_accepted",rp_id,user_handle,credential_ids}, or
// {"kind":"renamed",rp_id,user_handle,name}.
int32_t rkvp_signal_queue(const char *vault_path, const char *signal_json);

// Getting in (request_json.op: "site_begin", "site_finish", "sign_in", "cf_begin", "cf_finish", "recover", "wipe").
// site_begin {} answers {url, pending}: open url in the person's browser. site_finish {returned_url, pending} answers
// {signed_in}, which sign_in {vault_path, state_path, signed_in, master_password} and rkvp_join_begin take.
// cf_begin {client_id, redirect_uri} answers {url, pending}; cf_finish {callback_url, pending} answers {proof}, which
// recover takes. pending, signed_in and proof are secrets: never shown or logged. out: {screen, ...}; a refusal is the screen
// "refused" with code and message. Blocks: never on the main thread.
int32_t rkvp_phone_account(const char *request_json, RkvpBuffer *out);

// Pairing with another device. request_json: {vault_path, state_path, signed_in, invitation}.
typedef struct RkvpJoin RkvpJoin;
int32_t rkvp_join_begin(const char *request_json, RkvpJoin **out_join, RkvpBuffer *out);
int32_t rkvp_join_step(RkvpJoin *join, const char *typed_code, RkvpBuffer *out);
void rkvp_join_close(RkvpJoin *join);

// 1 when an unlocked app must lock. backgrounded_at is negative when the app was not away.
uint8_t rkvp_must_lock(uint64_t now, uint64_t last_activity, int64_t backgrounded_at);

// Defined by export_layout_abi!. request_json: {rp_id, client_data_hash, user_name, user_handle, algorithms,
// excluded} (base64url). out: {credential_id, attestation_object}.
int32_t rkvp_passkey_register(const char *vault_path, const uint8_t *root_key, size_t root_key_len,
                              const char *request_json, uint8_t user_verified, RkvpBuffer *out);

// Defined by export_layout_abi!. out: {trashed}.
int32_t rkvp_signals_apply(const char *vault_path, const uint8_t *root_key, size_t root_key_len, RkvpBuffer *out);

#ifdef __cplusplus
}
#endif

#endif
