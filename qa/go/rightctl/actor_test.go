package rightctl

import "testing"

func TestOnlyALiveProofActs(t *testing.T) {
	if (&Actor{}).Live() || (Proof{}).Actor().Live() {
		t.Error("an Actor made by hand can act")
	}
	s := new(Session)
	a := s.Prove().Actor()
	if !a.Live() {
		t.Error("a fresh proof is refused")
	}
	if !a.Of(s) || a.Of(new(Session)) || (*Actor)(nil).Of(s) {
		t.Error("a proof is of its own session only")
	}
	s.Revoke()
	if a.Live() {
		t.Error("the proof outlived the run of the app")
	}
}
