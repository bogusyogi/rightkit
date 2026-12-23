// right-ax gates and reports on a product's agent experience: its plugin
// packaging, its MCP server and its command line.
package main

import (
	"os"

	"github.com/bogusyogi/rightkit/ax/internal/cli"
)

func main() {
	os.Exit(cli.Run(os.Args[1:], os.Stdout, os.Stderr))
}
