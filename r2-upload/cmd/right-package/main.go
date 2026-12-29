// right-package signs and packs a built Mac or Windows app into a folder that right-upload can put on R2.
package main

import (
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"runtime"

	"github.com/bogusyogi/rightkit/r2-upload/msix"
	"github.com/bogusyogi/rightkit/r2-upload/notices"
	"github.com/bogusyogi/rightkit/r2-upload/pack"
	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

func main() {
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-package --app BUILT.app|BUILT.exe --commit SHA --out FOLDER [--check] right-package.json")
		fmt.Fprintln(os.Stderr, "right-package sign|notarize PROGRAM...    programs that are in no app; notarize only on a Mac")
		fmt.Fprintln(os.Stderr, "right-package msix --from FOLDER --out FOLDER [--unsigned] right-msix.json    a Windows package that Tauri does not make")
		fmt.Fprintln(os.Stderr, "right-package dmg --unsigned --app BUILT.app --commit SHA --out FOLDER    a Mac disk image nobody signed, never uploaded")
		fmt.Fprintln(os.Stderr, "right-package msix --repair-guard FILE    the script that finishes an interrupted update, for the app to carry")
		fmt.Fprintln(os.Stderr, "right-package notices [--check] right-notices.json    the app's page of Rust licences")
		flag.PrintDefaults()
	}
	app := flag.String("app", "", "the built app; it is copied, never changed")
	commit := flag.String("commit", "", "the commit it was built from")
	out := flag.String("out", "", "the sealed folder to make; it must not exist yet")
	check := flag.Bool("check", false, "only say whether packaging could start: sign nothing of the app, send nothing to Apple")
	for name, run := range map[string]func([]string) error{"dmg": onDMG, "msix": onMSIX, "notices": notices.Command} {
		if len(os.Args) > 1 && os.Args[1] == name {
			if err := run(os.Args[2:]); err != nil {
				fail(err)
			}
			return
		}
	}
	flag.Parse()
	if files := flag.Args(); len(files) > 1 && (files[0] == "sign" || files[0] == "notarize") {
		if err := onPrograms(files[0], files[1:]); err != nil {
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

func onDMG(args []string) error {
	flags := flag.NewFlagSet("dmg", flag.ExitOnError)
	app := flags.String("app", "", "the built app; it is copied, never changed")
	commit := flags.String("commit", "", "the commit it was built from")
	out := flags.String("out", "", "the folder to make; it must not exist yet")
	unsigned := flags.Bool("unsigned", false, "required: this command signs nothing")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if !*unsigned {
		return errors.New("dmg only makes unsigned images and needs --unsigned; a signed one comes from right-package --app")
	}
	if flags.NArg() != 0 || *app == "" || *commit == "" || *out == "" {
		return errors.New("dmg needs --app, --commit and --out")
	}
	job := &pack.Job{Commit: *commit, Log: func(line string) { fmt.Fprintln(os.Stderr, line) }}
	var err error
	if job.App, err = filepath.Abs(*app); err != nil {
		return err
	}
	if job.Out, err = filepath.Abs(*out); err != nil {
		return err
	}
	if err := job.UnsignedImage(); err != nil {
		return err
	}
	fmt.Println(job.Out)
	return nil
}

func onMSIX(args []string) error {
	flags := flag.NewFlagSet("msix", flag.ExitOnError)
	from := flags.String("from", "", "the folder with the built program; it is copied, never changed")
	out := flags.String("out", "", "the folder to make; it must not exist yet")
	guard := flags.String("repair-guard", "", "only write the script that finishes an interrupted update to this file")
	unsigned := flags.Bool("unsigned", false, "make it without a signature, to be signed later")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if *guard != "" {
		return os.WriteFile(*guard, msix.RepairGuard, 0o644)
	}
	if flags.NArg() != 1 || *from == "" || *out == "" {
		return errors.New("msix needs --from, --out and the settings file")
	}
	settings, err := msix.Read(flags.Arg(0))
	if err != nil {
		return err
	}
	if err := settings.Pack(*from, *out, !*unsigned, func(line string) { fmt.Fprintln(os.Stderr, line) }); err != nil {
		return err
	}
	fmt.Println(*out)
	return nil
}

func onPrograms(what string, files []string) error {
	switch {
	case what == "notarize" && runtime.GOOS != "darwin":
		return errors.New("programs are notarized on a Mac")
	case what == "notarize":
		err := sign.NotarizePrograms(files)
		if err == nil {
			fmt.Println("Apple accepted. Its answer cannot be put in a program that is in no app, so a Mac asks Apple when it opens one.")
		}
		return err
	case runtime.GOOS == "darwin":
		return sign.MacPrograms(files)
	}
	for _, file := range files { // also how Tauri has each part of a Windows installer signed
		if err := pack.SignWindowsFile(file); err != nil {
			return err
		}
	}
	return nil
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
	work, said := job.Package, out
	if check {
		work, said = job.Check, "ready to package"
	}
	if err = work(); err == nil {
		fmt.Println(said)
	}
	return err
}
