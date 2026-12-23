// Package verdict names the three outcomes a gate can report. "unproven" is
// not a pass: it means nothing failed and nothing was inspected well enough to
// say it passed (an empty tool list, a tool that was not probed, a stub run).
package verdict

type Verdict string

const (
	Pass     Verdict = "pass"
	Fail     Verdict = "fail"
	Unproven Verdict = "unproven"
)

// Exit codes: 0 pass, 1 fail, 2 is a usage error (the command line), 3 unproven.
const (
	ExitPass     = 0
	ExitFail     = 1
	ExitUsage    = 2
	ExitUnproven = 3
)

func (v Verdict) ExitCode() int {
	switch v {
	case Pass:
		return ExitPass
	case Unproven:
		return ExitUnproven
	default:
		return ExitFail
	}
}

// Combine returns the weakest of the given verdicts: any fail is fail, else
// any unproven is unproven, else pass. No verdicts at all is unproven.
func Combine(all ...Verdict) Verdict {
	if len(all) == 0 {
		return Unproven
	}
	result := Pass
	for _, v := range all {
		switch v {
		case Pass:
		case Unproven:
			result = Unproven
		default:
			return Fail
		}
	}
	return result
}

// Fatal is why a gate could not produce rows at all.
type Fatal struct {
	Code    string `json:"code,omitempty"`
	Message string `json:"message,omitempty"`
}
