//go:build windows

package owner

import (
	"context"
	"os"
	"os/exec"
	"strings"
	"syscall"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

const (
	processQueryLimitedInformation = 0x1000
	stillActive                    = 259
	errAccessDenied                = syscall.Errno(5)
	createNoWindow                 = 0x08000000
)

// processAlive is process::is_alive on Windows: a native query, fail closed (a process that
// exists but cannot be opened counts as alive).
func processAlive(pid uint32) bool {
	if pid == 0 {
		return false
	}
	h, err := syscall.OpenProcess(processQueryLimitedInformation, false, pid)
	if err != nil {
		return err == errAccessDenied
	}
	defer syscall.CloseHandle(h)
	var code uint32
	if err := syscall.GetExitCodeProcess(h, &code); err != nil {
		return false
	}
	return code == stillActive
}

// killTree ends pid and its descendants with `taskkill /PID n /T /F`.
func killTree(pid uint32) {
	if !processAlive(pid) {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "taskkill.exe", "/PID", itoa(pid), "/T", "/F")
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: createNoWindow}
	if out, err := cmd.CombinedOutput(); err != nil && processAlive(pid) {
		os.Stderr.WriteString("[rightkit-qa] taskkill of pid " + itoa(pid) + " failed: " + err.Error() + " " + strings.TrimSpace(string(out)) + "\n")
	}
}

func plainPath(p string) string { return strings.TrimPrefix(p, `\\?\`) }

// spawnProcess starts the app with stdout and stderr in the log, the run dir as its working
// directory and the token-file variable in its environment.
func spawnProcess(spec OwnerLaunch, tokenFile, logPath string, deadline time.Time, focus FocusWatch) (*child, error) {
	log, err := os.OpenFile(logPath, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	defer log.Close()
	cmd := exec.Command(plainPath(spec.Binary))
	cmd.Dir = spec.RunDir
	cmd.Stdout = log
	cmd.Stderr = log
	cmd.Env = buildEnv(os.Environ(), append(append([]string(nil), removedSwitches...), spec.RemoveEnv...), spec.Env, tokenFile,
		[]string{EnvHidden, EnvMute, EnvWindowLabel})
	if spec.Hidden {
		cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	}
	ch, err := startDirect(cmd, spec.DieWithRunner)
	if err != nil {
		return nil, errf("failed to start %s: %v", spec.Binary, err)
	}
	return ch, nil
}

// startDirect starts the app as this process's child; with dieWithRunner it is killed when the
// runner dies.
func startDirect(cmd *exec.Cmd, dieWithRunner bool) (*child, error) {
	if !dieWithRunner {
		return startChild(cmd)
	}
	release, err := proc.StartKilledWithParent(cmd)
	if err != nil {
		return nil, err
	}
	ch := watchChild(cmd)
	ch.release = release
	return ch, nil
}

// stopProcess ends the app's whole tree and waits up to 5 s for it to be gone.
func stopProcess(ch *child, pid uint32) {
	killTree(pid)
	if ch != nil && ch.release != nil {
		// Also ends what taskkill cannot find, such as the children of an app that crashed.
		ch.release()
		ch.release = nil
	}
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

// listProcessNames lists image names with `tasklist /FO CSV /NH`.
func listProcessNames() ([]string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "tasklist", "/FO", "CSV", "/NH")
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: createNoWindow}
	out, err := cmd.Output()
	if err != nil {
		return nil, errf("tasklist failed; the snapshot cannot prove the app is not running: %v", err)
	}
	var names []string
	for _, line := range strings.Split(string(out), "\n") {
		rest, ok := strings.CutPrefix(strings.TrimSpace(line), `"`)
		if !ok {
			continue
		}
		name, _, _ := strings.Cut(rest, `"`)
		names = append(names, name)
	}
	return names, nil
}
