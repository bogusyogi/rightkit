//go:build !windows

package e2e

func platformEnv(home string) map[string]string { return nil }
