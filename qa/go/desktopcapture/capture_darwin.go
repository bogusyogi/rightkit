//go:build darwin

package desktopcapture

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
)

// CoreGraphics window list for one pid: option 1 is on-screen only, 16 excludes desktop elements.
const windowsJXA = `
ObjC.import('CoreGraphics');
const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1 | 16, 0)));
JSON.stringify(all.filter(w => w.kCGWindowOwnerPID === __PID__).map(w => ({
  id: w.kCGWindowNumber, layer: w.kCGWindowLayer, alpha: w.kCGWindowAlpha,
  x: w.kCGWindowBounds.X, y: w.kCGWindowBounds.Y, w: w.kCGWindowBounds.Width, h: w.kCGWindowBounds.Height
})));
`

func jxa(script string) (stdout, stderr string, err error) {
	var out, errOut strings.Builder
	cmd := exec.Command("osascript", "-l", "JavaScript", "-e", script)
	cmd.Stdout, cmd.Stderr = &out, &errOut
	err = cmd.Run()
	return out.String(), strings.TrimSpace(errOut.String()), err
}

// ObserveWindows is the native overlay windows of process pid now, as filter keeps them.
// The zero filter means DefaultWindowFilter; taken literally it would keep no window.
func ObserveWindows(pid uint32, filter WindowFilter) ([]Obs, error) {
	if filter == (WindowFilter{}) {
		filter = DefaultWindowFilter()
	}
	out, stderr, err := jxa(strings.ReplaceAll(windowsJXA, "__PID__", strconv.FormatUint(uint64(pid), 10)))
	if err != nil {
		return nil, fmt.Errorf("window list failed: %v: %s", err, stderr)
	}
	return ParseWindowList(out, filter)
}

// PointerPosition is the pointer in points, origin top-left of the primary display.
func PointerPosition() (float64, float64, bool) {
	out, stderr, err := jxa("ObjC.import('AppKit'); const l = $.NSEvent.mouseLocation; const h = $.NSScreen.screens.objectAtIndex(0).frame.size.height; JSON.stringify([l.x, h - l.y]);")
	if err != nil {
		fmt.Fprintf(os.Stderr, "pointer position: %v: %s\n", err, stderr)
		return 0, 0, false
	}
	var v []float64
	if json.Unmarshal([]byte(strings.TrimSpace(out)), &v) != nil || len(v) < 2 {
		return 0, 0, false
	}
	return v[0], v[1], true
}

// MovePointer warps the cursor and posts a mouse-moved event, because a tracking area reacts to
// events, not to a warp alone. Needs the Accessibility permission.
func MovePointer(x, y float64) error {
	script := fmt.Sprintf("ObjC.import('CoreGraphics'); const p = { x: %s, y: %s }; $.CGWarpMouseCursorPosition(p); $.CGAssociateMouseAndMouseCursorPosition(1); $.CGEventPost(0, $.CGEventCreateMouseEvent(null, 5, p, 0)); 'ok';",
		strconv.FormatFloat(x, 'f', -1, 64), strconv.FormatFloat(y, 'f', -1, 64))
	if _, stderr, err := jxa(script); err != nil {
		return fmt.Errorf("pointer move failed: %v: %s", err, stderr)
	}
	return nil
}

func numbered(path string, k int) string {
	if k == 0 {
		return path
	}
	stem := strings.TrimSuffix(filepath.Base(path), filepath.Ext(path))
	return filepath.Join(filepath.Dir(path), fmt.Sprintf("%s-w%d.png", stem, k))
}

func grabWindow(id uint64, path string) error {
	var stderr strings.Builder
	cmd := exec.Command("screencapture", "-x", "-o", "-l", strconv.FormatUint(id, 10), path)
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return fmt.Errorf("screencapture -l %d exited %v: %s (Screen Recording permission for the test runner?)",
			id, err, strings.TrimSpace(stderr.String()))
	}
	if info, err := os.Stat(path); err != nil || info.Size() == 0 {
		return fmt.Errorf("screencapture -l %d wrote no file (window closed, or no Screen Recording permission)", id)
	}
	return nil
}

func grabOnce(g *Grabber, path string) ([]string, error) {
	if len(g.Windows) == 0 {
		return nil, errNoWindow
	}
	files := []string{}
	for k, id := range g.Windows {
		file := numbered(path, k)
		if err := grabWindow(id, file); err != nil {
			return nil, err
		}
		files = append(files, file)
	}
	return files, nil
}

// Sequence captures frames at fps from preMs before trigger to postMs after it, one screencapture
// per frame. trigger is called once preMs has passed; frame times are relative to the moment it
// was sent.
func Sequence(g *Grabber, dir string, preMs, postMs uint64, fps uint32, trigger func() error) (*SeqResult, error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, fmt.Errorf("%s: %w", dir, err)
	}
	if len(g.Windows) == 0 {
		return nil, errNoWindow
	}
	start := time.Now()
	total := preMs + postMs
	interval := 1000 / float64(max(fps, 1))
	windows := slices.Clone(g.Windows)
	var mu sync.Mutex
	var workers sync.WaitGroup
	frames := []FrameRec{}
	scheduled := make(chan struct{})
	go func() {
		defer close(scheduled)
		for index := 1; ; index++ {
			dueMs := uint64(float64(index-1) * interval)
			if dueMs > total {
				break
			}
			time.Sleep(time.Until(start.Add(time.Duration(dueMs) * time.Millisecond)))
			workers.Add(1)
			go func() {
				defer workers.Done()
				started := time.Since(start).Milliseconds()
				name := fmt.Sprintf("frame-%04d.png", index)
				message := ""
				for k, id := range windows {
					if err := grabWindow(id, numbered(filepath.Join(dir, name), k)); err != nil {
						message = err.Error()
						break
					}
				}
				ended := time.Since(start).Milliseconds()
				mu.Lock()
				defer mu.Unlock()
				frames = append(frames, FrameRec{Index: index, File: name, StartMs: started, EndMs: ended, Error: message})
			}()
		}
		workers.Wait()
	}()
	time.Sleep(time.Duration(preMs) * time.Millisecond)
	sent := time.Since(start).Milliseconds()
	outcome := trigger()
	returned := time.Since(start).Milliseconds()
	<-scheduled
	slices.SortFunc(frames, func(a, b FrameRec) int { return a.Index - b.Index })
	for i := range frames {
		frames[i].StartMs -= sent
		frames[i].EndMs -= sent
	}
	return &SeqResult{Frames: frames, TriggerReturnedMs: returned - sent, TriggerError: errorText(outcome)}, nil
}
