// right-testflight archives an iPhone app, or puts an archived one on TestFlight. Without --apply an upload only says what it would do.
package main

import (
	"flag"
	"fmt"
	"os"
	"strings"
	"time"
)

func main() {
	commit := flag.String("commit", "", "archive: the commit the project is at")
	out := flag.String("out", "", "archive: the folder to make")
	apply := flag.Bool("apply", false, "upload: send it; without this nothing is changed")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-testflight --commit SHA --out FOLDER right-testflight.json    archives the app\nright-testflight [--apply] FOLDER                                   uploads it")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 1 || (*commit == "") != (*out == "") || (*apply && *commit != "") {
		flag.Usage()
		os.Exit(2)
	}
	if err := start(flag.Arg(0), *commit, *out, *apply); err != nil {
		fmt.Fprintln(os.Stderr, "right-testflight:", err)
		os.Exit(1)
	}
}

func start(target, commit, out string, apply bool) error {
	if commit != "" {
		b, err := Archive(target, commit, out, time.Now())
		if err != nil {
			return err
		}
		fmt.Printf("%s %s (%s) is in %s\n", b.BundleID, b.Version, b.Number, out)
		return nil
	}
	b, err := ReadBuild(target)
	if err != nil {
		return err
	}
	fmt.Printf("%s %s (%s), %d bytes, goes to these TestFlight groups: %s\n", b.BundleID, b.Version, b.Number, b.Size, strings.Join(b.Groups, ", "))
	if b.BetaReview {
		fmt.Println("Apple is asked for the review that outside testers need")
	}
	if !apply {
		fmt.Println("nothing was sent; add --apply to send it")
		return nil
	}
	apple, err := SignIn(func(format string, values ...any) { fmt.Printf(format+"\n", values...) })
	if err != nil {
		return err
	}
	return apple.Upload(target, b)
}
