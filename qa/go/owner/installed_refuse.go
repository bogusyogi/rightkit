package owner

import (
	"path/filepath"
)

// Installed application roots are never valid test targets.
func decideInstalled(kind osKind, what, candidate string, roots []string) error {
	if root, under := installedRootOf(kind, candidate, roots); under {
		return errf("QA refuses %s %s inside %s. Use the private dev entry.", what, candidate, root)
	}
	return nil
}

// canonicalText resolves symlinks in the longest existing prefix of path and appends the rest.
func canonicalText(path string) string {
	base := path
	var tail []string
	for {
		if r, err := filepath.EvalSymlinks(base); err == nil {
			if abs, err := filepath.Abs(r); err == nil {
				r = plainPathText(abs)
			}
			for i := len(tail) - 1; i >= 0; i-- {
				r = filepath.Join(r, tail[i])
			}
			return r
		}
		parent := filepath.Dir(base)
		if parent == base || parent == "." || parent == "" {
			return path
		}
		tail = append(tail, filepath.Base(base))
		base = parent
	}
}

// RefuseInstalled is installed::refuse_installed: refuse path (a bundle or executable about to be
// launched) when it is under an installed-apps location. what names
// the thing in the message. productDirs are the declared product folders (QaConfig.InstalledDirs).
func RefuseInstalled(path, what string, productDirs []string) error {
	kind := currentOS()
	var roots []string
	for _, r := range installedRootsWith(kind, osLookup, homeFromEnv(osLookup), productDirs) {
		roots = append(roots, canonicalText(r))
	}
	return decideInstalled(kind, what, canonicalText(path), roots)
}
