package dictation

import (
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

type sessionPage struct {
	s      appdriver.Doer
	within time.Duration
}

// PageOf is the window of a session as the history rows are read in it; within bounds a wait for an
// element.
func PageOf(s appdriver.Doer, within time.Duration) Page { return sessionPage{s, within} }

func (p sessionPage) All(css string) ([]owner.DomMatch, error) { return appdriver.All(p.s, css) }

func (p sessionPage) Present(css string) error {
	_, err := appdriver.WaitAny(p.s, []owner.Locator{owner.Css(css)}, p.within)
	return err
}

func (p sessionPage) Tap(css string) error { return appdriver.Click(p.s, owner.Css(css)) }

func (p sessionPage) Click(x, y float64) error {
	_, err := p.s.Do("click", map[string]any{"x": x, "y": y})
	return err
}

func (p sessionPage) BodyText() (string, error) { return appdriver.RawBodyText(p.s) }
