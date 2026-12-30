package registry

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

const rootManifest = `// swift-tools-version: 6.1
import PackageDescription
// The one that apps resolve.
let package = Package(
    name: "RightKitSwift",
    products: [
        .library(name: "A", targets: ["A"]),
        .executable(name: "tool", targets: ["B"]),
    ],
    targets: [
        .target(name: "B", path: "swift/RightKitSwift/Sources/B", resources: [.process("x.txt")]),
        .target(name: "A", dependencies: ["B", .target(name: "B", condition: .when(platforms: [.macOS]))], path: "swift/RightKitSwift/Sources/A"),
        .testTarget(name: "ATests", dependencies: ["A"], path: "swift/RightKitSwift/Tests/ATests"),
    ]
)
`

const nestedManifest = `// swift-tools-version: 6.1
import PackageDescription
let package = Package(
    name: "RightKitSwift",
    products: [
        .library(name: "A", targets: ["A"]),
        .executable(name: "tool", targets: ["B"]),
    ],
    targets: [
        .target(name: "A", dependencies: ["B", .target(name: "B", condition: .when(platforms: [.macOS]))]), // in another order
        .testTarget(name: "ATests", dependencies: ["A"]),
        .target(name: "B", resources: [.process("x.txt")]),
    ]
)
`

// swiftBench is a real checkout whose origin has this repository's address, and leads to a bare repository beside it.
type swiftBench struct {
	*bench
	origin string
	env    map[string]string
}

func newSwiftBench(t *testing.T) *swiftBench {
	t.Helper()
	b := &swiftBench{origin: filepath.ToSlash(filepath.Join(t.TempDir(), "origin.git")), bench: newBench(t, map[string]string{
		"Package.swift": rootManifest, "swift/RightKitSwift/Package.swift": nestedManifest, "swift/RightKitSwift/VERSION": "0.9.0\n",
		"swift/RightKitSwift/CHANGELOG.md":      "# Changes\n\n## 0.9.0 - 2026-10-20\n\nbody\n",
		"swift/RightKitSwift/Sources/A/a.swift": "let a = 1\n", "swift/RightKitSwift/Sources/B/x.txt": "x\n", "swift/RightKitSwift/Tests/ATests/a.swift": "let t = 1\n",
		approvals: "{}",
	})}
	address := "https://github.com/" + swiftRepository + ".git"
	b.git("init", "-q", "--bare", "-b", "main", b.origin)
	b.git("config", "core.autocrlf", "false")
	b.git("remote", "set-url", "origin", address)
	b.git("config", "url."+b.origin+".insteadOf", address)
	// Only the bench's own rewrite counts as the address it stands for.
	real := b.Run
	b.Run = func(c Command) (string, error) {
		said, err := real(c)
		if len(c.Args) > 1 && c.Args[0] == "remote" && c.Args[1] == "get-url" {
			said = strings.ReplaceAll(said, b.origin, address)
		}
		return said, err
	}
	b.approve(b.approval())
	return b
}

func (b *swiftBench) approval() map[string]string {
	sum, err := b.swiftDigest(b.git("rev-parse", "HEAD"))
	if err != nil {
		b.t.Fatal(err)
	}
	return map[string]string{"registry": "swift", "name": swiftName, "version": "0.9.0", "sha256": sum, "reviewer": "Oracle", "reviewRef": "agent-review:one"}
}

func (b *swiftBench) approve(entries ...map[string]string) {
	b.t.Helper()
	text, err := json.Marshal(map[string]any{"schema": 2, "candidates": []string{}, "artifacts": entries})
	if err != nil {
		b.t.Fatal(err)
	}
	b.write(approvals, string(text))
	b.push()
}

func (b *swiftBench) write(name, text string) {
	b.t.Helper()
	file := filepath.Join(b.Repo, filepath.FromSlash(name))
	if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
		b.t.Fatal(err)
	}
	if err := os.WriteFile(file, []byte(text), 0o644); err != nil {
		b.t.Fatal(err)
	}
}

func (b *swiftBench) commitAll() {
	b.t.Helper()
	b.git("add", "-A", "-f")
	b.git("commit", "-q", "--allow-empty", "-m", "next")
	head := b.git("rev-parse", "HEAD")
	b.env = map[string]string{"GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REPOSITORY": swiftRepository, "GITHUB_REF": "refs/heads/main",
		"GITHUB_WORKFLOW_REF": swiftWorkflow, "GITHUB_SHA": head, "GITHUB_TOKEN": "s3cret", "RUNNER_TEMP": b.t.TempDir(),
		"PUBLISH_SWIFT_VERSION": "0.9.0", "PUBLISH_SWIFT_COMMIT": head, "PUBLISH_DRY_RUN": "false"}
}

func (b *swiftBench) push() {
	b.t.Helper()
	b.commitAll()
	b.git("push", "-q", "origin", "main")
}

func (b *swiftBench) verify() (*swiftRelease, error) {
	return b.verifySwift(func(name string) string { return b.env[name] })
}

func TestASwiftReleaseIsVerifiedThenTagged(t *testing.T) {
	b := newSwiftBench(t)
	r, err := b.verify()
	if err != nil {
		t.Fatal(err)
	}
	if r.date != "2026-10-20" || r.review != "agent-review:one" || r.digest != b.approval()["sha256"] {
		t.Fatalf("%+v", r)
	}
	if said := b.git("ls-remote", "--tags", "origin") + b.git("tag", "-l"); said != "" {
		t.Fatalf("verifying made a tag: %s", said)
	}
	if err := b.tagSwift(r, "s3cret"); err != nil {
		t.Fatal(err)
	}
	if got, want := b.git("ls-remote", "--tags", "origin"), r.commit+"\trefs/tags/0.9.0"; got != want {
		t.Fatalf("origin has %q, want the one light tag %q", got, want)
	}
	if err := swiftReceipt(r, func(name string) string { return b.env[name] }); err != nil {
		t.Fatal(err)
	}
	text, err := os.ReadFile(filepath.Join(b.env["RUNNER_TEMP"], "swift-publication", "receipt.json"))
	if err != nil || !strings.Contains(string(text), r.digest) || strings.Contains(string(text), "s3cret") {
		t.Fatalf("%v %s", err, text)
	}
}

func TestOnlyTheWorkflowsOwnRequestIsAccepted(t *testing.T) {
	b := newSwiftBench(t)
	good := b.env
	for name, values := range map[string][]string{
		"PUBLISH_SWIFT_VERSION": {"v0.9.0", "0.9", "0.9.0-rc.1", "01.2.3", "", "0.9.0 ", "0.9.0\n--force"},
		"PUBLISH_SWIFT_COMMIT":  {"main", strings.Repeat("A", 40), strings.Repeat("a", 39), strings.Repeat("a", 41), "", good["GITHUB_SHA"] + " "},
		"PUBLISH_DRY_RUN":       {"", "TRUE", "yes", "1"},
		"GITHUB_ACTIONS":        {"", "false"}, "GITHUB_EVENT_NAME": {"push"}, "GITHUB_REPOSITORY": {"someone/rightkit"},
		"GITHUB_REF":          {"refs/heads/topic", "refs/tags/0.9.0"},
		"GITHUB_WORKFLOW_REF": {swiftRepository + "/.github/workflows/publish.yml@refs/heads/main", strings.Replace(swiftWorkflow, "main", "topic", 1)},
		"GITHUB_SHA":          {strings.Repeat("b", 40)}, "GITHUB_TOKEN": {""}, "RUNNER_TEMP": {"relative", ""},
	} {
		for _, value := range values {
			b.env = maps.Clone(good)
			b.env[name] = value
			if _, err := b.verify(); err == nil {
				t.Errorf("%s=%q was accepted", name, value)
			}
		}
	}
}

func TestACheckoutThatIsNotTheReleaseIsRefused(t *testing.T) {
	for want, spoil := range map[string]func(b *swiftBench){
		"not the requested commit": func(b *swiftBench) {
			b.env["PUBLISH_SWIFT_COMMIT"] = b.Commit
			b.env["GITHUB_SHA"] = b.Commit
		},
		"origin is not": func(b *swiftBench) {
			b.git("remote", "set-url", "origin", "https://github.com/Orthic-Labs/rightkit.git")
		},
		"has changes":           func(b *swiftBench) { b.write("stray.txt", "x") },
		"is not on origin/main": func(b *swiftBench) { b.commitAll() },
		"already exists here":   func(b *swiftBench) { b.git("tag", "0.9.0") },
		"already exists on origin": func(b *swiftBench) {
			b.git("tag", "0.9.0", b.Commit)
			b.git("push", "-q", "origin", "refs/tags/0.9.0")
			b.git("tag", "-d", "0.9.0")
		},
		"Package.swift has drifted": func(b *swiftBench) {
			b.write("Package.swift", strings.Replace(rootManifest, `dependencies: ["A"]`, `dependencies: ["A", "B"]`, 1))
			b.push()
		},
		`VERSION is "0.9.1"`: func(b *swiftBench) { b.write("swift/RightKitSwift/VERSION", "0.9.1\n"); b.push() },
		"approved tree":      func(b *swiftBench) { b.write("swift/RightKitSwift/Sources/A/a.swift", "let a = 2\n"); b.push() },
	} {
		b := newSwiftBench(t)
		spoil(b)
		_, err := b.verify()
		refused(t, err, want)
	}
}

func TestTheChangelogNeedsOneRealDate(t *testing.T) {
	b := newSwiftBench(t)
	for text, ok := range map[string]bool{
		"## 0.9.0 - 2026-10-20\n": true, "## 0.9.0 — 2026-10-20\r\n": true, "## 0.9.0 — unpublished staging\n": false, "## 0.8.1 - 2026-10-18\n": false,
		"## 0.9.0 - 2026-02-30\n": false, "## 0.9.0 - 0026-10-20\n": false, "## 0.9.00 - 2026-10-20\n## 10.9.0 - 2026-10-20\n": false,
		"## 0.9.0 - 2026-10-20\n\n## 0.9.0 - 2026-10-21\n": false, " - ## 0.9.0 - 2026-10-20\n": false,
	} {
		b.write("swift/RightKitSwift/CHANGELOG.md", "# c\n\n"+text)
		if date, err := b.swiftDate("0.9.0"); (err == nil) != ok || ok && date != "2026-10-20" {
			t.Errorf("%q: %q, %v", text, date, err)
		}
	}
}

func TestOnlyAReviewOfTheseFilesApproves(t *testing.T) {
	b := newSwiftBench(t)
	r, err := b.verify()
	if err != nil {
		t.Fatal(err)
	}
	but := func(key, value string) map[string]string {
		entry := b.approval()
		if entry[key] = value; value == "" {
			delete(entry, key)
		}
		return entry
	}
	for name, test := range map[string]struct {
		entries []map[string]string
		want    string
	}{
		"none":            {[]map[string]string{}, "no reviewer's approval"},
		"another version": {[]map[string]string{but("version", "0.9.1")}, "no reviewer's approval"},
		"npm":             {[]map[string]string{but("registry", "npm")}, "no reviewer's approval"},
		"another name":    {[]map[string]string{but("name", "Other")}, "no reviewer's approval"},
		"other files":     {[]map[string]string{but("sha256", strings.Repeat("2", 64))}, "approved tree 222222222222"},
		"capitals":        {[]map[string]string{but("sha256", strings.Repeat("A", 64))}, "64 lowercase"},
		"no reviewer":     {[]map[string]string{but("reviewer", "")}, "reviewer is missing"},
		"blank reviewer":  {[]map[string]string{but("reviewer", " ")}, "reviewer is missing"},
		"extra field":     {[]map[string]string{but("extra", "1")}, "no approval has"},
		"another list":    {[]map[string]string{b.approval(), but("registry", "pip")}, "not npm, crates or swift"},
		"twice":           {[]map[string]string{b.approval(), but("sha256", strings.Repeat("2", 64))}, "twice"},
	} {
		b.approve(test.entries...)
		if _, err := b.swiftReview(r); err == nil || !strings.Contains(err.Error(), test.want) {
			t.Errorf("%s: %v, want %q", name, err, test.want)
		}
	}
	for _, text := range []string{"", "[]", "{}", `{"schema":2,"artifacts":[]}`, `{"schema":3,"candidates":[],"artifacts":[]}`, `{"schema":2,"candidates":[],"artifacts":[{"name":1}]}`, `{"schema":2,"candidates":[],"artifacts":[],"more":1}`} {
		b.write(approvals, text)
		if _, err := b.swiftReview(r); err == nil || strings.Contains(err.Error(), "no reviewer's approval") {
			t.Errorf("a faulty list was read: %q: %v", text, err)
		}
	}
}

func TestTheDigestCoversWhatAppsResolveAndNothingElse(t *testing.T) {
	b := newSwiftBench(t)
	first, err := b.swiftDigest(b.Commit)
	if err != nil {
		t.Fatal(err)
	}
	if now := b.approval()["sha256"]; now != first {
		t.Fatal("the approval's own commit changed the digest")
	}
	for _, name := range []string{"Package.swift", "swift/RightKitSwift/Sources/A/a.swift"} {
		b.write(name, "changed\n")
		b.push()
		if now := b.approval()["sha256"]; now == first {
			t.Fatalf("a change to %s kept the digest", name)
		}
	}
	for _, commit := range []string{"main", strings.Repeat("b", 40)} {
		if _, err := b.swiftDigest(commit); err == nil {
			t.Errorf("%s has a digest", commit)
		}
	}
}

func TestTheTwoManifestsMustMatch(t *testing.T) {
	for change, want := range map[[2]string]string{
		{`Sources/B"`, `Sources/A"`}:                         "must have the path",
		{`, path: "swift/RightKitSwift/Tests/ATests"`, ``}:   "must have the path",
		{`"x.txt"`, `"y.txt"`}:                               "y.txt",
		{`name: "tool"`, `name: "tools"`}:                    "drifted",
		{`6.1`, `6.0`}:                                       "drifted",
		{`name: "RightKitSwift",`, `name: "Other",`}:         "drifted",
		{`.macOS`, `.iOS`}:                                   "drifted",
		{`        .library(name: "A", targets: ["A"]),`, ``}: "drifted",
	} {
		b := newSwiftBench(t)
		b.write("Package.swift", strings.Replace(rootManifest, change[0], change[1], 1))
		refused(t, b.swiftManifests(), want)
	}
	b := newSwiftBench(t)
	if err := os.RemoveAll(filepath.Join(b.Repo, "swift", "RightKitSwift", "Tests")); err != nil {
		t.Fatal(err)
	}
	refused(t, b.swiftManifests(), "has no folder")
}

func TestARefusedPushLeavesNoTag(t *testing.T) {
	b := newSwiftBench(t)
	r, err := b.verify()
	if err != nil {
		t.Fatal(err)
	}
	b.git("tag", "0.9.0", b.Commit)
	b.git("push", "-q", "origin", "refs/tags/0.9.0")
	b.git("tag", "-d", "0.9.0")
	refused(t, b.tagSwift(r, "s3cret"), "was not pushed")
	if left := b.git("tag", "-l"); left != "" {
		t.Fatalf("tag %s is left here", left)
	}
	if got := b.git("ls-remote", "--tags", "origin"); got != b.Commit+"\trefs/tags/0.9.0" {
		t.Fatalf("origin's own tag moved: %s", got)
	}
}

func TestOnlyThePushGetsTheToken(t *testing.T) {
	t.Setenv("GITHUB_TOKEN", "s3cret")
	t.Setenv("GIT_CONFIG_PARAMETERS", "'x.y'='z'")
	b := newSwiftBench(t)
	r, err := b.verify()
	if err != nil {
		t.Fatal(err)
	}
	hidden := base64.StdEncoding.EncodeToString([]byte("x-access-token:s3cret"))
	real, pushes := b.Run, 0
	b.Run = func(c Command) (string, error) {
		env := strings.Join(c.Env, "\n")
		if strings.Contains(fmt.Sprint(c.Args), "s3cret") || strings.Contains(fmt.Sprint(c.Args), hidden) || strings.Contains(env, "GITHUB_TOKEN") || strings.Contains(env, "GIT_CONFIG_PARAMETERS") {
			t.Errorf("git %s was given the token or the caller's git settings", c.Args[0])
		}
		if strings.Contains(env, hidden) {
			pushes++
			if !slices.Equal(c.Args, []string{"push", "origin", "refs/tags/0.9.0:refs/tags/0.9.0"}) {
				t.Errorf("git %v was signed in", c.Args)
			}
		}
		return real(c)
	}
	if err := b.tagSwift(r, "s3cret"); err != nil || pushes != 1 {
		t.Fatalf("%v, %d signed pushes", err, pushes)
	}
}

func TestTheRepositorysAddressIsReadInEveryForm(t *testing.T) {
	for address, want := range map[string]string{
		"https://github.com/bogusyogi/rightkit": swiftRepository, "https://github.com/bogusyogi/rightkit.git/": swiftRepository,
		"git@github.com:bogusyogi/rightkit.git": swiftRepository, "https://x-access-token:abc@github.com/bogusyogi/rightkit.git": swiftRepository,
		"https://github.com/Orthic-Labs/rightkit.git": "Orthic-Labs/rightkit", "/tmp/origin.git": "",
	} {
		got := ""
		if found := githubRemote.FindStringSubmatch(address); found != nil {
			got = found[1]
		}
		if got != want {
			t.Errorf("%s is read as %q, want %q", address, got, want)
		}
	}
}

func TestAMissingChangelogIsRefused(t *testing.T) {
	b := newSwiftBench(t)
	if err := os.Remove(filepath.Join(b.Repo, "swift", "RightKitSwift", "CHANGELOG.md")); err != nil {
		t.Fatal(err)
	}
	_, err := b.swiftDate("0.9.0")
	refused(t, err, "CHANGELOG.md")
}

func TestALinkInTheTreeHasNoDigest(t *testing.T) {
	b := newSwiftBench(t)
	id := b.git("rev-parse", "HEAD:Package.swift")
	b.git("update-index", "--cacheinfo", "120000,"+id+",Package.swift")
	b.git("commit", "-qm", "a link")
	_, err := b.swiftDigest(b.git("rev-parse", "HEAD"))
	refused(t, err, "not a plain file")
}
