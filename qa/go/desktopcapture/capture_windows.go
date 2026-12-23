//go:build windows

package desktopcapture

import (
	"bytes"
	_ "embed"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"

	"github.com/bogusyogi/rightkit/qa/go/desktopwin"
)

var procGetCursorPos = syscall.NewLazyDLL("user32.dll").NewProc("GetCursorPos")

// PointerPosition is the pointer in screen pixels.
func PointerPosition() (float64, float64, bool) {
	var point struct{ x, y int32 }
	ok, _, _ := procGetCursorPos.Call(uintptr(unsafe.Pointer(&point)))
	if ok == 0 {
		return 0, 0, false
	}
	return float64(point.x), float64(point.y), true
}

// MovePointer moves the real cursor, then lets hover handling see it.
func MovePointer(x, y float64) error {
	return desktopwin.MoveTo(int(x), int(y))
}

// With -Single 1 the script writes -Out and exits; otherwise it captures every -IntervalMs into
// -Dir, logs index,file,epoch_ms_before,epoch_ms_after_copy to frames.csv, writes ready.txt once
// set up and stops when stop.txt appears.
//
//go:embed grab.ps1
var grabScript []byte

func startGrab(dir string, stderr io.Writer, args ...string) (*exec.Cmd, error) {
	script := filepath.Join(dir, "grab.ps1")
	if err := os.WriteFile(script, grabScript, 0o644); err != nil {
		return nil, fmt.Errorf("write grab.ps1: %w", err)
	}
	cmd := exec.Command("powershell.exe", append([]string{
		"-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script,
	}, args...)...)
	// CREATE_NO_WINDOW: no console flashes on the owner's screen.
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: 0x08000000}
	cmd.Stderr = stderr
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("powershell: %w", err)
	}
	return cmd, nil
}

// regionArgs is the region in physical pixels.
func regionArgs(g *Grabber) []string {
	s := 1.0
	if g.Scale > 0 {
		s = g.Scale
	}
	px := func(v float64) string { return strconv.FormatInt(int64(math.Round(v*s)), 10) }
	return []string{"-X", px(g.Region.X), "-Y", px(g.Region.Y), "-W", px(g.Region.W), "-H", px(g.Region.H)}
}

func grabOnce(g *Grabber, path string) ([]string, error) {
	dir := filepath.Dir(path)
	var stderr bytes.Buffer
	cmd, err := startGrab(dir, &stderr, append(regionArgs(g),
		"-Dir", dir, "-Out", path, "-IntervalMs", "0", "-Single", "1")...)
	if err != nil {
		return nil, err
	}
	waitErr := cmd.Wait()
	info, statErr := os.Stat(path)
	if waitErr != nil || statErr != nil || !info.Mode().IsRegular() {
		return nil, fmt.Errorf("region capture failed (%v): %s", cmd.ProcessState, strings.TrimSpace(stderr.String()))
	}
	return []string{path}, nil
}

// Sequence captures frames at fps from preMs before trigger to postMs after it. trigger is called
// once preMs has passed; frame times are relative to the moment it was sent.
func Sequence(g *Grabber, dir string, preMs, postMs uint64, fps uint32, trigger func() error) (*SeqResult, error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, fmt.Errorf("%s: %w", dir, err)
	}
	for _, stale := range []string{"ready.txt", "stop.txt", "frames.csv"} {
		// A file left from an earlier run would be read as this run's.
		if err := os.Remove(filepath.Join(dir, stale)); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return nil, fmt.Errorf("remove stale %s: %w", stale, err)
		}
	}
	interval := 1000 / max(fps, 1)
	// -Out is a placeholder, never empty: Windows PowerShell 5.1 can drop an empty argument.
	cmd, err := startGrab(dir, nil, append(regionArgs(g),
		"-Dir", dir, "-Out", "none", "-IntervalMs", strconv.FormatUint(uint64(interval), 10), "-Single", "0")...)
	if err != nil {
		return nil, err
	}
	stop := filepath.Join(dir, "stop.txt")
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	// waitOrKill returns the script's exit error, or an error when it had to be killed.
	waitOrKill := func(bound time.Duration) error {
		select {
		case err := <-exited:
			return err
		case <-time.After(bound):
			killErr := cmd.Process.Kill()
			waitErr := <-exited
			return fmt.Errorf("the capture script did not stop within %v (kill: %v, exit: %v)", bound, killErr, waitErr)
		}
	}
	stopped := false
	// Cleanup when trigger panics or ends the test, or the script never became ready.
	defer func() {
		if !stopped {
			if err := os.WriteFile(stop, []byte("stop"), 0o644); err != nil {
				fmt.Fprintf(os.Stderr, "stop file: %v\n", err)
			}
			if err := waitOrKill(5 * time.Second); err != nil {
				fmt.Fprintf(os.Stderr, "capture script: %v\n", err)
			}
		}
	}()
	// PowerShell compiles its helper before the first frame; start the clock once it is ready.
	ready := time.Now()
	for {
		if info, err := os.Stat(filepath.Join(dir, "ready.txt")); err == nil && info.Mode().IsRegular() {
			break
		}
		if time.Since(ready) > 30*time.Second {
			return nil, errors.New("the capture script never became ready")
		}
		time.Sleep(50 * time.Millisecond)
	}
	time.Sleep(time.Duration(preMs) * time.Millisecond)
	sentEpoch := int64(NowUnixMs())
	sent := time.Now()
	outcome := trigger()
	returned := time.Since(sent).Milliseconds()
	time.Sleep(time.Duration(postMs)*time.Millisecond - time.Since(sent))
	stopped = true
	if err := os.WriteFile(stop, []byte("stop"), 0o644); err != nil {
		return nil, fmt.Errorf("stop file: %w (%v)", err, waitOrKill(0))
	}
	if err := waitOrKill(15 * time.Second); err != nil {
		return nil, fmt.Errorf("capture script: %w", err)
	}
	csv, err := os.ReadFile(filepath.Join(dir, "frames.csv"))
	if err != nil {
		return nil, fmt.Errorf("frames.csv: %w", err)
	}
	frames := []FrameRec{}
	for _, line := range strings.Split(string(csv), "\n") {
		parts := strings.Split(strings.TrimSpace(line), ",")
		if len(parts) < 4 {
			continue
		}
		index, e1 := strconv.ParseUint(parts[0], 10, 32)
		before, e2 := strconv.ParseInt(parts[2], 10, 64)
		after, e3 := strconv.ParseInt(parts[3], 10, 64)
		if e1 != nil || e2 != nil || e3 != nil {
			continue
		}
		frames = append(frames, FrameRec{Index: int(index), File: parts[1], StartMs: before - sentEpoch, EndMs: after - sentEpoch})
	}
	return &SeqResult{Frames: frames, TriggerReturnedMs: returned, TriggerError: errorText(outcome)}, nil
}
