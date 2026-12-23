//go:build windows

package desktopwin

import (
	"crypto/rand"
	_ "embed"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

//go:embed paste_target.ps1
var pasteTargetScript []byte

//go:embed play_wav.ps1
var playWavScript []byte

const (
	keyD           uint16 = 0x44
	chordHoldMs    uint64 = 80
	desktopImage          = "explorer.exe"
	desktopWait           = 4 * time.Second
	desktopPollMs  uint64 = 200
	createNoWindow        = 0x08000000
)

// hidden starts program without a console. HideWindow is not set: it would also hide the first
// window the child shows, which is the paste target's form.
func hidden(program string, args ...string) *exec.Cmd {
	cmd := exec.Command(program, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: createNoWindow}
	return cmd
}

func powershell(script string, args ...string) *exec.Cmd {
	return hidden("powershell.exe", append([]string{
		"-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script,
	}, args...)...)
}

// ForegroundImage is the lower-case image name of the process that owns the foreground window;
// false when it cannot be read.
func ForegroundImage() (string, bool) {
	hwnd, _, _ := procGetForegroundWindow.Call()
	if hwnd == 0 {
		return "", false
	}
	pid := ownerPid(hwnd)
	if pid == 0 {
		return "", false
	}
	out, err := hidden("tasklist.exe", "/FI", fmt.Sprintf("PID eq %d", pid), "/FO", "CSV", "/NH").Output()
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		return "", false
	}
	first, _, _ := strings.Cut(strings.ToLower(string(out)), ",")
	return strings.Trim(strings.TrimSpace(first), `"`), true
}

func desktopHasForeground() bool {
	deadline := time.Now().Add(desktopWait)
	for time.Now().Before(deadline) {
		if image, ok := ForegroundImage(); ok && image == desktopImage {
			return true
		}
		pause(desktopPollMs)
	}
	return false
}

// DesktopHold restores the windows Win+D hid when closed.
type DesktopHold struct{ toggled bool }

// Close restores the hidden windows.
func (h *DesktopHold) Close() {
	if !h.toggled {
		return
	}
	h.toggled = false
	if err := PressChord([]uint16{VKLWin, keyD}, chordHoldMs); err != nil {
		fmt.Fprintf(os.Stderr, "restore the windows hidden by Win+D: %v\n", err)
	}
}

// FocusDesktop gives the desktop the foreground with Win+D.
func FocusDesktop() (*DesktopHold, error) {
	hold := &DesktopHold{}
	for range 2 {
		if err := PressChord([]uint16{VKLWin, keyD}, chordHoldMs); err != nil {
			hold.Close()
			return nil, fmt.Errorf("press Win+D: %w", err)
		}
		hold.toggled = !hold.toggled
		if desktopHasForeground() {
			return hold, nil
		}
	}
	image, ok := ForegroundImage()
	hold.Close()
	if !ok {
		image = "unknown"
	}
	return nil, fmt.Errorf("the desktop did not take the foreground after Win+D: %q", image)
}

func removeIfPresent(path string) {
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		fmt.Fprintf(os.Stderr, "remove %s: %v\n", path, err)
	}
}

// PasteTarget is a foreground window with one text box, whose content the journey reads back.
type PasteTarget struct {
	window             *exec.Cmd
	script, out, ready string
}

// OpenPasteTarget opens the window titled title; its temp files start with filePrefix. It fails the
// test unless the window becomes the foreground window. Call `defer target.Close()`.
func OpenPasteTarget(t owner.TB, sc *owner.Scenario, title, filePrefix, label string) *PasteTarget {
	t.Helper()
	base := filepath.Join(os.TempDir(), fmt.Sprintf("%s-paste-%d-%s", filePrefix, os.Getpid(), label))
	target := &PasteTarget{script: base + ".ps1", out: base + ".txt", ready: base + ".txt.ready"}
	// A ready or text file left from an earlier run would pass for this window's.
	for _, path := range []string{target.out, target.ready} {
		if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
			t.Fatalf("remove stale %s: %v", path, err)
		}
	}
	if err := os.WriteFile(target.script, pasteTargetScript, 0o600); err != nil {
		t.Fatalf("write %s: %v", target.script, err)
	}
	opened := false
	defer func() {
		if !opened {
			target.Close()
		}
	}()
	window := powershell(target.script, "-Out", target.out, "-Title", title)
	if err := window.Start(); err != nil {
		t.Fatalf("start the paste target window: %v", err)
	}
	target.window = window
	foreground := liveapp.WaitUntil(t, "the paste target window did not open within 30 s", 30*time.Second,
		func() (string, bool, error) {
			text, err := os.ReadFile(target.ready)
			if err != nil || strings.TrimSpace(string(text)) == "" {
				return "", false, nil
			}
			return strings.TrimSpace(string(text)), true, nil
		})
	sc.Note(fmt.Sprintf("%s: paste target foreground %s", label, foreground))
	if foreground != "True" {
		t.Fatalf("the paste target window did not become the foreground window: %q", foreground)
	}
	opened = true
	return target
}

// WaitPasted waits for at least floor words containing word in the text box.
func (p *PasteTarget) WaitPasted(t owner.TB, floor int, word string) string {
	t.Helper()
	pasted := liveapp.WaitUntil(t, "the pasted transcript in the paste target's text box", 10*time.Second,
		func() (string, bool, error) {
			raw, err := os.ReadFile(p.out)
			// No file yet is an empty text box.
			if err != nil && !errors.Is(err, fs.ErrNotExist) {
				return "", false, err
			}
			text := string(raw)
			if len(strings.Fields(text)) >= floor && strings.Contains(strings.ToLower(text), word) {
				return text, true, nil
			}
			return "", false, fmt.Errorf("the text box holds: %q", text)
		})
	return strings.TrimSpace(pasted)
}

// Close ends the window and removes the temp files.
func (p *PasteTarget) Close() {
	if p.window != nil {
		if err := p.window.Process.Kill(); err != nil {
			fmt.Fprintf(os.Stderr, "paste target kill: %v\n", err)
		}
		// Wait reports the kill as an exit error.
		var exit *exec.ExitError
		if err := p.window.Wait(); err != nil && !errors.As(err, &exit) {
			fmt.Fprintf(os.Stderr, "paste target wait: %v\n", err)
		}
		p.window = nil
	}
	for _, path := range []string{p.script, p.out, p.ready} {
		removeIfPresent(path)
	}
}

// PlayWavOnSpeakers plays wav on the default speakers at level (0 to 1), unmuted, and restores
// both.
func PlayWavOnSpeakers(wav string, level float32) error {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return err
	}
	script := filepath.Join(os.TempDir(), "rightkit-qa-play-"+hex.EncodeToString(id[:])+".ps1")
	if err := os.WriteFile(script, playWavScript, 0o600); err != nil {
		return fmt.Errorf("write %s: %w", script, err)
	}
	defer removeIfPresent(script)
	return powershell(script, "-Wav", wav, "-Level", strconv.FormatFloat(float64(level), 'f', -1, 32)).Run()
}
