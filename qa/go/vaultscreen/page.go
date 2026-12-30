package vaultscreen

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// Page is the one order of a tester session these reads need; *rightctl.Session is one.
type Page interface {
	Do(method string, params map[string]any) (json.RawMessage, error)
}

// namedRoles are the ARIA roles a person must be able to name when a screen reader reaches them.
var namedRoles = []string{"button", "textbox", "checkbox", "combobox", "link", "switch"}

// axLimit is how many nodes the page probe answers at most. It does not say when it cut the list, so a list this long
// counts as cut.
const axLimit = 500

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

type found struct {
	count   uint64
	texts   []string
	focused bool
}

func read(page Page, css string) (found, error) {
	answer, err := page.Do("dom", map[string]any{"selector": css})
	if err != nil {
		return found{}, fmt.Errorf("read %s: %w", css, err)
	}
	var reply struct {
		Count   *uint64 `json:"count"`
		Matches *[]struct {
			Text      string `json:"text"`
			Truncated bool   `json:"truncated"`
			State     struct {
				Focused bool `json:"focused"`
			} `json:"state"`
		} `json:"matches"`
	}
	if err := json.Unmarshal(answer, &reply); err != nil || reply.Count == nil || reply.Matches == nil {
		return found{}, fmt.Errorf("read %s: the answer names no count and matches", css)
	}
	out := found{count: *reply.Count}
	for _, m := range *reply.Matches {
		if m.Truncated {
			return found{}, fmt.Errorf("read %s: the text was truncated", css)
		}
		out.texts = append(out.texts, m.Text)
		out.focused = out.focused || m.State.Focused
	}
	return out, nil
}

// Count is the number of elements at css, however many there are.
func Count(page Page, css string) (uint64, error) {
	got, err := read(page, css)
	return got.count, err
}

// TextOf is the text of the first element at css. The caller decides what it does with it; it is never printed here.
func TextOf(page Page, css string) (string, error) {
	got, err := read(page, css)
	if err != nil {
		return "", err
	}
	if len(got.texts) == 0 {
		return "", fmt.Errorf("%s is not on the page", css)
	}
	return got.texts[0], nil
}

// typeKeys types a secret into whatever holds focus. The refusal's own words are dropped from the answer, so nothing this
// returns can hold the text.
func typeKeys(page Page, secret string) error {
	if _, err := page.Do("type", map[string]any{"text": secret}); err != nil {
		return errors.New("typing into the field was refused (the reason is withheld: it can repeat the typed text)")
	}
	return nil
}

// TypeSecret clicks the field at css and types secret into it. It never waits on the field's value: the window does not
// report the value of a password field. The caller waits on something the window shows, such as the button that the text
// enables.
func TypeSecret(s *rightctl.Session, css, secret string) error {
	s.Click(css)
	if err := typeKeys(s, secret); err != nil {
		return fmt.Errorf("%s: %w", css, err)
	}
	return nil
}

// TypeSecretWhole is TypeSecret, and returns once all of secret is in the field. Typed keys arrive one after another
// while a click acts at once, so a click right after typing can take the last keys elsewhere. The Tab behind them leaves
// the field only when they are in.
func TypeSecretWhole(s *rightctl.Session, css, secret string, limit time.Duration) error {
	if err := TypeSecret(s, css, secret); err != nil {
		return err
	}
	if err := Press(s, "Tab"); err != nil {
		return err
	}
	return WaitUntil("the typed field to be left", limit, func() (bool, error) {
		on, err := IsFocused(s, css)
		return !on, err
	})
}

// Press sends one key or chord, such as "Tab" or "cmd+a".
func Press(page Page, key string) error {
	if _, err := page.Do("key", map[string]any{"key": key}); err != nil {
		return fmt.Errorf("press %s: %w", key, err)
	}
	return nil
}

// IsFocused reports whether the element at css holds keyboard focus. The page says so itself: `:focus` matches nothing in
// a window that is not the front one, and a tester's window is hidden.
func IsFocused(page Page, css string) (bool, error) {
	at, err := read(page, css)
	return at.focused, err
}

// TabTo presses Tab until css holds keyboard focus, within stops presses.
func TabTo(page Page, css string, stops int) error {
	for i := 0; ; i++ {
		at, err := IsFocused(page, css)
		if err != nil || at {
			return err
		}
		if i >= stops {
			return fmt.Errorf("keyboard focus never reached %s in %d Tab presses", css, stops)
		}
		if err := Press(page, "Tab"); err != nil {
			return err
		}
	}
}

// AssertControlsNamed fails when a control on screen has no accessible name, or when the list of controls may have been
// cut. place names the screen in the error.
func AssertControlsNamed(page Page, place string) error {
	answer, err := page.Do("ax", nil)
	if err != nil {
		return fmt.Errorf("read the accessibility tree: %w", err)
	}
	var reply struct {
		Nodes *[]struct {
			Role string `json:"role"`
			Name string `json:"name"`
		} `json:"nodes"`
		Truncated bool `json:"truncated"`
	}
	if err := json.Unmarshal(answer, &reply); err != nil || reply.Nodes == nil {
		return errors.New("read the accessibility tree: the answer names no nodes")
	}
	if reply.Truncated || len(*reply.Nodes) >= axLimit {
		return errors.New("the accessibility tree was truncated, so the names were not fully read")
	}
	if len(*reply.Nodes) == 0 {
		return fmt.Errorf("the accessibility tree of %s is empty, so no name was checked", place)
	}
	var unnamed []string
	for _, role := range namedRoles {
		for _, node := range *reply.Nodes {
			if strings.EqualFold(node.Role, role) && len(strings.Fields(node.Name)) == 0 {
				unnamed = append(unnamed, role)
			}
		}
	}
	if len(unnamed) == 0 {
		return nil
	}
	return fmt.Errorf("%d control(s) in %s have no accessible name; roles: %s", len(unnamed), place, strings.Join(unnamed, ", "))
}
