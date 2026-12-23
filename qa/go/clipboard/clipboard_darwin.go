package clipboard

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"time"
)

// callTimeout bounds one call, so a hung pasteboard service fails the step.
const callTimeout = 10 * time.Second

// tool runs one system program in UTF-8: in the C locale pbpaste and pbcopy change every character outside ASCII.
func tool(input, name string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), callTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, "/usr/bin/"+name, args...)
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

// Read returns the text on the clipboard; it is empty when the clipboard holds no text.
func Read() (string, error) {
	out, err := tool("", "pbpaste")
	return string(out), err
}

// Write puts value on the clipboard.
func Write(value string) error {
	_, err := tool(value, "pbcopy")
	return err
}

func kinds() ([]kind, error) {
	out, err := tool("", "osascript", "-e", "clipboard info")
	if err != nil {
		return nil, err
	}
	return kindsOf(string(out)), nil
}

// kindsOf reads the answer of AppleScript's `clipboard info`: each type's name followed by its size.
func kindsOf(info string) []kind {
	var held []kind
	for i, field := range strings.Split(strings.TrimSpace(info), ", ") {
		if i%2 == 1 || field == "" {
			continue
		}
		switch field {
		case "string", "Unicode text", "«class utf8»", "«class ut16»":
			held = append(held, kindText)
		case "«class furl»", "file URL", "alias":
			held = append(held, kindFile)
		case "TIFF picture", "GIF picture", "JPEG picture", "picture", "«class PNGf»", "«class 8BPS»", "«class BMP »", "«class TPIC»", "«class icns»", "«class PDF »", "«class jp2 »", "«class heic»":
			held = append(held, kindPicture)
		default:
			held = append(held, kindStyle)
		}
	}
	return held
}
