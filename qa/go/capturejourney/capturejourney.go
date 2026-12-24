// Package capturejourney is the Go form of capture_journey.rs on a right-ctl session: settle polling,
// stills with PNG checks, a duplicate-capture check and the index file. Problems are recorded rather
// than stopping at the first one. right-ctl has no order to record a frame sequence: a Region
// (region.go) or the caller records the frames and JudgeSequence (frames.go) checks them.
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

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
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
	Session appdriver.Doer
	// Root is the evidence folder that receives the captures.
	Root string
	// Obs are the overlay windows as last observed.
	Obs      []capture.Obs
	Stills   []map[string]any
	Hashes   []CaptureHash
	Problems []string
	// LastDims is the previous still's pixel size (macOS: two states must not share it).
	LastDims *[2]int
}

// CaptureHash is the file hash of one first-window still.
type CaptureHash struct {
	Name string
	Hash uint64
}

// NewCaptureJourney captures through s into the evidence folder root.
func NewCaptureJourney(s appdriver.Doer, root string) *CaptureJourney {
	return &CaptureJourney{Session: s, Root: root, Stills: []map[string]any{}, Problems: []string{}}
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

// Still takes one still of each window of obs, through the session's screenshot order. expected is
// the size in points the source gives for the state (recorded, never asserted). A capture that fails,
// does not decode, is blank, or (macOS) has the same pixel size as the previous state's capture is a
// problem.
func (j *CaptureJourney) Still(caseName, state string, obs []capture.Obs, expected *[2]float64, minDistinct int) {
	osName := pageaudit.OsName()
	name := osName + "-" + caseName + "-" + state
	if len(obs) == 0 {
		j.Problem(fmt.Sprintf("%s %s: no overlay window to capture", caseName, state))
		return
	}
	at := time.Now().UnixMilli()
	for k, window := range obs {
		label := name
		if k > 0 {
			label = fmt.Sprintf("%s-w%d", name, k)
		}
		file := filepath.Join(j.Root, label+".png")
		data, err := j.picture(window.Label, file)
		if err != nil {
			j.Problem(fmt.Sprintf("%s %s %s: %v", caseName, state, label, err))
			continue
		}
		hash := fnv64(data)
		rect := window.Rect
		var expectedPoints any
		if expected != nil {
			expectedPoints = []float64{expected[0], expected[1]}
		}
		row := map[string]any{
			"case":                  osName + "/" + caseName,
			"state":                 state,
			"file":                  filepath.Base(file),
			"timestamp_unix_ms":     at,
			"rect_points":           rect.ToJSON(),
			"scale_reported_by_app": finite(window.Scale),
			"hash":                  fmt.Sprintf("%016x", hash),
			"expected_size_points":  expectedPoints,
		}
		if stats, err := analysePng(data); err != nil {
			j.Problem(fmt.Sprintf("%s %s %s: PNG unreadable: %v", caseName, state, label, err))
		} else {
			measured := 0.0
			if rect.W > 0 {
				measured = float64(stats.Width) / rect.W
			}
			row["scale_factor"] = finite(measured)
			row["png"] = stats.toJSON()
			if expected != nil && measured > 0 {
				row["matches_expected_size"] = math.Abs(float64(stats.Width)/measured-expected[0]) <= 4 &&
					math.Abs(float64(stats.Height)/measured-expected[1]) <= 4
			}
			if stats.isBlank(minDistinct) {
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
		j.Stills = append(j.Stills, row)
	}
}

// picture takes the native window label's picture and keeps a copy of it at file.
func (j *CaptureJourney) picture(label, file string) ([]byte, error) {
	raw, err := j.Session.Do("screenshot", map[string]any{"target": label})
	if err != nil {
		return nil, err
	}
	var reply struct {
		Path string `json:"path"`
	}
	if err := json.Unmarshal(raw, &reply); err != nil {
		return nil, fmt.Errorf("screenshot: its result has another form: %w", err)
	}
	data, err := os.ReadFile(reply.Path)
	if err != nil {
		return nil, err
	}
	return data, os.WriteFile(file, data, 0o644)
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

// Finish writes <os>-<stem>-index.json (os, stills, problems, plus every
// key of extra), and fails the test listing the problems when there are
// any. Returns the index path.
func (j *CaptureJourney) Finish(t owner.TB, stem, scenario string, extra map[string]any) string {
	t.Helper()
	osName := pageaudit.OsName()
	index := map[string]any{
		"os":       osName,
		"scenario": scenario,
		"stills":   j.Stills,
		"problems": j.Problems,
	}
	for k, v := range extra {
		index[k] = v
	}
	path := filepath.Join(j.Root, osName+"-"+stem+"-index.json")
	if err := writeJSON(path, index); err != nil {
		t.Fatalf("write capture index: %v", err)
	}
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
