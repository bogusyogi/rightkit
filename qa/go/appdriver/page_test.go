package appdriver

import (
	"encoding/json"
	"testing"
)

type answers string

func (a answers) Do(string, map[string]any) (json.RawMessage, error) { return json.RawMessage(a), nil }

// The replies have the form rightkit-control sends (service/viewport.rs, to_json).
func TestSetViewportReadsTheSizeTheAppSends(t *testing.T) {
	settled := answers(`{"ok":true,"innerWidth":900,"innerHeight":640,"requestedWidth":880,"requestedHeight":640,"settled":true,"clamped":true,"placementTimedOut":false,"reason":"clamped"}`)
	if w, h, err := SetViewport(settled, 880, 640); err != nil || w != 900 || h != 640 {
		t.Fatalf("a settled viewport: %d x %d, %v", w, h, err)
	}
	for name, reply := range map[string]answers{
		"unsettled": `{"ok":false,"innerWidth":900,"innerHeight":640,"settled":false,"placementTimedOut":false}`,
		"timed out": `{"ok":false,"innerWidth":900,"innerHeight":640,"settled":true,"placementTimedOut":true}`,
		"no size":   `{"ok":true,"settled":true,"placementTimedOut":false}`,
	} {
		if _, _, err := SetViewport(reply, 880, 640); err == nil {
			t.Fatalf("%s was accepted", name)
		}
	}
}
