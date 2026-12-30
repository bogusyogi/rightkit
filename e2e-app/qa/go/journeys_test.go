//go:build darwin || windows

package rke2eqa

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/journeys"
	"github.com/bogusyogi/rightkit/qa/go/proc"
	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

var suite *rightctl.Suite

// Gate drops .gate-inputs after a build. The supervised journey runs later.
func fixtureInputs() (map[string]string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute) // Gate took 48 s for one answer on a busy Dell
	defer cancel()
	output := func(program string, args ...string) ([]byte, error) {
		cmd := exec.CommandContext(ctx, program, args...)
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		cmd.WaitDelay = time.Second
		return cmd.Output()
	}
	head, err := output("git", "rev-parse", "--verify", "HEAD")
	if err != nil {
		return nil, fmt.Errorf("resolve checkout commit: %w", err)
	}
	top, err := output("git", "rev-parse", "--show-toplevel")
	if err != nil {
		return nil, fmt.Errorf("resolve checkout root: %w", err)
	}
	commit := strings.TrimSpace(string(head))
	root := strings.TrimRight(string(top), "\r\n")
	paths := make(map[string]string)
	for _, group := range []struct {
		workspace string
		names     []string
	}{
		{"e2e-app", []string{"rke2e-dev", "rke2e-engine"}},
		{"rightkit-agent-tools", []string{"right-ctl"}},
	} {
		raw, err := output("gate", "stored", root, "--commit", commit, "--to", "build", "--workspace", group.workspace)
		if err != nil {
			return nil, fmt.Errorf("read Gate outputs for %s: %w", group.workspace, err)
		}
		record, err := gateoutput.ParseRecord(bytes.NewReader(raw))
		if err != nil {
			return nil, err
		}
		if err := record.CheckJourneyBuild(group.workspace); err != nil {
			return nil, err
		}
		for _, name := range group.names {
			ref := group.workspace + "/release/" + name
			if runtime.GOOS == "windows" {
				ref += ".exe"
			}
			r, err := gateoutput.Resolve(record, commit, ref, func(p string) (io.ReadCloser, error) { return os.Open(p) })
			if err != nil {
				return nil, err
			}
			paths[name] = r.Path
		}
	}
	return paths, nil
}

func TestMain(m *testing.M) {
	flag.Parse()
	journeys.RefuseTimeout("RKE2E_QA")
	if !journeys.Armed("RKE2E_QA") {
		suite = rightctl.NewSuite(rightctl.Config{})
		os.Exit(suite.Run(m))
	}
	paths, err := fixtureInputs()
	if err != nil {
		fmt.Fprintln(os.Stderr, "BLOCKED:", err)
		os.Exit(1)
	}
	dev, engine, ctl := paths["rke2e-dev"], paths["rke2e-engine"], paths["right-ctl"]
	if err := os.Setenv("RKE2E_ENGINE_BIN", engine); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	// RKE2E_EVIDENCE is an existing folder that keeps the pictures of a passing run too.
	kept := os.Getenv("RKE2E_EVIDENCE")
	evidence, err := os.MkdirTemp(kept, "rke2e-journeys-")
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	suite = rightctl.NewSuite(rightctl.Config{
		App: "rke2e", RightCtl: ctl, AppExe: dev, EvidenceRoot: evidence,
		CloseMargin: 6 * time.Minute,
	})
	code := suite.Run(m)
	// Evidence contains only this fixture's UI. Keep failed runs for diagnosis.
	if code == 0 && kept == "" {
		_ = os.RemoveAll(evidence)
	} else {
		fmt.Fprintln(os.Stderr, "journey pictures:", evidence)
	}
	os.Exit(code)
}

func open(t *testing.T) *rightctl.Session {
	t.Helper()
	journeys.Gate(t, "RKE2E_QA", "RkE2E journeys protect and restore the fixture's data")
	s, _ := suite.Session(t, t.Name())
	return s
}

const legal = `[data-testid="onboarding-legal"]`
const platform = `[data-testid="platform"]`

func agreeIfNeeded(s *rightctl.Session) {
	s.Until("setup or home is visible", 30*time.Second, func() bool {
		return s.Count(legal) > 0 || s.Count(platform) > 0
	})
	if s.Count(legal) == 0 {
		s.See(platform)
		return
	}
	s.See(legal)
	s.Click(legal + ` input[value="individual"]`)
	s.Click(legal + ` input[type="checkbox"]`)
	s.Click(legal + " .rk-legal-gate__agree")
	s.See(platform)
}

func TestAppLaunch(t *testing.T) {
	s := open(t)
	agreeIfNeeded(s)
	s.Click(`[data-testid="run-doctor"]`)
	s.Until("engine doctor appears", 30*time.Second, func() bool {
		return strings.Contains(strings.Join(s.Texts(`[data-testid="doctor"]`), " "), "rke2e-engine")
	})
	s.Screenshot("doctor")
	s.Restart()
	s.See(platform)
	s.None(legal, "accepted legal gate returned after restart")
	s.BaselineVerified()
}

func TestFirstRun(t *testing.T) {
	s := open(t)
	s.See(legal + `[data-variant="first-run"] .rk-legal-gate__agree`)
	button := s.One(legal + " .rk-legal-gate__agree")
	if !button.State.Disabled {
		t.Fatal("legal acceptance must require agreement")
	}
	s.Screenshot("first-run")
	agreeIfNeeded(s)
	s.Restart()
	s.See(platform)
	s.None(legal, "accepted legal gate returned after restart")
	s.BaselineVerified()
}

func cli(t *testing.T, engine string, args ...string) (int, map[string]any) {
	t.Helper()
	result, err := proc.Run(t, proc.Owned(proc.NewCommand(engine).Args(args...)), nil,
		proc.NewRunOptions(5*time.Minute).WithStdoutCap(8*1024*1024))
	if err != nil || result.TimedOut || result.Stdout.Truncated {
		t.Fatalf("engine command did not finish: %v", err)
	}
	code, ok := result.Status.Code().Get()
	if !ok {
		t.Fatal("engine did not report an exit code")
	}
	var data map[string]any
	if len(result.Stdout.Bytes) > 0 {
		if err := json.Unmarshal(result.Stdout.Bytes, &data); err != nil {
			t.Fatalf("engine returned invalid JSON: %v", err)
		}
	}
	return int(code), data
}

func TestEngineContract(t *testing.T) {
	s := open(t)
	engine := os.Getenv("RKE2E_ENGINE_BIN")
	code, doctor := cli(t, engine, "doctor")
	if code != 0 || doctor["ok"] != true || doctor["version"] != "0.1.0" ||
		!strings.Contains(fmt.Sprint(doctor["app_data"]), "rke2e") {
		t.Fatal("doctor contract changed")
	}
	code, echo := cli(t, engine, "echo", "--input", "{\"n\":1,\"s\":\"kept\"}")
	if code != 0 || echo["n"] != float64(1) || echo["s"] != "kept" {
		t.Fatal("echo changed its input")
	}
	code, unknown := cli(t, engine, "frobnicate")
	detail, _ := unknown["error"].(map[string]any)
	if code != 2 || detail["code"] != "unknown_command" {
		t.Fatal("unknown command was not refused")
	}
	code, contract := cli(t, engine, "contract")
	if code != 0 || contract["schema"] != "rightkit-agent-tools/app-contract/1" ||
		contract["contract_version"] != float64(2) {
		t.Fatal("CLI contract changed")
	}
	code, _ = cli(t, engine, "echo", "--input", "{not json")
	if code != 2 {
		t.Fatal("malformed input was not refused")
	}
	code, probes := cli(t, engine, "probe", "all")
	if code != 0 || probes["failed"] != float64(0) {
		t.Fatal("one or more RightKit probes failed")
	}
	s.Until("setup or home is visible", 30*time.Second, func() bool {
		return s.Count(legal) > 0 || s.Count(platform) > 0
	})
	s.BaselineVerified()
}
