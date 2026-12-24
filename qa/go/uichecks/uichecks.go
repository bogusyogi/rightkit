// Package uichecks holds the source checks of an app's interface: accessible names, target sizes,
// reduced motion, contrast, unreachable modules and required markup. They read files and start nothing.
package uichecks

// Violation is one finding. Line is 0 when the finding is about the whole file.
type Violation struct {
	File   string
	Line   int
	Rule   string
	Detail string
}

// A11yOptions names what A11yContract reads. Sources defaults to src/**/*.tsx, Stylesheet to src/index.css.
type A11yOptions struct {
	AppRoot         string
	Announcer       string
	BlockingPrompts []string
	Stylesheet      string
	Sources         string
	// SourcesOnly skips the stylesheet, prompts and announcer, for a library whose host owns them.
	SourcesOnly bool
}

// TargetSizeOptions names what TargetSize reads. FloorPx defaults to 24, Sources to src/**/*.tsx.
// Allowed, when set, receives every finding that a target-size-gate-allow comment excuses, with the
// comment's reason as its Detail.
type TargetSizeOptions struct {
	AppRoot string
	FloorPx float64
	Sources string
	Allowed func(Violation)
}

// MotionOptions names what Motion reads. Sources defaults to src/**/*.tsx, Stylesheet to src/index.css.
// Allowed, when set, receives every finding that a motion-gate-allow comment excuses, with the
// comment's reason as its Detail.
type MotionOptions struct {
	AppRoot    string
	Stylesheet string
	Sources    string
	Allowed    func(Violation)
	// SourcesOnly skips the stylesheet, for a library whose host owns it.
	SourcesOnly bool
}

// Pair is a foreground and a background custom property and the contrast ratio they must reach.
type Pair struct {
	What       string
	Foreground string
	Background string
	Floor      float64
}

// ContrastOptions names what Contrast reads. Palettes is an optional JSON file of colour sets.
type ContrastOptions struct {
	AppRoot    string
	Stylesheet string
	Palettes   string
	Pairs      []Pair
}

// OrphanOptions names what OrphanModules reads. Src defaults to src.
type OrphanOptions struct {
	Root     string
	Src      string
	Entries  []string
	Baseline []string
}

// MarkupCheck wants every text of AllOf in the file; a single text also gives the line.
type MarkupCheck struct {
	AllOf  []string
	Rule   string
	Detail string
}

// MarkupSurface is one file and the markup it must hold.
type MarkupSurface struct {
	File   string
	Checks []MarkupCheck
}

// OrphanReport is what OrphanModules found. Paths are relative to the root, with forward slashes.
type OrphanReport struct {
	Scanned      int
	New          []string
	Known        []string
	NowReachable []string
}
