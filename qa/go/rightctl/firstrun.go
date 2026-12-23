package rightctl

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const (
	firstRunEnv = "RIGHTKIT_QA_FIRST_RUN"
	// firstRunMarker is in every dev program that knows a first run, and in its session's log.
	firstRunMarker = "rightkit-qa-host:first-run:v1"
)

// firstRunFolder names a folder that does not exist yet, for the dev app to create. A program that
// does not know a first run would start on the owner's data, so it is refused before it starts.
func firstRunFolder(appExe, evidence string) (string, error) {
	program, err := os.ReadFile(appExe)
	if err != nil {
		return "", fmt.Errorf("first run: %w", err)
	}
	if !bytes.Contains(program, []byte(firstRunMarker)) {
		return "", fmt.Errorf("first run: %s has no first run, so it is not started", appExe)
	}
	parent, err := os.MkdirTemp(evidence, "first-run-*")
	if err != nil {
		return "", fmt.Errorf("first run: %w", err)
	}
	return filepath.Join(parent, "app"), nil
}

// firstRunEnviron is env with folder as the first run's, or with none, whatever env said before.
func firstRunEnviron(env []string, folder string) []string {
	kept := slices.DeleteFunc(slices.Clone(env), func(entry string) bool {
		name, _, _ := strings.Cut(entry, "=")
		return strings.EqualFold(name, firstRunEnv)
	})
	if folder != "" {
		kept = append(kept, firstRunEnv+"="+folder)
	}
	return kept
}
