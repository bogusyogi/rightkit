// right-package signs and packs a built Mac or Windows app into a folder that right-upload can put on R2.
package main

import (
	"flag"
	"fmt"
	"os"
	"path/filepath"

	"github.com/bogusyogi/rightkit/r2-upload/pack"
)

func main() {
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-package --app BUILT.app|BUILT.exe --commit SHA --out FOLDER [--check] right-package.json")
		flag.PrintDefaults()
	}
	app := flag.String("app", "", "the built app; it is copied, never changed")
	commit := flag.String("commit", "", "the commit it was built from")
	out := flag.String("out", "", "the sealed folder to make; it must not exist yet")
	check := flag.Bool("check", false, "only say whether packaging could start: sign nothing of the app, send nothing to Apple")
	flag.Parse()
	if flag.NArg() == 2 && flag.Arg(0) == "sign" {
		// How Tauri has each part of a Windows installer signed.
		if err := pack.SignWindowsFile(flag.Arg(1)); err != nil {
			fail(err)
		}
		return
	}
	if flag.NArg() != 1 || *app == "" || *commit == "" || *out == "" {
		flag.Usage()
		os.Exit(2)
	}
	if err := run(flag.Arg(0), *app, *commit, *out, *check); err != nil {
		fail(err)
	}
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, "right-package:", err)
	os.Exit(1)
}

func run(settings, app, commit, out string, check bool) error {
	config, err := pack.ReadConfig(settings)
	if err != nil {
		return err
	}
	if app, err = filepath.Abs(app); err != nil {
		return err
	}
	if out, err = filepath.Abs(out); err != nil {
		return err
	}
	job := &pack.Job{Config: config, App: app, Commit: commit, Out: out, Log: func(line string) { fmt.Fprintln(os.Stderr, line) }}
	if check {
		if err := job.Check(); err != nil {
			return err
		}
		fmt.Println("ready to package")
		return nil
	}
	if err := job.Package(); err != nil {
		return err
	}
	fmt.Println(out)
	return nil
}
