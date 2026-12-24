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
	s.run++
	if a.Live() {
		t.Error("the proof outlived the run of the app")
	}
}
