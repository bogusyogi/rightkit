package vaultscreen

import (
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// RequireNoVault ends a journey that creates a vault unless the window offers to create one. Nothing here removes a
// vault. password is the field the create form and a locked vault both show, confirm the field only the create form has,
// opened a control an open vault enables; folder is named in the message.
func RequireNoVault(t testing.TB, s *rightctl.Session, password, confirm, opened, folder string, limit time.Duration) {
	t.Helper()
	s.WaitFor(map[string]any{
		"anyOf": []map[string]any{{"selector": password}, {"selector": opened}},
		"state": "present",
	}, limit)
	offered, err := Count(s, confirm)
	if err != nil {
		t.Fatalf("read the vault's form: %v", err)
	}
	if offered == 0 {
		t.Fatalf("BLOCKED: the run's new data folder %s already holds a vault", folder)
	}
}
