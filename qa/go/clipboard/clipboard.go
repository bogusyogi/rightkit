// Package clipboard reads, writes and restores the text on the clipboard, for journeys that check it for a leak.
//
// It is wired for macOS and Windows: elsewhere every call answers BLOCKED, never a pass. No error holds the clipboard's
// text.
package clipboard

import (
	"errors"
	"fmt"
)

// RoundTrip writes probe and reads it back, so that an empty read later means an empty clipboard. The probe holds no
// secret and is not empty.
func RoundTrip(probe string) error {
	if probe == "" {
		return errors.New("an empty clipboard probe proves nothing")
	}
	if err := Write(probe); err != nil {
		return err
	}
	got, err := Read()
	if err != nil {
		return err
	}
	if got != probe {
		return errors.New("the clipboard probe did not read back, so the clipboard check cannot run")
	}
	return nil
}

// Save returns the clipboard's text so that Write can put it back. A clipboard that holds a picture, a file or anything
// else that Write could not put back is refused as BLOCKED, by name, and nothing is changed. The formatting of a text is
// not kept.
func Save() (string, error) {
	held, err := kinds()
	if err != nil {
		return "", err
	}
	if name := unsaved(held); name != "" {
		return "", fmt.Errorf("BLOCKED: the clipboard holds %s, which this journey could not put back; copy some text, then run it again", name)
	}
	return Read()
}

// Preserving runs body, then puts the clipboard's earlier text back whatever body did, a panic and a t.FailNow included.
// The earlier text is saved before body runs; when Save refuses, body does not run. The body's error wins; a failed
// restore fails a body that passed.
func Preserving(body func() error) error {
	prior, err := Save()
	if err != nil {
		return err
	}
	return thenRestore(body, func() error { return Write(prior) })
}

func thenRestore(body, restore func() error) (err error) {
	defer func() {
		if failed := restore(); failed != nil && err == nil {
			err = fmt.Errorf("put the clipboard's earlier text back: %w", failed)
		}
	}()
	return body()
}

// kind is what one entry of the clipboard is.
type kind int

const (
	kindText kind = iota
	// kindStyle is a text's formatting or a note about it. Alone it is not a text.
	kindStyle
	kindPicture
	kindFile
)

// unsaved names what Write could not put back, or is empty: an empty clipboard, or a text with or without formatting.
func unsaved(held []kind) string {
	text := false
	for _, k := range held {
		switch k {
		case kindPicture:
			return "a picture"
		case kindFile:
			return "a file"
		case kindText:
			text = true
		}
	}
	if len(held) > 0 && !text {
		return "something that is not text"
	}
	return ""
}
