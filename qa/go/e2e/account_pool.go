package e2e

import (
	"os"
	"strings"
	"testing"
)

// Only explicitly enrolled, disposable accounts may lend their app state to a
// sandbox. An empty list used to select the signed-in user's account.
func accountPool(t testing.TB) []string {
	t.Helper()
	var pool []string
	for _, name := range strings.Split(os.Getenv(product.AccountsVariable), ",") {
		if name = strings.TrimSpace(name); name != "" {
			pool = append(pool, name)
		}
	}
	if len(pool) == 0 {
		t.Fatalf("BLOCKED: %s has no enrolled disposable test accounts", product.AccountsVariable)
	}
	if product.ThrowawayVariable == "" || os.Getenv(product.ThrowawayVariable) != "1" {
		t.Fatalf("BLOCKED: %s must confirm that the enrolled accounts are disposable", product.ThrowawayVariable)
	}
	return pool
}
