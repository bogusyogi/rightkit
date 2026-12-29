package registry

import (
	"encoding/json"
	"fmt"
	"regexp"
	"time"
)

// Old Gate has one selector. Check its explicit version before requesting any
// proof. A failed batch must never be retried as a weaker set of requests.
var singleSelector = regexp.MustCompile(`^0\.6\.([0-9]|[1-3][0-9]|4[01])$`)

func (p *Publisher) admitCrates(crates []Crate) error {
	if len(crates) == 0 {
		return nil
	}
	if len(crates) == 1 {
		return p.passed(crates[0].Name)
	}
	gate, err := p.gate()
	if err != nil {
		return err
	}
	raw, err := p.Run(Command{Name: gate, Args: []string{"version", "--json"}, Dir: p.Repo, Limit: time.Minute})
	if err != nil {
		return fmt.Errorf("identify Gate: %w", err)
	}
	var v struct{ Kind, Status, Version string }
	if json.Unmarshal([]byte(raw), &v) != nil || v.Kind != "gate-version" || v.Status != "complete" || v.Version == "" {
		return fmt.Errorf("Gate did not identify its version")
	}
	if singleSelector.MatchString(v.Version) {
		for _, c := range crates {
			if err := p.passed(c.Name); err != nil {
				return err
			}
		}
		return nil
	}
	args := []string{"stored", p.Repo, "--commit", p.Commit, "--to", "build"}
	for _, c := range crates {
		args = append(args, "--workspace", c.Name)
	}
	raw, err = p.Run(Command{Name: gate, Args: args, Dir: p.Repo, Limit: 2 * time.Minute})
	if err != nil {
		return fmt.Errorf("Gate cannot verify %d builds at %s: %w", len(crates), p.Commit, err)
	}
	return admitBatch([]byte(raw), p.Commit, p.tree, crates)
}

type admission struct {
	Status      string `json:"status"`
	BuildStatus string `json:"build_status"`
}

func admitBatch(raw []byte, commit, tree string, crates []Crate) error {
	var proof struct {
		storedPass
		admission
	}
	if err := json.Unmarshal(raw, &proof); err != nil {
		return fmt.Errorf("Gate stored: %w", err)
	}
	if proof.To != "build" || proof.Status != "pass" || proof.BuildStatus != "pass" || len(proof.Workspaces) != len(crates) {
		return fmt.Errorf("Gate did not pass the requested batch of %d builds", len(crates))
	}
	for _, c := range crates {
		if err := proof.problem(commit, tree, c.Name); err != nil {
			return fmt.Errorf("Gate proof for %s: %w", c.Name, err)
		}
		var row struct {
			admission
			ClassA    string `json:"class_a"`
			Tests     string `json:"tests_status"`
			Preflight string `json:"preflight_digest"`
		}
		if json.Unmarshal(proof.Workspaces[c.Name], &row) != nil || row.Status != "pass" || row.BuildStatus != "pass" || row.ClassA != "pass" || row.Tests != "pass" || !digest.MatchString(row.Preflight) {
			return fmt.Errorf("Gate has no complete passing preflight, build and tests for %s", c.Name)
		}
		delete(proof.Workspaces, c.Name)
	}
	return nil
}
