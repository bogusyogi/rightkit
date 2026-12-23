// Package pathsafe holds the path-containment checks shared by plugin
// validation and the gates: a path that is absolute, UNC, drive-relative or
// climbs with ".." cannot stay inside a bounded root, and a path that passes
// through a symlink can leave it while looking contained.
package pathsafe

import (
	"path/filepath"
	"regexp"
	"strings"
)

var (
	placeholder     = regexp.MustCompile(`\$\{[A-Z_]+\}`)
	parentSegment   = regexp.MustCompile(`(^|[\\/])\.\.(?:[\\/]|$)`)
	windowsAbsolute = regexp.MustCompile(`^[a-zA-Z]:[\\/]`)
	drivePrefix     = regexp.MustCompile(`^[a-zA-Z]:`)
)

func contained(candidate, root string) bool {
	return candidate == root || strings.HasPrefix(candidate, root+string(filepath.Separator))
}

func windowsDriveRelative(value string) bool {
	return drivePrefix.MatchString(value) && !windowsAbsolute.MatchString(value)
}

// ResolvesOutsideRoot reports whether candidate, resolved against root, lands
// outside root either as written or after symlinks are followed. A path that
// does not exist yet is judged as written.
func ResolvesOutsideRoot(candidate, root string) bool {
	absRoot, err := filepath.Abs(root)
	if err != nil {
		return true
	}
	resolved := candidate
	if !filepath.IsAbs(resolved) {
		resolved = filepath.Join(absRoot, candidate)
	}
	resolved = filepath.Clean(resolved)
	if !contained(resolved, absRoot) {
		return true
	}
	realRoot, err := filepath.EvalSymlinks(absRoot)
	if err != nil {
		return false
	}
	realCandidate, err := filepath.EvalSymlinks(resolved)
	if err != nil {
		return false
	}
	return !contained(realCandidate, realRoot)
}

// IsBareToken reports whether value is a program name resolved through PATH
// ("node"), with no path shape to contain.
func IsBareToken(value string) bool {
	return value != "" && !strings.ContainsAny(value, `\/`) && !drivePrefix.MatchString(value)
}

// HasPlaceholder reports whether value carries a ${NAME} token.
func HasPlaceholder(value string) bool { return placeholder.MatchString(value) }

// DescribeHazard names the hazard in a raw path-shaped string, or returns "".
func DescribeHazard(value string) string {
	switch {
	case value == "":
		return ""
	case strings.HasPrefix(value, `\\`):
		return "UNC path"
	case windowsAbsolute.MatchString(value):
		return "absolute (drive-letter) path"
	case windowsDriveRelative(value):
		return "drive-relative path"
	case strings.HasPrefix(value, "/"):
		return "absolute path"
	case parentSegment.MatchString(value):
		return "parent-directory ('..') traversal"
	}
	return ""
}
