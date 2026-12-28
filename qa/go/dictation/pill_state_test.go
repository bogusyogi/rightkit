package dictation

import "testing"

func TestNativePillState(t *testing.T) {
	const mac = `{"ts_ms":1,"event":"pill_model_push","message":"event=recording previous=idle next=recording entering=true"}`
	if !recordingStarted(mac) || !PillBusy(mac) {
		t.Fatal("Mac model transition missing")
	}
	const start = `{"ts_ms":1,"event":"pill_event","message":"event=recording hide_means_idle=true visible_before=false path=native"}`
	const idle = `{"ts_ms":2,"event":"pill_event","message":"event=idle hide_means_idle=true visible_before=true path=native"}`
	if !recordingStarted(start) || !PillBusy(start) || LastPill(start+"\n"+idle) != "idle" {
		t.Fatal("native recording and idle events must both be recognized")
	}
	if !PillBusy(`{"ts_ms":3,"event":"pill_event","message":"processing"}`) {
		t.Fatal("legacy state was lost")
	}
	if recordingStarted(`{"ts_ms":4,"event":"pill_event","message":"event=status previous=recording"}`) {
		t.Fatal("metadata is not a state")
	}
}
