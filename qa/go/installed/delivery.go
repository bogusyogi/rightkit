//go:build windows || linux || darwin

// Package installed holds the product-neutral parts of acceptance runs against an
// installed app engine: the delivery receipt, file evidence, state guards, the
// staged app copy, the engine's stdio client and the stop of its process trees.
// The app supplies its names, paths, requests, cases and expectations.
package installed

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

var revisionShape = regexp.MustCompile(`^[0-9a-f]{40}$`)

// Resource is what a receipt expects of one installed resource.
type Resource struct {
	Bytes  int64  `json:"bytes"`
	SHA256 string `json:"sha256"`
}

// Receipt is a delivery receipt.
type Receipt struct {
	EnginePath               string              `json:"engine_path"`
	AppPath                  string              `json:"app_path"`
	SourceRevision           string              `json:"source_revision"`
	SourceBinding            string              `json:"source_binding"`
	ObservedCheckoutRevision string              `json:"observed_checkout_revision"`
	EngineSHA256             string              `json:"engine_sha256"`
	AppSHA256                string              `json:"app_sha256"`
	VerifiedAt               string              `json:"verified_at,omitempty"`
	Resources                map[string]Resource `json:"resources,omitempty"`
}

// ResourceEvidence is one listed resource as found. Kind is "directory" for a
// listed directory, else empty.
type ResourceEvidence struct {
	Path   string `json:"path"`
	Kind   string `json:"kind,omitempty"`
	Bytes  int64  `json:"bytes,omitempty"`
	SHA256 string `json:"sha256,omitempty"`
}

// Delivery is a receipt that matched what is installed.
type Delivery struct {
	Receipt          Receipt                     `json:"delivery"`
	Engine           string                      `json:"engine"`
	App              string                      `json:"app"`
	ResourceDir      string                      `json:"resource"`
	ResourceEvidence map[string]ResourceEvidence `json:"resourceEvidence"`
}

// DeliveryOptions says what to verify. ResourceDirOf names where the resources
// of an engine are. EngineOverride, when set, must be the receipt's engine.
type DeliveryOptions struct {
	ReceiptPath    string
	Repo           string
	EngineOverride string
	// GOOS is runtime.GOOS when empty.
	GOOS          string
	ResourceDirOf func(engine string) string
}

func realPath(path string) (string, error) {
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	return filepath.EvalSymlinks(abs)
}

// within reports path, or a folder above it, being the folder root. It compares
// files, not names, so another spelling of the same folder still counts.
func within(root os.FileInfo, path string) bool {
	for {
		if info, err := os.Stat(path); err == nil && os.SameFile(root, info) {
			return true
		}
		parent := filepath.Dir(path)
		if parent == path {
			return false
		}
		path = parent
	}
}

// hashRegular is the SHA-256 of a regular file; anything else is refused.
func hashRegular(path string) (string, error) {
	info, err := os.Lstat(path)
	if err != nil {
		return "", err
	}
	if !info.Mode().IsRegular() {
		return "", fmt.Errorf("hash requires regular file: %s", path)
	}
	return e2e.SHA256File(path)
}

// VerifyDelivery checks a receipt against the installed engine and app: exact
// source binding, sibling installed programs outside the checkout, their
// SHA-256, and every resource the receipt lists.
func VerifyDelivery(o DeliveryOptions) (Delivery, error) {
	var none Delivery
	goos := o.GOOS
	if goos == "" {
		goos = runtime.GOOS
	}
	if o.Repo == "" || o.ResourceDirOf == nil {
		return none, errors.New("delivery check needs the checkout and the resource folder rule")
	}
	raw, err := os.ReadFile(o.ReceiptPath)
	if err != nil {
		return none, err
	}
	var r Receipt
	if err := json.Unmarshal(raw, &r); err != nil {
		return none, fmt.Errorf("delivery receipt %s: %w", o.ReceiptPath, err)
	}
	switch {
	case !revisionShape.MatchString(r.SourceRevision):
		return none, errors.New("delivery needs exact source_revision")
	case r.SourceBinding != "exact":
		return none, errors.New("delivery source_binding must be exact")
	case r.ObservedCheckoutRevision != r.SourceRevision:
		return none, errors.New("delivery checkout revision differs")
	case r.EnginePath == "" || r.AppPath == "":
		return none, errors.New("delivery needs engine_path & app_path")
	}
	delivered, err := realPath(r.EnginePath)
	if err != nil {
		return none, fmt.Errorf("delivery installed engine missing: %w", err)
	}
	app, err := realPath(r.AppPath)
	if err != nil {
		return none, fmt.Errorf("delivery installed app missing: %w", err)
	}
	engine := delivered
	if o.EngineOverride != "" {
		if engine, err = realPath(o.EngineOverride); err != nil {
			return none, fmt.Errorf("engine override: %w", err)
		}
	}
	if engine != delivered {
		return none, errors.New("engine override must equal installed delivery engine")
	}
	repo, err := os.Stat(o.Repo)
	if err != nil {
		return none, fmt.Errorf("checkout: %w", err)
	}
	if within(repo, engine) {
		return none, errors.New("installed engine must be outside checkout")
	}
	if within(repo, app) {
		return none, errors.New("installed app must be outside checkout")
	}
	engineDir, err := os.Stat(filepath.Dir(engine))
	if err != nil {
		return none, err
	}
	appDir, err := os.Stat(filepath.Dir(app))
	if err != nil {
		return none, err
	}
	if !os.SameFile(engineDir, appDir) {
		return none, errors.New("engine/app are not installed siblings")
	}
	if goos == "darwin" {
		for name, path := range map[string]string{"engine": engine, "app": app} {
			if !strings.Contains(filepath.ToSlash(path), "/Contents/MacOS/") {
				return none, fmt.Errorf("%s is not in installed Mac bundle", name)
			}
		}
	}
	if hash, err := hashRegular(engine); err != nil {
		return none, err
	} else if hash != r.EngineSHA256 {
		return none, errors.New("installed engine hash differs from delivery")
	}
	if hash, err := hashRegular(app); err != nil {
		return none, err
	} else if hash != r.AppSHA256 {
		return none, errors.New("installed app hash differs from delivery")
	}
	dir := o.ResourceDirOf(engine)
	if info, err := os.Stat(dir); err != nil || !info.IsDir() {
		return none, fmt.Errorf("installed resource directory missing: %s", dir)
	}
	evidence, err := CheckResourceManifest(dir, r.Resources)
	if err != nil {
		return none, err
	}
	return Delivery{Receipt: r, Engine: engine, App: app, ResourceDir: dir, ResourceEvidence: evidence}, nil
}

// CheckResourceManifest checks that each listed resource exists under dir with
// its size and hash. A listed directory can give neither. A manifest that lists
// no file is refused, as it would check nothing.
func CheckResourceManifest(dir string, expected map[string]Resource) (map[string]ResourceEvidence, error) {
	root, err := realPath(dir)
	if err != nil {
		return nil, fmt.Errorf("delivery resource folder: %w", err)
	}
	names := make([]string, 0, len(expected))
	for name := range expected {
		names = append(names, name)
	}
	sort.Strings(names)
	evidence := map[string]ResourceEvidence{}
	files := 0
	for _, name := range names {
		want := expected[name]
		if !filepath.IsLocal(filepath.FromSlash(name)) {
			return nil, fmt.Errorf("delivery resource leaves the resource folder: %s", name)
		}
		path := filepath.Join(dir, filepath.FromSlash(name))
		info, err := os.Lstat(path)
		if err != nil {
			return nil, fmt.Errorf("delivery resource missing: %w", err)
		}
		resolved, err := realPath(path)
		if err != nil || !e2e.PathStartsWith(resolved, root) {
			return nil, fmt.Errorf("delivery resource leaves the resource folder: %s", name)
		}
		switch {
		case info.Mode().IsRegular():
			if info.Size() != want.Bytes {
				return nil, fmt.Errorf("resource size changed: %s", name)
			}
			hash, err := hashRegular(path)
			if err != nil {
				return nil, err
			}
			if hash != want.SHA256 {
				return nil, fmt.Errorf("resource hash changed: %s", name)
			}
			files++
			evidence[name] = ResourceEvidence{Path: path, Bytes: info.Size(), SHA256: hash}
		case info.IsDir():
			if want.SHA256 != "" || want.Bytes != 0 {
				return nil, fmt.Errorf("resource is a directory but the receipt gives it a size or hash: %s", name)
			}
			evidence[name] = ResourceEvidence{Path: path, Kind: "directory"}
		default:
			return nil, fmt.Errorf("resource is not a file or directory: %s", name)
		}
	}
	if files == 0 {
		return nil, errors.New("delivery lists no resource file to check")
	}
	return evidence, nil
}

// ReceiptMatch is a receipt on disk that names the given engine and app.
type ReceiptMatch struct {
	Path           string `json:"path"`
	SourceRevision string `json:"source_revision"`
	VerifiedAt     string `json:"verified_at"`
}

// FindDeliveryReceipts lists the delivery.json files under root, at most
// maxDepth folders down (3 when zero), whose hashes match, newest first. A
// receipt that does not read or parse is passed over.
func FindDeliveryReceipts(root, engineSHA256, appSHA256 string, maxDepth int) ([]ReceiptMatch, error) {
	if engineSHA256 == "" || appSHA256 == "" {
		return nil, errors.New("receipt search needs the engine and app hashes")
	}
	if maxDepth == 0 {
		maxDepth = 3
	}
	var found []ReceiptMatch
	var visit func(dir string, depth int) error
	visit = func(dir string, depth int) error {
		if depth > maxDepth {
			return nil
		}
		entries, err := os.ReadDir(dir)
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		for _, entry := range entries {
			path := filepath.Join(dir, entry.Name())
			if entry.IsDir() {
				if err := visit(path, depth+1); err != nil {
					return err
				}
				continue
			}
			if !entry.Type().IsRegular() || entry.Name() != "delivery.json" {
				continue
			}
			raw, err := os.ReadFile(path)
			if err != nil {
				continue
			}
			var r Receipt
			if json.Unmarshal(raw, &r) != nil {
				continue
			}
			if r.EngineSHA256 == engineSHA256 && r.AppSHA256 == appSHA256 {
				found = append(found, ReceiptMatch{Path: path, SourceRevision: r.SourceRevision, VerifiedAt: r.VerifiedAt})
			}
		}
		return nil
	}
	if err := visit(root, 0); err != nil {
		return nil, err
	}
	sort.SliceStable(found, func(i, j int) bool { return found[i].VerifiedAt > found[j].VerifiedAt })
	return found, nil
}
