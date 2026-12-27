package pageaudit

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
)

// camera is a window of 900 by 560 whose page controls are what controls says and whose pictures hold picture.
type camera struct {
	dir, controls string
	// picture is what each picture holds; empty writes no file.
	picture string
}

func (c camera) Do(method string, _ map[string]any) (json.RawMessage, error) {
	switch method {
	case "set_viewport":
		return json.RawMessage(`{"innerWidth":900,"innerHeight":560,"settled":true,"placementTimedOut":false}`), nil
	case "wait":
		return json.RawMessage(`{"matched":true}`), nil
	case "dom":
		return json.RawMessage(c.controls), nil
	}
	return json.RawMessage(`{}`), nil
}
func (camera) WaitFor(map[string]any, time.Duration) {}
func (camera) Click(string)                          {}
func (camera) Wait(string, string, time.Duration)    {}
func (c camera) Evidence() string                    { return c.dir }
func (c camera) Screenshot(name string) {
	if c.picture == "" {
		return
	}
	if err := os.WriteFile(filepath.Join(c.dir, name+".png"), []byte(c.picture), 0o600); err != nil {
		panic(err)
	}
}

const (
	inside  = `{"count":1,"matches":[{"text":"Save","visible":true,"box":[10,0,100,20]}]}`
	clipped = `{"count":1,"matches":[{"text":"Save","visible":true,"box":[880,0,100,20]}]}`
)

type recorder struct {
	testing.TB
	failure string
}

func (r *recorder) Helper()             {}
func (r *recorder) Logf(string, ...any) {}
func (r *recorder) Failed() bool        { return r.failure != "" }
func (r *recorder) Errorf(format string, args ...any) {
	r.failure += fmt.Sprintf(format, args...) + "\n"
}
func (r *recorder) Fatalf(format string, args ...any) {
	r.failure += fmt.Sprintf(format, args...)
	runtime.Goexit()
}

func record(walk func(t testing.TB)) string {
	r := &recorder{}
	done := make(chan struct{})
	go func() {
		defer close(done)
		walk(r)
	}()
	<-done
	return r.failure
}

func sizes(pages []string, area string, s camera) (string, []string) {
	var names []string
	sweep := SizeSweep{Shell: appdriver.Shell{Ready: "#shell"}, Area: area, Pages: pages, Sizes: [][2]uint32{{900, 560}}, Reach: 100}
	failure := record(func(t testing.TB) {
		sweep.Run(t, s, func(name string, _ []string) { names = append(names, name) })
	})
	return failure, names
}

func TestASizeSweepNamesItsPictures(t *testing.T) {
	s := camera{dir: t.TempDir(), controls: inside, picture: "png"}
	for area, want := range map[string][]string{
		"":    {"900x560-home", "900x560-home-bottom"},
		"hub": {"900x560-hub-home", "900x560-hub-home-bottom"},
	} {
		if failure, names := sizes([]string{"home"}, area, s); failure != "" || !slices.Equal(names, want) {
			t.Errorf("area %q: failure %q, pictures %q", area, failure, names)
		}
	}
}

func TestASizeSweepRefusesWhatItCannotPass(t *testing.T) {
	pages := []string{"home"}
	if failure, _ := sizes(nil, "", camera{dir: t.TempDir(), controls: inside, picture: "png"}); !strings.Contains(failure, "look at nothing") {
		t.Errorf("no page: %q", failure)
	}
	failure, names := sizes(pages, "", camera{dir: t.TempDir(), controls: clipped, picture: "png"})
	if !strings.Contains(failure, "leave the window sideways") || len(names) != 2 {
		t.Errorf("a clipped control fails the run and the walk goes on: %q after %q", failure, names)
	}
	if failure, _ := sizes(pages, "", camera{dir: t.TempDir(), controls: inside}); !strings.Contains(failure, "is empty") {
		t.Errorf("a missing picture: %q", failure)
	}
	none := camera{dir: t.TempDir(), controls: `{"count":0,"matches":[]}`, picture: "png"}
	if failure, _ := sizes(pages, "", none); !strings.Contains(failure, "the page home") || !strings.Contains(failure, "matches no control") {
		t.Errorf("no control: %q", failure)
	}
	hidden := camera{dir: t.TempDir(), controls: `{"count":1,"matches":[{"text":"Save","visible":false,"box":[10,0,100,20]}]}`, picture: "png"}
	if failure, _ := sizes(pages, "", hidden); !strings.Contains(failure, "matches no control") {
		t.Errorf("only a hidden control: %q", failure)
	}
	stale := SizeSweep{Shell: appdriver.Shell{Ready: "#shell"}, Pages: pages, NoControls: map[string]string{"home": "text"}, Sizes: [][2]uint32{{900, 560}}, Reach: 100}
	shown := camera{dir: t.TempDir(), controls: inside, picture: "png"}
	if failure := record(func(t testing.TB) { stale.Run(t, shown, func(string, []string) {}) }); !strings.Contains(failure, "declared to have no control and has") {
		t.Errorf("a declared page with a control: %q", failure)
	}
	for want, declared := range map[string]map[string]string{
		"":              {"home": "a page of text"},
		"give a reason": {"home": ""},
		"one of the":    {"settings": "not swept"},
	} {
		sweep := SizeSweep{Shell: appdriver.Shell{Ready: "#shell"}, Pages: pages, NoControls: declared, Sizes: [][2]uint32{{900, 560}}, Reach: 100}
		failure := record(func(t testing.TB) { sweep.Run(t, none, func(string, []string) {}) })
		if (want == "") != (failure == "") || !strings.Contains(failure, want) {
			t.Errorf("declared %v: %q", declared, failure)
		}
	}
}

func TestAThemeSweepRefusesNoPageAndAMissingPicture(t *testing.T) {
	for want, sweep := range map[string]ThemeSweep{
		"look at nothing": {},
		"is empty":        {Shell: appdriver.Shell{Ready: "#shell", Within: time.Second}, Pages: []string{"home"}, Bottom: 100},
	} {
		s := camera{dir: t.TempDir(), controls: inside}
		if failure := record(func(t testing.TB) { sweep.Run(t, s, "os", 900, 560) }); !strings.Contains(failure, want) {
			t.Errorf("want %q: %q", want, failure)
		}
	}
}
