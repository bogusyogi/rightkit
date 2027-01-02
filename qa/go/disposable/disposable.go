//go:build windows || linux || darwin

// Package disposable proves the target of a journey that writes, from the engine's own doctor answer: the tester
// identity, and a data folder apart from the owner's real one. No flag or environment switch says "this is a test". Every
// other answer is an error that starts with BLOCKED, so a journey stops before anything is typed or written.
//
// ProveTester is for a tester program that keeps its own data folder. Create and Prove are for a folder the test makes
// and names to the engine through one environment key.
package disposable

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/internal/ownerpath"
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
// target is apart from the owner's real data folder. The doctor opens no user data.
func Prove(t testing.TB, engine string, target *Disposable, proof IdentityProof) error {
	t.Helper()
	out, err := doctor(t, engine, proof.DoctorArgs, target.Env(proof.EnvKey), proof.Timeout)
	if err != nil {
		return err
	}
	return judge(out.code, out.exited, out.stdout, target, proof)
}

// TesterProof is what a tester program that keeps its own data folder must report before anything is typed into it.
type TesterProof struct {
	// Identity is the identity the tester's doctor reports.
	Identity string
	// Folder is the tester's own folder name, which its data path must hold.
	Folder string
	// DoctorArgs run the one-shot doctor, which opens no user data.
	DoctorArgs []string
	// RealDataRoot is the owner's real data folder, which the tester's folder must not overlap.
	RealDataRoot string
	Timeout      time.Duration
}

// ProveTester runs engine's doctor and returns the data folder it reports, once it serves the tester identity from a
// folder of the tester's own, apart from the owner's real one. Every other answer is an error that starts with BLOCKED.
func ProveTester(t testing.TB, engine string, proof TesterProof) (string, error) {
	t.Helper()
	out, err := doctor(t, engine, proof.DoctorArgs, nil, proof.Timeout)
	if err != nil {
		return "", fmt.Errorf("BLOCKED: %w", err)
	}
	return judgeTester(out.code, out.exited, out.stdout, proof)
}

type answer struct {
	code   int
	exited bool
	stdout []byte
}

func doctor(t testing.TB, engine string, args []string, env []owner.EnvPair, timeout time.Duration) (answer, error) {
	t.Helper()
	if info, err := os.Stat(engine); err != nil || !info.Mode().IsRegular() {
		return answer{}, fmt.Errorf("run the engine's doctor: engine binary not found: %s", engine)
	}
	command := proc.NewCommand(engine).Args(args...)
	for _, pair := range env {
		command.Env(pair.Key, pair.Value)
	}
	out, err := proc.Run(t, proc.Owned(command).KillOnParentExit(true), nil, proc.NewRunOptions(timeout))
	if err != nil {
		return answer{}, fmt.Errorf("run the engine's doctor: %w", err)
	}
	code := out.Status.Code()
	return answer{code: int(code.V), exited: code.OK && !out.TimedOut, stdout: out.Stdout.Bytes}, nil
}

// report is the data folder the doctor names, once it exited well and served identity.
func report(code int, exited bool, stdout []byte, identity, otherwise string) (string, error) {
	if !exited {
		return "", errors.New("BLOCKED: the engine's doctor did not exit by itself; nothing was typed or written")
	}
	if code != 0 {
		return "", fmt.Errorf("BLOCKED: the engine's doctor exited with %d; nothing was typed or written", code)
	}
	var reply struct {
		Identity string `json:"identity"`
		AppData  string `json:"app_data"`
	}
	if err := json.Unmarshal([]byte(strings.TrimSpace(string(stdout))), &reply); err != nil {
		return "", errors.New("BLOCKED: the engine reports no tester identity (its doctor's answer is unreadable); " +
			"nothing was typed or written")
	}
	if identity == "" || reply.Identity != identity {
		return "", fmt.Errorf("BLOCKED: the engine reports no tester identity (%q, need %q); %s; nothing was typed or written",
			reply.Identity, identity, otherwise)
	}
	if reply.AppData == "" {
		return "", errors.New("BLOCKED: the engine's doctor names no data root; nothing was written")
	}
	return reply.AppData, nil
}

func judge(code int, exited bool, stdout []byte, target *Disposable, proof IdentityProof) error {
	reported, err := report(code, exited, stdout, proof.Identity,
		"the installed engine ignores "+proof.EnvKey+" and would use the owner's real data")
	if err != nil {
		return err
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
	owned, err := ownerpath.Plain(proof.RealDataRoot)
	if err != nil {
		return err
	}
	if ownerpath.Overlaps(ownerpath.Fold(root), []string{owned}) {
		return errors.New("BLOCKED: the disposable folder overlaps the owner's real data; nothing was written")
	}
	return nil
}

func judgeTester(code int, exited bool, stdout []byte, proof TesterProof) (string, error) {
	reported, err := report(code, exited, stdout, proof.Identity, "it may be serving the owner's real data")
	if err != nil {
		return "", err
	}
	owned, err := ownerpath.Plain(proof.RealDataRoot)
	if err != nil {
		return "", fmt.Errorf("BLOCKED: the owner's real folder has no plain path, so the two cannot be compared: %w", err)
	}
	if ownerpath.Overlaps(ownerpath.Fold(filepath.Clean(reported)), []string{owned}) {
		return "", errors.New("BLOCKED: the tester's data folder overlaps the owner's real data; nothing was written")
	}
	data, err := canonical(reported)
	if err != nil {
		return "", fmt.Errorf("BLOCKED: %w", err)
	}
	if ownerpath.Overlaps(ownerpath.Fold(data), []string{owned}) {
		return "", errors.New("BLOCKED: the tester's data folder overlaps the owner's real data; nothing was written")
	}
	for _, part := range strings.Split(data, string(filepath.Separator)) {
		if proof.Folder != "" && part == proof.Folder {
			return data, nil
		}
	}
	return "", fmt.Errorf("BLOCKED: the engine's data folder is not the tester's own (no %q in its path); nothing was written",
		proof.Folder)
}

// canonical is path made absolute with its links resolved. A part that does not exist yet (a tester folder before its
// first launch) is kept as named under the nearest folder that does.
func canonical(path string) (string, error) {
	if path == "" {
		return "", errors.New("resolve: no path was given")
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", fmt.Errorf("resolve %s: %w", path, err)
	}
	missing := ""
	for at := abs; ; {
		resolved, err := filepath.EvalSymlinks(at)
		if err == nil {
			return filepath.Join(resolved, missing), nil
		}
		if _, statErr := os.Lstat(at); !errors.Is(statErr, fs.ErrNotExist) || filepath.Dir(at) == at {
			return "", fmt.Errorf("resolve %s: %w", path, err)
		}
		missing = filepath.Join(filepath.Base(at), missing)
		at = filepath.Dir(at)
	}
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
