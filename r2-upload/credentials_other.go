//go:build !windows

package r2upload

func windowsCredential(string, string) string { return "" }
