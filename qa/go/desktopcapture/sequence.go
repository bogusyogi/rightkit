package desktopcapture

import (
	"errors"
	"fmt"
	"hash/fnv"
	"os"
	"path/filepath"
	"runtime"
)

// PointerRestore puts the real pointer back where it was. Defer Close, so it also runs when the
// journey fails.
type PointerRestore struct {
	x, y  float64
	known bool
}

// RememberPointer is PointerRestore::remember.
func RememberPointer() *PointerRestore {
	x, y, known := PointerPosition()
	return &PointerRestore{x, y, known}
}

// Close moves the pointer back, once.
func (p *PointerRestore) Close() {
	if p.known {
		p.known = false
		if err := MovePointer(p.x, p.y); err != nil {
			fmt.Fprintf(os.Stderr, "restore the pointer: %v\n", err)
		}
	}
}

// Grabber is what to capture: overlay windows by id (macOS) or one fixed screen region (Windows).
type Grabber struct {
	Windows []uint64
	Region  Rect
	// Scale is the backing scale of the region (Windows); 0 means 1.
	Scale float64
}

// NewGrabber takes every window of obs (macOS) or fixed (Windows; nil uses the first window).
func NewGrabber(obs []Obs, fixed *Region) *Grabber {
	g := &Grabber{Windows: []uint64{}}
	for _, o := range obs {
		g.Windows = append(g.Windows, o.ID)
	}
	if fixed != nil {
		g.Region, g.Scale = fixed.Rect, fixed.Scale
	} else if len(obs) > 0 {
		g.Region = obs[0].Rect
	}
	return g
}

// Still takes one capture. macOS writes path for the first window and <stem>-w<k>.png for any
// further one; Windows writes path. Returns every file written.
func (g *Grabber) Still(path string) ([]string, error) {
	parent := filepath.Dir(path)
	if err := os.MkdirAll(parent, 0o755); err != nil {
		return nil, fmt.Errorf("%s: %w", parent, err)
	}
	return grabOnce(g, path)
}

// FrameRec is one frame of a sequence.
type FrameRec struct {
	// Index is the 1-based frame number.
	Index int
	// File is the name inside the sequence folder.
	File string
	// StartMs and EndMs are relative to the moment the trigger was sent (negative before it).
	StartMs, EndMs int64
	// Error says why this frame was not captured; empty when it was.
	Error string
}

// SeqResult is a captured sequence before verification.
type SeqResult struct {
	Frames []FrameRec
	// TriggerSentMs is always 0, the origin of the frame times.
	TriggerSentMs     int64
	TriggerReturnedMs int64
	TriggerError      *string
}

func errorText(err error) *string {
	if err == nil {
		return nil
	}
	text := err.Error()
	return &text
}

var errNoWindow = errors.New("no overlay window to capture")

// SeqSummary is a verified sequence: the manifest and the facts the journey asserts on.
type SeqSummary struct {
	// Manifest is what the caller writes beside the frames.
	Manifest map[string]any
	// Files is every frame file that decoded as a PNG.
	Files          []string
	ValidFrames    int
	BlankFrames    int
	DistinctFrames int
	AchievedFps    float64
}

// Summarise decodes and hashes every frame and writes nothing.
func Summarise(name, dir string, result *SeqResult, targetFps uint32, preMs, postMs uint64) SeqSummary {
	rows := []map[string]any{}
	files := []string{}
	hashes := map[uint64]struct{}{}
	valid, blank := 0, 0
	var starts []int64
	for _, frame := range result.Frames {
		path := filepath.Join(dir, frame.File)
		row := map[string]any{
			"index": frame.Index, "file": frame.File,
			"ms_since_trigger": frame.StartMs, "capture_end_ms": frame.EndMs,
		}
		rows = append(rows, row)
		if frame.Error != "" {
			row["error"] = frame.Error
			continue
		}
		data, err := os.ReadFile(path)
		if err != nil {
			row["error"] = fmt.Sprintf("read: %v", err)
			continue
		}
		hash := Fnv64(data)
		row["hash"] = fmt.Sprintf("%016x", hash)
		hashes[hash] = struct{}{}
		stats, err := AnalysePng(data)
		if err != nil {
			row["error"] = fmt.Sprintf("not a readable PNG: %v", err)
			continue
		}
		row["png"] = stats.ToJSON()
		if stats.IsBlank(2) {
			blank++
			row["blank"] = true
		} else {
			valid++
			starts = append(starts, frame.StartMs)
		}
		files = append(files, path)
	}
	fps := 0.0
	if len(starts) >= 2 {
		span := max(starts[len(starts)-1]-starts[0], 1)
		fps = float64(len(starts)-1) * 1000 / float64(span)
	}
	method := "screencapture -l <window id>, one process per frame"
	if runtime.GOOS == "windows" {
		method = "powershell CopyFromScreen loop, fixed region"
	}
	return SeqSummary{
		Manifest: map[string]any{
			"name":                name,
			"method":              method,
			"target_fps":          targetFps,
			"pre_ms":              preMs,
			"post_ms":             postMs,
			"trigger_sent_ms":     result.TriggerSentMs,
			"trigger_returned_ms": result.TriggerReturnedMs,
			"trigger_error":       result.TriggerError,
			"note":                "ms_since_trigger is the start of each capture relative to the moment the trigger was sent; the overlay state captured lies between that and capture_end_ms. Negative values precede the trigger.",
			"frames_attempted":    len(result.Frames),
			"frames_valid":        valid,
			"frames_blank":        blank,
			"distinct_frames":     len(hashes),
			"achieved_fps":        fps,
			"frames":              rows,
		},
		Files:          files,
		ValidFrames:    valid,
		BlankFrames:    blank,
		DistinctFrames: len(hashes),
		AchievedFps:    fps,
	}
}

// Fnv64 is FNV-1a 64, to tell whether two captures are byte-identical.
func Fnv64(data []byte) uint64 {
	h := fnv.New64a()
	h.Write(data) // hash.Hash: Write never returns an error
	return h.Sum64()
}
