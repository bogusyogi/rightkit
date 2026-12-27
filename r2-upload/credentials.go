package r2upload

import (
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"runtime"
	"strings"
)

type token struct {
	keychain []string
	file     string
	env      string
}

var tokens = map[string]token{
	"cloudflare": {[]string{"rightkit-cloudflare-api-token", "CLOUDFLARE_API_TOKEN"}, "cloudflare-api-token.token", "CLOUDFLARE_API_TOKEN"},
	"release":    {[]string{"rightkit-rightapps-release-token"}, "rightapps-release.token", "RIGHTAPPS_RELEASE_TOKEN"},
	"updater":    {[]string{"rightsuite-updater-key"}, "", "TAURI_SIGNING_PRIVATE_KEY"},
}

// ReadToken looks in the Mac keychain, then the protected file (over SSH the keychain is locked), then the environment (how a CI
// runner gets it).
// A blank entry counts as missing. The error names the places, never a value.
func ReadToken(name string) (string, error) {
	want, known := tokens[name]
	if !known {
		return "", fmt.Errorf("unknown token %q", name)
	}
	me, err := user.Current()
	if err != nil {
		return "", err
	}
	folder := ""
	switch runtime.GOOS {
	case "windows":
		folder = filepath.Join(os.Getenv("APPDATA"), "RightKit")
		if value := strings.TrimSpace(windowsCredential(want.keychain[0], me.Username)); value != "" {
			return value, nil
		}
	case "darwin":
		folder = filepath.Join(me.HomeDir, "Library", "Application Support", "RightKit")
		for _, service := range want.keychain {
			out, err := exec.Command("/usr/bin/security", "find-generic-password", "-a", me.Username, "-s", service, "-w").Output()
			if value := strings.TrimSpace(string(out)); err == nil && value != "" {
				return value, nil
			}
		}
	}
	if folder != "" && want.file != "" {
		if bytes, err := os.ReadFile(filepath.Join(folder, want.file)); err == nil && strings.TrimSpace(string(bytes)) != "" {
			return strings.TrimSpace(string(bytes)), nil
		}
	}
	if value := strings.TrimSpace(os.Getenv(want.env)); value != "" {
		return value, nil
	}
	return "", fmt.Errorf("the %s token is not on this machine: looked in the keychain (over SSH it is locked), the RightKit credentials folder and %s (a CI job sets that from a secret)", name, want.env)
}
