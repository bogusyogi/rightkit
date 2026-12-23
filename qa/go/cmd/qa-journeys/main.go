// Command qa-journeys runs an app's Go journeys from journeys.toml. See package journeys.
package main

import (
	"os"

	"github.com/bogusyogi/rightkit/qa/go/journeys"
)

func main() { os.Exit(journeys.Main(os.Args[1:], os.Stdin, os.Stdout, os.Stderr)) }
