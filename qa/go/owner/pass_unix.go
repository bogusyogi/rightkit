//go:build unix

package owner

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/user"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"
)

func passDir() (string, error) {
	u, err := user.LookupId(strconv.Itoa(os.Geteuid()))
	if err != nil || u.HomeDir == "" {
		return "", errors.New("this platform has no owner pass location")
	}
	if runtime.GOOS == "darwin" {
		return filepath.Join(u.HomeDir, "Library", "Application Support", "RightKit", "owner-pass"), nil
	}
	return filepath.Join(u.HomeDir, ".config", "RightKit", "owner-pass"), nil
}

func machineFacts() (string, string, error) {
	var text string
	if runtime.GOOS == "darwin" {
		return "", "", errors.New("the machine identity of a Mac is read by the owner pass helper")
	}
	raw, err := os.ReadFile("/etc/machine-id")
	if err != nil {
		return "", "", err
	}
	text = strings.TrimSpace(string(raw))
	if len(text) != 32 {
		return "", "", errors.New("/etc/machine-id is not 32 hex digits")
	}
	sum := sha256.Sum256([]byte(text))
	return hex.EncodeToString(sum[:]), strconv.Itoa(os.Geteuid()), nil
}

type passRecord struct {
	Apps      []string `json:"apps"`
	Machine   string   `json:"machine_id_sha256"`
	NotAfter  string   `json:"not_after"`
	AccountID string   `json:"os_account_sid"`
	Schema    string   `json:"schema"`
}

func existingPassUsable(dir, app string) bool {
	record, err := os.ReadFile(filepath.Join(dir, "pass.json"))
	if err != nil {
		return false
	}
	if _, err := os.Stat(filepath.Join(dir, "pass.sig")); err != nil {
		return false
	}
	var rec passRecord
	if json.Unmarshal(record, &rec) != nil {
		return false
	}
	machine, account, err := machineFacts()
	if err != nil {
		return runtime.GOOS == "darwin"
	}
	listed := false
	for _, a := range rec.Apps {
		listed = listed || a == app
	}
	expiry, err := time.Parse("2006-01-02T15:04:05Z", rec.NotAfter)
	return listed && err == nil && time.Now().Before(expiry) && rec.Machine == machine && rec.AccountID == account
}

func EnsurePass(app, keyVariable string) error {
	dir, err := passDir()
	if err != nil {
		return err
	}
	if existingPassUsable(dir, app) {
		return nil
	}
	return fmt.Errorf("%w (%s is missing or stale)", ErrNoPass, filepath.Join(dir, "pass.json"))
}
