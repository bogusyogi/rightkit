package clipboard

import "testing"

func TestTheTypesThatMacOSNames(t *testing.T) {
	for info, want := range map[string]string{
		"\n": "",
		"«class utf8», 5, «class ut16», 12, string, 5, Unicode text, 10\n": "",
		"«class HTML», 90, «class RTF », 40, «class utf8», 5\n":            "",
		"«class furl», 20, «class utf8», 5, string, 5\n":                   "a file",
		"TIFF picture, 1000, «class PNGf», 500\n":                          "a picture",
		"«class abcd», 8\n": "something that is not text",
	} {
		if got := unsaved(kindsOf(info)); got != want {
			t.Errorf("%q: %q, want %q", info, got, want)
		}
	}
}
