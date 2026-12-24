package pageaudit

// The walks of a visual audit over a shell app's pages. The app names the pages and sizes, and judges what it gets.

import (
	"fmt"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
)

// ThemeSweep takes a picture of the top and the bottom of every page in the light and the dark theme, and of the palette
// at each change of theme.
type ThemeSweep struct {
	Shell appdriver.Shell
	Pages []string
	// Bottom is a scroll that ends every page.
	Bottom float64
}

// Run walks a window of width by height and returns the names of the pictures, each starting with osName.
func (a ThemeSweep) Run(t testing.TB, s appdriver.Screen, osName string, width, height uint32) []string {
	t.Helper()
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
	return index
}

// SizeSweep takes a picture of the top and the bottom of every page at each window size and reads which controls leave
// the window sideways.
type SizeSweep struct {
	Shell appdriver.Shell
	Pages []string
	Sizes [][2]uint32
	// Reach is a scroll that reaches either end of every page.
	Reach float64
}

func outsideWidth(t testing.TB, s appdriver.Screen, page string, width uint32) []string {
	t.Helper()
	controls := fmt.Sprintf("[data-page=%[1]s] button, [data-page=%[1]s] a, [data-page=%[1]s] input, [data-page=%[1]s] select", page)
	clipped, err := appdriver.OutsideWidth(s, controls, width)
	if err != nil {
		t.Fatalf("page controls: %v", err)
	}
	return clipped
}

// Run walks the sizes; seen gets each picture's name and the controls outside the window in it.
func (a SizeSweep) Run(t testing.TB, s appdriver.Screen, seen func(name string, clipped []string)) {
	t.Helper()
	for _, size := range a.Sizes {
		width, height, err := appdriver.SetViewport(s, size[0], size[1])
		appdriver.Check(t, err)
		for _, page := range a.Pages {
			a.Shell.OpenPage(s, page)
			appdriver.Check(t, a.Shell.ScrollPage(s, width, height, -a.Reach))
			name := fmt.Sprintf("%dx%d-hub-%s", width, height, page)
			a.Shell.Capture(s, name)
			seen(name, outsideWidth(t, s, page, width))
			appdriver.Check(t, a.Shell.ScrollPage(s, width, height, a.Reach))
			bottom := fmt.Sprintf("%dx%d-hub-%s-bottom", width, height, page)
			a.Shell.Capture(s, bottom)
			seen(bottom, outsideWidth(t, s, page, width))
		}
	}
}
