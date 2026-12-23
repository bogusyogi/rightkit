// Command paste-target is the window of desktopinput.OpenPasteTarget as a program of its own. It
// talks to its parent over stdin and stdout and exits when stdin closes.
package main

import (
	"os"

	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
)

func main() {
	if err := os.Setenv("RIGHTKIT_QA_PASTE_TARGET", "1"); err != nil {
		os.Exit(1)
	}
	desktopinput.Main()
}
