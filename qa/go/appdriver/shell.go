package appdriver

// The frame of a @rightkit/react-shell app: its sidebar pages, its command palette, its two themes and the pointer
// orders that leave the page drawn. The app names its pages, the element that shows it is drawn and its commands.

import (
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// Screen is a session that also clicks, waits for elements and takes pictures; a *rightctl.Session is one.
type Screen interface {
	Page
	Click(selector string)
	Wait(selector, state string, limit time.Duration)
	Screenshot(name string)
}

const (
	paletteRoot    = ".rk-palette"
	paletteInput   = ".rk-palette input"
	paletteTrigger = "button.rk-search--trigger"
	// The content column of the shell, as parts of the window: where a scroll of the page is sent.
	contentAcross, contentDown = 0.62, 0.55
)

// NavSelector is the sidebar entry of the page id.
func NavSelector(id string) string { return ".rk-nav [data-nav-id=" + id + "]" }

// NavEntry is NavSelector as a locator.
func NavEntry(id string) owner.Locator { return owner.Css(NavSelector(id)) }

// Shell drives the shell of one app.
type Shell struct {
	// Ready is present once the shell is drawn.
	Ready string
	// Within bounds a wait for an element.
	Within time.Duration
}

// Settle waits until the shell is drawn, with the animations of a hidden window finished.
func (sh Shell) Settle(s Screen) { Settle(s, sh.Ready, sh.Within) }

// OpenPage opens the page id from the sidebar; the page carries data-page=id.
func (sh Shell) OpenPage(s Screen, id string) {
	s.Click(NavSelector(id))
	s.Wait("[data-page="+id+"]", "present", sh.Within)
	sh.Settle(s)
}

// ThemeOptions is what a journey wants to see of a theme change.
type ThemeOptions struct {
	// PaletteShot, when set, names a picture of the palette while it shows the theme command.
	PaletteShot string
}

// SetTheme chooses the light or the dark theme from the command palette.
func (sh Shell) SetTheme(s Screen, choice string, options ThemeOptions) error {
	label := "Light"
	if choice == "dark" {
		label = "Dark"
	}
	err := RunPaletteCommand(s, PaletteCommand{
		Chord:     rightctl.Chord("k"),
		Input:     paletteInput,
		Query:     "Appearance: " + label,
		Selected:  `[data-command="theme:` + choice + `"][aria-selected=true]`,
		Palette:   paletteRoot,
		Target:    "html",
		Attribute: "data-theme",
		Value:     choice,
	}, sh.Within, func() error {
		if options.PaletteShot != "" {
			s.Screenshot(options.PaletteShot)
		}
		return nil
	})
	if err != nil {
		return err
	}
	sh.Settle(s)
	return nil
}

// RunCommand opens the palette from its trigger, types query and chooses the command id.
func (sh Shell) RunCommand(s Doer, id, query string, within time.Duration) error {
	if err := Click(s, owner.Css(paletteTrigger)); err != nil {
		return err
	}
	return ActivatePaletteCommand(s, paletteInput, query, "[data-command='"+id+"'][aria-selected=true]", paletteRoot, within)
}

// ScrollPage scrolls the page of a window of width by height by dy.
func (sh Shell) ScrollPage(s Screen, width, height uint32, dy float64) error {
	if err := Wheel(s, float64(width)*contentAcross, float64(height)*contentDown, dy); err != nil {
		return err
	}
	sh.Settle(s)
	return nil
}

// Park moves the pointer off the controls.
func (sh Shell) Park(s Screen, width, height uint32) error {
	if err := Park(s, width, height); err != nil {
		return err
	}
	sh.Settle(s)
	return nil
}

// HoverFirst moves the pointer over the first match of locator that has a box; false when none has.
func (sh Shell) HoverFirst(s Screen, locator owner.Locator) (bool, error) {
	found, err := HoverFirst(s, locator)
	if found {
		sh.Settle(s)
	}
	return found, err
}

// MoveTo moves the pointer to the point and waits for the page.
func (sh Shell) MoveTo(s Screen, x, y float64) error {
	if _, err := s.Do("move", map[string]any{"x": x, "y": y}); err != nil {
		return err
	}
	sh.Settle(s)
	return nil
}

// HoverMatch moves the pointer over found and waits for the page; false when it has no box.
func (sh Shell) HoverMatch(s Screen, found owner.DomMatch) (bool, error) {
	x, y, ok := found.Center()
	if !ok {
		return false, nil
	}
	return true, sh.MoveTo(s, x, y)
}

// Capture takes a picture of the drawn page.
func (sh Shell) Capture(s Screen, name string) {
	sh.Settle(s)
	s.Screenshot(name)
}
