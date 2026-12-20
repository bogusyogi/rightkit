package owner

import (
	"bytes"
	"encoding/json"
	"strconv"
	"strings"
	"sync"
)

// This file is the portable core of focus_watch.rs: the samples a watch keeps, how an owned
// process is recognised, and how the FocusReport is judged. The OS monitors that feed it live in
// focus_windows.go (a WinEvent foreground hook), focus_darwin.go (an osascript observer of
// NSWorkspace activations) and focus_other.go (none).

type foreground int

const (
	fgNoWindow foreground = iota
	fgPid
	fgUnreadable
)

// classifyForeground is focus_watch.rs classify_foreground.
func classifyForeground(windowPresent bool, threadID, pid uint32) foreground {
	switch {
	case !windowPresent:
		return fgNoWindow
	case threadID == 0 || pid == 0:
		return fgUnreadable
	}
	return fgPid
}

// windowsOwnedNeverFrontmost is windows_owned_never_frontmost.
func windowsOwnedNeverFrontmost(enforceOwned bool, unreadableOwners int, observed []uint32) bool {
	return !enforceOwned || (unreadableOwners == 0 && len(observed) == 0)
}

// macosOwnedNeverFrontmost is macos_owned_never_frontmost.
func macosOwnedNeverFrontmost(enforceOwned, registered bool, measured, unmeasured, unreadableOwners int, observed []uint32) bool {
	return !enforceOwned || (registered && measured > 0 && unmeasured == 0 && unreadableOwners == 0 && len(observed) == 0)
}

func pidList(p []uint32) string {
	parts := make([]string, len(p))
	for i, v := range p {
		parts[i] = strconv.FormatUint(uint64(v), 10)
	}
	return "[" + strings.Join(parts, ", ") + "]"
}

// ownedFailureReason is owned_failure_reason.
func ownedFailureReason(observed []uint32, unavailable int, registered bool, unmeasured int) string {
	switch {
	case len(observed) > 0:
		return "an owned app process was frontmost (pid " + pidList(observed) + ")"
	case unavailable > 0:
		return "the foreground owner's pid could not be read in " + strconv.Itoa(unavailable) + " sample(s); the background proof fails closed"
	case !registered:
		return "the owned executable was never registered before launch, so startup samples could not be attributed"
	case unmeasured > 0:
		return strconv.Itoa(unmeasured) + " foreground sample(s) were unmeasurable (name or owned-process inventory unavailable); the background proof fails closed"
	}
	return "the background proof did not hold"
}

// macFrame is one frame of the macOS focus observer's output (macos_focus.rs Frame).
type macFrame struct {
	Version    *uint32 `json:"version"`
	Sequence   *uint64 `json:"sequence"`
	Kind       string  `json:"kind"`
	Pid        *uint32 `json:"pid"`
	Name       *string `json:"name"`
	Executable *string `json:"executable"`
}

const (
	macMaxFrame  = 16 * 1024
	macMaxEvents = 65536
)

// parseMacFrame is serde_json::from_slice::<Frame> with deny_unknown_fields: every key known,
// version, sequence and kind present.
func parseMacFrame(line []byte) (macFrame, bool) {
	dec := json.NewDecoder(bytes.NewReader(line))
	dec.DisallowUnknownFields()
	var f macFrame
	if err := dec.Decode(&f); err != nil || f.Version == nil || f.Sequence == nil || f.Kind == "" {
		return macFrame{}, false
	}
	if dec.More() {
		return macFrame{}, false
	}
	return f, true
}

// owned is macos_focus::owned_frame: the frame's pid is a tracked primary, or its executable is
// the registered one.
func (f macFrame) owned(primary []uint32, executable *string) bool {
	if f.Pid != nil {
		for _, p := range primary {
			if p == *f.Pid {
				return true
			}
		}
	}
	return executable != nil && f.Executable != nil && *f.Executable == *executable
}

// macProtocol is macos_focus.rs Protocol: frames are numbered from 0, a focus snapshot comes
// first, then ready, and stopped only after ready with a final snapshot.
type macProtocol struct {
	next          uint64
	snapshot      bool
	ready         bool
	stopped       bool
	finalSnapshot bool
}

func (p *macProtocol) accept(f macFrame) bool {
	if p.stopped || *f.Version != 1 || *f.Sequence != p.next || p.next >= macMaxEvents {
		return false
	}
	p.next++
	bare := f.Pid == nil && f.Name == nil && f.Executable == nil
	switch f.Kind {
	case "focus":
		if f.Pid == nil || *f.Pid == 0 || f.Name == nil || *f.Name == "" || f.Executable == nil || !strings.HasPrefix(*f.Executable, "/") {
			return false
		}
		p.snapshot = true
		p.finalSnapshot = p.ready
	case "ready":
		if !(p.snapshot && !p.ready && bare) {
			return false
		}
		p.ready = true
	case "stopped":
		if !(p.ready && p.finalSnapshot && bare) {
			return false
		}
		p.stopped = true
	default:
		return false
	}
	return true
}

// foregroundWatch is FocusWatch: samples the foreground while a hidden app runs.
type foregroundWatch struct {
	mode      osKind
	enforce   bool
	frontmost func() *string
	before    *string

	mu         sync.Mutex
	measured   int // samples with a readable foreground
	unmeasured int
	states     []string
	owned      []uint32
	prefix     *string
	observed   []uint32
	unreadable int
	fgPids     []uint32   // Windows: every pid seen in front
	frames     []macFrame // macOS: every frame seen
	stop       func()
}

func newForegroundWatch(mode osKind, enforce bool, frontmost func() *string) *foregroundWatch {
	w := &foregroundWatch{mode: mode, enforce: enforce, frontmost: frontmost}
	if frontmost != nil {
		w.before = frontmost()
	}
	return w
}

func containsPid(l []uint32, pid uint32) bool {
	for _, p := range l {
		if p == pid {
			return true
		}
	}
	return false
}

// StartFocusWatch is FocusWatch::start: sample the foreground now and begin watching for changes
// (Windows foreground hook, macOS NSWorkspace observer). When the OS monitor cannot start the
// watch counts the failure, so a hidden-launch proof fails closed. enforceOwned makes an owned
// process in front a failure.
func StartFocusWatch(enforceOwned bool) FocusWatch {
	w := newForegroundWatch(currentOS(), enforceOwned, frontmostApp)
	if stop, ok := startMonitor(w); ok {
		w.stop = stop
	} else {
		w.noteFailure()
	}
	return w
}

func (w *foregroundWatch) noteFailure() {
	w.mu.Lock()
	w.unreadable++
	w.mu.Unlock()
}

// recordWindows is the foreground-event callback on Windows.
func (w *foregroundWatch) recordWindows(present bool, threadID, pid uint32, hwnd uintptr) {
	w.mu.Lock()
	defer w.mu.Unlock()
	switch classifyForeground(present, threadID, pid) {
	case fgPid:
		w.measured++
		state := strconv.FormatUint(uint64(pid), 10) + ":" + strconv.FormatUint(uint64(hwnd), 16)
		if n := len(w.states); n == 0 || w.states[n-1] != state {
			w.states = append(w.states, state)
		}
		if !containsPid(w.fgPids, pid) {
			w.fgPids = append(w.fgPids, pid)
		}
		if w.enforce && containsPid(w.owned, pid) && !containsPid(w.observed, pid) {
			w.observed = append(w.observed, pid)
		}
	case fgNoWindow:
		w.unmeasured++
	case fgUnreadable:
		w.unmeasured++
		w.unreadable++
	}
}

// recordFrame is the focus-frame callback on macOS.
func (w *foregroundWatch) recordFrame(f macFrame) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.frames = append(w.frames, f)
	if w.enforce && f.owned(w.owned, w.prefix) && f.Pid != nil && !containsPid(w.observed, *f.Pid) {
		w.observed = append(w.observed, *f.Pid)
	}
	if f.Name != nil {
		w.measured++
		if n := len(w.states); n == 0 || w.states[n-1] != *f.Name {
			w.states = append(w.states, *f.Name)
		}
	} else {
		w.unmeasured++
	}
}

// TrackPrimary registers the app's pid as owned; a pid that was already seen in front counts.
func (w *foregroundWatch) TrackPrimary(pid uint32) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if !containsPid(w.owned, pid) {
		w.owned = append(w.owned, pid)
	}
	if w.mode == osMac {
		w.reconcileMacLocked()
	}
	if w.mode == osWindows && w.enforce && containsPid(w.fgPids, pid) && !containsPid(w.observed, pid) {
		w.observed = append(w.observed, pid)
	}
}

// trackPrefix registers the owned executable path (macOS track_prefix).
func (w *foregroundWatch) trackPrefix(executable string) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.prefix = &executable
	w.reconcileMacLocked()
}

func (w *foregroundWatch) reconcileMacLocked() {
	if !w.enforce {
		return
	}
	for _, f := range w.frames {
		if f.owned(w.owned, w.prefix) && f.Pid != nil && !containsPid(w.observed, *f.Pid) {
			w.observed = append(w.observed, *f.Pid)
		}
	}
}

// Report is FocusWatch::report.
func (w *foregroundWatch) Report() FocusReport {
	var after *string
	if w.frontmost != nil {
		after = w.frontmost()
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	unavailable := w.unreadable
	steady := w.measured > 0 && w.unmeasured == 0 && len(w.states) == 1 && unavailable == 0
	if w.mode == osMac {
		steady = steady && len(w.frames) > 0
		if steady {
			first := w.frames[0]
			for _, f := range w.frames {
				if !samePtrU32(f.Pid, first.Pid) || !samePtrStr(f.Executable, first.Executable) {
					steady = false
				}
			}
		}
	}
	observed := append([]uint32(nil), w.observed...)
	registered := true
	var never bool
	switch w.mode {
	case osWindows:
		never = windowsOwnedNeverFrontmost(w.enforce, unavailable, observed)
	case osMac:
		registered = w.prefix != nil
		never = macosOwnedNeverFrontmost(w.enforce, registered, w.measured, w.unmeasured, unavailable, observed)
	default:
		never = !w.enforce
	}
	var failure *string
	if !never {
		s := ownedFailureReason(observed, unavailable, registered, w.unmeasured)
		failure = &s
	}
	unchanged := steady && w.before != nil && after != nil && *w.before == *after
	return FocusReport{
		FrontmostBefore:               w.before,
		FrontmostAfter:                after,
		FrontmostUnchanged:            unchanged,
		FrontmostStates:               append([]string(nil), w.states...),
		OwnedNeverFrontmost:           never,
		OwnedFrontmostPids:            observed,
		FrontmostPidUnavailableSample: unavailable,
		OwnedNeverFrontmostFailure:    failure,
	}
}

func samePtrU32(a, b *uint32) bool { return a == nil && b == nil || a != nil && b != nil && *a == *b }
func samePtrStr(a, b *string) bool { return a == nil && b == nil || a != nil && b != nil && *a == *b }

// Finish is FocusWatch::finish: stop the OS monitor (which takes one last sample), then report.
func (w *foregroundWatch) Finish() FocusReport {
	w.mu.Lock()
	stop := w.stop
	w.stop = nil
	w.mu.Unlock()
	if stop != nil {
		stop()
	}
	return w.Report()
}
