//go:build unix

package owner

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"
)

// linuxQuitGrace is how long a Linux app may take to quit on SIGTERM before it is killed (a
// Tauri app's quit budget is 15 s).
const linuxQuitGrace = 20 * time.Second

// processAlive is process::is_alive: signal 0, and a process this runner has reaped is gone.
func processAlive(pid uint32) bool {
	if pid == 0 || pid > 1<<31-1 {
		return false
	}
	err := syscall.Kill(int(pid), 0)
	return err == nil || err == syscall.EPERM
}

// killTree ends the process group the app was started in: SIGTERM, then SIGKILL.
func killTree(pid uint32) {
	if !processAlive(pid) {
		return
	}
	for _, sig := range []syscall.Signal{syscall.SIGTERM, syscall.SIGKILL} {
		_ = syscall.Kill(-int(pid), sig)
		_ = syscall.Kill(int(pid), sig)
		deadline := time.Now().Add(1500 * time.Millisecond)
		for time.Now().Before(deadline) && processAlive(pid) {
			time.Sleep(25 * time.Millisecond)
		}
		if !processAlive(pid) {
			return
		}
	}
}

// spawnProcess starts the app. On macOS the app bundle is started through `open`
// (launch_darwin.go); elsewhere the app starts directly in its own process group with a private
// home (Linux semantics of owner_launch.rs).
func spawnProcess(spec OwnerLaunch, tokenFile, logPath string, deadline time.Time, focus FocusWatch) (*child, error) {
	if runtime.GOOS == "darwin" {
		return spawnBundle(spec, tokenFile, logPath, deadline, focus)
	}
	home := spec.LinuxHome()
	if err := os.MkdirAll(home, 0o755); err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	session, err := sessionEnv(spec.OwnSessionVariable)
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	log, err := os.OpenFile(logPath, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	defer log.Close()
	cmd := exec.Command(spec.Binary)
	cmd.Dir = spec.RunDir
	if spec.WorkDir != "" {
		cmd.Dir = spec.WorkDir
	}
	cmd.Stdout = log
	cmd.Stderr = log
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	set := []EnvPair{
		{"HOME", home},
		{"XDG_CONFIG_HOME", filepath.Join(home, ".config")},
		{"XDG_DATA_HOME", filepath.Join(home, ".local/share")},
		{"XDG_CACHE_HOME", filepath.Join(home, ".cache")},
		{"XDG_STATE_HOME", filepath.Join(home, ".local/state")},
	}
	set = append(set, session...)
	set = append(set, spec.Env...)
	cmd.Env = buildEnv(os.Environ(), spec.RemoveEnv, set, tokenFile,
		[]string{EnvHidden, EnvMute, EnvWindowLabel, EnvOwnerKey})
	ch, err := startDirect(cmd, spec.DieWithRunner)
	if err != nil {
		return nil, errf("failed to start %s: %v", spec.Binary, err)
	}
	return ch, nil
}

// stopProcess asks the app to quit with SIGTERM and gives it linuxQuitGrace, then ends the
// tree and waits up to 5 s for it to be gone.
func stopProcess(ch *child, pid uint32) {
	// An app started through `open` (macOS) is not our child: it is ended as a tree only.
	if ch != nil && ch.cmd != nil {
		_ = syscall.Kill(int(pid), syscall.SIGTERM)
		select {
		case <-ch.done:
		case <-time.After(linuxQuitGrace):
		}
	} else if ch != nil && ch.quitGrace > 0 {
		_ = syscall.Kill(int(pid), syscall.SIGTERM)
		deadline := time.Now().Add(ch.quitGrace)
		for time.Now().Before(deadline) && processAlive(pid) {
			time.Sleep(100 * time.Millisecond)
		}
	}
	killTree(pid)
	if ch != nil {
		select {
		case <-ch.done:
		case <-time.After(5 * time.Second):
		}
	}
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) && processAlive(pid) {
		time.Sleep(50 * time.Millisecond)
	}
}

// listProcessNames lists command names with `ps -axo comm=`.
func listProcessNames() ([]string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "ps", "-axo", "comm=").Output()
	if err != nil {
		return nil, errf("ps failed; the snapshot cannot prove the app is not running: %v", err)
	}
	var names []string
	for _, l := range strings.Split(string(out), "\n") {
		if l = strings.TrimSpace(l); l != "" {
			names = append(names, l)
		}
	}
	return names, nil
}
