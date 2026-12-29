package journeys

import (
	"bytes"
	"context"
	"errors"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// A stored program can only attest to its own sources. Check the checkout,
// including tracked worktree changes and files not yet known to Git. Nothing
// is staged, fetched, built or overwritten. Keep the report outside the app.
func checkCheckout(root string, stored []string, record gateoutput.Record) error {
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	git := func(args ...string) ([]byte, error) {
		cmd := exec.CommandContext(ctx, "git", args...)
		cmd.WaitDelay = time.Second
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		cmd.Dir = root
		return cmd.Output()
	}
	bad := errors.New("checkout is not the clean repository root and exact revision of the stored build")
	// A fixture may be nested in a monorepo. Require its manifest to be
	// tracked, then check the entire checkout, including sibling changes.
	if _, err := git("ls-files", "--error-unmatch", "--", "journeys.toml"); err != nil {
		return bad
	}
	top, err := git("rev-parse", "--show-toplevel")
	if err != nil {
		return bad
	}
	root = filepath.FromSlash(strings.TrimRight(string(top), "\r\n"))
	if !filepath.IsAbs(root) {
		return bad
	}
	ids, err := git("rev-parse", "--verify", "HEAD")
	if err != nil || strings.TrimSpace(string(ids)) != record.Commit {
		return bad
	}
	tree, err := git("rev-parse", "--verify", "HEAD^{tree}")
	if err != nil || strings.TrimSpace(string(tree)) != record.Tree {
		return bad
	}
	if _, err = git("diff", "--quiet", "--no-ext-diff", "--ignore-submodules=none", "HEAD", "--", "."); err != nil {
		return bad
	}
	files, err := git("ls-files", "--others", "--exclude-standard", "-z")
	if err != nil {
		return bad
	}
	var allowed []string
	for _, file := range stored {
		if file == "-" {
			continue
		}
		p, err := filepath.Abs(file)
		if err != nil {
			return bad
		}
		allowed = append(allowed, p)
	}
	for _, f := range bytes.Split(files, []byte{0}) {
		if len(f) == 0 {
			continue
		}
		p, err := filepath.Abs(filepath.Join(root, filepath.FromSlash(string(f))))
		if err != nil || !slices.Contains(allowed, p) {
			return bad
		}
	}
	return nil
}
