// right-plugin registers a product's agent plugin with the coding harnesses on
// this computer. Products written in Go import the package instead.
package main

import (
	"os"

	plugininstall "github.com/bogusyogi/rightkit/plugin-install"
)

func main() {
	os.Exit(plugininstall.RunCLI(os.Args[1:], os.Stdout, os.Stderr, plugininstall.NewOSHostEnv))
}
