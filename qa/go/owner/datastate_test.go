package owner

import "testing"

func TestAChangedOrAppearedDataFolderIsReported(t *testing.T) {
	one, two := "1", "2"
	state := func(existed bool, sha *string) DataState {
		read := dataState{path: "data", existed: existed}
		if sha != nil {
			read.entries = []snapEntry{{Rel: "vault", Kind: "file", Size: 1, Sha256: sha}}
		}
		return DataState{roots: []dataState{read}}
	}
	if changed := state(true, &one).Changed(state(true, &one)); len(changed) != 0 {
		t.Fatal("an unchanged folder was reported:", changed)
	}
	for what, after := range map[string]DataState{
		"other content":     state(true, &two),
		"a removed file":    state(true, nil),
		"a vanished folder": state(false, nil),
		"no folder":         {},
	} {
		if len(state(true, &one).Changed(after)) == 0 {
			t.Error("not reported:", what)
		}
	}
}
