// right-direct makes and signs the files of a release that people install from GitHub with one command. It uploads nothing.
package main

import (
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"

	"github.com/bogusyogi/rightkit/r2-upload/direct"
)

const usage = `right-direct make --commit SHA --version X.Y.Z --native FOLDER --out FOLDER right-direct.json     on Windows
right-direct sign --key-stdin --out FOLDER right-direct.json                                       on a Mac`

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "right-direct:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) == 0 {
		return errors.New("say make or sign\n" + usage)
	}
	flags := flag.NewFlagSet(args[0], flag.ContinueOnError)
	flags.Usage = func() { fmt.Fprintln(os.Stderr, usage); flags.PrintDefaults() }
	out := flags.String("out", "", "the release's folder; make creates it")
	commit, version, native, key := new(string), new(string), new(string), new(bool)
	switch args[0] {
	case "make":
		flags.StringVar(commit, "commit", "", "the commit the programs were built from")
		flags.StringVar(version, "version", "", "the release's version")
		flags.StringVar(native, "native", "", "holds a folder for each target, with the signed programs in it")
	case "sign":
		flags.BoolVar(key, "key-stdin", false, "read the private key, a PEM, from standard input: the only way to give it")
	default:
		return errors.New("say make or sign\n" + usage)
	}
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	if flags.NArg() != 1 || *out == "" || args[0] == "make" && *native == "" || args[0] == "sign" && !*key {
		return errors.New("something is missing\n" + usage)
	}
	config, err := direct.ReadConfig(flags.Arg(0))
	if err != nil {
		return err
	}
	folder, err := filepath.Abs(*out)
	if err != nil {
		return err
	}
	if args[0] == "sign" {
		if err := direct.Sign(config, folder, os.Stdin); err != nil {
			return err
		}
		fmt.Println("signed; every file fits the manifest:", folder)
		return nil
	}
	job := direct.Job{Config: config, Version: *version, Commit: *commit, Native: *native, Out: folder}
	if err := job.Make(); err != nil {
		return err
	}
	fmt.Println(folder)
	return nil
}
