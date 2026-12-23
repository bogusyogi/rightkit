// Package desktopinput is real desktop input for journeys: keys, speaker playback, the pointer,
// screen frames and an own window that takes a paste. No key is sent unless that window (or the
// desktop) has the keyboard focus at that moment.
//
// A test binary that opens a paste target must call Main first in TestMain: the window runs in a
// second process of the same executable.
package desktopinput

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
)

// Key is one keyboard key.
type Key int

// The keys a chord may hold.
const (
	KeyRightControl Key = iota + 1
	KeyLeftControl
	KeyShift
	KeyAlt
	KeySpace
	KeyEscape
	KeyEnter
	KeyF1
	KeyF2
	KeyF3
	KeyF4
	KeyF5
	KeyF6
	KeyF7
	KeyF8
	KeyF9
	KeyF10
	KeyF11
	KeyF12
	KeyF13
	KeyF14
	KeyF15
	KeyF16
	KeyF17
	KeyF18
	KeyF19
	KeyF20
	KeyF21
	KeyF22
	KeyF23
	KeyF24
	KeyFn // macOS only
	KeyA
	KeyB
	KeyC
	KeyD
	KeyE
	KeyF
	KeyG
	KeyH
	KeyI
	KeyJ
	KeyK
	KeyL
	KeyM
	KeyN
	KeyO
	KeyP
	KeyQ
	KeyR
	KeyS
	KeyT
	KeyU
	KeyV
	KeyW
	KeyX
	KeyY
	KeyZ
	Key0
	Key1
	Key2
	Key3
	Key4
	Key5
	Key6
	Key7
	Key8
	Key9
	KeyCommand // Command on macOS, the Windows key on Windows
)

var errUnsupported = errors.New("desktopinput: not supported on this system")

var keyNames = map[string]Key{
	"ctrl": KeyLeftControl, "control": KeyLeftControl, "leftctrl": KeyLeftControl, "leftcontrol": KeyLeftControl,
	"rightctrl": KeyRightControl, "rightcontrol": KeyRightControl,
	"shift": KeyShift, "alt": KeyAlt, "option": KeyAlt,
	"space": KeySpace, "esc": KeyEscape, "escape": KeyEscape, "enter": KeyEnter, "return": KeyEnter,
	"fn": KeyFn, "cmd": KeyCommand, "command": KeyCommand, "win": KeyCommand, "meta": KeyCommand, "super": KeyCommand,
}

// ParseChord reads a chord such as "Ctrl+Shift+Space"; the keys are in the order written.
func ParseChord(text string) ([]Key, error) {
	var keys []Key
	seen := map[Key]bool{}
	for _, part := range strings.Split(text, "+") {
		name := strings.ToLower(strings.TrimSpace(part))
		key, ok := keyNames[name]
		if !ok {
			key, ok = plainKey(name)
		}
		if !ok {
			return nil, fmt.Errorf("desktopinput: chord %q: unknown key %q", text, part)
		}
		if seen[key] {
			return nil, fmt.Errorf("desktopinput: chord %q: key %q twice", text, part)
		}
		seen[key] = true
		keys = append(keys, key)
	}
	return keys, nil
}

func plainKey(name string) (Key, bool) {
	if len(name) == 1 {
		switch c := name[0]; {
		case c >= 'a' && c <= 'z':
			return KeyA + Key(c-'a'), true
		case c >= '0' && c <= '9':
			return Key0 + Key(c-'0'), true
		}
		return 0, false
	}
	digits, ok := strings.CutPrefix(name, "f")
	n, err := strconv.Atoi(digits)
	if !ok || err != nil || n < 1 || n > 24 || strconv.Itoa(n) != digits {
		return 0, false
	}
	return KeyF1 + Key(n-1), true
}
