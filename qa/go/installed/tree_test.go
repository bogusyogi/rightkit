//go:build windows || linux || darwin

package installed

import (
	"errors"
	"path/filepath"
	"slices"
	"testing"
)

func row(pid, parent uint32, created int64, command string) Row {
	return Row{PID: pid, ParentPID: parent, Created: created, CommandLine: command}
}

func ids(tree Tree) []uint32 {
	var out []uint32
	for pid := range tree {
		out = append(out, pid)
	}
	slices.Sort(out)
	return out
}

func TestExtendTreeSkipsReusedID(t *testing.T) {
	rows := []Row{
		row(10, 1, 5, "engine"),
		row(11, 10, 6, "child"),
		row(12, 11, 7, "grandchild"),
		row(13, 10, 9, "reused"),
		row(14, 11, 2, "older than its parent"),
	}
	known := Tree{13: row(13, 10, 8, "reused")}
	ExtendTree(rows, []uint32{10}, known)
	if got := ids(known); !slices.Equal(got, []uint32{11, 12, 13}) || known[13].Created != 8 {
		t.Fatal(got, known[13])
	}
}

func TestEqualCreationTimeOutweighsTheCommandLine(t *testing.T) {
	for _, command := range []string{"retitled", ""} {
		known := Tree{20: row(20, 1, 7, "engine")}
		live := []Row{row(20, 1, 7, command)}
		sent := 0
		stopKnown(known,
			func() ([]Row, error) { return live, nil },
			func(Row, bool) error { sent++; live = nil; return nil }, 0)
		if sent != 1 {
			t.Fatalf("command %q: signalled %d times", command, sent)
		}
	}
}

func TestBrowserAnchorFolders(t *testing.T) {
	volumeRoot := filepath.VolumeName(t.TempDir()) + string(filepath.Separator)
	for _, dir := range []string{"relative/profile", volumeRoot} {
		if err := CaptureBrowser(Tree{}, nil, BrowserAnchors{Dirs: []string{dir}, Markers: []string{"m"}}); err == nil {
			t.Fatalf("%q was accepted", dir)
		}
	}
}

func TestBrowserCaptureLeavesOutItsOwnLine(t *testing.T) {
	rows := []Row{
		row(99, 1, 0, "/x/chrome-shell --mark"),
		row(100, 99, 0, "/x/chrome.test --mark"),
		row(101, 99, 0, "/x/sibling"),
		row(102, 100, 0, "/x/own-child"),
		row(103, 100, 0, "/x/chrome --mark"),
	}
	known := Tree{}
	if err := captureBrowser(known, rows, BrowserAnchors{Markers: []string{"--mark"}}, 100); err != nil {
		t.Fatal(err)
	}
	if got := ids(known); !slices.Equal(got, []uint32{103}) {
		t.Fatal(got)
	}
}

func TestReusedIDIsNeitherSignalledNorAlive(t *testing.T) {
	for name, pair := range map[string][2]Row{
		"creation": {row(30, 1, 1, "a"), row(30, 1, 2, "a")},
		"command":  {row(30, 1, 0, "a"), row(30, 1, 0, "b")},
	} {
		known := Tree{30: pair[0]}
		if Alive(known, []Row{pair[1]}) {
			t.Fatal(name, "counted as alive")
		}
		gone, _ := stopKnown(known,
			func() ([]Row, error) { return []Row{pair[1]}, nil },
			func(Row, bool) error { t.Fatal(name, "signalled"); return nil }, 0)
		if !gone {
			t.Fatal(name, "not gone")
		}
	}
}

func TestUnreadableCountsAsAliveAndIsNotSignalled(t *testing.T) {
	never := func(Row, bool) error { t.Fatal("signalled"); return nil }
	known := Tree{40: row(40, 1, 0, "a")}
	for name, read := range map[string]func() ([]Row, error){
		"table":   func() ([]Row, error) { return nil, errors.New("no table") },
		"command": func() ([]Row, error) { return []Row{row(40, 1, 0, "")}, nil },
	} {
		if gone, _ := stopKnown(known, read, never, 0); gone {
			t.Fatal(name, "reported gone")
		}
	}
}

func TestStopKnownEscalates(t *testing.T) {
	known := Tree{50: row(50, 1, 0, "a"), 51: row(51, 50, 0, "b")}
	live := []Row{known[50], known[51]}
	var sent []string
	gone, problems := stopKnown(known,
		func() ([]Row, error) { return live, nil },
		func(r Row, force bool) error {
			if force {
				sent = append(sent, "KILL "+r.CommandLine)
				live = slices.DeleteFunc(slices.Clone(live), func(x Row) bool { return x.PID == r.PID })
			} else {
				sent = append(sent, "TERM "+r.CommandLine)
			}
			return nil
		}, 0)
	want := []string{"TERM b", "TERM a", "KILL b", "KILL a"}
	if !gone || len(problems) != 0 || !slices.Equal(sent, want) {
		t.Fatal(gone, problems, sent)
	}
}

func TestBrowserRows(t *testing.T) {
	dir := t.TempDir()
	rows := []Row{
		row(60, 1, 0, "/x/Chrome --user-data-dir="+dir+"/profile"),
		row(61, 60, 0, "/x/helper"),
		row(62, 60, 0, ""),
		row(63, 1, 0, "/x/chrome --run-marker"),
		row(64, 1, 0, "/x/chrome --user-data-dir="+dir+"-other"),
		row(65, 1, 0, "/x/editor "+dir),
		row(66, 1, 0, "/x/chrome"),
	}
	known := Tree{}
	if err := CaptureBrowser(known, rows, BrowserAnchors{Dirs: []string{"", dir}, Markers: []string{"", "run-marker"}}); err != nil {
		t.Fatal(err)
	}
	if got := ids(known); !slices.Equal(got, []uint32{60, 61, 63}) {
		t.Fatal(got)
	}
	if err := CaptureBrowser(Tree{}, rows, BrowserAnchors{Dirs: []string{""}}); err == nil {
		t.Fatal("no anchors was accepted")
	}
}

func TestEngineLeftCountsTheGroup(t *testing.T) {
	member := Row{PID: 71, ParentPID: 1, PGID: 70, CommandLine: "after exec"}
	known := Tree{70: row(70, 1, 0, "engine"), 71: row(71, 70, 0, "before exec")}
	left := engineLeft(known, []Row{row(70, 1, 0, "engine"), member}, 70)
	if len(left) != 1 || left[0].PID != 71 {
		t.Fatal(left)
	}
}

func TestDescendantsMatching(t *testing.T) {
	rows := []Row{row(1, 0, 0, "tool"), row(2, 1, 0, "sh"), row(3, 2, 0, "tool"), row(4, 9, 0, "tool")}
	got := DescendantsMatching(1, rows, func(r Row) (string, bool) { return r.CommandLine, r.CommandLine == "tool" })
	if len(got) != 1 || got[0].PID != 3 {
		t.Fatal(got)
	}
}
