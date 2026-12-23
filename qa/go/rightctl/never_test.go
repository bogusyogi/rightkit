package rightctl

import "testing"

func TestAnOrderThatNamesSomethingForbiddenIsNotSent(t *testing.T) {
	// The program does not exist: an order that got past the check would fail with another error.
	s := &Session{t: t, config: Config{App: "app", RightCtl: "no-such-program", Never: []string{"rotate_history_key"}}}
	const refusal = `not sent: a journey may never use "rotate_history_key"`
	for name, send := range map[string]func() error{
		"a selector": func() error {
			_, err := s.Do("click", map[string]any{"selector": "[data-setting='rotate-history-key'] button"})
			return err
		},
		"a text deep in a batch": func() error {
			_, err := s.Do("batch", map[string]any{"steps": []any{map[string]any{"text": "Rotate History Key"}}})
			return err
		},
		"a product command": func() error { _, err := s.Command("call", "rotate_history_key"); return err },
	} {
		if err := send(); err == nil || err.Error() != refusal {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, err := s.Do("click", map[string]any{"selector": "#history"}); err == nil || err.Error() == refusal {
		t.Errorf("an allowed order was refused: %v", err)
	}
	if err := (Config{Never: []string{"Save & rotate"}}).refuseNever(map[string]any{"text": "Save & rotate\nnow"}); err == nil {
		t.Error("a text that JSON writes with escapes got past")
	}
	if err := (Config{Never: []string{"--"}}).refuseNever("x"); err == nil {
		t.Error("an empty name was accepted")
	}
}
