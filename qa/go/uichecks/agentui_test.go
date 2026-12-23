package uichecks_test

import (
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/uichecks"
)

func componentCount(t *testing.T, dir string) int {
	t.Helper()
	count := 0
	err := filepath.WalkDir(dir, func(file string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !entry.IsDir() && strings.HasSuffix(entry.Name(), ".tsx") && !strings.HasSuffix(entry.Name(), ".test.tsx") {
			count++
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	return count
}

func findings(t *testing.T, tag string, v []uichecks.Violation, err error) {
	t.Helper()
	if err != nil {
		t.Errorf("[%s] %v", tag, err)
	}
	for _, x := range v {
		t.Errorf("[%s] %s:%d  %s — %s", tag, x.File, x.Line, x.Rule, x.Detail)
	}
}

func TestAgentUI(t *testing.T) {
	root, err := filepath.Abs(filepath.Join("..", "..", "..", "packages"))
	if err != nil {
		t.Fatal(err)
	}
	entries, err := os.ReadDir(root)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, entry := range entries {
		if entry.IsDir() && strings.HasPrefix(entry.Name(), "agent-ui-") {
			names = append(names, entry.Name())
		}
	}
	for _, wanted := range []string{"agent-ui-approvals", "agent-ui-components", "agent-ui-core", "agent-ui-hooks", "agent-ui-settings", "agent-ui-web", "agent-ui-workbench"} {
		if !slices.Contains(names, wanted) {
			t.Errorf("package %s is missing under %s", wanted, root)
		}
	}
	const prompts = "agent-ui-workbench/src/components/workbench"
	for _, name := range names {
		t.Run(name, func(t *testing.T) {
			components := componentCount(t, filepath.Join(root, name, "src"))
			if name == "agent-ui-approvals" {
				if components != 0 {
					t.Fatalf("%s now has %d components: remove this exception", name, components)
				}
				t.Skip("no .tsx component to check; the other packages check the shared stylesheet and prompts")
			}
			sources := name + "/src/**/!(*.test).tsx"
			stylesheet := "agent-ui-core/src/index.css"
			if name == "agent-ui-web" {
				stylesheet = "agent-ui-web/src/index.css"
			}

			v, err := uichecks.A11yContract(uichecks.A11yOptions{
				AppRoot:    root,
				Sources:    sources,
				Stylesheet: stylesheet,
				Announcer:  prompts + "/RunAnnouncer.tsx",
				BlockingPrompts: []string{
					prompts + "/PermissionCard.tsx",
					prompts + "/PlanPrompt.tsx",
					prompts + "/QuestionPrompt.tsx",
				},
			})
			findings(t, "a11y-contract", v, err)

			v, err = uichecks.TargetSize(uichecks.TargetSizeOptions{AppRoot: root, Sources: sources,
				Allowed: func(x uichecks.Violation) { t.Logf("[target-size] allowed %s:%d  %s", x.File, x.Line, x.Detail) }})
			findings(t, "target-size", v, err)

			v, err = uichecks.Motion(uichecks.MotionOptions{AppRoot: root, Sources: sources, Stylesheet: stylesheet,
				Allowed: func(x uichecks.Violation) { t.Logf("[motion] allowed %s:%d  %s", x.File, x.Line, x.Detail) }})
			findings(t, "motion", v, err)

			if name == "agent-ui-core" {
				v, err = uichecks.Markup(root, []uichecks.MarkupSurface{{
					File: "agent-ui-core/src/components/PaneErrorBoundary.tsx",
					Checks: []uichecks.MarkupCheck{
						{AllOf: []string{`role="alert"`}, Rule: "errors-role", Detail: "PaneErrorBoundary missing role alert"},
						{AllOf: []string{`aria-live="assertive"`}, Rule: "errors-live", Detail: "PaneErrorBoundary missing assertive live region"},
					},
				}})
				findings(t, "a11y-screenreader", v, err)
			}
		})
	}
}
