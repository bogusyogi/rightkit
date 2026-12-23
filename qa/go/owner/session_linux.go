//go:build linux

package owner

import (
	"bufio"
	"fmt"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"syscall"
	"time"
)

const virtualScreen = "1600x1000x24"

// XSession is the display and session bus a Linux app is started under.
type XSession struct {
	Display    string
	BusAddress string
	RuntimeDir string
	Private    bool
}

var (
	sessionOnce   sync.Once
	sessionValue  *XSession
	sessionErr    error
	helperSpawner = make(chan func(), 1)
)

func init() {
	ready := make(chan struct{})
	go func() {
		runtime.LockOSThread()
		close(ready)
		for job := range helperSpawner {
			job()
		}
	}()
	<-ready
}

// OnSpawnThread runs f on the one locked thread whose death ends its children (Pdeathsig).
func OnSpawnThread(f func()) {
	done := make(chan struct{})
	helperSpawner <- func() {
		f()
		close(done)
	}
	<-done
}

func startHelper(program string, args []string, env []string, what string) (*exec.Cmd, *bufio.Reader, error) {
	var cmd *exec.Cmd
	var out *bufio.Reader
	var startErr error
	OnSpawnThread(func() {
		cmd = exec.Command(program, args...)
		cmd.Env = append(os.Environ(), env...)
		cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true, Pdeathsig: syscall.SIGKILL}
		pipe, err := cmd.StdoutPipe()
		if err != nil {
			startErr = err
			return
		}
		out = bufio.NewReader(pipe)
		if err := cmd.Start(); err != nil {
			startErr = fmt.Errorf("cannot start %s (%s: %v); a Linux run needs the packages xvfb and dbus-x11, or DISPLAY and DBUS_SESSION_BUS_ADDRESS set", what, program, err)
		}
	})
	return cmd, out, startErr
}

func firstLine(r *bufio.Reader, what string) (string, error) {
	type result struct {
		line string
		err  error
	}
	ch := make(chan result, 1)
	go func() {
		line, err := r.ReadString('\n')
		ch <- result{strings.TrimSpace(line), err}
	}()
	select {
	case res := <-ch:
		if res.line == "" {
			return "", fmt.Errorf("%s exited before it started", what)
		}
		return res.line, nil
	case <-time.After(20 * time.Second):
		return "", fmt.Errorf("%s did not start within 20s", what)
	}
}

func openSession(ownSessionVariable string) (*XSession, error) {
	display := strings.TrimSpace(os.Getenv("DISPLAY"))
	bus := strings.TrimSpace(os.Getenv("DBUS_SESSION_BUS_ADDRESS"))
	if os.Getenv(ownSessionVariable) != "1" && display != "" && bus != "" {
		return &XSession{Display: display, BusAddress: bus}, nil
	}
	xvfb, out, err := startHelper("Xvfb", []string{"-displayfd", "1", "-screen", "0", virtualScreen, "-nolisten", "tcp"}, nil, "the virtual display")
	if err != nil {
		return nil, err
	}
	num, err := firstLine(out, "Xvfb")
	if err != nil {
		xvfb.Process.Kill()
		return nil, err
	}
	display = ":" + num
	_, busOut, err := startHelper("dbus-daemon", []string{"--session", "--nofork", "--print-address=1"}, []string{"DISPLAY=" + display}, "the session bus")
	if err != nil {
		return nil, err
	}
	bus, err = firstLine(busOut, "dbus-daemon")
	if err != nil {
		return nil, err
	}
	dir, err := os.MkdirTemp("", "rightkit-qa-runtime-")
	if err != nil {
		return nil, err
	}
	if err := os.Chmod(dir, 0o700); err != nil {
		return nil, err
	}
	return &XSession{Display: display, BusAddress: bus, RuntimeDir: dir, Private: true}, nil
}

// SharedXSession returns the one session of this process: the desktop's own, or a private virtual display and bus
// when there is none or ownSessionVariable is "1".
func SharedXSession(ownSessionVariable string) (*XSession, error) {
	sessionOnce.Do(func() { sessionValue, sessionErr = openSession(ownSessionVariable) })
	return sessionValue, sessionErr
}
