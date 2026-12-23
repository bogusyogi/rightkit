package owner

import (
	"path/filepath"
	"strings"
)

type childProcess struct {
	pid   uint32
	image string
}

// KillChild ends the one running descendant of the app whose executable name is name, and returns
// its pid. None or several is an error.
func (a *App) KillChild(name string) (uint32, error) {
	if strings.TrimSpace(name) == "" || strings.ContainsAny(name, `/\`) {
		return 0, errf("child name %q must be an executable name, not a path", name)
	}
	if !processAlive(a.pid) {
		return 0, errf("the app (pid %d) is not running; it has no child to kill", a.pid)
	}
	want := strings.TrimSuffix(strings.ToLower(name), ".exe")
	matches := []uint32{}
	for _, c := range descendants(a.pid) {
		if strings.TrimSuffix(strings.ToLower(filepath.Base(c.image)), ".exe") == want {
			matches = append(matches, c.pid)
		}
	}
	switch len(matches) {
	case 0:
		return 0, errf("%s (pid %d) has no running child named %s", a.spec.App, a.pid, name)
	case 1:
		if err := killPID(matches[0]); err != nil {
			return 0, &Error{Msg: err.Error(), Cause: err}
		}
		return matches[0], nil
	}
	return 0, errf("%s (pid %d) has %d children named %s (pids %v); refusing to pick one", a.spec.App, a.pid, len(matches), name, matches)
}

// descendantsOf is every row below root in a pid to parent-pid table, in table order.
func descendantsOf(root uint32, pids []uint32, parents map[uint32]uint32, images map[uint32]string) []childProcess {
	found := map[uint32]bool{root: true}
	for changed := true; changed; {
		changed = false
		for _, pid := range pids {
			if found[parents[pid]] && !found[pid] {
				found[pid] = true
				changed = true
			}
		}
	}
	out := []childProcess{}
	for _, pid := range pids {
		if found[pid] && pid != root {
			out = append(out, childProcess{pid: pid, image: images[pid]})
		}
	}
	return out
}
