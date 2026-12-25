package rundb

import (
	"bytes"
	"errors"
	"io"
	"os"
)

// Cursor is how far an append-only file was read. Head is a digest of the
// beginning of the file and Before one of the bytes just before Size: when one of
// them is another, or the file is smaller, it is another file in the same place
// and gets the next Generation. Before catches a file that was cut short and
// grew past its old size again.
type Cursor struct {
	Generation int64
	At         int64 // when the file was last written, in nanoseconds
	Size       int64 // up to where it was read
	Head       string
	Before     string
}

// Line is one line of an append-only file, without its end.
type Line struct {
	Offset int64
	Text   []byte
}

// Tail is what a file had to tell beyond its cursor.
type Tail struct {
	Lines   []Line
	Cursor  Cursor
	Rotated bool  // the file is another one than the cursor knew
	Rest    int64 // bytes after the last line end: a line being written, or one cut off
	More    bool  // there is more than one read takes: ask again with this cursor
}

const (
	headBytes = 256
	backBytes = 64
	tailBytes = 32 << 20
)

// ReadTail reads the whole lines that were added to an append-only file since
// its cursor. Empty lines are left out. A line without an end is not read and
// not skipped: the next read finds it again.
func ReadTail(f *os.File, was Cursor) (Tail, error) {
	return readTail(f, was, tailBytes)
}

func readTail(f *os.File, was Cursor, most int64) (Tail, error) {
	info, err := f.Stat()
	if err != nil {
		return Tail{}, err
	}
	head := make([]byte, headBytes)
	n, err := f.ReadAt(head, 0)
	if err != nil && !errors.Is(err, io.EOF) {
		return Tail{}, err
	}
	t := Tail{Cursor: was}
	begin, _, whole := bytes.Cut(bytes.TrimLeft(head[:n], "\r\n"), []byte("\n"))
	if !whole && n < headBytes && was.Size == 0 {
		t.Rest = info.Size() // its first line is still being written
		return t, nil
	}
	first := Digest(string(begin))
	same := was.Head == first && info.Size() >= was.Size
	if same && was.Before != "" {
		back, err := before(f, was.Size)
		if err != nil {
			return Tail{}, err
		}
		same = back == was.Before
	}
	if !same {
		t.Rotated = was.Head != ""
		t.Cursor = Cursor{Generation: was.Generation + 1, Head: first}
	}
	from := t.Cursor.Size
	left := info.Size() - from
	raw := make([]byte, min(left, most))
	n, err = f.ReadAt(raw, from)
	if err != nil && !errors.Is(err, io.EOF) {
		return Tail{}, err
	}
	raw = raw[:n]
	end := bytes.LastIndexByte(raw, '\n') + 1
	t.More = left > most
	if t.More && end == 0 {
		return Tail{}, errors.New("a line is longer than one read takes")
	}
	t.Rest = left - int64(end)
	if t.More {
		t.Rest = 0
	}
	for at := 0; at < end; {
		stop := at + bytes.IndexByte(raw[at:end], '\n')
		if line := bytes.TrimSpace(raw[at:stop]); len(line) > 0 {
			t.Lines = append(t.Lines, Line{Offset: from + int64(at), Text: line})
		}
		at = stop + 1
	}
	t.Cursor.Size = from + int64(end)
	t.Cursor.At = info.ModTime().UnixNano()
	t.Cursor.Before, err = before(f, t.Cursor.Size)
	return t, err
}

// before is a digest of the bytes just before a place in a file, "" at its start.
func before(f *os.File, at int64) (string, error) {
	back := make([]byte, min(at, backBytes))
	if len(back) == 0 {
		return "", nil
	}
	n, err := f.ReadAt(back, at-int64(len(back)))
	if n < len(back) {
		return "", errors.Join(errors.New("the file shrank while it was read"), err)
	}
	return Digest(string(back)), nil
}
