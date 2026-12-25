//go:build !linux

package rundb

// whenOther judges a start that is not the running process's own: here a start
// is a date, so it is another process.
func whenOther(int, int64) ProcessState { return ProcessGone }
