package engine

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"github.com/bogusyogi/rightapp/qa/internal/testapp"
	"github.com/bogusyogi/rightkit/qa/go/installed"
	"github.com/bogusyogi/rightkit/qa/go/journeys"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func TestMain(m *testing.M) {
	flag.Parse()
	journeys.RefuseTimeout("RIGHTAPP_QA")
	os.Exit(m.Run())
}

const arm = "RIGHTAPP_QA"

func TestEngine(t *testing.T) {
	journeys.Gate(t, arm, "private tester not requested")
	r, err := testapp.New(false)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if r.Safe {
			if err := r.Cleanup(); err != nil {
				t.Error(err)
			}
		}
	})
	// Every invocation is the private entry, which refuses an unmarked data root.
	r.Safe = true
	cli := func(wantCode int, args ...string) map[string]any {
		t.Helper()
		raw, err := testapp.Command(r.Exe, append([]string{"--qa-engine"}, args...)...)
		code := 0
		if err != nil {
			if exit, ok := err.(*exec.ExitError); ok {
				code = exit.ExitCode()
			} else {
				t.Fatal(err)
			}
		}
		if code != wantCode {
			t.Fatalf("CLI %v: exit %d, want %d", args, code, wantCode)
		}
		var result map[string]any
		if err := json.Unmarshal(raw, &result); err != nil {
			t.Fatalf("CLI JSON: %v", err)
		}
		return result
	}
	doctor := cli(0, "doctor")
	if doctor["ok"] != true || doctor["version"] != "0.1.0" ||
		filepath.Clean(fmt.Sprint(doctor["app_data"])) != filepath.Join(r.Scratch, "data") {
		t.Fatal("doctor did not report the private data root and version")
	}
	echo := cli(0, "echo", "--input", `{"n":1,"s":"kept"}`)
	if echo["n"] != float64(1) || echo["s"] != "kept" {
		t.Fatal("CLI echo changed its input")
	}
	unknown := cli(2, "frobnicate")
	detail, ok := unknown["error"].(map[string]any)
	if !ok || detail["code"] != "unknown_command" {
		t.Fatal("unknown command was not refused")
	}
	contract := cli(0, "contract")
	if contract["schema"] != "rightkit-agent-tools/app-contract/1" || contract["contract_version"] != float64(2) {
		t.Fatal("the CLI contract changed")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	malformed := exec.CommandContext(ctx, r.Exe, "--qa-engine", "echo", "--input", "{not json")
	err = malformed.Run()
	cancel()
	exit, ok := err.(*exec.ExitError)
	if !ok || exit.ExitCode() != 2 {
		t.Fatal("malformed input was not refused with exit 2")
	}

	r.Safe = false
	engine, err := installed.StartTestEngine(t, installed.EngineOptions{Program: r.Exe, Args: []string{"--qa-engine"}})
	if err != nil {
		t.Fatalf("start private sidecar: %v", err)
	}
	t.Cleanup(func() {
		record, err := engine.Stop(installed.StopOptions{Reason: "journey finished", NoBrowser: true})
		if err != nil || !record.Clean() {
			t.Errorf("sidecar did not stop cleanly: %v", err)
			return
		}
		r.Safe = true
	})
	ctx, cancel = context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	hello, err := engine.Hello(ctx)
	if err != nil || hello.Engine != "rightapp-engine" || hello.Version != "0.1.0" {
		t.Fatalf("sidecar hello: %v", err)
	}
	reply, err := engine.Call(ctx, "echo", map[string]any{"n": 1, "s": "kept"})
	var echoed map[string]any
	if err != nil || json.Unmarshal(reply, &echoed) != nil || echoed["n"] != float64(1) || echoed["s"] != "kept" {
		t.Fatalf("sidecar echo: %v", err)
	}
}
