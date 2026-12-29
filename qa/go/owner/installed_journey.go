package owner

// The steps every journey on an installed app takes through the owner door.

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/manifesttoml"
)

// LaunchHidden launches the installed app of config hidden and muted on the owner's data, once ready is on the page, and
// returns it with the call that quits it and checks that its process is gone and its endpoint closed. The caller defers
// stop, so a failed journey checks it too; a second call does nothing.
func LaunchHidden(t testing.TB, config QaConfig, sc *Scenario, ready Locator) (app *App, stop func()) {
	t.Helper()
	binary, err := InstalledBinary(config)
	if err != nil {
		t.Fatalf("launch the app: resolve the installed app: %v", err)
	}
	spec := LaunchFromConfig(config, binary, sc.Scratch("run")).
		WithHidden(true).
		WithMute(true).
		WithFreshStart(false).
		WithReady(ready)
	app, err = Launch(spec, sc.Tracker(), DefaultGuards())
	if err != nil {
		t.Fatalf("launch the app: %v", err)
	}
	stopped := false
	return app, func() {
		if stopped {
			return
		}
		stopped = true
		report, err := app.Quit()
		if err != nil {
			t.Errorf("stop the app: %v", err)
			return
		}
		if !report.ProcessGone || !report.EndpointClosed {
			t.Errorf("app pid %d not fully stopped (process_gone=%t, endpoint_closed=%t)",
				report.PID, report.ProcessGone, report.EndpointClosed)
		}
	}
}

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
