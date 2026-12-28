/* rightkit-mesh-ffi: C ABI of the device mesh for a phone (Joiner side of SAS pairing, plus one
 * request per stream to a paired device). Hand-written; keep in step with src/lib.rs.
 *
 * Every function that returns `char *` returns a NUL-terminated UTF-8 JSON object that the caller
 * frees with rkmesh_free_string. Success: {"ok":true, ...}. Failure: {"ok":false,"code":"...",
 * "message":"...","retryable":false}. All calls block; call them from a background thread. All
 * calls are thread-safe. Strings passed in are borrowed for the call. */
#ifndef RIGHTKIT_MESH_FFI_H
#define RIGHTKIT_MESH_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Start (or restart) the endpoint. `seed_32` points at exactly 32 bytes: the Ed25519 identity seed,
 * which is also the iroh secret key. It is read once, copied into memory that is wiped on stop, and
 * never written to disk; the caller wipes its own copy. `relay_url_or_null` is the relay to use, or
 * NULL to use the relay stored with the most recently paired computer (none: direct and local only).
 * `pair_alpn` is the protocol name the host serves its pairing on.
 * Result: {"ok":true,"endpointId":"<64 hex>","deviceId":"dev_..."} */
char *rkmesh_start(const char *state_dir, const char *relay_url_or_null, const char *device_name,
               const uint8_t *seed_32, const char *pair_alpn);

/* Begin pairing from a scanned URI (`<scheme>://pair?v=1&e=..&p=..&x=..&r=..&n=..`; any scheme).
 * Dials the host, runs the pairing up to the point where the user must type the code (no code when
 * the URI carries `s=`). A relay `r=` must be https, a dotted DNS name with an optional port, at most
 * 256 characters, else `invalid_relay` before any dial; a repeated field is `invalid_uri`.
 * Result: {"ok":true,"pairingId","hostName","hostDeviceId","hostPlatform","fingerprint",
 *          "expiresAtMs"} */
char *rkmesh_pair_begin(const char *uri);

/* Supply the code typed by the user and wait (up to the pairing's lifetime) for the host owner's
 * approval. A wrong code ends the pairing. Result: {"ok":true,"peer":{...}} */
char *rkmesh_pair_code(const char *pairing_id, const char *code);

/* Abandon a pairing. Result: {"ok":true} */
char *rkmesh_pair_cancel(const char *pairing_id);

/* Paired computers. Result: {"ok":true,"peers":[{"deviceId","endpointId","name","platform",
 * "relay","pairedAtMs"}]}
 * A `resumeError` object ({"code","message"}) is present once, when a pairing resumed after a
 * restart could not be saved. */
char *rkmesh_peers(void);

/* One request on one stream to a paired computer (`peer` is its deviceId) on `alpn`: the body is
 * written as is, then the sending side is finished; the response is read to the end of the stream.
 * Request and response are each at most 262144 bytes. `timeout_secs` bounds the wait for the
 * response (the connection wait is 15 s). On success *out_body / *out_len receive a buffer to free
 * with rkmesh_free_bytes; on failure they are NULL / 0. Result: {"ok":true,"length":N} */
char *rkmesh_request(const char *peer, const char *alpn, const uint8_t *body, size_t body_len,
                 uint32_t timeout_secs, uint8_t **out_body, size_t *out_len);

/* A long-lived stream to a paired computer on `alpn`, with the computer pushing frames. Frames are a
 * 4-byte big-endian length and the payload in each direction (each at most 262144 bytes); `body` is
 * sent as the first frame. Result: {"ok":true,"streamId":N} */
char *rkmesh_stream_open(const char *peer, const char *alpn, const uint8_t *body, size_t body_len);

/* Wait up to `timeout_ms` for the next pushed frame. Result: {"ok":true,"event":"frame","length":N}
 * with *out_body / *out_len set (free with rkmesh_free_bytes), or {"ok":true,"event":"timeout"}, or
 * {"ok":true,"event":"end"} (the stream is over and closed), or an error (the stream is closed). */
char *rkmesh_stream_next(uint64_t stream_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len);

/* Close a stream (also wakes a blocked rkmesh_stream_next with "end"). Result: {"ok":true} */
char *rkmesh_stream_close(uint64_t stream_id);

/* Terminal: SSH over the mesh's SSH tunnel to a paired computer. `request_json` has peer, alpn, user,
 * hostKey (OpenSSH line pinned by the caller), host ("unix"|"windows"), mode ("new"|"resume"),
 * session, cols, rows. `seed_32` is the phone's Ed25519 terminal seed; it is not stored. */
char *rkmesh_term_public_key(const uint8_t *seed_32);
char *rkmesh_term_host_key(const char *request_json);
char *rkmesh_term_sessions(const char *request_json, const uint8_t *seed_32);
char *rkmesh_term_open(const char *request_json, const uint8_t *seed_32);
/* {"ok":true,"event":"output","length":N} with *out_body / *out_len (free with rkmesh_free_bytes),
 * {"event":"state","state":"..."}, {"event":"timeout"} or {"event":"end"}. */
char *rkmesh_term_next(uint64_t terminal_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len);
char *rkmesh_term_input(uint64_t terminal_id, const uint8_t *bytes, size_t len);
char *rkmesh_term_resize(uint64_t terminal_id, uint16_t cols, uint16_t rows);
char *rkmesh_term_close(uint64_t terminal_id);

/* Last known state of a paired computer: "connecting", "direct", "relayed" or "offline" (no live
 * connection; the last attempt failed or none was made). Updated by requests and, every 3 seconds,
 * by each open stream, so a path change shows. Result: {"ok":true,"state":"..."} */
char *rkmesh_peer_state(const char *peer);

/* Ask the paired computer `peer` for its signed circle member list and the signed removals it
 * holds for this phone. The list is verified with the key this phone paired with and adds a
 * member only when an owner-check endorsement chain this phone trusts carries it, or, for a
 * device that joined by token or QR, a grant pair (an owner-check signed token grant plus the
 * admitting computer's device-key redemption, one joiner per pairing id; such a device never
 * gets can_admit); a list never removes a member it omits. A signed removal removes a host it covers (the computer that
 * introduced it, the owner of the key that endorsed it, or the host itself) and the host is not
 * added again. Retry-safe. Result: {"ok":true,"added":n,"removed":n} */
char *rkmesh_circle_sync(const char *peer);

/* Tell the mesh the direct addresses of the paired computer `peer` (comma-separated ip:port, at
 * most 8 are used; unparseable entries are skipped) and keep them for later connections. No usable
 * address is `invalid_request`. Result: {"ok":true} */
char *rkmesh_note_addrs(const char *peer, const char *addrs);

/* Forget a paired computer on this phone. The computer's owner revokes the phone on the computer.
 * Result: {"ok":true} */
char *rkmesh_unpair(const char *peer);

/* Check a wipe notice from the paired computer `issuer` (its deviceId). It is refused unless that
 * computer may revoke this phone, the notice names this phone and is unexpired, and it names exactly
 * the synced copies and the circle key. The caller erases what the order names, then calls
 * rkmesh_wipe_ack. Result: {"ok":true,"order":{"targetDeviceId","targetEndpoint","issuedMs",
 * "targets":[..]}} */
char *rkmesh_wipe_notice(const char *issuer, const char *notice_json);

/* The acknowledgement to send back for `order_json` (the "order" object above), given the targets
 * actually erased (a JSON array). Result: {"ok":true,"ack":{..},"complete":bool}; `complete` is
 * false when a target is still unerased. */
char *rkmesh_wipe_ack(const char *order_json, const char *erased_json);

/* Stop the endpoint and wipe the seed from memory. Result: {"ok":true} */
char *rkmesh_stop(void);

/* Remote desktop viewer. start: {"ok":true,"desktopId":N}. next: {"event":"path"|"control"|"stopped"|"timeout"},
 * or {"event":"frame","geometry":N} with *out_body / *out_len (free with rkmesh_free_bytes). */
char *rkmesh_desk_start(const char *peer, const char *alpn);
char *rkmesh_desk_next(uint64_t desktop_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len);
char *rkmesh_desk_command(uint64_t desktop_id, const char *command);

void rkmesh_free_string(char *s);
void rkmesh_free_bytes(uint8_t *p, size_t len);

#ifdef __cplusplus
}
#endif
#endif
