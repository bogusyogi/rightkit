package rightctl

import "testing"

func TestAnOptionIsTypedWithoutASpaceOnAMac(t *testing.T) {
	for _, c := range []struct{ label, system, want string }{
		{"Newest first", "darwin", "Newest"},
		{"Newest first", "windows", "Newest first"},
		{"Oldest", "darwin", "Oldest"},
	} {
		if got := optionKeys(c.label, c.system); got != c.want {
			t.Errorf("%s on %s: %q, want %q", c.label, c.system, got, c.want)
		}
	}
}
