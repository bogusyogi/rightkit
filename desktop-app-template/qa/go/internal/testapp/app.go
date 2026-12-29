package testapp

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
)

type Run struct {
	Exe, Ctl, Evidence, Scratch string
	Owners                      []string
	Safe                        bool
}

func Command(exe string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	return exec.CommandContext(ctx, exe, args...).Output()
}
func PrivateExecutable(path string) error {
	expected := "rightapp-dev"
	if filepath.Ext(path) == ".exe" {
		expected += ".exe"
	}
	link, err := os.Lstat(path)
	if err != nil || !link.Mode().IsRegular() || filepath.Base(path) != expected {
		return fmt.Errorf("RIGHTAPP_DEV must be the private rightapp-dev executable")
	}
	binary, err := os.ReadFile(path)
	if err != nil || !bytes.Contains(binary, []byte("RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT")) {
		return fmt.Errorf("RIGHTAPP_DEV has no private entry marker")
	}
	return nil
}
func absoluteFile(name string) (string, error) {
	path := os.Getenv(name)
	info, err := os.Stat(path)
	if !filepath.IsAbs(path) || err != nil || !info.Mode().IsRegular() {
		return "", fmt.Errorf("BLOCKED: %s must name an absolute existing executable", name)
	}
	return path, nil
}
func New(ui bool) (*Run, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return nil, err
	}
	if err := os.Setenv("RIGHTAPP_QA_RUN", "run-"+hex.EncodeToString(id[:])); err != nil {
		return nil, err
	}
	exe, err := absoluteFile("RIGHTAPP_DEV")
	if err != nil {
		return nil, err
	}
	if err = PrivateExecutable(exe); err != nil {
		return nil, err
	}
	r := &Run{Exe: exe}
	if ui {
		r.Ctl, err = absoluteFile("RIGHTCTL")
		if err != nil {
			return nil, err
		}
		r.Evidence = os.Getenv("RIGHTAPP_QA_EVIDENCE")
		info, e := os.Stat(r.Evidence)
		if !filepath.IsAbs(r.Evidence) || e != nil || !info.IsDir() {
			return nil, fmt.Errorf("BLOCKED: RIGHTAPP_QA_EVIDENCE must be an absolute existing directory")
		}
	}
	raw, err := Command(r.Exe, "--qa-info")
	if err != nil {
		return nil, fmt.Errorf("read private tester roots: %w", err)
	}
	var roots struct {
		Scratch string   `json:"scratch"`
		Owners  []string `json:"owners"`
	}
	if err = json.Unmarshal(raw, &roots); err != nil {
		return nil, err
	}
	if !filepath.IsAbs(roots.Scratch) || len(roots.Owners) < 2 {
		return nil, fmt.Errorf("BLOCKED: incomplete private tester roots")
	}
	for _, owner := range roots.Owners {
		if !filepath.IsAbs(owner) {
			return nil, fmt.Errorf("BLOCKED: invalid owner root")
		}
		for _, pair := range [][2]string{{owner, roots.Scratch}, {roots.Scratch, owner}} {
			rel, e := filepath.Rel(pair[0], pair[1])
			if e != nil || rel == "." || (rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))) {
				return nil, fmt.Errorf("BLOCKED: private tester overlaps owner data")
			}
		}
	}
	r.Scratch, r.Owners = roots.Scratch, roots.Owners
	if _, err = Command(r.Exe, "--qa-prepare"); err != nil {
		return nil, fmt.Errorf("prepare private tester: %w", err)
	}
	return r, nil
}
func (r *Run) Cleanup() error {
	_, err := Command(r.Exe, "--qa-cleanup")
	return err
}
