package store

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"strings"

	"modernc.org/sqlite"
)

// Kind names what is wrong with a database.
type Kind string

const (
	Fine      Kind = ""
	Busy      Kind = "busy"
	Full      Kind = "full"
	Damaged   Kind = "damaged"
	Newer     Kind = "newer"
	ReadOnly  Kind = "read-only"
	Unopened  Kind = "cannot be opened"
	TimedOut  Kind = "timeout"
	Otherwise Kind = "other"
)

// KindOf names an error of SQLite or of this package. Only Damaged is damage, a
// database that is gone while its snapshots are there included: a lock, a full disk or a newer version is reported as that.
func KindOf(err error) Kind {
	if err == nil {
		return Fine
	}
	if errors.Is(err, ErrNewer) {
		return Newer
	}
	if errors.Is(err, errIntegrity) || errors.Is(err, errLost) {
		return Damaged
	}
	var from *sqlite.Error
	if errors.As(err, &from) {
		switch from.Code() & 0xff { // the rest of the code only says more
		case 5, 6:
			return Busy
		case 8:
			return ReadOnly
		case 11, 26:
			return Damaged
		case 13:
			return Full
		case 14:
			return Unopened
		}
	}
	// The driver does not give every error its type.
	switch text := err.Error(); {
	case strings.Contains(text, "SQLITE_BUSY") || strings.Contains(text, "database is locked"):
		return Busy
	case strings.Contains(text, "file is not a database") || strings.Contains(text, "database disk image is malformed"):
		return Damaged
	case strings.Contains(text, "database or disk is full"):
		return Full
	case errors.Is(err, context.DeadlineExceeded):
		return TimedOut
	case errors.Is(err, fs.ErrPermission):
		return ReadOnly
	}
	return Otherwise
}

// Explain says what an error means for the one who asked. The error stays inside.
func Explain(path string, err error) error {
	switch KindOf(err) {
	case Fine:
		return nil
	case Busy:
		return fmt.Errorf("another program is writing %s. Nothing was changed: ask again (%w)", path, err)
	case Full:
		return fmt.Errorf("the disk is full, or %s may not grow. What was read before stays (%w)", path, err)
	case Damaged:
		return fmt.Errorf("%s is damaged. A sync restores it (%w)", path, err)
	case ReadOnly:
		return fmt.Errorf("%s may not be written. What was read before stays (%w)", path, err)
	}
	return fmt.Errorf("%s: %w", path, err)
}
