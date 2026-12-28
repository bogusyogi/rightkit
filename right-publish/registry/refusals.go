package registry

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/pelletier/go-toml/v2"
)

const (
	knownRed      = "ci/known-red.json"
	secretRecords = ".rightkit/secret-scan-records.json"
	advisories    = ".rightkit/advisory-exceptions.json"
	denyRules     = "deny.toml"
	assetGated    = "ci/asset-gated.json"
)

// forbiddenName is what never belongs in a published crate or package, whatever it holds.
var forbiddenName = regexp.MustCompile(`(?i)(^|/)(\.env(\.[^/]*)?|(target|node_modules)/.*|[^/]+\.(p8|p12|pem|key))$`)

var secretShapes = map[string]*regexp.Regexp{
	// Between the header and the body: blank lines and armor headers, with real or escaped line ends.
	"a private key":     regexp.MustCompile(`-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----(?:\r?\n|(?:\\r)?\\n)(?:(?:[A-Za-z][A-Za-z0-9-]*:[^\r\n]*?)?(?:\r?\n|(?:\\r)?\\n)){0,16}[A-Za-z0-9+/=]{40,}`),
	"an AWS access key": regexp.MustCompile(`\bAKIA[0-9A-Z]{16}\b`),
	"a GitHub token":    regexp.MustCompile(`\bgh[pousr]_[A-Za-z0-9_]{20,}\b`),
	"an npm token":      regexp.MustCompile(`\bnpm_[A-Za-z0-9]{30,}\b`),
}

// notRed refuses a unit that the commit's own list of broken units names, on any system.
func (p *Publisher) notRed(name, folder string) error {
	text, err := p.git("show", p.Commit+":"+knownRed)
	if err != nil {
		return err
	}
	var systems map[string]map[string]string
	if err := json.Unmarshal([]byte(text), &systems); err != nil {
		return fmt.Errorf("%s: %w", knownRed, err)
	}
	for system, units := range systems {
		for _, key := range []string{name, "rust:" + name, folder, "npm:" + folder} {
			if why, listed := units[key]; listed {
				return fmt.Errorf("%s is listed in %s for %s: %s", name, knownRed, system, why)
			}
		}
	}
	return nil
}

// assetsKnown refuses a crate whose tests pass by skipping when an asset is missing, unless the person publishing named it.
func (p *Publisher) assetsKnown(crates []Crate) error {
	text, err := p.git("show", p.Commit+":"+assetGated)
	if err != nil {
		return err
	}
	var gated struct{ Crates map[string]string }
	if err := json.Unmarshal([]byte(text), &gated); err != nil {
		return fmt.Errorf("%s: %w", assetGated, err)
	}
	for _, c := range crates {
		if why, listed := gated.Crates[c.Name]; listed && !slices.Contains(p.WithoutAssets, c.Name) {
			return fmt.Errorf("%s has tests that skip without their assets (%s: %s); name it in --without-assets to publish it", c.Name, assetGated, why)
		} else if !listed {
			if err := noHiddenSkips(filepath.Dir(c.manifest)); err != nil {
				return err
			}
		}
	}
	for _, name := range p.WithoutAssets {
		_, listed := gated.Crates[name]
		if !listed || !slices.ContainsFunc(crates, func(c Crate) bool { return c.Name == name }) {
			return fmt.Errorf("--without-assets names %s, which is not in %s or not being published", name, assetGated)
		}
	}
	return nil
}

// noHiddenSkips refuses a crate whose tests know the switch for missing assets while the list says nothing of it.
func noHiddenSkips(dir string) error {
	return filepath.WalkDir(dir, func(file string, entry fs.DirEntry, err error) error {
		if err != nil || !entry.Type().IsRegular() || filepath.Ext(file) != ".rs" {
			return err
		}
		text, err := os.ReadFile(file)
		if err == nil && bytes.Contains(text, []byte("RIGHTKIT_REQUIRE_ASSETS")) {
			return fmt.Errorf("%s reads RIGHTKIT_REQUIRE_ASSETS, so its tests may skip: list the crate in %s", file, assetGated)
		}
		return err
	})
}

// advisory is one known security problem in a dependency that RightKit ships with, and who looked at it.
type advisory struct {
	ID, Crate, Path, Owner, Rationale, Evidence, ReviewBy, ApprovedBy string
	AffectedVersions, UnaffectedVersions, Dependents                  []string
}

// advisoriesReviewed refuses while deny.toml ignores a security advisory that nobody answers for, whose review is overdue, or whose
// crate has another version or another user in Cargo.lock than the review looked at.
func (p *Publisher) advisoriesReviewed(now time.Time) error {
	var deny struct {
		Advisories struct{ Ignore []struct{ ID, Reason string } }
	}
	var lock struct {
		Package []struct {
			Name, Version string
			Dependencies  []string
		}
	}
	var reviewed struct{ Exceptions []advisory }
	for file, read := range map[string]func([]byte) error{
		denyRules:    func(b []byte) error { return toml.Unmarshal(b, &deny) },
		"Cargo.lock": func(b []byte) error { return toml.Unmarshal(b, &lock) },
		advisories:   func(b []byte) error { return json.Unmarshal(b, &reviewed) },
	} {
		text, err := p.git("show", p.Commit+":"+file)
		if err != nil {
			return err
		}
		if err := read([]byte(text)); err != nil {
			return fmt.Errorf("%s: %w", file, err)
		}
	}
	for _, a := range reviewed.Exceptions {
		if !slices.ContainsFunc(deny.Advisories.Ignore, func(i struct{ ID, Reason string }) bool { return i.ID == a.ID }) {
			return fmt.Errorf("%s explains %s, which %s does not ignore", advisories, a.ID, denyRules)
		}
	}
	for _, ignored := range deny.Advisories.Ignore {
		at := slices.IndexFunc(reviewed.Exceptions, func(a advisory) bool { return a.ID == ignored.ID })
		if at < 0 {
			return fmt.Errorf("%s ignores %s, which %s does not explain", denyRules, ignored.ID, advisories)
		}
		a := reviewed.Exceptions[at]
		if slices.Contains([]string{a.Crate, a.Path, a.Owner, a.Rationale, a.Evidence, a.ApprovedBy}, "") || a.Rationale != ignored.Reason {
			return fmt.Errorf("%s: %s needs a crate, path, owner, evidence, approvedBy and the same reason as %s", advisories, a.ID, denyRules)
		}
		if due, err := time.Parse(time.DateOnly, a.ReviewBy); err != nil || now.After(due.AddDate(0, 0, 1)) {
			return fmt.Errorf("%s: %s was to be reviewed by %q", advisories, a.ID, a.ReviewBy)
		}
		for _, locked := range lock.Package {
			if locked.Name == a.Crate && !slices.Contains(a.AffectedVersions, locked.Version) && !slices.Contains(a.UnaffectedVersions, locked.Version) {
				return fmt.Errorf("%s: %s was not reviewed for %s %s", advisories, a.ID, a.Crate, locked.Version)
			}
			for _, needs := range locked.Dependencies {
				name, version, _ := strings.Cut(needs, " ")
				if name != a.Crate || slices.Contains(a.UnaffectedVersions, version) {
					continue
				}
				if !slices.ContainsFunc(a.Dependents, func(d string) bool { user, _, _ := strings.Cut(d, " "); return user == locked.Name }) {
					return fmt.Errorf("%s: %s was not reviewed for its use in %s", advisories, a.ID, locked.Name)
				}
			}
		}
	}
	return nil
}

// noSecrets looks at every file under dir, which holds the repository's folder. A reviewed test value is admitted by its file's exact contents.
func (p *Publisher) noSecrets(dir, folder string) error {
	text, err := p.git("show", p.Commit+":"+secretRecords)
	if err != nil {
		return err
	}
	var reviewed struct {
		Records []struct{ Path, Sha256, Kind string }
	}
	if err := json.Unmarshal([]byte(text), &reviewed); err != nil {
		return fmt.Errorf("%s: %w", secretRecords, err)
	}
	fixtures := map[string]string{}
	for _, r := range reviewed.Records {
		if r.Kind == "fixture" {
			fixtures[r.Path] = strings.ToLower(r.Sha256)
		}
	}
	var found []string
	err = fs.WalkDir(os.DirFS(dir), ".", func(name string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		if forbiddenName.MatchString(name) {
			found = append(found, name+" (its name)")
			return nil
		}
		if !entry.Type().IsRegular() {
			return nil
		}
		body, err := os.ReadFile(filepath.Join(dir, filepath.FromSlash(name)))
		if err != nil {
			return err
		}
		sum := fmt.Sprintf("%x", sha256.Sum256(bytes.ReplaceAll(body, []byte("\r\n"), []byte("\n"))))
		if fixtures[path.Join(folder, name)] == sum {
			return nil
		}
		for what, shape := range secretShapes {
			if shape.Match(body) {
				found = append(found, name+" ("+what+")")
			}
		}
		return nil
	})
	if err == nil && len(found) > 0 {
		err = fmt.Errorf("%s holds what looks like a secret, nothing was published: %s", folder, strings.Join(found, ", "))
	}
	return err
}

// noPackedSecrets looks inside an npm archive, because a build may have written files the commit does not have.
func (p *Publisher) noPackedSecrets(archive, folder, work string) error {
	file, err := os.Open(archive)
	if err != nil {
		return err
	}
	defer file.Close()
	files, err := gzip.NewReader(file)
	if err != nil {
		return err
	}
	into := filepath.Join(work, "packed")
	if err := os.Mkdir(into, 0o755); err != nil {
		return err
	}
	if err := untar(files, into); err != nil {
		return err
	}
	// npm puts every file under one folder named package.
	return p.noSecrets(filepath.Join(into, "package"), folder)
}

// inside is a folder's place in the unpacked commit. Cargo may name the same folder by its real path.
func inside(root, folder string) (string, error) {
	root, err := filepath.EvalSymlinks(root)
	if err != nil {
		return "", err
	}
	if folder, err = filepath.EvalSymlinks(folder); err != nil {
		return "", err
	}
	place, err := filepath.Rel(root, folder)
	if err != nil || !filepath.IsLocal(place) {
		return "", fmt.Errorf("%s is outside the commit's files", folder)
	}
	return filepath.ToSlash(place), nil
}
