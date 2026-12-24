package daemon

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"runtime"
	"strings"
	"testing"
	"time"
)

type skipper struct{ skipped string }

func (s *skipper) Helper() {}
func (s *skipper) Skip(args ...any) {
	s.skipped = fmt.Sprint(args...)
	runtime.Goexit()
}

func TestTheUsersSuiteIsNotReachedWithoutTheOptIn(t *testing.T) {
	t.Setenv("RK_TEST_OPT_IN", "")
	s := &skipper{}
	returned := false
	done := make(chan struct{})
	go func() {
		defer close(done)
		_, _ = ConnectDefault(s, "RK_TEST_OPT_IN", "no-such-service", "test")
		returned = true
	}()
	<-done
	if returned || !strings.Contains(s.skipped, "BLOCKED") || !strings.Contains(s.skipped, "RK_TEST_OPT_IN=1") {
		t.Errorf("went on %v, skipped %q", returned, s.skipped)
	}
}

// madeUpHost is a service on a made-up suite that answers each request with answer. heard gets the frames it was sent
// and is closed once the client has hung up.
func madeUpHost(t *testing.T, answer string) (ConnectOptions, <-chan string) {
	t.Helper()
	suite, err := SuiteAt(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(suite.ServiceDir("made-up"), 0o700); err != nil {
		t.Fatal(err)
	}
	record := `{"protocol_major":1,"protocol_minor":0,"role":"app","pid":1,"endpoint":"made-up"}`
	if err := os.WriteFile(suite.RecordPath("made-up"), []byte(record), 0o600); err != nil {
		t.Fatal(err)
	}
	heard := make(chan string, 8)
	dial := func(string) (*Conn, error) {
		fromClient, toHost := io.Pipe()
		fromHost, toClient := io.Pipe()
		go func() {
			defer close(heard)
			defer toClient.Close()
			lines := bufio.NewScanner(fromClient)
			for reply := `{"ok":true}`; lines.Scan(); reply = answer {
				heard <- lines.Text()
				if _, err := io.WriteString(toClient, reply+"\n"); err != nil {
					return
				}
			}
		}()
		return &Conn{Reader: fromHost, Writer: toHost, Shutdown: func() {
			_ = toHost.Close()
			_ = fromHost.Close()
		}}, nil
	}
	return ConnectOptions{Suite: suite, Service: "made-up", App: "tester", Deadline: time.Minute, Dial: dial}, heard
}

func all(heard <-chan string) []map[string]any {
	var frames []map[string]any
	for line := range heard {
		frame := map[string]any{}
		_ = json.Unmarshal([]byte(line), &frame)
		frames = append(frames, frame)
	}
	return frames
}

func TestAnOrderIsOneRequestThenAHangUp(t *testing.T) {
	options, heard := madeUpHost(t, `{"type":"response","id":0,"ok":true,"result":{"done":1}}`)
	result, err := orderWith(options, "dom", map[string]any{"selector": "body"})
	if err != nil || string(result) != `{"done":1}` {
		t.Fatalf("result %s, %v", result, err)
	}
	frames := all(heard)
	if len(frames) != 2 || frames[0]["app"] != "tester" || frames[1]["method"] != "dom" {
		t.Fatalf("frames %v", frames)
	}
	if params, _ := frames[1]["params"].(map[string]any); params["selector"] != "body" {
		t.Errorf("params %v", frames[1]["params"])
	}
}

func TestARefusedOrderKeepsItsCode(t *testing.T) {
	options, heard := madeUpHost(t, `{"type":"response","id":0,"ok":false,"error":{"code":"tool_not_allowed","message":"no"}}`)
	_, err := orderWith(options, "dom", nil)
	if !RefusedWith(err, "tool_not_allowed") || RefusedWith(err, "bad_request") {
		t.Errorf("refusal %v", err)
	}
	all(heard)
}

func TestAnOrderToNoServiceIsAnError(t *testing.T) {
	suite, err := SuiteAt(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if reply, err := Order(suite, "made-up", "tester", "dom", nil); err == nil {
		t.Errorf("answered %s", reply)
	}
}
