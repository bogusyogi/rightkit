// Package theme_test drives the built rightkit-theme on brand files made for each case.
package theme_test

import (
	"encoding/json"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

func generate(t *testing.T, brand string) programs.Out {
	t.Helper()
	path := filepath.Join(t.TempDir(), "brand.json")
	if err := os.WriteFile(path, []byte(brand), 0o600); err != nil {
		t.Fatal(err)
	}
	return programs.Run(t, exec.Command(programs.Path(t, "rightkit-theme"), "generate", "--json", path))
}

type token struct {
	Type  string `json:"$type"`
	Value string `json:"$value"`
}

// contrast is the WCAG 2 ratio of two #RRGGBB colours, worked out here and not by the program.
func contrast(t *testing.T, a, b string) float64 {
	t.Helper()
	light := func(hex string) float64 {
		n, err := strconv.ParseUint(strings.TrimPrefix(hex, "#"), 16, 32)
		if err != nil || len(hex) != 7 {
			t.Fatalf("%q is not #RRGGBB", hex)
		}
		sum := 0.0
		for i, weight := range []float64{0.2126, 0.7152, 0.0722} {
			c := float64(n>>(16-8*i)&0xFF) / 255
			if c <= 0.04045 {
				c /= 12.92
			} else {
				c = math.Pow((c+0.055)/1.055, 2.4)
			}
			sum += weight * c
		}
		return sum
	}
	x, y := light(a), light(b)
	return (max(x, y) + 0.05) / (min(x, y) + 0.05)
}

func TestAMalformedOrUnsafeBrandIsRefused(t *testing.T) {
	for _, brand := range []string{
		"not json",
		"[]",
		`{"name": "   ", "colors": {"brand": "#112233"}}`,
		`{"name": "App"}`,
		`{"name": "App", "colors": {}}`,
		`{"name": "App", "colors": {"brand": "#112233", "accent": "#445566"}}`,
		`{"name": "App", "colors": {"brand": "blue"}}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "dark": {"bad-key": "#FFFFFF"}}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "tokens": {"sepia": {"chrome": "#FFFFFF"}}}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "tokens": {"light": {"nonexistent": "#FFFFFF"}}}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "tokens": {"light": {"chrome": "red"}}}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "wordmark": 42}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "wordmarkFont": "Inter; color: red"}`,
		`{"name": "App", "colors": {"brand": "#112233"}, "wordmarkFont": "Inter { }"}`,
	} {
		if got := generate(t, brand); got.Code != 1 || got.Stdout != "" || got.Stderr == "" {
			t.Errorf("%s: exit %d, printed %q, said %q", brand, got.Code, got.Stdout, got.Stderr)
		}
	}
}

func TestTheDarkAccentIsReadableAndNotTheLightHover(t *testing.T) {
	brand := `{
		"name": "ExampleRight",
		"colors": {"brand": "#1A2B6D", "brand-action-hover": "#101B44"},
		"tokens": {"light": {"success-soft": "rgba(30, 127, 60, 0.2)"}, "dark": {"plane": "#141416"}},
		"wordmarkFont": "Instrument Sans"
	}`
	got := generate(t, brand)
	if got.Code != 0 {
		t.Fatalf("exit %d, %s", got.Code, got.Stderr)
	}
	if again := generate(t, brand); again.Stdout != got.Stdout {
		t.Error("two runs on one brand differ")
	}
	if !strings.HasSuffix(got.Stdout, "}\n") {
		t.Error("the document does not end in a newline")
	}
	var doc struct {
		Light, Dark  map[string]token
		Motion       map[string]json.RawMessage // the group has a $type of its own beside its tokens
		WordmarkFont token
	}
	if err := json.Unmarshal([]byte(got.Stdout), &doc); err != nil {
		t.Fatal(err)
	}
	var step token
	if err := json.Unmarshal(doc.Motion["dur-1"], &step); err != nil {
		t.Fatal(err)
	}
	if ratio := contrast(t, doc.Dark["brand-action"].Value, doc.Dark["elevated"].Value); ratio < 4.5 {
		t.Errorf("the dark accent %s has contrast %.2f on %s, want 4.5", doc.Dark["brand-action"].Value, ratio, doc.Dark["elevated"].Value)
	}
	for _, name := range []string{"brand-soft", "brand-border"} {
		if doc.Dark[name].Value == "" {
			t.Errorf("dark has no %s", name)
		}
	}
	if hover, ok := doc.Dark["brand-action-hover"]; ok {
		t.Errorf("dark has the hover colour %s, which the brand gave for light only", hover.Value)
	}
	for what, pair := range map[string][2]string{
		"light success-soft": {doc.Light["success-soft"].Value, "rgba(30, 127, 60, 0.2)"},
		"dark plane":         {doc.Dark["plane"].Value, "#141416"},
		"light brand-mark":   {doc.Light["brand-mark"].Value, "#1A2B6D"},
		"light accent":       {doc.Light["accent"].Value, doc.Light["brand-action"].Value},
		"font type":          {doc.WordmarkFont.Type, "fontFamily"},
		"font":               {doc.WordmarkFont.Value, "Instrument Sans"},
		"motion dur-1":       {step.Value, "120ms"},
	} {
		if pair[0] != pair[1] || pair[0] == "" {
			t.Errorf("%s is %q, want %q", what, pair[0], pair[1])
		}
	}
}

// A brand may choose an accent that is hard to read as text. The accent stays as chosen; only the text colours move.
func TestTextStaysReadableOnAnAccentTheBrandChose(t *testing.T) {
	got := generate(t, `{
		"name": "ExampleRight",
		"colors": {"brand": "#F5C542"},
		"dark": {"brand-action": "#1A2B6D"}
	}`)
	if got.Code != 0 {
		t.Fatalf("exit %d, %s", got.Code, got.Stderr)
	}
	var doc struct{ Light, Dark map[string]token }
	if err := json.Unmarshal([]byte(got.Stdout), &doc); err != nil {
		t.Fatal(err)
	}
	for mode, c := range map[string]struct {
		colours map[string]token
		accent  string
	}{"light": {doc.Light, "#F5C542"}, "dark": {doc.Dark, "#1A2B6D"}} {
		if action := c.colours["brand-action"].Value; !strings.EqualFold(action, c.accent) {
			t.Errorf("%s accent is %s, want the brand's %s", mode, action, c.accent)
		}
		for _, pair := range [][2]string{{"brand-ink", "plane"}, {"brand-ink", "elevated"}, {"accent-ink", "brand-action"}} {
			text, on := c.colours[pair[0]].Value, c.colours[pair[1]].Value
			if ratio := contrast(t, text, on); ratio < 4.5 {
				t.Errorf("%s %s %s on %s %s has contrast %.2f, want 4.5", mode, pair[0], text, pair[1], on, ratio)
			}
		}
	}
}
