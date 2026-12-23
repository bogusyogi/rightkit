package stepplugin

import (
	"fmt"
	"os"
	"strings"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/qa/go/clipboard"
)

// psQuote makes text safe inside a PowerShell single-quoted string. PowerShell ends such a string at a typographic
// single quote too, so each of the five is doubled.
var psQuote = strings.NewReplacer(
	"'", "''",
	"\u2018", "\u2018\u2018",
	"\u2019", "\u2019\u2019",
	"\u201a", "\u201a\u201a",
	"\u201b", "\u201b\u201b",
).Replace

// ClipboardText puts the text of the app's own `files`, under root, on the clipboard. held keeps what was there for
// RestoreClipboard; kind is the step kind's name. A clipboard that holds something other than text is refused.
func ClipboardText(p Params, held **string, kind, root string) (any, error) {
	files, err := StrList(p, "files")
	if err != nil {
		return nil, err
	}
	var chars uint64
	var all strings.Builder
	for _, file := range files {
		path, err := Under(root, file)
		if err != nil {
			return nil, err
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			return nil, fmt.Errorf("read %s: %v", path, err)
		}
		if !utf8.Valid(raw) {
			return nil, fmt.Errorf("read %s: stream did not contain valid UTF-8", path)
		}
		chars += uint64(utf8.RuneCount(raw))
		all.WriteString(strings.TrimPrefix(string(raw), "\ufeff"))
	}
	minimum := uint64(1)
	if n, err := U64Of(p, "min_chars"); err != nil {
		return nil, err
	} else if n != nil {
		minimum = *n
	}
	if chars < minimum {
		return nil, fmt.Errorf("the files hold %d characters, under %d", chars, minimum)
	}
	if *held == nil {
		prior, err := clipboard.Save()
		if err != nil {
			return nil, fmt.Errorf("%s: %w", kind, err)
		}
		*held = &prior
	}
	if err := clipboard.Write(all.String()); err != nil {
		return nil, fmt.Errorf("%s: %w", kind, err)
	}
	return map[string]any{"chars": chars}, nil
}

// RestoreClipboard puts back what ClipboardText found; it does nothing when nothing is held. The text stays held when
// writing it fails, so a later call can try again.
func RestoreClipboard(held **string) error {
	if *held == nil {
		return nil
	}
	if err := clipboard.Write(**held); err != nil {
		return fmt.Errorf("put the clipboard's earlier text back: %w", err)
	}
	*held = nil
	return nil
}
