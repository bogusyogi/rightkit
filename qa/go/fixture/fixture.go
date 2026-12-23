package fixture

import (
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

type Main func(args []string) int

func Dispatch(mains map[string]Main) {
	name := strings.TrimSuffix(filepath.Base(os.Args[0]), ".exe")
	if main, ok := lookup(mains, name); ok {
		os.Exit(main(os.Args[1:]))
	}
}

func lookup(mains map[string]Main, name string) (Main, bool) {
	if main, ok := mains[name]; ok {
		return main, true
	}
	for key, main := range mains {
		if prefix, found := strings.CutSuffix(key, "*"); found && strings.HasPrefix(name, prefix) {
			return main, true
		}
	}
	return nil, false
}

func SelfPath() string {
	if self, err := os.Executable(); err == nil {
		return self
	}
	name := os.Args[0]
	if !strings.ContainsRune(name, filepath.Separator) {
		if found, err := exec.LookPath(name); err == nil {
			name = found
		}
	}
	if absolute, err := filepath.Abs(name); err == nil {
		return absolute
	}
	return name
}

func Settings() map[string]string {
	out := map[string]string{}
	self := SelfPath()
	data, err := os.ReadFile(self + ".json")
	if err != nil {
		return out
	}
	json.Unmarshal(data, &out)
	return out
}

func install(t testing.TB, dir, name string, config map[string]string) string {
	t.Helper()
	source, err := os.Executable()
	if err != nil {
		t.Fatalf("the test binary path: %v", err)
	}
	existing := dir
	for {
		if _, err := os.Stat(existing); err == nil {
			break
		}
		parent := filepath.Dir(existing)
		if parent == existing {
			break
		}
		existing = parent
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatalf("mkdir %s: %v", dir, err)
	}
	var created []string
	for made := dir; made != existing && made != filepath.Dir(made); made = filepath.Dir(made) {
		created = append(created, made)
	}
	target := filepath.Join(dir, name)
	temporary := target + ".installing"
	in, err := os.Open(source)
	if err != nil {
		t.Fatalf("open %s: %v", source, err)
	}
	defer in.Close()
	out, err := os.OpenFile(temporary, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o755)
	if err != nil {
		t.Fatalf("create %s: %v", temporary, err)
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		t.Fatalf("copy the fixture to %s: %v", temporary, err)
	}
	out.Close()
	os.Chmod(temporary, 0o755)
	if err := os.Rename(temporary, target); err != nil {
		t.Fatalf("install %s: %v", target, err)
	}
	if config != nil {
		encoded, _ := json.Marshal(config)
		if err := os.WriteFile(target+".json", encoded, 0o644); err != nil {
			t.Fatalf("write the settings of %s: %v", target, err)
		}
	}
	ownLike(existing, append(created, target, target+".json")...)
	return target
}

func InstallFor(sb *e2e.Sandbox, dir, name string, config map[string]string) string {
	sb.T.Helper()
	target := install(sb.T, dir, name, config)
	sb.Own(target)
	sb.Own(target + ".json")
	return target
}

func Install(t testing.TB, dir, name string) string {
	t.Helper()
	return install(t, dir, name, nil)
}

func InstallWith(t testing.TB, dir, name string, config map[string]string) string {
	t.Helper()
	return install(t, dir, name, config)
}

func InstallNode(sb *e2e.Sandbox) string {
	sb.T.Helper()
	path := InstallFor(sb, sb.WS, "node", nil)
	sb.Env["PATH"] = sb.WS + string(os.PathListSeparator) + sb.Env["PATH"]
	exclude := filepath.Join(sb.WS, ".git", "info", "exclude")
	if _, err := os.Stat(filepath.Dir(exclude)); err == nil {
		if handle, err := os.OpenFile(exclude, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644); err == nil {
			handle.WriteString("/node\n")
			handle.Close()
			sb.Own(exclude)
		}
	}
	return path
}
