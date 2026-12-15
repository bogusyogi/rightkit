package consumer

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestRealProducts(t *testing.T) {
	suffix := ""
	if runtime.GOOS == "windows" {
		suffix = ".exe"
	}
	rust, err := exec.Command(filepath.Join(".gate-inputs", "rust", "release", "rk_live"+suffix)).CombinedOutput()
	if err != nil || strings.TrimSpace(string(rust)) != "rust:live" {
		t.Fatalf("real Rust product: %v %s", err, rust)
	}
	frontend, err := exec.Command("node", filepath.Join(".gate-inputs", "frontend", "web", "app.mjs")).CombinedOutput()
	if err != nil || strings.TrimSpace(string(frontend)) != "frontend:live" {
		t.Fatalf("real frontend product: %v %s", err, frontend)
	}
	for _, name := range []string{"GH_TOKEN", "GITHUB_TOKEN"} {
		if _, found := os.LookupEnv(name); found {
			t.Fatalf("dispatch credential %s reached Go QA", name)
		}
	}
	file, err := os.OpenFile(os.Getenv("CI_ONLY_EVENTS"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0600)
	if err != nil {
		t.Fatal(err)
	}
	row, err := json.Marshal(map[string]any{"kind": "go-tested", "commit": os.Getenv("GATE_COMMIT"), "rust": strings.TrimSpace(string(rust)), "frontend": strings.TrimSpace(string(frontend))})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := file.Write(append(row, '\n')); err != nil {
		t.Fatal(err)
	}
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
}
