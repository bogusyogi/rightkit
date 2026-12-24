package appdriver

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// madeUpDoor is a suite whose one service names pid, with a dialer to its host; the host listens while *listening.
func madeUpDoor(t *testing.T, pid int) (daemon.ConnectOptions, *bool) {
	t.Helper()
	suite, err := daemon.SuiteAt(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(suite.ServiceDir("made-up"), 0o700); err != nil {
		t.Fatal(err)
	}
	record := fmt.Sprintf(`{"protocol_major":1,"protocol_minor":0,"role":"app","pid":%d,"endpoint":"made-up"}`, pid)
	if err := os.WriteFile(suite.RecordPath("made-up"), []byte(record), 0o600); err != nil {
		t.Fatal(err)
	}
	listening := true
	dial := func(string) (*daemon.Conn, error) {
		if !listening {
			return nil, errors.New("nobody listens")
		}
		fromClient, toHost := io.Pipe()
		fromHost, toClient := io.Pipe()
		go func() {
			defer toClient.Close()
			lines := bufio.NewScanner(fromClient)
			for lines.Scan() {
				if _, err := io.WriteString(toClient, `{"ok":true}`+"\n"); err != nil {
					return
				}
			}
		}()
		return &daemon.Conn{Reader: fromHost, Writer: toHost, Shutdown: func() {
			_ = toHost.Close()
			_ = fromHost.Close()
		}}, nil
	}
	return daemon.ConnectOptions{Suite: suite, Service: "made-up", App: "test", Deadline: time.Minute, Dial: dial}, &listening
}

func TestADoorNamesALivingProcessAndSaysWhetherItListens(t *testing.T) {
	options, _ := madeUpDoor(t, 0)
	if door, err := openDoor(options); err == nil || !strings.Contains(err.Error(), "names no process") {
		t.Errorf("process 0: %+v %v", door.PID, err)
	}
	options, listening := madeUpDoor(t, os.Getpid())
	door, err := openDoor(options)
	if err != nil || door.PID != uint32(os.Getpid()) || !door.Running() || !door.Listening() {
		t.Fatalf("an open door: pid %d, running %v, listening %v, %v", door.PID, door.Running(), door.Listening(), err)
	}
	*listening = false
	if door.Listening() {
		t.Error("a closed door listens")
	}
}

func TestHealthThatIsNotOkIsRefused(t *testing.T) {
	health, err := ReadHealth(fixedReply(`{"ok":true,"app":"made-up","ownerSession":true}`))
	if err != nil || health.App != "made-up" || !health.OwnerSession {
		t.Fatalf("a healthy answer: %+v %v", health, err)
	}
	for _, answer := range []string{`{"ok":false}`, `{}`, `[]`} {
		if _, err := ReadHealth(fixedReply(answer)); err == nil {
			t.Errorf("%s was read as healthy", answer)
		}
		failure, after := run(func(r owner.TB) { RequireHealth(r, fixedReply(answer)) })
		if after || !strings.Contains(failure, "answers health") {
			t.Errorf("%s: failure %q, went on %v", answer, failure, after)
		}
	}
}

// drawn is a shell that records every order; a wait it is asked for matches when matched.
type drawn struct {
	orders  []string
	last    map[string]any
	matched bool
}

func (d *drawn) Do(method string, params map[string]any) (json.RawMessage, error) {
	body, err := json.Marshal(params)
	if err != nil {
		return nil, err
	}
	d.orders, d.last = append(d.orders, method+" "+string(body)), params
	if method == "wait" {
		return json.RawMessage(fmt.Sprintf(`{"matched":%t}`, d.matched)), nil
	}
	return json.RawMessage(`{}`), nil
}
func (d *drawn) WaitFor(condition map[string]any, _ time.Duration) {
	d.orders = append(d.orders, fmt.Sprint("settle ", condition["selector"]))
}
func (d *drawn) Click(selector string) { d.orders = append(d.orders, "click "+selector) }
func (d *drawn) Wait(selector, state string, _ time.Duration) {
	d.orders = append(d.orders, "wait "+selector+" "+state)
}
func (d *drawn) Screenshot(name string) { d.orders = append(d.orders, "picture "+name) }

// inOrder says whether some order holds each part, one after another.
func inOrder(orders []string, parts ...string) bool {
	for _, order := range orders {
		if len(parts) != 0 && strings.Contains(order, parts[0]) {
			parts = parts[1:]
		}
	}
	return len(parts) == 0
}

func TestAShellOpensAPageAndWaitsForIt(t *testing.T) {
	s := &drawn{}
	Shell{Ready: "#shell"}.OpenPage(s, "home")
	want := []string{"click .rk-nav [data-nav-id=home]", "wait [data-page=home] present", "settle #shell"}
	if !slices.Equal(s.orders, want) {
		t.Errorf("orders %q, want %q", s.orders, want)
	}
}

func TestAShellChoosesAThemeFromThePalette(t *testing.T) {
	shell := Shell{Ready: "#shell", Within: 10 * time.Millisecond}
	s := &drawn{matched: true}
	if err := shell.SetTheme(s, "dark", ThemeOptions{PaletteShot: "palette"}); err != nil {
		t.Fatal(err)
	}
	if !inOrder(s.orders, "key ", "Appearance: Dark", "theme:dark", "picture palette", `"enter"`, "data-theme", "settle #shell") {
		t.Errorf("orders %q", s.orders)
	}
	s = &drawn{}
	if err := shell.SetTheme(s, "dark", ThemeOptions{}); err == nil || inOrder(s.orders, "settle #shell") {
		t.Errorf("a palette that never shows: %v after %q", err, s.orders)
	}
}

func TestAShellScrollsAndMovesInsideTheWindow(t *testing.T) {
	shell := Shell{Ready: "#shell"}
	s := &drawn{}
	if err := shell.ScrollPage(s, 1000, 800, -5); err != nil {
		t.Fatal(err)
	}
	x, _ := s.last["x"].(float64)
	y, _ := s.last["y"].(float64)
	if !inOrder(s.orders, "wheel ", "settle #shell") || s.last["dy"] != float64(-5) || x <= 500 || x >= 1000 || y <= 400 || y >= 800 {
		t.Errorf("scroll: %q", s.orders)
	}
	s = &drawn{}
	if moved, err := shell.HoverMatch(s, owner.DomMatch{}); moved || err != nil || len(s.orders) != 0 {
		t.Errorf("a match without a box: %v %v %q", moved, err, s.orders)
	}
	moved, err := shell.HoverMatch(s, owner.DomMatch{Bounds: []any{10.0, 20.0, 30.0, 40.0}})
	if !moved || err != nil || !inOrder(s.orders, "move ", "settle #shell") || s.last["x"] != float64(25) || s.last["y"] != float64(40) {
		t.Errorf("a match with a box: %v %v %q", moved, err, s.orders)
	}
}
