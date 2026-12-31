package registry

import (
	"archive/tar"
	"bytes"
	"cmp"
	"compress/gzip"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// bench is a real git repository, a local server in place of the two registries, and a stand-in for the programs that would publish.
type bench struct {
	*Publisher
	t      *testing.T
	calls  []string
	slept  []time.Duration
	live   map[string]string
	stored func(workspace string) storedPass
	upload func(crate string) error
	npm    map[string]npmVersion
	tags   map[string]string
	// built is what the npm package's build wrote into its archive.
	built    string
	mu       sync.Mutex
	versions map[string]string
}

func newBench(t *testing.T, files map[string]string) *bench {
	t.Helper()
	b := &bench{t: t, live: map[string]string{}, npm: map[string]npmVersion{}, tags: map[string]string{}}
	server := httptest.NewServer(b)
	t.Cleanup(server.Close)
	repo := t.TempDir()
	p, err := New(repo, "")
	if err != nil {
		t.Fatal(err)
	}
	p.Index, p.NPM, p.Gate, p.Cargo = server.URL, server.URL, "gate", "cargo"
	p.Log = func(string) {}
	p.Sleep = func(d time.Duration) { b.mu.Lock(); b.slept = append(b.slept, d); b.mu.Unlock() }
	p.Token = func(string) (string, error) { return "test-token", nil }
	p.Run = b.run
	b.Publisher = p
	b.git("init", "-q", "-b", "main")
	for name, text := range files {
		file := filepath.Join(repo, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(file, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	b.git("add", "-A", "-f")
	b.git("commit", "-qm", "one")
	b.git("remote", "add", "origin", repo)
	b.Commit = b.git("rev-parse", "HEAD")
	tree := b.git("rev-parse", "HEAD^{tree}")
	b.stored = func(workspace string) storedPass {
		return storedPass{Commit: b.Commit, Tree: tree, To: "build", ClassA: "pass", Tests: "pass", Build: strings.Repeat("a", 64), Test: strings.Repeat("b", 64), Workspaces: map[string]json.RawMessage{workspace: json.RawMessage("{}")}}
	}
	b.upload = func(string) error { return nil }
	return b
}

func (b *bench) git(args ...string) string {
	b.t.Helper()
	out, err := run(Command{Name: "git", Args: append([]string{"-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"}, args...), Dir: b.Repo})
	if err != nil {
		b.t.Fatal(err)
	}
	return strings.TrimSpace(out)
}

func (b *bench) run(c Command) (string, error) {
	args := c.Args
	if c.Name == "cmd.exe" {
		c.Name, args = args[3], args[4:]
	}
	switch c.Name {
	case "git":
		return run(c)
	case "gate":
		if slices.Equal(args, []string{"version", "--json"}) {
			return `{"kind":"gate-version","status":"complete","version":"0.6.41"}`, nil
		}
		b.mu.Lock()
		b.calls = append(b.calls, "gate "+args[0]+" "+args[len(args)-1])
		b.mu.Unlock()
		out, err := json.Marshal(b.stored(args[len(args)-1]))
		return string(out), err
	case "cargo":
		return b.cargo(args)
	case "pnpm":
		b.mu.Lock()
		b.calls = append(b.calls, "pnpm "+args[0])
		b.mu.Unlock()
		if args[0] == "pack" {
			return "", os.WriteFile(filepath.Join(args[2], "rightkit-ax.tgz"), packed(b.t, b.built), 0o644)
		}
		return "", nil
	case "npm":
		b.mu.Lock()
		b.calls = append(b.calls, "npm "+strings.Join(args[2:], " "))
		b.mu.Unlock()
		return "", b.upload("npm")
	}
	return "", fmt.Errorf("unexpected program %s", c.Name)
}

func (b *bench) cargo(args []string) (string, error) {
	manifest := args[slices.Index(args, "--manifest-path")+1]
	if args[0] == "metadata" {
		// The crates as cargo lists them: b needs a, and a uses b only in its tests.
		root := filepath.Dir(manifest)
		if _, err := os.Stat(filepath.Join(root, "vendor", "patched", "Cargo.toml")); err != nil {
			return "", err
		}
		one := func(name string, needs string) string {
			file, _ := json.Marshal(filepath.Join(root, "crates", name, "Cargo.toml"))
			return fmt.Sprintf(`{"name":%q,"version":"0.1.0","manifest_path":%s,"dependencies":[%s]}`, name, file, needs)
		}
		return `{"packages":[` + one("rightkit-bb", `{"name":"rightkit-aa","kind":null}`) + "," + one("rightkit-aa", `{"name":"rightkit-bb","kind":"dev"}`) + `]}`, nil
	}
	name := filepath.Base(filepath.Dir(manifest))
	b.mu.Lock()
	b.calls = append(b.calls, args[0]+" "+name)
	b.mu.Unlock()
	if args[0] == "package" {
		version := "0.1.0"
		if text, err := os.ReadFile(manifest); err != nil {
			return "", err
		} else if strings.Contains(string(text), ClaimVersion) {
			version = ClaimVersion
		}
		target := filepath.Join(args[slices.Index(args, "--target-dir")+1], "package")
		if err := os.MkdirAll(target, 0o755); err != nil {
			return "", err
		}
		packages := []string{}
		for i := 0; i < len(args); i++ {
			if args[i] == "--package" && i+1 < len(args) {
				packages = append(packages, args[i+1])
			}
		}
		if len(packages) == 0 {
			packages = []string{name}
		}
		for _, packageName := range packages {
			if v := b.versions[packageName]; v != "" {
				version = v
			}
			file := filepath.Join(target, packageName+"-"+version+".crate")
			if err := os.WriteFile(file, []byte(packageName), 0o644); err != nil {
				return "", err
			}
		}
		return "", nil
	}
	err := b.upload(name)
	if err == nil {
		b.mu.Lock()
		b.live[name] = sum(name)
		b.mu.Unlock()
	}
	return "", err
}

// packed is an npm archive with one built file.
func packed(t *testing.T, text string) []byte {
	t.Helper()
	var archive bytes.Buffer
	zipped := gzip.NewWriter(&archive)
	files := tar.NewWriter(zipped)
	header := tar.Header{Name: "package/dist/index.js", Typeflag: tar.TypeReg, Mode: 0o644, Size: int64(len(text))}
	err := files.WriteHeader(&header)
	if err == nil {
		_, err = files.Write([]byte(text))
	}
	if err := errors.Join(err, files.Close(), zipped.Close()); err != nil {
		t.Fatal(err)
	}
	return archive.Bytes()
}

func sum(name string) string { return fmt.Sprintf("%x", sha256.Sum256([]byte(name))) }

func (b *bench) ServeHTTP(out http.ResponseWriter, r *http.Request) {
	b.mu.Lock()
	defer b.mu.Unlock()
	path := strings.TrimPrefix(r.URL.Path, "/")
	if rest, ok := strings.CutPrefix(path, "@rightkit/ax"); ok {
		version := strings.TrimPrefix(rest, "/")
		if version == "" {
			_ = json.NewEncoder(out).Encode(npmList{Versions: b.npm, Tags: b.tags})
		} else if live, ok := b.npm[version]; ok {
			_ = json.NewEncoder(out).Encode(live)
		} else {
			http.NotFound(out, r)
		}
		return
	}
	name := path[strings.LastIndex(path, "/")+1:]
	if path != "ri/gh/"+name || b.live[name] == "" {
		http.NotFound(out, r)
		return
	}
	if version := b.versions[name]; version != "" {
		_ = json.NewEncoder(out).Encode(map[string]string{"vers": version, "cksum": b.live[name]})
		return
	}
	fmt.Fprintf(out, "{\"vers\":\"0.0.1\",\"cksum\":%q}\n{\"vers\":\"0.0.9\",\"cksum\":\"old\"}\n{\"vers\":\"0.1.0\",\"cksum\":%[1]q}\n", b.live[name])
}

func (b *bench) published() []string {
	var names []string
	for _, call := range b.calls {
		if name, ok := strings.CutPrefix(call, "publish "); ok {
			names = append(names, name)
		}
	}
	return names
}

func refused(t *testing.T, err error, want string) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), want) {
		t.Fatalf("got %v, want an error with %q", err, want)
	}
}

var crateFiles = map[string]string{
	"Cargo.toml": "[workspace]\n", "Cargo.lock": "version = 4\n", "vendor/patched/Cargo.toml": "[package]\n",
	"crates/rightkit-aa/Cargo.toml": "[package]\n", "crates/rightkit-bb/Cargo.toml": "[package]\n",
	knownRed: `{"macos":{}}`, secretRecords: `{"records":[]}`, denyRules: "", advisories: `{"exceptions":[]}`, assetGated: `{"crates":{}}`,
}

func TestCratesGoUpInTheOrderTheyNeedEachOther(t *testing.T) {
	b := newBench(t, crateFiles)
	if err := b.Crates([]string{"rightkit-bb", "rightkit-aa"}, false); err != nil {
		t.Fatal(err)
	}
	want := []string{"gate stored rightkit-aa", "gate stored rightkit-bb", "package rightkit-aa", "publish rightkit-aa", "package rightkit-bb", "publish rightkit-bb"}
	if !slices.Equal(b.calls, want) {
		t.Fatalf("got %q", b.calls)
	}
}

func TestACrateIsRefusedBeforeAnythingIsPublished(t *testing.T) {
	both := []string{"rightkit-aa", "rightkit-bb"}
	for want, change := range map[string]func(*bench){
		"already on crates.io": func(b *bench) { b.live["rightkit-bb"] = "x" },
		"its tests are":        func(b *bench) { b.breakStored(func(s *storedPass) { s.Tests = "fail" }) },
		"its checks are":       func(b *bench) { b.breakStored(func(s *storedPass) { s.ClassA = "" }) },
		"answered for tree":    func(b *bench) { b.breakStored(func(s *storedPass) { s.Tree = "f" }) },
		"answered for commit":  func(b *bench) { b.breakStored(func(s *storedPass) { s.Commit = "f" }) },
		"answered for stage":   func(b *bench) { b.breakStored(func(s *storedPass) { s.To = "preflight" }) },
		"no digest":            func(b *bench) { b.breakStored(func(s *storedPass) { s.Build = "" }) },
		"lists no such":        func(b *bench) { b.breakStored(func(s *storedPass) { s.Workspaces = nil }) },
		"is not on origin/main": func(b *bench) {
			b.git("checkout", "-q", "-b", "side")
			b.git("commit", "-q", "--allow-empty", "-m", "two")
			b.Commit = b.git("rev-parse", "HEAD")
		},
	} {
		t.Run(want, func(t *testing.T) {
			b := newBench(t, crateFiles)
			change(b)
			refused(t, b.Crates(both, false), want)
			if got := b.published(); got != nil {
				t.Fatalf("published %q", got)
			}
		})
	}
	b := newBench(t, crateFiles)
	refused(t, b.Crates([]string{"rightkit-cc"}, false), "no crate rightkit-cc")
	refused(t, b.Crates([]string{"serde"}, false), "not a RightKit crate")
}

func (b *bench) breakStored(change func(*storedPass)) {
	good := b.stored
	b.stored = func(workspace string) storedPass {
		s := good(workspace)
		if workspace == "rightkit-bb" {
			change(&s)
		}
		return s
	}
}

func TestResumeAndCheck(t *testing.T) {
	b := newBench(t, crateFiles)
	b.CheckOnly = true
	if err := b.Crates([]string{"rightkit-aa"}, false); err != nil || b.published() != nil {
		t.Fatal(err, b.published())
	}
	b.CheckOnly = false
	b.live["rightkit-aa"] = sum("rightkit-aa")
	if err := b.Crates([]string{"rightkit-aa", "rightkit-bb"}, true); err != nil {
		t.Fatal(err)
	}
	if got := b.published(); !slices.Equal(got, []string{"rightkit-bb"}) {
		t.Fatalf("published %q", got)
	}
}

func TestARateLimitIsWaitedOut(t *testing.T) {
	b := newBench(t, crateFiles)
	left := 2
	b.upload = func(string) error {
		if left--; left >= 0 {
			return errors.New("the remote server responded with an error (status 429 Too Many Requests): You have published too many updates")
		}
		return nil
	}
	if err := b.Crates([]string{"rightkit-aa"}, false); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(b.slept, []time.Duration{time.Minute, time.Minute}) {
		t.Fatalf("slept %v", b.slept)
	}
	now := time.Date(2026, 12, 27, 0, 45, 0, 0, time.UTC)
	wait, limited := rateLimit("429 Too Many Requests: Please try again after Sun, 27 Dec 2026 00:45:39 GMT and see", now)
	if !limited || wait != 44*time.Second {
		t.Fatal(wait, limited)
	}
	if _, limited := rateLimit("error: crate 429 is broken", now); limited {
		t.Fatal("another failure was read as a rate limit")
	}
}

func TestTheIndexDecidesWhetherACrateIsLive(t *testing.T) {
	b := newBench(t, crateFiles)
	b.upload = func(name string) error { b.live[name] = sum(name); return errors.New("connection closed") }
	if err := b.Crates([]string{"rightkit-aa"}, false); err != nil {
		t.Fatal("a lost answer was taken for a failure:", err)
	}
	b = newBench(t, crateFiles)
	b.upload = func(name string) error { b.live[name] = "other"; return errors.New("already uploaded") }
	refused(t, b.Crates([]string{"rightkit-aa"}, false), "not the packaged")
	b = newBench(t, crateFiles)
	b.upload = func(string) error { return errors.New("not an owner") }
	refused(t, b.Crates([]string{"rightkit-aa", "rightkit-bb"}, false), "not an owner")
	if got := b.published(); !slices.Equal(got, []string{"rightkit-aa"}) {
		t.Fatalf("went on after a failure: %q", got)
	}
}

func TestAnArchiveCannotWriteOutsideItsFolder(t *testing.T) {
	outside := t.TempDir()
	for _, headers := range [][]tar.Header{
		{{Name: "../out", Typeflag: tar.TypeReg, Mode: 0o644}},
		{{Name: "link", Typeflag: tar.TypeSymlink, Linkname: outside}, {Name: "link/out", Typeflag: tar.TypeReg, Mode: 0o644}},
	} {
		if runtime.GOOS == "windows" && headers[0].Typeflag == tar.TypeSymlink {
			continue
		}
		var archive bytes.Buffer
		w := tar.NewWriter(&archive)
		for _, h := range headers {
			if err := w.WriteHeader(&h); err != nil {
				t.Fatal(err)
			}
		}
		if err := w.Close(); err != nil {
			t.Fatal(err)
		}
		if err := untar(&archive, t.TempDir()); err == nil {
			t.Fatalf("%s was written", headers[len(headers)-1].Name)
		}
	}
	if left, _ := os.ReadDir(outside); len(left) != 0 {
		t.Fatal("a file was written outside")
	}
}

// npmBench runs as the named system on every machine, so both ways of signing in are tested everywhere.
func npmBench(t *testing.T, system, version string, more ...string) *bench {
	t.Helper()
	b := newBench(t, map[string]string{
		"packages/ax/package.json": fmt.Sprintf(`{"name":"@rightkit/ax","version":%q%s}`, version, strings.Join(append([]string{""}, more...), ",")),
		".gate.toml":               "[workspace.ax]\ndir = \"packages/ax\"\n",
		".gitignore":               "node_modules\n",
		knownRed:                   `{"macos":{}}`,
		secretRecords:              `{"records":[]}`,
	})
	if err := os.MkdirAll(filepath.Join(b.Repo, "node_modules"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(b.Repo, "node_modules", ".modules.yaml"), []byte("storeDir: /store/v10\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	home := t.TempDir()
	if err := os.WriteFile(filepath.Join(home, ".npmrc"), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	b.System, b.Home = system, func() (string, error) { return home, nil }
	b.upload = func(string) error {
		live := npmVersion{Version: version}
		live.Dist.Shasum = fmt.Sprintf("%x", sha1.Sum(packed(t, b.built)))
		b.npm[version] = live
		b.tags["rc"] = version
		return nil
	}
	return b
}

func TestAnNPMPackageIsCheckedPackedAndPublished(t *testing.T) {
	for _, system := range []string{"darwin", "windows"} {
		t.Run(system, func(t *testing.T) {
			b := npmBench(t, system, "1.0.0")
			if err := b.Package("@rightkit/ax", ""); err != nil {
				t.Fatal(err)
			}
			if len(b.calls) != 5 || b.calls[0] != "gate preflight ax" || !strings.HasPrefix(b.calls[4], "npm --access public --provenance=false") || strings.Contains(b.calls[4], "test-token") {
				t.Fatalf("got %q", b.calls)
			}
			home, _ := b.Home()
			if own := strings.Contains(b.calls[4], filepath.Join(home, ".npmrc")); own != (system == "windows") {
				t.Fatalf("signed in the other system's way: %q", b.calls[4])
			}
			refused(t, b.Package("@rightkit/ax", ""), "already on npm")
		})
	}
}

func TestAPackageThatGatePacksIsPublishedAsGateStoredIt(t *testing.T) {
	for name, test := range map[string]struct {
		packedBy, step, sum, want string
		extra                     bool
	}{
		"as stored":        {packedBy: "gate", step: "package:1"},
		"changed since":    {packedBy: "gate", step: "package:1", sum: strings.Repeat("0", 64), want: "Gate stored"},
		"not packed":       {packedBy: "gate", step: "build:1", want: "made 0 archives"},
		"two archives":     {packedBy: "gate", step: "package:1", extra: true, want: "made 2 archives"},
		"an unknown maker": {packedBy: "me", step: "package:1", want: "only gate is known"},
	} {
		t.Run(name, func(t *testing.T) {
			b := npmBench(t, "darwin", "1.0.0", `"rightkit":{"packedBy":"`+test.packedBy+`"}`)
			folder, archive := t.TempDir(), packed(t, b.built)
			if err := os.WriteFile(filepath.Join(folder, "ax.tgz"), archive, 0o644); err != nil {
				t.Fatal(err)
			}
			sums := map[string]string{"ax.tgz": fmt.Sprintf("%x", sha256.Sum256(archive))}
			if test.sum != "" {
				sums["ax.tgz"] = test.sum
			}
			if test.extra {
				sums["other.tgz"] = sums["ax.tgz"]
			}
			record, err := json.Marshal(map[string]any{"stored": []any{map[string]any{"step": test.step, "folder": folder, "sha256": sums}}})
			if err != nil {
				t.Fatal(err)
			}
			good := b.stored
			b.stored = func(workspace string) storedPass {
				s := good(workspace)
				s.To, s.Workspaces = "package", map[string]json.RawMessage{"ax": record}
				return s
			}
			err = b.Package("@rightkit/ax", "")
			if test.want != "" {
				refused(t, err, test.want)
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if len(b.calls) != 3 || b.calls[1] != "gate stored ax" || !strings.HasPrefix(b.calls[2], "npm ") {
				t.Fatalf("got %q", b.calls)
			}
		})
	}
}

func TestWindowsNeedsItsSignInAndLinuxIsRefused(t *testing.T) {
	b := npmBench(t, "windows", "1.0.0")
	empty := t.TempDir()
	b.Home = func() (string, error) { return empty, nil }
	b.Token = func(string) (string, error) { t.Error("Windows read a token"); return "", nil }
	refused(t, b.Package("@rightkit/ax", ""), "no npm sign-in")
	refused(t, npmBench(t, "linux", "1.0.0").Package("@rightkit/ax", ""), "from the Mac or the Windows machine")
}

func TestAPreReleaseNeedsItsOwnTag(t *testing.T) {
	b := npmBench(t, "darwin", "1.0.0-rc.1")
	refused(t, b.Package("@rightkit/ax", ""), "pre-release")
	refused(t, b.Package("@rightkit/ax", "latest"), "pre-release")
	refused(t, b.Package("@rightkit/ax", "v1"), "short lowercase word")
	if err := b.Package("@rightkit/ax", "rc"); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(b.calls[len(b.calls)-1], "--tag rc") {
		t.Fatalf("got %q", b.calls)
	}
}

func TestAnNPMFailureNamesNoToken(t *testing.T) {
	b := npmBench(t, "darwin", "1.0.0")
	b.upload = func(string) error { return errors.New("401 for test-token") }
	err := b.Package("@rightkit/ax", "")
	refused(t, err, "401 for <redacted>")
}

// The test values are put together here, so that this file holds none of them whole.
var testSecrets = map[string]string{
	"a private key":     "-----BEGIN RSA PRIVATE " + "KEY-----\nProc-Type: 4,ENCRYPTED\n\n" + strings.Repeat("A", 64),
	"an AWS access key": "AKIA" + strings.Repeat("Z", 16),
	"a GitHub token":    "ghp_" + strings.Repeat("a", 36),
	"an npm token":      "npm_" + strings.Repeat("a", 36),
}

func TestASecretIsNeverPublished(t *testing.T) {
	const file = "crates/rightkit-bb/src/lib.rs"
	with := func(more map[string]string) *bench {
		files := maps.Clone(crateFiles)
		maps.Copy(files, more)
		return newBench(t, files)
	}
	both := []string{"rightkit-aa", "rightkit-bb"}
	for what, secret := range testSecrets {
		b := with(map[string]string{file: secret})
		refused(t, b.Crates(both, false), "src/lib.rs ("+what+")")
		if got := b.published(); got != nil {
			t.Fatalf("published %q", got)
		}
		n := npmBench(t, "darwin", "1.0.0")
		n.built = secret
		refused(t, n.Package("@rightkit/ax", ""), "dist/index.js ("+what+")")

		record := func(text string) string {
			return fmt.Sprintf(`{"records":[{"path":%q,"kind":"fixture","sha256":"%x"}]}`, file, sha256.Sum256([]byte(text)))
		}
		refused(t, with(map[string]string{file: secret, secretRecords: record("older")}).Crates(both, false), what)
		if err := with(map[string]string{file: secret, secretRecords: record(secret)}).Crates(both, false); err != nil {
			t.Fatal(err)
		}
	}
	for _, name := range []string{".env", ".env.example", "keys/AuthKey.p8", "a.PEM"} {
		refused(t, with(map[string]string{"crates/rightkit-aa/" + name: ""}).Crates(both, false), name+" (its name)")
	}
}

func TestAUnitListedAsBrokenIsRefused(t *testing.T) {
	for _, key := range []string{"rightkit-aa", "rust:rightkit-aa", "crates/rightkit-aa"} {
		files := maps.Clone(crateFiles)
		files[knownRed] = fmt.Sprintf(`{"macos":{},"windows":{%q:"a test fails"}}`, key)
		b := newBench(t, files)
		refused(t, b.Crates([]string{"rightkit-aa"}, false), "for windows: a test fails")
	}
	b := npmBench(t, "darwin", "1.0.0")
	if err := os.WriteFile(filepath.Join(b.Repo, knownRed), []byte(`{"macos":{"npm:packages/ax":"it is broken"}}`), 0o644); err != nil {
		t.Fatal(err)
	}
	b.git("commit", "-qam", "red")
	b.Commit = b.git("rev-parse", "HEAD")
	refused(t, b.Package("@rightkit/ax", ""), "it is broken")
}

func TestAnIgnoredAdvisoryNeedsACurrentReview(t *testing.T) {
	const good = `{"exceptions":[{"id":"RUSTSEC-1","crate":"old","affectedVersions":["1.0.0"],"dependents":["rightkit-aa 0.1.0"],"path":"rightkit-aa -> old",` +
		`"owner":"o","rationale":"why","evidence":"src/lib.rs","reviewBy":"2026-12-15","approvedBy":"Adrian"}]}`
	const lock = "[[package]]\nname = \"old\"\nversion = \"1.0.0\"\n[[package]]\nname = \"rightkit-aa\"\nversion = \"0.2.0\"\ndependencies = [\"old\"]\n"
	for name, c := range map[string]struct{ from, to, moreLock, day, want string }{
		"on its last day":       {day: "2026-12-15"},
		"overdue":               {day: "2026-12-17", want: "was to be reviewed"},
		"no date":               {from: "2026-12-15", want: "was to be reviewed"},
		"no owner":              {from: `"owner":"o"`, to: `"owner":""`, want: "needs a crate"},
		"no evidence":           {from: "src/lib.rs", want: "needs a crate"},
		"another reason":        {from: `"why"`, to: `"because"`, want: "needs a crate"},
		"not listed":            {from: "RUSTSEC-1", to: "RUSTSEC-2", want: "does not ignore"},
		"no entry at all":       {from: good, to: `{"exceptions":[]}`, want: "does not explain"},
		"another version":       {moreLock: "[[package]]\nname = \"old\"\nversion = \"1.1.0\"\n", want: "was not reviewed for old 1.1.0"},
		"another crate uses it": {moreLock: "[[package]]\nname = \"new\"\nversion = \"1.0.0\"\ndependencies = [\"old 1.0.0\"]\n", want: "its use in new"},
	} {
		t.Run(name, func(t *testing.T) {
			files := maps.Clone(crateFiles)
			files[denyRules] = "[advisories]\nignore = [{ id = \"RUSTSEC-1\", reason = \"why\" }]\n"
			files[advisories] = strings.ReplaceAll(good, c.from, c.to)
			if c.from == "" {
				files[advisories] = good
			}
			files["Cargo.lock"] = lock + c.moreLock
			b := newBench(t, files)
			now, err := time.Parse(time.DateOnly, cmp.Or(c.day, "2026-12-01"))
			if err != nil {
				t.Fatal(err)
			}
			if err = b.advisoriesReviewed(now); c.want == "" && err != nil {
				t.Fatal(err)
			} else if c.want != "" {
				refused(t, err, c.want)
			}
		})
	}
}

func TestACrateWhoseTestsMaySkipMustBeNamed(t *testing.T) {
	files := maps.Clone(crateFiles)
	files["crates/rightkit-aa/tests/a.rs"] = `var("RIGHTKIT_REQUIRE_ASSETS")`
	refused(t, newBench(t, files).Crates([]string{"rightkit-aa"}, false), "list the crate in")
	files[assetGated] = `{"crates":{"rightkit-aa":"a speech model"}}`
	both := []string{"rightkit-aa", "rightkit-bb"}
	b := newBench(t, files)
	refused(t, b.Crates(both, false), "a speech model")
	b.WithoutAssets = both
	refused(t, b.Crates(both, false), "--without-assets names rightkit-bb")
	b.WithoutAssets = []string{"rightkit-aa"}
	refused(t, b.Crates([]string{"rightkit-bb"}, false), "--without-assets names rightkit-aa")
	if got := b.published(); got != nil {
		t.Fatalf("published %q", got)
	}
	if err := b.Crates(both, false); err != nil {
		t.Fatal(err)
	}
}
