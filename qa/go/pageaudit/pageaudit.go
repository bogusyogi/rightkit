// Package pageaudit is the Go form of page_audit.rs, the parts journeys use: the platform prefix
// of evidence file names.
package pageaudit

import "runtime"

// OsName is "macos", "windows" or runtime.GOOS elsewhere.
func OsName() string {
	if runtime.GOOS == "darwin" {
		return "macos"
	}
	return runtime.GOOS
}
