package canary

import (
	"encoding/binary"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"unicode/utf16"
)

func TestCanariesDifferAreFoundAsUTF8AndUTF16LEAndNeverPrint(t *testing.T) {
	one, two := New("qa", "one"), New("qa", "one")
	if !strings.HasPrefix(one.Text(), "qa-one-") || one.Text() == two.Text() {
		t.Fatal("canaries are not distinct")
	}
	var wide []byte
	for _, u := range utf16.Encode([]rune(one.Text())) {
		wide = binary.LittleEndian.AppendUint16(wide, u)
	}
	if !one.FoundIn([]byte("x"+one.Text()+"y")) || !one.FoundIn(wide) || two.FoundIn(wide) {
		t.Fatal("the search is wrong")
	}
	printed := fmt.Sprint(one, *one, []*Canary{one}) + fmt.Sprintf("%v %+v %#v %s %q %x %d", one, *one, one, one, *one, one, *one)
	if strings.Contains(printed, one.Text()) || strings.Contains(printed, fmt.Sprintf("%x", one.Text())) {
		t.Fatal("a canary printed its value")
	}
}

func TestASurfacePassesOnlyWhenItWasSearchedAndIsClean(t *testing.T) {
	dir := t.TempDir()
	c := New("qa", "file")
	one := []*Canary{c}
	if err := ScanSurface("folder", dir, one); err == nil || !strings.Contains(err.Error(), "holds no files") {
		t.Fatal("an empty surface:", err)
	}
	write(t, filepath.Join(dir, "clean.log"), "nothing here")
	if err := ScanSurface("folder", dir, one); err != nil {
		t.Fatal(err)
	}
	write(t, filepath.Join(dir, "leak.log"), c.Text())
	err := ScanSurface("folder", dir, one)
	if err == nil || !strings.Contains(err.Error(), "leak.log") || strings.Contains(err.Error(), c.Text()) {
		t.Fatal("a leak was not reported by its path alone")
	}
	if ScanSurface("folder", filepath.Join(dir, "absent"), one) == nil {
		t.Fatal("a missing surface passed")
	}
}

func TestAnUnfollowedLinkFailsTheSurface(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("creating a symbolic link needs a privilege on Windows")
	}
	dir := t.TempDir()
	write(t, filepath.Join(dir, "clean.log"), "nothing here")
	if err := os.Symlink(filepath.Join(dir, "clean.log"), filepath.Join(dir, "link")); err != nil {
		t.Fatal(err)
	}
	err := ScanSurface("folder", dir, []*Canary{New("qa", "link")})
	if err == nil || !strings.Contains(err.Error(), "symbolic links") {
		t.Fatal(err)
	}
}

func TestACutOrMaskedWindowReadIsRefused(t *testing.T) {
	long := strings.Repeat("a", maxAttribute)
	for what, one := range map[string]element{
		"truncated text":  {Tag: "div", Truncated: true},
		"a cut attribute": {Tag: "div", Attrs: map[string]string{"title": long}},
		"masked content":  {Tag: "div", Attrs: map[string]string{"data-rk-secret": ""}},
	} {
		if _, _, err := values([]element{one}); err == nil {
			t.Error("passed:", what)
		}
	}
	_, masked, err := values([]element{{Tag: "input", Attrs: map[string]string{"type": "password"}}})
	if err != nil || masked != 1 {
		t.Fatal("a password field was not counted as masked:", masked, err)
	}
}

// tree answers dom orders for a page of three elements, two at a time.
type tree struct{ child string }

func (p tree) Do(method string, params map[string]any) (json.RawMessage, error) {
	if method == "ax" {
		return json.RawMessage(`{"nodes":[{"role":"button","name":"ok"}]}`), nil
	}
	root, body := `{"tag":"html"}`, `{"tag":"body"}`
	leaf := `{"tag":"p","text":"` + p.child + `"}`
	answers := map[any]string{
		"body":           `{"count":1,"matches":[` + body + `]}`,
		"*":              `{"count":3,"matches":[` + root + `,` + body + `]}`,
		":root, :root *": `{"count":3,"matches":[` + root + `,` + body + `]}`,
		":root":          `{"count":1,"matches":[` + root + `]}`,
		":root > *":      `{"count":1,"matches":[` + body + `]}`,
		":root > :nth-child(1), :root > :nth-child(1) *": `{"count":2,"matches":[` + body + `,` + leaf + `]}`,
	}
	answer, ok := answers[params["selector"]]
	if !ok {
		return nil, fmt.Errorf("no answer for %v", params["selector"])
	}
	return json.RawMessage(answer), nil
}

func TestAnElementPastTheReadLimitIsStillSearched(t *testing.T) {
	secret := New("qa", "deep")
	if _, err := WindowClean(tree{child: "nothing"}, []*Canary{secret}); err != nil {
		t.Fatal(err)
	}
	if _, err := WindowClean(tree{child: secret.Text()}, []*Canary{secret}); err == nil {
		t.Fatal("a secret past the limit passed")
	}
}

func write(t *testing.T, path, text string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
}
