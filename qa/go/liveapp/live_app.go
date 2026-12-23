// Package liveapp holds what a journey session against the owner's real installed app needs on top
// of package owner: the harness with kept evidence, the installed app's folders, recordings, and the
// text and wait helpers. The snapshot, the run lock and the launch are owner's.
package liveapp

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// LiveHarness is owner.TestHarness under the app's key. When config.KeepEvidenceEnv is set to 1 the
// evidence goes to a folder of its own, which the end of a passing test does not remove.
func LiveHarness(t owner.TestTB, config owner.LiveAppConfig) owner.Harness {
	t.Helper()
	h := owner.TestHarness(t, config, config.App+"-qa-")
	if config.KeepEvidenceEnv != "" && os.Getenv(config.KeepEvidenceEnv) == "1" {
		dir, err := os.MkdirTemp("", config.App+"-qa-evidence-")
		if err != nil {
			t.Fatalf("mark release evidence to keep: %v", err)
		}
		h.EvidenceRoot = dir
		t.Logf("evidence kept in %s", dir)
	}
	return h
}

// LiveDataRoot is the installed app's flat, machine-local data folder, from the account and never
// from the environment.
func LiveDataRoot(dataAppName string) string {
	base, err := localDataBase()
	if err != nil {
		panic("resolve the installed app-data root: " + err.Error())
	}
	return filepath.Join(base, dataAppName)
}

// RealSuiteRoot is the per-user suite root the installed app really uses.
func RealSuiteRoot() string {
	suite, err := daemon.PerUserDefault()
	if err != nil {
		panic("resolve the installed suite's shared-data root: " + err.Error())
	}
	return suite.Root()
}

// OwnerRecording is localDir/file when present, else qa/<app>/voice/file under the real suite root.
func OwnerRecording(localDir, app, file string) string {
	local := filepath.Join(localDir, file)
	if info, err := os.Stat(local); err == nil && info.Mode().IsRegular() {
		return local
	}
	return filepath.Join(RealSuiteRoot(), "qa", app, "voice", file)
}

// Occurrences counts needle in haystack, ignoring case, with whitespace collapsed in both.
func Occurrences(haystack, needle string) int {
	return strings.Count(strings.ToLower(Norm(haystack)), strings.ToLower(Norm(needle)))
}

// WordAfter is the word that follows the first marker; empty when there is none.
func WordAfter(text, marker string) string {
	parts := strings.Split(text, marker)
	if len(parts) < 2 {
		return ""
	}
	words := strings.Fields(parts[1])
	if len(words) == 0 {
		return ""
	}
	return words[0]
}

// PackageVersion is the version of package.json in appRoot.
func PackageVersion(appRoot string) (string, error) {
	text, err := os.ReadFile(filepath.Join(appRoot, "package.json"))
	if err != nil {
		return "", errors.New("package.json: " + err.Error())
	}
	var value any
	if err := json.Unmarshal(text, &value); err != nil {
		return "", errors.New("package.json json: " + err.Error())
	}
	object, isObject := value.(map[string]any)
	version, ok := object["version"].(string)
	if !isObject || !ok {
		return "", errors.New("package.json has no version")
	}
	return version, nil
}

// ReadableCopy copies source into dir under the same name, for an app that may not read the
// original. It fails the test when it cannot.
func ReadableCopy(t owner.TB, source, dir string) string {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatalf("create %s: %v", dir, err)
	}
	copied := filepath.Join(dir, filepath.Base(source))
	body, err := os.ReadFile(source)
	if err != nil {
		t.Fatalf("read %s: %v", source, err)
	}
	if err := writeAtomic(copied, body); err != nil {
		t.Fatalf("write %s: %v", copied, err)
	}
	return copied
}

func writeAtomic(path string, body []byte) error {
	temp, err := os.CreateTemp(filepath.Dir(path), ".copy-*")
	if err != nil {
		return err
	}
	_, err = temp.Write(body)
	if err == nil {
		err = temp.Sync()
	}
	err = errors.Join(err, temp.Close())
	if err == nil {
		err = os.Rename(temp.Name(), path)
	}
	if err != nil {
		return errors.Join(err, os.Remove(temp.Name()))
	}
	return nil
}

// Norm collapses every run of whitespace, newlines and non-breaking spaces too, to one space.
func Norm(text string) string { return strings.Join(strings.Fields(text), " ") }

// HasText is case-insensitive containment for rendered text, whose display headings may be
// upper-cased by CSS.
func HasText(haystack, needle string) bool {
	return strings.Contains(strings.ToLower(haystack), strings.ToLower(needle))
}

// WaitUntil polls probe every 120 ms until it returns true, and fails the test with what and the
// last error at the deadline. A probe that errors is retried.
func WaitUntil[T any](t owner.TB, what string, timeout time.Duration, probe func() (T, bool, error)) T {
	t.Helper()
	deadline := time.Now().Add(timeout)
	last := "no reading"
	for {
		value, ok, err := probe()
		if err != nil {
			last = err.Error()
		} else if ok {
			return value
		}
		if time.Now().After(deadline) {
			t.Fatalf("%s: timed out after %v; last: %s", what, timeout, last)
		}
		time.Sleep(120 * time.Millisecond)
	}
}
