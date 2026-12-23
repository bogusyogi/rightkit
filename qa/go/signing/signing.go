// Package signing is the Go form of signing.rs, the parts journeys use: the signed binary the
// sign step selected.
package signing

import (
	"fmt"
	"os"
	"path/filepath"
)

// AppBinaryEnv names the signed main binary the sign step exported.
const AppBinaryEnv = "RIGHTKIT_QA_APP_BINARY"

// AppBinary is the value of AppBinaryEnv; false when unset or empty.
func AppBinary() (string, bool) {
	value := os.Getenv(AppBinaryEnv)
	return value, value != ""
}

// SelectedAppBinary is AppBinary as a canonical path; an error unless it is an absolute path to a
// file.
func SelectedAppBinary(product string) (string, error) {
	if path, ok := AppBinary(); ok && filepath.IsAbs(path) {
		if info, err := os.Stat(path); err == nil && info.Mode().IsRegular() {
			return filepath.EvalSymlinks(path)
		}
	}
	return "", fmt.Errorf("installed %s QA requires the selected executable", product)
}
