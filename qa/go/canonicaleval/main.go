package canonicaleval

import (
	"flag"
	"fmt"
	"os"
)

// Main is a score-canonical-eval program whose report names reportCorpus:
// --corpus DIR --hyps FILE [--label NAME] [--out FILE]. It exits 2 on wrong arguments and 1 when the scoring fails.
func Main(reportCorpus string) {
	opts := Options{ReportCorpus: reportCorpus}
	flag.StringVar(&opts.Corpus, "corpus", "", "canonical-eval dir")
	flag.StringVar(&opts.Hyps, "hyps", "", "hypotheses JSON")
	flag.StringVar(&opts.Label, "label", "engine", "engine label")
	flag.StringVar(&opts.Out, "out", "", "report JSON to write")
	flag.Parse()

	given := map[string]bool{}
	flag.Visit(func(f *flag.Flag) { given[f.Name] = true })
	if !given["corpus"] || !given["hyps"] || flag.NArg() > 0 {
		fmt.Fprintln(os.Stderr, "usage: score-canonical-eval --corpus DIR --hyps FILE [--label NAME] [--out FILE]")
		os.Exit(2)
	}
	if err := Run(opts, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
