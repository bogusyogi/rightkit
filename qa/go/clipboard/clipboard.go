// Package clipboard reads, writes and restores the text on the pasteboard, for journeys that check it for a leak.
//
// It is wired for macOS only: elsewhere every call answers BLOCKED, never a pass. No error holds the pasteboard's text.
package clipboard

import (
	"errors"
	"fmt"
)

// RoundTrip writes probe and reads it back, so that an empty read later means an empty pasteboard. The probe holds no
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

// Preserving runs body, then puts the pasteboard's earlier text back whatever body did, a panic and a t.FailNow included.
// Contents that are not text are not kept. The earlier text is read before body runs; when it cannot be read, body does
// not run. The body's error wins; a failed restore fails a body that passed.
func Preserving(body func() error) error {
	prior, err := Read()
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
