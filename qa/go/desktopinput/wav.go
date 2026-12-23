package desktopinput

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"time"
)

// playTail is the time a player may take beyond the sound's own length.
const playTail = 300 * time.Millisecond

// wavDuration reads how long the sound of a RIFF WAVE file of size bytes lasts.
func wavDuration(r io.ReaderAt, size int64) (time.Duration, error) {
	bad := func(why string) (time.Duration, error) { return 0, errors.New("not a playable WAV file: " + why) }
	var head [12]byte
	if _, err := r.ReadAt(head[:], 0); err != nil || string(head[0:4]) != "RIFF" || string(head[8:]) != "WAVE" {
		return bad("no RIFF WAVE header")
	}
	var byteRate uint32
	for at := int64(12); at+8 <= size; {
		var chunk [8]byte
		if _, err := r.ReadAt(chunk[:], at); err != nil {
			return bad("a chunk header cannot be read")
		}
		length := int64(binary.LittleEndian.Uint32(chunk[4:]))
		switch string(chunk[:4]) {
		case "fmt ":
			var format [16]byte
			if length < 16 {
				return bad("the format chunk is short")
			}
			if _, err := r.ReadAt(format[:], at+8); err != nil {
				return bad("the format chunk cannot be read")
			}
			byteRate = binary.LittleEndian.Uint32(format[8:])
		case "data":
			held := min(length, size-at-8)
			if byteRate == 0 || held <= 0 {
				return bad("no sound, or no format before it")
			}
			return time.Duration(float64(held) / float64(byteRate) * float64(time.Second)), nil
		}
		at += 8 + length + length%2
	}
	return bad("no data chunk")
}

// PlayWAV plays path on the default speakers at level (0 to 1), unmuted, and puts the earlier volume
// and mute back. It returns when the sound has played; a cancelled ctx stops it at once.
func PlayWAV(ctx context.Context, path string, level float64) error {
	if !(level >= 0 && level <= 1) {
		return fmt.Errorf("desktopinput: speaker level %v is not between 0 and 1", level)
	}
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return err
	}
	length, err := wavDuration(file, info.Size())
	if err != nil {
		return fmt.Errorf("desktopinput: %s: %w", path, err)
	}
	if ctx.Err() != nil {
		return context.Cause(ctx)
	}
	if err := fitsTestDeadline(length + playTail); err != nil {
		return fmt.Errorf("nothing was played: %w", err)
	}
	if deadline, ok := ctx.Deadline(); ok {
		if err := fits(length+playTail, time.Now(), deadline); err != nil {
			return fmt.Errorf("nothing was played: %w", err)
		}
	}
	return playSpeakers(ctx, path, float32(level), length)
}
