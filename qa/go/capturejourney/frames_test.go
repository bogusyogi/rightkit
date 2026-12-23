package capturejourney

import (
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// picture writes a small PNG: two colours that depend on shade, or one colour when blank.
func picture(t *testing.T, path string, shade int, blank bool) {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, 4, 4))
	for y := range 4 {
		for x := range 4 {
			c := color.NRGBA{R: 10, A: 255}
			if !blank && x < 2 {
				c.G = uint8(20 + shade)
			}
			img.SetNRGBA(x, y, c)
		}
	}
	file, err := os.Create(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := errors.Join(png.Encode(file, img), file.Close()); err != nil {
		t.Fatal(err)
	}
}

// sequence is ten frames expected (1 s at 10 fps), count of them taken from 500 ms before the trigger.
func sequence(t *testing.T, count int, shade func(int) int, blank func(int) bool) Sequence {
	t.Helper()
	dir := t.TempDir()
	sent := time.Unix(1000, 0)
	s := Sequence{Name: "open", TargetFPS: 10, Pre: 500 * time.Millisecond, Post: 500 * time.Millisecond,
		TriggerSent: sent, TriggerReturned: sent}
	for i := range count {
		path := filepath.Join(dir, fmt.Sprintf("f-%02d.png", i))
		picture(t, path, shade(i), blank(i))
		s.Shots = append(s.Shots, Shot{Path: path, At: sent.Add(time.Duration(i-5) * 100 * time.Millisecond)})
	}
	return s
}

func changing(i int) int { return i }
func never(int) bool     { return false }

func onlyProblem(t *testing.T, v SequenceVerdict, part string) {
	t.Helper()
	if len(v.Problems) != 1 || !strings.Contains(v.Problems[0], part) {
		t.Fatalf("want one problem with %q, got %q", part, v.Problems)
	}
}

func TestJudgeSequenceAccepts(t *testing.T) {
	v := JudgeSequence(sequence(t, 10, changing, never))
	if len(v.Problems) != 0 || v.Valid != 10 || v.Distinct != 10 || len(v.Files) != 10 {
		t.Fatalf("%+v", v)
	}
	if v.Manifest["frames_before_trigger"] != 5 || v.Manifest["frames_after_trigger"] != 5 {
		t.Fatal(v.Manifest)
	}
}

func TestJudgeSequenceRefuses(t *testing.T) {
	failed := sequence(t, 10, changing, never)
	failed.TriggerError = errors.New("no button")
	onlyProblem(t, JudgeSequence(failed), "trigger failed")

	// Under 40 %: 3 of 10, placed on both sides of the trigger.
	few := sequence(t, 10, changing, never)
	few.Shots = few.Shots[3:6]
	onlyProblem(t, JudgeSequence(few), "only 3 of 10")

	blank := sequence(t, 10, changing, func(i int) bool { return i < 3 })
	onlyProblem(t, JudgeSequence(blank), "3 blank frames of 10")

	same := sequence(t, 10, func(int) int { return 0 }, never)
	onlyProblem(t, JudgeSequence(same), "identical")

	late := sequence(t, 10, changing, never)
	late.TriggerSent = late.TriggerSent.Add(-time.Second)
	onlyProblem(t, JudgeSequence(late), "0 frames before the trigger")

	none := JudgeSequence(sequence(t, 0, changing, never))
	if joined := strings.Join(none.Problems, "\n"); !strings.Contains(joined, "only 0 of 10") {
		t.Fatal(none.Problems)
	}
}
