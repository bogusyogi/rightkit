package registry

import (
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"time"
)

// The input is already in publication order. Stop before a crate whose
// dependency still needs to become visible on crates.io. Do not reorder any
// uploads or include crates outside the requested set.
func nextPackages(todo []Crate) []Crate {
	pending := map[string]bool{}
	// A dev link has no upload order and can point either way. Keep both
	// endpoints out of the same package command, just as when packing singly.
	devOfPending := map[string]bool{}
	included := func(name string) bool { return pending[name] }
	for i, c := range todo {
		if devOfPending[c.Name] || slices.ContainsFunc(c.needs, included) || slices.ContainsFunc(c.dev, included) {
			return todo[:i]
		}
		pending[c.Name] = true
		for _, dev := range c.dev {
			devOfPending[dev] = true
		}
	}
	return todo
}

func (p *Publisher) preparePackages(cargo string, env []string, target string, crates []Crate) (map[string]string, error) {
	start := time.Now()
	manifest := crates[0].manifest
	if len(crates) > 1 {
		manifest = filepath.Join(filepath.Dir(target), "Cargo.toml")
	}
	args := []string{"package", "--no-verify", "--locked", "--manifest-path", manifest, "--target-dir", target}
	if len(crates) > 1 {
		for _, c := range crates {
			args = append(args, "--package", c.Name)
		}
	}
	if _, err := p.Run(Command{Name: cargo, Args: args, Dir: filepath.Dir(manifest), Env: env, Limit: 10 * time.Minute}); err != nil {
		return nil, fmt.Errorf("packaging %d crates starting at %s: %w", len(crates), crates[0].Name, err)
	}
	sums := map[string]string{}
	for _, c := range crates {
		packed, err := os.ReadFile(filepath.Join(target, "package", c.Name+"-"+c.Version+".crate"))
		if err != nil {
			return nil, err
		}
		sums[c.Name] = fmt.Sprintf("%x", sha256.Sum256(packed))
	}
	p.Log(fmt.Sprintf("Packaged and hashed %d crates in %s", len(crates), time.Since(start).Round(time.Millisecond)))
	return sums, nil
}
