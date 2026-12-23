package stepplugin

import (
	"fmt"
	"os"
	"strings"
	"time"
)

const (
	stderrTail = 64 * 1024
	drainMs    = 10_000
)

// Ran is a program that ran to its end.
type Ran struct {
	Exit      int64
	Stdout    string
	Stderr    string
	ElapsedMs uint64
}

func millis(d time.Duration) uint64 { return uint64(max(d.Milliseconds(), 0)) }

func tail(b []byte) string { return lossy(b[max(len(b)-stderrTail, 0):]) }

func drive(link *Link, child Child, stdin *string, timeout time.Duration) (int64, string, error) {
	if stdin != nil {
		if _, err := link.Write(child.ID, *stdin); err != nil {
			return 0, "", err
		}
		if _, err := link.CloseStdin(child.ID); err != nil {
			return 0, "", err
		}
	}
	waited, err := link.Wait(child.ID, millis(timeout))
	if err != nil {
		return 0, "", err
	}
	if exited, _ := field(waited, "exited").(bool); !exited {
		return 0, "", fmt.Errorf("did not exit within %d s", int64(timeout/time.Second))
	}
	code, ok := asInt(field(waited, "code"))
	if !ok {
		code = -1
	}
	out, err := link.Read(child.ID, "eof", drainMs)
	if err != nil {
		return 0, "", err
	}
	stdout, _ := field(out, "text").(string)
	return code, stdout, nil
}

// Run has the runner run program to its end with an argument list; a nil stdin keeps its input closed. A program
// that does not finish in timeout is stopped. Any exit code is a result.
func Run(link *Link, program string, args []string, stdin *string, timeout time.Duration, label string) (Ran, error) {
	began := time.Now()
	child, err := link.Start(program, args, stdin != nil, label)
	if err != nil {
		return Ran{}, err
	}
	code, stdout, err := drive(link, child, stdin, timeout)
	if err != nil {
		if _, why := link.Kill(child.ID); why != nil {
			fmt.Fprintf(os.Stderr, "qa steps: could not stop %s: %v\n", label, why)
		}
		return Ran{}, fmt.Errorf("%s %s: %v", program, strings.Join(args, " "), err)
	}
	stderr := ""
	if b, err := os.ReadFile(child.StderrLog); err == nil {
		stderr = tail(b)
	}
	return Ran{Exit: code, Stdout: stdout, Stderr: stderr, ElapsedMs: millis(time.Since(began))}, nil
}

// RunOK is Run with no input for a program that must exit 0.
func RunOK(link *Link, program string, args []string, timeout time.Duration, label string) (Ran, error) {
	ran, err := Run(link, program, args, nil, timeout, label)
	if err != nil {
		return Ran{}, err
	}
	if ran.Exit != 0 {
		return Ran{}, fmt.Errorf("%s exited %d: %s", program, ran.Exit, strings.TrimSpace(ran.Stderr))
	}
	return ran, nil
}
