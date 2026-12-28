package ownership

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

func requireGit(t *testing.T) {
	t.Helper()
	if _, err := exec.LookPath("git"); err != nil {
		t.Fatal("git is not on PATH; ownership packets are built from git ranges")
	}
}

// isolateGit keeps the developer's git configuration out of commits and diffs.
func isolateGit(t *testing.T) {
	t.Helper()
	config := filepath.Join(t.TempDir(), "gitconfig")
	if err := os.WriteFile(config, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("GIT_CONFIG_GLOBAL", config)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	// The user ignore and attributes files still default to ~/.config/git.
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	// A git hook exports these, and they would aim git at the real repository.
	for _, name := range []string{"GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE"} {
		t.Setenv(name, "")
		os.Unsetenv(name)
	}
}

func gitRun(t *testing.T, dir string, args ...string) string {
	t.Helper()
	full := append([]string{"-c", "user.name=AX test", "-c", "user.email=test@example.invalid", "-c", "core.autocrlf=false"}, args...)
	command := exec.Command("git", full...)
	command.Dir = dir
	out, err := command.CombinedOutput()
	if err != nil {
		t.Fatalf("git %v: %v: %s", args, err, out)
	}
	return strings.TrimSpace(string(out))
}

func put(t *testing.T, root, relPath, content string) {
	t.Helper()
	path := filepath.Join(root, filepath.FromSlash(relPath))
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

const (
	catalogFile = "rightkit/crates/rightkit-ownership/catalog/ownership-catalog.json"
	readmeFile  = "rightkit/packages/oauth/README.md"
	changedFile = "rightkit/packages/oauth/src/signin.mjs"
)

type fixture struct{ root, base, head string }

func repoFixtureWith(t *testing.T, catalog, readme, before, after string) fixture {
	t.Helper()
	requireGit(t)
	isolateGit(t)
	root := t.TempDir()
	gitRun(t, root, "init", "-q")
	put(t, root, catalogFile, catalog)
	put(t, root, readmeFile, readme)
	put(t, root, changedFile, before)
	gitRun(t, root, "add", ".")
	gitRun(t, root, "commit", "-qm", "base")
	base := gitRun(t, root, "rev-parse", "HEAD")
	put(t, root, changedFile, after)
	gitRun(t, root, "add", ".")
	gitRun(t, root, "commit", "-qm", "head")
	return fixture{root: root, base: base, head: gitRun(t, root, "rev-parse", "HEAD")}
}

func repoFixture(t *testing.T) fixture {
	t.Helper()
	return repoFixtureWith(t,
		`{"schema":1,"capabilities":[{"package":"rightkit-oauth","capability":"oauth-sign-in","summary":"OAuth flow","fingerprints":[{"id":"oauth.source.flow","type":"source","pattern":"device_flow"}]}]}`,
		"# OAuth API\nUse shared device-flow helper.\n",
		"fn login() { shared_oauth(); }\n",
		"fn login() { local_device_flow(); }\n")
}

func build(t *testing.T, f fixture) Packet {
	t.Helper()
	packet, err := BuildPacket(f.root, f.base, f.head)
	if err != nil {
		t.Fatal(err)
	}
	return packet
}

func receiptFor(packet Packet, supervision map[string]any, finding map[string]any) map[string]any {
	return map[string]any{
		"requestId":   packet.RequestID,
		"inputHash":   packet.InputHash,
		"usage":       map[string]any{"costUsd": 0.12},
		"supervision": supervision,
		"review":      map[string]any{"findings": []any{finding}},
	}
}

func supervisionFor(sessionID, backend, tools string) map[string]any {
	return map[string]any{
		"identity":            map[string]any{"verified": true, "sessionId": sessionID, "backend": backend, "tools": tools},
		"nativeReceiptDigest": strings.Repeat("c", 64),
		"transcript":          map[string]any{"verified": true, "digest": strings.Repeat("a", 64)},
		"controlWrite":        map[string]any{"verified": true},
		"reconnect":           map[string]any{"verified": true},
		"completion":          map[string]any{"verified": true, "status": "completed"},
	}
}

func goodFinding() map[string]any {
	return map[string]any{"file": changedFile, "line": 1, "catalogRefs": []any{"oauth.source.flow"}, "rationale": "Local flow appears to overlap shared capability.", "confidence": 0.78}
}

func TestPreparesBoundedRangePacket(t *testing.T) {
	f := repoFixture(t)
	packet := build(t, f)
	if packet.State != "prepared" || !packet.AdvisoryOnly || packet.Authority.MayApproveExceptions || packet.Authority.MayBlockChanges {
		t.Fatalf("unexpected state or authority: %+v", packet)
	}
	if packet.Range.Base != f.base || packet.Range.Head != f.head {
		t.Fatalf("range %+v", packet.Range)
	}
	if len(packet.ChangedFiles) != 1 || packet.ChangedFiles[0] != changedFile {
		t.Fatalf("changed files %v", packet.ChangedFiles)
	}
	if !strings.Contains(packet.Source.Diff.Content, "local_device_flow") {
		t.Fatal("diff lacks the change")
	}
	if len(packet.Source.APISources) == 0 || packet.Source.APISources[0].Path != readmeFile {
		t.Fatalf("api sources %+v", packet.Source.APISources)
	}
	if !regexp.MustCompile(`^[a-f0-9]{64}$`).MatchString(packet.RequestID) {
		t.Fatalf("request id %q", packet.RequestID)
	}
	if packet.ProviderState.Status != "not_started" || packet.Limits.MaxCostUSD != 1.5 {
		t.Fatalf("provider state %+v limits %+v", packet.ProviderState, packet.Limits)
	}
	data, err := os.ReadFile(filepath.Join(f.root, filepath.FromSlash(changedFile)))
	if err != nil || !strings.Contains(string(data), "local_device_flow") {
		t.Fatalf("worktree was touched: %v", err)
	}
}

func TestRejectsOversizedRange(t *testing.T) {
	f := repoFixture(t)
	limits := Limits
	limits.MaxDiffBytes = 8
	_, err := buildPacket(f.root, f.base, f.head, limits)
	if err == nil || !strings.Contains(err.Error(), "split review") {
		t.Fatalf("got %v", err)
	}
}

func TestReceiptRequiresSupervisedEvidence(t *testing.T) {
	packet := build(t, repoFixture(t))
	receipt := receiptFor(packet, supervisionFor("session-1", "claude", "read"), goodFinding())
	result := ValidateReceipt(packet, receipt)
	if !result.Valid || result.State != "completed" || !result.AdvisoryOnly || len(result.Findings) != 1 {
		t.Fatalf("%+v", result)
	}
	receipt["supervision"] = map[string]any{"identity": map[string]any{"verified": true}}
	incomplete := ValidateReceipt(packet, receipt)
	if incomplete.Valid || incomplete.State != "receipt_incomplete" {
		t.Fatalf("%+v", incomplete)
	}
}

func TestFindingsMustGroundPathsAndFingerprints(t *testing.T) {
	packet := build(t, repoFixture(t))
	finding := map[string]any{"file": "outside.rs", "line": 3, "catalogRefs": []any{"made.up"}, "rationale": "Concern.", "confidence": 0.5}
	result := ValidateReceipt(packet, receiptFor(packet, supervisionFor("s", "pi", "none"), finding))
	if result.Valid {
		t.Fatalf("%+v", result)
	}
	// Each bad field alone is refused too.
	for key, value := range map[string]any{"file": "outside.rs", "line": 0, "catalogRefs": []any{"made.up"}, "rationale": " ", "confidence": 2} {
		one := goodFinding()
		one[key] = value
		if ValidateReceipt(packet, receiptFor(packet, supervisionFor("s", "pi", "none"), one)).Valid {
			t.Errorf("accepted a finding with bad %s", key)
		}
	}
}

func TestReceiptRefusedWhenPacketChanged(t *testing.T) {
	packet := build(t, repoFixture(t))
	packet.Source.Diff.Content = "altered"
	result := ValidateReceipt(packet, map[string]any{})
	if result.Valid || !strings.Contains(strings.Join(result.Errors, " "), "diff content digest mismatch") {
		t.Fatalf("%+v", result)
	}
	if _, err := AssertPacket(packet); err == nil {
		t.Fatal("a tampered packet was accepted")
	}
}

// The expected values were produced by the Node implementation over the same
// repository (same content, identity and commit dates).
// They were made again after the catalog moved: Node's ownership-review.mjs (3f88968995^) with only its catalog path changed.
func TestMatchesNodeBytes(t *testing.T) {
	t.Setenv("GIT_AUTHOR_DATE", "2020-01-02T03:04:05Z")
	t.Setenv("GIT_COMMITTER_DATE", "2020-01-02T03:04:05Z")
	f := repoFixtureWith(t,
		`{"zeta":"<a>&\u2028\u0001","schema":1,"10":1e21,"2":1.50,"n":[1e-7,-0,100],"capabilities":[{"fingerprints":[{"id":"oauth.source.flow"}]}],"zeta":"<b>&`+"\u2028"+`"}`,
		"# OAuth <API> & \u2029 token=abcdefgh12345\n",
		"fn login() { shared_oauth(); }\n",
		"fn login() { <local> & \u2028 é 😀 \t\b\f "+"\xff\xfe\xe2\x82\x41\xed\xa0\x80"+" }\n")
	if f.base != "f87f4fbb594fb60406289368af2854d0de061dc0" || f.head != "860d51b6b6035d2f65ca73c68aef31cab94544d7" {
		t.Fatalf("fixture commits differ from the Node run: %s %s", f.base, f.head)
	}
	packet := build(t, f)
	path := filepath.Join(t.TempDir(), "packet.json")
	if err := WritePacket(path, packet); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := packet.InputHash; got != "a4fbe912580e76b3942e56c43f94bfd09436c7ed8826435eb927d38235712bf7" {
		t.Errorf("inputHash %s", got)
	}
	if got := packet.RequestID; got != "f0ae4f6144792d18d04511321e60f047769324b7272f08b746f878e790f66faa" {
		t.Errorf("requestId %s", got)
	}
	// The catalog limit has been raised since the Node run; nothing else in the file may differ.
	if got := sha256Hex(strings.Replace(string(data), "491520", "98304", 1)); got != "f558192509bd244102d6d4cd39c68c6164c1853ed6d83c26dd56ace4a1ed2aff" {
		t.Errorf("packet file digest %s:\n%s", got, data)
	}
	read, err := ReadJSON(path)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := AssertPacket(read); err != nil {
		t.Fatal(err)
	}
	if err := WritePacket(path, packet); err == nil || !strings.HasPrefix(err.Error(), "EEXIST") {
		t.Fatalf("an existing packet was replaced: %v", err)
	}
}

// The rightkit repository holds packages/ at its root; a workspace holds it under rightkit/.
func TestAPIDocsAreReadFromTheRepositoryRootToo(t *testing.T) {
	requireGit(t)
	repo := filepath.Join("..", "..", "..")
	sources, err := apiSources(repo, "HEAD", "", []string{"packages/terminal-ui/package.json"}, Limits.MaxAPIBytes)
	if err != nil {
		t.Fatal(err)
	}
	if len(sources) == 0 || sources[0].Path != "packages/terminal-ui/README.md" {
		t.Fatalf("no API doc of the changed package: %+v", sources)
	}
}

// The repository's own catalog at HEAD must fit a packet. Before, the path named the workspace
// layout (not found at the root of rightkit) and the cap was 96 KiB (the catalog is 343 KB).
func TestPacketBuildsAgainstTheRepositoryCatalog(t *testing.T) {
	requireGit(t)
	// This package sits three levels below the repository root (ax/internal/ownership).
	packet, err := BuildPacket(filepath.Join("..", "..", ".."), "HEAD", "HEAD")
	if err != nil {
		t.Fatalf("no packet for the repository's own catalog: %v", err)
	}
	if got := packet.Source.Catalog.Path; got != "crates/rightkit-ownership/catalog/ownership-catalog.json" {
		t.Fatalf("catalog path %q", got)
	}
	if got := packet.Source.Catalog.Bytes; got == 0 || got > Limits.MaxCatalogBytes {
		t.Fatalf("catalog is %d bytes; the cap is %d", got, Limits.MaxCatalogBytes)
	}
}
