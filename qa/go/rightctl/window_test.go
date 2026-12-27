package rightctl

import "testing"

func TestOrdersNameTheConfiguredWindowUnlessTheyNameOne(t *testing.T) {
	own := map[string]any{"selector": "#root"}
	steps := []step{{"dom", own}, {"dom", map[string]any{"window": "pill"}}, {"health", nil}}
	sent := Config{Window: "hub"}.addressed(steps)
	for i, want := range []string{"hub", "pill", "hub"} {
		if got := sent[i].Params["window"]; got != want {
			t.Errorf("order %d addresses %v, not %s", i, got, want)
		}
	}
	if sent[0].Params["selector"] != "#root" || len(own) != 1 {
		t.Errorf("the caller's params were lost or changed: %v, %v", sent[0].Params, own)
	}
	if _, named := (Config{}).addressed(steps)[0].Params["window"]; named {
		t.Error("a window was named although none is configured")
	}
}
