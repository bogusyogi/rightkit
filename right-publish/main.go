// right-publish puts RightKit's own crates on crates.io and its packages on npm, and tags a RightKitSwift release.
package main

import (
	"errors"
	"flag"
	"fmt"
	"os"
	"strings"

	"github.com/bogusyogi/rightkit/right-publish/registry"
)

const usage = `right-publish crates --commit SHA [--check] [--resume] rightkit-NAME...
right-publish claim --commit SHA [--check] rightkit-NAME...
right-publish npm --commit SHA [--check] [--tag TAG] @rightkit/NAME
` + registry.SwiftUsage

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "right-publish:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) == 0 {
		return errors.New("\n" + usage)
	}
	flags := flag.NewFlagSet(args[0], flag.ContinueOnError)
	flags.Usage = func() { fmt.Fprintln(os.Stderr, usage); flags.PrintDefaults() }
	commit := flags.String("commit", "", "a commit on origin/main that Gate has passed")
	repo := flags.String("repo", ".", "the RightKit checkout")
	check := flags.Bool("check", false, "do every check, publish nothing")
	resume := flags.Bool("resume", false, "crates: leave versions that are already live alone")
	tag := flags.String("tag", "", "npm: the tag of a pre-release, such as rc")
	without := flags.String("without-assets", "", "crates: names, split by commas, that may go out although tests of theirs skip without assets")
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	publisher, err := registry.New(*repo, *commit)
	if err != nil {
		return err
	}
	publisher.CheckOnly = *check
	if *without != "" {
		publisher.WithoutAssets = strings.Split(*without, ",")
	}
	switch {
	case args[0] == "swift" && *commit == "" && !*check && !*resume && *tag == "" && *without == "":
		return publisher.Swift(flags.Args())
	case args[0] == "crates" && flags.NArg() > 0 && *tag == "":
		return publisher.Crates(flags.Args(), *resume)
	case args[0] == "claim" && flags.NArg() > 0 && !*resume && *tag == "" && *without == "":
		return publisher.Claim(flags.Args())
	case args[0] == "npm" && flags.NArg() == 1 && !*resume && *without == "":
		return publisher.Package(flags.Arg(0), *tag)
	}
	return errors.New("\n" + usage)
}
