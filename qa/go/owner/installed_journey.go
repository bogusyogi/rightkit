package owner

// Readback helpers for existing data and engine probes.

import "testing"

// RequireHealth ends the test unless app's owner door answers in an owner session, for name.
func RequireHealth(t testing.TB, app *App, name string) {
	t.Helper()
	health, err := app.Health("")
	if err != nil {
		t.Fatalf("the owner door reports health: %v", err)
	}
	if !health.OwnerSession {
		t.Fatal("the owner door did not report an owner session")
	}
	if health.App != name {
		t.Fatalf("the owner door answers for `%s`, not `%s`", health.App, name)
	}
}
