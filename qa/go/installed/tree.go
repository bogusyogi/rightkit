//go:build windows || linux || darwin

package installed

import (
	"errors"
	"fmt"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Row is one process.
type Row = proc.ProcessEntry

// Tree holds the identities captured for one run, by process id.
type Tree map[uint32]Row

type sameness int

const (
	ours    sameness = iota // may be signalled, and counts as alive
	unknown                 // cannot be told: counts as alive, never signalled
	other                   // a reused id: neither
)

// compare says whether now, which holds prior's id, is still that process.
func compare(prior, now Row) sameness {
	switch {
	case prior.Created != 0 && now.Created != 0 && prior.Created != now.Created,
		prior.CommandLine != "" && now.CommandLine != "" && prior.CommandLine != now.CommandLine:
		return other
	case prior.Created != 0 && now.Created == 0,
		prior.CommandLine != "" && now.CommandLine == "",
		prior.Created == 0 && prior.CommandLine == "":
		return unknown
	}
	return ours
}

func byPID(rows []Row) map[uint32]Row {
	out := make(map[uint32]Row, len(rows))
	for _, row := range rows {
		out[row.PID] = row
	}
	return out
}

// Alive reports any captured process that may still be there.
func Alive(known Tree, rows []Row) bool { return len(survivors(known, rows)) > 0 }

// survivors lists the captured identities that are not proven gone.
func survivors(known Tree, rows []Row) []Row {
	now := byPID(rows)
	var out []Row
	for pid, prior := range known {
		if row, ok := now[pid]; ok && compare(prior, row) != other {
			out = append(out, prior)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].PID < out[j].PID })
	return out
}

// ExtendTree adds the descendants of roots to known; the roots are not added. A
// known id with another creation time is a reused id and is passed over, and on
// Windows so is a row older than its parent, which belonged to an earlier holder
// of the parent's id.
func ExtendTree(rows []Row, roots []uint32, known Tree) {
	queue := slices.Clone(roots)
	visited := map[uint32]bool{}
	for len(queue) > 0 {
		parent := queue[0]
		queue = queue[1:]
		if visited[parent] {
			continue
		}
		visited[parent] = true
		born := known[parent].Created
		for _, row := range rows {
			if row.ParentPID != parent || row.PID == 0 || visited[row.PID] {
				continue
			}
			if born != 0 && row.Created != 0 && row.Created < born {
				continue
			}
			if prior, ok := known[row.PID]; ok && prior.Created != 0 && row.Created != 0 && prior.Created != row.Created {
				continue
			}
			known[row.PID] = row
			queue = append(queue, row.PID)
		}
	}
}

// CaptureRoot records the root's identity, refusing an id that another process
// now holds, then extends the tree from it. A root that has exited still extends
// from its id.
func CaptureRoot(rows []Row, root uint32, known Tree) error {
	row, present := byPID(rows)[root]
	if prior, ok := known[root]; ok && present && compare(prior, row) == other {
		return fmt.Errorf("engine PID %d was reused", root)
	}
	if _, ok := known[root]; present && !ok {
		known[root] = row
	}
	ExtendTree(rows, []uint32{root}, known)
	return nil
}

// BrowserAnchors says which browser processes are the run's: those whose command
// line names one of its folders or a marker.
type BrowserAnchors struct {
	Dirs    []string
	Markers []string
}

var browserName = regexp.MustCompile(`(?i)chrom|msedge`)

// spaces folds runs of space as the macOS process table does.
func spaces(s string) string { return strings.Join(strings.Fields(s), " ") }

// namesDir reports dir in command as a whole path, not the start of a longer name.
func namesDir(command, dir string) bool {
	for at := 0; ; {
		i := strings.Index(command[at:], dir)
		if i < 0 {
			return false
		}
		end := at + i + len(dir)
		if end == len(command) || strings.IndexByte(" \"'/\\", command[end]) >= 0 {
			return true
		}
		at += i + 1
	}
}

// clean drops empty anchors, which every command line would match, and refuses a
// relative or root folder.
func (a BrowserAnchors) clean() (BrowserAnchors, error) {
	var out BrowserAnchors
	for _, dir := range a.Dirs {
		if dir == "" {
			continue
		}
		dir = filepath.Clean(dir)
		if !filepath.IsAbs(dir) || filepath.Dir(dir) == dir {
			return out, fmt.Errorf("browser folder must be an absolute folder below the root: %s", dir)
		}
		out.Dirs = append(out.Dirs, spaces(dir))
		if real, err := filepath.EvalSymlinks(dir); err == nil && real != dir {
			out.Dirs = append(out.Dirs, spaces(real))
		}
	}
	for _, marker := range a.Markers {
		if strings.TrimSpace(marker) != "" {
			out.Markers = append(out.Markers, marker)
		}
	}
	if len(out.Dirs)+len(out.Markers) == 0 {
		return out, errors.New("no browser folder or marker: no browser could be found")
	}
	return out, nil
}

// CaptureBrowser adds the run's browser processes and their descendants to
// known. A row without a command line is never taken, so never stopped.
func CaptureBrowser(known Tree, rows []Row, anchors BrowserAnchors) error {
	a, err := anchors.clean()
	if err != nil {
		return err
	}
	var readable []Row
	var found []uint32
	for _, row := range rows {
		if row.CommandLine == "" {
			continue
		}
		readable = append(readable, row)
		command := spaces(row.CommandLine)
		if !browserName.MatchString(command) {
			continue
		}
		if slices.ContainsFunc(a.Dirs, func(dir string) bool { return namesDir(command, dir) }) ||
			slices.ContainsFunc(a.Markers, func(marker string) bool { return strings.Contains(command, marker) }) {
			known[row.PID] = row
			found = append(found, row.PID)
		}
	}
	ExtendTree(readable, found, known)
	return nil
}

// Match is a descendant that matched, with what the match returned.
type Match[T any] struct {
	PID   uint32
	Value T
}

// DescendantsMatching lists the descendants of root that match accepts.
func DescendantsMatching[T any](root uint32, rows []Row, match func(Row) (T, bool)) []Match[T] {
	kids := map[uint32]bool{}
	for _, pid := range proc.DescendantsOf(rows, root) {
		kids[pid] = true
	}
	var out []Match[T]
	for _, row := range rows {
		if !kids[row.PID] {
			continue
		}
		if value, ok := match(row); ok {
			out = append(out, Match[T]{PID: row.PID, Value: value})
		}
	}
	return out
}

// readTable reads the process table. An empty one would show everything gone, so
// it is a failed read.
func readTable() ([]Row, error) {
	rows, err := proc.ProcessTable()
	if err == nil && len(rows) == 0 {
		err = errors.New("the process table is empty")
	}
	return rows, err
}

// StopKnown ends every captured process, highest id first: TERM, then KILL for
// what survives (Windows ends a process outright both times). Each signal follows
// a fresh look at that id's identity. It reports whether the tree is proven gone,
// with what went wrong on the way.
func StopKnown(known Tree) (bool, []string) {
	return stopKnown(known, readTable, signalRow, time.Second)
}

func stopKnown(known Tree, read func() ([]Row, error), signal func(Row, bool) error, wait time.Duration) (bool, []string) {
	var problems []string
	targets := make([]Row, 0, len(known))
	for _, row := range known {
		targets = append(targets, row)
	}
	sort.Slice(targets, func(i, j int) bool { return targets[i].PID > targets[j].PID })
	alive := func() bool {
		rows, err := read()
		return err != nil || Alive(known, rows)
	}
	if len(targets) == 0 {
		return true, nil
	}
	for _, force := range []bool{false, true} {
		for _, target := range targets {
			rows, err := read()
			if err != nil {
				problems = append(problems, fmt.Sprintf("PID %d not signalled: %v", target.PID, err))
				continue
			}
			if now, ok := byPID(rows)[target.PID]; !ok || compare(target, now) != ours {
				continue
			}
			if err := signal(target, force); err != nil {
				problems = append(problems, fmt.Sprintf("signal PID %d: %v", target.PID, err))
			}
		}
		for deadline := time.Now().Add(wait); alive() && time.Now().Before(deadline); {
			time.Sleep(50 * time.Millisecond)
		}
		if !alive() {
			return true, problems
		}
	}
	return false, problems
}
