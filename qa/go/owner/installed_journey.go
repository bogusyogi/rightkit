package owner

// Readback helpers for existing data and engine probes.

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/manifesttoml"
)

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

// InstalledEngine is the installed engine's executable: the environment variable env when set, else `[engine].binary`
// of this system in root's rightkit-qa.toml. It ends the test as blocked when neither names a file.
func InstalledEngine(t testing.TB, root, env string) string {
	t.Helper()
	engine := os.Getenv(env)
	if engine == "" {
		text, err := os.ReadFile(filepath.Join(root, "rightkit-qa.toml"))
		if err != nil {
			t.Fatalf("read the QA config: %v", err)
		}
		config, err := manifesttoml.Parse(string(text))
		if err != nil {
			t.Fatalf("parse the QA config: %v", err)
		}
		section, _ := config["engine"].(map[string]any)
		binaries, _ := section["binary"].(map[string]any)
		engine, _ = binaries[runtime.GOOS].(string)
	}
	if engine == "" {
		t.Fatalf("BLOCKED: set %s to the installed engine", env)
	}
	if _, err := os.Stat(engine); err != nil {
		t.Fatalf("find the installed engine: %v", err)
	}
	return engine
}
