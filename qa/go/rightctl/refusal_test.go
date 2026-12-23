package rightctl

import (
	"slices"
	"testing"
)

func TestRefusalCodeNeedsTheReasonOfThatToken(t *testing.T) {
	wrong := `{"refused":true,"code":"unauthorized","message":"the order's control token is not this run's token"}`
	none := `{"refused":true,"code":"unauthorized","message":"this control server requires the per-run control token; the order carries none"}`
	for _, c := range []struct {
		answer string
		token  Token
		code   string
	}{
		{wrong, WrongToken, "unauthorized"},
		{none, NoToken, "unauthorized"},
		{wrong, NoToken, ""},
		{none, WrongToken, ""},
		{`{"refused":true,"code":"unauthorized","message":"the caller is not this session's tester"}`, WrongToken, ""},
		{`{"refused":false}`, NoToken, ""},
		{`[]`, NoToken, ""},
	} {
		code, err := refusalCode([]byte(c.answer), c.token)
		if code != c.code || (err == nil) != (c.code != "") {
			t.Errorf("%s with %s: %q, %v", c.answer, c.token, code, err)
		}
	}
}

func TestFreshEnvironDecidesAlone(t *testing.T) {
	inherited := []string{"A=1", "rightkit_qa_fresh=1", "RIGHTKIT_QA_FRESH=1"}
	if got := freshEnviron(inherited, false); !slices.Equal(got, []string{"A=1"}) {
		t.Errorf("not fresh: %q", got)
	}
	if got := freshEnviron(inherited, true); !slices.Equal(got, []string{"A=1", "RIGHTKIT_QA_FRESH=1"}) {
		t.Errorf("fresh: %q", got)
	}
}
