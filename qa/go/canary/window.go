package canary

// What the window read can see, as the page probe answers it (rightkit-control page_probe.js): every element's text, up
// to 64 attributes of 2,048 characters each, and the value of a field, up to 65,536; and up to 500 accessibility nodes
// with names of 120. It masks password fields, one-time-code fields and anything under [data-rk-secret]: their text and
// value are never answered, so no search here covers them.

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"unicode/utf16"
)

const (
	// The probe clips these silently, so a read that reaches one counts as cut.
	maxAttributes = 64
	maxAttribute  = 2048
	maxValue      = 65536
	maxNodes      = 500
	// attempts is how often a window that changed while it was read is read again.
	attempts = 3
)

// Page is the one order of a tester session the window read needs; *rightctl.Session is one.
type Page interface {
	Do(method string, params map[string]any) (json.RawMessage, error)
}

type element struct {
	Tag       string            `json:"tag"`
	Text      string            `json:"text"`
	Truncated bool              `json:"truncated"`
	Attrs     map[string]string `json:"attrs"`
	State     struct {
		Value *string `json:"value"`
	} `json:"state"`
}

var errChanged = errors.New("the window changed while it was read, so it was not fully read")

// encoded is value as JSON text, without the HTML escapes that would hide a canary holding <, > or &.
func encoded(value any) (string, error) {
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(value); err != nil {
		return "", err
	}
	return out.String(), nil
}

// dom is every match of css that the probe answers, and how many there are.
func dom(page Page, css string) ([]element, int, error) {
	answer, err := page.Do("dom", map[string]any{"selector": css, "all": true})
	if err != nil {
		return nil, 0, fmt.Errorf("read the window: %w", err)
	}
	var reply struct {
		Count   *int       `json:"count"`
		Matches *[]element `json:"matches"`
	}
	if err := json.Unmarshal(answer, &reply); err != nil || reply.Count == nil || reply.Matches == nil {
		return nil, 0, errors.New("read the window: the answer names no count and matches")
	}
	return *reply.Matches, *reply.Count, nil
}

// subtree is the one element css names and everything under it. The probe answers a limited number of elements at a
// time, so a subtree that does not fit is read child by child.
func subtree(page Page, css string) ([]element, error) {
	matches, total, err := dom(page, css+", "+css+" *")
	if err != nil {
		return nil, err
	}
	if total == 0 {
		return nil, errChanged
	}
	if len(matches) == total {
		return matches, nil
	}
	self, count, err := dom(page, css)
	if err != nil {
		return nil, err
	}
	if count != 1 || len(self) != 1 {
		return nil, errChanged
	}
	_, children, err := dom(page, css+" > *")
	if err != nil {
		return nil, err
	}
	for child := 1; child <= children; child++ {
		under, err := subtree(page, fmt.Sprintf("%s > :nth-child(%d)", css, child))
		if err != nil {
			return nil, err
		}
		self = append(self, under...)
	}
	return self, nil
}

// every is every element of the page, or an error.
func every(page Page) ([]element, error) {
	var last error
	for try := 0; try < attempts; try++ {
		_, before, err := dom(page, "*")
		if err != nil {
			return nil, err
		}
		all, err := subtree(page, ":root")
		if errors.Is(err, errChanged) {
			last = err
			continue
		}
		if err != nil {
			return nil, err
		}
		_, after, err := dom(page, "*")
		if err != nil {
			return nil, err
		}
		if before == after && len(all) == after {
			return all, nil
		}
		last = fmt.Errorf("the window read is incomplete: %d of %d elements came back", len(all), after)
	}
	return nil, last
}

func length(s string) int { return len(utf16.Encode([]rune(s))) }

// values is the text, attributes and value of each element, and how many fields the probe masked. A read that was cut,
// or that holds masked content other than a field, is an error.
func values(all []element) ([]string, int, error) {
	out := make([]string, 0, len(all)*3)
	masked := 0
	for _, found := range all {
		if found.Truncated {
			return nil, 0, errors.New("an element's text was truncated, so the window was not fully read")
		}
		if len(found.Attrs) >= maxAttributes {
			return nil, 0, errors.New("an element has as many attributes as are read, so some may be unread")
		}
		for _, value := range found.Attrs {
			if length(value) >= maxAttribute {
				return nil, 0, errors.New("an attribute was cut, so the window was not fully read")
			}
		}
		field := found.Tag == "input" || found.Tag == "textarea"
		autocomplete := found.Attrs["autocomplete"]
		if _, marked := found.Attrs["data-rk-secret"]; marked {
			if !field {
				return nil, 0, errors.New("the window holds content the read masks, so it was not fully read")
			}
			masked++
		} else if field && (strings.EqualFold(found.Attrs["type"], "password") ||
			strings.Contains(autocomplete, "password") || autocomplete == "one-time-code") {
			masked++
		}
		attrs, err := encoded(found.Attrs)
		if err != nil {
			return nil, 0, errors.New("an element's attributes could not be read back")
		}
		out = append(out, found.Text, attrs)
		if found.State.Value != nil {
			if length(*found.State.Value) >= maxValue {
				return nil, 0, errors.New("a field's value was cut, so the window was not fully read")
			}
			out = append(out, *found.State.Value)
		}
	}
	return out, masked, nil
}

// WindowClean reads the window three ways (page text, every element's text, attributes and value, and the
// accessibility tree) and searches each for every canary. masked is the number of fields whose text and value the probe
// did not answer: they were not searched, and the caller reports that.
func WindowClean(page Page, canaries []*Canary) (masked int, err error) {
	body, count, err := dom(page, "body")
	if err != nil {
		return 0, err
	}
	if count != 1 || len(body) != 1 || body[0].Truncated {
		return 0, errors.New("the page text was not read whole")
	}
	if AnyIn(canaries, body[0].Text) {
		return 0, errors.New("a secret is in the window text")
	}
	all, err := every(page)
	if err != nil {
		return 0, err
	}
	read, masked, err := values(all)
	if err != nil {
		return 0, err
	}
	for _, value := range read {
		if AnyIn(canaries, value) {
			return 0, errors.New("a secret is in the window: an element's text, attribute or value")
		}
	}
	answer, err := page.Do("ax", nil)
	if err != nil {
		return 0, fmt.Errorf("read the accessibility tree: %w", err)
	}
	// A name the probe cut at 120 characters comes from text or an attribute, which the reads above hold whole.
	var tree struct {
		Nodes *[]struct {
			Role string `json:"role"`
			Name string `json:"name"`
		} `json:"nodes"`
		Truncated bool `json:"truncated"`
	}
	if err := json.Unmarshal(answer, &tree); err != nil || tree.Nodes == nil || len(*tree.Nodes) == 0 {
		return 0, errors.New("the accessibility tree could not be read back")
	}
	if tree.Truncated || len(*tree.Nodes) >= maxNodes {
		return 0, errors.New("the accessibility tree was truncated, so it was not fully read")
	}
	for _, node := range *tree.Nodes {
		if AnyIn(canaries, node.Role+" "+node.Name) {
			return 0, errors.New("a secret is in the accessibility tree")
		}
	}
	return masked, nil
}
