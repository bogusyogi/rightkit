package capturejourney

import (
	"context"
	"errors"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	capture "github.com/bogusyogi/rightkit/qa/go/desktopcapture"
	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/owner"
	"github.com/bogusyogi/rightkit/qa/go/pageaudit"
)

// Region takes stills and frame sequences of one fixed screen rectangle, for windows whose own
// screenshot cannot show what is on the screen.
type Region struct {
	J     *CaptureJourney
	Rect  capture.Rect
	Scale float64
	FPS   int
	// Lead is recorded before the trigger and Post after it; frames from Pre before it are judged.
	Lead, Pre, Post time.Duration
	// Limit bounds one recording.
	Limit time.Duration
	// Sequences are the manifests of the transitions so far, without their frames.
	Sequences []map[string]any
}

// Still takes one picture of the region. expected is the size in points the source gives for the
// state. A capture that fails, does not decode or is blank is a problem.
func (r *Region) Still(caseName, state string, obs []capture.Obs, expected *[2]float64, minDistinct int) {
	osName := pageaudit.OsName()
	name := osName + "-" + caseName + "-" + state
	if len(obs) == 0 {
		r.J.Problem(fmt.Sprintf("%s %s: no overlay window to capture", caseName, state))
		return
	}
	at := time.Now().UnixMilli()
	frames, err := desktopinput.RecordFrames(context.Background(), desktopinput.FrameOptions{
		Region: r.Rect, Every: time.Second / time.Duration(r.FPS), For: time.Nanosecond, Dir: r.J.Root, Prefix: name,
	})
	if err != nil || len(frames) == 0 {
		r.J.Problem(fmt.Sprintf("%s %s: screen capture: %d frames, %v", caseName, state, len(frames), err))
		return
	}
	file := filepath.Join(r.J.Root, name+".png")
	if err := os.Rename(frames[0].Path, file); err != nil {
		r.J.Problem(fmt.Sprintf("%s %s: keep the capture: %v", caseName, state, err))
		return
	}
	var expectedPoints any
	if expected != nil {
		expectedPoints = []float64{expected[0], expected[1]}
	}
	row := map[string]any{
		"case":                  osName + "/" + caseName,
		"state":                 state,
		"file":                  filepath.Base(file),
		"timestamp_unix_ms":     at,
		"rect_points":           obs[0].Rect.ToJSON(),
		"region_points":         r.Rect.ToJSON(),
		"scale_reported_by_app": finite(obs[0].Scale),
		"scale_factor":          r.Scale,
		"expected_size_points":  expectedPoints,
	}
	var stats pngStats
	data, err := os.ReadFile(file)
	if err == nil {
		stats, err = analysePng(data)
	}
	if err != nil {
		r.J.Problem(fmt.Sprintf("%s %s: PNG unreadable: %v", caseName, state, err))
	} else {
		hash := fnv64(data)
		row["hash"] = fmt.Sprintf("%016x", hash)
		row["png"] = stats.toJSON()
		if expected != nil {
			row["matches_expected_size"] = math.Abs(float64(stats.Width)/r.Scale-expected[0]) <= 4 &&
				math.Abs(float64(stats.Height)/r.Scale-expected[1]) <= 4
		}
		if stats.isBlank(minDistinct) {
			r.J.Problem(fmt.Sprintf("%s %s: blank capture (%d colours, %.1f%% visible)",
				caseName, state, stats.Distinct, stats.VisibleFraction*100))
		}
		r.J.Hashes = append(r.J.Hashes, CaptureHash{Name: caseName + "-" + state, Hash: hash})
	}
	r.J.Stills = append(r.J.Stills, row)
}

var errRecorded = errors.New("the recording reached its end after the trigger")

// Transition records the region around trigger, judges the frames and writes their manifest.
func (r *Region) Transition(t owner.TB, id, title string, trigger func() error) {
	t.Helper()
	osName := pageaudit.OsName()
	name := id + "-" + title
	dir := filepath.Join(r.J.Root, osName+"-"+name)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		r.J.Problem(fmt.Sprintf("%s: sequence failed: %v", name, err))
		return
	}
	ctx, cancel := context.WithCancelCause(context.Background())
	var frames []desktopinput.Frame
	var recordErr error
	done := make(chan struct{})
	go func() {
		defer close(done)
		frames, recordErr = desktopinput.RecordFrames(ctx, desktopinput.FrameOptions{
			Region: r.Rect, Every: time.Second / time.Duration(r.FPS), For: r.Limit, Dir: dir, Prefix: "frame",
		})
	}()
	defer func() {
		cancel(nil)
		<-done
	}()
	time.Sleep(r.Lead)
	sent := time.Now()
	triggerErr := trigger()
	returned := time.Now()
	time.Sleep(r.Post)
	cancel(errRecorded)
	<-done

	if recordErr != nil && !errors.Is(recordErr, errRecorded) {
		r.J.Problem(fmt.Sprintf("%s: sequence failed: %v", name, recordErr))
	}
	shots := []Shot{}
	for _, frame := range frames {
		if !frame.At.Before(sent.Add(-r.Pre)) {
			shots = append(shots, Shot{Path: frame.Path, At: frame.At})
		}
	}
	verdict := JudgeSequence(Sequence{
		Name: name, Method: "screen pictures of the fixed region", TargetFPS: r.FPS,
		Pre: r.Pre, Post: r.Post,
		TriggerSent: sent, TriggerReturned: returned, TriggerError: triggerErr, Shots: shots,
	})
	for _, problem := range verdict.Problems {
		r.J.Problem(problem)
	}
	manifest := verdict.Manifest
	manifest["os"] = osName
	manifest["region_points"] = r.Rect.ToJSON()
	manifest["scale"] = r.Scale
	windows := []any{}
	for _, window := range r.J.Obs {
		windows = append(windows, window.Rect.ToJSON())
	}
	manifest["window_rects_before_trigger_points"] = windows
	if err := appdriver.WriteJSON(dir, "manifest.json", manifest); err != nil {
		t.Fatalf("write sequence manifest: %v", err)
	}
	brief := map[string]any{}
	for key, value := range manifest {
		if key != "frames" {
			brief[key] = value
		}
	}
	r.Sequences = append(r.Sequences, brief)
}

// RegionAbove is the fixed rectangle of width by height centred over the window label of obs, ending
// below its bottom edge, with that window's scale.
func RegionAbove(t owner.TB, obs []capture.Obs, label string, width, height, below float64) (capture.Rect, float64) {
	t.Helper()
	for _, window := range obs {
		if window.Label != label {
			continue
		}
		cx, _ := window.Rect.Center()
		bottom := window.Rect.Y + window.Rect.H + below
		scale := window.Scale
		if scale <= 0 {
			scale = 1
		}
		return capture.Rect{X: math.Max(cx-width/2, 0), Y: math.Max(bottom-height, 0), W: width, H: height}, scale
	}
	t.Fatalf("%s region", label)
	return capture.Rect{}, 0
}
