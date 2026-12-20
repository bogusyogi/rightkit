package owner

import (
	"path/filepath"
	"strings"
)

// Installed-QA refusal (installed.rs refuse_installed): QA never launches an installed app unless
// installed-QA mode is on.

// StageEnv is the variable `right-release qa --stage <stage>` sets for the QA runner;
// StageInstalled is its value for installed-QA mode.
const (
	StageEnv       = "RIGHT_RELEASE_QA_STAGE"
	StageInstalled = "installed"
)

// installedModeWith is installed_mode_with: StageEnv is "installed" (any case, trimmed).
func installedModeWith(lookup func(string) (string, bool)) bool {
	v, ok := lookup(StageEnv)
	return ok && strings.EqualFold(strings.TrimSpace(v), StageInstalled)
}

// decideInstalled is installed::decide: an error when candidate is under a root and installed-QA
// mode is off.
func decideInstalled(kind osKind, what, candidate string, roots []string, installedQA bool) error {
	if installedQA {
		return nil
	}
	root, under := installedRootOf(kind, candidate, roots)
	if !under {
		return nil
	}
	return errf("QA refuses %s %s: it is inside the installed-apps location %s. QA drives dev or QA builds, never an installed app. "+
		"To run against an installed app on purpose, use installed-QA mode: run `right-release qa --stage installed`, which sets %s=%s; nothing was launched",
		what, candidate, root, StageEnv, StageInstalled)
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
// launched) when it is under an installed-apps location and installed-QA mode is off. what names
// the thing in the message. productDirs are the declared product folders (QaConfig.InstalledDirs).
func RefuseInstalled(path, what string, productDirs []string) error {
	if installedModeWith(osLookup) {
		return nil
	}
	kind := currentOS()
	var roots []string
	for _, r := range installedRootsWith(kind, osLookup, homeFromEnv(osLookup), productDirs) {
		roots = append(roots, canonicalText(r))
	}
	return decideInstalled(kind, what, canonicalText(path), roots, false)
}
