package registry

import (
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"
)

// A Swift release is one tag on GitHub, permanent for every app that resolves it: no yank, no overwrite, no reuse. So each guard here
// must hold twice, around the builds and tests: on a Mac with "publish", or in the workflow publish-swift.yml with "verify" and "tag".
const (
	swiftRepository = "bogusyogi/rightkit"
	swiftWorkflow   = swiftRepository + "/.github/workflows/publish-swift.yml@refs/heads/main"
	swiftName       = "RightKitSwift"
	swiftFolder     = "swift/RightKitSwift"
	approvals       = "ci/approved-artifacts.json"
)

const SwiftUsage = `right-publish swift publish --commit SHA [--check]    on a Mac: every guard, the builds and tests, the guards again, the tag
right-publish swift digest --commit SHA
right-publish swift verify | tag    only for publish-swift.yml`

// swiftSteps are the builds and tests of publish-swift.yml, in its order. Its install and preflight go before them, its last look after.
var swiftSteps = []string{
	"swift build",
	"swift build -c release",
	"swift test",
	"node scripts/mesh-ffi-header.mjs",
	"xcodebuild build -scheme RightKitSwift-Package -destination generic/platform=iOS -skipPackagePluginValidation CODE_SIGNING_ALLOWED=NO",
	"xcodebuild build -scheme RightKitSwift-Package -destination generic/platform=watchOS -skipPackagePluginValidation CODE_SIGNING_ALLOWED=NO",
}

var (
	plainVersion = regexp.MustCompile(`^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`)
	fullCommit   = regexp.MustCompile(`^[0-9a-f]{40}$`)
	githubRemote = regexp.MustCompile(`(?i)github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$`)
	secretName   = regexp.MustCompile(`(?i)TOKEN|PASSWORD|SECRET|CREDENTIAL|^GIT_`)
)

// swiftRelease is what the workflow asked for, and then what the guards found.
type swiftRelease struct {
	version, commit, digest, date, review string
	dryRun                                bool
}

// Swift runs one step of the Swift release in the checkout at p.Repo.
func (p *Publisher) Swift(args []string) error {
	if len(args) == 3 && args[0] == "digest" && args[1] == "--commit" {
		sum, err := p.swiftDigest(args[2])
		if err == nil {
			fmt.Println(sum)
		}
		return err
	}
	if check := len(args) == 4 && args[3] == "--check"; (len(args) == 3 || check) && args[0] == "publish" && args[1] == "--commit" {
		return p.publishSwift(args[2], check)
	}
	if len(args) != 1 || args[0] != "verify" && args[0] != "tag" {
		return errors.New("\n" + SwiftUsage)
	}
	r, err := p.verifySwift(os.Getenv)
	if err != nil {
		return err
	}
	if args[0] == "verify" {
		p.Log(fmt.Sprintf("verified %s %s at %s (tree %s), dry run: %t", swiftName, r.version, r.commit, r.digest, r.dryRun))
		return nil
	}
	if r.dryRun {
		return errors.New("a dry run makes no tag")
	}
	if err := p.tagSwift(r, os.Getenv("GITHUB_TOKEN")); err != nil {
		return err
	}
	p.Log(fmt.Sprintf("tagged %s at %s on https://github.com/%s", r.version, r.commit, swiftRepository))
	return swiftReceipt(r, os.Getenv)
}

func (p *Publisher) verifySwift(env func(string) string) (*swiftRelease, error) {
	r, err := askedSwift(env)
	if err != nil {
		return nil, err
	}
	return r, p.guardSwift(r)
}

// guardSwift holds every guard that does not depend on who asks.
func (p *Publisher) guardSwift(r *swiftRelease) (err error) {
	if err := p.swiftCheckout(r); err != nil {
		return err
	}
	if r.digest, err = p.swiftDigest(r.commit); err != nil {
		return err
	}
	if r.date, err = p.swiftDate(r.version); err != nil {
		return err
	}
	r.review, err = p.swiftReview(r)
	return err
}

// publishSwift is the whole release on a Mac, as crates and npm packages go out from one. It works in a checkout of its own, so nobody
// else's work in p.Repo can reach the builds. The version is the commit's own, and the push signs in as this machine's git does.
func (p *Publisher) publishSwift(commit string, check bool) error {
	if p.System != "darwin" {
		return errors.New("a Swift release is built and tested on a Mac")
	}
	if !fullCommit.MatchString(commit) {
		return errors.New("the commit must be 40 lowercase hex digits")
	}
	if err := os.MkdirAll(filepath.Join(p.Repo, ".build"), 0o755); err != nil {
		return err
	}
	folder, err := os.MkdirTemp(filepath.Join(p.Repo, ".build"), "swift-release-")
	if err != nil {
		return err
	}
	if _, err := p.swiftGit(nil, "worktree", "add", "--quiet", "--detach", folder, commit); err != nil {
		return errors.Join(err, os.Remove(folder))
	}
	defer func() { // a tag that is out stays a success
		if _, err := p.swiftGit(nil, "worktree", "remove", "--force", folder); err != nil {
			p.Log(fmt.Sprintf("the checkout %s is left: %v", folder, err))
		}
	}()
	own := *p
	own.Repo = folder
	return own.releaseSwift(commit, check)
}

func (p *Publisher) releaseSwift(commit string, check bool) error {
	version, err := os.ReadFile(filepath.Join(p.Repo, filepath.FromSlash(swiftFolder), "VERSION"))
	if err != nil {
		return err
	}
	r := &swiftRelease{version: strings.TrimSpace(string(version)), commit: commit, dryRun: check}
	if !plainVersion.MatchString(r.version) {
		return fmt.Errorf("the version must be plain X.Y.Z, not %q", r.version)
	}
	if err := p.guardSwift(r); err != nil {
		return err
	}
	first := []string{"pnpm install --filter rightkit-shared --frozen-lockfile --ignore-scripts", "node scripts/preflight.mjs --commit " + commit}
	for _, step := range slices.Concat(first, swiftSteps, []string{"swift package describe --type json"}) {
		p.Log(step)
		words := strings.Fields(step)
		if _, err := p.Run(Command{Name: words[0], Args: words[1:], Dir: p.Repo, Env: withoutSecrets(), Limit: time.Hour}); err != nil {
			return fmt.Errorf("%s: %w", step, err)
		}
	}
	if err := p.guardSwift(r); err != nil {
		return fmt.Errorf("after the builds and tests: %w", err)
	}
	if check {
		p.Log(fmt.Sprintf("%s %s at %s (tree %s) is ready; nothing was tagged", swiftName, r.version, r.commit, r.digest))
		return nil
	}
	if err := p.tagSwift(r, ""); err != nil {
		return err
	}
	p.Log(fmt.Sprintf("tagged %s at %s on https://github.com/%s, tree %s, review %s", r.version, r.commit, swiftRepository, r.digest, r.review))
	return nil
}

// askedSwift reads the request, and holds the run to this repository's own workflow, started from main at that commit.
func askedSwift(env func(string) string) (*swiftRelease, error) {
	r := &swiftRelease{version: env("PUBLISH_SWIFT_VERSION"), commit: env("PUBLISH_SWIFT_COMMIT"), dryRun: env("PUBLISH_DRY_RUN") == "true"}
	switch {
	case !plainVersion.MatchString(r.version):
		return nil, fmt.Errorf("the version must be plain X.Y.Z, not %q", r.version)
	case !fullCommit.MatchString(r.commit):
		return nil, errors.New("the commit must be 40 lowercase hex digits")
	case !r.dryRun && env("PUBLISH_DRY_RUN") != "false":
		return nil, errors.New("PUBLISH_DRY_RUN must be exactly true or false")
	}
	for name, want := range map[string]string{"GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REPOSITORY": swiftRepository,
		"GITHUB_REF": "refs/heads/main", "GITHUB_WORKFLOW_REF": swiftWorkflow, "GITHUB_SHA": r.commit} {
		if got := env(name); got != want {
			return nil, fmt.Errorf("only publish-swift.yml, started from main at that commit, releases Swift: %s is %q, not %q", name, got, want)
		}
	}
	if env("GITHUB_TOKEN") == "" {
		return nil, errors.New("GITHUB_TOKEN is missing")
	}
	if !filepath.IsAbs(env("RUNNER_TEMP")) {
		return nil, errors.New("RUNNER_TEMP is missing")
	}
	return r, nil
}

func withoutSecrets() []string {
	return slices.DeleteFunc(os.Environ(), func(entry string) bool {
		name, _, _ := strings.Cut(entry, "=")
		return secretName.MatchString(name)
	})
}

// swiftGit runs git without the job's token or any git setting from the environment. Only extra can carry a credential.
func (p *Publisher) swiftGit(extra []string, args ...string) (string, error) {
	out, err := p.Run(Command{Name: "git", Args: args, Dir: p.Repo, Env: append(append(withoutSecrets(), "GIT_TERMINAL_PROMPT=0"), extra...), Limit: 5 * time.Minute})
	if err != nil {
		return "", fmt.Errorf("git %s: %w", args[0], err)
	}
	return out, nil
}

func (p *Publisher) swiftCheckout(r *swiftRelease) error {
	tag := "refs/tags/" + r.version
	for _, check := range []struct {
		args []string
		ok   func(said string) bool
		why  string
	}{
		{[]string{"rev-parse", "HEAD"}, func(said string) bool { return said == r.commit }, "the checkout is not the requested commit"},
		{[]string{"config", "--get", "remote.origin.url"}, func(said string) bool {
			found := githubRemote.FindStringSubmatch(said)
			return found != nil && strings.EqualFold(found[1], swiftRepository)
		}, "origin is not " + swiftRepository},
		// What git makes of that address and of every setting that can lead a push elsewhere.
		{[]string{"remote", "get-url", "--push", "--all", "origin"}, func(said string) bool {
			found := githubRemote.FindStringSubmatch(said)
			return found != nil && !strings.Contains(said, "\n") && strings.EqualFold(found[1], swiftRepository)
		}, "git would push somewhere else than " + swiftRepository},
		{[]string{"status", "--porcelain", "--untracked-files=normal"}, empty, "the checkout has changes"},
		{[]string{"fetch", "--quiet", "origin", "main"}, nil, "origin/main cannot be read"},
		{[]string{"merge-base", "--is-ancestor", r.commit, "origin/main"}, nil, r.commit + " is not on origin/main"},
		{[]string{"tag", "-l", r.version}, empty, "tag " + r.version + " already exists here"},
		{[]string{"ls-remote", "--tags", "origin", tag}, empty, "tag " + r.version + " already exists on origin"},
	} {
		said, err := p.swiftGit(nil, check.args...)
		if err != nil {
			return fmt.Errorf("%s: %w", check.why, err)
		}
		if check.ok != nil && !check.ok(strings.TrimSpace(said)) {
			return errors.New(check.why)
		}
	}
	return p.swiftManifests()
}

func empty(said string) bool { return said == "" }

// swiftDigest is the SHA-256 of git's list (mode, content hash, path) of all that an app resolves. The review is bound to it.
func (p *Publisher) swiftDigest(commit string) (string, error) {
	if !fullCommit.MatchString(commit) {
		return "", errors.New("the commit must be 40 lowercase hex digits")
	}
	list, err := p.swiftGit(nil, "ls-tree", "-r", "-z", "--full-tree", commit, "--", "Package.swift", swiftFolder)
	if err != nil {
		return "", err
	}
	if !strings.Contains(list, "\tPackage.swift\x00") || !strings.Contains(list, "\t"+swiftFolder+"/VERSION\x00") {
		return "", fmt.Errorf("%s has no Package.swift or no %s/VERSION", commit, swiftFolder)
	}
	for record := range strings.SplitSeq(strings.TrimSuffix(list, "\x00"), "\x00") {
		if !strings.HasPrefix(record, "100644 blob ") && !strings.HasPrefix(record, "100755 blob ") {
			return "", fmt.Errorf("%s holds something that is not a plain file: %s", commit, record)
		}
	}
	sum := sha256.Sum256([]byte("rightkit-swift-tree/v1\x00" + list))
	return hex.EncodeToString(sum[:]), nil
}

// swiftDate is the release date in the changelog. A version still marked unpublished has none.
func (p *Publisher) swiftDate(version string) (string, error) {
	folder := filepath.Join(p.Repo, filepath.FromSlash(swiftFolder))
	has, err := os.ReadFile(filepath.Join(folder, "VERSION"))
	if err != nil {
		return "", err
	}
	if got := strings.TrimSpace(string(has)); got != version {
		return "", fmt.Errorf("%s/VERSION is %q, not %s", swiftFolder, got, version)
	}
	changelog, err := os.ReadFile(filepath.Join(folder, "CHANGELOG.md"))
	if err != nil {
		return "", err
	}
	headings := regexp.MustCompile(`(?m)^## `+regexp.QuoteMeta(version)+` [-–—] (\S+)[ \t]*\r?$`).FindAllStringSubmatch(string(changelog), -1)
	if len(headings) == 1 {
		if date, err := time.Parse(time.DateOnly, headings[0][1]); err == nil && date.Year() >= 2000 {
			return headings[0][1], nil
		}
	}
	return "", fmt.Errorf("%s/CHANGELOG.md needs exactly one heading \"## %s - YYYY-MM-DD\" with a real date", swiftFolder, version)
}

// swiftReview finds the reviewer's approval of exactly these files. A list with any fault approves nothing.
func (p *Publisher) swiftReview(r *swiftRelease) (string, error) {
	text, err := os.ReadFile(filepath.Join(p.Repo, filepath.FromSlash(approvals)))
	if err != nil {
		return "", err
	}
	var list map[string]json.RawMessage
	var schema int
	var candidates []json.RawMessage
	var entries []map[string]string
	if err := json.Unmarshal(text, &list); err != nil {
		return "", fmt.Errorf("%s: %w", approvals, err)
	}
	if err := errors.Join(json.Unmarshal(list["schema"], &schema), json.Unmarshal(list["candidates"], &candidates), json.Unmarshal(list["artifacts"], &entries)); err != nil {
		return "", fmt.Errorf("%s: %w", approvals, err)
	}
	if len(list) != 3 || schema != 2 || candidates == nil || entries == nil {
		return "", fmt.Errorf("%s must hold schema 2, candidates and artifacts, and nothing else", approvals)
	}
	seen := map[string]bool{}
	var found map[string]string
	for i, entry := range entries {
		if err := approvalProblem(entry); err != nil {
			return "", fmt.Errorf("%s, artifact %d: %w", approvals, i, err)
		}
		id := entry["registry"] + " " + entry["name"] + " " + entry["version"]
		if seen[id] {
			return "", fmt.Errorf("%s approves %s twice", approvals, id)
		}
		seen[id] = true
		if entry["registry"] == "swift" && entry["name"] == swiftName && entry["version"] == r.version {
			found = entry
		}
	}
	if found == nil {
		return "", fmt.Errorf("%s %s has no reviewer's approval in %s", swiftName, r.version, approvals)
	}
	if found["sha256"] != r.digest {
		return "", fmt.Errorf("the reviewer approved tree %s (%s); this commit has %s", found["sha256"][:12], found["reviewRef"], r.digest[:12])
	}
	return found["reviewRef"], nil
}

func approvalProblem(entry map[string]string) error {
	for _, key := range []string{"name", "registry", "reviewRef", "reviewer", "sha256", "version"} {
		if value := entry[key]; value == "" || value != strings.TrimSpace(value) {
			return fmt.Errorf("%s is missing or has spaces around it", key)
		}
	}
	switch {
	case len(entry) != 6:
		return errors.New("it has a field that no approval has")
	case !slices.Contains([]string{"npm", "crates", "swift"}, entry["registry"]):
		return fmt.Errorf("registry %q is not npm, crates or swift", entry["registry"])
	case !plainVersion.MatchString(entry["version"]):
		return fmt.Errorf("version %q is not plain X.Y.Z", entry["version"])
	case !digest.MatchString(entry["sha256"]):
		return errors.New("sha256 is not 64 lowercase hex digits")
	}
	return nil
}

// pushCredential signs one push in through git's environment, so the token is never on a command line.
func pushCredential(token string) []string {
	return []string{"GIT_CONFIG_COUNT=1", "GIT_CONFIG_KEY_0=http.https://github.com/.extraheader",
		"GIT_CONFIG_VALUE_0=AUTHORIZATION: basic " + base64.StdEncoding.EncodeToString([]byte("x-access-token:"+token))}
}

// tagSwift makes the tag, pushes exactly it without force, and reads it back from origin. Without a token git signs in as it always does.
func (p *Publisher) tagSwift(r *swiftRelease, token string) error {
	tag := "refs/tags/" + r.version
	if _, err := p.swiftGit(nil, "tag", r.version, r.commit); err != nil {
		return err
	}
	var signIn []string
	if token != "" {
		signIn = pushCredential(token)
	}
	if _, err := p.swiftGit(signIn, "push", "origin", tag+":"+tag); err != nil {
		_, undo := p.swiftGit(nil, "tag", "-d", r.version)
		return errors.Join(fmt.Errorf("tag %s was not pushed: %w", r.version, err), undo)
	}
	said, err := p.swiftGit(nil, "ls-remote", "--tags", "origin", tag)
	if err != nil {
		return fmt.Errorf("tag %s was pushed but could not be read back: %w", r.version, err)
	}
	if strings.TrimSpace(said) != r.commit+"\t"+tag {
		return fmt.Errorf("origin does not show tag %s at %s", r.version, r.commit)
	}
	return nil
}

func swiftReceipt(r *swiftRelease, env func(string) string) error {
	folder := filepath.Join(env("RUNNER_TEMP"), "swift-publication")
	text, err := json.MarshalIndent(map[string]any{
		"schema": 1, "repository": swiftRepository, "name": swiftName, "version": r.version, "commit": r.commit, "treeDigest": r.digest,
		"changelogDate": r.date, "approvalRef": r.review, "tagged": true, "dryRun": false,
		"publishRun": map[string]string{"id": env("GITHUB_RUN_ID"), "attempt": env("GITHUB_RUN_ATTEMPT"), "workflow": env("GITHUB_WORKFLOW_REF")},
	}, "", "  ")
	if err != nil {
		return err
	}
	if err := os.MkdirAll(folder, 0o755); err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(folder, "receipt.json"), append(text, '\n'), 0o644)
}
