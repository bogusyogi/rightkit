package clipboard

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"time"
)

// callTimeout bounds one pbpaste or pbcopy, so a hung pasteboard service fails the step.
const callTimeout = 10 * time.Second

// tool runs one pasteboard program in UTF-8: in the C locale pbpaste and pbcopy change every other character.
func tool(name, input string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), callTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, "/usr/bin/"+name)
	cmd.Env = append(os.Environ(), "LC_ALL=en_US.UTF-8")
	cmd.Stdin = strings.NewReader(input)
	out, err := cmd.Output()
	if ctx.Err() != nil {
		return nil, fmt.Errorf("%s: no answer in %s", name, callTimeout)
	}
	if err != nil {
		return nil, fmt.Errorf("%s: %w", name, err)
	}
	return out, nil
}

// Read returns the text on the pasteboard; it is empty when the pasteboard holds no text.
func Read() (string, error) {
	out, err := tool("pbpaste", "")
	return string(out), err
}

// Write puts value on the pasteboard.
func Write(value string) error {
	_, err := tool("pbcopy", value)
	return err
}
