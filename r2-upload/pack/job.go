package pack

import (
	"crypto/ed25519"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

// Job is one package to make.
type Job struct {
	Config *Config
	App    string // the built .app or .exe; it is copied and never changed
	Commit string // what it was built from
	Out    string // the sealed folder to make; it must not exist
	Log    func(string)

	identity string // for tests: "-" signs without a certificate and skips Apple's notary
	key      *updaterKey
}

// Check finds every reason not to start that can be found in seconds: Apple's notary takes minutes, and a build takes more.
func (j *Job) Check() error {
	return j.with(os.TempDir(), func(scratch string) error {
		if filepath.Ext(j.App) == ".exe" {
			_, err := j.checkWindows(scratch)
			return err
		}
		_, err := j.checkMac(scratch)
		return err
	})
}

// Package makes the sealed folder. It works in a folder beside it and moves the finished one into place, so what is at Out is
// always whole.
func (j *Job) Package() error {
	if err := os.MkdirAll(filepath.Dir(j.Out), 0o755); err != nil {
		return err
	}
	return j.with(filepath.Dir(j.Out), func(scratch string) error {
		sealed := filepath.Join(scratch, "sealed")
		if err := os.Mkdir(sealed, 0o755); err != nil {
			return err
		}
		pack := j.packMac
		if filepath.Ext(j.App) == ".exe" {
			pack = j.packWindows
		}
		made, err := pack(scratch, sealed)
		if err != nil {
			return err
		}
		if err := j.seal(sealed, made); err != nil {
			return err
		}
		return os.Rename(sealed, j.Out)
	})
}

func (j *Job) with(folder string, work func(scratch string) error) error {
	if _, err := os.Lstat(j.Out); !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("%s is already there; a package is never changed", j.Out)
	}
	if kind := filepath.Ext(j.App); kind != ".app" && kind != ".exe" {
		return fmt.Errorf("%s is not a Mac .app or a Windows .exe", j.App)
	}
	scratch, err := os.MkdirTemp(folder, ".right-package-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(scratch)
	return work(scratch)
}

// updaterKeys gives the public keys the app was built with, and this machine's private key, which must be one of theirs.
func (j *Job) updaterKeys(program string) (map[[8]byte]ed25519.PublicKey, *updaterKey, error) {
	keys, err := updaterKeysIn(program)
	if err != nil {
		return nil, nil, err
	}
	key := j.key
	if key == nil {
		text, err := r2upload.ReadToken("updater")
		if err != nil {
			return nil, nil, err
		}
		if key, err = openUpdaterKey(text, os.Getenv("TAURI_SIGNING_PRIVATE_KEY_PASSWORD")); err != nil {
			return nil, nil, err
		}
	}
	if _, known := keys[key.id]; !known {
		return nil, nil, errors.New("the app was not built with this machine's updater key, so it would refuse every update")
	}
	return keys, key, nil
}

func signAndCheckUpdater(file string, key *updaterKey, keys map[[8]byte]ed25519.PublicKey) error {
	signature, err := signUpdater(file, key, time.Now())
	if err != nil {
		return err
	}
	if err := checkUpdater(file, signature, keys); err != nil {
		return err
	}
	return os.WriteFile(file+".sig", []byte(strings.TrimSpace(signature)), 0o644)
}
