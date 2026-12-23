package uichecks

import (
	"errors"
	"fmt"
	"slices"
	"strings"
)

// Markup finds the surfaces that lack required text. A missing file is a finding; a list or a check
// that could never fail is an error.
func Markup(root string, surfaces []MarkupSurface) ([]Violation, error) {
	if root == "" || len(surfaces) == 0 {
		return nil, errors.New("uichecks: Markup needs a root and at least one surface")
	}
	found := &collector{root: root}
	for _, surface := range surfaces {
		if len(surface.Checks) == 0 {
			return nil, fmt.Errorf("uichecks: surface %q has no check", surface.File)
		}
		file := under(root, surface.File)
		present, err := exists(file)
		if err != nil {
			return nil, err
		}
		content := ""
		if !present {
			found.add(file, 0, "missing-file", fmt.Sprintf("expected file %s not found", surface.File))
		} else if content, err = readText(file); err != nil {
			return nil, err
		}
		for _, check := range surface.Checks {
			if len(check.AllOf) == 0 || slices.Contains(check.AllOf, "") {
				return nil, fmt.Errorf("uichecks: check %q of %q wants no text", check.Rule, surface.File)
			}
			if !slices.ContainsFunc(check.AllOf, func(wanted string) bool { return !strings.Contains(content, wanted) }) {
				continue
			}
			line := 0
			if len(check.AllOf) == 1 {
				first, _, _ := strings.Cut(check.AllOf[0], "\n")
				line = 1 + slices.IndexFunc(strings.Split(content, "\n"), func(l string) bool { return strings.Contains(l, first) })
			}
			found.add(file, line, check.Rule, check.Detail)
		}
	}
	return found.violations, nil
}
