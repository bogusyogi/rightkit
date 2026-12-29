// right-listings writes the Homebrew and winget files of a public GitHub release. It uploads nothing.
package main

import (
	"flag"
	"fmt"
	"os"
	"path/filepath"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/listings"
)

func main() {
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-listings --version X.Y.Z --out FOLDER right-listings.json")
		flag.PrintDefaults()
	}
	version := flag.String("version", "", "the version, whose release v<version> is public")
	out := flag.String("out", "", "the folder to make; it must not exist yet")
	flag.Parse()
	if flag.NArg() != 1 || *version == "" || *out == "" {
		flag.Usage()
		os.Exit(2)
	}
	if err := run(flag.Arg(0), *version, *out); err != nil {
		fmt.Fprintln(os.Stderr, "right-listings:", err)
		os.Exit(1)
	}
}

func run(settings, version, out string) error {
	config, err := listings.ReadConfig(settings)
	if err != nil {
		return err
	}
	if out, err = filepath.Abs(out); err != nil {
		return err
	}
	if err := listings.Write(config, version, out, r2upload.RunGH); err != nil {
		return err
	}
	fmt.Println(out)
	return nil
}
