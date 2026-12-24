package owner

import (
	"os"
	"strconv"
)

// Handover is the environment entry that lets a child of this program pass a lock this program holds.
func (m *MachineLock) Handover() string { return m.HolderEnv + "=" + strconv.Itoa(os.Getpid()) }

// Reason is why the watch could not prove that the app was never frontmost.
func (r FocusReport) Reason() string {
	if r.OwnedNeverFrontmostFailure != nil {
		return *r.OwnedNeverFrontmostFailure
	}
	return "no reason given"
}
