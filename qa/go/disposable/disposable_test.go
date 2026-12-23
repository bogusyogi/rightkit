//go:build windows || linux || darwin

package disposable

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func reply(t *testing.T, fields map[string]string) []byte {
	t.Helper()
	out, err := json.Marshal(fields)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func TestOnlyTheTesterIdentityInsideTheFolderAndApartFromRealDataPasses(t *testing.T) {
	base := folder(t, t.TempDir(), "test-base")
	target, owned := folder(t, base.Root(), "target"), folder(t, base.Root(), "real")
	proof := IdentityProof{EnvKey: "QA_ROOT", Identity: "tester", DoctorArgs: []string{"doctor"},
		RealDataRoot: owned.Root(), Timeout: time.Second}
	inside := reply(t, map[string]string{"identity": "tester", "app_data": target.Root()})
	if err := judge(0, true, inside, target, proof); err != nil {
		t.Fatal(err)
	}
	other := reply(t, map[string]string{"identity": "shipped", "app_data": target.Root()})
	unnamed := reply(t, map[string]string{"identity": "tester"})
	outside := reply(t, map[string]string{"identity": "tester", "app_data": owned.Root()})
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

func TestATesterFolderMustBeItsOwnAndApartFromTheOwners(t *testing.T) {
	base := t.TempDir()
	tester, owned := filepath.Join(base, "app-dev"), filepath.Join(base, "app")
	for _, dir := range []string{tester, owned} {
		if err := os.Mkdir(dir, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	proof := TesterProof{Identity: "tester", Folder: "app-dev", RealDataRoot: owned}
	said := func(identity, data string) []byte {
		return reply(t, map[string]string{"identity": identity, "app_data": data})
	}
	// Before its first launch the tester's data folder does not exist yet.
	for _, data := range []string{tester, filepath.Join(tester, "data")} {
		if _, err := judgeTester(0, true, said("tester", data), proof); err != nil {
			t.Fatal(err)
		}
	}
	for what, out := range map[string][]byte{
		"another identity":   said("shipped", tester),
		"the owner's folder": said("tester", owned),
		"a parent of both":   said("tester", base),
		"no reply":           nil,
	} {
		if _, err := judgeTester(0, true, out, proof); err == nil || !strings.HasPrefix(err.Error(), "BLOCKED") {
			t.Error("not blocked:", what)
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
