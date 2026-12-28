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
	"strings"
)

const (
	knownRed      = "ci/known-red.json"
	secretRecords = ".rightkit/secret-scan-records.json"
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
