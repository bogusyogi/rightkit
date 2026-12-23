// Package pageaudit is the Go form of page_audit.rs, the parts journeys use: the platform prefix
// of evidence file names and the state slug.
package pageaudit

import (
	"runtime"
	"strings"
)

// OsName is "macos", "windows" or runtime.GOOS elsewhere.
func OsName() string {
	if runtime.GOOS == "darwin" {
		return "macos"
	}
	return runtime.GOOS
}

// Slugify is a lower-case ASCII slug: runs of non-alphanumerics become one "-".
func Slugify(text string) string {
	parts := strings.FieldsFunc(text, func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9')
	})
	return strings.ToLower(strings.Join(parts, "-"))
}
