package owner

import (
	"crypto/sha256"
	"encoding/hex"
	"io"
	"os"
	"path/filepath"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
)

// Isolated fixture launch: the gate-stored build of a RightKit fixture app (for example the
// `qa-native` build of e2e-app) is not an installed app, so Launch with DefaultGuards refuses it
// outside Linux (RequireInstalledFile) and that refusal is never weakened. LaunchIsolatedFixture is
// the separate door for exactly one such file: the executable gateoutput verified against the
// gate's record. It runs every other guard of Launch, and a fixture launch is never installed
// proof: App.Kind is LaunchKindIsolatedFixture and Harness.WithIsolatedFixture writes that kind
// into every evidence bundle's identity.

// Launch kinds recorded in evidence (Bundle identity "launch.kind").
const (
	// LaunchKindInstalled is Launch: the installed app, behind RequireInstalledFile.
	LaunchKindInstalled = "installed"
	// LaunchKindIsolatedFixture is LaunchIsolatedFixture: one gate-verified executable, never
	// installed proof.
	LaunchKindIsolatedFixture = "isolated-fixture"
)

// IsolatedFixture is one verified executable (and the verified files it is given, such as its
// engine). The fields are unexported: it can only be made from gateoutput.Resolved values that came
// from gateoutput.Resolve or gateoutput.ResolveInput, never from a path string.
type IsolatedFixture struct {
	app gateoutput.Resolved
	aux []gateoutput.Resolved
}

// NewIsolatedFixture binds app (the executable to launch) and aux (other verified files the launch
// hands to it) after checking that each was verified by gateoutput and is still the same file.
func NewIsolatedFixture(app gateoutput.Resolved, aux ...gateoutput.Resolved) (IsolatedFixture, error) {
	fx := IsolatedFixture{app: app, aux: append([]gateoutput.Resolved(nil), aux...)}
	if err := fx.verifyAll(); err != nil {
		return IsolatedFixture{}, err
	}
	return fx, nil
}

// Binary is the verified executable's path.
func (f IsolatedFixture) Binary() string { return f.app.Path }

// recheck says the file at r.Path is the very file the gate verified: the result was made by
// gateoutput, the path is a regular file and not a symlink, and its SHA-256 is unchanged.
func recheck(r gateoutput.Resolved) error {
	if !r.Verified() {
		return errf("isolated fixture: %q was not verified by gateoutput (Resolve or ResolveInput); nothing was started", r.Path)
	}
	if !filepath.IsAbs(r.Path) {
		return errf("isolated fixture: %s is not an absolute path", r.Path)
	}
	fi, err := os.Lstat(r.Path)
	if err != nil {
		return errf("isolated fixture: %s cannot be read: %v", r.Path, err)
	}
	if fi.Mode()&os.ModeSymlink != 0 || !fi.Mode().IsRegular() {
		return errf("isolated fixture: %s is a link or not a regular file", r.Path)
	}
	file, err := os.Open(r.Path)
	if err != nil {
		return errf("isolated fixture: %s cannot be opened: %v", r.Path, err)
	}
	defer file.Close()
	h := sha256.New()
	if _, err := io.Copy(h, file); err != nil {
		return errf("isolated fixture: %s cannot be read: %v", r.Path, err)
	}
	if got := hex.EncodeToString(h.Sum(nil)); got != r.SHA256 {
		return errf("isolated fixture: %s changed after the gate verified it (sha256 %s, verified %s)", r.Path, got, r.SHA256)
	}
	return nil
}

func (f IsolatedFixture) verifyAll() error {
	if err := recheck(f.app); err != nil {
		return err
	}
	for _, a := range f.aux {
		if err := recheck(a); err != nil {
			return err
		}
	}
	return nil
}

// verify is the fixture's RequireInstalled: it accepts exactly the verified executable (the path
// the spec names must be that path) and only while it still hashes to the verified digest. It is
// not an installed-location check and never claims one.
func (f IsolatedFixture) verify(binary string) error {
	if f.app.Path == "" || filepath.Clean(binary) != filepath.Clean(f.app.Path) {
		return errf("isolated fixture: the launch names %s, not the one verified executable %s; nothing was started", binary, f.app.Path)
	}
	return f.verifyAll()
}

// guards are DefaultGuards with the installed-location rule replaced by the exact-file check; the
// armed snapshot, owner pass, fresh-start hold and focus watch are the same functions.
func (f IsolatedFixture) guards() Guards {
	g := DefaultGuards()
	g.RequireInstalled = func(binary string, _ []string) error { return f.verify(binary) }
	return g
}

// LaunchIsolatedFixture is Launch for one gate-verified fixture executable. spec.Binary must be
// that executable. The file is re-hashed before the launch on every OS (Launch skips its
// installed-location guard on Linux, so the check is made here first) and again on Restart; the
// snapshot, owner-pass, running-process, fresh-start and data-isolation guards are Launch's own.
// The returned App reports Kind() == LaunchKindIsolatedFixture.
func LaunchIsolatedFixture(spec OwnerLaunch, tracker *Tracker, fx IsolatedFixture) (*App, error) {
	if err := fx.verify(spec.Binary); err != nil {
		return nil, err
	}
	return launch(spec, tracker, fx.guards(), &fx)
}

// Kind is LaunchKindIsolatedFixture for a LaunchIsolatedFixture launch, else LaunchKindInstalled.
func (a *App) Kind() string {
	if a.fixture != nil {
		return LaunchKindIsolatedFixture
	}
	return LaunchKindInstalled
}

// WithIsolatedFixture returns a harness whose every evidence bundle says its launch was an isolated
// fixture, not installed proof: identity.launch = {kind, installed_proof:false} and the verified
// files under identity.binaries. Bundle.Write refuses a fixture identity that claims installed proof.
func (h Harness) WithIsolatedFixture(label string, fx IsolatedFixture) (Harness, error) {
	if err := fx.verifyAll(); err != nil {
		return h, err
	}
	id := map[string]any{}
	for k, v := range h.Identity {
		id[k] = v
	}
	bins := map[string]any{}
	if old, ok := id["binaries"].(map[string]any); ok {
		for k, v := range old {
			bins[k] = v
		}
	}
	entry := func(r gateoutput.Resolved) map[string]any {
		return map[string]any{"path": r.Path, "sha256": r.SHA256, "gate_output": r.Workspace + "/" + r.Name}
	}
	bins[label] = entry(fx.app)
	for _, a := range fx.aux {
		bins[a.Workspace+"/"+a.Name] = entry(a)
	}
	id["binaries"] = bins
	id["launch"] = map[string]any{"kind": LaunchKindIsolatedFixture, "installed_proof": false}
	h.Identity = id
	return h, nil
}

// fixtureIdentityOK is false for an identity that marks itself an isolated fixture yet claims
// installed proof, or whose launch marker is malformed.
func fixtureIdentityOK(identity any) bool {
	m, ok := identity.(map[string]any)
	if !ok {
		return true
	}
	lm, has := m["launch"]
	if !has {
		return true
	}
	l, ok := lm.(map[string]any)
	if !ok {
		return false
	}
	if l["kind"] == LaunchKindIsolatedFixture {
		proof, ok := l["installed_proof"].(bool)
		return ok && !proof
	}
	return true
}
