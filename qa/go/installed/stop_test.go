//go:build windows || linux || darwin

package installed

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// This program also plays the engine and the engine's child.
const (
	standIn = "RIGHTKIT_QA_STAND_IN"
	// termMark names the file a stubborn engine writes when it gets TERM.
	termMark = "RIGHTKIT_QA_STAND_IN_TERM"
)

const (
	leaves   = "leaves"   // answers shutdown and exits
	stubborn = "stubborn" // ignores shutdown and TERM, and has a child that does too
	orphans  = "orphans"  // answers shutdown and exits, and its child stays
	stays    = "child"
)

func TestMain(m *testing.M) {
	if role := os.Getenv(standIn); role != "" {
		play(role)
	}
	os.Exit(m.Run())
}

func play(role string) {
	// No stand-in outlives its test by more than this.
	time.AfterFunc(30*time.Second, func() { os.Exit(3) })
	if role == stubborn || role == stays {
		terms := make(chan os.Signal, 1)
		signal.Notify(terms, syscall.SIGTERM)
		mark := os.Getenv(termMark)
		go func() {
			for range terms {
				if role == stubborn && mark != "" {
					_ = os.WriteFile(mark, []byte("TERM"), 0o600)
				}
			}
		}()
	}
	if role == stays {
		fmt.Println("ready")
		time.Sleep(time.Minute)
	}
	child := 0
	if role == stubborn || role == orphans {
		cmd := exec.Command(os.Args[0])
		cmd.Env = append(os.Environ(), standIn+"="+stays)
		out, err := cmd.StdoutPipe()
		if err != nil {
			os.Exit(2)
		}
		if err := cmd.Start(); err != nil {
			os.Exit(2)
		}
		if _, err := bufio.NewReader(out).ReadString('\n'); err != nil {
			os.Exit(2)
		}
		child = cmd.Process.Pid
	}
	// The version carries the child's id.
	fmt.Printf("{\"type\":\"hello\",\"engine\":\"stand-in\",\"version\":\"%d\",\"contract_version\":1}\n", child)
	in := bufio.NewScanner(os.Stdin)
	if !in.Scan() {
		os.Exit(2)
	}
	if role == stubborn {
		time.Sleep(time.Minute)
	}
	var request struct {
		ID uint64 `json:"id"`
	}
	if err := json.Unmarshal(in.Bytes(), &request); err != nil {
		os.Exit(2)
	}
	fmt.Printf("{\"type\":\"response\",\"id\":%d,\"ok\":true}\n", request.ID)
	os.Exit(0)
}

// running reports pid as a live copy of this program; an ended one that is not
// yet collected has lost its command line.
func running(t *testing.T, pid uint32) bool {
	t.Helper()
	rows, err := readTable()
	if err != nil {
		t.Fatal(err)
	}
	row, ok := byPID(rows)[pid]
	return ok && strings.Contains(row.CommandLine, filepath.Base(os.Args[0]))
}

// start starts a stand-in and returns it with its child's id, zero for none.
func start(t *testing.T, role string, env ...string) (*Engine, uint32) {
	t.Helper()
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	engine, err := StartTestEngine(t, EngineOptions{
		Program: program,
		Dir:     t.TempDir(),
		Env:     append(append(os.Environ(), standIn+"="+role), env...),
	})
	if err != nil {
		t.Fatal(err)
	}
	hello, err := engine.Hello(limited(t))
	if err != nil {
		t.Fatal(err, engine.Stderr())
	}
	child, err := strconv.ParseUint(hello.Version, 10, 32)
	if err != nil {
		t.Fatal(err)
	}
	// Without this, "the child is gone" could not fail.
	if child != 0 && !running(t, uint32(child)) {
		t.Fatal("the child is not seen running")
	}
	return engine, uint32(child)
}

func stepResult(r StopRecord, name string) string {
	for _, step := range r.Steps {
		if step.Name == name {
			return step.Result
		}
	}
	return ""
}

func TestStopEngineThatLeaves(t *testing.T) {
	engine, _ := start(t, leaves)
	r, err := engine.Stop(StopOptions{NoBrowser: true})
	if err != nil || !r.Clean() || len(r.Errors) != 0 {
		t.Fatalf("%v %+v", err, r)
	}
	if !r.Requested || stepResult(r, "shutdown") != "answered" || stepResult(r, "TERM") != "not needed" {
		t.Fatalf("%+v", r)
	}
	if !r.TreeGone || r.ExitCode == nil || *r.ExitCode != 0 {
		t.Fatalf("%+v", r)
	}
}

func TestStopEngineThatIgnoresTheRequestAndTerm(t *testing.T) {
	mark := filepath.Join(t.TempDir(), "term")
	engine, child := start(t, stubborn, termMark+"="+mark)
	r, err := engine.Stop(StopOptions{NoBrowser: true, ShutdownLimit: 500 * time.Millisecond})
	if err != nil || !r.Clean() || !r.TreeGone {
		t.Fatalf("%v %+v", err, r)
	}
	if r.Requested || r.ShutdownError == "" || stepResult(r, "KILL") != "group or job killed and engine reaped" {
		t.Fatalf("%+v", r)
	}
	if hasTerm {
		if _, err := os.Stat(mark); err != nil || stepResult(r, "TERM") != "sent to the group; exited: false" {
			t.Fatalf("TERM did not reach the engine: %v %+v", err, r)
		}
	}
	if running(t, engine.PID()) || running(t, child) {
		t.Fatalf("still running after Stop: %+v", r)
	}
}

func TestStopEngineThatLeavesItsChild(t *testing.T) {
	engine, child := start(t, orphans)
	r, err := engine.Stop(StopOptions{NoBrowser: true})
	if err == nil || r.Clean() {
		t.Fatalf("a child left behind passed: %+v", r)
	}
	if !r.Requested || !slices.ContainsFunc(r.LeftBehind, func(row Row) bool { return row.PID == child }) {
		t.Fatalf("the record does not name the child %d: %+v", child, r)
	}
	if !r.TreeGone || running(t, child) {
		t.Fatalf("the child was not ended: %+v", r)
	}
}
