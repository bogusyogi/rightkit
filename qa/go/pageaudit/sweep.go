package pageaudit

// The walks of a visual audit over a shell app's pages. The app names the pages and sizes, and judges what it gets. A
// walk fails when it has nothing to look at or a picture it took is missing.

import (
	"fmt"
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
// leaves the window sideways, and on a page where it finds no control.
type SizeSweep struct {
	Shell appdriver.Shell
	// Area, when set, stands between the size and the page in each picture's name.
	Area  string
	Pages []string
	Sizes [][2]uint32
	// Reach is a scroll that reaches either end of every page.
	Reach float64
}

func outsideWidth(t testing.TB, s appdriver.Screen, page string, width uint32) []string {
	t.Helper()
	controls := fmt.Sprintf("[data-page=%[1]s] button, [data-page=%[1]s] a, [data-page=%[1]s] input, [data-page=%[1]s] select", page)
	found, err := appdriver.All(s, controls)
	if err != nil {
		t.Fatalf("page controls: %v", err)
	}
	if len(found) == 0 {
		t.Fatalf("the page %s: %s matches no control, so nothing would be looked at", page, controls)
	}
	clipped, err := appdriver.OutsideWidth(s, controls, width)
	if err != nil {
		t.Fatalf("page controls: %v", err)
	}
	return clipped
}

// Run walks the sizes; seen gets each picture's name and the controls outside the window in it, before the walk fails on
// them.
func (a SizeSweep) Run(t testing.TB, s Camera, seen func(name string, clipped []string)) {
	t.Helper()
	if len(a.Pages) == 0 || len(a.Sizes) == 0 {
		t.Fatalf("the size sweep names %d pages and %d sizes, so it would look at nothing", len(a.Pages), len(a.Sizes))
	}
	look := func(name, page string, width uint32) {
		t.Helper()
		a.Shell.Capture(s, name)
		appdriver.AssertCaptures(t, s.Evidence(), []string{name})
		clipped := outsideWidth(t, s, page, width)
		seen(name, clipped)
		if len(clipped) != 0 {
			t.Fatalf("%s: controls leave the window sideways: %q", name, clipped)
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
