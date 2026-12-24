package pageaudit

// The walks of a visual audit over a shell app's pages. The app names the pages and sizes, and judges what it gets. A
// walk fails when it has nothing to look at or a picture it took is missing. A page that fails does not stop a size
// sweep: the rest is walked and the run fails at its end.

import (
	"fmt"
	"slices"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
)

// Camera is a Screen that keeps its pictures in a folder; a *rightctl.Session is one.
type Camera interface {
	appdriver.Screen
	// Evidence is the folder that holds <name>.png for each picture taken.
	Evidence() string
}

// ThemeSweep takes a picture of the top and the bottom of every page in the light and the dark theme, and of the palette
// at each change of theme.
type ThemeSweep struct {
	Shell appdriver.Shell
	Pages []string
	// Bottom is a scroll that ends every page.
	Bottom float64
}

// Run walks a window of width by height and returns the names of the pictures, each starting with osName.
func (a ThemeSweep) Run(t testing.TB, s Camera, osName string, width, height uint32) []string {
	t.Helper()
	if len(a.Pages) == 0 {
		t.Fatalf("the theme sweep names no page, so it would look at nothing")
	}
	var index []string
	appdriver.Check(t, a.Shell.SetTheme(s, "light", appdriver.ThemeOptions{}))
	for _, theme := range []string{"light", "dark"} {
		for _, page := range a.Pages {
			a.Shell.OpenPage(s, page)
			top := fmt.Sprintf("%s-%s-%s-top", osName, theme, page)
			a.Shell.Capture(s, top)
			index = append(index, top)
			appdriver.Check(t, a.Shell.ScrollPage(s, width, height, a.Bottom))
			end := fmt.Sprintf("%s-%s-%s-bottom", osName, theme, page)
			a.Shell.Capture(s, end)
			index = append(index, end)
		}
		next := "light"
		if theme == "light" {
			next = "dark"
		}
		palette := fmt.Sprintf("%s-%s-palette-open", osName, theme)
		appdriver.Check(t, a.Shell.SetTheme(s, next, appdriver.ThemeOptions{PaletteShot: palette}))
		index = append(index, palette)
	}
	appdriver.AssertCaptures(t, s.Evidence(), index)
	return index
}

// SizeSweep takes a picture of the top and the bottom of every page at each window size. It fails on a control that
// leaves the window sideways, on a page where it finds no control it can check and that is not declared to have none,
// and on a page declared to have none that has one.
type SizeSweep struct {
	Shell appdriver.Shell
	// Area, when set, stands between the size and the page in each picture's name.
	Area  string
	Pages []string
	// NoControls names each page that has no control and says why. The walk reports such a page as declared.
	NoControls map[string]string
	Sizes      [][2]uint32
	// Reach is a scroll that reaches either end of every page.
	Reach float64
}

func (a SizeSweep) checkDeclared(t testing.TB) {
	t.Helper()
	for page, reason := range a.NoControls {
		if reason == "" || !slices.Contains(a.Pages, page) {
			t.Fatalf("the page %s is declared to have no control: it must be one of the sweep's pages and give a reason", page)
		}
	}
}

// outsideWidth returns the controls of page that leave the window sideways, after judging whether the page had the
// controls it should: only those a person can see are checked, so only those count.
func (a SizeSweep) outsideWidth(t testing.TB, s appdriver.Screen, page string, width uint32) []string {
	t.Helper()
	controls := fmt.Sprintf("[data-page=%[1]s] button, [data-page=%[1]s] a, [data-page=%[1]s] input, [data-page=%[1]s] select", page)
	found, err := appdriver.All(s, controls)
	if err != nil {
		t.Fatalf("page controls: %v", err)
	}
	checked := 0
	for _, control := range found {
		if control.Visible && appdriver.Rect(control) != nil {
			checked++
		}
	}
	reason, declared := a.NoControls[page]
	switch {
	case declared && checked != 0:
		t.Errorf("the page %s is declared to have no control and has %d", page, checked)
	case declared:
		t.Logf("the page %s has no control, as declared: %s", page, reason)
	case checked == 0:
		t.Errorf("the page %s: %s matches no control a person can see, so nothing was looked at", page, controls)
	}
	clipped, err := appdriver.OutsideWidth(s, controls, width)
	if err != nil {
		t.Fatalf("page controls: %v", err)
	}
	return clipped
}

// Run walks the sizes; seen gets each picture's name and the controls outside the window in it, before the walk marks
// the run as failed for them.
func (a SizeSweep) Run(t testing.TB, s Camera, seen func(name string, clipped []string)) {
	t.Helper()
	if len(a.Pages) == 0 || len(a.Sizes) == 0 {
		t.Fatalf("the size sweep names %d pages and %d sizes, so it would look at nothing", len(a.Pages), len(a.Sizes))
	}
	a.checkDeclared(t)
	look := func(name, page string, width uint32) {
		t.Helper()
		a.Shell.Capture(s, name)
		appdriver.AssertCaptures(t, s.Evidence(), []string{name})
		clipped := a.outsideWidth(t, s, page, width)
		seen(name, clipped)
		if len(clipped) != 0 {
			t.Errorf("%s: controls leave the window sideways: %q", name, clipped)
		}
	}
	for _, size := range a.Sizes {
		width, height, err := appdriver.SetViewport(s, size[0], size[1])
		appdriver.Check(t, err)
		stem := fmt.Sprintf("%dx%d", width, height)
		if a.Area != "" {
			stem += "-" + a.Area
		}
		for _, page := range a.Pages {
			a.Shell.OpenPage(s, page)
			appdriver.Check(t, a.Shell.ScrollPage(s, width, height, -a.Reach))
			look(stem+"-"+page, page, width)
			appdriver.Check(t, a.Shell.ScrollPage(s, width, height, a.Reach))
			look(stem+"-"+page+"-bottom", page, width)
		}
	}
}
