//go:build windows

package owner

// processFingerprint is process::fingerprint on Windows: there is none (the Rust code returns
// None), so a pid is trusted on liveness alone.
func processFingerprint(pid uint32) (string, bool) { return "", false }
