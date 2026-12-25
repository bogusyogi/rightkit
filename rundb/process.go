package rundb

// ProcessState says what is known of a process that a record names.
type ProcessState int

const (
	ProcessUnknown ProcessState = iota
	ProcessRunning
	ProcessGone
)

// StateOf looks for a process by its number and the start that ProcessStart
// gave for it. Another process may have the number by now: a different start
// means that the one asked for is gone. A start of 0 is one that is not known;
// then a process with the number proves nothing.
func StateOf(pid int, start int64) ProcessState {
	if pid <= 0 {
		return ProcessUnknown
	}
	now, state := lookAt(pid)
	if state != ProcessRunning {
		return state
	}
	switch {
	case start == 0 || now == 0:
		return ProcessUnknown
	case start != now:
		return whenOther(pid, start)
	}
	return ProcessRunning
}

// ProcessStart is when a running process began, in the system's own unit, or 0.
// It only serves to be compared with another ProcessStart on the same machine.
func ProcessStart(pid int) int64 {
	start, _ := lookAt(pid)
	return start
}
