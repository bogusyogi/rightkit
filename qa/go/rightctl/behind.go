package rightctl

import (
	"fmt"
	"os/exec"
	"regexp"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
)

// frontApp is the process of the app in front of the person at this Mac, or 0 when macOS does not say.
var frontApp = func() int {
	front, err := exec.Command("/usr/bin/lsappinfo", "front").Output()
	if err != nil {
		return 0
	}
	told, err := exec.Command("/usr/bin/lsappinfo", "info", "-only", "pid", strings.TrimSpace(string(front))).Output()
	if err != nil {
		return 0
	}
	return pidIn(string(told))
}

var toldPID = regexp.MustCompile(`\bpid"?\s*=\s*([0-9]+)`)

// pidIn reads both forms: `"pid"=42`, and `pid = 42` among other lines for an app that has no name.
func pidIn(told string) int {
	found := toldPID.FindStringSubmatch(told)
	if found == nil {
		return 0
	}
	pid, _ := strconv.Atoi(found[1])
	return pid
}

// behind looks several times a second which app is in front while a hidden session runs. macOS puts an app in front as it
// starts, hidden window or not, unless its dev entry says otherwise, and that takes the keyboard from the person who works there.
type behind struct {
	mu         sync.Mutex
	seen, ours []int
	stop, done chan struct{}
	once       sync.Once
}

// stayBehind starts to look, on a Mac. Elsewhere it is nil, which every method takes.
func stayBehind() *behind {
	if runtime.GOOS != "darwin" {
		return nil
	}
	return watchFront(300 * time.Millisecond)
}

func watchFront(every time.Duration) *behind {
	b := &behind{stop: make(chan struct{}), done: make(chan struct{})}
	go func() {
		defer close(b.done)
		for {
			b.look()
			select {
			case <-b.stop:
				b.look()
				return
			case <-time.After(every):
			}
		}
	}()
	return b
}

func (b *behind) look() {
	pid := frontApp()
	b.mu.Lock()
	defer b.mu.Unlock()
	if pid > 0 && !slices.Contains(b.seen, pid) {
		b.seen = append(b.seen, pid)
	}
}

// is names a process of the app under test. It may have been in front before its name was known.
func (b *behind) is(pid int) error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.ours = append(b.ours, pid)
	return b.fault()
}

func (b *behind) fault() error {
	for _, pid := range b.ours {
		if slices.Contains(b.seen, pid) {
			return fmt.Errorf("the hidden app came to the front of the person's screen (process %d): attach rightkit-qa-host 0.4.2 or later with attach or attach_in_owner_session", pid)
		}
	}
	return nil
}

// end stops the looking and says whether the app was ever in front.
func (b *behind) end() error {
	if b == nil {
		return nil
	}
	b.once.Do(func() { close(b.stop) })
	<-b.done
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.fault()
}
