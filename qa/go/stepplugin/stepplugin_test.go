package stepplugin

import (
	"bytes"
	"math"
	"strings"
	"testing"
	"time"
)

type echo struct{}

func (echo) Kinds() []string                               { return []string{"echo"} }
func (echo) Step(_ *Link, _ string, p Params) (any, error) { return p, nil }
func (echo) Teardown(*Link) (any, error)                   { return nil, nil }

func TestServeWire(t *testing.T) {
	in := `{"type":"hello","protocol":1}` + "\n\n" +
		`{"type":"step","id":7,"kind":"echo","params":{"a":2.0,"b":2,"c":"<&>"}}` + "\n" +
		`{"type":"shutdown","id":8}`
	var out bytes.Buffer
	if err := Serve(NewLink(strings.NewReader(in), &out), &Product{Plugin: "p", Version: "1"}, echo{}); err != nil {
		t.Fatal(err)
	}
	want := `{"kinds":["echo"],"name":"p","protocol":1,"type":"hello","version":"1"}` + "\n" +
		`{"hold":{},"id":7,"set_vars":{},"type":"result","value":{"a":2.0,"b":2,"c":"<&>"}}` + "\n" +
		`{"hold":{},"id":8,"set_vars":{},"type":"result","value":null}` + "\n"
	if out.String() != want {
		t.Fatalf("got\n%s", out.String())
	}
}

func TestReadFrameRefusals(t *testing.T) {
	long := `{"a":"` + strings.Repeat("x", FrameLimit) + `"}`
	for _, line := range []string{`[1]`, `{} {}`, `{"a":1}x`, "{\"a\":\"\xff\"}", long} {
		if _, err := NewLink(strings.NewReader(line+"\n"), nil).ReadFrame(); err == nil {
			t.Errorf("took %.20q", line)
		}
	}
}

func TestUnder(t *testing.T) {
	for _, bad := range []string{"..", "a/../b", `a\..\b`, "/a", `\a`} {
		if _, err := Under("base", bad); err == nil {
			t.Errorf("took %q", bad)
		}
	}
	if _, err := Under("base", "a/..b/c"); err != nil {
		t.Error(err)
	}
}

func TestBudget(t *testing.T) {
	for _, c := range []struct {
		given any
		want  time.Duration
	}{
		{nil, 20 * time.Second},
		{Float(1.5), time.Second},
		{Float(12), 10 * time.Second},
		{Float(1e30), math.MaxInt64},
	} {
		if got := Budget(Params{"timeout_s": c.given}, 20); got != c.want {
			t.Errorf("%v: %v", c.given, got)
		}
	}
}

func TestFieldMatchesKeepsNumberTypes(t *testing.T) {
	rows, err := ParseJSON(`[{"n":1},{"n":1.0},{"n":"1"}]`)
	if err != nil {
		t.Fatal(err)
	}
	for equals, want := range map[string]int{`1`: 1, `1.0`: 1, `"1"`: 2, `"1.0"`: 1} {
		value, err := ParseJSON(equals)
		if err != nil {
			t.Fatal(err)
		}
		if got := counted(rows.([]any), Params{"field": "n", "equals": value}); got != want {
			t.Errorf("equals %s counted %d, want %d", equals, got, want)
		}
	}
}

func TestPSQuote(t *testing.T) {
	if got := psQuote("a'b\u2019c"); got != "a''b\u2019\u2019c" {
		t.Errorf("%q", got)
	}
}
