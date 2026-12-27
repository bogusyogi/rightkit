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
//    process's claim on the vault until rkvp_vault_close. On another thread, rkvp_vault_open, rkvp_save_login and
//    rkvp_passkey_create wait for that close. On the thread that holds the handle they answer RKVP_LOCKED at once.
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
#define RKVP_ABI_VERSION 5

// Status codes. Never renumbered or reused (the provider's Status).
enum {
    RKVP_OK = 0,
    RKVP_INVALID_ARGUMENT = 1,
    RKVP_NOT_FOUND = 2,              // no vault file at the path
    RKVP_UNLOCK_FAILED = 3,          // the root key, password or Secret Key does not open this vault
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
    RKVP_INTERNAL = 99
};

// An opaque vault handle.
typedef struct RkvpVault RkvpVault;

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

// Enrols this device: opens the vault file at `path` with the password and the printed Secret Key and writes the
// 32-byte Account Root Key to out_root_key, once. Seal it under the platform key, then rkvp_buffer_free it. Writes nothing.
int32_t rkvp_vault_enrol(const char *path, const char *password, const char *secret_key, RkvpBuffer *out_root_key);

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

// Creates and stores a passkey in the vault at `path` and writes {"response_json"}: the registration response.
// user_verified must be 1; any other value creates nothing. RKVP_LOCKED when this thread holds an open handle.
int32_t rkvp_passkey_create(const char *path, const uint8_t *root_key, size_t root_key_len, const char *caller_json,
                           const char *request_json, uint8_t user_verified, RkvpBuffer *out);

// A generated password as JSON {"password"} from options JSON (length, lower, upper, digits, symbols, exclude,
// allowed_symbols, avoid_ambiguous, min_lower, min_upper, min_digits, min_symbols; every member optional).
int32_t rkvp_generate_password(const char *options_json, RkvpBuffer *out);

// Zeroes and frees a buffer Rust returned, and sets it back to empty. NULL is ignored.
void rkvp_buffer_free(RkvpBuffer *buffer);

#ifdef __cplusplus
}
#endif

#endif
