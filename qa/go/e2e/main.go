package e2e

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

var binaryPath string

func Main(m *testing.M) {
	path, err := resolveBinary()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}
	binaryPath = path
	os.Exit(m.Run())
}

func resolveBinary() (string, error) {
	path := os.Getenv(product.BinaryVariable)
	if path == "" {
		if target := os.Getenv(product.TargetDirVariable); target != "" {
			path = filepath.Join(target, "release", product.BinaryName)
		}
	}
	if path == "" {
		return "", fmt.Errorf("set %s to the release %s binary under test (or %s to the build that made it)", product.BinaryVariable, product.BinaryName, product.TargetDirVariable)
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	info, err := os.Stat(abs)
	if err != nil || info.IsDir() {
		return "", fmt.Errorf("%s=%s is not a file", product.BinaryVariable, path)
	}
	return abs, nil
}

func Binary() string {
	return binaryPath
}

func ProviderKey() string {
	value := strings.TrimSpace(os.Getenv(product.KeyVariable))
	if strings.HasPrefix(value, "<") && strings.HasSuffix(value, ">") {
		value = value[1 : len(value)-1]
	}
	return value
}

func RequireThrowawayAccount(t testing.TB, reason string) {
	t.Helper()
	if os.Getenv(product.ThrowawayVariable) != "1" {
		t.Skipf("%s; set %s=1 only where the account's %s state is disposable", reason, product.ThrowawayVariable, product.Name)
	}
}

func RepoRoot(t testing.TB) string {
	t.Helper()
	dir, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	for {
		if _, err := os.Stat(filepath.Join(dir, filepath.FromSlash(product.RootMarker))); err == nil {
			return dir
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			t.Fatal("repository root not found above the test directory")
		}
		dir = parent
	}
}
