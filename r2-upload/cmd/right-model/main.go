// right-model puts one model archive in the private model bucket. Without --apply it only says what it would do.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/model"
)

func main() {
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-model --app APP --sha256 HEX [--apply] ARCHIVE")
		flag.PrintDefaults()
	}
	app := flag.String("app", "", "the app whose model server hands it out, such as heardright")
	sum := flag.String("sha256", "", "the archive's SHA-256, as the app pins it")
	apply := flag.Bool("apply", false, "upload; without it nothing is changed")
	flag.Parse()
	if flag.NArg() != 1 || *app == "" || *sum == "" {
		flag.Usage()
		os.Exit(2)
	}
	result, err := model.Upload(r2upload.NewService(), *app, flag.Arg(0), *sum, *apply)
	if err != nil {
		fmt.Fprintln(os.Stderr, "right-model:", err)
		os.Exit(1)
	}
	encoder := json.NewEncoder(os.Stdout)
	encoder.SetIndent("", "  ")
	_ = encoder.Encode(result)
}
