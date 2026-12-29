//go:build !windows && !darwin

package owner

// ownerPassDir: no pass exists here, so the retired owner door stays shut.
func ownerPassDir() (string, bool) { return "", false }
