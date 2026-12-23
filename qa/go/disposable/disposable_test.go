//go:build windows || linux || darwin

package disposable

import (
	"encoding/json"
	"testing"
	"time"
)

func TestOnlyTheTesterIdentityInsideTheFolderAndApartFromRealDataPasses(t *testing.T) {
	base := folder(t, t.TempDir(), "test-base")
	target, owned := folder(t, base.Root(), "target"), folder(t, base.Root(), "real")
	proof := IdentityProof{EnvKey: "QA_ROOT", Identity: "tester", DoctorArgs: []string{"doctor"},
		RealDataRoot: owned.Root(), Timeout: time.Second}
	reply := func(fields map[string]string) []byte {
		out, err := json.Marshal(fields)
		if err != nil {
			t.Fatal(err)
		}
		return out
	}
	inside := reply(map[string]string{"identity": "tester", "app_data": target.Root()})
	if err := judge(0, true, inside, target, proof); err != nil {
		t.Fatal(err)
	}
	other := reply(map[string]string{"identity": "shipped", "app_data": target.Root()})
	unnamed := reply(map[string]string{"identity": "tester"})
	outside := reply(map[string]string{"identity": "tester", "app_data": owned.Root()})
	overlapping := proof
	overlapping.RealDataRoot = base.Root()
	refused := map[string]error{
		"a failed doctor":   judge(1, true, inside, target, proof),
		"no exit code":      judge(0, false, inside, target, proof),
		"another identity":  judge(0, true, other, target, proof),
		"no data root":      judge(0, true, unnamed, target, proof),
		"a root outside":    judge(0, true, outside, target, proof),
		"no reply":          judge(0, true, nil, target, proof),
		"overlapping roots": judge(0, true, inside, target, overlapping),
	}
	for what, err := range refused {
		if err == nil {
			t.Error("accepted:", what)
		}
	}
}

func folder(t *testing.T, parent, label string) *Disposable {
	t.Helper()
	made, err := Create(parent, label)
	if err != nil {
		t.Fatal(err)
	}
	return made
}
