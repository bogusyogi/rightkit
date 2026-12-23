package capturejourney

import (
	"fmt"
	"os"
	"path/filepath"
	"time"
)

// The judgement of a frame sequence around a trigger, as capture_journey.rs `transition` and
// desktop_capture.rs `summarise` make it. The caller records the pictures.

// Shot is one attempted frame: its file and when its capture started, or why there is none.
type Shot struct {
	Path  string
	At    time.Time
	Error string
}

// Sequence is one recording around a trigger.
type Sequence struct {
	Name            string
	Method          string
	TargetFPS       int
	Pre, Post       time.Duration
	TriggerSent     time.Time
	TriggerReturned time.Time
	TriggerError    error
	Shots           []Shot
}

// SequenceVerdict is the manifest of a sequence and what is wrong with it.
type SequenceVerdict struct {
	Manifest map[string]any
	// Files are the frames that decoded.
	Files []string
	// Valid decoded and are not blank; Blank decoded and are blank; Distinct counts file contents.
	Valid, Blank, Distinct int
	Problems               []string
}

// JudgeSequence reads every frame, builds the manifest and lists the problems. A frame that is
// missing or does not decode counts towards nothing.
func JudgeSequence(s Sequence) SequenceVerdict {
	var v SequenceVerdict
	rows := []any{}
	hashes := map[uint64]bool{}
	var starts []time.Duration
	before, after := 0, 0
	for i, shot := range s.Shots {
		offset := shot.At.Sub(s.TriggerSent)
		row := map[string]any{"index": i, "file": filepath.Base(shot.Path), "ms_since_trigger": offset.Milliseconds()}
		rows = append(rows, row)
		if shot.Error != "" {
			row["error"] = shot.Error
			continue
		}
		data, err := os.ReadFile(shot.Path)
		if err != nil {
			row["error"] = "read: " + err.Error()
			continue
		}
		hash := fnv64(data)
		row["hash"] = fmt.Sprintf("%016x", hash)
		hashes[hash] = true
		stats, err := analysePng(data)
		if err != nil {
			row["error"] = "not a readable PNG: " + err.Error()
			continue
		}
		row["png"] = stats.toJSON()
		v.Files = append(v.Files, shot.Path)
		if stats.isBlank(2) {
			v.Blank++
			row["blank"] = true
			continue
		}
		v.Valid++
		starts = append(starts, offset)
		if offset < 0 {
			before++
		} else {
			after++
		}
	}
	v.Distinct = len(hashes)
	achieved := 0.0
	if len(starts) >= 2 {
		span := max(starts[len(starts)-1]-starts[0], time.Millisecond)
		achieved = float64(len(starts)-1) / span.Seconds()
	}
	var triggerError any
	if s.TriggerError != nil {
		triggerError = s.TriggerError.Error()
	}
	v.Manifest = map[string]any{
		"name": s.Name, "method": s.Method, "target_fps": s.TargetFPS,
		"pre_ms": s.Pre.Milliseconds(), "post_ms": s.Post.Milliseconds(),
		"trigger_returned_ms": s.TriggerReturned.Sub(s.TriggerSent).Milliseconds(),
		"trigger_error":       triggerError,
		"note":                "ms_since_trigger is the start of each capture relative to the moment the trigger was sent. Negative values precede the trigger.",
		"frames_attempted":    len(s.Shots), "frames_valid": v.Valid, "frames_blank": v.Blank,
		"frames_before_trigger": before, "frames_after_trigger": after,
		"distinct_frames": v.Distinct, "achieved_fps": achieved, "frames": rows,
	}

	problem := func(format string, args ...any) {
		v.Problems = append(v.Problems, s.Name+": "+fmt.Sprintf(format, args...))
	}
	expected := int((s.Pre + s.Post).Milliseconds() * int64(s.TargetFPS) / 1000)
	if s.TriggerError != nil {
		problem("trigger failed: %v", s.TriggerError)
	}
	if v.Valid == 0 || v.Valid*10 < expected*4 {
		problem("only %d of %d expected frames captured", v.Valid, expected)
	}
	if v.Blank*5 > v.Valid+v.Blank {
		problem("%d blank frames of %d", v.Blank, v.Valid+v.Blank)
	}
	if v.Distinct < 2 {
		problem("every frame is identical, nothing animated or changed")
	}
	if before == 0 || after == 0 {
		problem("%d frames before the trigger and %d after it; both are needed", before, after)
	}
	return v
}
