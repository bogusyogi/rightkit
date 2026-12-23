package e2e

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"testing"
)

func TestRustDebugRenderings(t *testing.T) {
	value, err := DecodeJSON(`{"b":[null,true,1.50],"a":"x\"y"}`)
	if err != nil {
		t.Fatal(err)
	}
	want := `Object {"a": String("x\"y"), "b": Array [Null, Bool(true), Number(1.50)]}`
	if got := RustValueDebug(value); got != want {
		t.Errorf("value: %s", got)
	}
	if got := RustOptDebug("a", true) + RustOptDebug("a", false); got != `Some("a")None` {
		t.Errorf("option: %s", got)
	}
	if got := RustSetDebug(map[string]bool{"b": true, "a": true}); got != `{"a", "b"}` {
		t.Errorf("set: %s", got)
	}
	if got := RustMapDebug(map[string]string{"b": "2", "a": "1"}); got != `{"a": "1", "b": "2"}` {
		t.Errorf("map: %s", got)
	}
}

func TestJSONEqualSeparatesNumberKinds(t *testing.T) {
	decode := func(text string) any {
		value, err := DecodeJSON(text)
		if err != nil {
			t.Fatal(err)
		}
		return value
	}
	if !JSONEqual(decode(`{"a":[1.0,-2,3]}`), decode(`{"a":[1.00,-2,3]}`)) {
		t.Error("equal values differ")
	}
	for _, pair := range [][2]string{{`1`, `1.0`}, {`[1]`, `[1,2]`}, {`{"a":null}`, `{"b":null}`}, {`"1"`, `1`}} {
		if JSONEqual(decode(pair[0]), decode(pair[1])) {
			t.Errorf("%s equals %s", pair[0], pair[1])
		}
	}
}

func TestFirstJSONLineAndCollectJSONFields(t *testing.T) {
	value, ok := FirstJSONLine("note\r\n{\"nodes\":[{\"path\":\"a\"}],\"x\":{\"candidates\":[{\"path\":\"b\"}]}}\n{\"nodes\":[]}\n")
	if !ok {
		t.Fatal("no JSON line")
	}
	found := map[string]struct{}{}
	CollectJSONFields(value, found, "path", "nodes", "candidates")
	if got := RustSetDebug(found); got != `{"a", "b"}` {
		t.Errorf("paths: %s", got)
	}
	if _, ok := FirstJSONLine("{broken\n{}\n"); ok {
		t.Error("a broken first object line was skipped")
	}
}

func TestFileDigestsAndFilesHolding(t *testing.T) {
	root := t.TempDir()
	if err := os.MkdirAll(filepath.Join(root, "deep", "er"), 0o755); err != nil {
		t.Fatal(err)
	}
	inner := filepath.Join(root, "deep", "er", "kept")
	if err := os.WriteFile(inner, []byte("abc"), 0o644); err != nil {
		t.Fatal(err)
	}
	digests, err := FileDigests(root, []string{"deep/er/kept", "deep", "absent"})
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]string{"deep/er/kept": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}
	if !reflect.DeepEqual(digests, want) || SHA256Hex([]byte("abc")) != want["deep/er/kept"] {
		t.Errorf("digests: %v", digests)
	}
	hits, err := FilesHolding(root, []string{"bc", "zz"})
	if err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(hits, []string{inner + " holds bc"}) {
		t.Errorf("hits: %v", hits)
	}
	if _, err := FilesHolding(filepath.Join(root, "absent"), []string{"bc"}); err == nil {
		t.Error("a missing root was searched without an error")
	}
}

func TestBufferedOutputKeepsBothStreamsOfAFailure(t *testing.T) {
	state, stdout, stderr, err := BufferedOutput(exec.Command("git", "no-such-verb"))
	if err != nil {
		t.Fatal(err)
	}
	if state.Success() || len(stdout) != 0 || len(stderr) == 0 {
		t.Errorf("success=%v stdout=%q stderr=%q", state.Success(), stdout, stderr)
	}
	if _, _, _, err := BufferedOutput(exec.Command(filepath.Join(t.TempDir(), "absent"))); err == nil {
		t.Error("a program that cannot start was not an error")
	}
}

func TestJoinPathList(t *testing.T) {
	joined, err := JoinPathList([]string{"a", "b"})
	if err != nil || !slices.Equal(filepath.SplitList(joined), []string{"a", "b"}) {
		t.Errorf("joined %q: %v", joined, err)
	}
	refused := "a" + string(os.PathListSeparator) + "b"
	if joined, err := JoinPathList([]string{`q"`, refused}); err == nil {
		t.Error("a segment with a quote or separator was accepted")
	}
}

func TestCountO200kRefusesAMissingOrForeignVocabulary(t *testing.T) {
	cargoHome := t.TempDir()
	t.Setenv("CARGO_HOME", cargoHome)
	if _, err := CountO200k("a", "0.0.0"); !errors.Is(err, ErrNoO200kRanks) {
		t.Fatalf("missing file: %v", err)
	}
	assets := filepath.Join(cargoHome, "registry", "src", "index", "tiktoken-rs-0.0.0", "assets")
	if err := os.MkdirAll(assets, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(assets, "o200k_base.tiktoken"), []byte("YQ== 0\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := CountO200k("a", "0.0.0"); err == nil || errors.Is(err, ErrNoO200kRanks) {
		t.Fatalf("foreign vocabulary: %v", err)
	}
}

func TestO200kPiecesAndMerging(t *testing.T) {
	if got := o200kPieces("Hello  world 1234\n"); !slices.Equal(got, []string{"Hello", " ", " world", " ", "123", "4", "\n"}) {
		t.Errorf("pieces: %q", got)
	}
	if got := bytePairCount("abc", map[string]int{"bc": 0, "ab": 1}); got != 2 {
		t.Errorf("merged into %d tokens", got)
	}
}

func TestTailRunesAndAssertJSONStr(t *testing.T) {
	if got := TailRunes("aéb", 2) + TailRunes("a", 2); got != "éba" {
		t.Errorf("tail: %q", got)
	}
	want := "x"
	AssertJSONStr(t, "x", &want, "a string")
	AssertJSONStr(t, nil, nil, "not a string")
}
