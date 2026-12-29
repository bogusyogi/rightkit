// Package r2upload puts one packaged release on R2 and tells the update service about it, or puts a public app on GitHub Releases.
//
// It reads the sealed release folder and nothing else: no app config, no repository, no Gate. The one thing it checks
// about the app is that no QA code is inside (qa.go). Everything else here makes sure that what was packaged is what
// customers download.
package r2upload

import (
	"crypto/md5"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

type Tier string

const (
	Patch  Tier = "patch"  // free: public installers and updater
	Update Tier = "update" // licensed: private updater only
)

const (
	apiOrigin    = "https://api.orthiclabs.com"
	publicBase   = "https://pub-6c73208d46c245a9b4881d5e02f6b618.r2.dev"
	gatedBase    = "https://rightapps-license-gate.adrdsouza.workers.dev"
	publicBucket = "rightapps-downloads"
	gatedBucket  = "rightapps-updates"
)

type sealedFile struct {
	Role      string `json:"role"`
	Name      string `json:"name"`
	SHA256    string `json:"sha256"`
	SizeBytes int64  `json:"sizeBytes"`
}

type route struct {
	Role         string `json:"role"`
	Name         string `json:"name"`
	Signature    string `json:"signature"`
	Key          string `json:"key"`
	VersionedKey string `json:"versionedKey"`
	Platform     string `json:"platform"`
}

type manifest struct {
	Schema              int      `json:"schema"`
	App                 string   `json:"app"`
	Version             string   `json:"version"`
	Commit              string   `json:"commit"`
	Platform            string   `json:"platform"`
	RightReleaseVersion string   `json:"rightReleaseVersion"`
	Checkpoints         []string `json:"checkpoints"`
	Distribution        struct {
		Provider   string   `json:"provider"`
		Repository string   `json:"repository"`
		Systems    []string `json:"systems"`
	} `json:"distribution"`
	RightkitRegistry struct {
		Snapshot struct {
			InRepoSources []json.RawMessage `json:"inRepoSources"`
		} `json:"snapshot"`
	} `json:"rightkitRegistry"`
	Files  []sealedFile     `json:"files"`
	Routes map[Tier][]route `json:"routes"`
}

// Object is one file at one R2 key.
type Object struct {
	Key       string `json:"key"`
	SHA256    string `json:"sha256"`
	SizeBytes int64  `json:"sizeBytes"`
	Immutable bool   `json:"immutable"`
	file      string
	etag      string
}

// Plan is everything one upload will do.
type Plan struct {
	App      string        `json:"app"`
	Version  string        `json:"version"`
	Platform string        `json:"platform"`
	Tier     Tier          `json:"tier"`
	Bucket   string        `json:"bucket"`
	Objects  []Object      `json:"objects"`
	Route    string        `json:"route"`
	Body     *registration `json:"body"`
	// For an app on GitHub.
	Repository string   `json:"repository,omitempty"`
	Commit     string   `json:"commit,omitempty"`
	Systems    []string `json:"systems,omitempty"`
}

type registration struct {
	AppKey           string           `json:"appKey"`
	Version          string           `json:"version"`
	Channel          string           `json:"channel"`
	Platform         string           `json:"platform"`
	Manifest         updaterManifest  `json:"manifest"`
	Artifacts        []registered     `json:"artifacts"`
	ArtifactManifest artifactManifest `json:"artifactManifest"`
}

type updaterManifest struct {
	Version   string                    `json:"version"`
	Tier      Tier                      `json:"tier"`
	Notes     string                    `json:"notes"`
	PubDate   string                    `json:"pub_date"`
	Platforms map[string]updaterForHost `json:"platforms"`
}

type updaterForHost struct {
	Signature string `json:"signature"`
	URL       string `json:"url"`
}

type registered struct {
	ArtifactKey string `json:"artifactKey"`
	Path        string `json:"path"`
	SHA256      string `json:"sha256"`
	SizeBytes   int64  `json:"sizeBytes"`
}

type artifactManifest struct {
	Schema          int        `json:"schema"`
	PipelineVersion string     `json:"pipelineVersion"`
	AppKey          string     `json:"appKey"`
	AppVersion      string     `json:"appVersion"`
	Tier            Tier       `json:"tier"`
	Platform        string     `json:"platform"`
	Artifacts       []evidence `json:"artifacts"`
}

type evidence struct {
	Kind             string  `json:"kind"`
	R2Key            string  `json:"r2Key"`
	SHA256           string  `json:"sha256"`
	SizeBytes        int64   `json:"sizeBytes"`
	UpdaterSignature *string `json:"updaterSignature"`
}

var (
	appName       = regexp.MustCompile(`^[a-z0-9][a-z0-9-]*$`)
	versionText   = regexp.MustCompile(`^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$`)
	objectName    = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._+-]*$`)
	versionInName = regexp.MustCompile(`(?:^|[-_.])[vV]?\d+\.\d+\.\d+(?:[-_.+]|$)`)
)

// NewPlan reads a sealed release folder and works out what goes where. It changes nothing.
func NewPlan(folder string, tier Tier, notes, now string) (*Plan, error) {
	bytes, err := os.ReadFile(filepath.Join(folder, "release-manifest.json"))
	if err != nil {
		return nil, fmt.Errorf("this is not a packaged release: %w", err)
	}
	var m manifest
	if err := json.Unmarshal(bytes, &m); err != nil {
		return nil, fmt.Errorf("release-manifest.json: %w", err)
	}
	os, bucket, base, kind, endpoint := "windows", gatedBucket, gatedBase, "updates", "releases"
	platformFolder := "windows"
	switch {
	case m.Schema != 1:
		return nil, fmt.Errorf("release-manifest.json has schema %d, not 1", m.Schema)
	case tier != Patch && tier != Update:
		return nil, errors.New("the tier is patch or update")
	case slices.Contains(m.Checkpoints, "unsigned"):
		return nil, errors.New("this package is unsigned; it is never uploaded")
	case m.Distribution.Provider != "r2-rightapps" && m.Distribution.Provider != "github-releases":
		return nil, fmt.Errorf("%s has the provider %q; it is r2-rightapps or github-releases", m.App, m.Distribution.Provider)
	case m.Platform != "mac" && m.Platform != "win":
		return nil, fmt.Errorf("only Mac and Windows releases go through here, not %q", m.Platform)
	case !appName.MatchString(m.App) || !versionText.MatchString(m.Version):
		return nil, fmt.Errorf("the app %q or version %q is not valid", m.App, m.Version)
	case !slices.Contains(m.Checkpoints, "signed") || !slices.Contains(m.Checkpoints, "sealed"):
		return nil, errors.New("packaging did not finish: the release is not signed and sealed")
	case len(m.RightkitRegistry.Snapshot.InRepoSources) > 0:
		return nil, errors.New("this is a test package, built from RightKit's own sources; it is never uploaded")
	}
	if m.Platform == "mac" {
		os, platformFolder = "darwin", "mac"
	}
	if tier == Patch {
		bucket, base, kind, endpoint = publicBucket, publicBase, "installers", "patches"
	}
	if notes == "" {
		notes = m.App + " " + m.Version
	}
	files := map[string]sealedFile{}
	for _, f := range m.Files {
		if !objectName.MatchString(f.Name) || files[f.Name].Name != "" {
			return nil, fmt.Errorf("unsafe or repeated file name %q", f.Name)
		}
		files[f.Name] = f
	}
	plan := &Plan{App: m.App, Version: m.Version, Platform: m.Platform, Tier: tier, Bucket: bucket, Route: "/v1/admin/apps/" + endpoint}
	prefix := m.App + "/" + kind + "/" + platformFolder + "/"
	etags := map[string]string{}
	add := func(key string, f sealedFile, immutable bool) error {
		stem := prefix + "current/"
		if immutable {
			stem = prefix + "versions/" + m.Version + "/"
		}
		name, ok := strings.CutPrefix(key, stem)
		if !ok || !objectName.MatchString(name) || strings.Contains(name, "..") {
			return fmt.Errorf("the key %q is not under %s", key, stem)
		}
		if !immutable && versionInName.MatchString(name) {
			return fmt.Errorf("the key %q carries a version, but current/ keeps one name for every version", key)
		}
		for _, o := range plan.Objects {
			if o.Key == key {
				if o.SHA256 != f.SHA256 {
					return fmt.Errorf("two different files claim %s", key)
				}
				return nil
			}
		}
		path := filepath.Join(folder, f.Name)
		if etags[f.Name] == "" {
			if etags[f.Name], err = fingerprint(path, f); err != nil {
				return err
			}
		}
		plan.Objects = append(plan.Objects, Object{Key: key, SHA256: f.SHA256, SizeBytes: f.SizeBytes, Immutable: immutable, file: path, etag: etags[f.Name]})
		return nil
	}
	hosts := map[string]updaterForHost{}
	var updaters []registered
	var all []evidence
	installers := 0
	for _, r := range m.Routes[tier] {
		f, ok := files[r.Name]
		if !ok || !slices.Contains(strings.Split(f.Role, "+"), r.Role) {
			return nil, fmt.Errorf("the route for %s names no packaged %s", r.Key, r.Role)
		}
		if err := add(r.Key, f, false); err != nil {
			return nil, err
		}
		if r.VersionedKey != "" {
			if err := add(r.VersionedKey, f, true); err != nil {
				return nil, err
			}
		}
		item := evidence{Kind: r.Role, R2Key: r.Key, SHA256: f.SHA256, SizeBytes: f.SizeBytes}
		switch r.Role {
		case "installer":
			installers++
		case "updater":
			signature := "msix-authenticode-sha256:" + f.SHA256 // an MSIX is signed inside; it has no signature file
			if r.Signature != "" {
				if signature, err = readSignature(folder, files[r.Signature]); err != nil {
					return nil, err
				}
			}
			if _, twice := hosts[r.Platform]; twice || !strings.HasPrefix(r.Platform, os+"-") {
				return nil, fmt.Errorf("wrong or repeated updater platform %q", r.Platform)
			}
			hosts[r.Platform] = updaterForHost{Signature: signature, URL: base + "/" + r.Key}
			item.UpdaterSignature = &signature
			if !slices.ContainsFunc(updaters, func(u registered) bool { return u.Path == r.Key }) {
				updaters = append(updaters, registered{ArtifactKey: strings.ReplaceAll(r.Key, "/", "__"), Path: r.Key, SHA256: f.SHA256, SizeBytes: f.SizeBytes})
			}
		default:
			return nil, fmt.Errorf("unknown role %q", r.Role)
		}
		if !slices.ContainsFunc(all, func(e evidence) bool { return e.Kind == item.Kind && e.R2Key == item.R2Key }) {
			all = append(all, item)
		}
	}
	switch {
	case tier == Patch && installers != 1:
		return nil, fmt.Errorf("a patch has one installer; this release has %d", installers)
	case tier == Update && installers != 0:
		return nil, errors.New("an update carries no installer")
	case len(updaters) > 1 || (tier == Update && len(updaters) == 0):
		return nil, fmt.Errorf("the update service takes one updater file for each platform; this release has %d", len(updaters))
	}
	if len(updaters) == 1 {
		plan.Body = &registration{AppKey: m.App, Version: m.Version, Channel: "stable", Platform: os,
			Manifest:  updaterManifest{Version: m.Version, Tier: tier, Notes: notes, PubDate: now, Platforms: hosts},
			Artifacts: updaters,
			ArtifactManifest: artifactManifest{Schema: 1, PipelineVersion: m.RightReleaseVersion, AppKey: m.App, AppVersion: m.Version,
				Tier: tier, Platform: os, Artifacts: all}}
	}
	if m.Distribution.Provider == "github-releases" {
		if err := plan.toGitHub(m.Distribution.Repository, m.Commit, m.Distribution.Systems); err != nil {
			return nil, err
		}
	}
	return plan, nil
}

func readSignature(folder string, f sealedFile) (string, error) {
	if f.Name == "" || !slices.Contains(strings.Split(f.Role, "+"), "updater-signature") {
		return "", errors.New("the updater's signature file is not in the package")
	}
	path := filepath.Join(folder, f.Name)
	if _, err := fingerprint(path, f); err != nil {
		return "", err
	}
	bytes, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	if text := strings.TrimSpace(string(bytes)); text != "" {
		return text, nil
	}
	return "", fmt.Errorf("%s is empty", f.Name)
}

// fingerprint proves a file is the one that was packaged, and gives the ETag R2 will report for it.
func fingerprint(path string, want sealedFile) (string, error) {
	file, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer file.Close()
	whole := sha256.New()
	var sums []byte
	var size int64
	parts := 0
	limit := int64(partBytes)
	if want.SizeBytes < multipartFrom {
		limit = multipartFrom
	}
	for {
		part := md5.New()
		n, err := io.Copy(io.MultiWriter(whole, part), io.LimitReader(file, limit))
		if err != nil {
			return "", err
		}
		if n == 0 && parts > 0 {
			break
		}
		size += n
		parts++
		sums = part.Sum(sums)
		if n < limit {
			break
		}
	}
	if size != want.SizeBytes || hex.EncodeToString(whole.Sum(nil)) != want.SHA256 {
		return "", fmt.Errorf("%s is not the file that was packaged", want.Name)
	}
	if want.SizeBytes < multipartFrom {
		return `"` + hex.EncodeToString(sums) + `"`, nil
	}
	total := md5.Sum(sums)
	return fmt.Sprintf(`"%s-%d"`, hex.EncodeToString(total[:]), parts), nil
}
