//go:build unix

package rightctl_test

import (
	"bufio"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/programs"
)

// demoHost is a host of the demo service on a folder of its own that answers every order with reply. ask runs one order
// and returns what the host was sent. The checks under test are the same program code on Windows, where this needs a pipe.
func demoHost(t *testing.T, reply map[string]any) (ask func(args ...string) (programs.Out, map[string]any)) {
	t.Helper()
	// A socket's path may have about 100 letters, fewer than a test's own folder has on a Mac.
	root, err := os.MkdirTemp("/tmp", "rk")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(root) })
	if root, err = filepath.EvalSymlinks(root); err != nil {
		t.Fatal(err)
	}
	suite, err := daemon.SuiteAt(root)
	if err != nil {
		t.Fatal(err)
	}
	const service = "rightkit.agent.demo"
	if err := os.MkdirAll(suite.ServiceDir(service), 0o700); err != nil {
		t.Fatal(err)
	}
	endpoint := filepath.Join(root, "s")
	listener, err := net.Listen("unix", endpoint)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = listener.Close() })
	record := fmt.Sprintf(`{"protocol_major":1,"protocol_minor":0,"service":%q,"role":"app","rank":0,"pid":%d,"endpoint":%q}`, service, os.Getpid(), endpoint)
	if err := os.WriteFile(suite.RecordPath(service), []byte(record), 0o600); err != nil {
		t.Fatal(err)
	}
	orders := make(chan map[string]any, 8)
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				in := bufio.NewReader(conn)
				for {
					line, err := daemon.ReadFrame(in, daemon.FrameLimit)
					if err != nil {
						return
					}
					var order map[string]any
					if json.Unmarshal(line, &order) != nil {
						return
					}
					answer := map[string]any{"type": "hello", "ok": true}
					if order["type"] == "request" {
						orders <- order
						answer = map[string]any{"type": "response", "id": order["id"]}
						for key, value := range reply {
							answer[key] = value
						}
					}
					frame, err := daemon.EncodeFrame(answer, daemon.FrameLimit)
					if err != nil {
						return
					}
					if _, err := conn.Write(frame); err != nil {
						return
					}
				}
			}()
		}
	}()
	return func(args ...string) (programs.Out, map[string]any) {
		t.Helper()
		out := programs.Run(t, exec.Command(programs.Path(t, "right-ctl"), append([]string{"--suite-root", root, "--journal", filepath.Join(root, "journal"), "demo"}, args...)...))
		if text, err := os.ReadFile(filepath.Join(root, "journal")); err == nil && strings.Contains(string(text), "s3cr3t") {
			t.Error("the token is in the journal")
		}
		select {
		case order := <-orders:
			return out, order
		default:
			return out, nil
		}
	}
}

func good(result any) map[string]any { return map[string]any{"ok": true, "result": result} }

// What the agent wrote reaches the host as it was written: text stays text even when it looks like a number.
func TestDemoArgumentsReachTheHostAsWritten(t *testing.T) {
	ask := demoHost(t, good(map[string]any{"receipt_id": "r1"}))
	for _, args := range [][]string{
		{"act", "token=123", "text=1e3", "ref=e1", "op=type", "count=2"},
		{"act", `{"token":"123","text":"1e3","ref":"e1","op":"type","count":2}`},
	} {
		out, order := ask(args...)
		if out.Code != 0 || order == nil {
			t.Fatalf("%q: exit %d, order %v: %s", args, out.Code, order, out.Stderr)
		}
		got, _ := json.Marshal(order["params"])
		if order["method"] != "demo.act" || string(got) != `{"count":2,"op":"type","ref":"e1","text":"1e3","token":"123"}` {
			t.Errorf("%q: the host was asked %v %s", args, order["method"], got)
		}
	}
}

// A target whose picture is not safe is refused, and so is every answer outside the contract.
func TestDemoAnswersOutsideTheContractAreRefused(t *testing.T) {
	element := map[string]any{"ref": "e1", "role": "button", "label": "Save", "ops": []string{"click"}}
	end := func(state string) map[string]any {
		return map[string]any{"ended": true, "bundle_id": "b1", "bundle_state": state}
	}
	for name, c := range map[string]struct {
		verb   string
		result map[string]any
		code   string
	}{
		"a safe picture":     {"snapshot", map[string]any{"capture_state": "safe", "elements": []any{element}}, ""},
		"a masked picture":   {"snapshot", map[string]any{"capture_state": "masked", "elements": []any{}}, "capture_unsafe"},
		"an unknown state":   {"snapshot", map[string]any{"capture_state": "unknown", "elements": []any{}}, "capture_unsafe"},
		"no state":           {"snapshot", map[string]any{"elements": []any{}}, "malformed_response"},
		"a complete bundle":  {"end", end("complete"), ""},
		"a killed bundle":    {"end", end("killed"), ""},
		"an uploaded bundle": {"end", end("uploaded"), "malformed_response"},
	} {
		out, _ := demoHost(t, good(c.result))(c.verb, "token=t")
		if (out.Code == 0) != (c.code == "") || !strings.Contains(out.Stderr, c.code) {
			t.Errorf("%s: exit %d, want %q: %s", name, out.Code, c.code, out.Stderr)
		}
	}
}

// The host's own reason reaches the agent, and the session's token is in no output and no journal.
func TestDemoRefusalsKeepTheirCodeAndNeverShowTheToken(t *testing.T) {
	for _, code := range []string{"demo_disabled", "consent_denied", "invalid_token", "session_ended", "session_killed", "unknown_app",
		"not_armed", "permission_missing", "target_blocked", "capture_unsafe", "invalid_arguments", "service_unavailable"} {
		ask := demoHost(t, map[string]any{"ok": false, "error": map[string]any{"code": code, "message": "no"}})
		out, order := ask("end", "token=s3cr3t")
		if order == nil || out.Code == 0 || !strings.Contains(out.Stderr, `"`+code+`"`) {
			t.Errorf("%s: exit %d: %s", code, out.Code, out.Stderr)
		}
		if strings.Contains(out.Stdout+out.Stderr, "s3cr3t") {
			t.Errorf("%s: the token is in the output", code)
		}
	}
	ask := demoHost(t, good(map[string]any{"receipt_id": "r1"}))
	_, order := ask("act", "token=s3cr3t", "ref=e", "op=click")
	if order == nil {
		t.Fatal("the host was not asked")
	}
}
