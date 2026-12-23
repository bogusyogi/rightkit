package uichecks

import (
	"fmt"
	"strings"
)

// Report renders findings as one tagged block, a line for each finding.
func Report(tag string, v []Violation) string {
	var out strings.Builder
	fmt.Fprintf(&out, "[%s] %d violation(s):", tag, len(v))
	for _, x := range v {
		fmt.Fprintf(&out, "\n  %s:%d  %s — %s", x.File, x.Line, x.Rule, x.Detail)
	}
	return out.String()
}
