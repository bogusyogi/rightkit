package desktopinput

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"slices"
	"testing"
	"time"
)

func TestParseChord(t *testing.T) {
	got, err := ParseChord("Ctrl + Shift+Space")
	if err != nil || !slices.Equal(got, []Key{KeyLeftControl, KeyShift, KeySpace}) {
		t.Fatalf("got %v, %v", got, err)
	}
	got, err = ParseChord("RightCtrl+F24+z+9+f")
	if err != nil || !slices.Equal(got, []Key{KeyRightControl, KeyF24, KeyZ, Key9, KeyF}) {
		t.Fatalf("got %v, %v", got, err)
	}
	for _, bad := range []string{"", "Ctrl+", "Ctrl++A", "F0", "F25", "F01", "Hyper+A", "A+a", "Ctrl+Control"} {
		if keys, err := ParseChord(bad); err == nil {
			t.Errorf("%q gave %v", bad, keys)
		}
	}
}

func TestWordsSeen(t *testing.T) {
	for _, c := range []struct {
		text  string
		words int
		word  string
		want  bool
	}{
		{"one Two\nthree", 3, "two", true},
		{"one two", 3, "", false},
		{"one two three", 3, "four", false},
		{"   ", 1, "", false},
		{"Alpha", 0, "ALPHA", true},
	} {
		if got := wordsSeen(c.text, c.words, c.word); got != c.want {
			t.Errorf("wordsSeen(%q, %d, %q) = %v", c.text, c.words, c.word, got)
		}
	}
}

func wavBytes(byteRate, claimed uint32, held int) []byte {
	b := []byte("RIFF\x00\x00\x00\x00WAVELIST\x03\x00\x00\x00abc\x00fmt \x10\x00\x00\x00")
	format := make([]byte, 16)
	binary.LittleEndian.PutUint32(format[8:], byteRate)
	b = append(b, format...)
	b = append(b, "data"...)
	b = binary.LittleEndian.AppendUint32(b, claimed)
	return append(b, make([]byte, held)...)
}

func TestWavDuration(t *testing.T) {
	for _, c := range []struct {
		data []byte
		want time.Duration
	}{
		{wavBytes(1000, 500, 500), 500 * time.Millisecond},
		{wavBytes(1000, 9000, 250), 250 * time.Millisecond},
	} {
		got, err := wavDuration(bytes.NewReader(c.data), int64(len(c.data)))
		if err != nil || got != c.want {
			t.Errorf("got %v, %v; want %v", got, err, c.want)
		}
	}
	for _, bad := range [][]byte{[]byte("not a sound file"), wavBytes(0, 4, 4), wavBytes(1000, 0, 0), wavBytes(1000, 4, 4)[:24]} {
		if got, err := wavDuration(bytes.NewReader(bad), int64(len(bad))); err == nil {
			t.Errorf("%q gave %v", bad, got)
		}
	}
}

func TestFocusLossIsLatched(t *testing.T) {
	var state focusState
	var got []bool
	for _, focused := range []bool{true, true, false, false, true, false} {
		got = append(got, state.observe(focused))
	}
	if !slices.Equal(got, []bool{false, false, true, false, false, false}) || !state.lost {
		t.Fatalf("got %v, lost %v", got, state.lost)
	}
}

func TestFitsDeadline(t *testing.T) {
	now := time.Unix(1000, 0)
	if err := fits(2*time.Second, now, now.Add(4*time.Second)); err != nil {
		t.Fatal(err)
	}
	for _, left := range []time.Duration{2 * time.Second, -time.Second} {
		if fits(2*time.Second, now, now.Add(left)) == nil {
			t.Errorf("2s was accepted with %s left", left)
		}
	}
}

func TestWatchFocusCancelsWithTheCause(t *testing.T) {
	readings := 0
	ctx, cancel := watchFocus(context.Background(), time.Millisecond, func() bool {
		readings++
		return readings < 3
	})
	defer cancel(nil)
	select {
	case <-ctx.Done():
	case <-time.After(5 * time.Second):
		t.Fatal("not cancelled")
	}
	if !errors.Is(context.Cause(ctx), ErrFocusLost) {
		t.Fatal(context.Cause(ctx))
	}
	lost, stop := watchFocus(context.Background(), time.Hour, func() bool { return false })
	defer stop(nil)
	if !errors.Is(context.Cause(lost), ErrFocusLost) {
		t.Fatal("a watch that starts without focus is not cancelled")
	}
}
