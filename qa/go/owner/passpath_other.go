//go:build !windows && !darwin

package owner

// ownerPassDir: the owner-pass location exists on Windows and macOS only. On Linux the Rust
// runner mints its own pass (pass_mint::ensure_linux_pass), which is not ported.
func ownerPassDir() (string, bool) { return "", false }
