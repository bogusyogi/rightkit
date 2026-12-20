//go:build unix

package owner

import (
	"context"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

// processFingerprint is process::fingerprint: the command line of pid (`ps -o command= -p`), which
// guards against pid reuse.
func processFingerprint(pid uint32) (string, bool) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "ps", "-o", "command=", "-p", strconv.FormatUint(uint64(pid), 10)).Output()
	if err != nil {
		return "", false
	}
	s := strings.TrimSpace(string(out))
	return s, s != ""
}
