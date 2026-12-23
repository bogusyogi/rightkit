package owner

import (
	"fmt"
	"os"
	"path/filepath"
)

// PassHold is owner_launch::PassHold: the owner pass taken off this machine, for a journey that
// proves a launch without one is refused. Release writes it back.
type PassHold struct{ files []heldFile }

type heldFile struct {
	path string
	body []byte
}

// TakePassHold copies the pass into backup, then removes it.
func TakePassHold(backup string) (*PassHold, error) {
	dir, ok := ownerPassDir()
	if !ok {
		return nil, fmt.Errorf("this platform has no owner pass location")
	}
	hold := &PassHold{}
	for _, name := range []string{"pass.json", "pass.sig"} {
		path := filepath.Join(dir, name)
		body, err := os.ReadFile(path)
		if err != nil {
			return nil, fmt.Errorf("this machine holds no owner pass at %s: %w", path, err)
		}
		if err := os.WriteFile(filepath.Join(backup, name), body, 0o600); err != nil {
			return nil, fmt.Errorf("back up the owner pass: %w", err)
		}
		hold.files = append(hold.files, heldFile{path, body})
	}
	for _, file := range hold.files {
		if err := os.Remove(file.path); err != nil {
			hold.Release()
			return nil, fmt.Errorf("take the owner pass away: %w", err)
		}
	}
	return hold, nil
}

// Release writes the pass back; a failed write is printed, with the file it was.
func (h *PassHold) Release() {
	for _, file := range h.files {
		if err := os.WriteFile(file.path, file.body, 0o600); err != nil {
			fmt.Fprintf(os.Stderr, "owner pass restore %s: %v\n", file.path, err)
		}
	}
}
