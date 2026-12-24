package liveapp

import (
	"os"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// IsRecording says whether path is a voice recording file.
func IsRecording(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

// RequireRecording fails the test as blocked unless the owner's voice clip is at path.
func RequireRecording(t owner.TB, path string) {
	t.Helper()
	if !IsRecording(path) {
		t.Fatalf("BLOCKED: the owner voice clip is missing: %s", path)
	}
}
