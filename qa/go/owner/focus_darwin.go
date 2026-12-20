//go:build darwin

package owner

import (
	"bufio"
	"context"
	_ "embed"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

//go:embed macos_focus.js
var macosFocusScript string

const (
	macStartTimeout = 10 * time.Second
	macStopTimeout  = 3 * time.Second
)

// parseLsappinfo is automation background::parse_lsappinfo: the first non-empty value of a line
// `key=value` whose key (quotes and blanks trimmed) is one of keys, without case.
func parseLsappinfo(text string, keys ...string) string {
	for _, line := range strings.Split(text, "\n") {
		k, v, ok := strings.Cut(line, "=")
		if !ok {
			continue
		}
		k = strings.TrimSpace(strings.Trim(strings.TrimSpace(k), `"`))
		match := false
		for _, want := range keys {
			match = match || strings.EqualFold(k, want)
		}
		if !match {
			continue
		}
		if v = strings.TrimSpace(strings.Trim(strings.TrimSpace(v), `"`)); v != "" {
			return v
		}
	}
	return ""
}

// frontmostApp is focus_watch::frontmost on macOS: the localized name of the frontmost
// application, read with lsappinfo (the Rust code asks NSRunningApplication first and falls back to
// the same lsappinfo query); nil when it cannot be read.
func frontmostApp() *string {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	asn, err := exec.CommandContext(ctx, "lsappinfo", "front").Output()
	if err != nil {
		return nil
	}
	front := strings.TrimSuffix(strings.TrimSpace(string(asn)), ":")
	info, err := exec.CommandContext(ctx, "lsappinfo", "info", "-only", "name", front).Output()
	if err != nil {
		return nil
	}
	if name := parseLsappinfo(string(info), "name", "LSDisplayName"); name != "" {
		return &name
	}
	return nil
}

// startMonitor is macos_focus::Monitor::start: an osascript process observes NSWorkspace
// activations and prints one JSON frame per line; the reader accepts only frames the protocol
// allows (sequence from 0, focus snapshot, ready, final snapshot, stopped) and treats anything else
// as a failed watch. It returns false when the observer is not ready within 10 s.
func startMonitor(w *foregroundWatch) (func(), bool) {
	cmd := exec.Command("/usr/bin/osascript", "-l", "JavaScript", "-e", macosFocusScript)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, false
	}
	// An os.Pipe, not StdoutPipe: Wait closes a StdoutPipe, which could cut the final frames.
	stdout, pw, err := os.Pipe()
	if err != nil {
		return nil, false
	}
	cmd.Stdout = pw
	cmd.Stderr = io.Discard
	if err := cmd.Start(); err != nil {
		stdout.Close()
		pw.Close()
		return nil, false
	}
	pw.Close()
	var stopping atomic.Bool
	ready := make(chan struct{}, 1)
	done := make(chan bool, 1)
	go func() {
		r := bufio.NewReaderSize(stdout, macMaxFrame+1)
		var protocol macProtocol
		valid := true
		for {
			line, err := r.ReadSlice('\n')
			if err == io.EOF && len(line) == 0 {
				break
			}
			if err != nil || len(line) > macMaxFrame || line[len(line)-1] != '\n' {
				valid = false
				break
			}
			frame, ok := parseMacFrame(line)
			if !ok || !protocol.accept(frame) {
				valid = false
				break
			}
			if frame.Kind == "stopped" && !stopping.Load() {
				valid = false
				break
			}
			switch frame.Kind {
			case "focus":
				w.recordFrame(frame)
			case "ready":
				select {
				case ready <- struct{}{}:
				default:
				}
			}
		}
		stdout.Close()
		success := valid && protocol.stopped
		if !success {
			w.noteFailure()
		}
		done <- success
	}()
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	kill := func() {
		_ = cmd.Process.Kill()
		select {
		case <-exited:
		case <-time.After(macStopTimeout):
		}
	}
	select {
	case <-ready:
	case <-time.After(macStartTimeout):
		_ = stdin.Close()
		kill()
		return nil, false
	}
	var once sync.Once
	return func() {
		once.Do(func() {
			stopping.Store(true)
			_ = stdin.Close()
			select {
			case ok := <-done:
				_ = ok
			case <-time.After(macStopTimeout):
				w.noteFailure()
			}
			select {
			case err := <-exited:
				if err != nil {
					w.noteFailure()
				}
			case <-time.After(macStopTimeout):
				w.noteFailure()
				kill()
			}
		})
	}, true
}
