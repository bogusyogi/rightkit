// Package capturejourney is the Go form of capture_journey.rs: settle polling, stills with PNG
// checks, frame sequences with manifest and validity checks, a duplicate-capture check and the
// index file. Problems are recorded rather than stopping at the first one.
package capturejourney

import (
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"

	capture "github.com/bogusyogi/rightkit/qa/go/desktopcapture"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
	"github.com/bogusyogi/rightkit/qa/go/pageaudit"
)

// Settle waits until accept holds for streak consecutive polls with an unchanged signature, and
// (with a non-nil from) the signature differs from it. observe reads the overlay windows now.
// Fails the test at timeout, naming the last observation.
func Settle(t owner.TB, what string, from *capture.Sig, accept func([]capture.Obs) bool, streak int,
	timeout time.Duration, observe func() ([]capture.Obs, error)) []capture.Obs {
	t.Helper()
	var last *capture.Sig
	run := 0
	return liveapp.WaitUntil(t, what, timeout, func() ([]capture.Obs, bool, error) {
		obs, err := observe()
		if err != nil {
			return nil, false, err
		}
		now := capture.SigOf(obs)
		usable := accept(obs) && (from == nil || !slices.Equal(now, *from))
		switch {
		case usable && last != nil && slices.Equal(*last, now):
			run++
		case usable:
			run = 1
		default:
			run = 0
		}
		if usable && run >= streak {
			return obs, true, nil
		}
		need := "any"
		if from != nil {
			need = fmt.Sprintf("%v", *from)
		}
		seen := fmt.Errorf("observed %v, need change from %s", now, need)
		last = nil
		if usable {
			last = &now
		}
		return nil, false, seen
	})
}

// ParkPoint is where to park the pointer so it is away from an overlay pill (its settled idle
// window): Windows the top-left corner, macOS well above the overlay.
func ParkPoint(pill capture.Rect) (float64, float64) {
	if runtime.GOOS == "windows" {
		return 20, 20
	}
	cx, _ := pill.Center()
	return cx, math.Max(pill.Y-400, 80)
}

// CaptureJourney is a native-overlay capture journey in progress.
type CaptureJourney struct {
	// Sc is the scenario whose evidence folder receives the captures.
	Sc   *owner.Scenario
	Root string
	// Fixed is the Windows capture region and the app's scale (capture.FixedRegion).
	Fixed *capture.Region
	// Obs are the overlay windows as last observed.
	Obs       []capture.Obs
	Stills    []map[string]any
	Sequences []map[string]any
	Hashes    []CaptureHash
	Problems  []string
	// LastDims is the previous still's pixel size (macOS: two states must not share it).
	LastDims *[2]int
	Fps      uint32
}

// CaptureHash is the file hash of one first-window still.
type CaptureHash struct {
	Name string
	Hash uint64
}

// NewCaptureJourney writes into sc's evidence folder, capturing sequences at fps.
func NewCaptureJourney(sc *owner.Scenario, fps uint32) *CaptureJourney {
	return &CaptureJourney{
		Sc: sc, Root: sc.Dir(), Fps: fps,
		Stills: []map[string]any{}, Sequences: []map[string]any{}, Problems: []string{},
	}
}

// Problem records and prints a problem.
func (j *CaptureJourney) Problem(text string) {
	fmt.Fprintf(os.Stderr, "PROBLEM %s\n", text)
	j.Problems = append(j.Problems, text)
}

func finite(v float64) any {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return nil
	}
	return v
}

// Still takes one still of obs. expected is the size in points the source gives for the state
// (recorded, never asserted). A capture that fails, does not decode, is blank, or (macOS) has the
// same pixel size as the previous state's capture is a problem.
func (j *CaptureJourney) Still(caseName, state string, obs []capture.Obs, expected *[2]float64, minDistinct int) {
	osName := pageaudit.OsName()
	name := osName + "-" + caseName + "-" + state
	path := filepath.Join(j.Root, name+".png")
	grabber := capture.NewGrabber(obs, j.Fixed)
	at := capture.NowUnixMs()
	files, err := grabber.Still(path)
	if err != nil {
		j.Problem(fmt.Sprintf("%s %s: %v", caseName, state, err))
		return
	}
	windows := runtime.GOOS == "windows"
	for k, file := range files {
		data, err := os.ReadFile(file)
		if err != nil {
			j.Problem(fmt.Sprintf("%s %s: %v", caseName, state, err))
		}
		hash := capture.Fnv64(data)
		label := name
		if k > 0 {
			label = fmt.Sprintf("%s-w%d", name, k)
		}
		rect := grabber.Region
		var scale, expectedPoints any
		if k < len(obs) {
			rect = obs[k].Rect
			scale = finite(obs[k].Scale)
		}
		if expected != nil {
			expectedPoints = []float64{expected[0], expected[1]}
		}
		row := map[string]any{
			"case":                  osName + "/" + caseName,
			"state":                 state,
			"file":                  filepath.Base(file),
			"timestamp_unix_ms":     at,
			"rect_points":           rect.ToJSON(),
			"scale_reported_by_app": scale,
			"hash":                  fmt.Sprintf("%016x", hash),
			"expected_size_points":  expectedPoints,
		}
		if stats, err := capture.AnalysePng(data); err != nil {
			j.Problem(fmt.Sprintf("%s %s %s: PNG unreadable: %v", caseName, state, label, err))
		} else {
			measured := 0.0
			if windows {
				measured = grabber.Scale
			} else if rect.W > 0 {
				measured = float64(stats.Width) / rect.W
			}
			row["scale_factor"] = finite(measured)
			row["png"] = stats.ToJSON()
			if windows {
				row["region_points"] = grabber.Region.ToJSON()
			}
			if expected != nil && measured > 0 {
				row["matches_expected_size"] = math.Abs(float64(stats.Width)/measured-expected[0]) <= 4 &&
					math.Abs(float64(stats.Height)/measured-expected[1]) <= 4
			}
			if stats.IsBlank(minDistinct) {
				j.Problem(fmt.Sprintf("%s %s %s: blank capture (%d colours, %.1f%% visible)",
					caseName, state, label, stats.Distinct, stats.VisibleFraction*100))
			}
			if k == 0 {
				dims := [2]int{stats.Width, stats.Height}
				if runtime.GOOS == "darwin" && j.LastDims != nil && *j.LastDims == dims {
					j.Problem(fmt.Sprintf("%s %s: same pixel size %dx%d as the previous state's capture, the overlay did not change",
						caseName, state, dims[0], dims[1]))
				}
				j.LastDims = &dims
			}
		}
		if k == 0 {
			j.Hashes = append(j.Hashes, CaptureHash{Name: caseName + "-" + state, Hash: hash})
		}
		j.Sc.Keep(label, file)
		j.Stills = append(j.Stills, row)
	}
}

// Transition takes a frame sequence from preMs before trigger to postMs after it, writes a
// manifest beside the frames, and checks that frames were taken, decode, are not blank and show a
// change.
func (j *CaptureJourney) Transition(id, title string, preMs, postMs uint64, trigger func() error) {
	osName := pageaudit.OsName()
	fps := j.Fps
	name := id + "-" + title
	dir := filepath.Join(j.Root, osName+"-"+name)
	grabber := capture.NewGrabber(j.Obs, j.Fixed)
	result, err := capture.Sequence(grabber, dir, preMs, postMs, fps, trigger)
	if err != nil {
		j.Problem(fmt.Sprintf("%s: sequence failed: %v", name, err))
		return
	}
	summary := capture.Summarise(name, dir, result, fps, preMs, postMs)
	manifest := summary.Manifest
	rects := []any{}
	for _, o := range j.Obs {
		rects = append(rects, o.Rect.ToJSON())
	}
	manifest["os"] = osName
	manifest["grabber"] = map[string]any{
		"windows":       grabber.Windows,
		"region_points": grabber.Region.ToJSON(),
		"scale":         finite(grabber.Scale),
	}
	manifest["window_rects_before_trigger_points"] = rects
	manifestPath := filepath.Join(dir, "manifest.json")
	if err := writeJSON(manifestPath, manifest); err != nil {
		j.Problem(fmt.Sprintf("%s: write sequence manifest: %v", name, err))
	} else {
		j.Sc.Keep(osName+"-"+name+"-manifest", manifestPath)
	}
	for _, file := range summary.Files {
		j.Sc.Keep(osName+"-"+name+"-"+filepath.Base(file), file)
	}
	expected := int((preMs + postMs) * uint64(fps) / 1000)
	brief := map[string]any{}
	for k, v := range manifest {
		if k != "frames" {
			brief[k] = v
		}
	}
	j.Sequences = append(j.Sequences, brief)
	j.Sc.Note(fmt.Sprintf("%s: %d/%d frames valid, %d distinct, %.1f fps achieved (target %d), trigger returned after %d ms",
		name, summary.ValidFrames, expected, summary.DistinctFrames, summary.AchievedFps, fps, result.TriggerReturnedMs))
	if result.TriggerError != nil {
		j.Problem(fmt.Sprintf("%s: trigger failed: %s", name, *result.TriggerError))
	}
	if summary.ValidFrames == 0 || summary.ValidFrames*10 < expected*4 {
		j.Problem(fmt.Sprintf("%s: only %d of %d expected frames captured", name, summary.ValidFrames, expected))
	}
	if summary.BlankFrames*5 > summary.ValidFrames+summary.BlankFrames {
		j.Problem(fmt.Sprintf("%s: %d blank frames of %d", name, summary.BlankFrames, summary.ValidFrames+summary.BlankFrames))
	}
	if summary.DistinctFrames < 2 {
		j.Problem(name + ": every frame is identical, nothing animated or changed")
	}
}

// CheckDistinctHashes records a problem for each byte-identical pair of stills on Windows, where
// every capture is the same region, so a region that missed the overlay gives identical files.
func (j *CaptureJourney) CheckDistinctHashes() {
	if runtime.GOOS != "windows" {
		return
	}
	for i, a := range j.Hashes {
		for _, b := range j.Hashes[i+1:] {
			if a.Hash == b.Hash {
				j.Problem(fmt.Sprintf("captures %s and %s are byte-identical: the region does not show the overlay", a.Name, b.Name))
			}
		}
	}
}

// Finish writes <os>-<stem>-index.json (os, target_fps, stills, sequences, problems, plus every
// key of extra), keeps it in the evidence, and fails the test listing the problems when there are
// any. Returns the index path.
func (j *CaptureJourney) Finish(t owner.TB, stem, scenario string, extra map[string]any) string {
	t.Helper()
	osName := pageaudit.OsName()
	index := map[string]any{
		"os":         osName,
		"scenario":   scenario,
		"target_fps": j.Fps,
		"stills":     j.Stills,
		"sequences":  j.Sequences,
		"problems":   j.Problems,
	}
	for k, v := range extra {
		index[k] = v
	}
	path := filepath.Join(j.Root, osName+"-"+stem+"-index.json")
	if err := writeJSON(path, index); err != nil {
		t.Fatalf("write capture index: %v", err)
	}
	j.Sc.Keep(osName+"-"+stem+"-index", path)
	if len(j.Problems) > 0 {
		t.Fatalf("capture problems:\n%s", strings.Join(j.Problems, "\n"))
	}
	return path
}

func writeJSON(path string, value any) error {
	text, err := json.MarshalIndent(value, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(path, text, 0o644)
}
