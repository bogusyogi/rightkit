package owner

import (
	"path/filepath"
	"testing"
)

func TestRectAndAttrOr(t *testing.T) {
	m := DomMatch{Bounds: map[string]any{"left": 1.0, "top": 2.0, "w": 3.0, "h": 4.0}, Attrs: map[string]any{"a": "b"}}
	x, y, w, h, ok := m.Rect()
	if !ok || x != 1 || y != 2 || w != 3 || h != 4 {
		t.Fatalf("rect = %v %v %v %v %v", x, y, w, h, ok)
	}
	if _, _, _, _, ok := (DomMatch{Bounds: []any{1.0, 2.0}}).Rect(); ok {
		t.Fatal("a short box was accepted")
	}
	if m.AttrOr("a", "z") != "b" || m.AttrOr("missing", "z") != "z" {
		t.Fatal("AttrOr")
	}
}

func TestPNGSize(t *testing.T) {
	png := []byte("\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x01\x00\x00\x00\x00\x02")
	w, h, err := PNGSize(png)
	if err != nil || w != 256 || h != 2 {
		t.Fatalf("size = %d %d %v", w, h, err)
	}
	if _, _, err := PNGSize([]byte("no")); err == nil {
		t.Fatal("not a PNG was accepted")
	}
}

func TestLinuxHomeAndDescendants(t *testing.T) {
	run := filepath.Join("a", "run")
	if got := (OwnerLaunch{RunDir: run, HomeDir: "h"}).LinuxHome(); got != "h" {
		t.Fatalf("home = %s", got)
	}
	got := descendantsOf(1, []uint32{3, 2, 4}, map[uint32]uint32{2: 1, 3: 2, 4: 9}, map[uint32]string{2: "two", 3: "three"})
	if len(got) != 2 || got[0].image != "three" || got[1].image != "two" {
		t.Fatalf("descendants = %v", got)
	}
}
