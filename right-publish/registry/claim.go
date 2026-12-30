package registry

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"time"

	"github.com/pelletier/go-toml/v2"
)

// ClaimVersion is what a claimed name goes out as. Nothing depends on it; the first real release is 0.1.0.
const ClaimVersion = "0.0.1"

const claimNote = "> Early, in development. This version holds the name and the code as it stands; use 0.1.0 or later.\n\n"

// Claim publishes new crate names, in whatever state their code is (owner's decision OD-52). crates.io takes one new name
// per ten minutes, so names go out long before their crates are ready. The only question is whether the name is new: no Gate
// pass, no test and no place on main is asked for. The code goes out without its dependencies, so nothing has to be live first.
func (p *Publisher) Claim(names []string) error {
	for _, name := range names {
		if !crateName.MatchString(name) {
			return fmt.Errorf("%q is not a RightKit crate", name)
		}
	}
	if err := p.resolvePushed(); err != nil {
		return err
	}
	cargo, env, err := p.cargo()
	if err != nil {
		return err
	}
	work, err := scratch()
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	var todo []Crate
	for _, name := range names {
		taken, err := p.nameTaken(name)
		if err != nil {
			return err
		}
		if taken {
			p.Log(name + " is not new, it is left alone")
			continue
		}
		folder := "crates/" + name
		if err := p.unpack(work, folder); err != nil {
			return err
		}
		dir := filepath.Join(work, filepath.FromSlash(folder))
		if err := p.noSecrets(dir, folder); err != nil {
			return err
		}
		if err := claimManifest(dir, name); err != nil {
			return fmt.Errorf("%s: %w", name, err)
		}
		todo = append(todo, Crate{Name: name, Version: ClaimVersion, manifest: filepath.Join(dir, "Cargo.toml")})
	}
	if p.CheckOnly {
		for _, c := range todo {
			p.Log(c.Name + " is new and can be claimed")
		}
		return nil
	}
	if len(todo) == 0 {
		return nil
	}
	prepareEnv := env
	if runtime.GOOS == "darwin" {
		token, err := p.Token(cratesToken)
		if err != nil {
			return err
		}
		env = append(slices.Clone(env), "CARGO_REGISTRY_TOKEN="+token, "CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS=cargo:token")
	}
	var failed []error
	for _, c := range todo { // one that fails holds up no other
		target := filepath.Join(work, "target", c.Name)
		sums, err := p.preparePackages(cargo, prepareEnv, target, []Crate{c})
		if err == nil {
			err = p.uploadCrate(cargo, env, target, c, sums[c.Name])
		}
		failed = append(failed, err)
	}
	return errors.Join(failed...)
}

// resolvePushed takes any commit that is on origin, on whatever branch: a claim does not wait for a merge.
func (p *Publisher) resolvePushed() error {
	if !commitID.MatchString(p.Commit) {
		return fmt.Errorf("the commit must be 7 to 40 hex digits, not %q", p.Commit)
	}
	if _, err := p.git("fetch", "-q", "origin"); err != nil {
		return err
	}
	full, err := p.git("rev-parse", "--verify", p.Commit+"^{commit}")
	if err != nil {
		return err
	}
	on, err := p.git("branch", "-r", "--contains", full)
	if err != nil {
		return err
	}
	if on == "" {
		return fmt.Errorf("%s is on no branch of origin: push it first", full)
	}
	p.Commit = full
	return nil
}

// nameTaken says whether crates.io has any version of this name.
func (p *Publisher) nameTaken(name string) (bool, error) {
	for tries := 0; ; tries++ {
		status, _, err := get(p.Index+"/"+indexPath(name), "")
		switch {
		case err != nil:
			return false, err
		case status == http.StatusTooManyRequests && tries < 4:
			p.Sleep(time.Minute)
		case status == http.StatusNotFound:
			return false, nil
		case status == http.StatusOK:
			return true, nil
		default:
			return false, fmt.Errorf("the crates.io index answered %d for %s", status, name)
		}
	}
}

// claimManifest replaces the crate's manifest by one that stands alone: its name and what it says of itself, no dependencies.
func claimManifest(dir, name string) error {
	file := filepath.Join(dir, "Cargo.toml")
	text, err := os.ReadFile(file)
	if err != nil {
		return err
	}
	var own struct {
		Package map[string]any `toml:"package"`
		Lib     map[string]any `toml:"lib"`
	}
	if err := toml.Unmarshal(text, &own); err != nil {
		return err
	}
	if own.Package["name"] != name {
		return fmt.Errorf("its manifest names %v", own.Package["name"])
	}
	if own.Package["publish"] == false {
		return errors.New("its manifest says publish = false")
	}
	pkg := map[string]any{"name": name, "version": ClaimVersion, "edition": "2021", "readme": "README.md", "build": false,
		"license": "MIT OR Apache-2.0", "repository": "https://github.com/bogusyogi/rightkit", "description": "Early, in development: " + name + "."}
	for _, key := range []string{"edition", "license", "description"} {
		if said, ok := own.Package[key].(string); ok && said != "" { // a value taken from the workspace is a table
			pkg[key] = said
		}
	}
	claim := map[string]any{"package": pkg, "workspace": map[string]any{}}
	if path, ok := own.Lib["path"].(string); ok {
		claim["lib"] = map[string]any{"path": path}
	} else if _, err := os.Stat(filepath.Join(dir, "src", "lib.rs")); err != nil {
		if _, err := os.Stat(filepath.Join(dir, "src", "main.rs")); err != nil {
			return errors.New("it has no code yet: neither src/lib.rs nor src/main.rs")
		}
	}
	out, err := toml.Marshal(claim)
	if err != nil {
		return err
	}
	quoted, err := json.Marshal(name)
	if err != nil {
		return err
	}
	readme, err := os.ReadFile(filepath.Join(dir, "README.md"))
	if errors.Is(err, os.ErrNotExist) {
		readme, err = []byte("# "+name+"\n"), nil
	}
	if err != nil {
		return err
	}
	return errors.Join(
		os.WriteFile(file, out, 0o644),
		os.WriteFile(filepath.Join(dir, "Cargo.lock"), fmt.Appendf(nil, "version = 4\n\n[[package]]\nname = %s\nversion = %q\n", quoted, ClaimVersion), 0o644),
		os.WriteFile(filepath.Join(dir, "README.md"), append([]byte(claimNote), readme...), 0o644),
	)
}
