package desktopinput

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
)

// ParkPointer moves the pointer to a screen point; it never clicks.
func ParkPointer(x, y int) error { return parkPointer(x, y) }

// UserIdle is the time since the last keyboard or pointer input.
func UserIdle() (time.Duration, error) { return userIdle() }

// FrameOptions is one recording of a screen region.
type FrameOptions struct {
	Region     desktopcapture.Rect
	Every, For time.Duration
	Dir        string
	Prefix     string
}

// Frame is one picture: its file, when it was taken and the file's SHA-256.
type Frame struct {
	Path   string
	At     time.Time
	SHA256 string
}

// RecordFrames takes PNG pictures of the region alone, one every o.Every for o.For. A cancelled ctx
// returns the frames taken so far with its cause.
func RecordFrames(ctx context.Context, o FrameOptions) ([]Frame, error) {
	if o.Every <= 0 || o.For <= 0 || !(o.Region.W >= 1 && o.Region.H >= 1) || o.Dir == "" {
		return nil, errors.New("desktopinput: a recording needs a region, an interval, a length and a folder")
	}
	grab, done, err := openGrabber(o.Region)
	if err != nil {
		return nil, err
	}
	defer done()
	var frames []Frame
	start := time.Now()
	next := start
	for !next.After(start.Add(o.For)) {
		select {
		case <-ctx.Done():
			return frames, context.Cause(ctx)
		case <-time.After(time.Until(next)):
		}
		if ctx.Err() != nil {
			return frames, context.Cause(ctx)
		}
		path := filepath.Join(o.Dir, fmt.Sprintf("%s-%05d.png", o.Prefix, len(frames)))
		at := time.Now()
		if err := grab(ctx, path); err != nil {
			return frames, fmt.Errorf("desktopinput: frame %d: %w", len(frames), err)
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return frames, err
		}
		sum := sha256.Sum256(data)
		frames = append(frames, Frame{Path: path, At: at, SHA256: hex.EncodeToString(sum[:])})
		next = next.Add(o.Every)
		if now := time.Now(); next.Before(now) {
			next = now
		}
	}
	return frames, nil
}
