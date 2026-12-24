package appdriver

import (
	"cmp"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// StateMark is one state of a page and what shows it: Text in the page text, or else an element at
// Selector whose trimmed text Match accepts (any element when Match is nil).
type StateMark struct {
	State    string
	Text     string
	Selector string
	Match    func(string) bool
}

// ReadState is the state of the first mark that shows; found is false when none does. The page text and
// the elements of a selector are read once each, when a mark first needs them.
func ReadState(s Doer, read ReadText, marks []StateMark) (state string, found bool, err error) {
	var body *string
	matches := map[string][]owner.DomMatch{}
	for _, mark := range marks {
		shown := false
		switch {
		case mark.Text != "":
			if body == nil {
				text, err := read(s)
				if err != nil {
					return "", false, err
				}
				body = &text
			}
			shown = liveapp.HasText(*body, mark.Text)
		case mark.Match == nil:
			count, err := Count(s, mark.Selector)
			if err != nil {
				return "", false, err
			}
			shown = count > 0
		default:
			elements, ok := matches[mark.Selector]
			if !ok {
				if elements, err = All(s, mark.Selector); err != nil {
					return "", false, err
				}
				matches[mark.Selector] = elements
			}
			shown = slices.ContainsFunc(elements, func(element owner.DomMatch) bool {
				return mark.Match(strings.TrimSpace(element.Text))
			})
		}
		if shown {
			return mark.State, true, nil
		}
	}
	return "", false, nil
}

// LabelRule reads a state from a control's accessible label: one that starts with Prefix, or one that
// reads "<Head>: <words>". The state is Value, or with no Value the letters of the words ("loading"
// without any).
type LabelRule struct{ Prefix, Head, Value string }

func letters(text string) string {
	return strings.ToLower(strings.Map(func(r rune) rune {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') {
			return r
		}
		return -1
	}, text))
}

// LabelSlug names the states the labels of controls tell, one part for each group of rules that a label
// matched, the last such label winning; "na" when none did.
func LabelSlug(controls []Control, groups ...[]LabelRule) string {
	states := make([]string, len(groups))
	for _, control := range controls {
		head, tail, found := strings.Cut(control.Aria, ":")
	label:
		for i, rules := range groups {
			for _, rule := range rules {
				if (rule.Prefix != "" && strings.HasPrefix(control.Aria, rule.Prefix)) || (rule.Head != "" && found && head == rule.Head) {
					states[i] = cmp.Or(rule.Value, letters(tail), "loading")
					break label
				}
			}
		}
	}
	states = slices.DeleteFunc(states, func(state string) bool { return state == "" })
	return cmp.Or(strings.Join(states, "-"), "na")
}

// Choice is a group of options of which one is chosen, such as a radio group of a settings page.
type Choice struct {
	// What names what the group picks, in notes and failures.
	What    string
	Options []string
	Locate  func(option string) owner.Locator
	// Open brings the group on screen.
	Open   func()
	Within time.Duration
	Note   func(string)
}

func (c Choice) chosen(s Doer) string {
	for _, option := range c.Options {
		if IsChosen(s, c.Locate(option)) {
			return option
		}
	}
	return ""
}

func (c Choice) choose(t owner.TB, s Doer, option string) {
	t.Helper()
	Check(t, Click(s, c.Locate(option)))
	liveapp.WaitUntil(t, "the "+c.What+" reads "+option, c.Within, func() (struct{}, bool, error) {
		return struct{}{}, c.chosen(s) == option, nil
	})
}

// With runs run while option is chosen and then chooses the earlier one again. A run that fails the
// test does not come back here.
func (c Choice) With(t owner.TB, s Doer, option string, run func()) {
	t.Helper()
	c.Open()
	original := c.chosen(s)
	c.Note(c.What + " was \"" + original + "\"")
	if original != option {
		c.choose(t, s, option)
	}
	run()
	if original != "" && original != option {
		c.Open()
		c.choose(t, s, original)
	}
}
