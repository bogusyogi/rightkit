/* The app links the real mesh library; the package's tests have none. These definitions let the test bundles whose
   targets reach RightKitMeshLink link. A test that calls the mesh aborts here. No product contains this target. */
#include <stdlib.h>
#include "rightkit_mesh_ffi.h"

char *rkmesh_start(const char *state_dir, const char *relay_url_or_null, const char *device_name, const uint8_t *seed_32, const char *pair_alpn) { abort(); }
char *rkmesh_pair_begin(const char *uri) { abort(); }
char *rkmesh_pair_code(const char *pairing_id, const char *code) { abort(); }
char *rkmesh_pair_cancel(const char *pairing_id) { abort(); }
char *rkmesh_peers(void) { abort(); }
char *rkmesh_request(const char *peer, const char *alpn, const uint8_t *body, size_t body_len, uint32_t timeout_secs, uint8_t **out_body, size_t *out_len) { abort(); }
char *rkmesh_stream_open(const char *peer, const char *alpn, const uint8_t *body, size_t body_len) { abort(); }
char *rkmesh_stream_next(uint64_t stream_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len) { abort(); }
char *rkmesh_stream_close(uint64_t stream_id) { abort(); }
char *rkmesh_peer_state(const char *peer) { abort(); }
char *rkmesh_circle_sync(const char *peer) { abort(); }
char *rkmesh_note_addrs(const char *peer, const char *addrs) { abort(); }
char *rkmesh_unpair(const char *peer) { abort(); }
char *rkmesh_wipe_notice(const char *issuer, const char *notice_json) { abort(); }
char *rkmesh_wipe_ack(const char *order_json, const char *erased_json) { abort(); }
char *rkmesh_stop(void) { abort(); }
void rkmesh_free_string(char *s) { abort(); }
void rkmesh_free_bytes(uint8_t *p, size_t len) { abort(); }
char *rkmesh_term_public_key(const uint8_t *seed_32) { abort(); }
char *rkmesh_term_host_key(const char *request_json) { abort(); }
char *rkmesh_term_sessions(const char *request_json, const uint8_t *seed_32) { abort(); }
char *rkmesh_term_open(const char *request_json, const uint8_t *seed_32) { abort(); }
char *rkmesh_term_next(uint64_t terminal_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len) { abort(); }
char *rkmesh_term_input(uint64_t terminal_id, const uint8_t *bytes, size_t len) { abort(); }
char *rkmesh_term_resize(uint64_t terminal_id, uint16_t cols, uint16_t rows) { abort(); }
char *rkmesh_term_close(uint64_t terminal_id) { abort(); }
char *rkmesh_desk_start(const char *peer, const char *alpn) { abort(); }
char *rkmesh_desk_next(uint64_t desktop_id, uint32_t timeout_ms, uint8_t **out_body, size_t *out_len) { abort(); }
char *rkmesh_desk_command(uint64_t desktop_id, const char *command) { abort(); }
