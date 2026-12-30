package rightctl

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
)

// behind watches the screen while a hidden session runs. The person at this computer works there: the app under test may not come
// to the front, which takes the keyboard, and may not show a window of any kind, a pill or a helper's included. What it sees of
// the app it ends at once, and the session fails.
type behind struct {
	mu    sync.Mutex
	saw   error
	stop  chan struct{}
	done  chan struct{}
	once  sync.Once
	ended func(pid int)
}

// sighting is one thing of the app that a person could see.
type sighting struct {
	pid  int
	what string
}

// stayBehind watches for the programs in exe's folder until end. A screen that cannot be watched is an error: then nobody would know.
func stayBehind(exe string) (*behind, error) {
	if watchScreen == nil {
		return nil, nil
	}
	return startBehind(appFolder(exe), watchScreen, func(pid int) {
		if process, err := os.FindProcess(pid); err == nil {
			_ = process.Kill()
		}
	})
}

// watchScreen calls ready once, then see for each sighting, until stop closes. It is nil where hidden runs have no screen.
type screenWatch func(folder string, ready func(), see func(sighting), stop <-chan struct{}) error

func startBehind(folder string, watch screenWatch, ended func(pid int)) (*behind, error) {
	b := &behind{stop: make(chan struct{}), done: make(chan struct{}), ended: ended}
	ready := make(chan struct{})
	var once sync.Once
	go func() {
		defer close(b.done)
		err := watch(folder, func() { once.Do(func() { close(ready) }) }, b.see, b.stop)
		select {
		case <-b.stop:
		default:
			if err == nil {
				err = fmt.Errorf("it ended")
			}
			b.note(fmt.Errorf("the screen was not watched to the end of the hidden session: %w", err))
		}
	}()
	select {
	case <-ready:
		return b, nil
	case <-b.done:
		return nil, b.fault()
	}
}

func (b *behind) note(err error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.saw == nil {
		b.saw = err
	}
}

func (b *behind) see(s sighting) {
	b.note(fmt.Errorf("the hidden app was on the person's screen, so it was ended: %s (process %d)", s.what, s.pid))
	b.ended(s.pid)
}

func (b *behind) fault() error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.saw
}

// end stops the watch and says what it saw.
func (b *behind) end() error {
	if b == nil {
		return nil
	}
	b.once.Do(func() { close(b.stop) })
	<-b.done
	return b.fault()
}

// appFolder is where the app's own programs are: its outermost bundle on a Mac, else the folder of exe.
func appFolder(exe string) string {
	if real, err := filepath.EvalSymlinks(exe); err == nil {
		exe = real
	}
	folder := filepath.Dir(exe)
	for at := folder; at != filepath.Dir(at); at = filepath.Dir(at) {
		if strings.HasSuffix(at, ".app") {
			folder = at
		}
	}
	return folder
}
