package owner

// Keyboard focus and accessible names (owner.rs is_focused, tab_to, walk_focus; a11y.rs unnamed_controls;
// app_driver.rs assert_controls_named).

import "strings"

// namedRoles are the ARIA roles a person must be able to name when a screen reader reaches them.
var namedRoles = []string{"button", "textbox", "checkbox", "combobox", "link", "switch"}

// IsFocused reports whether the element at css holds keyboard focus.
func (o *OwnerApp) IsFocused(css, window string) (bool, error) {
	reply, err := o.Dom(Css(css+":focus"), false, window)
	if err != nil {
		return false, err
	}
	return reply.Count > 0, nil
}

// TabTo presses Tab until css holds keyboard focus, within stops presses.
func (o *OwnerApp) TabTo(css string, stops int, window string) error {
	reached, err := walkFocus(stops,
		func() (bool, error) { return o.IsFocused(css, window) },
		func() error { return o.Key("Tab", window) })
	if err != nil {
		return err
	}
	if !reached {
		return errf("keyboard focus never reached %s in %d Tab presses", css, stops)
	}
	return nil
}

func walkFocus(stops int, focused func() (bool, error), tab func() error) (bool, error) {
	for i := 0; i < stops; i++ {
		at, err := focused()
		if err != nil || at {
			return at, err
		}
		if err := tab(); err != nil {
			return false, err
		}
	}
	return focused()
}

// AssertControlsNamed fails when a control on screen has no accessible name. A truncated tree fails: its names were not
// all read. place names the screen in the error.
func (o *OwnerApp) AssertControlsNamed(place string) error {
	tree, err := o.Ax("", "")
	if err != nil {
		return errf("read the accessibility tree: %v", err)
	}
	return controlsNamed(place, tree.Nodes, tree.Truncated)
}

func controlsNamed(place string, nodes []any, truncated bool) error {
	if truncated {
		return errf("the accessibility tree was truncated, so the names were not fully read")
	}
	var unnamed []string
	for _, role := range namedRoles {
		for _, node := range nodes {
			fields, _ := node.(map[string]any)
			is, _ := fields["role"].(string)
			name, _ := fields["name"].(string)
			if strings.EqualFold(is, role) && len(strings.Fields(name)) == 0 {
				unnamed = append(unnamed, role)
			}
		}
	}
	if len(unnamed) == 0 {
		return nil
	}
	return errf("%d control(s) in %s have no accessible name; roles: %s", len(unnamed), place, strings.Join(unnamed, ", "))
}
