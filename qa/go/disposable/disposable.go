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

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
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
	// EngineSHA256 is the SHA-256 of the engine that Gate stored. No other file is started.
	EngineSHA256 string
	Timeout      time.Duration
}

// Prove runs engine's doctor and proves from its report that it serves the tester identity from inside target, and that
// target is apart from the owner's real data folder. The doctor opens no user data.
func Prove(t testing.TB, engine string, target *Disposable, proof IdentityProof) error {
	t.Helper()
	if err := admit(engine, proof.EngineSHA256, proof.RealDataRoot, target.root); err != nil {
		return err
	}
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
	// EngineSHA256 is the SHA-256 of the engine that Gate stored. No other file is started.
	EngineSHA256 string
	Timeout      time.Duration
}

// ProveTester runs engine's doctor and returns the data folder it reports, once it serves the tester identity from a
// folder of the tester's own, apart from the owner's real one. Every other answer is an error that starts with BLOCKED.
func ProveTester(t testing.TB, engine string, proof TesterProof) (string, error) {
	t.Helper()
	if err := admit(engine, proof.EngineSHA256, proof.RealDataRoot, ""); err != nil {
		return "", err
	}
	out, err := doctor(t, engine, proof.DoctorArgs, nil, proof.Timeout)
	if err != nil {
		return "", fmt.Errorf("BLOCKED: %w", err)
	}
	return judgeTester(out.code, out.exited, out.stdout, proof)
}

// admit decides, before engine is started or read, that its path and target are plain, apart from the owner's data and
// reached through no link; then that engine is the file that Gate stored.
func admit(engine, sum, owned, target string) error {
	if _, err := apart(engine, owned); err != nil {
		return fmt.Errorf("BLOCKED: the engine: %w", err)
	}
	if target != "" {
		if info, err := apart(target, owned); err != nil || info == nil || !info.IsDir() {
			return errors.New("BLOCKED: the disposable folder is absent, is reached through a link or overlaps the owner's real data")
		}
	}
	if got, err := observation.Digest(engine); err != nil || sum == "" || got != sum {
		return errors.New("BLOCKED: the engine is not the file that Gate stored; nothing was started")
	}
	return nil
}

// apart is what is at path, nil when nothing is, once its text alone shows that it is apart from the owner's folder.
func apart(path, owned string) (fs.FileInfo, error) {
	owner, err := ownerpath.Plain(owned)
	if err != nil {
		return nil, fmt.Errorf("the owner's real folder has no plain path, so the two cannot be compared: %w", err)
	}
	folded, err := ownerpath.Plain(path)
	if err != nil {
		return nil, errors.New("its path is not a plain absolute path")
	}
	if ownerpath.Overlaps(folded, []string{owner}) {
		return nil, errors.New("it overlaps the owner's real data")
	}
	return ownerpath.Look(path)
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
	for _, path := range []string{target.root, reported} {
		if _, err := apart(path, proof.RealDataRoot); err != nil {
			return fmt.Errorf("BLOCKED: the disposable folder or the engine's data root: %w; nothing was written", err)
		}
	}
	if !within(ownerpath.Fold(reported), ownerpath.Fold(target.root)) {
		return errors.New("BLOCKED: the engine's data root is not the disposable folder; nothing was written")
	}
	return nil
}

func judgeTester(code int, exited bool, stdout []byte, proof TesterProof) (string, error) {
	data, err := report(code, exited, stdout, proof.Identity, "it may be serving the owner's real data")
	if err != nil {
		return "", err
	}
	if _, err := apart(data, proof.RealDataRoot); err != nil {
		return "", fmt.Errorf("BLOCKED: the tester's data folder: %w; nothing was written", err)
	}
	for _, part := range strings.Split(data, string(filepath.Separator)) {
		if proof.Folder != "" && part == proof.Folder {
			return data, nil
		}
	}
	return "", fmt.Errorf("BLOCKED: the engine's data folder is not the tester's own (no %q in its path); nothing was written",
		proof.Folder)
}

// within reports whether path is root or lies under it. Both are spelled by ownerpath.Fold.
func within(path, root string) bool {
	return path == root || strings.HasPrefix(path, root+string(filepath.Separator))
}
