//go:build windows || linux || darwin

// Package disposable is the target of a journey that writes. The test creates a fresh data folder itself and passes its
// path to the engine and the app through one environment key. The folder counts as disposable only when the engine's own
// doctor answer names the tester identity and a data root inside that folder. No flag or environment switch says "this is
// a test". Every other answer is an error, so a journey stops before anything is typed or written.
package disposable

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
	"github.com/bogusyogi/rightkit/qa/go/proc"
)

var counter atomic.Uint64

// Disposable is a data folder this test created.
type Disposable struct{ root string }

// Create makes a new empty folder under parent. The name carries the clock, the process id and a counter, and creation
// fails when the name exists, so no earlier folder is ever adopted.
func Create(parent, label string) (*Disposable, error) {
	count := counter.Add(1) - 1
	root := filepath.Join(parent, fmt.Sprintf("disposable-%s-%x-%d-%d", label, time.Now().UnixNano(), os.Getpid(), count))
	if err := os.Mkdir(root, 0o700); err != nil {
		return nil, fmt.Errorf("create the disposable data folder: %w", err)
	}
	return &Disposable{root: root}, nil
}

// Root is the folder.
func (d *Disposable) Root() string { return d.root }

// Env is the launch environment of the engine and the app: the one key that names this folder.
func (d *Disposable) Env(key string) []owner.EnvPair {
	return []owner.EnvPair{{Key: key, Value: d.root}}
}

// IdentityProof is what the app's tester build must report before its folder is trusted.
type IdentityProof struct {
	// EnvKey names the data folder to the engine. Only the tester build reads it.
	EnvKey string
	// Identity is the identity the tester build's doctor reports.
	Identity string
	// DoctorArgs run the one-shot doctor, which opens no user data.
	DoctorArgs []string
	// RealDataRoot is the owner's real data folder, which the disposable folder must not overlap.
	RealDataRoot string
	Timeout      time.Duration
}

// Prove runs engine's doctor and proves from its report that it serves the tester identity from inside target, and that
// target is apart from the owner's real data folder. The engine runs on the owner's account, so a snapshot must be armed.
func Prove(t testing.TB, engine string, target *Disposable, proof IdentityProof) error {
	t.Helper()
	if err := owner.RequireArmed(); err != nil {
		return fmt.Errorf("run the engine's doctor: %w", err)
	}
	if info, err := os.Stat(engine); err != nil || !info.Mode().IsRegular() {
		return fmt.Errorf("run the engine's doctor: engine binary not found: %s", engine)
	}
	command := proc.NewCommand(engine).Args(proof.DoctorArgs...)
	for _, pair := range target.Env(proof.EnvKey) {
		command.Env(pair.Key, pair.Value)
	}
	out, err := proc.Run(t, proc.Owned(command).KillOnParentExit(true), nil, proc.NewRunOptions(proof.Timeout))
	if err != nil {
		return fmt.Errorf("run the engine's doctor: %w", err)
	}
	code := out.Status.Code()
	return judge(int(code.V), code.OK && !out.TimedOut, out.Stdout.Bytes, target, proof)
}

func judge(code int, exited bool, stdout []byte, target *Disposable, proof IdentityProof) error {
	if !exited {
		return errors.New("BLOCKED: the engine's doctor did not exit by itself; nothing was typed or written")
	}
	if code != 0 {
		return fmt.Errorf("BLOCKED: the engine's doctor exited with %d; nothing was typed or written", code)
	}
	var reply map[string]any
	if err := json.Unmarshal([]byte(strings.TrimSpace(string(stdout))), &reply); err != nil {
		reply = nil
	}
	identity, _ := reply["identity"].(string)
	if proof.Identity == "" || identity != proof.Identity {
		return fmt.Errorf("BLOCKED: the engine reports no tester identity (%q, need %q); the installed engine ignores %s "+
			"and would use the owner's real data; nothing was typed or written", identity, proof.Identity, proof.EnvKey)
	}
	reported, ok := reply["app_data"].(string)
	if !ok || reported == "" {
		return errors.New("BLOCKED: the engine's doctor names no data root; nothing was written")
	}
	root, err := canonical(target.root)
	if err != nil {
		return err
	}
	data, err := canonical(reported)
	if err != nil {
		return err
	}
	if !within(data, root, false) {
		return errors.New("BLOCKED: the engine's data root is not the disposable folder; nothing was written")
	}
	owned, err := canonical(proof.RealDataRoot)
	if err != nil {
		return err
	}
	// The overlap check ignores letter case where the file system does, so a differently cased path cannot pass it.
	fold := runtime.GOOS != "linux"
	if within(root, owned, fold) || within(owned, root, fold) {
		return errors.New("BLOCKED: the disposable folder overlaps the owner's real data; nothing was written")
	}
	return nil
}

func canonical(path string) (string, error) {
	if path == "" {
		return "", errors.New("resolve: no path was given")
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", fmt.Errorf("resolve %s: %w", path, err)
	}
	resolved, err := filepath.EvalSymlinks(abs)
	if err != nil {
		return "", fmt.Errorf("resolve %s: %w", path, err)
	}
	return resolved, nil
}

// within reports whether path is root or lies under it, component by component.
func within(path, root string, fold bool) bool {
	separator := string(filepath.Separator)
	p := strings.Split(strings.TrimRight(path, separator), separator)
	r := strings.Split(strings.TrimRight(root, separator), separator)
	if len(p) < len(r) {
		return false
	}
	for i := range r {
		if p[i] != r[i] && !(fold && strings.EqualFold(p[i], r[i])) {
			return false
		}
	}
	return true
}
