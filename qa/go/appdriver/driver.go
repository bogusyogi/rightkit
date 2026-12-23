// Package appdriver is a journey's driver over one app launched with its owner door: reads, presses, typing, waits, the
// health and stop checks, and the first-run legal gate. It runs no page script. Every selector and word comes from the
// caller.
//
// Page text is kept out of wait errors unless the caller asks for it (PageTextInErrors), so a wait that fails while a
// secret is on screen does not print it.
package appdriver

import (
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Must names the step in its error; nil stays nil.
func Must(what string, err error) error {
	if err != nil {
		return fmt.Errorf("%s: %w", what, err)
	}
	return nil
}

// WaitUntil polls probe every 120 ms until it reports done. At the deadline, an error with what and the last probe
// error. A probe that errors is retried.
func WaitUntil(what string, timeout time.Duration, probe func() (bool, error)) error {
	last := "no reading"
	_, ok := e2e.PollUntil(time.Now().Add(timeout), 120*time.Millisecond, func() (struct{}, bool) {
		done, err := probe()
		if err != nil {
			last = err.Error()
			return struct{}{}, false
		}
		return struct{}{}, done
	})
	if !ok {
		return fmt.Errorf("%s: timed out after %s; last: %s", what, timeout, last)
	}
	return nil
}

// LegalGate is the controls of the first-run legal gate, as CSS selectors.
type LegalGate struct {
	// Gate is the gate itself; it leaves the page once agreed.
	Gate  string
	Agree string
	// Eligibility is the choice to take.
	Eligibility string
	Checkbox    string
}

// Driver is a running app and how long its window gets to answer. The app's own methods are promoted.
type Driver struct {
	*owner.App
	timeout  time.Duration
	pageText bool
}

// Launch starts spec under guards (owner.DefaultGuards). Stop it with StopChecked and `defer d.QuitIfRunning()`.
func Launch(spec owner.OwnerLaunch, tracker *owner.Tracker, guards owner.Guards, uiTimeout time.Duration) (*Driver, error) {
	app, err := owner.Launch(spec, tracker, guards)
	if err != nil {
		return nil, fmt.Errorf("launch the app: %w", err)
	}
	return &Driver{App: app, timeout: uiTimeout}, nil
}

// PageTextInErrors adds the tail of the page text to a failed wait. Only for a journey with no secret on screen.
func (d *Driver) PageTextInErrors() *Driver {
	d.pageText = true
	return d
}

// UITimeout is how long the window gets to answer.
func (d *Driver) UITimeout() time.Duration { return d.timeout }

// PageText is the text of the page.
func (d *Driver) PageText() string {
	reply, err := d.Dom(owner.Css("body"), false, "")
	if err != nil {
		return "<page unreadable: " + err.Error() + ">"
	}
	if len(reply.Matches) == 0 {
		return ""
	}
	return reply.Matches[0].Text
}

// Count is the number of elements at css.
func (d *Driver) Count(css string) (uint64, error) {
	locator := owner.Css(css)
	reply, err := d.Dom(locator, false, "")
	if err != nil {
		return 0, fmt.Errorf("read %s: %w", locator.Describe(), err)
	}
	return reply.Count, nil
}

// TextOf is the text of the first element at css. The caller decides what it does with it; it is never printed here.
func (d *Driver) TextOf(css string) (string, error) {
	locator := owner.Css(css)
	reply, err := d.Dom(locator, false, "")
	if err != nil {
		return "", fmt.Errorf("read %s: %w", locator.Describe(), err)
	}
	if len(reply.Matches) == 0 {
		return "", fmt.Errorf("%s is not on the page", locator.Describe())
	}
	return reply.Matches[0].Text, nil
}

// Press clicks the element at css.
func (d *Driver) Press(css string) error {
	locator := owner.Css(css)
	return Must("click "+locator.Describe(), d.Click(locator, owner.DefaultClickOpts(), ""))
}

// TypeInto types text into the control at css, after a click gives it focus.
func (d *Driver) TypeInto(css, text string) error {
	if err := d.Press(css); err != nil {
		return err
	}
	return Must("type into "+css, d.TypeText(text, ""))
}

// ChooseOption chooses label in the native select at css: the select takes focus from a click and the label is typed, so
// the browser selects the matching option. The option the select then holds is read back and must be label.
func (d *Driver) ChooseOption(css, label string) error {
	if err := d.TypeInto(css, label); err != nil {
		return err
	}
	held, err := d.TextOf(css + " option:checked")
	if err != nil {
		return err
	}
	if held = strings.TrimSpace(held); held != label {
		return fmt.Errorf("%s holds `%s`, not `%s`", css, held, label)
	}
	return nil
}

// GoTo presses a navigation control and waits for its screen.
func (d *Driver) GoTo(nav, screen string) error {
	if err := d.Press(nav); err != nil {
		return err
	}
	return d.WaitPresent(screen)
}

// WaitUI waits for spec within the driver's timeout.
func (d *Driver) WaitUI(spec owner.WaitSpec) error {
	_, err := d.WaitFor(spec.WithTimeout(d.timeout), "")
	if err != nil && d.pageText {
		return fmt.Errorf("%w; page text: %s", err, owner.Tail(d.PageText(), 600))
	}
	return err
}

// WaitState waits for the element at css to reach state.
func (d *Driver) WaitState(css string, state owner.WaitState) error {
	return d.WaitUI(owner.NewWaitSpec(owner.Css(css), state))
}

// WaitPresent waits for the element at css.
func (d *Driver) WaitPresent(css string) error { return d.WaitState(css, owner.StatePresent) }

// WaitText waits for text in the element at css.
func (d *Driver) WaitText(css string) error { return d.WaitUI(owner.WaitTextNonEmpty(owner.Css(css))) }

func (d *Driver) isChecked(css string) (bool, error) {
	locator := owner.Css(css)
	found, err := d.DomOne(locator, "")
	if err != nil {
		return false, fmt.Errorf("read %s: %w", locator.Describe(), err)
	}
	return found.State.Checked != nil && *found.State.Checked, nil
}

// AcceptLegalGate chooses the eligibility basis, ticks the agreement and agrees; it returns once the gate has closed.
func (d *Driver) AcceptLegalGate(legal LegalGate) error {
	if err := d.WaitPresent(legal.Agree); err != nil {
		return err
	}
	for _, css := range []string{legal.Eligibility, legal.Checkbox} {
		for attempt := 0; attempt < 5; attempt++ {
			checked, err := d.isChecked(css)
			if err != nil {
				return err
			}
			if checked {
				break
			}
			if err := d.Press(css); err != nil {
				return err
			}
		}
		if err := d.WaitState(css, owner.StateChecked); err != nil {
			return err
		}
	}
	if err := d.WaitState(legal.Agree, owner.StateEnabled); err != nil {
		return err
	}
	if err := d.Press(legal.Agree); err != nil {
		return err
	}
	return WaitUntil("the legal gate to close", d.timeout, func() (bool, error) {
		count, err := d.Count(legal.Gate)
		return count == 0, err
	})
}

// AcceptLegalGateIfShown accepts the gate when it is on the page now, then presses setup's finish step.
func (d *Driver) AcceptLegalGateIfShown(legal LegalGate, finish string) error {
	count, err := d.Count(legal.Gate)
	if err != nil || count == 0 {
		return err
	}
	if err := d.AcceptLegalGate(legal); err != nil {
		return err
	}
	if err := d.WaitPresent(finish); err != nil {
		return err
	}
	return d.Press(finish)
}

// EnterMainView is the first-run path: it waits for the gate or the main view, passes the gate and setup's finish step
// if the gate is shown, then waits for main.
func (d *Driver) EnterMainView(legal LegalGate, finish, main string) error {
	either := []owner.Locator{owner.Css(legal.Agree), owner.Css(main)}
	if err := d.WaitUI(owner.WaitAnyOf(either, owner.StatePresent)); err != nil {
		return err
	}
	if err := d.AcceptLegalGateIfShown(legal, finish); err != nil {
		return err
	}
	return d.WaitPresent(main)
}

// AssertHealthy checks that the owner door answers in an owner session and for the app that was launched.
func (d *Driver) AssertHealthy() error {
	health, err := d.Health("")
	if err != nil {
		return fmt.Errorf("owner door health: %w", err)
	}
	return healthy(health, d.Spec().App)
}

func healthy(health owner.Health, app string) error {
	if !health.OwnerSession {
		return errors.New("the owner door did not report an owner session")
	}
	if health.App != app {
		return fmt.Errorf("the owner door answers for `%s`, not `%s`", health.App, app)
	}
	return nil
}

// StopChecked quits the app and fails unless its process is gone and its endpoint closed.
func (d *Driver) StopChecked() error {
	report, err := d.Quit()
	if err != nil {
		return fmt.Errorf("stop the app: %w", err)
	}
	return stopped(report)
}

func stopped(report owner.QuitReport) error {
	if !report.ProcessGone || !report.EndpointClosed {
		return fmt.Errorf("app pid %d not fully stopped (process_gone=%t, endpoint_closed=%t)",
			report.PID, report.ProcessGone, report.EndpointClosed)
	}
	return nil
}
