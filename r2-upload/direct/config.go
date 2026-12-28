// Package direct makes the files of a release that people install from GitHub with one command: a small archive for each system, a
// signed manifest, and the two installers that check it.
package direct

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"regexp"
	"slices"
	"strings"
)

// Config is a product's right-direct.json. All of it is required, and all of it reaches the installers.
type Config struct {
	Product                 string            `json:"product"`
	Repository              string            `json:"repository"`
	MinimumBootstrapVersion string            `json:"minimumBootstrapVersion"` // of the installers that may install this release
	BootstrapVersion        string            `json:"bootstrapVersion"`        // of the installers in this release
	Targets                 map[string]string `json:"targets"`                 // the program in each archive
	Installer               struct {
		WindowsRoot  string   `json:"windowsRoot"` // under LOCALAPPDATA
		PosixRoot    string   `json:"posixRoot"`   // under the person's data folder
		MacosTeamID  string   `json:"macosTeamId"`
		PosixSigners []signer `json:"posixSigners"`
		// The program is run with these after it is in place, and must then say that it is well. Windows also runs activationArgs.
		ActivationArgs     []string `json:"activationArgs"`
		PostSwapArgs       []string `json:"postSwapArgs"`
		StatusArgs         []string `json:"statusArgs"`
		ExpectedStatusKind string   `json:"expectedStatusKind"`
		ExpectedStatus     string   `json:"expectedStatus"`
		// Windows cannot replace a program that runs, so its installer waits this long for it to end.
		WindowsSwitchWaitSeconds int `json:"windowsSwitchWaitSeconds"`
	} `json:"installer"`
}

type signer struct {
	ID           string `json:"id"`
	PublicKeyPem string `json:"publicKeyPem"`
}

var (
	productName = regexp.MustCompile(`^[a-z][a-z0-9-]+$`)
	repository  = regexp.MustCompile(`^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$`)
	release     = regexp.MustCompile(`^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$`)
	commitID    = regexp.MustCompile(`^[a-f0-9]{40}$`)
	inside      = regexp.MustCompile(`^[A-Za-z0-9_-][A-Za-z0-9._-]*(/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$`)
	teamID      = regexp.MustCompile(`^[A-Z0-9]{10}$`)
	word        = regexp.MustCompile(`^[A-Za-z0-9._/{}:=,-]+$`) // nothing that a shell reads as more than text
	systems     = []string{"linux-arm64", "linux-x86_64", "macos-arm64", "macos-x86_64", "windows-arm64", "windows-x86_64"}
)

// ReadConfig refuses a setting it does not know or that is missing.
func ReadConfig(path string) (*Config, error) {
	text, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(strings.NewReader(string(text)))
	decoder.DisallowUnknownFields()
	var c Config
	if err := decoder.Decode(&c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", path)
	}
	if err := c.check(); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &c, nil
}

func (c *Config) check() error {
	i := &c.Installer
	for _, one := range []struct {
		name, value string
		like        *regexp.Regexp
	}{
		{"product", c.Product, productName}, {"repository", c.Repository, repository},
		{"minimumBootstrapVersion", c.MinimumBootstrapVersion, release}, {"bootstrapVersion", c.BootstrapVersion, release},
		{"installer.windowsRoot", i.WindowsRoot, inside}, {"installer.posixRoot", i.PosixRoot, inside},
		{"installer.macosTeamId", i.MacosTeamID, teamID},
		{"installer.expectedStatusKind", i.ExpectedStatusKind, word}, {"installer.expectedStatus", i.ExpectedStatus, word},
	} {
		if !one.like.MatchString(one.value) {
			return fmt.Errorf("%s cannot be %q", one.name, one.value)
		}
	}
	for name, args := range map[string][]string{"activationArgs": i.ActivationArgs, "postSwapArgs": i.PostSwapArgs, "statusArgs": i.StatusArgs} {
		if len(args) == 0 || slices.ContainsFunc(args, func(arg string) bool { return !word.MatchString(arg) }) {
			return fmt.Errorf("installer.%s cannot be %q", name, args)
		}
	}
	if i.WindowsSwitchWaitSeconds < 1 || i.WindowsSwitchWaitSeconds > 86400 {
		return errors.New("installer.windowsSwitchWaitSeconds is from 1 to 86400")
	}
	// Each installer starts one program by one name, so its systems must agree on it.
	windows, posix := map[string]bool{}, map[string]bool{}
	for target, program := range c.Targets {
		if !slices.Contains(systems, target) || !inside.MatchString(program) {
			return fmt.Errorf("targets cannot have %q with %q", target, program)
		}
		if strings.HasPrefix(target, "windows-") {
			windows[program] = true
		} else {
			posix[program] = true
		}
	}
	if len(windows) != 1 || len(posix) != 1 {
		return errors.New("targets needs one program name for Windows, and one for Mac and Linux")
	}
	if len(i.PosixSigners) == 0 {
		return errors.New("installer.posixSigners is empty")
	}
	for _, s := range i.PosixSigners {
		if !word.MatchString(s.ID) {
			return fmt.Errorf("installer.posixSigners cannot have the id %q", s.ID)
		}
		if _, err := s.key(); err != nil {
			return fmt.Errorf("installer.posixSigners %s: %w", s.ID, err)
		}
	}
	return nil
}

func (s signer) key() (*ecdsa.PublicKey, error) {
	block, _ := pem.Decode([]byte(s.PublicKeyPem))
	if block == nil || block.Type != "PUBLIC KEY" || string(pem.EncodeToMemory(block)) != s.PublicKeyPem {
		return nil, errors.New("is not one public key in PEM form")
	}
	any, err := x509.ParsePKIXPublicKey(block.Bytes)
	if err != nil {
		return nil, err
	}
	key, ok := any.(*ecdsa.PublicKey)
	if !ok || key.Curve != elliptic.P256() {
		return nil, errors.New("is not an ECDSA P-256 key")
	}
	return key, nil
}

func (c *Config) targets() []string { return slices.Sorted(maps.Keys(c.Targets)) }

// program is the program in the Windows archive, or in the others.
func (c *Config) program(windows bool) string {
	for target, program := range c.Targets {
		if strings.HasPrefix(target, "windows-") == windows {
			return program
		}
	}
	return ""
}

func (c *Config) archive(version, target string) string {
	if strings.HasPrefix(target, "windows-") {
		return c.Product + "-" + version + "-" + target + ".zip"
	}
	return c.Product + "-" + version + "-" + target + ".tar.gz"
}
