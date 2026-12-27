// right-upload puts one packaged release on R2. Without --apply it only says what it would do.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

func main() {
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-upload --tier patch|update [--notes TEXT] [--plan | --apply] SEALED-FOLDER")
		flag.PrintDefaults()
	}
	tier := flag.String("tier", "", "patch (free, public) or update (licensed, private)")
	notes := flag.String("notes", os.Getenv("RIGHT_RELEASE_NOTES"), "release notes")
	apply := flag.Bool("apply", false, "upload and register; without it nothing is changed")
	planOnly := flag.Bool("plan", false, "print the upload plan from the package alone, with no network and no credentials")
	flag.Parse()
	if flag.NArg() != 1 || *tier == "" || (*apply && *planOnly) {
		flag.Usage()
		os.Exit(2)
	}
	if err := run(flag.Arg(0), r2upload.Tier(*tier), *notes, *apply, *planOnly); err != nil {
		fmt.Fprintln(os.Stderr, "right-upload:", err)
		os.Exit(1)
	}
}

func run(folder string, tier r2upload.Tier, notes string, apply, planOnly bool) error {
	plan, err := r2upload.NewPlan(folder, tier, notes, time.Now().UTC().Format("2006-01-02T15:04:05.000Z"))
	if err != nil {
		return err
	}
	var out any = plan
	if !planOnly {
		result, err := r2upload.NewService().Publish(plan, apply)
		if err != nil {
			return err
		}
		out = map[string]any{"app": plan.App, "version": plan.Version, "platform": plan.Platform, "tier": plan.Tier, "bucket": plan.Bucket, "result": result}
	}
	encoder := json.NewEncoder(os.Stdout)
	encoder.SetIndent("", "  ")
	return encoder.Encode(out)
}
